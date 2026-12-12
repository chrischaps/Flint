#!/usr/bin/env python3
"""The Cliffs' playtest, as CI plays it (#1988, #2279, epic #1984).

Plays cliffs.input (the scene's scripts/gauge.rhai and traverse.rhai)
through `flint playtest` twice and fails when either run fails (the slot
isn't 7 m between its colliders, or the ball traversing the wall's foot was
thrown up or never got along it) or when the two reports differ by a byte:
the run is the recipe's bake, its rock and the physics, and each must be
the same every run. No GPU: a playtest draws nothing, and the rock's
colliders stand without a renderer.

Then the same again on the Cliffs as a range that streams (#2279): the
recipe with `tiles = 2`, the terrain four tiles each with a `load_radius`,
written into a scratch project beside the scripts. Its rock is placed over
the whole range and each tile spawns its own share (the slot's two walls
are on two tiles), so the gauge must read the slot exactly as on the
Cliffs drawn whole, and the traverse must pass across the tiles' border.

  python3 packages/terrain/examples/cliffs/playtests/cliffs_check.py --flint target/debug/flint

Each run bakes the recipe afresh (FLINT_PROCGEN_CACHE=0), so the second is
no cache hit of the first. Standard library only.
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
EXAMPLE = HERE.parent
SCENE = EXAMPLE / "cliffs.scene.toml"
ENGINE = EXAMPLE.parents[3]

# The slot's numbers, which only the rock's colliders decide: the same
# whole and streamed
SLOT_KEYS = ("slot_narrowest", "slot_widest", "slot_measured")

# Where the streamed terrain was one entity: its four tiles, each naming
# the range's corner, in within 200 m of the camera (all four, from the
# bench), out past 250 m
WHOLE_TERRAIN = """[entities.cliffs]
archetype = "terrain"
[entities.cliffs.transform]
position = [-160, 0, -160]
[entities.cliffs.terrain]
spec = "cliffs.terrain.toml"
"""


def streamed_tiles() -> str:
    out = []
    for c, r in ((0, 0), (1, 0), (0, 1), (1, 1)):
        out.append(
            f"[entities.cliffs_{c}_{r}]\narchetype = \"terrain\"\n"
            f"[entities.cliffs_{c}_{r}.transform]\nposition = [-160, 0, -160]\n"
            f"[entities.cliffs_{c}_{r}.terrain]\nspec = \"cliffs.terrain.toml\"\n"
            f"tile = [{c}, {r}]\nload_radius = 200.0\n"
        )
    return "\n".join(out)


def streamed_project(root: Path) -> Path:
    """The Cliffs as a 2 x 2 streamed range, written into `root`: the
    recipe with `tiles = 2` and its texture paths made absolute, the scene
    with its terrain cut into four tiles, the scripts beside them, and a
    flint.toml naming this engine's schemas. Returns the scene."""
    recipe = (EXAMPLE / "cliffs.terrain.toml").read_text(encoding="utf-8")
    recipe = recipe.replace("chunk_resolution = 64\n", "chunk_resolution = 64\ntiles = 2\n", 1)
    if "tiles = 2" not in recipe:
        raise SystemExit("the Cliffs' [geometry] moved: no `chunk_resolution = 64` line to tile")

    def absolute(line: str) -> str:
        key, _, value = line.partition("=")
        if key.strip() in ("path", "normal") and value.strip().startswith('"'):
            where = (EXAMPLE / value.strip().strip('"')).resolve()
            return f'{key}= "{where.as_posix()}"'
        return line

    recipe = "\n".join(absolute(line) for line in recipe.splitlines()) + "\n"
    scene = SCENE.read_text(encoding="utf-8").replace("\r\n", "\n")
    if WHOLE_TERRAIN not in scene:
        raise SystemExit("the Cliffs' terrain entity moved: nothing to cut into tiles")
    scene = scene.replace(WHOLE_TERRAIN, streamed_tiles())
    (root / "cliffs.terrain.toml").write_text(recipe, encoding="utf-8")
    (root / "cliffs.scene.toml").write_text(scene, encoding="utf-8")
    shutil.copytree(EXAMPLE / "scripts", root / "scripts")
    schemas = [(ENGINE / d).as_posix() for d in ("schemas", "schemas/examples")]
    (root / "flint.toml").write_text(
        "[project]\nid = \"cliffs-streamed\"\n"
        f"schemas = {json.dumps(schemas)}\n",
        encoding="utf-8",
    )
    return root / "cliffs.scene.toml"


def play(flint: str, scene: Path, report: Path) -> bytes:
    cmd = [
        flint, "playtest", str(scene),
        "--input-script", str(HERE / "cliffs.input"),
        "--timeout", "60",
        "--report", str(report),
    ]
    env = dict(os.environ, FLINT_PROCGEN_CACHE="0")
    run = subprocess.run(cmd, capture_output=True, text=True, env=env)
    if not report.exists():
        sys.stderr.write(run.stdout + run.stderr)
        raise SystemExit(f"flint playtest wrote no report (exit {run.returncode})")
    return report.read_bytes()


def judged(name: str, runs: list) -> bool:
    """Whether both runs of `name` passed and read alike, said."""
    failed = False
    for i, raw in enumerate(runs, 1):
        r = json.loads(raw)
        log = r.get("log", {})
        if not r.get("passed"):
            failed = True
            for f in r.get("failures", []):
                print(f"FAIL {name} run {i}: {f.get('kind')}: {f.get('message')}")
            print(f"  log: {json.dumps(log, sort_keys=True)}")
            continue
        print(
            f"PASS {name} run {i}: the slot {log['slot_narrowest']:.3f} to "
            f"{log['slot_widest']:.3f} m across {log['slot_measured']} places; "
            f"the traverse along {log['wall_pieces_met']} of the wall's pieces in "
            f"{log['traverse_time']:.1f} s, at most {log['traverse_lift']:.3f} m "
            f"off the snow, rising at most {log['traverse_rise']:.3f} m/s (on the open "
            f"bench {log['open_traverse_lift']:.3f} m and {log['open_traverse_rise']:.3f} m/s)"
        )
    if failed:
        return False
    if runs[0] != runs[1]:
        print(f"FAIL {name}: the two runs' reports differ; the bake, the rock or the physics isn't the same every run")
        return False
    print(f"{name}: the two runs' reports are byte-identical ({len(runs[0])} bytes)")
    return True


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--flint", default="flint", help="the flint binary")
    args = ap.parse_args()
    exe = Path(args.flint).with_suffix(".exe")
    if not Path(args.flint).exists() and exe.exists():
        args.flint = str(exe)  # target/debug/flint on Windows

    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        whole = [play(args.flint, SCENE, tmp / f"run{i}.json") for i in (1, 2)]
        project = tmp / "streamed"
        project.mkdir()
        scene = streamed_project(project)
        streamed = [play(args.flint, scene, tmp / f"streamed{i}.json") for i in (1, 2)]
    ok = judged("whole", whole)
    ok = judged("streamed", streamed) and ok
    if not ok:
        return 1
    a, b = json.loads(whole[0])["log"], json.loads(streamed[0])["log"]
    slot = {k: (a[k], b[k]) for k in SLOT_KEYS}
    if any(x != y for x, y in slot.values()):
        print(f"FAIL: the streamed range's slot isn't the whole Cliffs' slot: {slot}")
        return 1
    print("the streamed range's slot reads as the whole Cliffs' to the bit")
    return 0


if __name__ == "__main__":
    sys.exit(main())
