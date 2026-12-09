# Grass on Any Ground

> **Package:** `grass`: standard, so every game has it unless its `flint.toml` writes `grass = false` under `[packages]` ([Packages](packages.md)). Without it a scene's `grass_ground` is `unlisted-package`, a terrain grows no grass, and neither launcher links the `flint-grass` crate (or builds a grass pipeline). The 2d template writes `grass = false`. A terrain's grass is the package's `[with.terrain]` part, and woozy grass its `[with.living]` part. The terrain's `grass.*` keys are the grass's too: the manifest lists them as `[provides] fields = ["terrain.grass.*"]`. So `flint package used` names `grass` for a terrain that writes one. With `grass = false`, `flint check` and the player's load report an `unlisted-package` error with `remove grass = false` as the hint, and the player says the terrain grows no grass.

The grass package draws a field of grass on the GPU: tufts of blades scattered round the camera each frame, swaying in the wind, bending where the player stands and casting shadows. You want it for any outdoor ground that should not look bare, and this page is about growing it on ground that is not a terrain.

The [terrain](terrain.md#grass) grows grass from its own heightmap and splat map. A game whose ground is something else, such as a mesh it builds itself, a level made of boxes or a race track, can give the grass pass its own ground instead ([ADR 0089](https://github.com/chrischaps/Flint/blob/main/docs/adr/0089-compute-grass-over-any-ground.md)). That ground is two things over a world-space rectangle:

- **a density mask.** One byte per texel: 0 grows no grass and 255 grows full density.
- **a height.** Either level ground at one `y`, or a heightmap of world `y` values.

Everything else is the same grass: the same blades, wind, bend, colours and shadows, tuned by the same `grass.*` fields.

A scene has one grass field, and it comes from one of three places: a terrain (its heights, and one layer of its splat map as the mask; a range's tiles are one terrain here, their field the whole range's, Flint#1923), a `grass_ground` component (a mask over level ground), or a game's own Rust (`set_grass_ground`, a mask with level ground or a height map). A `grass_ground` replaces a terrain's grass, and a ground set from Rust replaces whatever was loaded. Whichever it is, each frame runs the same three steps, in the order [A Frame, Start to Finish](../architecture/frame.md#the-stages-of-render) draws them: the `Grass` compute fills a buffer with the tufts in reach of the camera and in its view, the first two sun cascades of `Shadows` draw them, and the `Scene` pass draws them right after the terrain's chunks.

```mermaid
flowchart TB
    t["a terrain<br/>its heights and a splat layer"] --> g
    gg["a grass_ground component<br/>a mask over level ground"] --> g
    rs["a game's Rust<br/>set_grass_ground"] --> g
    g["one grass field a scene<br/>a density mask and a height"]
    g --> c["Grass, before the shadows<br/>three compute dispatches: count, scan, write<br/>the tufts in reach of the camera and in its view"]
    c --> buf["the tuft buffer, in grid order<br/>and the count the draws read"]
    buf --> sh["Shadows<br/>the first two sun cascades"]
    buf --> sc["Scene<br/>after the terrain's chunks"]
    class t,gg file
    class rs host
    class g pkg
    class c,buf,sh,sc gpu
```

<p class="diagram-key"><span class="file">scene data</span><span class="host">a game's own code</span><span class="pkg">the grass package</span><span class="gpu">GPU work</span></p>

![Mesh Meadow: grass on a plain box under a painted mask](../images/grass-ground.png)

*The Mesh Meadow demo. The ground is one box. The mask leaves the path and the clearing bare and thins the field toward its rim. Grass grows only within `max_distance` (70 m here) of the camera, so the far side is bare.*

## From a scene

A `grass_ground` component puts grass on level ground with no code. The entity's `x` and `z` are the rectangle's minimum corner, and its `y` is the ground's height:

```toml
[entities.meadow]
[entities.meadow.transform]
position = [-48, 0, -48]

[entities.meadow.grass_ground]
mask = "mesh_meadow/mask.png"     # grayscale; pixel (0,0) at the corner, rows toward +Z
width = 96.0
depth = 96.0
scale_by_mask = true
"grass.density" = 40.0
"grass.max_distance" = 70.0
"grass.blade_height" = 0.45
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `mask` | string | | Grayscale PNG, a path from the scene's directory or any directory above it up to the project root. It stretches over the whole rectangle, whatever its resolution |
| `width` | f32 | 64.0 | World X extent the mask covers |
| `depth` | f32 | 64.0 | World Z extent the mask covers |
| `scale_by_mask` | bool | true | Grey thins the field in proportion. When `false`, anything over `grass.density_threshold` grows at full density, as a terrain's splat layer does |
| `grass.*` | | | As on the [terrain](terrain.md#grass). `grass.enabled` defaults to `true` here; `density_layer` and `density_source` don't apply |

A scene has one grass field. A `grass_ground` replaces a terrain's grass, with a warning. The **Grass Debug** panel (`F3`) works on it as on a terrain, and commits its changes back to the `grass_ground` component. `flint render` and the scene viewer (`flint edit`, which reloads it on each change under `--watch`) draw it too.

Try it with `flint play flint-examples/mesh_meadow.scene.toml`.

## From Rust

A game that builds its own world sets the ground from a `PlayerExtension`, through `ctx.gpu` (an `ExtensionGpu`), whenever its world changes. The grass is the `grass` package's render feature, `flint_grass::render::GrassFeature`, which the renderer holds ([ADR 0141](https://github.com/chrischaps/Flint/blob/main/docs/adr/0141-the-render-feature-seam.md)); the game's crate depends on `flint-grass` with its `render` feature:

```rust
use flint_grass::render::{GrassFeature, GrassGround, GrassHeight};
use flint_grass::GrassConfig;

let Some(gpu) = ctx.gpu.as_mut() else { return };
let Some(grass) = gpu.renderer.feature_mut::<GrassFeature>() else { return };

let config = GrassConfig {
    enabled: true,
    density: 30.0,
    max_distance: 90.0,
    fade_start: 70.0,
    ..GrassConfig::default()
};
let ground = GrassGround {
    origin: [-2000.0, -2000.0],   // minimum corner, world X and Z
    size: [4000.0, 4000.0],
    mask: &mask,                  // width × height bytes, row by row toward +Z
    mask_width: 2048,
    mask_height: 2048,
    scale_by_mask: true,
    height: GrassHeight::Flat(0.0),
};
if let Err(e) = grass.set_grass_ground(gpu.device, gpu.queue, &config, &ground) {
    tracing::warn!("grass: {e}");
}
```

- **`set_grass_ground`** uploads the mask and height, and replaces any grass already loaded. Call it again to repaint: a road laid, a lot built on, a field cleared. It returns `Err` only when a slice doesn't match its stated size. On a device without compute shaders it does nothing.
- **`update_grass_mask(queue, x, y, width, height, &bytes)`** repaints part of the mask in place ([ADR 0093](https://github.com/chrischaps/Flint/blob/main/docs/adr/0093-repaint-grass-mask-in-place.md)): the `width × height` texels from texel (`x`, `y`), one byte each, row by row toward +Z. The buffers and bind groups stay as they are, so a small change costs a small upload. Use it for something that comes and goes often, such as a clearing round a thing placed or picked up. It returns `Err` when no ground is set (a terrain's grass has no mask to repaint), or when the rectangle runs off the mask or `bytes` is the wrong length. On a device without compute shaders it does nothing.
- **`set_grass_config`** retunes the grass without uploading the ground again. If the new config needs more instances than the buffer holds, the buffer grows before the next frame.
- **`unload_grass`** removes it.

`GrassHeight::Map { heights, width, depth }` gives the ground a shape. It's a grid of world `y` values over the same rectangle. Each value is the height at the middle of its texel's cell, and a blade stands on the blend of the four values round it ([ADR 0098](https://github.com/chrischaps/Flint/blob/main/docs/adr/0098-grass-stands-on-blended-heights.md)), so on a slope the blades follow the ground rather than stepping with the grid. A grid as fine as the ground's own detail is enough. Within half a cell of the rectangle's edge the height holds level at the outermost values. The heights are world units, unlike a terrain's heightmap, which is scaled by `height_scale`.

`GrassFeature::read_grass_blades(device, queue)` reads back the blades the last frame grew: each root, height, turn and tint. It waits for the GPU, so it's for tests and tools, not for a frame.

Code that drives a `SceneRenderer` directly reaches the same feature with `renderer.feature_mut::<GrassFeature>()`. A scene's `bind_scene` grows its `grass_ground` (and clears the last scene's grass), so a game's own ground is set after it. To load a `grass_ground` component yourself, call `flint_grass::render::load_scene_grass_ground(&world, scene_path, device, queue, grass)`: it finds the mask through the project's search and returns the `GrassConfig` and entity it set, or `None`.

## Only the reach of the camera

The compute pass covers only the grid cells within `max_distance` of the camera, on X and Z, clipped to the ground. The instance buffer holds what that disc can grow once the far tufts are thinned (`grass.lod_distance`), plus 10%, or half the ground's area if that's smaller. So the cost follows the grass near the camera, not the size of the ground. A 3 km ground at density 40 with a 70 m reach needs a 5.8 MB buffer at the default `lod_distance` of 10 m, and 21 MB with thinning off. Sizing it by area, as before, would have needed 5.7 GB.

An instance is a tuft, a handful of blades from one root ([ADR 0142](https://github.com/chrischaps/Flint/blob/main/docs/adr/0142-grass-is-tufts-of-blades-thinned-by-distance.md)). Where the rest of this page says a blade is kept, culled or counted, it is a tuft.

Each cell keeps its place in the whole grid, so a blade doesn't move as the window follows the camera. Terrain grass gets the same windowing, and grows exactly as it did before.

## Only what the camera sees ([ADR 0092](https://github.com/chrischaps/Flint/blob/main/docs/adr/0092-grass-culled-to-view-drawn-indirect.md))

Within that window, the compute pass keeps a blade only if its root is inside the camera frustum. The planes are pushed out first, so nothing visible is lost at the frame's edges. They move out by the tallest blade, which covers a blade leaning in from just outside. With shadows on, they move out further, by as far as a blade's shadow reaches along the ground: its height over the tangent of the sun's elevation, capped at eight blade heights for a sun near the horizon. A blade just off screen whose shadow falls on screen is still drawn into the shadow cascades.

The blades land in the instance buffer in grid order, the same every frame and every run (#341). The compute is three dispatches: one counts the blades each 8x8 workgroup of cells keeps, one workgroup scans those counts into each group's first slot, and the last places each cell again and writes its blade at its slot. An atomic append was cheaper but ordered the blades by whichever GPU thread got there first, and where two blades meet at one depth the one drawn first wins. So two `--frame-step` captures of a grassy scene differed by a level in a few pixels. The second placement costs about 0.03 ms a frame on an RTX 4070 at density 40. When more blades are kept than the buffer holds, the ones dropped are the last in grid order.

The scan writes the total into a `DrawIndexedIndirect` buffer, and the main pass and both shadow cascades draw from it with `draw_indexed_indirect`. The CPU never waits for the count. The compute pass runs before the shadow pass, so the cascades cast the blades of the frame they shadow. The F2 overlay's blade count comes from a small read-back that is mapped without waiting, so it lags the frame by one or two.

**Cost.** Measured on an RTX 4070 at 1600×900, uncapped, with the builds from before and after culling run alternately. The grass's cost is the frame time with grass minus the frame time without it.

| Scene | Before culling | Culled to the view |
|---|---|---|
| Mesh Meadow demo (density 40, 70 m reach), looking into the field | ~111k blades, 1.3 ms | ~83k blades, 0.9 ms |
| Standing in an unbroken field (same density and reach) | ~507k blades, 3.8 ms | ~125k blades, 1.1 ms |

With the grass still (`wind_strength` 0), a frame from either build is identical to the pixel, shadows included.
