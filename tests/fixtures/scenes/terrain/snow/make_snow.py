"""The snow slope's maps and textures (#1823), made from this file alone.

    python tests/fixtures/scenes/terrain/snow/make_snow.py

Writes, beside it:

- powder.png          the powder's colour: near white, a cool blue in its hollows
- ripples_normal.png  wind ripples on the powder, as a normal map (green up, linear)
- ice.png             the ice's colour: blue grey, streaked down the fall line
- strata.png          the cliff's rock in level bands, which stretch to streaks
                      unless the layer is triplanar
- height.png          a 129 x 129 16-bit heightmap: a slope rising up +z, and a
                      cliff band of about 60 degrees along its right side
- splat.png           128 x 128 RGBA: R powder, G ice (a frozen chute down the
                      fall line), B rock (the cliff), A nothing

Every texture tiles: its noise is filtered white noise on a torus (an FFT),
and the ripples' wave vector is a whole number of waves across. The seed is
fixed, so the bytes are the same each run.
"""

import os

import numpy as np
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
rng = np.random.default_rng(1823)


def tiled_noise(n, scale, rng):
    """Smooth noise that wraps, features about `n / scale` texels across."""
    white = rng.standard_normal((n, n))
    f = np.fft.fftfreq(n)
    k = np.sqrt(f[:, None] ** 2 + f[None, :] ** 2)
    spectrum = np.exp(-((k * scale) ** 2))
    out = np.real(np.fft.ifft2(np.fft.fft2(white) * spectrum))
    out -= out.mean()
    return out / (np.abs(out).max() + 1e-9)


def srgb(linear):
    a = np.clip(linear, 0.0, 1.0)
    return np.where(a <= 0.0031308, a * 12.92, 1.055 * a ** (1 / 2.4) - 0.055)


def save_rgb(name, linear_rgb):
    img = (srgb(linear_rgb) * 255.0 + 0.5).astype(np.uint8)
    Image.fromarray(img, "RGB").save(os.path.join(HERE, name), optimize=True)


# --- powder: white, cool in its hollows ------------------------------------
N = 128
soft = tiled_noise(N, 10.0, rng)
fine = tiled_noise(N, 2.5, rng)
shade = 0.5 + 0.5 * (0.7 * soft + 0.3 * fine)  # 0 hollow, 1 lit crest
white = np.array([0.86, 0.89, 0.93])
blue = np.array([0.70, 0.78, 0.90])
powder = blue + (white - blue) * shade[..., None] ** 0.8
save_rgb("powder.png", powder)

# --- wind ripples: a gentle windward face, a steep lee ---------------------
R = 256
y, x = np.mgrid[0:R, 0:R] / R
# Two waves across and nine down the tile: crests running nearly across
# the slope, as a wind along it leaves them
warp = 0.22 * tiled_noise(R, 18.0, rng) + 0.04 * tiled_noise(R, 6.0, rng)
phase = (2.0 * x + 9.0 * y + warp) % 1.0
# A ripple's profile: rises over 80% of its length, drops over the rest
rise = 0.8
profile = np.where(phase < rise, phase / rise, (1.0 - phase) / (1.0 - rise))
profile = profile * profile * (3 - 2 * profile)  # rounded crests and troughs
# Wind-packed grain over the ripples, finer and fainter
height = profile + 0.12 * tiled_noise(R, 4.0, rng) + 0.03 * tiled_noise(R, 1.5, rng)
# The surface's slope in texels, wrapped (the tile repeats)
du = (np.roll(height, -1, axis=1) - np.roll(height, 1, axis=1)) * 0.5
dv = (np.roll(height, -1, axis=0) - np.roll(height, 1, axis=0)) * 0.5
strength = 2.5
# Green up: the image's top is +y, so a surface falling toward the top
# leans its normal up there
n = np.stack([-du * strength, dv * strength, np.ones_like(du)], axis=-1)
n /= np.linalg.norm(n, axis=-1, keepdims=True)
img = ((n * 0.5 + 0.5) * 255.0 + 0.5).astype(np.uint8)
Image.fromarray(img, "RGB").save(os.path.join(HERE, "ripples_normal.png"), optimize=True)

# --- ice: blue grey, streaked down the fall line ---------------------------
streak = tiled_noise(N, 1.0, rng)
# Stretch the noise along v: average along the rows by rolling
streaks = sum(np.roll(streak, k, axis=0) for k in range(-12, 13)) / 25.0
streaks /= np.abs(streaks).max() + 1e-9
cloud = tiled_noise(N, 12.0, rng)
deep = np.array([0.30, 0.42, 0.55])
pale = np.array([0.55, 0.66, 0.76])
t = np.clip(0.5 + 0.35 * cloud + 0.25 * streaks, 0.0, 1.0)
ice = deep + (pale - deep) * t[..., None]
save_rgb("ice.png", ice)

# --- strata: the cliff's rock, laid in level bands -------------------------
# Bands along v, a whole number of them across, so they tile; drawn
# triplanar on a cliff they lie level, drawn from above they'd smear into
# streaks down its face
y, x = np.mgrid[0:N, 0:N] / N
wobble = 0.10 * tiled_noise(N, 16.0, rng) + 0.02 * tiled_noise(N, 4.0, rng)
lines = 6.0 * y + wobble * 2.0
bed_of = np.floor(lines).astype(int) % 6
along = lines % 1.0
# Each bed its own stone, a dark seam where two meet
bed = np.array([0.80, 0.55, 0.95, 0.62, 0.86, 0.48])[bed_of]
seam = np.clip(1.0 - np.minimum(along, 1.0 - along) / 0.07, 0.0, 1.0)
grain = tiled_noise(N, 2.0, rng)
# Cracks: thin, nearly vertical, from noise stretched along v
crack_n = sum(np.roll(tiled_noise(N, 1.5, rng), k, axis=0) for k in range(-6, 7)) / 13.0
crack_n /= np.abs(crack_n).max() + 1e-9
cracks = np.clip(1.0 - np.abs(crack_n) / 0.05, 0.0, 1.0) ** 2
pale = np.array([0.38, 0.33, 0.28])
dark = np.array([0.10, 0.09, 0.09])
tone = np.clip(bed + 0.10 * grain - 0.55 * seam - 0.4 * cracks, 0.0, 1.0)
strata = dark + (pale - dark) * tone[..., None]
save_rgb("strata.png", strata)

# --- the slope: a fall line, and a cliff band along its right side --------
H = 129
v, u = np.mgrid[0:H, 0:H] / (H - 1)  # u along +x, v along +z
# The slope rises up +z, steepening toward the top
slope = 0.34 * v ** 1.3
# Where the cliff stands, wandering up the slope's right side
edge = 0.70 + 0.04 * np.sin(v * np.pi * 2.4 + 0.5) + 0.015 * np.sin(v * np.pi * 7.0)
# The cliff: 0.5 of the height over 0.08 of the width. At the scene's 120 m
# by 40 m that is 20 m up over 9.6 m, about 64 degrees, steepest mid-band
band = np.clip((u - edge) / 0.08, 0.0, 1.0)
cliff = 0.5 * band * band * (3 - 2 * band)
shelf = 0.05 * np.clip((u - edge - 0.08) / (1.0 - edge), 0.0, 1.0)
bumps = 0.010 * np.sin(u * 29.0 + 1.0) * np.sin(v * 21.0)
hm = np.clip(slope + cliff + shelf + bumps, 0.0, 1.0)
hm = (hm - hm.min()) / (hm.max() - hm.min())
Image.fromarray((hm * 65535.0 + 0.5).astype(np.uint16)).save(
    os.path.join(HERE, "height.png"), optimize=True
)

# --- the splat: powder, an ice chute, rock on the cliff --------------------
S = 128
sv, su = (np.mgrid[0:S, 0:S] + 0.5) / S
# The heightmap's slope at each splat texel, in the scene's metres
gz, gx = np.gradient(hm * 40.0, 120.0 / (H - 1))
steep = np.hypot(gx, gz)
ix = np.clip((su * (H - 1)).round().astype(int), 0, H - 1)
iz = np.clip((sv * (H - 1)).round().astype(int), 0, H - 1)
s = steep[iz, ix]
rock = np.clip((s - 0.9) / 0.5, 0.0, 1.0)  # 42 degrees to 55
# A frozen chute down the fall line, meandering, left of the cliff
centre = 0.40 + 0.06 * np.sin(sv * 6.0) + 0.02 * np.sin(sv * 15.0)
width = 0.06 + 0.025 * np.sin(sv * 5.0 + 1.0)
chute = np.clip(1.0 - np.abs(su - centre) / width, 0.0, 1.0)
chute = chute * chute * (3 - 2 * chute)
ice_w = chute * (1.0 - rock)
powder_w = (1.0 - rock) * (1.0 - chute)
splat = np.stack([powder_w, ice_w, rock, np.zeros_like(rock)], axis=-1)
img = (np.clip(splat, 0.0, 1.0) * 255.0 + 0.5).astype(np.uint8)
Image.fromarray(img, "RGBA").save(os.path.join(HERE, "splat.png"), optimize=True)

for name in ("powder.png", "ripples_normal.png", "ice.png", "strata.png", "height.png", "splat.png"):
    print(f"{name}: {os.path.getsize(os.path.join(HERE, name))} bytes")
