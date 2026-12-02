"""The fox example's textures (#1625): a dusk meadow and a red fox's parts,
drawn as soft vector shapes at four times their size and scaled down.

    python packages/rig-2d/examples/fox/textures/make_fox.py

Writes beside itself. The same bytes every run (no randomness without a
seed). Needs Pillow.
"""

import math
import random
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

HERE = Path(__file__).resolve().parent
SS = 4  # supersampling

FUR = (226, 115, 58)
FUR_DEEP = (176, 78, 38)
CREAM = (248, 230, 204)
SOCK = (52, 34, 34)
INK = (26, 16, 18)


def canvas(w, h):
    return Image.new("RGBA", (w * SS, h * SS), (0, 0, 0, 0))


def save(img, name, w, h):
    img.resize((w, h), Image.LANCZOS).save(HERE / name, optimize=True)


def scaled(points):
    return [(x * SS, y * SS) for x, y in points]


def torso():
    w, h = 256, 112
    img = canvas(w, h)
    body = Image.new("L", img.size, 0)
    d = ImageDraw.Draw(body)
    d.ellipse(scaled([(8, 10), (248, 104)]), fill=255)
    # Fur, deeper along the back
    fur = Image.new("RGBA", img.size, FUR + (255,))
    shade = Image.new("L", img.size, 0)
    ImageDraw.Draw(shade).ellipse(scaled([(0, -60), (256, 52)]), fill=150)
    shade = shade.filter(ImageFilter.GaussianBlur(10 * SS))
    fur.paste(Image.new("RGBA", img.size, FUR_DEEP + (255,)), (0, 0), shade)
    # The cream belly
    belly = Image.new("L", img.size, 0)
    ImageDraw.Draw(belly).ellipse(scaled([(40, 70), (236, 150)]), fill=255)
    belly = belly.filter(ImageFilter.GaussianBlur(4 * SS))
    fur.paste(Image.new("RGBA", img.size, CREAM + (255,)), (0, 0), belly)
    img.paste(fur, (0, 0), body)
    save(img, "torso.png", w, h)


def head():
    w, h = 160, 160
    img = canvas(w, h)
    d = ImageDraw.Draw(img)
    # The far ear, behind
    d.polygon(scaled([(50, 62), (46, 6), (82, 50)]), fill=FUR_DEEP + (255,))
    # Skull and snout
    d.ellipse(scaled([(26, 44), (104, 118)]), fill=FUR + (255,))
    d.polygon(scaled([(80, 58), (154, 92), (150, 100), (86, 114)]), fill=FUR + (255,))
    # Cream cheek and jaw
    d.polygon(scaled([(34, 98), (88, 92), (150, 100), (92, 120), (52, 120)]), fill=CREAM + (255,))
    # The near ear, its inside dark
    d.polygon(scaled([(64, 58), (72, 0), (100, 54)]), fill=FUR + (255,))
    d.polygon(scaled([(72, 50), (75, 16), (91, 50)]), fill=SOCK + (255,))
    # Nose and eye
    d.ellipse(scaled([(144, 88), (158, 100)]), fill=INK + (255,))
    d.ellipse(scaled([(88, 70), (100, 80)]), fill=INK + (255,))
    d.ellipse(scaled([(94, 71), (97, 74)]), fill=(255, 240, 220, 255))
    save(img, "head.png", w, h)


def leg(name, sock_from):
    w, h = 48, 160
    img = canvas(w, h)
    mask = Image.new("L", img.size, 0)
    md = ImageDraw.Draw(mask)
    md.rounded_rectangle(scaled([(6, 0), (42, 160)]), radius=18 * SS, fill=255)
    fill = Image.new("RGBA", img.size, FUR + (255,))
    if sock_from is not None:
        sock = Image.new("L", img.size, 0)
        ImageDraw.Draw(sock).rectangle(scaled([(0, sock_from), (48, 160)]), fill=255)
        sock = sock.filter(ImageFilter.GaussianBlur(6 * SS))
        fill.paste(Image.new("RGBA", img.size, SOCK + (255,)), (0, 0), sock)
    img.paste(fill, (0, 0), mask)
    save(img, name, w, h)


def tail():
    """Base on the left, its white tip on the right: the mesh's +X."""
    w, h = 256, 96
    img = canvas(w, h)
    mask = Image.new("L", img.size, 0)
    md = ImageDraw.Draw(mask)
    top, bottom = [], []
    for i in range(65):
        u = i / 64
        x = 2 + u * 250
        # Narrow at the root, full through the brush, a point at the tip
        r = 9 + 35 * math.sin(math.pi * u**1.3) ** 1.2
        k = min(1.0, max(0.0, (u - 0.86) / 0.14))
        r *= 1.0 - k * k * (3 - 2 * k) * 0.9
        top.append((x, 48 - r))
        bottom.append((x, 48 + r * 0.9))
    md.polygon(scaled(top + bottom[::-1]), fill=255)
    fill = Image.new("RGBA", img.size, FUR + (255,))
    tip = Image.new("L", img.size, 0)
    ImageDraw.Draw(tip).rectangle(scaled([(200, 0), (256, 96)]), fill=255)
    tip = tip.filter(ImageFilter.GaussianBlur(8 * SS))
    fill.paste(Image.new("RGBA", img.size, CREAM + (255,)), (0, 0), tip)
    under = Image.new("L", img.size, 0)
    ImageDraw.Draw(under).rectangle(scaled([(0, 62), (200, 96)]), fill=120)
    under = under.filter(ImageFilter.GaussianBlur(8 * SS))
    fill.paste(Image.new("RGBA", img.size, FUR_DEEP + (255,)), (0, 0), under)
    img.paste(fill, (0, 0), mask)
    save(img, "tail.png", w, h)


def sky():
    w, h = 8, 256
    img = Image.new("RGBA", (w, h))
    top, mid, low = (20, 22, 52), (84, 58, 104), (240, 150, 108)
    for y in range(h):
        t = y / (h - 1)
        a, b, k = (top, mid, t / 0.55) if t < 0.55 else (mid, low, (t - 0.55) / 0.45)
        c = tuple(round(a[i] + (b[i] - a[i]) * k) for i in range(3))
        for x in range(w):
            img.putpixel((x, y), c + (255,))
    img.save(HERE / "sky.png", optimize=True)


def hills(name, color, seed, height, rough):
    w, h = 512, 128
    img = canvas(w, h)
    d = ImageDraw.Draw(img)
    rng = random.Random(seed)
    phases = [rng.uniform(0, math.tau) for _ in range(3)]
    # Two clear rows at the foot: the sampler wraps, and an opaque bottom
    # row would draw a line along the ridge's top
    pts = [(0, 126)]
    for i in range(257):
        x = i * 2
        u = x / 512 * math.tau
        # Whole waves across the width, so two side by side meet
        y = height
        y += 14 * math.sin(u + phases[0])
        y += 8 * rough * math.sin(2 * u + phases[1])
        y += 4 * rough * math.sin(5 * u + phases[2])
        pts.append((x, 128 - y))
    pts.append((512, 126))
    d.polygon(scaled(pts), fill=color + (255,))
    save(img, name, w, h)


def ground():
    w, h = 8, 64
    img = Image.new("RGBA", (w, h))
    top, low = (40, 38, 70), (14, 14, 26)
    for y in range(h):
        t = min(1.0, y / 24)
        c = tuple(round(top[i] + (low[i] - top[i]) * t) for i in range(3))
        for x in range(w):
            img.putpixel((x, y), c + (255,))
    img.save(HERE / "ground.png", optimize=True)


def puff():
    w = 64
    img = Image.new("RGBA", (w, w), (0, 0, 0, 0))
    for y in range(w):
        for x in range(w):
            r = math.hypot(x - 31.5, y - 31.5) / 31.5
            a = max(0.0, 1.0 - r) ** 1.6
            img.putpixel((x, y), (236, 214, 190, round(a * 255)))
    img.save(HERE / "puff.png", optimize=True)


def moon():
    w = 96
    img = Image.new("RGBA", (w, w), (0, 0, 0, 0))
    for y in range(w):
        for x in range(w):
            r = math.hypot(x - 47.5, y - 47.5) / 47.5
            disc = 1.0 if r < 0.42 else max(0.0, 1.0 - (r - 0.42) / 0.02)
            glow = max(0.0, 1.0 - r) ** 2.4 * 0.45
            a = min(1.0, disc + glow)
            c = (255, 240, 214) if r < 0.44 else (250, 196, 160)
            img.putpixel((x, y), c + (round(a * 255),))
    img.save(HERE / "moon.png", optimize=True)


def tuft():
    w, h = 64, 48
    img = canvas(w, h)
    d = ImageDraw.Draw(img)
    rng = random.Random(7)
    for i in range(9):
        x = 8 + i * 6 + rng.uniform(-2, 2)
        lean = rng.uniform(-10, 10)
        tall = rng.uniform(26, 44)
        d.polygon(scaled([(x - 3, 46), (x + 3, 46), (x + lean, 46 - tall)]), fill=(18, 20, 36, 255))
    save(img, "tuft.png", w, h)


if __name__ == "__main__":
    torso()
    head()
    leg("thigh.png", None)
    leg("shin.png", 96)
    tail()
    sky()
    hills("hills_far.png", (58, 48, 92), 3, 70, 1.0)
    hills("hills_near.png", (34, 30, 62), 11, 44, 0.6)
    ground()
    puff()
    moon()
    tuft()
