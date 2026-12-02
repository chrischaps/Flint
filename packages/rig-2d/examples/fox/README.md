# The Fox at Dusk

The rig-2d package's example (#1625): a red fox trots through a meadow under
a low moon. It eases from a walk into a run and back every twelve seconds,
and a puff of dust lifts at each footfall.

![The fox a third of the way into its walk](../../goldens/rig-2d-fox.png)

## What it shows

- **A cutout rig.** `fox` is the root (`cutout`, `animator`). The `bone`
  entities under it (body, head, a thigh and a shin for each leg, three
  tail bones) are its skeleton, and each bone's transform in the scene is
  its setup pose. The sprite parts are children of the bones, so the pose
  the clips write onto the bones turns them.
- **Two clips blended.** `fox.cutout.toml` holds a `walk` and a `run`, one
  second a cycle each. The animator plays the walk, with the run on an
  override layer. `scripts/fox.rhai` sets that layer's weight
  (`set_anim_layer_weight`) and the speed of both clips (`set_anim_speed`).
  The two clips stay in step, so the legs blend joint by joint at any
  weight.
- **A cue on a footstep.** The walk has a `footstep` event at each
  forefoot's landing. The script hears each one as
  `on_animation_event("walk", "footstep")`, lifts a dust puff at whichever
  forefoot is lower, and logs it.
- **A mesh-deform tail.** `tail` is one `sprite_mesh` skinned to
  `tail_1`, `tail_2` and `tail_3`. The bones' own turns curl it, and the
  clips sway it. Each joint blends across a fifth of the tail's length, so
  it bends instead of cracking.

## Files

- `fox.scene.toml`: the meadow and the fox.
- `fox.cutout.toml`: the clips, written by `make_clips.py` from a few
  poses a leg (`python packages/rig-2d/examples/fox/make_clips.py`).
- `scripts/fox.rhai`: the pace, the scrolling meadow and the dust.
- `textures/`: the fox's parts and the meadow, drawn by
  `textures/make_fox.py` (Pillow).
- `playtests/trot.input`: three footsteps, two at a walk and one at the
  top of the run.

```bash
flint play packages/rig-2d/examples/fox/fox.scene.toml
flint render packages/rig-2d/examples/fox/fox.scene.toml --anim-time 0.3 -o fox.png
flint playtest packages/rig-2d/examples/fox/fox.scene.toml \
  --input-script packages/rig-2d/examples/fox/playtests/trot.input
```
