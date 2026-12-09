"""Does the terrain's LOD switch read? (#1861)

Compares a run drawn with the terrain's distance LOD against the same run
drawn whole (`--quality lod_scale=1000`), frame for frame, and prints:

- error: how far each LOD frame is from the whole one. A switch can move a
  pixel by no more than the error on either side of it, so this bounds
  every pop.
- pops: what the LOD run changes from one frame to the next that the whole
  run doesn't, |(L[k+1] - L[k]) - (F[k+1] - F[k])|. A level switch moves a
  patch, or a ridge line, in one frame.

A pixel counts only in a patch (a 3x3 neighbourhood all past the threshold)
or in a horizontal run of 12 (a silhouette), since texture shimmer far off
differs between the runs in single pixels, frame after frame, in both.

    flint render tests/fixtures/scenes/terrain/long_fall_skied.scene.toml --scripts \\
        --frames 150 --frame-dt 0.0333333 --width 1920 --height 1080 --no-grid -o lod/f.png
    (again with --quality lod_scale=1000 -o whole/f.png)
    python tests/fixtures/scenes/terrain/lod_pops.py lod whole [--heat worst.png]
"""
import argparse
from pathlib import Path

import numpy as np
from PIL import Image, ImageFilter

RUN = 12


def load(p):
    return np.asarray(Image.open(p).convert("RGB")).astype(np.int16)


def patches(m):
    """Pixels whose 3x3 neighbourhood is all in `m`."""
    eroded = Image.fromarray(m.astype(np.uint8) * 255).filter(ImageFilter.MinFilter(3))
    return np.asarray(eroded) > 0


def lines(m):
    """Pixels in a horizontal run of at least RUN in `m`."""
    keep = np.zeros_like(m)
    for y in np.nonzero(m.any(axis=1))[0]:
        row = np.concatenate([[0], m[y].astype(np.int8), [0]])
        edges = np.flatnonzero(np.diff(row))
        for a, b in zip(edges[::2], edges[1::2]):
            if b - a >= RUN:
                keep[y, a:b] = True
    return keep


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("lod", type=Path)
    ap.add_argument("whole", type=Path)
    ap.add_argument("--heat", type=Path, help="write the worst pop frame: before, after, the pop x8")
    args = ap.parse_args()
    lods, wholes = sorted(args.lod.glob("*.png")), sorted(args.whole.glob("*.png"))
    n = min(len(lods), len(wholes))
    assert n > 1, "two runs of frames, please"

    err = {t: [] for t in (4, 8)}
    pops = {t: [] for t in (4, 8)}
    ridges = []
    worst = (-1, None)
    L0, F0 = load(lods[0]), load(wholes[0])
    for k in range(n):
        L1, F1 = (L0, F0) if k == 0 else (load(lods[k]), load(wholes[k]))
        e = np.abs(L1 - F1).max(axis=2)
        for t in err:
            err[t].append(int(patches(e > t).sum()))
        if k > 0:
            pop = np.abs((L1 - L0) - (F1 - F0)).max(axis=2)
            for t in pops:
                pops[t].append(int(patches(pop > t).sum()))
            ridges.append(int(lines(pop > 8).sum()))
            if pops[4][-1] > worst[0]:
                worst = (pops[4][-1], (L0, L1, pop))
        L0, F0 = L1, F1

    print(f"{n} frames, {lods[0].parent} against {wholes[0].parent}")
    for t in err:
        print(f"  error past {t} levels, in patches: worst frame {max(err[t])} px, mean {np.mean(err[t]):.1f}")
    for t in pops:
        print(f"  pops past {t} levels, in patches: worst frame {max(pops[t])} px, frames with any {sum(c > 0 for c in pops[t])}")
    print(f"  ridge lines past 8 levels: worst frame {max(ridges)} px, frames with any {sum(c > 0 for c in ridges)}")
    if args.heat and worst[1]:
        a, b, pop = worst[1]
        heat = np.clip(pop * 8, 0, 255).astype(np.uint8)
        heat = np.stack([heat, heat // 3, heat // 6], axis=2).astype(np.int16)
        Image.fromarray(np.concatenate([a, b, heat], axis=1).astype(np.uint8)).save(args.heat)


if __name__ == "__main__":
    main()
