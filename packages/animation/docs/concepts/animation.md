# Animation

> **Package:** `animation`, a standard package: every game has it, with the `animator` component and the `animation` and `tween` script modules, unless its `[packages]` writes `animation = false`. The `rig` package, standard too and requiring it, has `skeleton`, `ik_two_bone` and `bone_probe`: skeletons, node clips, layers, IK and the model previewer (`rig = false` leaves them out, as a 2D game does). Sprite-sheet clips are the `flipbook` package's, which requires it as well ([2D Sprites](sprites-2d.md), [Packages](packages.md)).

Animation moves things over time: a door that swings from a clip written in TOML, a character that walks from a glTF rig, a light a script fades. You want it for anything that should play back the same way every time, rather than be pushed around by physics or by a script each frame.

Flint's animation system provides two tiers of animation: **property tweens** for simple transform animations defined in TOML, through the `animation` package's `flint-animation` crate, and **skeletal animation** for character rigs imported from glTF files with GPU vertex skinning, through the `rig` package's `flint-rig`. Both play on one clock: the rig's skeletal and node clips are clip kinds on the core's seam, run after property clips and sequences each frame.

| On this page | |
|---|---|
| [One clock, one frame](#one-clock-one-frame) | What runs in what order each frame |
| [Tier 1: Property Animation](#tier-1-property-animation) | `.anim.toml` clips, tracks, events, attaching one |
| [Tier 2: Skeletal Animation](#tier-2-skeletal-animation) | glTF rigs, [crossfades](#crossfade-blending), [layers](#animation-layers), [sequences](#sequences) |
| [Two-Bone IK](#two-bone-ik) | Pinning a two-segment chain to a target |
| [Animator Schema](#animator-schema) | Every field of the `animator` component |
| [Architecture](#architecture) | The types behind it |
| [Scripting Integration](#scripting-integration) | The script functions and callbacks |

## One clock, one frame

Every clip, whatever it drives, is advanced by the same `animator` rules on the same clock, at fixed places in the frame. The `animation` package listens at three of the player's [stages](../architecture/frame.md#the-stages-of-tick):

```mermaid
flowchart TB
    tw{{"Tweens stage"}} --> t1["field tweens move on<br/>(a script's tween calls)"]
    t1 -. "later in the frame, after the frame's sound" .-> an{{"Animate stage"}}
    an --> p["property clips<br/>(.anim.toml)"]
    p --> s["sequences<br/>write animator fields"]
    s --> k1["skeletal clips<br/>(rig)"]
    k1 --> k2["cutout clips<br/>(rig-2d)"]
    k2 --> k3["node clips<br/>(rig)"]
    k3 --> k4["flipbook clips<br/>(flipbook)"]
    k4 --> sc["scripts hear on_animation_event,<br/>then on_animation_end,<br/>then on_sequence_cue"]
    sc --> po{{"Pose stage"}}
    po --> up["bone matrices go to the GPU"]
    up --> pr["bone probes, then two-bone IK<br/>(rig)"]
    class tw,an,po kernel
    class t1,p,s,k1,k2,k3,k4,sc,pr pkg
    class up gpu
```

<p class="diagram-key"><span class="kernel">a stage of the frame</span><span class="pkg">a package's work</span><span class="gpu">GPU work</span></p>

- **Tweens.** A script's `tween(entity, path, target, seconds)` eases one component field. Field tweens move on here, and stop while a game state pauses scripts.
- **Animate.** Property clips step first, then sequences, so what a sequence writes to an `animator` is seen the same frame by the clip kinds that follow. A clip kind is what another package plays on this clock. Each runs at a fixed slot whatever order the packages were registered in: the rig's skeletal clips, `rig-2d`'s cutout clips, the rig's node clips, then the flipbook's sprite-sheet clips. Scripts then hear the frame's clip events, the one-shots that ended and the sequence cues, in that order. A game state that pauses the `animation` policy skips this stage.
- **Pose.** The bone matrices the kinds computed go to the GPU, then the rig publishes [bone probes](#two-bone-ik) and solves two-bone IK. That makes IK the last writer of transforms the renderer sees.

A game without `rig` or `flipbook` has no such kind and the rest runs unchanged. A capture such as `flint render` runs neither `Animate` nor `Pose`: it poses the scene at the time `--anim-time` names ([A capture is the same frame](../architecture/frame.md#a-capture-is-the-same-frame)).

## Tier 1: Property Animation

Property animations are the simplest form --- animate any transform property (position, rotation, scale) or any component field, in its own type, over time using keyframes. No 3D modeling tool required; clips are defined entirely in TOML.

### Animation Clips

Clips are `.anim.toml` files in an `animations/` directory the scene can see ([where the engine looks](assets.md#where-the-engine-looks-for-a-file)); the demos' are in [`flint-examples/animations/`](https://github.com/chrischaps/flint-examples/tree/main/animations):

```toml
# animations/door_swing.anim.toml
name = "door_swing"
duration = 0.8

[[tracks]]
interpolation = "Linear"

[tracks.target]
type = "Rotation"

[[tracks.keyframes]]
time = 0.0
value = [0.0, 0.0, 0.0]

[[tracks.keyframes]]
time = 0.8
value = [0.0, 90.0, 0.0]

[[events]]
time = 0.0
event_name = "door_creak"
```

### Interpolation Modes

| Mode | Behavior |
|------|----------|
| **Step** | Jumps instantly to the next keyframe value |
| **Linear** | Linearly interpolates between keyframes |
| **CubicSpline** | Smooth interpolation with in/out tangents (matches glTF spec); a key without tangents is flat there, so it eases in and out |

### Track Targets

Each track animates a specific property:

| Target | Description |
|--------|-------------|
| `Position` | Entity position `[x, y, z]` |
| `Rotation` | Entity rotation in euler degrees `[x, y, z]` |
| `Scale` | Entity scale `[x, y, z]` |
| `CustomFloat` | Any numeric component field (specify `component` and `field`); keys are numbers, or `[v, 0, 0]` as older files wrote them |
| `Field` | Any component field in its own type (specify `component`, `field` and `kind`) |

A `Field` track writes the field as the type its `kind` names: `float`, `vec2`, `vec3` and `vec4` blend between keys, while `int`, `bool` and `string` step, holding each key until the next whatever the track's interpolation, since none has a value half way between two keys. So a cutout character's draw order and its attachment swaps are clips too:

```toml
# animations/grab.anim.toml: the hand comes to the front, then closes
name = "grab"
duration = 1.5

[[tracks]]
target = { type = "Field", component = "sprite", field = "layer", kind = "int" }
keyframes = [{ time = 0.0, value = 1 }, { time = 0.5, value = 4 }]

[[tracks]]
target = { type = "Field", component = "sprite", field = "texture", kind = "string" }
keyframes = [{ time = 0.0, value = "hand_open.png" }, { time = 1.0, value = "hand_fist.png" }]
```

A key whose value isn't its track's type fails the clip's load, naming the key. Property, node and skeletal clips all sample through one keyframe track in the core (`flint_animation::track`), so a quaternion slerps and a cubic key reads its tangents the same way wherever the clip came from.

### Animation Events

A clip's `[[events]]` name moments in it --- a door's creak, a footstep, the frame to spawn a puff of dust. When a playing clip passes one, the entity's script hears `on_animation_event(clip, event)`:

```rust
// scripts/door.rhai
fn on_animation_event(clip, event) {
    if event == "door_creak" {
        play_sound("creak");
    }
}
```

Each event is heard once a pass, on the frame the clip reaches its time: a looping clip says it once a loop (the one at `0.0` as each loop starts, one just before the seam on the frame that wraps), a one-shot says one at its very end before `on_animation_end`, a clip played backwards (negative `speed`) passes its events in reverse, and a paused clip says nothing. A step long enough to pass several events says them in the order it met them. A [flipbook](sprites-2d.md#frame-events) frame can carry an `event` too, heard through the same callback.

### Attaching an Animation

Add an `animator` component to any entity in your scene:

```toml
[entities.platform]
archetype = "furniture"

[entities.platform.transform]
position = [2.0, 0.5, 3.0]

[entities.platform.animator]
clip = "platform_bob"
autoplay = true
loop = true
speed = 1.0
```

The animation system scans for `.anim.toml` files at startup and matches clip names to `animator` components.

## Tier 2: Skeletal Animation

> **Package:** `rig`, a standard package that requires `animation`: the `skeleton` component, skeletal and node clips from glTF, layers and crossfades composed joint by joint, and the model previewer.

For characters and complex articulated meshes, skeletal animation imports bone hierarchies from glTF files and drives them with GPU vertex skinning.

### Pipeline

```mermaid
flowchart TB
    glb["a glTF file (.glb)<br/>skin: joint hierarchy, inverse bind matrices<br/>mesh: positions, normals, UVs, joint indices and weights<br/>animations: translation, rotation and scale channels per joint"]
    glb --> imp["flint-import<br/>extracts the skeleton, the clips, the skinned vertices"]
    imp --> ev["flint-rig, each frame<br/>samples the clips into local joint poses"]
    ev --> mat["walks the bone hierarchy,<br/>multiplies by the inverse bind matrices"]
    mat --> buf["bone matrices, in a storage buffer<br/>each entity owns"]
    buf --> vs["the skinned vertex shader<br/>moves each vertex by its weighted bones"]
    class glb file
    class imp kernel
    class ev,mat pkg
    class buf,vs gpu
```

<p class="diagram-key"><span class="file">a file</span><span class="kernel">the kernel</span><span class="pkg">the rig package</span><span class="gpu">GPU work</span></p>

### How It Works

1. **Import** --- `flint-import` extracts the skeleton (joint hierarchy, inverse bind matrices) and animation clips (per-joint keyframe channels) from glTF files
2. **Evaluate** --- each frame, `flint-rig` samples the current clip time to produce local joint poses, walks the bone hierarchy to compute global transforms, and multiplies by inverse bind matrices to get final bone matrices
3. **Render** --- bone matrices are uploaded to a per-entity GPU storage buffer by the rig's own render half (a game with `rig = false` links no skinned pipeline). The skinned vertex shader transforms each vertex by its weighted bone influences. Because each entity owns its buffer, two entities instancing the same skinned asset animate independently: a crowd of the same model no longer shows whichever skeleton uploaded last.

The importer handles all three glTF interpolation modes. `CUBICSPLINE` samplers store three outputs per timestamp (`in_tangent`, `value`, `out_tangent`) and are consumed as triples; a sampler with fewer than `3 x timestamps` outputs warns and degrades to `LINEAR`. Rotation tracks are also made hemisphere-continuous at clip load: Blender exports adjacent keys as `q` then `-q` on large joint rotations, and the Hermite curve between them would collapse through zero and snap the joint. Such keys (value and both tangents) are negated so the curve stays on one side of the sphere.

A clip starts at its first key. glTF keys need not begin at 0: Blender writes frame N at N / fps, so an action on frames 1 to 250 (every Mixamo clip that went through Blender) has its first key at 1/30 s. Played from 0, the sampler clamped to that first key, so the first frame of a capture held still while physics moved, and every loop paused for a frame on its seam. At load every track of a clip moves back by the clip's earliest key, as Blender's "slide to zero" export would write it, and `duration` runs from the first key to the last. The tracks keep their places relative to each other, and the joint and node halves of one glTF animation move together. A clip that deliberately waits before its first key loses the wait: key a still pose at 0 to keep one.

### Skinned Vertices

Skeletal meshes use a separate `SkinnedVertex` type with 6 attributes (vs. 4 for static geometry), avoiding 32 bytes of wasted bone data on every static vertex in the scene:

| Attribute | Type | Description |
|-----------|------|-------------|
| `position` | vec3 | Vertex position |
| `normal` | vec3 | Vertex normal |
| `color` | vec4 | Vertex color |
| `uv` | vec2 | Texture coordinates |
| `joint_indices` | uvec4 | Indices of 4 influencing bones |
| `joint_weights` | vec4 | Weights for each bone (sum to 1.0) |

### One Clip, Many Bodies

A clip plays on any model whose joints have the same names, and is fitted to it. Give a tall character a `Walk`, and a child with no clip of its own walks too, by naming it:

```toml
[entities.child.model]
asset = "child"            # a file with a skeleton and no animations

[entities.child.skeleton]

[entities.child.animator]
clip = "Walk"              # from the tall character's file, which the scene also loads
playing = true
loop = true
```

![The tall walker's clip on both walkers: before, the small one hangs in the air in a knot; fitted, it walks beside the other](../images/clip-fit.png)

*Left, the keys as they were written. Right, fitted.*

A clip's keys are poses on the skeleton it was made for, so its rest and its height are in them. Fitting takes those out and puts the new body's in:

- **Joints are matched by name**, whatever order each file lists them in.
- **A joint turns as far from its rest as it did on the clip's model**, about the same directions in the model's own space, so it doesn't matter how each joint is rolled. The two should rest in the same pose: a clip made on a T-pose, played on a model that rests in an A-pose, holds the arms too low by the difference.
- **What moves, moves in proportion.** The hips' bob and sway are scaled by how high the hips stand, which keeps the feet on the ground. The hips are found as the first joint above the ground that the body branches from.

A model playing its own clips, or those of a model with the same skeleton, plays them exactly as they were written. Fitting is done once for each clip and body, the first time it is asked for, so crossfades and layers cost what they always did.

Feet stay on the ground because legs are alike in shape. A hand that has to reach a particular thing, a rail or a lantern, will be a few centimetres off on a body with other arms: hold it there with [`ik_skin`](#on-a-skins-joints).

A shorter body takes shorter strides, so it covers less ground a second. `clip_size(id)` is how much taller the entity stands than the model its clip was made for, 1 for its own; multiply the speed by it and the feet don't slide:

```rhai
let speed = 1.4 * clip_size(self_entity());   // the walk was made for 1.4 m/s
```

A joint the clip moves and the model hasn't got is left out, and said once as an `unknown-joint` warning. If the model has none of the clip's joints, the clip can't be fitted: it plays by the joints' places in the list, and the warning says so.

### Crossfade Blending

Smooth transitions between skeletal clips (e.g., idle to walk) use crossfade blending controlled by the `animator` component:

```toml
[entities.character.animator]
clip = "idle"
playing = true
loop = true
blend_target = "walk"      # Crossfade into this clip
blend_duration = 0.3       # Over 0.3 seconds
blend_easing = "ease_in_out"  # How the weight moves (omit = linear)
```

Blending uses slerp for rotation quaternions and lerp for translation/scale, producing smooth pose interpolation.

The crossfade's weight climbs from the old clip to the new one as
`blend_easing` says: `"linear"` (the default, and what an animator that
doesn't write it gets), `"smooth"`, `"ease_in"`, `"ease_out"` or
`"ease_in_out"`, the engine's one set of easings (#734, #1248). Only the
weight is eased; the new clip's own time runs at its speed from the start of
the fade, and the fade lands at `blend_duration` whatever the easing.
`blend_easing` is read when a crossfade starts and stays written, so it is a
dial: `blend_to(entity, clip, seconds, easing)` and a sequence's `blend` step
with an `easing` write it, and later crossfades that name none ease the same
way.

**The engine clears `blend_target` when the crossfade completes.** It is a
request, not a state — once the fade lands, the field is retired and the clip
you faded into becomes the plain `clip`. Scripts must not treat a non-empty
`blend_target` as "currently blending to X" beyond the fade, and must not
re-assert it every frame: a target that never retires re-arms its own crossfade
forever, and the clip plays only its first `blend_duration` seconds on loop.

Calling `blend_to` with the clip that is **already playing** is a deliberate
restart, not a no-op. That is what lets a held key chain discrete steps —
each press re-triggers the same clip from the top.

> `flint edit <model.glb>` plays clips directly and never goes through the
> blend path, so a clip that previews correctly can still be broken in play.
> Verify crossfades in `flint play`.

### Animation Layers

Layers run extra clips on their own clocks and compose them onto the base
pose, **in array order, after any crossfade**. Each layer has a weight, a
mode, and an optional bone mask:

```toml
[entities.starthing.animator]
clip = "WalkCycle"
layers = [
  { clip = "StarCower", weight = 1.0, mode = "additive", mask = "head" },
]
```

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `clip` | string | "" | Clip to play on this layer (empty = inactive slot; indices stay stable) |
| `weight` | f32 | 1.0 | Live dial, 0 = off |
| `mode` | string | "additive" | `additive` or `override` (see below) |
| `mask` | string | "" | Root joint name; the layer only touches that joint and its descendants. **A name that is not in the skeleton masks out every joint**, so a typo makes the layer contribute nothing rather than everything |
| `speed` | f32 | 1.0 | Multiplier on the entity's base speed |
| `fade_target` | f32 | --- | Weight to ramp toward (see the fade section below) |
| `fade_duration` | f32 | 0.0 | Seconds for the ramp; the engine zeroes it when the ramp lands |

A skinned entity's pose is rebuilt in this order every frame:

```mermaid
flowchart LR
    rest["the rest pose"] --> base["the base clip<br/>writes the joints it keys"]
    base --> fade["a crossfade, if one runs,<br/>blends toward blend_target"]
    fade --> lay["each layer, in array order<br/>keyed joints inside its mask"]
    lay --> mats["bone matrices"]
    class rest,base,fade,lay,mats pkg
```

Starting from rest each frame is what makes a joint the clip doesn't key read as rest, not as whatever the last clip left there.

Layer indices run from `0` to `254`; the script API silently ignores anything at `255` or above (layer IDs travel as a byte in runtime bookkeeping).

**Additive** layers contribute each keyed joint's *delta from rest*, scaled
by weight. They suit overlays authored as "rest plus a gesture" — a breathing
chest, the starthing's cowering star-arms. **Override** layers blend each
keyed joint *toward the clip's pose* by weight — "upper body aims while the
legs keep walking", usually paired with a mask like `mask = "spine"`.

Either way a layer only touches joints its clip actually keys (composing
identity onto an un-keyed joint would corrupt one whose rest rotation is not
identity), and because layers are composed after blending, **they survive
base crossfades** — the character keeps breathing through the transition from
idle to walk rather than holding its breath for 0.3 seconds.

Layers are ordered: an additive layer under an override is replaced where the
override keys; an additive layer on top of an override adds to it.

The older single-layer fields still work and are treated as `layers[0]`:

```toml
layer_clip = "breathe"     # legacy alias for layers = [{ clip = "breathe", weight = ... }]
layer_weight = 1.0
```

When `layers` is non-empty it wins and the legacy pair is ignored. The script
API (`set_anim_layer` & co.) migrates the legacy pair into `layers[0]` the
first time it touches an entity.

#### Previewing layers

`flint edit <model.gltf>` has a **Layers** stack under the timeline: add rows,
pick a clip per layer, drag weights (they work while paused), flip
Add/Over, choose a mask joint, and solo/mute rows. The **Skeleton colour**
combo under *View* paints the armature overlay and the node tree:

- **Last writer** — yellow = base clip, one colour per layer, grey = rest pose
- **L*n* weight** — grey → layer colour by the weight that layer applied
- **L*n* mask** / **L*n* keyed joints** — which bones the mask / clip reaches

Hover a joint in the node tree for a per-layer breakdown. The same setup can
be rendered headlessly:

```bash
flint edit models/starthing.gltf --render out.png --clip WalkCycle --layer StarCower:1.0:head
# --layer clip[:weight[:mask[:mode]]], repeatable, in order
```

The panel's **Pose a bone** picks a joint and turns it with X, Y and Z sliders, in the joint's own frame and on top of whatever the clips say. It needs no clip, so it's the way to try a skeleton that has none, such as a [living tree](procgen.md#living-props). The same from the command line, headless if you add `--render`:

```bash
flint edit models/oak.glb --pose-bone seg_0001:0,0,55 --show-skeleton
# --pose-bone joint:x,y,z in degrees, repeatable
```

A posed joint and everything past it draw orange in the skeleton overlay.

#### Turning a joint from a script

A script makes the same turn while the game plays: `set_joint_rotation(id, joint, x, y, z)` turns a joint, named as the glTF file names it, by Euler degrees in its own frame, on top of the clips and layers, and holds it there until `clear_joint_rotation(id, joint)` gives the joint back to them. An angle that follows the game, such as a skier leaning into a turn, is one call a frame, with no pose clip and layer for each extreme:

```rhai
fn on_update() {
    let lean = clamp(get_field(self_entity(), "skier", "turn") * 30.0, -30.0, 30.0);
    set_joint_rotation(self_entity(), "mixamorig:Spine", 0.0, lean, 0.0);
}
```

The calls write the skeleton's `joint_rotations` table, which the skeletal clip kind reads before it samples each frame, so the turn shows in the player, in `flint playtest` and in `flint render --scripts --anim-time` alike, playing or still. A joint the skeleton doesn't have turns nothing and is said once, as the `unknown-joint` warning, with the joint names closest to it (`did you mean "mixamorig:Spine"?`). Turning an entity with no `skeleton` is a script error.

#### Layer fades

A layer's `weight` is a live dial, so a script that sets it pops the pose. To
ramp instead, set `fade_target` and `fade_duration` on the layer table (or call
`fade_anim_layer(entity, index, weight, seconds)`). A ramp is linear unless the
layer's `fade_easing` says otherwise (`fade_anim_layer(entity, index, weight,
seconds, easing)`: `"linear"`, `"smooth"`, `"ease_in"`, `"ease_out"` or
`"ease_in_out"`, the engine's one set of easings, #734). The engine owns the weight
while the ramp runs: it writes the ramped value back to `layers[i].weight`
every frame and zeroes `fade_duration` when it arrives, so the next
frame doesn't re-arm it — the same contract as `blend_target`. Any
plain `set_anim_layer_weight` cancels a ramp in flight. The previewer's Layers
row shows `→ target (seconds left)` while a fade runs.

### Sequences

A `*.sequence.toml` is a list of timestamped animator events — everything the
script API can do to an `animator`, written down with times so it can be
played, scrubbed and rendered identically in the previewer and the player:

```toml
name = "starthing_showcase"
# duration = 6.0   # optional; default = last event time + its transition
loop = false

[[events]]
time = 0.0
kind = "blend"            # crossfade the base clip (duration 0 = hard cut)
clip = "BreathingIdle"
duration = 0.0

[[events]]
time = 1.5
kind = "blend"
clip = "WalkCycle"
duration = 0.4

[[events]]
time = 2.5
kind = "layer"            # set a layer slot; omitted keys keep their value
index = 0
clip = "StarCower"
mode = "additive"
mask = "head"
weight = 1.0
fade = 0.3                # ramp the weight over 0.3 s (omit = instant)
easing = "ease_in_out"    # how the ramp moves (omit = linear)

[[events]]
time = 4.0
kind = "speed"
value = 1.3

[[events]]
time = 5.5
kind = "layer"
index = 0
weight = 0.0
fade = 0.4

[[events]]
time = 6.0
kind = "cue"              # named marker for scripts
name = "done"
```

Event kinds: `blend { clip, duration, easing? }`, `layer { index, clip?,
weight?, fade, easing?, mode?, mask? }`, `speed { value }`, `cue { name }`.
A `layer` step's `easing` is the layer's `fade_easing` (linear when omitted);
a `blend` step's is the animator's `blend_easing` (when omitted the crossfade
eases as that already says). Either is one of `linear`, `smooth`, `ease_in`,
`ease_out`, `ease_in_out`, and a name that is none of them is a load error
naming the file and the step: `animations/wave.sequence.toml: event 3 (the
layer step at 2.5 s): no easing `wobbly`; one of linear, smooth, ease_in,
ease_out, ease_in_out`. Events are sorted by time
(stable, so same-time events keep authored order) and each fires exactly once
when the playhead reaches its time. Sequences run before the
skeletal tier each frame, so their writes land the same frame.

A looping sequence fires everything up to `min(time, duration)`, then wraps,
re-arms every event (including those at `t = 0`) and fires from zero again,
repeating while the frame still overruns. A large `dt` therefore neither skips
events nor delays the next pass by a frame: a 1 s loop with a cue at 0.8 s,
advanced by 0.5 then 0.6, fires `start, tail, start`. A looping sequence whose
resolved duration is zero is rejected at load (`looping sequence has zero
duration`); a non-looping one with only `t = 0` events fires them and completes
on its first advance.

Base-clip changes always go through `blend_target` (a tracked skeletal entity
never re-reads `clip`); a `duration` of 0 is clamped to 1 ms because the
crossfade path ignores non-positive durations.

#### Previewing a sequence

```bash
flint edit models/starthing.gltf --sequence animations/starthing_showcase.sequence.toml
flint edit models/starthing.gltf --sequence animations/starthing_showcase.sequence.toml \
    --render t3.png --anim-time 3.0        # headless: pose at t = 3 s
```

The bottom panel gains a **Sequence** section: play/pause (P), **Restart**
(R / Home), a **Loop** toggle (`--sequence-loop` sets it from the CLI; ticking it after the end restarts), a seek slider, and a marker strip with one tick per
event (orange = blend, layer colour = layer, grey = speed, cyan = cue; dim =
not yet fired; hover for details, click to seek). Seeking and `--anim-time`
both **replay** the sequence from `t = 0` in 1/120 s steps after restoring the
animator to its pre-sequence state, so the pose at any time is deterministic —
rendering the same `--anim-time` twice yields identical pixels. Cues fired
during playback print `[sequence] cue '<name>' at <t>s`.

#### Sequences at runtime

The player loads every `*.sequence.toml` from each `animations/` the scene
can see ([beside the scene, beside each directory above it up to the project
root, then the engine's](assets.md#where-the-engine-looks-for-a-file)) and registers it by `name`; a nearer file hides
a farther one of the same file name. A `sequence` no loaded file gives is
warned about with the folders that were read. Scripts start one
with `play_sequence(entity, name)` and stop it with `stop_sequence(entity)`;
both just write `animator.sequence`, so a scene can also autoplay one:

```toml
[entities.hero.animator]
clip = "Idle"
playing = true
sequence = "intro_bow"
```

When a non-looping sequence ends the engine clears `animator.sequence`, so
`play_sequence` with the same name is a fresh start. Cues reach the owning
entity's script:

```rust
fn on_sequence_cue(sequence, cue) {
    if cue == "done" { play_sequence(self_entity(), "idle_loop"); }
}
```

### Rest Poses

Pose buffers are seeded from the glTF **bind-local TRS**, not from identity.
This matters for sparse clips: a clip that keys only an arm would otherwise
collapse every un-keyed limb onto its parent, and your character would fold up
the moment it played.

### Nodes Above the Skeleton

A joint's pose includes every glTF node above it, joints or not, as the glTF
spec says. A Mixamo export keeps its root joint under an `Armature` node that
holds the centimetre-to-metre scale and the Z-up turn, so an animated character
stands at the size and on the axis its mesh was modelled at: a metre-scale
model takes `scale = 1` and no `rotation = [90, ...]`, in the player and in
`flint render` alike. Before #294 those nodes were skipped while a clip played,
and scenes made up for it with `rotation = [90, yaw, 0]` and a scale of about
`0.01`; such a scene now draws its character a hundred times too small and
lying down. Take the `90` out and multiply the scale by 100 to keep the size it
had in the player.

### Skeleton Schema

The `skeleton` component references a glTF skin:

```toml
[entities.character.skeleton]
skin = "Armature"           # Name of the glTF skin
joint_rotations = { "mixamorig:Spine" = [0, 40, 0] }   # optional: joints turned on top of the clips, in degrees
```

Entities with both `animator` and `skeleton` components use the skeletal animation path. Entities with only `animator` use property tweens.

## Two-Bone IK

> **Package:** `rig`, with `ik_two_bone` and `bone_probe`: both run after every clip kind has posed the world.

`ik_two_bone` ([ADR 0070](https://github.com/chrischaps/Flint/blob/main/docs/adr/0070-two-bone-ik-on-transform-chains.md)) pins the end of a two-segment transform chain to a
target entity every frame, after scripts, physics and clip playback have posed
the world. It works on *entities*, not skeleton joints, so it suits models whose
articulation is a glTF node hierarchy expanded by an `animator` (a driver's
arms, a landing leg, a crane).

Put the component on the **second** bone (forearm). Its transform parent is the
first bone (upper arm); a child entity named by `tip` marks the chain end
(hand). Segment lengths are read from those rest offsets, so the model carries
all the numbers: the component only names entities.

```toml
[entities.forearm_r.ik_two_bone]
target = "yoke__hand_target_r"   # world position the hand reaches
pole   = "spine__pole_r"         # the elbow bends toward this entity
tip    = "forearm_r__hand_r"     # child of forearm_r at the hand
weight = 1.0                     # 0 = rest pose, 1 = full solve
```

Because glb-expanded nodes are not in the scene TOML, scripts usually arm the
component at init with `set_field(elbow_id, "ik_two_bone", "target", "...")`
and friends. Parent a hand target to a steering wheel node and turning the
wheel with `set_rotation` moves both arms with no further script work.

Rules: the two bones must have unit scale and carry no `rigidbody`/`joint`
(the pass writes their `rotation_quat`; positions are untouched). A target
past the chain's reach straightens the arm toward it; a pole on the reach line
leaves the pose unchanged for that frame. The solve restarts from each bone's
rest rotation, captured the first time the pass sees it, so twist does not
drift. `flint render` runs the pass once before its frame.

### On a Skin's Joints

> **Package:** `rig`, with `ik_skin`: solved after the clips and layers, before the bones are drawn.

A skinned model's joints are not entities, so `ik_two_bone` can't reach them.
`ik_skin` goes on the skinned entity itself and names joints of its skin: each
entry of `chains` turns an upper and a lower joint so a tip joint lands on a
target entity, the middle joint bending toward a pole entity. A leg planted on
something the game moves (a ski, a pedal, a step) is three joint names and two
entities:

```toml
[[entities.skier.ik_skin.chains]]
joints = ["mixamorig:LeftUpLeg", "mixamorig:LeftLeg", "mixamorig:LeftFoot"]
target = "left_boot"      # the ankle reaches this entity's world position
pole   = "left_knee_pole" # the knee bends toward this one
weight = 1.0              # 0 = the composed pose, 1 = the solve

[[entities.skier.ik_skin.chains]]
joints = ["mixamorig:RightUpLeg", "mixamorig:RightLeg", "mixamorig:RightFoot"]
target = "right_boot"
pole   = "right_knee_pole"
```

![The YBot idling: left, its left foot where the clip puts it; right, held on the step by an ik_skin chain](../images/ik-skin-step.png)

Every frame the pass starts from the pose the clip, crossfade, layers and joint
offsets composed, and never from its own last answer, so nothing drifts; the
bone lengths are that pose's. It turns only the two joints, so the foot keeps
its angle to the shin and everything off the chain moves as the clip says.
Because the solve comes after the layers, a blend of additive poses (a crouch
at half weight under a lean) puts the foot exactly on its target, where a
pose solved when the model was made is exact only at full weight. Chains solve
in order, each from the one before, and bone probes read the solved pose. A
target past reach straightens the leg toward it; a name the skin lacks is
warned once, naming the nearest joint. A script dials a chain through the array:

```rhai
let chains = get_field(skier, "ik_skin", "chains");
chains[0].weight = 0.0;   // let the left leg follow the clip
set_field(skier, "ik_skin", "chains", chains);
```

`flint render --anim-time` draws the solved pose; a still without it poses no
skin.

## Animator Schema

The `animator` component controls playback for every kind of clip, and each
kind follows it by the same rules: a property clip, a node clip and a skinned
clip all cut to a new `clip`, pause and resume on `playing`, replay a finished
one-shot and keep an `autoplay` going. (`blend_target` and `layers` are
composed only on skinned models and cutout rigs; a flipbook cuts to a
`blend_target`.)

An entity plays one clip at a time, on one clock, and what the entity is
decides the kind that plays it: a skeletal clip on a skinned model, a cutout
clip on a `cutout` root, a node clip on a model with named nodes, a flipbook on
a `sprite`, and a property clip on any entity where none of those knows the
name. Playing a clip of another kind takes the clock over: a sprite that
leaves its flipbook for a property clip holds its frame until it comes back,
and the flipbook then starts again.

Two things an animator can ask for and not get are said once, in the log and
the read reports:

- `shared-clip`: two kinds know the clip on that entity (a flipbook and a
  property clip of one name on a sprite). The report names the one that plays;
  rename the other.
- `layers-not-composed`: `layers` (or `layer_clip`) is written where the clip
  playing is a kind that composes none (a property, node or flipbook clip). The
  clip plays alone.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `clip` | string | "" | Current animation clip name. Writing a new one cuts to it from its start; the engine writes the clip a crossfade lands on |
| `playing` | bool | false | Whether the clip is playing: `false` holds the current frame, `true` resumes (and replays a finished one-shot). The engine sets it `false` when a one-shot ends, and `true` when `autoplay` starts a clip |
| `autoplay` | bool | false | Start playing on scene load |
| `loop` | bool | true | Loop when the clip ends |
| `speed` | f32 | 1.0 | Playback speed (-10.0 to 10.0) |
| `blend_target` | string | "" | Clip to crossfade into (cleared by the engine when the fade completes) |
| `blend_duration` | f32 | 0.3 | Crossfade duration in seconds |
| `blend_easing` | enum | (linear) | How a crossfade's weight moves: `linear`, `smooth`, `ease_in`, `ease_out` or `ease_in_out`; read when a crossfade starts |
| `layers` | array of tables | [] | Animation layers `{ clip, weight, mode, mask, speed, fade_target, fade_duration, fade_easing }`, composed in order |
| `sequence` | string | "" | Name of a `*.sequence.toml` from the scene's `animations/` directory driving this animator. Set by `play_sequence()`, cleared by the engine when a non-looping sequence finishes |
| `layer_clip` | string | "" | Legacy alias for `layers[0]` (additive, unmasked) |
| `layer_weight` | f32 | 1.0 | Legacy alias for `layers[0].weight` |

## Architecture

- **AnimationSystem** --- top-level `RuntimeSystem` implementation: it holds one playback state an `animator` entity, runs the animator's rules on it, and ticks property clips, sequences and every registered kind
- **ClipKind** --- what samples a kind of clip and writes it. A kind says which clips it plays on an entity (`duration_of`) and steps the states the core hands it (`advance`); it holds no clock of its own
- **PropertyKind** --- the core's own kind, property clips
- **SkeletalKind** and **NodeKind** (`flint-rig`) --- the rig's clip kinds: a package registers a kind on the core's `ClipKinds` point, and each runs at its slot (skeletal, `rig-2d`'s cutout, node, then the flipbook's); the skeletal kind's pose solves IK, on chains of entities and on skins, then publishes bone probes
- **SkeletalSync** (`flint-rig`) --- the skeletal clips and each entity's skeleton: sampling, crossfades, layers and bone matrices

Animation runs in `update()` (variable-rate), not at the fixed physics rate, because smooth interpolation benefits from matching the rendering frame rate rather than the physics tick rate.

## Scripting Integration

Animations can be controlled from [Rhai scripts](scripting.md) by writing directly to the `animator` component. The animation system picks up changes on the next frame:

| Function | Description |
|----------|-------------|
| `play_clip(entity_id, clip_name)` | Play a named clip: a new clip cuts to its start (cancelling a crossfade), a stopped one resumes, a finished one-shot replays |
| `stop_clip(entity_id)` | Pause the clip on its current frame (layers keep their own clocks) |
| `blend_to(entity_id, clip, duration)` | Crossfade to another clip over the given duration, eased as `blend_easing` says |
| `blend_to(entity_id, clip, duration, easing)` | The same, eased: `linear`, `smooth`, `ease_in`, `ease_out` or `ease_in_out` (written as `blend_easing`, so later crossfades keep it) |
| `set_anim_speed(entity_id, speed)` | Set animation playback speed |
| `set_anim_layer(entity_id, index, clip, weight)` | Play `clip` on a layer (additive, unmasked) |
| `set_anim_layer(entity_id, index, clip, weight, #{mode, mask})` | Same with a `mode` (`"additive"`/`"override"`) and a root-joint `mask` |
| `set_anim_layer_weight(entity_id, index, weight)` | Set a layer's weight instantly (cancels a fade) |
| `fade_anim_layer(entity_id, index, weight, seconds)` | Ramp a layer's weight over `seconds` |
| `fade_anim_layer(entity_id, index, weight, seconds, easing)` | The same, eased: `linear`, `smooth`, `ease_in`, `ease_out` or `ease_in_out` |
| `clear_anim_layer(entity_id, index)` | Leave an inactive slot |
| `play_sequence(entity_id, name)` / `stop_sequence(entity_id)` | Drive the animator from a `*.sequence.toml` |
| `on_sequence_cue(sequence, cue)` | Callback: a sequence passed a `cue` event |
| `on_animation_event(clip, event)` | Callback: a playing clip passed one of its `events` (or a flipbook frame's `event`) |

```rust
// In a Rhai script:
fn on_interact() {
    let me = self_entity();
    play_clip(me, "door_swing");
}

fn on_init() {
    let me = self_entity();
    blend_to(me, "idle", 0.3);  // Smooth transition to idle
}
```

## Further Reading

- [Scripting](scripting.md) --- full scripting API including animation functions
- [Audio](audio.md) --- audio system that responds to animation events
- [Rendering](rendering.md) --- the skinned mesh GPU pipeline
- [Physics and Runtime](physics-and-runtime.md) --- the game loop that drives animation
- [File Formats](../formats/overview.md) --- `.anim.toml` format reference
