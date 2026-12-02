"""The fox's clips (#1625): writes fox.cutout.toml beside itself.

Each leg's few authored poses (degrees from the setup pose) are one cycle,
sampled as a periodic Catmull-Rom spline at each leg's own phase into dense
linear keys, so every loop closes on itself and no key holds still.

    python packages/rig-2d/examples/fox/make_clips.py
"""

from pathlib import Path

HERE = Path(__file__).resolve().parent

HEADER = """# The fox's clips (#1625): a walk and a run, one second a cycle each so the
# run, on an override layer over the walk, stays in step with it whatever
# its weight. Each key turns a bone from its setup pose (fox.scene.toml) in
# degrees about Z, or moves it (`translate`, added). A footstep is a
# forefoot landing: the near at 0 of the walk, the far at 0.5.
#
# Written by make_clips.py from a few poses a leg: edit them there.
#
#   python packages/rig-2d/examples/fox/make_clips.py

"""

N = 20
def periodic(keys, phase=0.0):
    pts = sorted((t % 1.0, v) for t, v in keys if t < 1.0)
    n = len(pts)
    def at(t):
        t = round((t - phase) % 1.0, 9) % 1.0
        i = max(j for j in range(n) if pts[j][0] <= t + 1e-12) if t >= pts[0][0] else n - 1
        t0, v0 = pts[i]
        t1, v1 = pts[(i + 1) % n]
        tm, vm = pts[(i - 1) % n]
        t2, v2 = pts[(i + 2) % n]
        span = (t1 - t0) % 1.0 or 1.0
        u = ((t - t0) % 1.0) / span
        # Catmull-Rom with uneven spacing: tangents from neighbours
        d0 = (v1 - vm) / (((t1 - tm) % 1.0) or 1.0) * span
        d1 = (v2 - v0) / (((t2 - t0) % 1.0) or 1.0) * span
        h00 = 2*u**3 - 3*u**2 + 1; h10 = u**3 - 2*u**2 + u; h01 = -2*u**3 + 3*u**2; h11 = u**3 - u**2
        return h00*v0 + h10*d0 + h01*v1 + h11*d1
    return [(round(i / N, 3), round(at(i / N), 2)) for i in range(N + 1)]
def fmt(keys):
    return "[" + ", ".join(f"[{t:g}, {v:g}]" for t, v in keys) + "]"
def fmt2(keys):
    return "[" + ", ".join(f"[{t:g}, {x:g}, {y:g}]" for t, (x, y) in keys) + "]"

front_thigh_walk = [(0, 20), (0.5, -20), (1, 20)]
front_shin_walk = [(0, 0), (0.45, -4), (0.7, -48), (0.9, -12), (1, 0)]
back_thigh_walk = [(0, 16), (0.5, -22), (1, 16)]
back_shin_walk = [(0, 0), (0.45, 6), (0.7, 46), (0.9, 12), (1, 0)]
front_thigh_run = [(0, 42), (0.45, -40), (1, 42)]
front_shin_run = [(0, -4), (0.4, -10), (0.65, -78), (0.88, -20), (1, -4)]
back_thigh_run = [(0, 34), (0.45, -40), (1, 34)]
back_shin_run = [(0, 0), (0.4, 10), (0.65, 72), (0.88, 18), (1, 0)]

out = []
def clip(name, legs, phases, body_rot, body_y, head_rot, tails, events):
    out.append(f"[clip.{name}]")
    out.append("duration = 1.0")
    out.append('interpolation = "linear"')
    out.append("events = [" + ", ".join(f'{{ time = {t:g}, name = "footstep" }}' for t in events) + "]")
    out.append("")
    for (bone, keys), ph in zip(legs, phases):
        out.append(f"[clip.{name}.bones.{bone}]")
        out.append(f"rotate = {fmt(periodic(keys, ph))}")
        out.append("")
    out.append(f"[clip.{name}.bones.body]")
    out.append(f"rotate = {fmt(periodic(body_rot))}")
    ys = periodic([(t, y) for t, (x, y) in body_y])
    out.append(f"translate = {fmt2([(t, (0, y)) for t, y in ys])}")
    out.append("")
    out.append(f"[clip.{name}.bones.head]")
    out.append(f"rotate = {fmt(periodic(head_rot))}")
    out.append("")
    for bone, keys in tails:
        out.append(f"[clip.{name}.bones.{bone}]")
        out.append(f"rotate = {fmt(periodic(keys))}")
        out.append("")

walk_legs = [("front_near_thigh", front_thigh_walk), ("front_near_shin", front_shin_walk),
             ("front_far_thigh", front_thigh_walk), ("front_far_shin", front_shin_walk),
             ("back_near_thigh", back_thigh_walk), ("back_near_shin", back_shin_walk),
             ("back_far_thigh", back_thigh_walk), ("back_far_shin", back_shin_walk)]
# front near lands at 0, far at 0.5; the hinds a quarter before their fores
clip("walk", walk_legs, [0, 0, 0.5, 0.5, 0.75 - 1 + 1, 0.75, 0.25, 0.25],
     [(0, 0), (0.25, 1.5), (0.5, 0), (0.75, 1.5), (1, 0)],
     [(0, (0, 0)), (0.25, (0, 0.045)), (0.5, (0, 0)), (0.75, (0, 0.045)), (1, (0, 0))],
     [(0, 1), (0.25, -2.5), (0.5, 1), (0.75, -2.5), (1, 1)],
     [("tail_1", [(0, 4), (0.5, -4), (1, 4)]),
      ("tail_2", [(0, 3), (0.15, 6), (0.65, -6), (1, 3)]),
      ("tail_3", [(0, -2), (0.3, 9), (0.8, -9), (1, -2)])],
     [0.0, 0.5])
run_legs = [(b.replace("walk", ""), k) for b, k in [
    ("front_near_thigh", front_thigh_run), ("front_near_shin", front_shin_run),
    ("front_far_thigh", front_thigh_run), ("front_far_shin", front_shin_run),
    ("back_near_thigh", back_thigh_run), ("back_near_shin", back_shin_run),
    ("back_far_thigh", back_thigh_run), ("back_far_shin", back_shin_run)]]
clip("run", run_legs, [0, 0, 0.12, 0.12, 0.5, 0.5, 0.62, 0.62],
     [(0, -6), (0.25, 0), (0.5, 5), (0.75, 0), (1, -6)],
     [(0, (0, 0.02)), (0.25, (0, 0.18)), (0.5, (0, 0.02)), (0.75, (0, 0.13)), (1, (0, 0.02))],
     [(0, 5), (0.25, 0), (0.5, -4), (0.75, 0), (1, 5)],
     [("tail_1", [(0, -12), (0.5, -4), (1, -12)]),
      ("tail_2", [(0, 9), (0.2, 13), (0.7, 5), (1, 9)]),
      ("tail_3", [(0, 8), (0.35, 14), (0.85, 4), (1, 8)])],
     [0.0, 0.5])
(HERE / "fox.cutout.toml").write_text(HEADER + "\n".join(out) + "\n", newline="\n")
