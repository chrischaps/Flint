#!/usr/bin/env python3
"""The Cliffs' playtest, as CI plays it (#1988, epic #1984).

Plays cliffs.input (the scene's scripts/gauge.rhai and traverse.rhai)
through `flint playtest` twice and fails when either run fails (the slot
isn't 7 m between its colliders, or the ball traversing the wall's foot was
thrown up or never got along it) or when the two reports differ by a byte:
the run is the recipe's bake, its rock and the physics, and each must be
the same every run. No GPU: a playtest draws nothing, and the rock's
colliders stand without a renderer.

  python3 packages/terrain/examples/cliffs/playtests/cliffs_check.py --flint target/debug/flint

Each run bakes the recipe afresh (FLINT_PROCGEN_CACHE=0), so the second is
no cache hit of the first. Standard library only.
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCENE = HERE.parent / "cliffs.scene.toml"


def play(flint: str, report: Path) -> bytes:
    cmd = [
        flint, "playtest", str(SCENE),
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


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--flint", default="flint", help="the flint binary")
    args = ap.parse_args()
    exe = Path(args.flint).with_suffix(".exe")
    if not Path(args.flint).exists() and exe.exists():
        args.flint = str(exe)  # target/debug/flint on Windows

    with tempfile.TemporaryDirectory() as tmp:
        runs = [play(args.flint, Path(tmp) / f"run{i}.json") for i in (1, 2)]
    failed = False
    for i, raw in enumerate(runs, 1):
        r = json.loads(raw)
        log = r.get("log", {})
        if not r.get("passed"):
            failed = True
            for f in r.get("failures", []):
                print(f"FAIL run {i}: {f.get('kind')}: {f.get('message')}")
            print(f"  log: {json.dumps(log, sort_keys=True)}")
            continue
        print(
            f"PASS run {i}: the slot {log['slot_narrowest']:.3f} to "
            f"{log['slot_widest']:.3f} m across {log['slot_measured']} places; "
            f"the traverse along {log['wall_pieces_met']} of the wall's pieces in "
            f"{log['traverse_time']:.1f} s, at most {log['traverse_lift']:.3f} m "
            f"off the snow, rising at most {log['traverse_rise']:.3f} m/s (on the open "
            f"bench {log['open_traverse_lift']:.3f} m and {log['open_traverse_rise']:.3f} m/s)"
        )
    if failed:
        return 1
    if runs[0] != runs[1]:
        print("FAIL: the two runs' reports differ; the bake, the rock or the physics isn't the same every run")
        return 1
    print(f"the two runs' reports are byte-identical ({len(runs[0])} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
