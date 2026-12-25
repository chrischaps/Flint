"""The two wooden walkers of clip_fit.scene.toml (#2440).

    python packages/rig/goldens/scenes/make_walkers.py

`walker_tall.glb` carries a Walk. `walker_small.glb` has no clip: it is
another body with the same joints' names, a big head and short legs, listed
in another order and each turned another way at rest, so only a clip fitted
to it by name walks it. Standard library only; the bytes are the same each run.
"""

import json
import math
import struct
from pathlib import Path

HERE = Path(__file__).parent / "models"
X, Y, Z = (1, 0, 0), (0, 1, 0), (0, 0, 1)


def quat(axis, degrees):
    s = math.sin(math.radians(degrees) / 2)
    return (axis[0] * s, axis[1] * s, axis[2] * s, math.cos(math.radians(degrees) / 2))


def mul(a, b):
    ax, ay, az, aw = a
    bx, by, bz, bw = b
    return (
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    )


def inv(q):
    return (-q[0], -q[1], -q[2], q[3])


def turn(q, v):
    return mul(mul(q, (*v, 0)), inv(q))[:3]


def add(a, b, k=1):
    return tuple(p + q * k for p, q in zip(a, b))


def body(leg, trunk, arm, head, wide):
    """Joint: (parent, place). Leg, trunk and arm are lengths, head a radius."""
    ankle, hips = 0.075, 0.075 + leg
    neck = hips + trunk
    at = {
        "root": (None, (0, 0, 0)),
        "hips": ("root", (0, hips, 0)),
        "chest": ("hips", (0, hips + trunk * 0.45, 0)),
        "head": ("chest", (0, neck + 0.03, 0)),
    }
    for side, s in (("L", 1), ("R", -1)):
        at[f"thigh.{side}"] = ("hips", (s * wide * 0.5, hips - 0.02, 0))
        at[f"shin.{side}"] = (f"thigh.{side}", (s * wide * 0.52, ankle + leg * 0.48, 0.01))
        at[f"foot.{side}"] = (f"shin.{side}", (s * wide * 0.54, ankle, 0))
        at[f"arm.{side}"] = ("chest", (s * wide * 1.05, neck - 0.05, 0))
        at[f"forearm.{side}"] = (f"arm.{side}", (s * wide * 1.35, neck - 0.05 - arm * 0.5, 0))
    return at


def turned(a, b, profile, sides=9):
    """A piece turned on a lathe from `a` to `b`: (how far along, radius)."""
    along = add(b, a, -1)
    length = math.sqrt(sum(c * c for c in along))
    d = tuple(c / length for c in along)
    u = (1, 0, 0) if abs(d[0]) < 0.8 else (0, 0, 1)
    k = sum(p * q for p, q in zip(u, d))
    u = add(u, d, -k)
    n = math.sqrt(sum(c * c for c in u))
    u = tuple(c / n for c in u)
    w = (d[1] * u[2] - d[2] * u[1], d[2] * u[0] - d[0] * u[2], d[0] * u[1] - d[1] * u[0])
    points, normals, faces = [], [], []
    for i, (t, r) in enumerate(profile):
        before, after = profile[max(i - 1, 0)], profile[min(i + 1, len(profile) - 1)]
        dt, dr = (after[0] - before[0]) * length, after[1] - before[1]
        size = math.hypot(dt, dr) or 1
        for j in range(sides):
            c, s = math.cos(math.tau * j / sides), math.sin(math.tau * j / sides)
            out = tuple(p * c + q * s for p, q in zip(u, w))
            points.append(add(add(a, d, t * length), out, r))
            if r < 1e-6:
                normals.append(d if i else tuple(-v for v in d))
            else:
                normals.append(tuple(o * dt / size - v * dr / size for o, v in zip(out, d)))
    for i in range(len(profile) - 1):
        for j in range(sides):
            p, q = i * sides + j, i * sides + (j + 1) % sides
            faces += [(p, q, q + sides), (p, q + sides, p + sides)]
    return points, normals, faces


def limb(r0, r1):
    """A round-ended piece, fuller near its top."""
    return [(0, 0), (0.03, r0 * 0.75), (0.12, r0), (0.85, r1), (0.97, r1 * 0.75), (1, 0)]


def ball(r):
    return [((1 - math.cos(a)) / 2, r * math.sin(a)) for a in (math.pi * i / 7 for i in range(8))]


def pieces(at, head, wide):
    p = {name: place for name, (_, place) in at.items()}
    yield "hips", turned(add(p["hips"], (0, -0.07, 0)), add(p["chest"], (0, -0.03, 0)), limb(wide * 0.8, wide * 0.5))
    yield "chest", turned(add(p["chest"], (0, -0.06, 0)), add(p["head"], (0, -0.03, 0)), limb(wide * 0.72, wide * 0.85))
    yield "chest", turned(add(p["head"], (0, -0.06, 0)), add(p["head"], (0, 0.04, 0)), limb(wide * 0.25, wide * 0.25))
    yield "head", turned(p["head"], add(p["head"], (0, head * 2.3, 0)), ball(head))
    for s in "LR":
        out = 0.05 if s == "L" else -0.05
        yield f"thigh.{s}", turned(p[f"thigh.{s}"], p[f"shin.{s}"], limb(0.062, 0.045))
        yield f"shin.{s}", turned(p[f"shin.{s}"], p[f"foot.{s}"], limb(0.048, 0.032))
        heel, toe = add(p[f"foot.{s}"], (0, -0.04, -0.06)), add(p[f"foot.{s}"], (0, -0.04, 0.15))
        yield f"foot.{s}", turned(heel, toe, limb(0.035, 0.035))
        yield f"arm.{s}", turned(p[f"arm.{s}"], p[f"forearm.{s}"], limb(0.045, 0.035))
        drop = p[f"arm.{s}"][1] - p[f"forearm.{s}"][1]
        hand = add(p[f"forearm.{s}"], (out * 0.3, -drop * 1.25, 0.03))
        yield f"forearm.{s}", turned(p[f"forearm.{s}"], hand, limb(0.037, 0.034))


def rest(at, order, roll):
    """Each joint's own turn and place, and its turn in the model's axes."""
    axes = (Y, Z, X)
    whole = {n: quat(axes[i % 3], roll * (i % 5 + 1)) for i, n in enumerate(at)}
    local = {}
    for name, (parent, place) in at.items():
        up = whole[parent] if parent else (0, 0, 0, 1)
        base = at[parent][1] if parent else (0, 0, 0)
        local[name] = (turn(inv(up), add(place, base, -1)), mul(inv(up), whole[name]))
    return [(n, at[n][0], *local[n], whole[n]) for n in order]


def walk(at, joints, keys=17):
    """A stride a second: turns from rest in the model's axes, the hips set so
    the lower foot is on the ground at every key."""
    whole = {j[0]: j[4] for j in joints}

    def leg(phase):
        s, c = math.sin(math.tau * phase), math.cos(math.tau * phase)
        return -26 * s, 12 + 34 * max(0.0, c) ** 1.5

    frames = []
    for k in range(keys):
        t = k / (keys - 1)
        swing = math.sin(math.tau * t)
        turns = {
            "hips": quat(Y, 6 * swing),
            "chest": quat(Y, -12 * swing),
            "head": quat(Y, 6 * swing),
        }
        low = []
        for side, phase in (("L", t), ("R", t + 0.5)):
            hip, knee = leg(phase)
            turns[f"thigh.{side}"] = quat(X, hip)
            turns[f"shin.{side}"] = quat(X, knee)
            turns[f"foot.{side}"] = quat(X, -(hip + knee) * 0.85)
            turns[f"arm.{side}"] = quat(X, 24 * math.sin(math.tau * phase))
            turns[f"forearm.{side}"] = quat(X, -22)
            p, q = quat(X, hip), quat(X, hip + knee)
            thigh = add(at[f"shin.{side}"][1], at[f"thigh.{side}"][1], -1)
            shin = add(at[f"foot.{side}"][1], at[f"shin.{side}"][1], -1)
            low.append(turn(p, thigh)[1] + turn(q, shin)[1] - thigh[1] - shin[1])
        frames.append((t, turns, -min(low)))
    parents = {j[0]: j[1] for j in joints}
    out = {}
    for name in whole:
        if name == "root":
            continue
        up = whole[parents[name]]
        out[name] = [mul(mul(inv(up), f[1][name]), whole[name]) for f in frames]
    up = whole["root"]
    hips = [turn(inv(up), add(at["hips"][1], (0, f[2], 0))) for f in frames]
    return [f[0] for f in frames], out, hips


def write(path, at, order, roll, head, wide, colour, with_walk):
    joints = rest(at, order, roll)
    index = {j[0]: i for i, j in enumerate(joints)}
    data, views, accessors = bytearray(), [], []

    def put(rows, fmt, kind, component, **more):
        while len(data) % 4:
            data.append(0)
        start = len(data)
        for row in rows:
            data.extend(struct.pack("<" + fmt, *row))
        views.append({"buffer": 0, "byteOffset": start, "byteLength": len(data) - start})
        accessors.append(
            {"bufferView": len(views) - 1, "componentType": component, "count": len(rows), "type": kind, **more}
        )
        return len(accessors) - 1

    points, normals, bones, faces = [], [], [], []
    for joint, (p, n, f) in pieces(at, head, wide):
        faces += [tuple(i + len(points) for i in t) for t in f]
        points += p
        normals += n
        bones += [(index[joint], 0, 0, 0)] * len(p)
    low = [min(p[c] for p in points) for c in range(3)]
    high = [max(p[c] for p in points) for c in range(3)]
    primitive = {
        "attributes": {
            "POSITION": put(points, "3f", "VEC3", 5126, min=low, max=high),
            "NORMAL": put(normals, "3f", "VEC3", 5126),
            "JOINTS_0": put(bones, "4B", "VEC4", 5121),
            "WEIGHTS_0": put([(255, 0, 0, 0)] * len(points), "4B", "VEC4", 5121, normalized=True),
        },
        "indices": put([(i,) for t in faces for i in t], "H", "SCALAR", 5123),
        "material": 0,
    }
    binds = []
    for name, *_, whole in joints:
        q = inv(whole)
        columns = [turn(q, axis) for axis in (X, Y, Z)]
        moved = turn(q, tuple(-c for c in at[name][1]))
        binds.append([v for c in columns for v in (*c, 0)] + [*moved, 1])
    nodes = []
    for name, _, place, q, _ in joints:
        node = {"name": name, "translation": place, "rotation": q}
        below = [index[j[0]] for j in joints if j[1] == name]
        nodes.append({**node, "children": below} if below else node)
    nodes.append({"name": "walker", "mesh": 0, "skin": 0})
    gltf = {
        "asset": {"version": "2.0", "generator": "make_walkers.py"},
        "scene": 0,
        "scenes": [{"nodes": [index["root"], len(joints)]}],
        "nodes": nodes,
        "meshes": [{"name": "walker", "primitives": [primitive]}],
        "skins": [
            {
                "joints": list(range(len(joints))),
                "skeleton": index["root"],
                "inverseBindMatrices": put(binds, "16f", "MAT4", 5126),
            }
        ],
        "materials": [
            {"name": "wood", "pbrMetallicRoughness": {"baseColorFactor": colour, "metallicFactor": 0, "roughnessFactor": 0.55}}
        ],
    }
    if with_walk:
        times, turns, hips = walk(at, joints)
        clock = put([(t,) for t in times], "f", "SCALAR", 5126, min=[times[0]], max=[times[-1]])
        samplers = [{"input": clock, "output": put(hips, "3f", "VEC3", 5126)}]
        channels = [{"sampler": 0, "target": {"node": index["hips"], "path": "translation"}}]
        for name, keys in turns.items():
            samplers.append({"input": clock, "output": put(keys, "4f", "VEC4", 5126)})
            channels.append({"sampler": len(samplers) - 1, "target": {"node": index[name], "path": "rotation"}})
        gltf["animations"] = [{"name": "Walk", "samplers": samplers, "channels": channels}]
    while len(data) % 4:
        data.append(0)
    gltf |= {"bufferViews": views, "accessors": accessors, "buffers": [{"byteLength": len(data)}]}
    text = json.dumps(gltf, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 4)
    path.parent.mkdir(exist_ok=True)
    path.write_bytes(
        struct.pack("<4sII", b"glTF", 2, 28 + len(text) + len(data))
        + struct.pack("<I4s", len(text), b"JSON")
        + text
        + struct.pack("<I4s", len(data), b"BIN\0")
        + data
    )
    print(path.name, path.stat().st_size, "bytes")


tall = body(leg=0.86, trunk=0.50, arm=0.62, head=0.105, wide=0.17)
write(HERE / "walker_tall.glb", tall, list(tall), 0, 0.105, 0.17, [0.62, 0.36, 0.17, 1], True)
small = body(leg=0.40, trunk=0.31, arm=0.34, head=0.125, wide=0.13)
order = ["root", "hips", *(f"{p}.{s}" for s in "RL" for p in ("thigh", "shin", "foot")), "chest"]
order += [*(f"{p}.{s}" for s in "RL" for p in ("arm", "forearm")), "head"]
write(HERE / "walker_small.glb", small, order, 25, 0.125, 0.13, [0.80, 0.55, 0.26, 1], False)
