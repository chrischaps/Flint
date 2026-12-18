# Terrain

> **Package:** `terrain`: standard, so every game has it unless its `flint.toml` writes `terrain = false` under `[packages]` ([Packages](packages.md)). Without it a scene's `terrain` is `unlisted-package`, and neither launcher links the `flint-terrain` crate.

The terrain package gives a game outdoor ground: hills, mountains and valleys from a grayscale heightmap, painted by hand or baked from a `.terrain.toml` recipe, and textured with up to four layers blended by an RGBA splat map. You want it when the ground is bigger than a model: it is drawn in chunks, physics holds bodies up on it, grass grows on it, and scripts read its height.

![Relief: an island grown from one terrain recipe, under a sea and a sky](../images/terrain-relief-island.jpg)

*[Relief](https://github.com/chrischaps/flint-demos/tree/main/demos/relief), the terrain package's showcase in flint-demos. Its island is one `.terrain.toml` and four texture specs, and nothing in it is painted. The stills on this page are Relief's.*

## On this page

| To | Read |
|---|---|
| Put a terrain in a scene | [Adding Terrain to a Scene](#adding-terrain-to-a-scene), [Heightmap](#heightmap), [Splat Map](#splat-map), [Component Schema](#component-schema) |
| Make the ground from a recipe | [Generating Terrain From a Spec](#generating-terrain-from-a-spec), [A Terrain Made From Its Recipe](#a-terrain-made-from-its-recipe) |
| Cover it | [What Grows On It](#what-grows-on-it) (trees and rocks, [a stand where the recipe says](#a-stand-where-the-recipe-says)), [Rock Set Into It](#rock-set-into-it) (cliffs, ledges, slots), [Grass](#grass), [Texture Tiling](#texture-tiling), [Layer Surfaces](#layer-surfaces) |
| Stand on it and read it | [Physics Collision](#physics-collision), [Height Sampling from Scripts](#height-sampling-from-scripts) |
| Leave tracks in it | [Tracks in the Snow](#tracks-in-the-snow) |
| Draw a big one | [Rendering](#rendering) and [Distance LOD](#distance-lod), [A Range in Tiles](#a-range-in-tiles), [Tiles That Stream](#tiles-that-stream), [A Far Ring](#a-far-ring) |
| See it all at once | [An Example: The Mountain](#an-example-the-mountain), and the Cliffs (`packages/terrain/examples/cliffs/`) |
| Know how it is built | [How It Works](#how-it-works), [Architecture](#architecture), [Limitations](#limitations) |

## How It Works

A single `terrain` component on an entity defines the entire terrain surface. When a scene is bound, the terrain package makes each terrain from its files: the heightmap and splat map the component names, or the two maps baked from its recipe. The heights are cut into chunks and the splat map and the four layer textures become the material. Two things come out. The package's render feature draws the chunks, lit and shadowed as meshes are. And the scene's ground, the kernel's plain data (heights, normals and splat weights), is handed back to the host, where everything that stands on the terrain or asks about it reads it: physics makes a static heightfield from it, the grass package grows the terrain's grass on it, the `terrain_*` script functions answer from it, and a package's fixed step reads it as `SceneGround`.

```mermaid
flowchart TB
    hm["heightmap PNG<br/>grayscale, 8 or 16 bit"] --> make
    sp["splat map PNG<br/>RGBA, one channel a layer"] --> make
    rec["or a .terrain.toml recipe<br/>baked into both maps"] --> make
    tex["up to four layer textures"] --> make
    make["the terrain package, at the scene's bind<br/>heights cut into chunks,<br/>the splat map and layers made the material"]
    make --> draw["its render feature<br/>one draw a chunk,<br/>lit and shadowed as meshes are"]
    make --> ground["the scene's ground<br/>heights, normals, splat weights"]
    ground --> phys["physics<br/>a static heightfield"]
    ground --> grass["the grass package<br/>the terrain's grass"]
    ground --> scr["scripts<br/>terrain_height, terrain_normal,<br/>terrain_slope, terrain_surface"]
    ground --> pk["a package's fixed step<br/>SceneGround"]
    class hm,sp,rec,tex file
    class make,phys,grass,scr,pk pkg
    class draw gpu
    class ground kernel
```

<p class="diagram-key"><span class="file">files</span><span class="pkg">a package</span><span class="kernel">the kernel's data</span><span class="gpu">GPU work</span></p>

The heightmap is a grayscale PNG (8-bit or 16-bit) where black is the lowest point and white is the highest. The terrain is divided into chunks for efficient rendering --- each chunk is an independent draw call with its own vertex and index buffers.

A host with no renderer, such as `flint playtest` without `--render`, makes the same ground with no GPU, so its bodies stand on the terrain and its scripts read the same heights. A [far ring](#a-far-ring) is the one terrain that is drawn and is no one's ground.

## Adding Terrain to a Scene

Create an entity with the `terrain` archetype. The shortest terrain names its recipe, a `.terrain.toml` ([A Terrain Made From Its Recipe](#a-terrain-made-from-its-recipe)):

```toml
[entities.ground]
archetype = "terrain"

[entities.ground.transform]
position = [-128, 0, -128]

[entities.ground.terrain]
spec = "land/hills.terrain.toml"
```

Or name the maps themselves, baked once or painted by hand:

```toml
[entities.ground.terrain]
heightmap = "terrain/heightmap.png"
splat_map = "terrain/splatmap.png"
layer0_texture = "terrain/grass.png"
layer1_texture = "terrain/dirt.png"
layer2_texture = "terrain/rock.png"
layer3_texture = "terrain/sand.png"
width = 256.0
depth = 256.0
height_scale = 50.0
texture_tile = 16.0
```

The `transform.position` sets the world-space origin of the terrain. The heightmap is placed starting at that position, extending `width` units along X and `depth` units along Z. Heights range from 0 to `height_scale` units along Y.

## Heightmap

The heightmap is a grayscale PNG image. Each pixel encodes a height value:

- **8-bit** grayscale --- 256 height levels
- **16-bit** grayscale --- 65,536 height levels (recommended for large terrains)

The heightmap resolution determines mesh detail. A 257x257 image with `chunk_resolution = 64` produces a 4x4 grid of chunks, each 64 quads a side: 65x65 vertices (4,225 per chunk) and 8,192 triangles per chunk.

Heights are sampled with **bilinear interpolation** for smooth surfaces, even with lower-resolution heightmaps.

### Creating Heightmaps

Any image editor that outputs grayscale PNGs works. Common approaches:

- **Photoshop/GIMP** --- paint or use noise filters, export as grayscale PNG
- **World Machine / Gaea** --- procedural terrain generation tools
- **Python + Pillow** --- generate programmatically with noise functions
- **Real-world data** --- USGS elevation data converted to grayscale

The dimensions should ideally be `(N * chunk_resolution) + 1` for clean chunk boundaries (e.g., 257, 513, 1025).

## Splat Map

The splat map is an RGBA PNG that controls how four texture layers blend across the terrain surface:

| Channel | Layer | Typical Use |
|---------|-------|-------------|
| **R** (red) | Layer 0 | Grass |
| **G** (green) | Layer 1 | Dirt |
| **B** (blue) | Layer 2 | Rock |
| **A** (alpha) | Layer 3 | Sand |

At each pixel, the RGBA weights are normalized so they always sum to 1.0. A pixel with `(255, 0, 0, 0)` shows pure grass; `(128, 128, 0, 0)` shows a 50/50 grass-dirt blend.

The values are weights, not colours: `(64, 191, 0, 0)` is a quarter grass and three quarters dirt, as written, with no sRGB curve between the file and the blend. Between pixels the weights blend smoothly, and past the outermost pixels they hold the edge's value rather than wrapping round to the far side, so a map whose left and right edges differ draws no seam along its border (Flint#1835). This is the blend a script reads back with `terrain_surface`.

If no splat map is provided, the terrain uses the default white texture uniformly.

### Creating Splat Maps

Splat maps can be painted manually in any image editor that supports RGBA channels, or generated algorithmically based on height and slope:

- **Low flat areas** --- grass (red channel)
- **Mid elevations** --- dirt (green channel)
- **Steep slopes / high peaks** --- rock (blue channel)
- **Very low areas** --- sand (alpha channel)

## Generating Terrain From a Spec

A `.terrain.toml` spec describes both maps as a recipe: `[geometry]` (size, height and resolution), a list of `[[height_layers]]` run in order (`op = "noise"`, `"flatten"`, `"erosion"` or `"falloff"`), and `[[splat_rules]]` that paint each layer by height, slope and noise. [`flint-examples/rolling_meadow.terrain.toml`](https://github.com/chrischaps/flint-examples/blob/main/rolling_meadow.terrain.toml) is one. Shape it by eye in the terrain editor (`flint edit x.terrain.toml`), or bake it from the command line:

```bash
flint gen flint-examples/rolling_meadow.terrain.toml -o terrain/meadow.png   # terrain/meadow_height.png + meadow_splat.png
flint gen flint-examples/rolling_meadow.terrain.toml -o terrain/             # terrain/output_height.png + output_splat.png
flint gen flint-examples/rolling_meadow.terrain.toml --seed 12 --dry-run     # what it would write, and the cost
flint gen flint-examples/rolling_meadow.terrain.toml -o terrain/meadow.png --register   # kept in the project's store, reused
flint gen --describe terrain_v1                                              # every key, its default and range
```

A terrain spec is a procgen spec for the `terrain_v1` generator (Flint#1168). `flint gen` reads a `.terrain.toml` as one: `[meta]` and `[seed]` stay where they are, and the other tables are its `[params]`, so `--print-spec` writes the same recipe as a `*.procgen.toml` (`generator = "terrain_v1"`, `[params.geometry]`, `[[params.height_layers]]`), which bakes the same maps. Everything a procgen spec has, a terrain spec has: `--register` keeps both maps in the project's store and hands them back while the spec, seed and generator are unchanged; `--batch` makes variants by seed; `--validate` reads the written maps back; and the AI steps write and refine recipes (`flint gen --ai-create "rolling hills with a river valley" --ai-generator terrain_v1 -o terrain/`, where a word such as hills, mountains or valley picks `terrain_v1` without the flag).

One bake turns a recipe into its two maps, and it is the same bake whoever asks. The height layers run in order, each on the heights so far. The result is normalized to 0..1. Then the splat rules paint the four layers over those heights. `flint gen` writes the two maps as PNGs, a terrain that names the spec bakes them when its scene loads (and keeps them in a cache), and the terrain editor bakes them for its preview and its export. A recipe's `[[scatter]]` rules are not part of the bake: they place trees and rocks over it when a scene loads ([What Grows On It](#what-grows-on-it)).

```mermaid
flowchart TB
    spec[".terrain.toml<br/>geometry, height layers, splat rules, a seed"] --> h
    h["the height layers run in order<br/>noise, flatten, erosion, falloff<br/>each on the heights so far"] --> n["the heights are normalized to 0..1"]
    n --> s["the splat rules paint the four layers<br/>by height, slope and noise"]
    s --> maps["two maps at the recipe's resolution<br/>16-bit heights, RGBA8 layer weights"]
    maps --> gen["flint gen<br/>writes STEM_height.png and STEM_splat.png"]
    maps --> load["a terrain that names the spec<br/>baked when its scene loads, then cached"]
    maps --> ed["the terrain editor<br/>its preview and its Ctrl+E export"]
    load --> sc["the recipe's scatter rules<br/>place trees and rocks over the bake"]
    class spec file
    class h,n,s,maps,load,sc pkg
    class gen,ed host
```

<p class="diagram-key"><span class="file">a file</span><span class="pkg">the terrain package</span><span class="host">a command</span></p>

Here is Relief's recipe cut after each of its seven layers:

![Relief's recipe after each height layer: perlin hills, a ridged spine kept with max, a slow swell multiplied in, an island falloff, the sea floor flattened, hydraulic erosion, thermal erosion](../images/terrain-relief-strata.jpg)

In order: perlin hills; ridged noise kept with `max` where it rises above them, the spine; a slow perlin swell `multiply`ed in (with a `range`, see [Noise has a sign](#noise-has-a-sign)); an island `falloff` that sinks the border to the sea floor ([Saying where the land is](#saying-where-the-land-is)); the sea floor `flatten`ed; then rain and scree ([Erosion](#erosion)). Relief's `strata/` folder has the seven recipes as scenes, so the steps can be walked through in the player.

### Erosion

An `op = "erosion"` layer wears the heights so far, in one of two ways:

- **`kind = "thermal"`** (the default) slumps every slope steeper than `talus_angle`, `iterations` passes over the whole map, each moving `strength` of the excess downhill. It softens; it doesn't carve.
- **`kind = "hydraulic"`** rains seeded droplets that roll downhill with a little inertia, pick soil up over a `radius`-texel brush (3 by default) while they speed up, and set it down as they slow, climb or dry out (Flint#1693). Droplets that follow one another deepen one path, so the slopes come out cut by branching gullies, with fans of soil at their feet. **`rainfall`** is droplets for each texel of the map, so one value wears a 256² map and a 2048² one alike: 0.3 is light wear, 1 (the default) clear gullies, 3 badlands. `strength` (0.3) is how fast a droplet picks soil up. **`rain_min_height`** starts droplets only where the height is at least that, in the heights' units so far (as `flatten`'s `height`), so a map that is mostly sea floor spends its rain on the land; the bake is faster for it. The map's edge is the base level: droplets run off there carrying their soil, and its texels are never worn lower.

```toml
[[height_layers]]
op = "erosion"
kind = "hydraulic"
rainfall = 1.0          # droplets per texel; the bake's cost grows with it
radius = 3.0            # texels; wider is broader, softer gullies
rain_min_height = 0.15  # optional: no rain on the sea floor
```

A 513² hydraulic layer at the default rainfall bakes in about 0.4 s in a release build. A key that only the other kind reads (`iterations` or `talus_angle` on a hydraulic layer, `rainfall` on a thermal one) is a warning naming the keys the layer does read: before Flint#1693, hydraulic's `iterations` counted single raindrops, and a recipe that still sets it gets the default rainfall.

### Splat rules

Each `[[splat_rules]]` entry paints one `layer` (0 to 3) wherever the ground fits its bands, and a texel takes every rule it fits, their weights normalized:

```toml
# Grass on the gentle ground: full on the flat, gone at 45 degrees
[[splat_rules]]
layer = 0
height_max = 0.8
slope_max = 1.0

# Rock on every cliff and gully wall: from 45 degrees up, at any height
[[splat_rules]]
layer = 2
slope_min = 1.0

# The sea bed is no rule's: leave it unpainted, so no grass grows there
[splat]
fallback = "none"
```

- **Height** is the normalized height, 0 to 1: `height_min` and `height_max`, with the weight fading in over the band's outer tenth. A band that reaches 0 or 1 doesn't fade there, so the lowest texel and the summit are painted.
- **Slope** is rise over run: 0 is flat, 1 is 45 degrees, 2 is about 63. `slope_max` is a ceiling, the weight fading out as `1 - slope / slope_max`; `slope_min` is a floor, the weight fading in as `1 - slope_min / slope`. Leave either out and the rule has no limit that way. Two rules that meet at one slope (grass's `slope_max = 1.0`, rock's `slope_min = 1.0`) split the ground there sharply; overlap them (rock from 0.8, grass to 1.3) and they blend. Until Flint#1696 the bake measured the sine of the angle, so a slope never passed 1 and `slope_max = 1.0` was no limit at all; a recipe written before then paints steep ground differently now.
- **Noise** (`noise_amount`, `noise_scale`) breaks up a rule's edges.
- **`[splat] fallback`** is what a texel no rule covers gets: a layer at full weight (`fallback = 2`; layer 0 when the table is left out), or `"none"`, weights of 0. Grass reads no weight as no grass, and the terrain draws it black, so keep `"none"` for ground nobody sees, such as a sea bed. `flint gen` says how much of the map no rule covered and what it got: `coverage: layer 0 5.5%, layer 2 4.5%, ...; no rule covers 83.8%, left unpainted ([splat] fallback = "none")`.

![Relief's four layers meeting round a bay: sand on the shore, grass in the bowl, earth on the gully walls, rock on the crest](../images/terrain-relief-layers.jpg)

*Relief's five rules on its island. Grass covers the gentle ground and thins out past 45 degrees (`slope_max = 1.6`). Earth takes the gully walls (`slope_min = 0.7`), and rock takes every cliff steeper than about 60 degrees (`slope_min = 1.8`) and the summit. Sand covers the shore, and `[splat] fallback = 3` makes it the sea bed's too.*

The heightmap is a 16-bit greyscale PNG and the splat map an RGBA8 PNG at the same resolution, written as `<stem>_height.png` and `<stem>_splat.png`; point the `terrain` component's `heightmap` and `splat_map` at them, or skip the step and name the spec itself ([A Terrain Made From Its Recipe](#a-terrain-made-from-its-recipe)). Both are the bytes the editor's Ctrl+E export writes (the one bake, `flint_terrain::bake`, makes both), and the same spec and seed bake the same bytes every run. The summary says how much of the ground each layer covers.

The spec is checked against `terrain_v1`'s schema before anything is baked, by path. A key nothing reads is a warning with the key it was probably meant to be (``warning: `height_layers[1].octave` is not a parameter of the noise layer (did you mean `octaves`?)``), and `--strict` makes it an error. A value the bake can't use is an error that stops the run: a splat rule for a layer past 3, a `noise_type` that isn't one, a resolution over 4096. The terrain editor lists the same lines under its Save buttons while the file has them.

### Noise has a sign

A noise layer's raw values are signed: perlin, simplex and value lie in -1..1, ridged in 0..1 (`flint gen --describe terrain_v1` gives each type's range). `blend = "add"` doesn't mind, since the heights are normalized after the last layer. `multiply`, `min`, `max` and `overlay` do. Multiplying the hills by a slow perlin swell, to gather the mountains on one side, turns the land upside down wherever the swell is negative, and for some seeds that is the whole map: the hills sink under a `flatten` floor and erosion's per-texel speckle is all that normalizes (Flint#1695). `range = [from, to]` maps a layer's raw range onto `from..to` and holds it there before `amplitude` scales it, so a multiplier is never negative:

```toml
[[height_layers]]
op = "noise"
noise_type = "perlin"
octaves = 2
frequency = 0.55
blend = "multiply"
range = [0.0, 1.0]    # -1..1 onto 0..1: the swell scales the land, never flips it
```

`[1.0, 0.0]` inverts. A layer without `range` blends its raw values, as before. In the terrain editor it is the **Range** box under Amplitude, which shows the raw range while it's off.

### Saying where the land is

Noise is the same everywhere, so on its own a recipe can't ask for an island or for mountains in the north, and its hills run up to the map's edge and end there in a cut cliff. A `falloff` layer says where the land is: a shape over the map that keeps the heights so far where it is 1 and sinks them where it is 0. Put it after the noise and before any erosion, so the shore it leaves is worn too; a noise layer after it would bring land back to the border.

```toml
[[height_layers]]
op = "noise"
octaves = 6
frequency = 3.0

[[height_layers]]
op = "falloff"
shape = "island"     # "island", "edge", "radial", "gradient" or "line"
center = [0.5, 0.5]  # map coordinates: u along +X, v along +Z, 0 to 1
radius = 0.25        # whole this far from the center...
width = 0.2          # ...and gone this much further out

[[height_layers]]
op = "erosion"
kind = "thermal"
iterations = 30
```

![The same recipe and seed without a falloff (left) and with an island falloff (right)](../images/terrain-island-falloff.png)

That is [`tests/fixtures/scenes/terrain/island.terrain.toml`](https://github.com/chrischaps/Flint/blob/main/tests/fixtures/scenes/terrain/island.terrain.toml)'s recipe. With the falloff, every seed is an island: its border bakes to height 0 (`an_island_falloff_keeps_every_seeds_border_under_the_sea` checks 20 seeds). Without it, no seed's border was under the sea in 40 tried.

| Key | Default | What it does |
|-----|---------|--------------|
| `shape` | `"island"` | `island`: a disc that also fades out at the map's border, so the land never reaches the edge wherever the disc is. `edge`: only the border fades; the land fills the map but stops short of its edge. `radial`: a disc that may cross the border (a mountain in a corner). `gradient`: the land rises toward `direction` from the line through `center` (a coast along one side, mountains in the north). `line`: a band along `points` ([Landforms along a line](#landforms-along-a-line)) |
| `center` | `[0.5, 0.5]` | The disc's middle, or the line the gradient rises from |
| `radius` | `0.25` | How far from `center` the land is kept whole (`island`, `radial`), or from the line (`line`) |
| `width` | `0.2` | How far the shape fades out: past `radius` (`island`, `radial`, `line`), in from the border (`island`, `edge`), or past the line (`gradient`) |
| `curve` | `1.0` | The fade's exponent: above 1 shrinks the land toward where it is whole (steeper shores), below 1 widens it |
| `direction` | `[0, -1]` | Which way a `gradient` rises, as `[u, v]`; `[0, -1]` is toward -Z |
| `invert` | `false` | Keep the land outside the shape instead: a crater, a lake, a bay |
| `blend` | `"sink"` | `sink` pulls the heights toward the lowest of them where the shape is 0, so the border lands on the map's floor whatever the noise's sign. `multiply` scales the heights by the shape, which leaves the border mid-height where the noise around it is below 0. `add` raises the heights by the shape times `amplitude`: a plateau |
| `amplitude` | `1.0` | What `add` raises the shape by |
| `points` | none | `[[u, v], ...]`: the line a `line` follows, in order |
| `radii` | none | Each point's own `radius` (`line`), eased between points; unset, `radius` at every point |
| `weights` | none | Each point's share of the shape (`line`), eased between points; unset, 1 at every point |

The terrain editor's generate mode has a **+ Falloff** button, which puts the layer before the first erosion, and shows each field only for the shapes that read it (the gradient's direction as a compass angle; a line's points, which are drawn over the ground: [Drawing the line](#drawing-the-line)).

#### Landforms along a line

Discs, gradients and the border say where the land is, but not where a gully runs or a ridge stands: on their own those come from noise, wherever the noise puts them. A `line` falloff is a band along `points`, in order: whole within `radius` of the line, gone `width` past that. `radii` gives each point its own radius and `weights` its own share, both eased along each segment, so a couloir narrows at its neck and a gully fades out where it opens instead of ending in a wall. With `blend = "add"`, a negative `amplitude` carves along the line and a positive one raises it; with `invert` and `multiply`, the line is a cut through whatever is in the heights so far.

```toml
# A cliff band across the slope: a sharp rise, less the same rise spread wide
[[height_layers]]
op = "falloff"
shape = "gradient"
center = [0.5, 0.5]
direction = [0.0, 1.0]
width = 0.02
blend = "add"
amplitude = 0.12

[[height_layers]]
op = "falloff"
shape = "gradient"
center = [0.5, 0.36]
direction = [0.0, 1.0]
width = 0.3
blend = "add"
amplitude = -0.12

# A break: the band is gone along this line, a ramp through the cliff. It
# multiplies everything so far, so the band comes first and nothing else yet
[[height_layers]]
op = "falloff"
shape = "line"
points = [[0.66, 0.36], [0.63, 0.5], [0.6, 0.64]]
radius = 0.015
width = 0.03
invert = true
blend = "multiply"

# ...then the mountain's own rise and its noise...

# A gully down from the top: narrow at its neck, fading out where it opens
[[height_layers]]
op = "falloff"
shape = "line"
points = [[0.3, 0.95], [0.32, 0.82], [0.27, 0.7], [0.3, 0.58]]
radii = [0.012, 0.004, 0.01, 0.03]
weights = [1.0, 1.0, 0.8, 0.0]
width = 0.03
blend = "add"
amplitude = -0.1

# An arête: radius 0 and a curve over 1 make a sharp crest
[[height_layers]]
op = "falloff"
shape = "line"
points = [[0.92, 0.98], [0.84, 0.8], [0.8, 0.62]]
weights = [1.0, 1.0, 0.0]
radius = 0.0
width = 0.06
curve = 2.0
blend = "add"
amplitude = 0.14
```

![A slope with a cliff band across it broken by a ramp, a gully narrowing down from the top, and a sharp arête in the east](../images/terrain-line-falloffs.jpg)

That is [`tests/fixtures/scenes/terrain/lines.terrain.toml`](https://github.com/chrischaps/Flint/blob/main/tests/fixtures/scenes/terrain/lines.terrain.toml). The line is read at its **nearest point**: a place beside a joint takes the radius and weight eased to that point of its own segment, so a bend's outside is rounded and nothing steps where the weights change. One point is a disc; no points, nothing. SkiMountain draws its whole route network this way: three cliff bands and their breaks, a ledge, switchbacks round rock fins, forking gullies.

#### Drawing the line

A line's points are places on the slope, so the terrain editor lets you put them there. In its generate mode, tick a line falloff's **Draw over the ground** box (a height layer's, or a scatter rule's under **Scatter**). The line is then drawn over the ground. A solid ring round each point and the band's edges between them show where the shape is whole (its `radius`). Dashed ones further out show where it has faded to nothing (`radius + width`). A point's fill is its weight: a hollow point is a weight of 0. The colour says what the line does. Blue carves (a negative `add`), amber raises (a positive one), rose cuts through (`invert`), and white masks.

- **Drag a point** over the ground. The heights follow as you drag while the recipe bakes in under a quarter of a second, and once you let go otherwise.
- **Click the line** to add a point there. It takes the radius and weight the line already had at that place, so the land doesn't move until you drag it. **Shift+click** adds one at the nearer end. On a line with no points yet, a plain click sets the first.
- **Ctrl+click** a point, or choose it and press **Delete**, to take it away.
- **The wheel** over a point sets its radius, and **Shift+wheel** its weight. The panel lists each point's `u`, `v`, radius in metres and weight to type in, with buttons that hand `radii` or `weights` back to the layer's.
- **Ctrl+Z** and **Ctrl+Y** undo and redo the line's edits. **Esc** puts the line away.

Saving writes the new `points` (and `radii` and `weights`, once a point has its own) in place of the old lines and leaves the rest of the recipe as it was: comments, order and every other key. A point is written to four decimals (half a texel of a 4097² bake). `flint edit x.terrain.toml --line 5 --render out.png` draws the same picture as a still, `--line scatter.0.1` for a scatter rule's falloff (the rule, then its falloff), and a `--line` that names no line is refused with the recipe's lines listed.

![The gully of the recipe above in the terrain editor: its four points over the snow, a solid blue ring round each and the band's edges between them narrowing at the neck, dashed rings where it has faded, the last point hollow where its weight is 0](../images/terrain-line-editor.jpg)

*`flint edit lines.terrain.toml --line 5`: the gully, narrow at its neck and fading out where it opens onto the ledge.*

## A Terrain Made From Its Recipe

A `terrain` that names its spec (`spec = "land/hills.terrain.toml"`, found like any file the scene names, from the scene's folder up) is made from it each time the scene loads (Flint#1697). Its `[geometry]`, `[textures]` and `[grass]` are the terrain's settings, its height layers and splat rules are baked into the two maps, and nothing is copied into the scene or committed beside the recipe:

```toml
# land/hills.terrain.toml
[geometry]
width = 512.0
depth = 512.0
height_scale = 100.0
resolution = 513

[textures]
texture_tile = 18.0
roughness = 0.9
[textures.layers.layer0]
path = "grass_color.png"     # from the spec's own folder, as the terrain editor reads it
[textures.layers.layer2]
path = "rock_color.png"

[grass]
enabled = true
density = 45.0
```

**A key written on the component wins.** `height_scale = 60.0` beside `spec` draws the recipe 60 m tall; a key left out is the recipe's, and a key the recipe leaves out is the default the [schema](#component-schema) names. `seed` bakes the recipe at another seed than its `[seed] value`, so one recipe makes a row of islands. A `heightmap` or `splat_map` written beside `spec` is used in place of the bake's (a painted splat map over a baked shape).

**The bake is cached.** It is keyed by what the bake reads (the geometry, the height layers, the splat rules and the seed), so a change to a comment, a texture or the grass bakes nothing, and the same recipe is a cache hit with the same bytes: in memory for the run, and on disk in the procgen cache's folder (`.flint/procgen-cache/` at the project root, or `FLINT_PROCGEN_CACHE`; `0` keeps no disk copy). The disk keeps the newest bakes, at most 16 and at most 1 GB of them: a bake is 8 bytes a texel, so that is 14 bakes of a 3073 x 3073 range, or one alone when a single bake is bigger. Relief's 513 x 513 recipe, with its droplet erosion at `rainfall = 1.0`, bakes in about 0.9 s in a release build, and saving it while Relief plays rebuilds the island in under a second.

**The pixels are the baked PNGs'.** The heights are quantized to the 16 bits the PNG holds before the mesh is built, so a terrain made from its recipe and one made from the PNGs `flint gen` wrote from it draw the same pixels; `crates/flint-cli/tests/terrain_spec_cli.rs` holds the two byte for byte.

**Saving the recipe while `flint play` runs rebuilds the terrain.** The player looks at the spec four times a second (`--no-hot-reload` turns it off), bakes it again on a thread of its own so the frames don't stop, and then replaces the chunks, the material, the grass, the physics heightfield and what `terrain_height` reads, in one frame. A spec that no longer parses keeps the terrain as it was, with a warning naming the mistake.

**`flint check` holds the two together.** A key the component writes with another value than its recipe's is an `overrides-spec` warning naming the spec's key (`terrain.width = 400.0 overrides land/hills.terrain.toml's [geometry] width = 512`), as is a `heightmap` standing in for the bake; a spec that doesn't parse is a `bad-terrain-spec` error, and a key in it nothing reads a warning of the same code on the spec's file. A spec that isn't there is `missing-asset`.

```bash
flint check scenes/island.scene.toml      # the terrain against its recipe, and the recipe against its format
```

## What Grows On It

Nobody should write two thousand tree entities by hand. A recipe's `[[scatter]]` rules place its trees and rocks by the same tests its splat rules paint with: height, slope and layer (Flint#1825). Each placement is spawned when the scene loads, as a child of the terrain, and drawn and stood on like any model:

```toml
# land/pine_slope.terrain.toml
[[scatter]]
name = "pines"                   # seeds the rule, and names its trees
model = "pine"                   # models/pine.glb or a spec's name; a file path is from this recipe
density = 0.05                   # placements a square metre where every test passes in full
spacing = 3.0                    # no two closer, in metres
height_max = 0.8                 # the treeline, in normalized height
height_fade = 0.7                # thin over most of the band: a forest that thins with altitude
slope_max = 0.9                  # rise over run, as a splat rule's
noise_amount = 0.6               # clumps and glades
scale = [0.7, 1.35]              # a uniform scale, picked between the two
sink = 0.15                      # metres into the ground, so a trunk on a slope shows no gap
collider = { radius = 0.25, height = 5.0 }   # a static capsule from the ground up

[[scatter]]
name = "boulders"
models = ["rock_a", { asset = "rock_b", weight = 3 }]
layer = 2                        # only where the splat map is rock...
layer_min = 0.6                  # ...for at least this much of the texel
density = 0.004
spacing = 6.0
```

![A mountainside the recipe forested: pines thick on the valley's meadow, thinning up the slope to the treeline, none on the ridge](../images/terrain-scatter-forest.jpg)

*The terrain package's golden `terrain-forest`: one `[[scatter]]` rule, 391 pines, and no tree in the scene file.*

**A rule's tests are a splat rule's.** `height_min` / `height_max` are normalized heights (0 the lowest point, 1 the summit), `slope_min` / `slope_max` rise over run, and each fades its density toward its edges as a splat rule fades its weight; `height_fade` is how much of the band each inner end fades over (0.1, a splat rule's edge, is a sharp treeline). `layer` keeps a rule to ground the splat map paints that layer, and `noise_amount` and `noise_scale` break the density into clumps. `yaw` turns each placement about Y by up to that many degrees (360 unless said), and `max` caps a rule's count (a terrain places at most 100,000, with a warning past it).

**The tests read the maps the terrain is drawn with** (Flint#1985). A terrain whose component names its own `heightmap` or `splat_map` in place of the recipe's bake is planted on those: the height and slope bands read the drawn heights, and `layer` reads the painted splat map as the ground reads it. A hand-painted ski slope whose splat map paints forest strips between its lanes gets its trees in the strips and none on the lanes, though the recipe's own bake is flat. A splat map that can't be read is warned, and no rule with a `layer` plants on it. A terrain made from its recipe alone tests the bake, as it always has, tree for tree.

**The same trees every load.** Each rule throws one dart into each cell of a grid `spacing / √2` on a side, jittered in the cell, keeping it with the rule's chance where no tree of the rule already stands within `spacing`. Every draw comes from the terrain's seed, the rule's name and the cell, so a scene places the same trees at the same positions every load, and an edit to one rule moves no other rule's. A tree is named for its cell (`<terrain>__pines_12_40`) and its entity id comes after the scene's own, so adding a forest moves no id another entity relies on.

**Trunks a skier hits.** `collider = { radius, height }` gives each placement a static body and a `capsule` standing on the ground, in the model's metres and scaled with it; `collider = false` (the default) gives none, for distant or decorative rules. A playtest stands on them as the window does: `crates/flint-cli/tests/terrain_scatter_cli.rs` throws a ball at a trunk and it stops short of the trunk's axis by the two radii. **Colliders cost a step.** Measured in a release build of `flint playtest` on a 160 m slope with 20 falling balls (RTX 5070 laptop, a busy machine): the scene loads in 2 ms bare, 23 ms with 5,000 placements and no colliders, 45 ms with them; a frame of one physics step is 0.2 ms bare, 0.3 ms with 5,000 placements and no colliders, and was 1.7 to 2.9 ms with 5,000 trunk colliders, about the same with nothing moving. Since #1839 a physics step with 5,000 still trunks costs about 10 us, and about 0.2 ms with a few balls rolling among them, most of it Rapier's broad phase (#1962). Give colliders to the trees a player can reach, and `collider = false` to a second rule for the rest.

**A model is found as the recipe's textures are** (Flint#1880). A `model` written as a file, with its extension (`../models/pine.glb`), is looked for from the recipe's own folder first, as its layer textures are, so a recipe copied into a game or named from a scene in another folder still draws its forest. A bare name (`pine`) is a `models/` file or a procgen spec's name, found by the scene's search as any `model.asset` is. `flint check` looks in the same places and lists them when it finds nothing.

**Trees keep off the rock** (Flint#2280). A recipe's `[[rock]]` (below) is placed before its scatter, and no placement's trunk stands in a piece, in the way between a wall's line and its face (a slot's floor, a shelf in front of a wall written with an `offset`), or within the rule's `rock_clearance` of either: 2 m unless said, measured from the trunk's collider when it has one, so a skier traversing a wall's foot has the snow along it. `rock_clearance = 0` lets a tree stand against a face, never in it. Before, the Cliffs with an ordinary forest rule added grew 1,121 pines, 20 of them inside rock and 5 in the slot's 7 m way; now 1,081 stand, the nearest trunk 2.08 m off the rock's own faces. A recipe with no rock places the same trees as before, to the bit.

**Saving the recipe while `flint play` runs plants it again**, as it bakes the ground again: the old placements are despawned, their bodies with them, and the new ones spawned in the same frame.

### A stand where the recipe says

Height, slope, layer and noise put a forest where the ground suits it, and noise clumps it wherever the noise happens to. A tree stand on a route is designed: the gap through it is the line a skier takes, and its edge is where the route turns. A rule's `[[scatter.falloff]]` tables say where it grows (Flint#1989). Each is a falloff as a height layer's ([Saying where the land is](#saying-where-the-land-is)), with the same keys and map coordinates. They run in order on a factor of the rule's `density` that starts at 1:

- `sink` (the default) and `multiply` multiply the factor by the shape: a stand whole within `radius` that fades to nothing over `width`, or, with `invert`, a gap through one.
- `add` raises the factor by the shape times `amplitude`: a stand denser than the forest round it, which grows at the rule's own `density` everywhere else.

```toml
[[scatter]]
name = "pines"
model = "../models/pine.glb"
density = 0.004                 # the forest round the stand
spacing = 2.5

# The stand: fifteen times as thick within 29 m of the middle, back to the
# forest's own 19 m further out
[[scatter.falloff]]
shape = "radial"
center = [0.5, 0.5]
radius = 0.18
width = 0.12
blend = "add"
amplitude = 14.0

# The route's way through: no trunk within 4 m of the line
[[scatter.falloff]]
shape = "line"
points = [[0.56, 0.95], [0.44, 0.68], [0.57, 0.42], [0.47, 0.05]]
radius = 0.025                  # 4 m of a 160 m map
width = 0.0125                  # the stand back 2 m past that
invert = true
```

![A snow slope seen from above its foot: a round stand of pines in a sparse forest, and a route winding down through the stand with no trunk in it](../images/terrain-scatter-stand.jpg)

*[`tests/fixtures/scenes/terrain/stand.scene.toml`](https://github.com/chrischaps/Flint/blob/main/tests/fixtures/scenes/terrain/stand.scene.toml): one rule and its two falloffs, 221 pines.*

An inverted `line` is a route's way through: its shape is whole within `radius` of the line, so inverted it is 0 there, and no trunk stands within that distance of it. Where the line runs inside the stand, the gap is the stand's; where it runs past, it is the forest's. A falloff's distances are in map coordinates (0 to 1 across the terrain), so a 4 m gap on a 160 m map is `radius = 0.025`. On a range in tiles they span the whole range, as the heights' falloffs do.

**`spacing` still holds.** A dart is kept with the chance `density × factor × cell area`, and a cell holds one dart, so past one dart a cell (`2 / spacing²` a square metre) a stand is no thicker. `flint check` says when an `add` asks for more than that, and when a `line` has no `points` (its shape is 0 everywhere, so a stand of it places nothing). A rule with no falloff places what it did before, tree for tree. A stand that needs its own count gets its own rule: the scene's load line counts each rule (`scatter: pines 221 in 8 ms`). The terrain editor lists each rule's falloffs under **Scatter** in its generate mode. A **+ Falloff** there adds a stand in the middle, and an edit is written to the recipe when it is saved.

**Shape it where you can see it.** The terrain editor shows where each rule grows: tick **Show where each rule grows** in its Scatter section, or press G. Each tree a scene would plant is a dot in its rule's colour, with a legend of each rule's count. They are the same trees: the editor places them as a scene does, over the same bake at the same seed. Drag a stand's radius and its edge moves on the next frame. Drag a gap's radius and the band widens. There's no bake for it, since the rules don't change the bake. A dot the ground hides from the camera isn't drawn, so the far side of a ridge reads as the view does. `flint edit x.terrain.toml --show-scatter --render out.png` draws the same picture as a still and prints each rule's count (`scatter: pines 221 (placed in 6 ms)`). Without the flag a still has no dots.

![The same slope in the terrain editor, from the scene's camera: an orange dot where each of the 221 pines stands, the stand and the route's gap through it plain, and a legend reading pines 221](../images/terrain-scatter-overlay.jpg)

*The stand's recipe in `flint edit --show-scatter`, from the scene's camera: a dot under each tree of the picture above.*

### Trees past a distance

A forest that reaches the horizon is tens of thousands of trees, and past a few hundred metres each is a few pixels. A rule's `impostor` draws its trees there as **impostors** (Flint#1892): a card that turns to the camera and shows the model as it was baked from that side, every tree of a model in one draw.

```toml
[[scatter]]
name = "pines"
model = "../models/pine.glb"     # a model file: its impostor is baked from it
density = 0.07
spacing = 4.0
impostor = { distance = 300.0, fade = 40.0, thin = 700.0 }
```

- **`distance`** (250 unless said) is where a tree's card starts to take over from its mesh, measured from the camera to the tree; over the next **`fade`** metres (40) the two trade pixels in a fine dither, so a tree never pops as it changes (the mesh keeps a pixel the card doesn't, and the other way about). Both scale with the renderer's draw-distance setting. `fade = 0` is a cut.
- **`thin`** (0: never) thins the cards out past that many metres, as the grass does: a forest seen from twice as far keeps half its trees, each leaving one shrinking away rather than vanishing, and the ones left widen a little so the hillside stays covered.
- **`mesh = false`** makes trees that are only ever cards: no entity, no mesh, no collider, for hillsides no one reaches. A terrain places up to 1,000,000 of those, apart from the 100,000 trees it spawns.

The impostor is baked on the CPU the first time a scene loads it: the model from 64 directions over the upper half of the sphere, colour and normal, kept in `.flint/procgen-cache/` by the model's bytes (a pine took 162 ms, then 29 ms from the cache). The cards are lit by the sun from their baked normals and cast into the sun's shadows. A scatter model named by a procgen spec has no file to bake yet: its trees stay meshes, with a warning.

**What it costs.** On an RTX 5070 laptop at 1080p, the Mountain grown to 50,142 pines (`tests/fixtures/scenes/terrain/forest_far.scene.toml`, every tree past 300 m a card, thinned past 700 m) draws a frame in 2.2 ms of GPU from the bowl's lip, against 2.8 ms with every tree a mesh and 1.35 ms for the Mountain's own 2,300 pines. The cards save about half of what the meshes cost, but drawing twenty times the trees still costs more: a forest to the horizon wants fewer trees far off (`thin`), and past a kilometre no trees at all: [forest tiles](#forest-tiles-past-a-kilometre).

**The GPU culls them and lights each pixel once** (Flint#1935). Before the shadows, a compute pass for each camera keeps the trees whose cards would draw: past their handover, inside the view, and not behind what the last frame drew there. The camera's depth is kept after the scene as a small pyramid of its farthest values, so whole stretches of forest behind a ridge or a near stand cost nothing. The cards then draw twice. First only their depth goes down, then they are lit where they are still in front, so a card a nearer one covers is never lit. From the bowl's lip the cards' share of the scene pass falls from 0.88 to 0.65 ms. From a skier's camera, where more is hidden, it falls from 0.55 to 0.32 ms. Each shadow cascade draws only the tiles inside its own view. The quality keys `impostors.occlusion` and `impostors.prepass` turn the two parts off, to compare.

### Forest tiles past a kilometre

Past a rule's `impostor.tile` metres (0, never, unless said) its cards give way to **forest tiles** (Flint#1936): each square of ground the cards are grouped in (128 m, or a far ring's 512 m) becomes one shell laid over its trees' tops, so a forest's cost stops growing with its trees there.

```toml
impostor = { mesh = false, thin = 500.0, tile = 1200.0 }
```

- **The handover** is the cards' dither again, a square at a time: from `tile` to 1.25 times it, measured from the camera to the square's middle, the square's cards and its shell take complementary pixels of the same pattern, and past it the square draws no card at all (the GPU's cull skips it whole). The band scales with the draw-distance setting, as the cards' does. Keep `tile` past the cards' own handover (`distance + fade`); `flint check` warns otherwise.
- **The shell** is 16 x 16 cells a square, one lattice across the world so two squares meet on the same heights. Each vertex holds how many trees stand round it and how big they are. Under it, each pixel's ray walks the cells below the shell. A cell holds a tree with the forest's chance there, as a cone at a spot fixed in the world, so the trees stand up seen across a valley and keep their places as the camera moves.
- **It is the cards' forest.** The cones' spacing, width and depth are the thinned cards' at the band's end (a kept card's share, how much wider it draws), and their colour, cover and lighting are read from the cards' own impostor, from overhead to the horizon. So from the glade, the same stretch of valley drawn as cards and as tiles covers the same share of the picture within 2% at every distance, and the colour is within a few levels. Past the band the forest keeps the density it had there, out to the horizon, where the cards would go on thinning.
- **Shadows**: a tile casts into the farthest sun cascade alone, the only one that reaches it. A far ring's cast none, as the ring casts none.

**A far ring's forest is tiles by its recipe.** Its hillsides carry no placements past the band: the ring places its cards only out to where the band ends from the playable ground, and its tiles are drawn from the forest its rules would grow, as a density over the whole ring (each rule's height band, slope, layer and noise, as the darts are tested). So the Mountain's far ring is forested out to its edge, 15 km off, where its cards stopped at `far_reach`. Its 129 tiles are made in about 0.3 s of the load.

**What it costs.** From the Mountain's headwall (`far.scene.toml`, RTX 5070 laptop, 1080p, the least of three alternated runs), the ring's forest as tiles draws a frame in 1.21 ms, and 1.22 with twice the trees. As cards alone the frame grows with them: 1.13 ms to 1.16, and 1.14 to 1.19 with the cards reaching the horizon. The tiles cost about 0.07 ms more than cards at the Mountain's own density, since every pixel of forest walks its crowns, but that cost is per pixel and the cards' is per tree. Flown toward the forest (`forest_far_flight`), the dithered handover adds no change from frame to frame over cards alone (`impostor_pops.py`: 2.9 patches a frame past 48 levels in the band, both), where a hard switch adds 4.3.

**`flint check` holds them as it holds the rest of the recipe.** A key a rule doesn't read is a `bad-terrain-spec` warning naming what was meant (`scatter[0].spacnig`), a model neither a file nor a spec is a `missing-asset` error at the rule, and a rule with no model, two rules of one name, an empty band or `collider = true` (which has no size) are warnings. `flint gen --describe terrain_v1` lists every key.

## Rock Set Into It

A heightfield holds one height a sample, so a cliff drawn on one is a slope a sample wide, smeared and rounded at its top; it can't stand vertical, and it can't overhang. A recipe's `[[rock]]` rules stand rock where the land needs it, as convex meshes set into the snow (Flint#1988, ADR 0146): a wall over a bench, a ledge's lip, a slot between two walls, a fin standing alone. The floor a skier stands on stays the heightfield; the rock is only walls.

```toml
# A rock band along the foot of a step, facing downhill
[[rock]]
name = "wall"                    # seeds the rule, and names its pieces
points = [[0.735, 0.55], [0.5, 0.548], [0.265, 0.55]]   # [u, v], as a line falloff's
height = 13.0                    # metres over the ground at its foot
depth = 9.0                      # how far each piece reaches back from its face
piece = 6.0                      # each piece's length along the line
straight = 2.5                   # the face is one plane to here, over its foot
bank = 0.4                       # snow banked this high against its foot...
bank_width = 3.0                 # ...easing out over this much
color = [0.50, 0.48, 0.47]       # sRGB: what the textured face averages to
strata = 1.0                     # the beds' thickness, a scale
dip = 0.0                        # their tilt along the line, degrees
overhang = 0.4                   # the share of runs with a roof over the face

# A lip flush with the bench's edge, its far side the cliff below
[[rock]]
name = "lip"
points = [[0.265, 0.47], [0.735, 0.47]]
from = "line"                    # height over the ground on the line...
height = 0.0                     # ...so its top is the bench's
depth = 10.0
bank = 0.0

# A slot down the fall line: 7 m between its walls
[[rock]]
name = "slot"
points = [[0.5, 0.355], [0.5, 0.12]]
side = "both"                    # left, right, both, or fin
offset = 3.5                     # metres from the line to each face
height = 6.0
```

**Which side.** A rule's rock stands on the left of its line, going from its first point to its last, facing the line; `side = "right"` the other side, `"both"` a slot between two walls, and `"fin"` a blade astride the line with a face each side, `2 * offset` thick. `offset` is how far each face stands from the line, so a slot's walls are `2 * offset` apart: the Cliffs' slot measures 6.999 to 7.001 m between its colliders at every place its gauge casts across it.

**The pieces.** A line is cut into pieces a segment at a time, their lengths varied about `piece` metres, each a block cut by a few planes: its top sloped, its edges chamfered, its face falling back and breaking above `straight`, three or four fractures across its upper corners. So the faces are flat and crisp from a skier's height and from 500 m, and no two pieces are alike; the tops of a band undulate together along it, so it reads as one rock. A piece reaches `sink` metres under the lowest ground beneath it. Every piece is the same every load: its draws come from the terrain's seed, the rule's name and its place along the line.

**Roofs.** Over runs of a band's pieces (`overhang`, the share of runs, default 0.4) a roof juts out over the face: a slab of its own, a convex solid with its own collider, its underside at least 1.5 m above `straight`, so what is below it reads as rock weathered back under a harder bed. A fin has none, nor a line's end pieces, nor a `from = "line"` rule; a slot's roofs jut at most a quarter of `offset`.

**The rock's face.** Each face is textured with bedded stone (Flint#2281): beds 0.25 to 2.2 m thick, their partings, joints, stains, streaks and lichen, and a normal map of the same, laid flat on the face itself, so a face at any angle shows the stone unstretched. A face that stands is unrolled along its level line, so a bed is one height all along a band, and the beds lie at the same heights in every rule: a slot's two walls, a wall and its lip, show one set of strata. `strata` scales the beds (2 twice as thick), `dip` tilts them along the line in degrees. `color` is what the face averages to, varied a little a piece.

**Snow on its ledges.** Where a face looks up, snow lies on it (`snow`, 0 bare to 1 every ledge white): more the more the face looks up, toward the back of a ledge and high on a piece, in patches. It is a skin of its own a few centimetres proud of the rock, its edge ragged where the share runs out, so from 500 m a band reads as dark rock lined with white.

**A face to slide along.** Below `straight` a face is one plane from piece to piece, and where the line turns into the rock the pieces either side are trimmed to each other's face: a crease, never a step. The ground meets it level: under a piece the terrain is lowered beneath the rock's top, so it never pokes through, and in front of a face it banks up against its foot (`bank`, `bank_width`), the bank running on into the rock for a cell and a half so the snow neither drops nor rises at the face. The Cliffs' playtest drives a ball along the wall's foot at 14 m/s, pressed into it, and it is never more than 1.6 cm off the snow.

**Colliders.** Each piece is a static body whose collider is the hull of its own corners (`collider = { shape = "convex", points = [...] }`), so it stands in a playtest with no renderer as in the window; `collider = false` draws a rule's rock only. **Drawing** is one mesh a rule, the rock and its snow two parts of it: the Cliffs' 99 pieces are 5 meshes of 17,672 triangles (4,140 of rock, the rest snow), and cost its scene pass 0.02 ms at 1080p on a laptop RTX.

**Placed after the bake**, as scatter is, and before scatter, which keeps its trees off it (`rock_clearance`, above): `flint gen`'s heightmap is the land before rock, and a rule changes no bake key. Pieces are named `<terrain>__rock_<rule>_<n>` and a rule's mesh `<terrain>__rocks_<rule>`, children of the terrain; a saved recipe places them again. On a range of tiles each tile spawns the pieces standing on it, and carves its own samples and its neighbours' ring as the next does.

**On a range that streams** (Flint#2279) the rock is placed once over the whole range, from the range's bake, and kept beside it while the bake is in memory, so the four tiles of a 2 x 2 range place it once, not four times; each tile carves its own samples from that one placing as it is made on the worker, so a seam between tiles is the same height from either side. A tile's pieces, its colliders, come in with it and go with it, despawned the moment the tile is taken out; its rock's meshes are drawn from the scene's bind, in or out, as a tile's stand-in is, so a cliff on the far side of the valley stands there before you get near it. The Cliffs' recipe cut 2 x 2 places the same 99 pieces in the same places as drawn whole, its slot reads 6.999 to 7.001 m across its 28 places, the walls on two tiles, and the traverse passes along the wall across the tiles' border; a camera flying away from a tile's fin and back meets the same colliders, to the bit, every run. A tile's trees and its rock are told apart by the recipe's own rule names: a scatter rule called `rocks` is still trees.

**`flint check`** names a rule with fewer than two points, a piece, depth, bank width or `strata` not over 0, a negative offset (a fin's must be over 0), an `overhang` outside 0 to 1, a `dip` past 45 degrees and two rules of one name.

## Texture Tiling

Layer textures are **tiled** across the terrain surface based on world position, not the terrain UV. The `texture_tile` field controls how many times the texture repeats per 100 world units:

| `texture_tile` | Repetitions per 100 units | Good for |
|----------------|--------------------------|----------|
| 4.0 | 4x | Large rock formations |
| 12.0 | 12x | General ground cover |
| 24.0 | 24x | Fine detail (grass blades) |

Higher values produce finer detail but may show visible tiling at a distance.

## Layer Surfaces

A layer can say more than its colour. Each of the four takes four keys, on the component or in its recipe's `[textures.layers.layerN]`, and each is blended by the splat weights as the colours are:

| Component key | Recipe key | What it does |
|---|---|---|
| `layerN_normal` | `normal` | A tangent-space normal map: ripples, crust, strata. Green up (OpenGL's, glTF's), read linear, tiled as the colour is |
| `layerN_roughness` | `roughness` | The layer's own roughness. Unset, the terrain's `roughness` |
| `layerN_triplanar` | `triplanar` | Sample the layer from all three world axes, blended by the surface's normal, so it doesn't stretch down a cliff. Off by default |
| `layerN_sparkle` | `sparkle` | How much the layer [glitters in the sun](#snow-that-glitters): 0 none, 1 sunlit snow's worth, 4 the most. 0 by default |

This is what makes snow readable. Ice and powder are both white-ish; what tells them apart under a sun is how they take its light: ice is glossy (`roughness` 0.1 to 0.2) and throws the sun's sheen back at you, powder is matt (0.9 and up) and only brightens. Wind ripples in a normal map show which way the snow lies, and a rock band drawn triplanar keeps its strata level on a 60-degree wall instead of smearing them down it.

```toml
[entities.slope.terrain]
heightmap = "snow/height.png"
splat_map = "snow/splat.png"
texture_tile = 20.0
roughness = 0.9
layer0_texture = "snow/powder.png"          # R: powder
layer0_normal = "snow/ripples_normal.png"
layer0_roughness = 0.95
layer1_texture = "snow/ice.png"             # G: an ice chute
layer1_roughness = 0.12
layer2_texture = "rock.png"                 # B: the cliff
layer2_triplanar = true
```

The same in a recipe, its paths from the recipe's folder:

```toml
[textures.layers.layer1]
path = "snow/ice.png"
roughness = 0.12

[textures.layers.layer2]
path = "rock.png"
triplanar = true
```

![A snow slope under a low sun: matt rippled powder, a glossy ice chute down its middle, and a rock cliff drawn triplanar behind](../images/terrain-snow.jpg)

*The terrain package's `terrain-snow` golden (`packages/terrain/goldens/scenes/snow.scene.toml`): the powder is rippled and matt, the ice chute takes the sun, and the cliff's rock stands up its face.*

A terrain that sets none of these draws through the shader it always did, byte for byte. One that sets any draws through the layered one, which costs a few more texture reads a pixel: a normal map one more for its layer, a triplanar layer three reads where it had one (six with a normal map). Turn on only what a layer needs. The [debug views](#rendering) show what the layers do: `--debug-mode normals` draws the mapped normals, `--debug-mode metalrough` the blended roughness in green.

A script changes a layer's roughness and triplanar while the game runs, as it changes the terrain's own `roughness`: snow that ices over through the afternoon is one tween.

```rust
fn on_init() {
    // The chute glazes over the first minute of the run
    tween(get_entity("slope"), "terrain.layer1_roughness", 0.12, 60.0, "linear");
}
```

The first surface a script gives a plain terrain switches it to the layered shader from that frame, and a terrain whose every surface is plain again draws through the plain one. A layer's normal map is read when the scene loads: a script's change to `layerN_normal` waits for the next load, and so does one to `layerN_sparkle`.

To tune them by eye, open the recipe in the terrain editor (`flint edit x.terrain.toml`). Each row of its **Texture Layers** panel has the layer's colour and normal map paths (each with a browse button, which writes the picked file as a path from the recipe's folder), a **Roughness** slider and a **Triplanar** box. A layer with no roughness of its own shows the terrain's, dimmed and marked *terrain's*; dragging it gives the layer its own, and **Unset** hands it back. A roughness or a triplanar box draws on the next frame: it is written into the material in place, with no bake and no file read, so you can drag the ice from 0.4 to 0.15 and watch the sheen come up. A path is read again once you stop typing. Save writes only what you changed into the recipe as it lies on disk, so setting the ice to 0.15 adds `roughness = 0.15` under `[textures.layers.layer1]` and leaves every comment, blank line and other key where it was.

The editor draws its heights quantized as a scene's terrain from the recipe has them, so its still (`flint edit x.terrain.toml --render out.png`, which takes `flint render`'s camera flags) is pixel for pixel `flint render`'s of a scene holding the recipe and nothing else, from the same camera.

### Snow that glitters

Sunlit snow flashes: each crystal is a tiny mirror turned its own way, and the few that face halfway between the sun and your eye send the sun back at you. `sparkle` gives a layer that (Flint#2425):

```toml
[textures.layers.layer0]        # powder
path = "snow/powder.png"
sparkle = 1.0

[textures.layers.layer1]        # wind crust: fewer faces left
path = "snow/crust.png"
sparkle = 0.4
```

`sparkle` says how many crystals flash, not how bright each one is: about one in a hundred at 1, where the sun and the view let them. They lie 2 cm apart on a lattice fixed to the world, so each stays where it is and flashes or goes dark as you move past. Farther off the lattice grows with the pixel, so a flash stays about a pixel wide, and the flashes thin out from 80 m and are gone by 240.

They need a sun: the scene's first directional light is the one they mirror, in its colour. Shade has none, and neither does a slope turned from the light. Each flash is brighter than the snow round it, so `bloom` gives it a halo. [Tracks](#tracks-in-the-snow) lose them: snow pressed into a groove keeps a fifth, and snow a skid churned keeps none. A layered terrain with no `sparkle` draws as it did.

## Component Schema

A field left out is its recipe's when the terrain names one, and the default below otherwise. The schema writes no defaults into the component (since Flint#1697), so the scene file says only what it chose.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `spec` | string | | The `.terrain.toml` the terrain is made from, found like `heightmap` ([A Terrain Made From Its Recipe](#a-terrain-made-from-its-recipe)) |
| `seed` | i64 | the spec's | The seed the recipe bakes at |
| `heightmap` | string | the bake's | Path to grayscale PNG, from the scene's directory or any directory above it up to the project root ([where the engine looks](assets.md#where-the-engine-looks-for-a-file)) |
| `width` | f32 | 256.0 | World-space extent along X axis |
| `depth` | f32 | 256.0 | World-space extent along Z axis |
| `height_scale` | f32 | 50.0 | Maximum height in world units |
| `chunk_resolution` | i32 | 64 | Quads per chunk edge, so a chunk has one more vertex than that a side |
| `lod_distance` | f32 | 0.0 | Metres within which a chunk draws every vertex; coarser past it ([Distance LOD](#distance-lod)). 0 draws every chunk whole |
| `load_radius` | f32 | 0.0 | Metres from the camera within which a streamed terrain is in ([Tiles That Stream](#tiles-that-stream)). 0 keeps it in always |
| `unload_radius` | f32 | 1.25 x `load_radius` | Metres past which a streamed terrain goes; never less than `load_radius` |
| `texture_tile` | f32 | 16.0 | Texture tiling factor per 100 world units |
| `splat_map` | string | the bake's | Path to RGBA splat map PNG |
| `layer0_texture` | string | none | Layer 0 texture (splat R channel) |
| `layer1_texture` | string | none | Layer 1 texture (splat G channel) |
| `layer2_texture` | string | none | Layer 2 texture (splat B channel) |
| `layer3_texture` | string | none | Layer 3 texture (splat A channel) |
| `metallic` | f32 | 0.0 | PBR metallic value for terrain surface |
| `roughness` | f32 | 0.85 | PBR roughness value for terrain surface |
| `layer0_normal` ... `layer3_normal` | string | none | A layer's normal map ([Layer Surfaces](#layer-surfaces)) |
| `layer0_roughness` ... `layer3_roughness` | f32 | `roughness` | A layer's own roughness |
| `layer0_triplanar` ... `layer3_triplanar` | bool | false | Sample the layer from all three axes |
| `layer0_sparkle` ... `layer3_sparkle` | f32 | 0.0 | How much a layer glitters in the sun ([Snow that glitters](#snow-that-glitters)) |

## Grass

The grass is grown by the grass package's `[with.terrain]` part (#1742), so with `grass = false` under `[packages]` a terrain grows no grass and its `grass.*` keys draw nothing ([Grass on Any Ground](grass-ground.md)).

Terrain can carry a GPU-instanced grass layer. A compute shader scatters **tufts**, each a handful of slim curved blades fanned from one root; gusts cross the field as waves, a passing foot bends it, and the blades near the camera cast shadows. Nothing is authored by hand: density comes from the splat map, so grass grows exactly where the grass layer is painted.

Far from the camera the tufts thin out while the ones left are drawn wider, so the field stays as full at 60 metres as at 6 for a fraction of the triangles, and a blade is never thinner than a pixel. Over the last stretch before `max_distance` the tufts sink into the ground, so the grass has no edge.

![Rolling meadow with instanced grass](../images/grass-meadow.png)

*The Rolling Meadow demo: stylised grass driven by the splat map's red channel, with golden-hour lighting.*

Grass is a block of dotted keys on the same `terrain` component:

```toml
[entities.ground.terrain]
heightmap = "terrain/heightmap.png"
splat_map = "terrain/splatmap.png"
width = 384.0
depth = 384.0
"grass.enabled" = true
"grass.preset" = "meadow"
"grass.density" = 30.0
"grass.max_distance" = 100.0
"grass.fade_start" = 70.0
"grass.blade_height" = 0.43
"grass.color_base" = [0.05, 0.18, 0.03]
"grass.color_tip" = [0.17, 0.42, 0.08]
"grass.wind_direction" = [0.8, 0.0, 0.6]
"grass.wind_strength" = 0.09
```

### From natural to toon

`grass.preset` names a bundle of the keys below, and every key written beside it wins: a preset is where a field starts, never a lock. It leaves the field's colours, its reach, where it grows and the wind's direction alone, so a scene keeps its palette.

| Preset | What it is |
|--------|------------|
| `meadow` | The defaults: a soft natural meadow, knee-high, lightly curved |
| `lawn` | Short, dense and even, with little wind in it |
| `wild` | Tall, bent over, patchy and half dry: an unmown field |
| `tufts` | Separate tight tufts of pointed blades, softly shaded |
| `toon` | Broad blunt blades in flat bands of colour, lit as one smooth surface |

![The five grass presets on one hillside](../images/terrain-grass-presets.jpg)

*The five presets on the same slope, with nothing else changed: `flint render scene.toml --sweep ground.terrain.grass.preset=meadow,lawn,wild,tufts,toon`.*

Between them the look runs on a few keys. `blades`, `spread`, `blade_width`, `blade_taper`, `blade_curve` and `blade_lean` shape a tuft, from fine upright blades to broad leaves. `soft_shading` chooses between each blade catching the light on its own face (0, the realistic end) and the whole field lit as its ground lies (1, the painted end); `color_bands` cuts colour and light into flat steps. `patchiness` gathers height, dryness and tone into drifts `patch_size` across rather than varying tuft by tuft.

**Colours are the grass's own, lit as the ground is.** Grass takes the sun as the ground under it does, so pick greens near your ground texture's: a natural green is about `[0.05, 0.16, 0.03]` at the root and `[0.17, 0.4, 0.08]` at the tip. A green that looks right as a flat swatch on a screen is far too bright in sunlight.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `grass.enabled` | bool | false | Turn the grass layer on |
| `grass.preset` | string | "meadow" | A bundle of the keys below to start from: `meadow`, `lawn`, `wild`, `tufts` or `toon` |
| `grass.density` | f32 | 16 | Tufts per square meter |
| `grass.max_distance` | f32 | 80 | Meters from the camera where the grass ends |
| `grass.fade_start` | f32 | 60 | Meters from the camera where tufts start sinking into the ground, gone by max_distance |
| `grass.lod_distance` | f32 | 10 | Meters from the camera where tufts start thinning out, the ones left drawn wider so the cover holds; 0 never thins |
| `grass.density_source` | string | "splat" | `splat` reads the splat map; `map` is reserved for a dedicated density texture |
| `grass.density_layer` | i32 | 0 | Which splat layer drives grass density, 0=R |
| `grass.density_threshold` | f32 | 0.1 | Min splat weight to spawn grass 0..1 |
| `grass.blades` | i32 | 4 | Blades in a tuft, 1 to 8 |
| `grass.spread` | f32 | 0.85 | How far a tuft's blades stand from its root, as a share of the room between tufts: 0 a tight tuft, 1 an even field |
| `grass.blade_width` | f32 | 0.03 | A blade's width at its widest, in meters |
| `grass.blade_height` | f32 | 0.4 | Base blade height in meters |
| `grass.height_variation` | f32 | 0.35 | Random height scale variation 0..1 |
| `grass.blade_taper` | f32 | 0.35 | Where a blade narrows: 0 parallel sides and a blunt round tip, 1 a straight taper from root to point |
| `grass.blade_curve` | f32 | 0.6 | How a blade leans: 0 straight as a spike, 1 upright at the root and curling over at the tip |
| `grass.blade_lean` | f32 | 0.4 | How far blades lean out from their tuft, 0 bolt upright |
| `grass.color_base` | vec3 | [0.05, 0.16, 0.03] | Dark base color (RGB linear) |
| `grass.color_tip` | vec3 | [0.17, 0.4, 0.08] | Bright tip color (RGB linear) |
| `grass.color_dry` | vec3 | [0.4, 0.34, 0.13] | Dry/dead tint (RGB linear) |
| `grass.dry_amount` | f32 | 0.15 | Dry grass mix amount 0..1 |
| `grass.patch_size` | f32 | 3 | Meters across a patch of taller or drier grass |
| `grass.tone_variation` | f32 | 0.35 | How much tufts differ in brightness, 0 all one green |
| `grass.patchiness` | f32 | 0.6 | How much height, dryness and tone gather in patches rather than varying tuft by tuft, 0..1 |
| `grass.color_bands` | i32 | 0 | Flat steps of colour and light, for a toon look; 0 shades smoothly |
| `grass.soft_shading` | f32 | 0.5 | 0 each blade catches the light on its own face, 1 the field is lit as one smooth surface |
| `grass.root_shade` | f32 | 0.5 | How dark the grass is down among its roots, 0..1 |
| `grass.translucency` | f32 | 0.5 | Light glowing through blades with the sun behind them, 0..1 |
| `grass.gloss` | f32 | 0.2 | Sheen where blades catch the sun, 0 matt |
| `grass.shadow_distance` | f32 | 25 | Meters from the camera within which blades cast shadows; 0 casts none |
| `grass.wind_direction` | vec3 | [1, 0, 0.3] | Wind direction (XZ plane) |
| `grass.wind_speed` | f32 | 1 | How fast gusts cross the field and blades flutter |
| `grass.wind_strength` | f32 | 0.15 | Max sway displacement in meters |
| `grass.gust_size` | f32 | 7 | Meters from one gust to the next |
| `grass.bend_radius` | f32 | 2 | Entity bend influence radius in meters |
| `grass.bend_strength` | f32 | 0.8 | Entity bend amount 0..1 |
| `grass.wooze` | bool | false | Sway on the scene's `[wooze]` field: hold and glide with the trees, and comb the tips with the field's noise each beat (#252). See [Woozy grass](procgen.md#woozy-grass) |
| `grass.wooze_amplitude` | f32 | 0.12 | Meters the tips lean at full swing on a woozy field, times the field's amplitude; 0 keeps only the clock |
| `grass.wooze_wavelength` | f32 | 2.5 | Meters from one combed patch of grass to the next |

![Grass density 5, 15, 45 and 90 tufts a square metre on the same slope](../images/terrain-grass-density.jpg)

*`grass.density` at 5, 15, 45 and 90 tufts a square metre on one slope: `flint render scene.toml --set ground.terrain.grass.density=<n>` for each, or `--sweep ground.terrain.grass.density=5,15,45,90` for one sheet ([Sweeping an Entity's Field](../guides/headless-rendering.md#sweeping-an-entitys-field)).*

How it works, per frame:

1. A **compute pass** walks the cells within `max_distance` of the camera on a grid whose spacing is `1 / sqrt(density)`, samples the splat map's `density_layer` at each cell and skips cells under `density_threshold`. Past `lod_distance` it keeps a share of the cells that falls as one over the distance, chosen evenly (every other cell each way for a quarter, never at random), and draws each tuft left as much wider, so the cover holds and a blade keeps the width on screen it had at `lod_distance`. From `fade_start` to `max_distance` a tuft's height runs down to nothing. It writes a 32-byte tuft (its root on the heightmap, rotation, height, width, how dry it is, its tone and the ground's slope under it) into a storage buffer, in grid order, so the buffer is the same every run (a count, a scan and a write; see [Grass on Any Ground](grass-ground.md)). A root takes the heightmap's bilinear blend at its spot, the same blend `sample_height` makes, so the grass stands on the terrain's surface ([ADR 0098](https://github.com/chrischaps/Flint/blob/main/docs/adr/0098-grass-stands-on-blended-heights.md)).
2. A **render pass** draws each tuft's blades from one shared mesh, every blade a strip of real triangles. The vertex shader stands each blade in its tuft and bends it as an arc: its own lean, the wind (gusts carried downwind on the wall clock, or the wooze field's with `grass.wooze`), and a push away from up to eight entity positions within `bend_radius`. A blade keeps its length however it is bent. The fragment shader runs `color_base` to `color_tip` up the blade, lays `color_dry` over the dry patches, and lights it as the ground is lit, with the scene's shadows.
3. The **shadow pass** draws the tufts within `shadow_distance` of the camera into the nearest cascades, as fewer and simpler blades than the picture's, so grass darkens the ground under it for a tenth of what the picture costs. At `shadow_distance = 0` it casts none.

Its cost is its triangles and the pixels it covers, so the keys that buy speed are `density`, `blades`, `lod_distance` (nearer thins sooner), `max_distance` and `shadow_distance`. The design and its measurements are [ADR 0142](https://github.com/chrischaps/Flint/blob/main/docs/adr/0142-grass-is-tufts-of-blades-thinned-by-distance.md).

The pipeline participates in MSAA when the player runs with `--msaa 4`, and grass appears in `flint render` snapshots at time zero, so the wind is frozen but the field is fully populated. `--time` sways it as the player would at that moment.

The grass isn't tied to a terrain. A game with mesh ground gives it a density mask and a height instead: see [Grass on Any Ground](grass-ground.md).

The **Grass Debug** panel (`F3` in the player, see [Debug Panels](../guides/debug-panels.md)) exposes every field above live, with a preset picker, and can commit what you changed back to the scene file (only the keys that differ from what the file already reads, a preset as its name), which is how the meadow demo's numbers were found.

### Changing the grass and the ground while the game runs

A script changes the terrain's grass and material the way it changes a light: with `set_field`, or eased over time with `tween`. The terrain package reads the fields again after every frame's scripts and hands the renderer what moved, so the next frame draws it. `terrain_live_fields()` lists them: `texture_tile`, `metallic` and `roughness`, each layer's `layerN_roughness` and `layerN_triplanar` (see [Layer Surfaces](#layer-surfaces)), and every `grass.*` key above when the game has the grass package.

```rust
fn on_update() {
    let island = get_entity("island");
    // A gust: wind that rises over three seconds and swings round
    if total_time() > 10.0 && total_time() < 10.1 {
        tween(island, "terrain.grass.wind_strength", 0.6, 3.0);
        tween(island, "terrain.grass.wind_direction", [0.2, 0.0, 1.0], 3.0);
    }
    // Dusk: the dry tint rises as the sun goes down
    set_field(island, "terrain", "grass.dry_amount", 0.15 + 0.5 * (total_time() / 60.0).min(1.0));
}
```

`grass.enabled = false` stops the blades and `true` brings them back. A scene whose grass was off when it loaded grows its field the first time a script turns it on. A denser field or a longer `max_distance` remakes the blades' buffer before the next frame, which is a moment's work, so change those rarely and the colours and wind as often as you like. A `grass_ground` holds the scene's grass when there is one, and then the terrain's `grass.*` changes nothing (the player says so once). On a terrain made from its recipe, a key the scene never set reads as the recipe's `[grass]` or `[textures]` value, so a script's change starts from what is drawn, and saving the recipe during play makes its new settings the ones the script's changes sit over.

## Physics Collision

Terrain automatically gets a **heightfield physics collider** via Rapier: the chunks' vertex grid as one grid of heights, on a fixed (immovable) rigid body. This means:

- Characters walk on the terrain surface naturally
- Objects collide with the terrain
- Raycasts hit the terrain for line-of-sight checks

The collider is the rendered mesh triangle for triangle: each cell is split along the same diagonal the chunks use, so what you see is what you collide with. A heightfield is Rapier's own shape for a grid of heights. It holds one number a vertex rather than a mesh's points and triangles, and it knows its cells' neighbours, so the edges between cells and the seams between chunks are smooth to anything rolling or walking over them: a ball rolling across them no longer hops (until #1219 the collider was the chunks' triangles as one trimesh, and a ball rolling down a slope could be thrown 0.19 m into the air at a cell edge).

The terrain's collider takes its entity's `collider.layer` and `mask` like any other, and `get_collider_extents` on it answers `shape: "heightfield"` with its box. When a terrain's recipe is saved while the game runs, the heightfield is made again in the same frame as the chunks, so what stands on the old ground falls or rises to the new one.

## Height Sampling from Scripts

A game that makes its own ground rather than loading a `terrain` registers it as a `GroundField` instead, and scripts read it with `ground_height(x, z)` and pick it with `screen_to_heightfield(x, y)` (see [Player extensions](../guides/player-extensions.md#picking-a-ground-that-isnt-flat)).


The `terrain_height(x, z)` function is available in [Rhai scripts](scripting.md) to query the terrain height at any world position:

```rust
fn on_update() {
    let me = self_entity();
    let pos = get_position(me);

    // Get terrain height at entity's XZ position
    let ground_y = terrain_height(pos.x, pos.z);

    // Snap entity to terrain surface
    set_position(me, pos.x, ground_y + 0.5, pos.z);
}
```

It gives the same answer in `flint-player`, `flint playtest` and `flint render --scripts`, so a capture draws a camera that follows the ground where the player draws it.

This is useful for:

- **NPC placement** --- keep characters on the ground
- **Projectile impact** --- detect when a projectile hits terrain
- **Camera clamping** --- prevent the camera from going below ground
- **Vegetation scattering** --- place objects at correct heights

The function uses bilinear interpolation on the heightmap data, matching the rendered surface exactly wherever the terrain entity's `transform.position` puts it: a terrain centred at `[-128, 0, -128]` answers for world (0, 0) with the height at the middle of its map, and one sunk to y = -51 answers 51 m lower. A point off the map reads the nearest edge's height. On a [streamed range](#tiles-that-stream), a point on a tile that isn't in reads that tile's stand-in, the coarse shape drawn there. It returns 0.0 if no terrain is loaded.

### The surface at a point: normal, slope and layers

Three more functions say what the ground *is* there. A ski needs them for its edge angle and its snow, and a footstep for its sound:

```rust
fn on_update() {
    let me = self_entity();
    let pos = get_position(me);

    let n = terrain_normal(pos.x, pos.z);       // #{x, y, z}, unit length, pointing up
    let steep = terrain_slope(pos.x, pos.z);    // degrees from level
    let under = terrain_surface(pos.x, pos.z);  // #{weights: [w0, w1, w2, w3], layer}

    if under.layer == 3 && steep > 30.0 {
        // ice on a steep pitch: the edges lose their bite
    }
}
```

- **`terrain_normal(x, z)`** is the normal the drawn mesh shades with: the vertex normals of the triangle the point lies in, blended as the GPU blends them, then normalized. Straight up (`#{x: 0, y: 1, z: 0}`) when no terrain is loaded.
- **`terrain_slope(x, z)`** is the angle between that normal and straight up. It is 0 on level ground and 45 where the ground rises a metre every metre. It returns 0.0 when no terrain is loaded.
- **`terrain_surface(x, z)`** gives the splat map's four layer weights there, red to alpha, as `weights`. Each weight is 0..1, and a painted or baked map's sum to about 1. They are bilinear between the map's texel centres, which is where the renderer samples them, and they hold at the edge's texels past the map. `layer` is the index of the heaviest weight, the first of a tie. A terrain with no splat map is all layer 0. With no terrain, the weights are all 0.0 and `layer` is -1.

Like `terrain_height`, they give the same answers in `flint-player`, `flint playtest` and `flint render --scripts`, and they follow the terrain's transform. Off the map they read the nearest edge.

A package asks the same thing from Rust, once a fixed step, in one call: the scene's ground is in the run's resources.

```rust
use flint_package::bind::SceneGround;

fn fixed_update(&mut self, ctx: &mut FixedCtx) {
    let Some(ground) = ctx.resources.get::<SceneGround>() else { return };
    let p = ground.at(x, z);  // a GroundPoint
    let (height, normal, weights) = (p.height, p.normal, p.weights);
    let (slope, layer) = (p.slope_degrees(), p.layer());
}
```

`SceneGround::height`, `normal` and `weights` answer one part each. The script functions are these same calls, so a script and a package read one surface.

## Tracks in the Snow

A skier carves a line and it stays there. A script or a package presses tracks into the ground while the game runs, and every terrain under them draws them from the next frame: a groove whose walls catch the light, a floor a little bluer where the snow is packed, and the snow's sparkle and ripples pressed flat where it was churned.

![Two skis' grooves carved down powder in S-turns, ending in a skid](../images/terrain-tracks.jpg)

*The snow golden's slope with a carve and a skid stamped by its script (`packages/terrain/goldens/scenes/tracks.scene.toml`, golden `terrain-tracks`).*

```rust
// A skier carving S-turns down the slope at 15 m/s: where a ski is at time t
fn ski(t, side) {
    let z = 45.0 - 15.0 * t;
    [16.0 + 6.5 * sin((45.0 - z) * 0.13) + side, z]
}

fn on_update() {
    let now = total_time();
    let was = now - delta_time();
    // Each ski a groove 9 cm wide and 5 cm deep, from where it was last frame
    for side in [-0.12, 0.12] {
        let a = ski(was, side);
        let b = ski(now, side);
        terrain_stamp_between(a[0], a[1], b[0], b[1], 0.09, 0.05);
    }
}
```

- **`terrain_stamp(x, z, heading, width, length, depth)`** presses one groove: `width` metres across and `depth` deep along the `length` metres through (x, z) that `heading` points along (degrees about +y, 0 facing -z, as `forward_from_yaw`). Its ends are rounded and it is deepest down its middle. It returns false, marking nothing, for a width or depth that isn't over 0 or a number that isn't finite.
- **`terrain_stamp_between(x0, z0, x1, z1, width, depth)`** is the same groove from one point to another: what a ski stamps each step, from where it was to where it is.
- **`terrain_track(x, z)`** reads it back: `#{depth, disturbance}`, metres down and how churned the snow is (0 to 1), as the terrain draws it. A playtest asks it to hold that a line was carved.
- **`terrain_clear_tracks()`** smooths the snow again, for a restart.

Stamps keep the deepest any gave, so a ski stamping every frame leaves one groove with no beads along it, and two lines crossing leave the deeper where they meet. A stamp also churns the snow a little past its edges, so a wide shallow stamp (a skid, a fall) reads as a smear.

A package stamps from its fixed step through the scene's `GroundTracks` in the run's resources, the same field the script functions write:

```rust
use flint_package::bind::{GroundTracks, Stamp};

fn fixed_update(&mut self, ctx: &mut FixedCtx) {
    let Some(tracks) = ctx.resources.get::<GroundTracks>() else { return };
    for (was, now) in self.skis_last_step() {
        tracks.stamp(&Stamp::between(was, now, 0.09, 0.05));
    }
}
```

**The track field.** Tracks are kept on the CPU, in the world's frame, in pages of 64 x 64 texels made only where a stamp reaches: an untracked slope costs nothing and an untouched terrain draws as it always did. Each frame the pages that changed are uploaded once, a rectangle a page, so a frame of stamps is one small write however many there were. Since the field is the world's rather than a tile's, a groove runs across a range's tiles as one, and a tile that streams out keeps its tracks: its [stand-in](#tiles-that-stream) draws them while it is out (a line carved down a far slope is still there seen from the ridge), and the tile again when it streams back in (Flint#2272). A [far ring](#a-far-ring) draws none: nothing stands there to press them. Four keys on the first terrain that writes any set it up:

| Key | Default | What it is |
|---|---|---|
| `track_texel` | 0.05 | Metres a texel. A groove is drawn at least three texels across (a 9 cm ski's at 15 cm, as shallow as keeps its volume), or sampled at texel centres it would bead along its length; a finer texel draws it sharper and costs memory only where the snow is skied |
| `track_depth` | 0.5 | The deepest groove the field holds, in metres; depths are kept in 1/255ths of it |
| `track_pages` | 2048 | The most pages kept (each about 22 KB, on the CPU and again on the GPU); past it the page stamped longest ago is let go |
| `track_keep` | true | Whether a streamed tile keeps its tracks while it is out; false lets them go with the tile |

**What it costs.** Two skis stamping every frame at 60 Hz, a skier carving S-turns at 15 m/s (`tests/fixtures/scenes/terrain/tracks_bench.scene.toml`, release, played a step of 1/60 s a frame): the stamps take about 0.02 ms of the script's frame and the upload (`terrain::tracks` in a trace) 0.036 ms on an RTX 5070 Laptop GPU and 0.07 ms on Intel's integrated GPU, about 1.5 KB a frame. A minute of carving keeps 544 pages, 11.9 MB. The tracked terrain's scene pass at 1080p, looking down the carve with tracks across much of the view, is 0.05 ms dearer than the same slope untracked on the RTX and 0.42 ms on the integrated GPU (1.91 to 2.33 ms); a terrain with no track over it draws through the shader it always did and costs nothing more.

`flint render --scripts` draws what a scene's scripts stamp, so a capture or a golden can hold a line: `tests/fixtures/scenes/terrain/stream_tracks.scene.toml` presses a zig-zag into a tile, flies the camera until the tile streams out and back, and draws the same frame it started with, to the byte.

## Rendering

Terrain uses its own `TerrainPipeline` with full PBR lighting --- the same Cook-Torrance BRDF, cascaded shadow maps, point lights, and spot lights as regular scene geometry. Terrain both **casts** and **receives** shadows.

The rendering order places terrain early in the pass (after the skybox, before entity geometry) to fill the depth buffer for efficient occlusion culling of objects behind hills.

When [post-processing](post-processing.md) is active, the terrain outputs linear HDR values like all other scene geometry. The composite pass handles tonemapping, bloom, fog, and other effects.

The renderer's [debug views](rendering.md#debug-visualization) draw the terrain as they draw meshes. The wireframe shows every triangle, with each chunk's border in amber, which makes it the view to use for tuning `chunk_resolution`, chasing a seam, or seeing which chunks the camera culled:

```bash
flint render levels/island.scene.toml --debug-mode wireframe --output chunks.png --no-grid
flint render levels/island.scene.toml --debug-mode normals --output normals.png --no-grid
```

![Relief's island in --debug-mode wireframe-overlay: every triangle, and the 8 x 8 chunks' borders in amber](../images/terrain-relief-chunks.jpg)

*Relief's island with `--debug-mode wireframe-overlay`: 513 x 513 heights in 8 x 8 chunks of 64 quads, with the chunk borders in amber.*

Normals, depth, UV, unlit (the splat's blend of the layers, unlit) and metal/rough work as well. They draw [tracks](#tracks-in-the-snow) too: the normals view shows each groove's leaned walls and the ripples a skid pressed out, unlit the bluer floor of packed snow, metal/rough the churned snow's roughness. That makes the normals view the one to check a groove's lean in, where the lit frame mixes it with the light. These views use pipelines of their own, built the first time one is asked for, so a game that never opens them builds none of them, and its normal frame is drawn exactly as before.

### Distance LOD

A mountain the player sees whole is mostly far away, and a far chunk drawn at every vertex spends triangles on bumps smaller than a pixel. Give the terrain a `lod_distance` and each chunk draws at one of three levels, picked from its distance to the camera:

```toml
[entities.mountain.terrain]
spec = "mountain.terrain.toml"
lod_distance = 160.0   # every vertex within 160 m, every second to 320 m, every fourth past that
```

The coarse levels take every second or fourth vertex of the same grid, with its own height and normal, so the light on a far slope stays the light of its full mesh. A level needs a `chunk_resolution` it divides: 64 gives all three, an odd number only the full one.

**No seams.** Where a chunk drawn coarser meets a finer neighbour, the coarse edge runs straight between the vertices it keeps while the fine one follows every bump, and the two part. Each chunk hangs a *skirt* under every edge it shares with another chunk: a strip straight down from the edge, deep enough to close the widest slit any two levels can open there, shaded as the ground beside it. Wherever no slit opens, the skirt is under the ground and out of sight. The terrain's own border has none. A skirt is drawn a few steps of the depth buffer behind the ground (Flint#1922): where it meets the ground the two are one depth, and a kilometre off one step of depth is metres, so without that a skirt could win a pixel there, and an upright face picks its texture's detail unlike the slope beside it.

**The shadows cast the level the camera sees.** The level is picked once for each camera, before the shadow cascades are drawn, so a slope's shadow comes from the same triangles as the slope. The quality key `lod_scale` multiplies the switch distances, as it does a model's levels: `--quality lod_scale=0.5` drops to the coarse levels sooner, `lod_scale=1000` draws every chunk in view whole.

**The ground doesn't change.** Physics' heightfield, `terrain_height`, `terrain_normal` and the grass all read the full grid; only the drawing does.

On a 2 km mountainside at 1 m texels (2049 x 2049 heights, 1,024 chunks, `lod_distance = 160`), seen whole from high on the slope at 1080p, the scene pass drew 0.53 million triangles where it drew 6.5 million, and the shadow cascades 1.6 million where they drew 19.6 million. On an integrated GPU the frame went from 22.6 ms to 12.9 ms; on a discrete one the GPU's share of it fell from 3.6 ms to 1.6 ms (Flint#1822).

**The switch doesn't read at a skier's speed.** A chunk changes level in one frame, with no morph between, so the question is whether that frame shows. A camera skied down that mountainside at 25 m/s, 2 m over the ground, drawn at 1080p with `lod_distance = 160` and again with every chunk whole, never put a patch of the picture more than 8 levels (of 255) from the whole frame, in any frame: what differs is single pixels of texture shimmer on chunks past 320 m, and a far ridge line crawling by a pixel, which the whole run does too. The geometry says why: at 1 m texels, 99.9% of the vertices a coarse level skips lie within a pixel of where it draws the ground, at the distance it starts drawing. The Mountain's flight, from 14 m up, held the same down to `lod_distance = 40` (Flint#1861). A terrain at coarser texels, or with sharper bumps between them, can pop where these don't: `tests/fixtures/scenes/terrain/lod_pops.py` measures a run of yours against the same run drawn whole.

**A chunk keeps its level until the camera is clear of the switch.** The level the camera last drew a chunk at holds it 1/16 of `lod_distance` past each switch (10 m at 160), out and back, so a camera rocking on a switch distance doesn't flip a chunk between two levels frame to frame. A still picture has no last frame, and draws the switches where they are.

Look at the levels with the wireframe view (`--debug-mode wireframe`), where the coarse chunks' wider triangles show.

## A Range in Tiles

A recipe makes one terrain, and one terrain is one heightmap: 2049 x 2049 is 2 km at 1 m texels. A mountain range bigger than that is several terrains side by side, and where two meet, nothing may notice the border: not the light, not the snow, not a ski (Flint#1888).

A recipe says it is a range by how many tiles it is cut in, a side. Its `[geometry]` is the whole range's; each tile is a terrain entity that names the recipe and its place in it:

```toml
# range.terrain.toml: 4 km of mountains, cut 2 x 2 into 2048 m tiles
[geometry]
width = 4096.0
depth = 4096.0
height_scale = 900.0
resolution = 1025      # 4 m texels; resolution - 1 must divide by tiles
chunk_resolution = 32
tiles = 2
```

```toml
# Every tile names the same transform: the range's first corner
[entities.range_sw]
archetype = "terrain"
[entities.range_sw.transform]
position = [-2048, 0, -2048]
[entities.range_sw.terrain]
spec = "range.terrain.toml"
tile = [0, 0]           # [column along x, row along z]

[entities.range_se]
archetype = "terrain"
[entities.range_se.transform]
position = [-2048, 0, -2048]
[entities.range_se.terrain]
spec = "range.terrain.toml"
tile = [1, 0]
# ...and [0, 1], [1, 1]
```

![Four terrain tiles meeting at the middle of the frame, ridges and shadows running across both borders](../images/terrain-range.jpg)

*The terrain package's golden `terrain-range-above`: four tiles of one recipe, their shared corner in the middle of the frame. Rendered against the same recipe drawn whole as one terrain at 1280 x 720, no pixel differs by more than one level of 255, from the air or from a skier's height. Until Flint#1922, 103 single pixels on the borders differed by up to 34: skirts winning depth ties with the ground at the far ridges, which the tiles and the whole range broke differently.*

**The range is baked whole, then cut.** The recipe bakes once, as a recipe of one terrain would (through the same cache), so its falloffs, its erosion and its splat rules see the whole range: water that runs across a border carries its sediment with it, and a falloff's island is the range's island. Each tile is then its share of the bake:

- **Heights:** `(resolution - 1) / tiles + 1` samples a side. A border's samples belong to both tiles, so the two stand at the same height along it, and their colliders meet edge to edge.
- **Normals:** each tile keeps a ring of its neighbours' samples just past its edge, and its border vertices take their normal from both sides, so the two tiles shade the border alike, to the bit.
- **Snow:** each tile reads the window of the range's splat map it covers, with a texel or two of its neighbours' past the edge, so the blend runs on over the border.
- **Levels of detail:** with `lod_distance`, a chunk on a border with another tile hangs its skirts there too, so either side may draw any level.
- **What grows on it:** a recipe's `[[scatter]]` is placed over the whole range and each tile spawns what stands on its own area, so no tree stands twice on a seam and none is missing from one. The range is placed once and kept beside its bake while the bake is in memory (Flint#2143): the first tile to load places it, and every other tile, streamed in or left out, takes its share of that one placing.
- **Grass:** a scene grows one grass field, and over a range's tiles it is the whole range's (Flint#1923): the tiles' heights and splat windows laid back together into the range's own maps, so the tufts run on over a border as if it weren't there. Every tile whose grass is on grows; one with `"grass.enabled" = false` is left bare, and the field's other settings are the first growing tile's (a tile whose `grass.*` differ is told so at the load).

**What the whole bake costs.** Time and memory grow with the range's texels, not the tiles in view. The package's Range (6 km at 2 m texels, 3073 x 3073) bakes in about half a second in a release build on a 24-thread laptop and holds 72 MB of heights and splat; the disk cache answers in 50 ms after that, so the cost is paid once for each recipe and machine. The bake's per-texel steps (noise, falloffs, flattening, thermal erosion and the splat rules) run in bands of rows on every core but one, and give the same bytes as on one; hydraulic erosion's droplets run one after another on one core, and on the web the whole bake runs on one (Flint#2142). The same 6 km at 1 m (6145 x 6145) bakes in about 2 s and holds 288 MB, and each tile's own load grows with it (its chunks are four times as many). A bake can't be split by tile and give the same ground: a falloff's `sink` and the final normalization read the whole range, and erosion carries material across borders. The measurements are in Flint's `docs/design/range-bake-1925.md` (Flint#1925).

A tile stands where its entity's transform puts the range's corner, plus its column's widths and its row's depths. A recipe with `tiles` named by a terrain with no `tile` draws the whole range as one terrain. A tile takes no `heightmap` or `splat_map` of its own (it is cut from its recipe), and `flint check` names a tile outside its range or a resolution that can't be cut.

**The ground is every tile's.** `terrain_height`, `terrain_normal`, `terrain_slope` and `terrain_surface` (and a package's `SceneGround::at`) answer for whichever tile a point is on. A ball rolled across the corner where four tiles meet rolls the range's own path: in the package's test it is within 0.2 mm of the same ball on the range drawn whole after 3 s and 50 m, crossing each border on the same frame. The grass is the range's too: a 2 x 2 meadow with `[grass]` on its recipe, looked at across the corner, draws within one level of 255 of the same recipe drawn whole, in all but 51 pixels of 960 x 540 (`tests/fixtures/scenes/terrain/meadow_range.scene.toml`).

## Tiles That Stream

A range's tiles can't all be in memory at once: at 1 m texels a 2048 m tile is about 4.2 million heights, plus its splat map, its collider and its forest. A skier crossing into the next valley should find it already there, and the frame should never stall while it comes (Flint#1889).

A tile streams when it says how near the camera must be:

```toml
[entities.range_sw.terrain]
spec = "range.terrain.toml"
tile = [0, 0]
load_radius = 1200.0     # in while the camera is within 1200 m of the ground it covers
# unload_radius = 1500.0 # out past this; 1.25 times load_radius when left out
```

The distance is to the nearest point of the ground the tile covers, measured flat. Between the two radii a tile stays as it is, so a camera that wanders along the edge doesn't load and drop it every frame.

**What happens as the camera moves.** The scene's load builds only the streamed tiles near where the camera starts. As the camera nears another, its work goes to a thread of its own, one tile at a time: the recipe's bake (from the bake cache, which the first tile filled), the tile cut from it, its chunks and their levels of detail, its ground and what its scatter rules place. Its collider's shape is made there too. The frame then puts its ground in (the collider, `terrain_height` and the other `terrain_*` calls), and from the next frame uploads the rest in slices of half a millisecond: its splat map a band of rows at a time, its chunks one by one. It draws from the frame its last chunk is up, whole, and its trees come after it, by patch near the camera (below), about a dozen a frame: each is charged against the half millisecond for what it costs the rest of the frame, the renderer's first look at it and physics making its trunk, which the clock can't see. A tile past its unload radius goes the same way, one a frame: out of the renderer, off the ground, its trees despawned 64 a frame. What a tile no longer needs is freed on a thread of its own, slowly, since freeing tens of megabytes at once stalls every thread. Its layer textures stay, so the next tile that uses them decodes no image.

The same steps as a loop, for one tile. The streamer runs at the frame's `PreScripts` stage ([A Frame, Start to Finish](../architecture/frame.md#the-stages-of-tick)), before the scripts and before physics' frame, so both see a tile's ground in the frame it goes in.

```mermaid
flowchart TB
    o(["the tile is out<br/>its stand-in draws"]) -- "the camera comes within load_radius" --> w
    w["on a worker thread, one tile at a time<br/>the bake from the cache, the tile cut from it,<br/>chunks and levels of detail, the ground,<br/>scatter placements, the collider's shape"]
    w --> g["one frame<br/>the ground goes in:<br/>the collider, and what terrain_height reads"]
    g --> u["the next frames, half a millisecond each<br/>the splat map in bands of rows,<br/>then the chunks one by one"]
    u --> d["the last chunk is up<br/>the tile draws whole, its stand-in goes"]
    d --> t["its trees near the camera spawn by patch,<br/>about a dozen a frame:<br/>what each costs after it is charged"]
    t --> i(["the tile is in"])
    i -- "the camera passes unload_radius" --> l["it leaves, one tile a frame<br/>out of the renderer, off the ground,<br/>its trees despawned 64 a frame"]
    l --> o
    class w,g,t,l pkg
    class u,d gpu
```

<p class="diagram-key"><span class="pkg">the terrain package</span><span class="gpu">GPU uploads and draws</span></p>

**A tile's trees come by patch near the camera (Flint#1974).** A tree whose rule has an [`impostor`](#trees-past-a-distance) is a mesh only within its reach, `distance + fade` (times the draw-distance setting); past it the tree is its card, which needs no entity. So a tile that is in doesn't spawn its whole forest: its trees are grouped in 64 m patches, and a patch is spawned, trunks and all, once the camera comes within its reach and 64 m more (the frames the half millisecond has to bring it in), and despawned once the camera is 32 m past that. The entities in the world follow the trees near the camera, not the tiles in. A patch already within reach when it is wanted (a cut, a tile that arrived late) comes whole in that frame, so a tree near the camera is never missing. A rule with no `impostor` draws its meshes at every distance, so its trees come with the tile as before. A trunk's collider comes and goes with its patch: a body rolling 400 m from the camera among a forest with impostors finds no trunks there. On the Range example with its pines at 0.004 (about 3,000 meshed pines a forest tile, 11,000 tree entities where four forest tiles met), the 456 s flight's p99 frame fell from 13.9 ms to 9.2 ms and its CPU work from 4.9 ms to 2.6 (RTX 5070 laptop, 1080p).

**Two things don't wait.** The tile the camera stands on is finished in the frame it is needed: a cut to another valley costs one long frame, never a fall through missing ground. And a host that must be the same every run loads each tile in the frame it decides to: `flint render` and `flint capture` load every tile their camera needs before the first frame, and `flint playtest` (or any player run on `--frame-step`) streams in lockstep with its clock, so two runs write the same report byte for byte. On the web, where threads aren't assumed, the work runs in slices on the main thread instead.

```bash
flint playtest tests/fixtures/scenes/terrain/stream_flight.scene.toml   # nine tiles, a camera across three of them
```

![A 6 km range from above: only the middle tile and the four beside it are drawn, a cross, the corner tiles left out](../images/terrain-stream-above.jpg)

*Flint's streaming bench (`tests/fixtures/scenes/terrain/stream_bench.scene.toml`): nine 2048 m tiles that each stream in within 1,200 m of the camera. From above the middle of the range the camera is 1,024 m from the four side tiles and 1,448 m from the corners, so `flint render` builds five of the nine. No seam shows between them.*

**What it costs.** On the bench, a camera flown across the range at 40 m/s (release, a discrete laptop GPU, vsync off), the frame's own time spent streaming was under 0.01 ms in 99 frames of 100, and 1.5 ms at worst, over a 160-second pass with tiles coming and going; on an Intel integrated GPU, 1.0 ms at worst. A tile's chunks share a few buffers made when it starts to arrive, and each chunk's vertices are written straight into them, so no chunk allocates or frees anything on the frame (before that, a chunk's own buffer and vertex list cost up to 36 ms now and then). The frame's median was 3.4 ms with streaming. A tile's trees come in about a dozen a frame, and their cost after the spawn (the renderer's first look at each, physics making its trunk) is about 0.75 ms a frame; at 64 a frame it was about 2 ms (Flint#1949).

**A tile that isn't in still stands (Flint#1893).** A range is in view from anywhere on it, out to its far edge kilometres off, so every tile that streams keeps a *stand-in* from the scene's load on: the tile as one mesh at its coarsest level of detail (every fourth vertex of a 64-quad chunk, each with the position, normal and uv the tile's own chunk gives it), a skirt hung round its edge, with the tile's own material. It draws, and casts its shadow, whenever the tile isn't in, and goes the frame the tile's chunks are all up. A tile past twice its `lod_distance` draws exactly those triangles, so with a load radius past that (the Range example's 600 m against 320) nothing of the shape changes as a tile comes or goes. The trees a tile's `[[scatter]]` places are handed to the [impostors](#trees-past-a-distance) at the load too, every tile's, so the far forest stands on the stand-ins: a tile that streams in spawns its trees' meshes, which fade in near the camera over cards already there, and one that streams out leaves its cards. A [far ring](#a-far-ring) stands round the whole range, the tiles not in as well, stitched to their border. On the bench the eight stand-ins (and their trees) are made in 90 ms at the load from the bake cache, about 450 ms with the Range example's 66,000 trees to place.

**A stand-in is ground too (Flint#2287).** `terrain_height` and the other ground calls, and a package's `SceneGround::at`, read a point on a tile that isn't in from its stand-in: the height of the shape drawn there, within what its coarse level leaves out of the tile (on the 400 m slope of `tests/fixtures/scenes/terrain/stand_in_ground.scene.toml`, 395.37 m where the tile reads 395.68), and the tile's layer weights averaged over the same coarse cells. Before, such a point read the nearest tile that was in, at its edge, which on a mountain can be hundreds of metres off: a skier put back at a trailhead 3 km from the camera was put 395 m over the snow. `SceneGround::stands_in(x, z)` tells a package that the answer is a stand-in's. A stand-in is never a collider, so a body put there is still held until its tile is in, then lands the stand-in's error away: the fixture's crate, put 1 m over the stand-in, rests 0.21 m above where it was put. To land with no wait, hold the point in first (below).

**Every rule stands on a tile that isn't in (Flint#1979).** A tile that's out has no entities, so what stands on it is its cards, and only a rule with an `impostor` has cards. On a terrain that streams, a rule with no `impostor` therefore takes the default one (`distance` 250, `fade` 40) when every model it draws is a `.glb` or `.gltf` file the scene's search finds. Its boulders are meshes up close and cards past 250 m, on every tile, and they don't appear only as their tile streams in. A rule written with an `impostor` keeps its own, and a terrain that doesn't stream draws its recipe as written. A procgen spec's model has no file to bake a card from, so `flint check` warns about such a rule on a streamed terrain: "its props draw only within `load_radius`". SkiMountain's 2 km run, tiled 2 x 2 with a 600 m load radius, has its boulders from the col 2 km off again: against the run drawn whole with the same impostors, one pixel of the frame differs by more than 2 levels.

**Saving the recipe while the game runs (Flint#1950).** Every tile of the range is watched, in or out. When the saved recipe has been baked again, the tiles in at that moment are built again over it (their chunks, ground, colliders and trees, in that frame), a tile still on its way in starts over from it, and a tile that is out reads it when it next streams in. The tiles that were in when the scene loaded but have since gone out are left alone.

**Grass comes with its tile.** The range's grass field is laid at the load with the tiles that are in, and the rest of it left bare; a tile that streams in is written into the field the frame it arrives, so its grass is there before the camera is (Flint#1923). One that streams out leaves its part of the field as it was, which is the range's, and grows nothing out of the camera's reach anyway.

**What stands on a tile that goes (Flint#1975).** Its collider goes with it, so physics holds still every dynamic body whose centre is over a tile that isn't in, velocity and all, until its ground is back: a ball left resting is there, to the bit, when the camera returns; a sled sliding slides on. The F3 Physics panel counts what it holds.

```bash
flint playtest tests/fixtures/scenes/terrain/stream_return.scene.toml   # a ball rests, its tile goes and comes back
```

**Ground held in round a point (Flint#1990).** A game that puts something far from the camera (a skier sent back to the last checkpoint, a car reset onto the road a valley over) would put it on a tile that isn't in, where physics holds it in the air until the camera brings the tile. A script can ask for the ground first:

```rust
let checkpoint = terrain_hold(cp.x, cp.z, 0.0);   // the tile under it comes in, and stays

fn on_event(name, data) {
    if name == "terrain_ready" && data.handle == checkpoint {
        // its ground is in: a body put there now lands on it
    }
}

if terrain_ready_at(cp.x, cp.z) {
    set_position(skier, cp.x, terrain_height(cp.x, cp.z) + 1.0, cp.z);
}
```

`terrain_hold(x, z, radius)` keeps every tile within `radius` metres of the point in, whatever the camera does, beside the camera's own load radius; 0 holds the tile under the point. A held tile goes to the worker before any the camera wants, nearest its point first. `terrain_ready_at(x, z)` is true once no tile under the point is out or still on its way, which is the frame its collider stands, before that frame's physics steps (`terrain_height` reads the ground at once; a `raycast` meets the collider from the next frame, the one `terrain_ready` is heard in, whether physics has stepped or not, #2269); off every streamed tile, and in a scene that doesn't stream, it is always true. The event `terrain_ready` (`data`: `handle`, `x`, `z`) comes the frame after a held point's ground is in, once for each time it comes in, so a script can wait for it rather than ask each frame. A hold ends with `terrain_release(handle)`, with the entity whose script made it, or with the scene. A checkpoint game can hold its next and last checkpoints all the time: a respawn then waits on nothing, the body put there stands on ground in the frame it is put there. A held point's trees are there too (Flint#2268): the trees within `radius` of it are entities with their trunks, as they would be round the camera, and so are those up to 64 m past it, so a body put there and set moving meets every trunk it reaches, though the camera is a kilometre off and draws them as cards. A hold with no forest round it adds no tree. The F3 Terrain streaming panel counts the tiles held and the holds, so one never let go shows.

```bash
flint playtest tests/fixtures/scenes/terrain/hold.scene.toml   # a crate put down 1,100 m from the camera, and on a held checkpoint
```

A hold brings the ground, not the trunks: a rule with an `impostor` spawns its trees by patch near the camera, so a body put at a held point far from it meets no trunk until the camera follows. And it keeps in only what it names: a body left anywhere else is held still where its ground goes, as above, until the camera brings it back.

**Not yet:** a tile's stand-in, and the cards of its far trees while it is out, keep the recipe they were loaded with.

## A Far Ring

Ridges that stop at the edge of the map make the world feel small. Past the ground a player can reach, a far ring is the rest of the range: mountains out to the horizon, seen and never touched, drawn at the cost of one draw (Flint#1890).

A far ring is a terrain with a recipe of its own, wider and coarser than the ground (16 to 32 m texels are plenty), and one key:

```toml
# The Mountain's far ring: 32 km of peaks round its 2 km slope
[entities.peaks]
archetype = "terrain"
[entities.peaks.transform]
position = [-16000, -150, -16000]   # centred on the playable ground
[entities.peaks.terrain]
spec = "peaks.terrain.toml"         # 2049 x 2049 over 32 km: 15.6 m texels
far = true
far_blend = 1000.0                  # metres to rise from the ground's border to its own heights
far_reach = 3000.0                  # its recipe's forest, as cards, out to this far from the ground
lod_distance = 2000.0               # here, measured from the playable ground
```

![From the top of the Mountain, its forest below and a valley running on down the fall line to a snowy range on the horizon](../images/terrain-far-ring.jpg)

*The terrain package's golden `terrain-far-ring`, from the Mountain example's headwall. Everything past the Mountain's own snow is the far ring: one draw, and the stands of pines in the valley its cards.*

**It is only seen.** It has no collider and isn't part of the scene's ground: `terrain_height` and the other ground calls, grass, physics and the playtest's ground never see it. It casts no shadow (it lies past the last cascade). Its colour comes from its recipe's splat rules and layers, as any terrain's does, and the scene's fog fades it into the sky with distance.

**Its forest runs on** (Flint#1944). Where the playable ground's trees stop at its border, the ring's own `[[scatter]]` carries them on: its rules are placed off the playable ground and out to `far_reach` metres from it (default 3000; 0 places none), thinning to none over the last half, and every tree is an [impostor](#trees-past-a-distance) card alone, whatever the rule's `impostor` says: no entity, no collider, no shadow. A rule's tests read the heights the ring draws, as the ring's own share of its recipe's height (so a treeline written in the recipe's terms holds where the ring leans on the border), and each card stands on the triangle drawn under it. A rule's `impostor.thin` thins the cards with distance as it does anywhere, and a card that no camera on the playable ground would draw is never placed. The Mountain's `peaks.terrain.toml` ends with one rule, the same pine as the slope's, a little sparser and in clumps (`noise_amount = 1.8`) so the valley reads as stands and openings, thinned past 500 m. From the headwall at 1080p its 22,445 cards add 0.085 ms of GPU time on an RTX 5070 laptop (the ring with them, 0.475), and they are placed in about 0.2 s of the load.

![From the Mountain's glade looking east: its own pines run to its edge and the far ring's carry the forest on up the valley side](../images/terrain-far-forest.jpg)

*The terrain package's golden `terrain-far-forest`. Past the slope's edge, 900 m off, every tree is the far ring's card.*

**One mesh, coarser with distance.** The ring is cut into chunks of its `chunk_resolution`, and each chunk takes one step through its samples for good, by how far it lies from the playable ground: every sample within `lod_distance`, every second out to twice that, every fourth to four times, every eighth past. A cell then covers about the same share of the screen near and far. Where two steps meet, each side hangs a skirt as deep as the slit can open. The player never leaves the playable ground, so the steps are fixed when the scene loads, and the whole ring is one mesh: the Mountain's is 628,536 triangles, 7% of what its 2049 x 2049 grid makes whole, built in about 90 ms at the load.

**A hole where the ground is.** The ring leaves out every cell over the other terrains of the scene (the box around them all, a streamed range's tiles not yet in among them), so the two never draw over each other and nothing fights in depth. A strip stitches the ring's inner edge to the ground's own border vertices, at their heights, so the two surfaces meet along one line with no slit.

**Its heights lean on the border.** At the ground's border the ring takes the border's height, and it rises (or falls) to its recipe's heights over `far_blend` metres. What it leans on is the border's height averaged along it over as far as the point is from it, so the ground's ridges run on into the ring and soften, rather than every bump of the edge drawing a streak out across the valley. Shape the recipe as the land past the ground should lie: the Mountain's presses a valley down its fall line out of ridged noise, and lays a high range across the valley's end, 9 to 17 km from the top.

**Saved while the game runs, it is made again (Flint#1945).** Save the ring's recipe during `flint play` and it bakes again off the frame, then is rebuilt in place of the one drawn, as a terrain's recipe is. It stands round the same border it was loaded round: the whole range's, tiles in or not, which the load keeps (the box and the border's vertices, not the tiles), so streaming never moves its hole or its stitch. Nothing else moves with it, since it is nobody's ground.

**What it costs.** From the Mountain's headwall at 1080p, the ring adds 0.25 ms of GPU time a frame on a laptop RTX 5070: 0.20 in the scene pass and 0.03 in SSAO. Out there SSAO finds nothing (its half-metre radius is a third of a pixel at 2 km) but would still run its whole kernel on every pixel the ring puts where the sky was: 0.8 ms more, and the ring 1.06 ms in all. So the scene stops it at 2 km with `[post_process] ssao_max_distance = 2000`, past which a pixel is treated as the sky's. Set it in any scene with a far ring, and the camera's `far` past the ring's edge.

## An Example: The Mountain

The package ships an example, [`packages/terrain/examples/mountain/`](https://github.com/chrischaps/Flint/tree/main/packages/terrain/examples/mountain): one 2 km slope with everything on this page at once, and the regression test for all of it (Flint#1826), with a [far ring](#a-far-ring) of peaks round it (`peaks.terrain.toml`, Flint#1890). From the top down: a granite headwall over a bowl, an open apron below it, a glade on a bench, and a forest of about 2,300 pines, on four layers (powder with wind ripples, crust carved into sastrugi, ice, and the rock triplanar) with `lod_distance = 160`.

![The Mountain from the top: the bowl and its apron sweeping down to the glade, the forest below it](../images/terrain-mountain.jpg)

*The terrain package's golden `terrain-mountain`. Nothing in the scene names a tree.*

The recipe's shape is a stack of `gradient` falloffs, each one section of the fall line, added together. A falloff's `curve` shapes its rise: under 1 the rise starts at once, which stands the apron up off the glade in about 50 m, and over 1 it steepens toward the top, which turns the bowl up into the headwall. Keep the profile concave from the top to where you want the player to look: a slope that steepens on the way down hides what's below its lip from anyone above it.

The forest keeps to ground that is neither flat nor steep (`slope_min = 0.17`, `slope_max = 0.55`) and below a treeline (`height_max = 0.17`, fading over the top 40% of the band), so the glade's bench and the apron above it stay open with no rule naming either.

```bash
flint play packages/terrain/examples/mountain/mountain.scene.toml       # a camera flight down it, on a loop
flint playtest packages/terrain/examples/mountain/mountain.scene.toml \
  --input-script packages/terrain/examples/mountain/playtests/roll.input --timeout 150
flint examples --dir packages/terrain/examples --check
```

The playtest lets a 3 m ball go on the apron and waits for it to reach the glade (at 32.4 s) and for a trunk to stop it (at 66.6 s, 75 m into the forest); two runs write the same report byte for byte, and CI plays it. The flight is what the frame time is measured on: at 1080p and the default quality, the frame's median was 14.8 ms on a discrete laptop GPU and 17.2 ms on an integrated one, both bound by the CPU, most of which is the renderer's per-tree work each frame (Flint#1831). The pines themselves draw as one instanced batch, about 270 draw calls a frame for the whole scene.

## Scene Transitions

Terrain is fully cleared and reloaded during [scene transitions](scripting.md). When `load_scene()` is called:

1. Current terrains' draw calls and physics colliders are removed
2. New scene is loaded
3. New terrain (if any) is generated, uploaded to GPU, and registered with physics
4. `terrain_height()` reads the new heightmap

## Architecture

Terrain is the `terrain` package (`packages/terrain/`), its one crate `flint-terrain`. The engine names no terrain code: the package registers its parts, and the plain data on either side is the kernel's.

- **`flint-terrain`** --- the package's crate. With no feature it is pure data (no GPU dependency): heightmap reading, the spec format and its bake, chunked mesh geometry (positions, normals, UVs, indices). Its `render` part builds a scene's terrain into the renderer; its `player` part registers that as a *scene binder*, which every host runs right after binding a scene (the player, the scene viewer and `flint render`), a *ground reader*, which makes the same ground with no GPU for a host that binds no renderer (`flint playtest` without `--render`), and the `terrain` script module; its `cli` part is the terrain editor.
- **`flint-geometry`** --- the kernel's plain data: the chunk mesh (`TerrainChunk`), the height grid and `GroundField`, and the `SceneGround` the binder hands back to the host.
- **`flint-render`** --- the render-feature seam the terrain's pipeline and `terrain_shader.wgsl` draw through. The package's `render` part assembles GPU vertex buffers from terrain data and handles splat-map texture blending; its lighting is the meshes' own (`direct_light.wgsl`, #738).
- **The grass package** (`flint-grass`) --- the grass on a terrain, its part *with* terrain: its settings (`GrassConfig`), its pipelines, the terrain component's `grass.*` fields (a schema part the project reads only when it has both packages) and the recipe's `[grass]`, which the terrain carries without reading. A game with `grass = false` draws its terrain bare, and `flint check` names any `grass.*` key it still writes.
- **`flint-physics`** --- `register_static_heightfield()` takes the ground's grid (the chunks' vertices as one grid) for collision; the player registers it from the `SceneGround`, so physics reads no terrain files and the terrain names no physics crate. A rebaked recipe hands physics the kernel's `Surfaces` again, and physics makes that entity's heightfield anew.
- **`terrain_height(x, z)`** --- the package's `terrain` script module, which reads the ground the player kept for the scene.
- **`flint-procgen`** --- `terrain_v1`, which `flint gen x.terrain.toml` runs, is the procgen package's part *with* terrain: a game that lists both has it.

This separation means `flint-terrain` can be used independently for tools, CLI commands, or headless processing without pulling in the GPU stack, and a game with no terrain (`terrain = false`) builds without it.

## Limitations

- **A far ring stands round the ground the scene starts with** --- its steps, hole and stitch are made for every tile of the range, in or not, and kept: saving the range's own recipe while the game runs doesn't move the ring's border to the new heights (Flint#1950)
- **Nothing moves where the ground isn't in** --- a body over a tile that is out waits for it, in the air if it was thrown off the edge (Flint#1975), unless a script holds that ground in ([`terrain_hold`](#tiles-that-stream), Flint#1990)
- **One grass field a scene** --- of several terrains, the first that asks for grass grows it, over its whole range when it is a range's tile; any other terrain asking for grass grows none, and is told so at the load
- **No LOD morph** --- a chunk switches level at once, with no morph between; at 1 m texels it doesn't read ([Distance LOD](#distance-lod)), but a coarser terrain can pop
- **No runtime deformation** --- terrain is static after loading, but for a rebake when its recipe is saved during play; [tracks](#tracks-in-the-snow) are drawn, not dug, so a body slides over a groove as over the snow round it
- **A streamed tile's rock pieces come in whole** --- every piece of a tile at once as it arrives, in the frame it commits; a tile with hundreds of pieces would want them spread over frames as its trees are
- **CPU-side simulation** --- no GPU compute for terrain generation
- **One metallic** --- each layer has its own roughness, but `metallic` is the whole terrain's

See the [Terrain Roadmap](https://github.com/chrischaps/Flint/blob/main/docs/TERRAIN_ROADMAP.md) for planned features.

## Further Reading

- [Rendering](rendering.md) --- the PBR pipeline that terrain builds on
- [Post-Processing](post-processing.md) --- bloom, fog, and SSAO that apply to terrain
- [Physics and Runtime](physics-and-runtime.md) --- the collision system terrain integrates with
- [Scripting](scripting.md) --- `terrain_height()` and other script APIs
- [Schemas](schemas.md) --- component and archetype definitions
- [Relief](https://github.com/chrischaps/flint-demos/tree/main/demos/relief) --- the terrain package's showcase in flint-demos: a nine-station tour of one island, its recipe built a layer at a time, and the shot list and still scripts that made the pictures on this page
