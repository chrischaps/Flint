# 2D Skeletal Animation

> **Package:** `rig-2d`, a feature package: a game has it only when its `[packages]` lists `rig-2d = "*"`. It requires `rig` and `sprite`, so a 2D game that writes `rig = false` links none of it. It provides the `cutout` and `sprite_mesh` components. The `bone` component is the `rig` package's. A rig's clips play through the `animation` package's `animator`. Its parts are the `sprite` package's ([Animation](animation.md), [2D Sprites](sprites-2d.md), [Packages](packages.md)).

This package animates a 2D character with bones, so a walk is a few keyed angles instead of a sheet of drawn frames. Use it for a character built from separate parts, or for one image that has to bend.

A 2D character can be animated in two ways, and one rig can mix both:

- **Cutout.** The character is a tree of bones, and rigid sprite parts hang from them: a thigh, a shin, a head. A clip turns the bones and the parts turn with them. This is how most Spine and DragonBones characters move.
- **Mesh deform.** One sprite is cut into a grid, and each vertex is weighted to the bones near it. A clip turns the bones and the sprite bends smoothly. Use it where rigid parts would crack at a joint, as a tail, a sleeve or a ribbon does.

![A ribbon bent the two ways: three cutout parts crack at each joint, one mesh bends through them](../images/rig-2d-bend.png)

Both are the 2D cases of the one animation model. The clips play on the `animation` package's clock, so they follow the rules every clip follows: a crossfade with `blend_to`, layers with weights and masks, `set_anim_speed`, and `on_animation_event` for a clip's events.

## From a clip to the picture

Both ways share one path. A clip moves the bones, and the bones are ordinary entities, so everything after that reads their transforms.

```mermaid
flowchart TB
    clips["NAME.cutout.toml<br/>per clip: bone tracks and events"] --> kind
    anim["the root's animator<br/>clip, layers, crossfade, speed"] --> kind
    kind["the cutout clip kind<br/>blends the clips joint by joint<br/>at the Animate stage"]
    kind -- "after each step" --> bones["the bone entities' transforms"]
    kind -- "the base clip passes an event" --> ev["on_animation_event<br/>in the root's script"]
    bones --> ik["two-bone IK, if a bone has it<br/>at the Pose stage"]
    ik --> parts["cutout parts<br/>sprite2d children that turn<br/>and scale with their bone"]
    ik --> mesh["a sprite_mesh<br/>each vertex follows one bone,<br/>or two across a joint"]
    parts --> draw["drawn among the 2D sprites,<br/>each at its layer"]
    mesh --> draw
    class clips,anim,bones,ev file
    class kind,ik,parts,mesh pkg
    class draw gpu
```

<p class="diagram-key"><span class="file">the game's files, entities and scripts</span><span class="pkg">packages: rig-2d, rig, sprite</span><span class="gpu">GPU work</span></p>

The cutout kind runs after glTF skeletal clips and before node clips and flipbooks, so a flipbook face on a cutout head reads this frame's pose. A mesh reads its bones when the frame is drawn, after every clip and IK solve, so the skin is the pose the scene shows. [A Frame, Start to Finish](../architecture/frame.md#the-stages-of-tick) has the stages.

## A cutout rig

The root entity carries a `cutout`, which names its clip file, and an `animator`. Each joint is an entity with a `bone` under the root, and each bone's transform in the scene is its **setup pose**. The sprite parts are children of the bones.

```toml
[entities.fox.cutout]
clips = "fox.cutout.toml"
[entities.fox.animator]
clip = "walk"
playing = true
layers = [{ clip = "run", weight = 0.0, mode = "override" }]

[entities.thigh]
parent = "fox"
[entities.thigh.transform]
position = [0.7, 1.1, 0.0]
[entities.thigh.bone]

[entities.thigh_art]
parent = "thigh"
[entities.thigh_art.sprite]
mode = "sprite2d"
texture = "thigh.png"
width = 0.3
height = 0.66
anchor_y = 1.0
```

A bone's parent in the skeleton is the nearest `bone` above it. If a plain entity sits between two bones, its transform is part of the lower bone's frame. Clips key a bone by its `bone.name`, or by the entity's name when that is empty. After each step the rig's pose (layers included) is written onto the bones' `transform`. That means two-bone IK (`ik_two_bone` on bone entities), scripts and the renderer all see it.

A `sprite2d` turns about its anchor and scales with its entity's transform, so a part follows its bone.

## The clip file

A `.cutout.toml` holds a rig's clips. The kind looks for it in the scene's folder, then in `animations/` beside the scene, then in the project's `animations/`. Each key changes a bone from its setup pose:

```toml
[clip.walk]
duration = 1.0                       # else the last key's time
interpolation = "smooth"             # linear (the default), step or smooth
events = [{ time = 0.0, name = "footstep" }, { time = 0.5, name = "footstep" }]

[clip.walk.bones.thigh]
rotate = [[0.0, 20.0], [0.5, -20.0], [1.0, 20.0]]   # [time, degrees about Z]
translate = [[0.0, 0.0, 0.0], [0.25, 0.0, 0.05]]    # [time, x, y], added
scale = [[0.0, 1.0, 1.0]]                           # [time, x, y], multiplied
```

`smooth` is a cubic with flat tangents: each key eases in and out. A bone can set its own `interpolation`. A key of the wrong shape fails the load and names its clip and bone. A bone the rig doesn't have is warned about and skipped.

Each clip becomes the rig package's skeletal clip over the rig's joints. That is why crossfades and layers blend a cutout joint by joint, the way they blend a glTF character. To blend a walk into a run, give the two clips the same length and put the run on an override layer whose weight you turn up:

```rhai
fn on_update() {
    let fox = self_entity();
    set_anim_layer_weight(fox, 0, 0.7);
    set_anim_speed(fox, 1.4);
}

fn on_animation_event(clip, event) {
    if event == "footstep" {
        log("step");
    }
}
```

Events come from the base clip, the one that `clip` names. The step that passes an event says it once, by the same rule property clips follow: a wrap says the events on both sides of the seam, and a one-shot's last step includes its end.

## A mesh-deform rig

A `sprite_mesh` draws its texture on a grid of `columns` by `rows` cells and skins each vertex to the bones that `bones` lists along its width. `joints` gives where each bone starts, from 0 to 1. Across each joint a vertex's weight passes from one bone to the next along a smoothstep over `blend` of the width. That is two bones at most, never more.

```toml
[entities.tail]
parent = "body"
[entities.tail.transform]
position = [-0.92, 0.18, 0.0]
rotation = [0.0, 0.0, 168.0]
[entities.tail.sprite_mesh]
texture = "tail.png"
width = 1.9
height = 0.72
anchor_x = 0.0
columns = 24
bones = ["tail_1", "tail_2", "tail_3"]
joints = [0.0, 0.34, 0.67]
blend = 0.24
layer = 9
```

Bone `i` is bound at its joint on the sprite's centre line, unturned, in the mesh entity's frame. Place the mesh in the frame of its first bone's parent, and place each bone at its joint along the mesh's +X. A bone turned from there bends the sprite about that point, whether a clip, IK, a script or the scene's own setup pose turned it. The mesh sorts among the 2D sprites by its `layer`.

## Example

`packages/rig-2d/examples/fox` is a cutout fox with a mesh-deform tail. It eases from a walk into a run, and a dust puff lifts at each footstep:

```bash
flint play packages/rig-2d/examples/fox/fox.scene.toml
```
