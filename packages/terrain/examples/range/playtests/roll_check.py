#!/usr/bin/env python3
"""The Range's roll, as CI plays it (#1893, epic #1887).

Plays the ball's run (roll.input, the scene's scripts/ball.rhai) through
`flint playtest` twice and fails when either run fails (the ball never
reached the forest, or no trunk stopped it) or when the two reports differ
by a byte: the run is the recipe's bake, the scatter's placements, the
tiles streaming in round the camera that chases the ball, and the physics,
and each must be the same every run. No GPU: a playtest draws nothing.

  python3 packages/terrain/examples/range/playtests/roll_check.py --flint target/debug/flint

Each run bakes the 3073 x 3073 range afresh (FLINT_PROCGEN_CACHE=0), so
the second is no cache hit of the first. Standard library only.
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCENE = HERE.parent / "range.scene.toml"


def play(flint: str, report: Path) -> bytes:
    cmd = [
        flint, "playtest", str(SCENE),
        "--input-script", str(HERE / "roll.input"),
        "--timeout", "150",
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
            continue
        print(
            f"PASS run {i}: into the forest at {log['forest_at']:.1f} s, stopped by "
            f"{log['trunk']} at {log['trunk_at']:.1f} s (z {log['trunk_z']:.0f}, "
            f"{log['speed_at_trunk']:.1f} m/s)"
        )
    if failed:
        return 1
    if runs[0] != runs[1]:
        print("FAIL: the two runs' reports differ; the bake, the forest, the streaming or the physics isn't the same every run")
        return 1
    print(f"the two runs' reports are byte-identical ({len(runs[0])} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
