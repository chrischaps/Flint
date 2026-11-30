"""The far ring's forest (#1890), made from this file alone.

    python packages/terrain/examples/mountain/textures/make_far.py

Writes, beside it:

- far_forest.png  a pine forest seen from kilometres off: dark crowns,
                  blue-green in their shade, with the snow between them
                  showing through in flecks

The far ring (peaks.terrain.toml) paints it on the valley's floor and lower
slopes, below the treeline, where the Mountain's own forest is pines one by
one. Small (128 x 128), since out there it is only a colour and a grain.
The noise wraps, so it tiles, and the seed is fixed, so the bytes are the
same each run.
"""

import os

import numpy as np
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
rng = np.random.default_rng(1890)
N = 128


def tiled_noise(scale):
    """Smooth noise that wraps, features about `N / scale` texels across,
    from -1 to 1."""
    white = rng.standard_normal((N, N))
    f = np.fft.fftfreq(N)
    fx, fy = np.meshgrid(f, f)
    r = np.sqrt(fx * fx + fy * fy) * N
    filt = np.exp(-((r / scale) ** 2))
    out = np.real(np.fft.ifft2(np.fft.fft2(white) * filt))
    return out / np.abs(out).max()


crowns = tiled_noise(40.0)
clumps = tiled_noise(8.0)
# The crowns: the high values of a fine noise, thicker where the clumps
# are, about half the ground; snow lies between them, as on the Mountain's
# own forest seen from its top
cover = np.clip((crowns * 0.6 + clumps * 0.5 + 0.05) * 3.0, 0.0, 1.0)

shade = np.array([0.06, 0.09, 0.09])
crown = np.array([0.12, 0.16, 0.12])
snow = np.array([0.66, 0.71, 0.79])
t = (0.5 + 0.5 * crowns)[..., None]
trees = shade * (1 - t) + crown * t
colour = snow * (1 - cover[..., None]) + trees * cover[..., None]

# Linear to sRGB, as the terrain's layers are stored
srgb = np.where(colour <= 0.0031308, 12.92 * colour, 1.055 * colour ** (1 / 2.4) - 0.055)
Image.fromarray((np.clip(srgb, 0, 1) * 255 + 0.5).astype(np.uint8), "RGB").save(
    os.path.join(HERE, "far_forest.png"), optimize=True
)
print("wrote far_forest.png")
