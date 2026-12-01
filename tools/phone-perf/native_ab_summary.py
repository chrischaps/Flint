"""The tables #1358 asks for, from native_ab.sh's logs.

    python -I tools/phone-perf/native_ab_summary.py <out-dir>

Pipeline cache: each round's launches, `[perf] pipeline builds` in ms.
Post chain: each variant's frame p50, mean and GPU frame time, the median
of every 10 s window but the first (warming), and the post passes' GPU
times where the device timed them. Markdown, ready for the issue.
"""

import re
import statistics
import sys
from pathlib import Path

BUILDS = re.compile(r"\[perf\] pipeline builds: ([\d.]+) ms, driver cache (on|off)")
FRAME = re.compile(r"frame p50 ([\d.]+) p90 ([\d.]+)")
MEAN = re.compile(r"mean ([\d.]+) ms a frame")
GPU = re.compile(r"gpu ([\d.]+) ms[^:]*: ([^·]*)")
POST_PASSES = ("SSAO", "Bloom", "Volumetric", "Composite", "FXAA", "Scene")


def builds(log: Path):
    m = BUILDS.search(log.read_text(encoding="utf-8", errors="replace")) if log.exists() else None
    return (float(m.group(1)), m.group(2)) if m else None


def windows(log: Path):
    rows = []
    for line in log.read_text(encoding="utf-8", errors="replace").splitlines():
        f = FRAME.search(line)
        if not f:
            continue
        row = {"p50": float(f.group(1))}
        if m := MEAN.search(line):
            row["mean"] = float(m.group(1))
        if g := GPU.search(line):
            row["gpu"] = float(g.group(1))
            for part in g.group(2).split(","):
                words = part.strip().rsplit(" ", 1)
                if len(words) == 2 and words[0] in POST_PASSES:
                    row[words[0]] = float(words[1])
        rows.append(row)
    return rows[1:] if len(rows) > 1 else rows


def med(rows, key):
    xs = [r[key] for r in rows if key in r]
    return f"{statistics.median(xs):.2f}" if xs else "-"


def main(out: Path):
    print("### Pipeline cache: a launch's pipeline builds (ms)\n")
    print("| round | cache | launch 1 | launch 2 |")
    print("|---|---|---|---|")
    for log in sorted(out.glob("cache-*-launch1.log")):
        _, variant, rnd, _ = log.stem.split("-")
        first = builds(log)
        second = builds(log.with_name(log.name.replace("launch1", "launch2")))
        show = lambda b: f"{b[0]:.1f}" if b else "-"
        print(f"| {rnd} | {variant} | {show(first)} | {show(second)} |")

    print("\n### Post chain at 4x MSAA, vsync off (medians of 10 s windows, ms)\n")
    print("| round | variant | frame p50 | mean | GPU frame | " + " | ".join(POST_PASSES) + " |")
    print("|---" * (5 + len(POST_PASSES)) + "|")
    for log in sorted(out.glob("post-*.log"), key=lambda p: (p.stem.split("-")[2], p.stem)):
        _, variant, rnd = log.stem.split("-")
        rows = windows(log)
        cells = [med(rows, k) for k in ("p50", "mean", "gpu", *POST_PASSES)]
        print(f"| {rnd} | {variant} | " + " | ".join(cells) + " |")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
