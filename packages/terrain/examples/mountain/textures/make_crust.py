"""The mountain's wind crust (#1826), made from this file alone.

    python packages/terrain/examples/mountain/textures/make_crust.py

Writes, beside it:

- crust.png         wind-packed snow: duller and a touch warmer than the
                    powder, with the grey of old snow in its scours
- crust_normal.png  sastrugi: long, sharp-edged ridges the wind carves into
                    packed snow, as a normal map (green up, linear)
- granite.png       the headwall's rock: dark, jointed, snow caught on its
                    ledges

The other two layers are #1823's (tests/fixtures/scenes/terrain/snow/,
whose make_snow.py makes them): powder.png and ripples_normal.png, and
ice.png. The noise is the same filtered white noise on a torus, so both
textures tile, and the seed is fixed, so the bytes are the same each run.
"""

import os

import numpy as np
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
rng = np.random.default_rng(1826)


def tiled_noise(n, scale, rng, aspect=1.0):
    """Smooth noise that wraps, features about `n / scale` texels across,
    `aspect` times longer along u than along v."""
    white = rng.standard_normal((n, n))
    f = np.fft.fftfreq(n)
    k = np.sqrt((f[None, :] * aspect) ** 2 + f[:, None] ** 2)
    spectrum = np.exp(-((k * scale) ** 2))
    out = np.real(np.fft.ifft2(np.fft.fft2(white) * spectrum))
    out -= out.mean()
    return out / (np.abs(out).max() + 1e-9)


def srgb(linear):
    a = np.clip(linear, 0.0, 1.0)
    return np.where(a <= 0.0031308, a * 12.92, 1.055 * a ** (1 / 2.4) - 0.055)


N = 128

# --- sastrugi: ridges long across the wind, a sharp windward lip ----------
R = 256
# Ridges stretched five to one along u (across the fall line, as a wind
# down the slope leaves them), folded so each has a crest
long = tiled_noise(R, 9.0, rng, aspect=5.0)
folds = 1.0 - np.abs(long)  # a crest where the noise crosses 0
folds = folds**3  # narrow crests, wide flats between
# Their windward faces break off steep: shift the crest a texel up-wind
lee = np.roll(folds, 2, axis=0)
height = 0.75 * np.maximum(folds, 0.6 * lee)
# Wind-packed grain, and the faint pits of old melt
height += 0.10 * tiled_noise(R, 3.0, rng) + 0.04 * tiled_noise(R, 1.2, rng)
du = (np.roll(height, -1, axis=1) - np.roll(height, 1, axis=1)) * 0.5
dv = (np.roll(height, -1, axis=0) - np.roll(height, 1, axis=0)) * 0.5
strength = 3.0
# Green up: the image's top is +y, as make_snow.py's ripples
n = np.stack([-du * strength, dv * strength, np.ones_like(du)], axis=-1)
n /= np.linalg.norm(n, axis=-1, keepdims=True)
img = ((n * 0.5 + 0.5) * 255.0 + 0.5).astype(np.uint8)
Image.fromarray(img, "RGB").save(os.path.join(HERE, "crust_normal.png"), optimize=True)

# --- crust: duller than the powder, grey in the scours ---------------------
y, x = np.mgrid[0:N, 0:N]
ridges = folds[::2, ::2]  # the colour follows the relief, at its tile
cloud = tiled_noise(N, 14.0, rng)
fine = tiled_noise(N, 2.0, rng)
lit = np.array([0.80, 0.81, 0.82])  # packed snow is never quite white
grey = np.array([0.60, 0.62, 0.66])  # old snow, faintly blue in shade
t = np.clip(0.62 + 0.25 * ridges + 0.18 * cloud + 0.06 * fine, 0.0, 1.0)
crust = grey + (lit - grey) * t[..., None]
img = (srgb(crust) * 255.0 + 0.5).astype(np.uint8)
Image.fromarray(img, "RGB").save(os.path.join(HERE, "crust.png"), optimize=True)

# --- granite: dark, jointed, dusted with snow on its ledges ----------------
# The headwall at 2 km reads by its tone, not its grain, so this is a
# broad pattern: blocks between joints, snow caught on what faces up
# (the image's top), lichen-dark streaks down the faces
blocks = tiled_noise(N, 14.0, rng)
joints_u = 1.0 - np.abs(tiled_noise(N, 5.0, rng, aspect=0.3))  # near-vertical
joints_v = 1.0 - np.abs(tiled_noise(N, 5.0, rng, aspect=3.0))  # near-level
joints = np.clip(np.maximum(joints_u, joints_v) - 0.95, 0.0, 1.0) / 0.05
ledges = np.clip(np.roll(joints_v, -2, axis=0) - 0.975, 0.0, 1.0) / 0.025
streaks = sum(np.roll(tiled_noise(N, 2.0, rng), k, axis=0) for k in range(-8, 9)) / 17.0
streaks /= np.abs(streaks).max() + 1e-9
stone = 0.5 + 0.22 * blocks + 0.08 * tiled_noise(N, 1.5, rng) - 0.12 * streaks
stone = np.clip(stone - 0.45 * joints, 0.0, 1.0)
dark = np.array([0.07, 0.075, 0.085])
light = np.array([0.30, 0.30, 0.31])
granite = dark + (light - dark) * stone[..., None]
snow = np.array([0.78, 0.81, 0.86])
granite = granite + (snow - granite) * (0.6 * ledges)[..., None]
img = (srgb(granite) * 255.0 + 0.5).astype(np.uint8)
Image.fromarray(img, "RGB").save(os.path.join(HERE, "granite.png"), optimize=True)

for name in ("crust.png", "crust_normal.png", "granite.png"):
    print(f"{name}: {os.path.getsize(os.path.join(HERE, name))} bytes")
