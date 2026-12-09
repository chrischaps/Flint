"""Does a tree's handover from card to mesh pop? (#1892)

A flight toward the forest (`forest_far_flight.camera.toml`) drawn three
ways: with the impostors' dithered handover (`dither`), with meshes alone
(`meshes`), and with a hard switch (`hard`: the rule's `fade = 0.0`, the
control that shows a pop can be seen).

The camera's own motion changes most of every frame, alike in all three,
so the whole frame says little. But `dither` and `hard` differ only where a
tree is inside its handover band (nearer, both are its mesh; farther, both
its card), so the pixels where they differ, in a frame or the next, are the
band's. Inside that mask each run is read against itself: a pop is a patch
(a 3x3 neighbourhood) that changes by more than the threshold from one
frame to the next. A handover that pops adds patches there that meshes
alone don't have.

    flint render tests/fixtures/scenes/terrain/forest_far.scene.toml --no-grid \\
        --frames 150 --frame-dt 0.0333333 --width 1280 --height 720 \\
        --camera-path tests/fixtures/scenes/terrain/forest_far_flight.camera.toml \\
        -o dither/f.png
    (again with --set mountain.terrain.spec=<the recipe without `impostor`> -o meshes/f.png,
     and with the rule's `fade = 0.0` -o hard/f.png)
    python tests/fixtures/scenes/terrain/impostor_pops.py dither meshes hard
"""
import argparse
from pathlib import Path

import numpy as np
from PIL import Image, ImageFilter


def load(p):
    return np.asarray(Image.open(p).convert("RGB")).astype(np.int16)


def patches(m):
    """Pixels whose 3x3 neighbourhood is all in `m`."""
    eroded = Image.fromarray(m.astype(np.uint8) * 255).filter(ImageFilter.MinFilter(3))
    return np.asarray(eroded) > 0


def grow(m, by=5):
    return np.asarray(Image.fromarray(m.astype(np.uint8) * 255).filter(ImageFilter.MaxFilter(by))) > 0


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("dither")
    ap.add_argument("meshes")
    ap.add_argument("hard")
    ap.add_argument("--levels", type=int, nargs="+", default=[24, 48])
    a = ap.parse_args()
    runs = {"dither": a.dither, "meshes": a.meshes, "hard": a.hard}
    frames = {k: sorted(Path(v).glob("*.png")) for k, v in runs.items()}
    n = min(len(f) for f in frames.values())
    totals = {lv: {k: [] for k in runs} for lv in a.levels}
    band_px = []
    prev = {k: load(frames[k][0]) for k in runs}
    prev_band = np.abs(prev["dither"] - prev["hard"]).max(axis=2) > 0
    for i in range(1, n):
        cur = {k: load(frames[k][i]) for k in runs}
        band = np.abs(cur["dither"] - cur["hard"]).max(axis=2) > 0
        mask = grow(band | prev_band)
        band_px.append(int(mask.sum()))
        for lv in a.levels:
            for k in runs:
                step = np.abs(cur[k] - prev[k]).max(axis=2) > lv
                totals[lv][k].append(int((patches(step) & mask).sum()))
        prev, prev_band = cur, band
    print(f"{n} frames; the handover band covers {np.mean(band_px):.0f} px a frame on average")
    for lv in a.levels:
        print(f"patches inside the band changing past {lv} levels from one frame to the next:")
        for k in runs:
            c = np.array(totals[lv][k])
            print(f"  {k:7} mean {c.mean():8.1f}  p90 {np.percentile(c, 90):8.1f}  worst {c.max():6d}")
        d, m, h = (np.array(totals[lv][k]) for k in ("dither", "meshes", "hard"))
        print(f"  over meshes alone: dither {d.mean() - m.mean():+.1f}, hard {h.mean() - m.mean():+.1f} a frame")
        print()


if __name__ == "__main__":
    main()
