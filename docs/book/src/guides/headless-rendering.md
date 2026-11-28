# Headless Rendering

Flint can render scenes to PNG images without opening a window. This enables automated screenshots, visual regression testing, and CI pipeline integration.

## The `flint render` Command

```bash
flint render levels/tavern.scene.toml --output preview.png
```

This loads the scene, renders a single frame with PBR shading and shadows, applies the scene's `[post_process]` block, and writes the result to a PNG file.

## Camera Options

If the scene has a `[camera]` block, the render starts from that authored framing. The orbit-style flags override it:

```bash
flint render levels/tavern.scene.toml \
    --output preview.png \
    --width 1920 --height 1080 \
    --distance 30 \
    --yaw 45 \
    --pitch 30
```

| Flag | Default | Description |
|------|---------|-------------|
| `--output <path>` | `render.png` | Output file path |
| `--width <px>` | 1920 | Image width in pixels (640 per column in a sweep, 960 in a GIF) |
| `--height <px>` | 1080 | Image height in pixels (360 per column in a sweep, 540 in a GIF) |
| `--distance <units>` | scene `[camera]` or auto | Camera distance from the target |
| `--yaw <degrees>` | scene `[camera]` or auto | Horizontal camera angle |
| `--pitch <degrees>` | scene `[camera]` or auto | Vertical camera angle |
| `--target <x,y,z>` | scene `[camera]` or auto | Camera look-at point (comma-separated) |
| `--fov <degrees>` | scene `[camera]` or auto | Field of view in degrees |
| `--no-grid` | `false` | Disable ground grid |
| `--schemas <path>` | manifest, else discovered | Schema directories (repeatable). Without it: the project's `flint.toml` `schemas`, else discovery ([the rule](../concepts/assets.md#schemas-the-rule-beside-it)) |
| `--msaa <1\|4>` | `1` | Scene-pass MSAA sample count |
| `--render-scale <f32>` | `1` | Draw the scene at this fraction of the image (0.25--1), upscaled |
| `--gpu-time <frames>` | (none) | Render this many frames with GPU timing and print each pass's ms |
| `--frames <n>` | (none) | Draw a moving sequence of `n` frames ([Frame sequences](#frame-sequences)) |
| `--mesh <entity>=<files>` | (none) | Draw a frame per mesh file on that entity, one renderer for all ([Mesh sequences](#mesh-sequences)) |

## Post-Processing Flags

Every `[post_process]` key is one flag, `--set post.<key>=<value>`, spelled as the scene would write it. It repeats, and the command line wins over the scene block. A vector is comma-separated and a bool is `true` or `false`:

```bash
# Disable all post-processing (raw shader output)
flint render scene.toml --no-postprocess --output raw.png

# Custom bloom settings
flint render scene.toml --set post.bloom_intensity=0.08 --set post.bloom_threshold=0.8

# Adjust exposure
flint render scene.toml --set post.exposure=1.5

# Cheaper SSAO, depth of field, a warm grade
flint render scene.toml --set post.ssao_samples=16 --set post.dof_strength=0.6 --set post.dof_focus_distance=10 \
    --set post.dof_focus_range=5 --set post.grade_lift=0.03,0.02,0.015 --set post.grade_gain=1.04,1,0.94

# Fog: an effect with an on switch needs it set too
flint render scene.toml --set post.fog_enabled=true --set post.fog_density=0.05 --set post.fog_color=0.7,0.75,0.82
```

Styles take keys the same way. `--style <name>:<key>=<value>,...` turns a style on with those keys; `--set <style>.<key>=<value>` sets a key and leaves the style on or off as the scene had it. A colour in a `--style` word is `r/g/b` or `#rrggbb`, since commas separate the keys:

```bash
flint render scene.toml --style kuwahara:radius=6,anisotropy=0.5
flint render scene.toml --style contour:width=1.5,color=#2a1408
flint render scene.toml --style ascii:ramp=blocks,palette=amber,color=palette --set ascii.cell=12
```

The binary lists the keys, so this page doesn't:

| Command | Lists |
|---------|-------|
| `flint render --list-effects [--json]` | Every `[post_process]` key by effect, with its kind, default and tuned range. A value past the range still draws, with a warning |
| `flint render --list-styles [--json]` | Every style, its stage and each key's default and range; with a scene, its user styles too |
| `flint render --look help` | Every look and the sweeps that tune it |
| `flint render --style help` | Every style and its keys |
| `flint render --help` | Every flag, grouped by heading |

The per-effect flags these replaced went in #1144: given one, `flint render` stops with an unknown-flag error naming its `--set` or `--style` spelling.

The flags that are not `[post_process]` keys:

| Flag | Default | Description |
|------|---------|-------------|
| `--no-postprocess` | `false` | Disable entire post-processing pipeline |
| `--set <key=value>` | (none) | One `[post_process]` key (`post.<key>=v`) or one key of a style's table (`<style>.<key>=v`), repeatable, in the order given |
| `--style <name[:k=v,...]>` | (none) | Turn on any registered style over the scene, e.g. `ascii:cell=12,ramp=blocks`, `invert`, `kuwahara:radius=6`, `ascii:off` (off everywhere, entities' own included, #376); repeatable; applied after `--set` ([Stylize Passes](../concepts/stylize-passes.md#using-a-style)) |
| `--look <name\|path>` | (none) | A preset `[post_process]` block merged over the scene's (and over a look the scene names itself with `look = "<name>"`, which goes under its keys): `ascii_noir`, `matrix`, `ink_wash`, `graphite`, `watercolor`, `coloured_pencil`, `blueprint`, `charcoal`, `rotoscope`, or a `styles/<name>.look.toml`; `--set` and `--style` apply over it ([Looks and sweeps](../concepts/stylize-passes.md#looks-and-sweeps)) |
| `--boil-time <f64>` | `0` | Seconds of the wooze field to run, which picks the drawing |
| `--grain-time <f32>` | `0` | Post time driving grain and mode animation |
| `--style-time <f32>` | `0` | Post time animated styles read (the same clock as `--grain-time`) |
| `--render-mode <1-6>` | none | Deprecated (#746): the reality styles (`--style matrix`, `blood`, `drunk`, `tron`, `underwater`) |
| `--pixels-per-point <f32>` | `1` | High-DPI scale factor for styles sized in points |
| `--sweep <key=v1,v2,...>` | (none) | One labelled contact sheet of the frame at each value: `ascii.cell=6,8,12`, `post.exposure=0.8,1.2`, `look=a,b`, or `wooze.glide=0,1` ([below](#sweeping-a-knob)); cells default to 640x360, and pixel-identical neighbours are warned about. Give it twice for a grid: the first key across, the second down (#358) |
| `--sweep-crop <x,y,w,h>` | (none) | Draw each sweep cell at `--width`x`--height` (default 1920x1080) and keep this region 1:1, so point-sized styles show their final glyph size. Pixels, or fractions of the frame when a value has a decimal point (`0.4,0.48,0.33,0.33`); the sheet's header shows where the region sits ([Cells at the final scale](../concepts/stylize-passes.md#cells-at-the-final-scale)) |
| `--sweep-scale <cell\|full>` | `cell` | `full`: draw each sweep cell at the full size and shrink it to 640 wide, so the cell shows the final composition |
| `--report <file.json>` | (none) | Each column's (or the frame's) measures: mean luminance, near-black/white shares, edge density, the ASCII ramp-step histogram, the distance to `--reference` ([Measuring and refining a look](../concepts/stylize-passes.md#measuring-and-refining-a-look)) |
| `--reference <png>` | (none) | A target image: each frame or column's distance to it, printed with its terms, on the sheet's labels and in the report |
| `--reference-text <txt>` | (none) | The reference's glyph grid, as `--ascii-text` wrote it: an ASCII frame is then scored by its letters (mean colour, glyph coverage, glyph layout) rather than its pixels, in a sweep, a report and `--ai-refine` (#495; [Measuring and refining a look](../concepts/stylize-passes.md#measuring-and-refining-a-look)) |
| `--ai-refine` | off | With `--look` and `--reference`: an agent proposes edits, each rendered and measured, kept while the distance falls; writes `<look>_refined.look.toml`, its `.json` log and a sheet of the rounds. `--refine-rounds 4`, `--refine-candidates 4`, `--refine-out`, `--ai-provider anthropic\|mock`, `--ai-model`, `--max-cost` |
| `--ascii-text <file>` / `--ascii-text-ansi <file>` | (none) | Also write the ASCII style's character grid as UTF-8 text, or with 24-bit ANSI colours ([Reading a render as text](#reading-a-render-as-text), #317) |

### Reading a render as text

An ASCII render is a real character grid, so it can also be read rather than looked at. `--ascii-text` writes the grid the frame drew: one line per cell row, one character per cell, the same cells as the PNG (part cells at the borders included). A cell the picture passes through, under `scope = "entities"` or where a later style draws its own entity, is a space.

```bash
flint render flint-examples/pbr_test.scene.toml --style ascii --ascii-text frame.txt
#   Wrote 240x135 ASCII grid to frame.txt
flint render flint-examples/pbr_test.scene.toml --style ascii --ascii-text-ansi frame.ans && cat frame.ans
```

The text fits in a prompt, diffs line by line between two runs, and lets a test say "the box is `#`" without pixel tolerances. The ANSI file paints each glyph in its ink over its ground, for a 24-bit terminal. The grid comes from the GPU: a pass of one fragment a cell records which glyph the glyph pass draws at the cell's centre, and the frame copies it back. It runs only while capture is on (`SceneRenderer::set_style_text_capture` / `style_text`). A cell on a styled entity's silhouette holds that glyph plus the outline ink the entity draws (#288), so there the text names the centre's glyph.

## Lighting Flags

The `[environment]` shading levers can be overridden too; see [Lighting](../concepts/lighting.md).

| Flag | Default | Description |
|------|---------|-------------|
| `--oren-nayar <f32>` | scene or `0` | Lambert to Oren-Nayar diffuse blend, 0--1 |
| `--sheen-strength <f32>` | scene or `0` | Charlie-sheen rim strength (keep at or below about 0.3) |
| `--sheen-color <r,g,b>` | `1,1,1` | Sheen tint |
| `--no-shadows` | `false` | Disable shadow mapping (also disables volumetric light) |
| `--shadow-resolution <px>` | `2048` | Shadow map resolution per cascade |

## Debug Rendering Flags

Render debug visualizations for diagnostics:

```bash
# Wireframe view
flint render scene.toml --debug-mode wireframe --output wireframe.png

# Surface normals
flint render scene.toml --debug-mode normals --output normals.png

# Other modes: depth, uv, unlit, metalrough, style, edges
flint render scene.toml --debug-mode depth --output depth.png

# Wireframe overlay on solid geometry
flint render scene.toml --wireframe-overlay --output overlay.png

# Normal arrows
flint render scene.toml --show-normals --output arrows.png

# Raw linear output (no tonemapping)
flint render scene.toml --no-tonemapping --output linear.png
```

| Flag | Default | Description |
|------|---------|-------------|
| `--debug-mode <mode>` | (none) | `wireframe`, `wireframe-overlay`, `normals`, `depth`, `uv`, `unlit`, `metalrough`, `style`, `edges` |
| `--wireframe-overlay` | `false` | Draw wireframe edges over solid shading |
| `--show-normals` | `false` | Draw face-normal direction arrows |
| `--no-tonemapping` | `false` | Disable tonemapping for raw linear output |

Both wireframe modes include skinned meshes, drawn in their bind pose.

## Determinism and the Gates

`flint render` is built to be byte-stable so that pixel-diff gates can trust it. Identical scene, flags and GPU driver produce identical PNGs, with these caveats:

- **Time is pinned.** Film grain, the tear's drift and animated styles read a post time that headless render fixes at 0. Pass `--style-time` (or `--grain-time`) to pick a different but equally repeatable frame; two renders at the same value match, different values differ.
- **MSAA and FXAA default off** precisely so the default path stays single-sample and single-pass. Turn them on for hero shots, not for baselines.
- **Animation runs only when asked.** Without a flag skinned meshes render at bind pose. `--anim-time <s>` runs the scene's animation to that time first, as the player has it there ([Posed Characters](#posed-characters)). For one model on its own, the model previewer's render mode does the same: `flint edit model.glb --render out.png --anim-time 1.5`, or `--sequence file.sequence.toml --anim-time 2.0` to replay a timed sequence deterministically, or `--pose-bone joint:x,y,z` to turn a joint by hand.
- **Particles start at t = 0**, so emitters appear empty unless you pass `--particle-time <s>`, which steps them deterministically before the capture. `--time` does this too.
- **Cost levers are free to change** without affecting geometry: `--set post.ssao_samples=16` is roughly four times cheaper than the default 64 and usually indistinguishable on matte scenes ([ADR 0052](https://github.com/chrischaps/Flint/blob/main/docs/adr/0052-authorable-ssao-sample-count.md)), which matters when a CI job renders dozens of frames.

## Frame sequences

One render is one frame, so a style that remembers the frame before (the ASCII style's per-cell history, #277) never gets to use its memory. `--frames <n>` draws a sequence on one renderer instead, `--frame-dt` apart (default 1/60 s), moving the camera between frames. The styles see consecutive frames and their history runs as it does in the player, without a window, a script or a capture tool (#345):

```bash
flint render flint-examples/ascii_motion.scene.toml --no-grid \
    --width 1280 --height 720 --frames 181 --orbit 6.8755 --output out/seq.png
#   Sequence: 181 frames, 0.016667 s apart, orbiting 6.8755 deg/s
#   Rendered 181 1280x720 frames to out/seq_0000.png .. out/seq_0180.png
```

| Flag | Default | Description |
|------|---------|-------------|
| `--frames <n>` | (none) | Frames to draw, written as `<stem>_0000.png`... beside `--output` (with `--ascii-text`, numbered grids too) |
| `--frame-dt <s>` | `1/60` | Seconds between frames. Post time (`--style-time` is the start), grass wind, `--particle-time` particles, `--anim-time` animation and the ASCII history's smoothing (#342) advance by it |
| `--orbit <deg/s>` | (still camera) | Turn the camera about its target, from the scene's `[camera]` or the orbit flags |
| `--camera-path <file>` | (still camera) | Follow keys instead, position and target interpolated linearly |
| `--flip-stats` | `false` | Count the ASCII style's glyph flips and reversals, per frame and in sum |
| `--flip-json <file>` | (none) | Write the counts as JSON (per-frame arrays and the means) |
| `--no-images` | `false` | Skip the PNGs, for a measurement |
| `--last-frame` | `false` | Write only the last frame, to `--output` itself (not numbered): where the sequence ends, the history settled |

A camera path is a TOML list of keys, in seconds from the first frame:

```toml
[[key]]
time = 0.0
position = [3.2, 1.5, 8.5]
target = [0.6, 0.6, 4.2]

[[key]]
time = 3.0
position = [5.4, 1.5, 6.9]
target = [0.6, 0.6, 4.2]
```

### Measuring shimmer

`--flip-stats` reads the character grid the ASCII style drew each frame (the [text capture](#reading-a-render-as-text)), so it counts glyphs exactly, with no thresholds on pixels. It prints two numbers. **Flips** are the cells whose glyph changed since the frame before, and real motion flips glyphs too. **Reversals** are the cells that changed back to the glyph they had two frames ago (A, B, A). Motion rarely does that in two frames, but shimmer does little else, so reversals measure the shimmer itself. Its summary line reads like `tools/ascii_flips.py`'s, and the two agree cell for cell on the same frames.

The #277 bench, with the history on and off and with and without the edge glyphs (#267):

```bash
flint render flint-examples/ascii_motion.scene.toml --no-grid \
    --width 1280 --height 720 --frames 181 --orbit 6.8755 --no-images --flip-stats \
    --style ascii:temporal=off --style ascii:edges=0
#   Flips: 181 frames, 14400 cells: 203.7 flips/frame (1.41%), 36.2 reversals/frame (0.25%)
```

| `flint-examples/ascii_motion.scene.toml`, 181 frames | flips/frame | reversals/frame |
|---|---|---|
| `temporal = "off"`, `edges = 0` | 203.7 (1.41%) | 36.2 (0.25%) |
| `temporal = "on"`, `edges = 0` | 54.6 (0.38%) | **0.0** |
| `temporal = "off"`, edges on (default) | 319.2 (2.22%) | 58.9 (0.41%) |
| `temporal = "on"`, edges on (default) | 101.9 (0.71%) | **0.9** (0.01%) |

The history removes the tone glyphs' shimmer completely, as the player capture in #277 found (0.1 reversals a frame), and nearly all the edge glyphs' since they got one of their own (#477; 30.3 a frame before it). What's left is a line glyph showing in a cell for a single frame, almost never the same cell twice ([Temporal stability](../concepts/stylize-passes.md#temporal-stability), #481). Measured 2026-11-13. The scene's `[camera]` is the first pose of its orbit script, so `--orbit 6.8755` (the script's 0.12 rad/s) follows the same path as the player's capture.

A sequence is byte-identical run to run: the same flags give the same PNGs, which the player's `--frame-step` captures don't quite manage (#341). A debug build draws this bench at about a second a frame; `--no-images` and `--set post.ssao_samples=16` are the cheap ways to make it quicker. At the goldens' 640 x 360 it takes about a twentieth of a second a frame, and `flint goldens` holds it to a reversal budget ([sequence cases](#sequence-cases-a-shimmer-budget)).

### Mesh sequences

A procgen look test often has its frames already, as mesh files: one GLB per seed, per pose or per setting. `--mesh <entity>=<files>` draws a frame per file on one renderer, showing each file in turn on that entity, so twelve files cost one start-up instead of twelve (#222). The files are one GLB, a folder of them, or a wildcard in the file name, taken in natural order (`f2` before `f10`):

```bash
for s in $(seq 1 12); do flint gen specs/oak_tree.procgen.toml --seed $s -o out/oaks/oak_seed$s.glb; done
flint render flint-examples/mesh_sequence.scene.toml --mesh tree_a=out/oaks --sheet -o oaks.png --no-grid
#   Sequence: 12 frames, 0.083333 s apart
#   Rendered 12 640x360 frames as one 2664x1346 sheet to oaks.png
```

![Twelve seeds of one oak spec on a labelled contact sheet, one cell per GLB, drawn in one flint render run](../images/mesh-sequence-oaks.png)

| Output | What it writes |
|--------|----------------|
| `-o seq.png` | `seq_0000.png`... as `--frames` numbers them |
| `-o frames/f-%03d.png` | a PNG a frame, numbered as the pattern says |
| `-o oaks.gif` | one GIF at `--fps` (default 12; at most 50) |
| `--sheet -o oaks.png` | one contact sheet, each cell labelled with its file's name (cells 640x360 unless `--width`/`--height`) |

Repeat `--mesh` to move several entities at once, frame for frame: `--mesh tree_a=out/oaks --mesh tree_b='out/willows/w*.glb'` gives frame *n* the *n*th file of each, and refuses lists of different lengths. Frames are 1/`--fps` apart (or `--frame-dt`), so `--orbit`, `--camera-path`, post time and particles move as in any sequence. [`flint-examples/mesh_sequence.scene.toml`](https://github.com/chrischaps/flint-examples/blob/main/mesh_sequence.scene.toml) has three slots (`tree_a` in the middle, `tree_b` and `tree_c` either side) and a bench for scale.

The bound entity's `model` is pointed at an asset of its own (`mesh-seq/<entity>`) and marked `runtime`, so the scene's loader leaves it alone and other entities naming the same asset keep theirs. An entity with no model gets one. A GLB of several mesh nodes, or one moved by its node, is baked into one mesh, so a swap is one upload. Skinned files draw their rest pose. A mesh sequence draws on the still path, so it refuses `--time`, `--scripts`, `--sweep` and scenes with living props or a `[wooze]` table. On a shared machine, release build, 960x540: 12 oaks in one run took 2.05 s, and 12 runs of one file each took 24.2 s (the minimum of three alternating rounds). `crates/flint-cli/tests/render_mesh_cli.rs` checks that the last frame of a sequence is byte-identical to that file rendered alone.
## A Chosen Moment

`--time` captures a scene at a game time, so that two settings can be compared at the same instant:

```bash
flint render flint-examples/living_props.scene.toml --time 3.5 -o at-3.5.png
```

[Living props](../concepts/procgen.md#in-a-scene-the-living_prop-component), shallow wooze, the [shading boil](../concepts/post-processing.md) and the [wooze field](../concepts/procgen.md#the-wooze-field) they all read run from zero to that time, and so do the other clocks the player keeps: grass, ocean and post time (`--grain-time` overrides the post time), particles (`--particle-time` overrides those), and `--boil-time` holds the boil on one drawing. The grid stays off, as it is in the player. The same value gives a byte-identical PNG on the same machine and driver.

It also matches the player. `flint render --time T` and `flint-player --frame-step S --screenshot-at T` at the same window size drew the same pixels on both of Flint's living demo scenes, at four times from 0 to 11.75 s and at steps of 1/16 and 1/60 s: not one pixel of 921,600 differed. Clocks step 1/60 s at a time, or `--frame-step S` if you want to name a player run's step. Scenes whose field doesn't change over time get the same pixels from any step.

Several moments of one run are a list, each later than the one before:

```bash
flint render flint-examples/living_props.scene.toml --time 2,5,9.5 -o at.png
```

That writes a still a moment beside `--output`, numbered as a [`--frames`](#frame-sequences) sequence is (`at_0000.png`, `at_0001.png`, `at_0002.png`). It's one run: the scene loads once and the clocks step through the moments in order, so it simulates to the last moment once, where three renders would simulate to each. A moment that falls on the step (1/60 s, or `--frame-step`) gets the same bytes it gets rendered alone. Between moments off the step, the clocks take one short step to land on each, as a span's frames do. `--report json` has a capture a moment, and a `--sweep` writes a sheet a moment.

Physics doesn't run, and nor do animation clips or scripts unless you ask (`--anim-time`, [below](#posed-characters), and `--scripts`, next section). That's where the match ends. [`flint-examples/wooze_field.scene.toml`](https://github.com/chrischaps/flint-examples/blob/main/wooze_field.scene.toml) has a script that changes the step at 12 s, so without `--scripts` a capture agrees with the player up to there and not after (about 50,000 pixels differ at 13 s). When a scene has scripts it isn't running, or `animator` components and no `--anim-time`, the render names those entities in a warning. In [`flint-examples/shallow_wooze.scene.toml`](https://github.com/chrischaps/flint-examples/blob/main/shallow_wooze.scene.toml), whose figure is on an idle clip, everything but the figure matches without `--anim-time`.

## Posed Characters

`flint render` draws a skinned character in its bind pose unless it is told a time to pose it at. `--anim-time <s>` loads the scene's animation as the player does when the scene comes up (each skinned model's skeleton and clips, `.anim.toml` property tweens, sprite clips and sequences, found by the project's asset search) and steps it to `s` before the capture, in fixed 1/60 s steps that land on `s` exactly: every tier (skeletal clips with their crossfades and layers, sequences, property tweens, node and sprite clips), each `bone_probe` written, then [two-bone IK](../concepts/animation.md) over the posed world, as the player's frame runs them (#307).

```bash
flint render flint-examples/skeletal_test.scene.toml --anim-time 1.5 -o idle.png
#   Animation: ybot at t = 1.500s (1 skinned, 90 step(s) of 0.016667s)
```

The same value gives a byte-identical PNG. With `--time` the animation starts at `s` and runs on with the clock, `--frame-step` a step, so `--anim-time 0 --time 0..4 -o walk.gif` is four seconds of a walk cycle, and `--anim-time 0 --time 1` is the same picture as `--anim-time 1 --time 0`. With `--frames` each frame steps it `--frame-dt` on, and frame 0 is `--anim-time` itself.

Measured against the player on a copy of [`flint-examples/skeletal_test.scene.toml`](https://github.com/chrischaps/flint-examples/blob/main/skeletal_test.scene.toml) with a fixed `[camera]`, at 960x540 (`flint-player --frame-step 0.0166667 --screenshot-at T` against `flint render --anim-time T --time 0 --frame-step 0.0166667`): at T = 0 not one pixel differed; at 0.5, 1.0 and 1.5 s, 235 to 296 pixels on the figure differed by 1 of 255 and none by more. The frames either side of 1.5 s differ by about 3,500 pixels each, so it is the same frame of the clip. The same scene with no animator matched to the pixel, so the last bit is in the animation path, and its cause wasn't found.

What doesn't run: physics, so a ragdoll or a character pushed by its controller stands where the scene put it; and scripts' `on_sequence_cue` and `on_animation_end`, since nothing hears a cue headless (scripts run with `--scripts`, but cues and sprite ends are counted and dropped). A skinned entity needs a `skeleton` component beside its `animator` for its clip to play, in the player too: `--anim-time` names one that has none. A scene with nothing animated says so, and draws as it would without the flag.

## Scripts and an Expression Timeline

`--scripts` runs the scene's Rhai scripts as the player does, so what they do to the scene is in the capture. `--script-time <t>` is `--scripts --time <t>` in one flag (#371), named like `--particle-time` and `--anim-time`: the scripts run to game time `t` and the capture is taken there. [`flint-examples/ascii_story.scene.toml`](https://github.com/chrischaps/flint-examples/blob/main/ascii_story.scene.toml) styles nothing until its script does, so a still of it is a plain clearing; at its beats it isn't:

```bash
flint render flint-examples/ascii_story.scene.toml --script-time 3 -o barrel.png   # the barrel in glyphs
flint render flint-examples/ascii_story.scene.toml --script-time 5 -o bench.png    # the bench in amber blocks
flint render flint-examples/ascii_story.scene.toml --script-time 0..8 -o story.gif # the whole loop
```

A render that doesn't run a scene's scripts, a still included, names them in a warning and the flag that would. The stylize goldens hold it (`script-beat-is-the-authored-style`): a scene whose script takes its props' authored ASCII off at the first frame and gives it back at 2 s renders, at `--script-time 3`, the same bytes as `--time 3` with no script run.

`--expression-timeline` feeds scripts [expression states](../concepts/scripting.md#expression-api) from a file and implies `--scripts`:

```bash
flint render scenes/stage.scene.toml --expression-timeline timelines/one-turn.timeline.json \
  --time 0..12 --fps 12 -o one-turn.gif
```

Scripts start once the models are loaded, as in the player, and the scene steps once per clock step (1/60 s, or `--frame-step`) through the player's own frame, the same code (`flint_player::GameCore`, #725): the timeline's states that have come due, `on_expression` then `on_update`, the style tweens, what `on_update` asked for, the camera, `on_draw_ui` and what it asked for, animation, then the wooze field and living props. A script's style reads (`get_style_param`, `get_entity_style`) see the frame's styles as the scripts have left them, the step after they change, as in the player. Time 0 is the player's first frame: its `dt` is 0, and a state at `t = 0` is heard before anything is drawn. A state is due once the clock reaches its `t`, to within a microsecond, since 120 steps of 1/60 add up to a hair under 2.

It's deterministic, so a review can diff two renders:

- The clock is the step, and it is the only one: `timestamp()`, Rhai's wall clock, fails and says to use `total_time()`.
- `random()` and `random_range()` draw from a seeded sequence, the same every run. A player run with `--frame-step` draws the same one (#635), unless its `--seed N` picks another.
- Scripts run in the order of their entities' names, here and in the player. That order used to come from ids, which differ run to run.
- There is no input.

A capture carries out what scripts ask through the same dispatcher as the player (`flint_script::host`, #697), and the same code does each command that changes the game (#725): only sound, the window, other scenes and the like are each host's own, so a command reads the same in both and the capture differs only in what it can do. What changes the picture runs:

- everything scripts write to the world (`set_field`, `set_position`, a light's colour, a material);
- entity styles: `set_entity_style`, `set_style_param`, `clear_entity_style`, and `tween_style_param`, whose tweens step on the scripts' clock as the player's do; `get_entity_style` and `get_style_param` read the config the capture draws with;
- whole-frame styles (`set_post_style`, `set_post_style_param`, `reset_post_style`), `set_look` and `clear_look` (and `get_look()` reads the look the capture draws with: the scene's, `--look`, or a `look=` sweep's column, from `on_init` on), and `reset_style_history`;
- the `set_camera_*` overrides, `set_camera_roll` included, every `[post_process]` key a script sets (`set_post`, the tear's keys included) and the deprecated render modes (`set_render_mode`, for the steps that ask), `set_lod_scale`, `set_draw_distance_scale` and `set_quality`;
- `tune_living` (its `boil` too: `kuwahara`, `contour`, `on`, `enabled`), `clear_living`, `freeze_living`, `step_living` (a whole beat for every prop, the boil and shallow wooze, frozen or not), `load_living_preset`, `set_wooze`, `set_wooze_zone`, `remove_wooze_zone`, in a scene with living props or a wooze field, where their modules are enabled as in the player (#698);
- `push_state`, `pop_state` and `replace_state` (a state that pauses scripts pauses their `on_update`, as in the player), and `fire_event` between scripts;
- particles (#579): `play_effect`, `stop_effect`, `set_effect_param` and `emit_burst` reach the capture's particles, which step on the scripts' clock in the fixed 1/60 s steps `--time` already took, as do the emitters the scripts move: a trail (`emission_per_meter`) or a force follows the emitter where it flew. `--particle-time` beside it is where they stop on that clock (#1727): `--script-time 8 --particle-time 8` draws what `--script-time 8` does, `--particle-time 3` the particles as they stood at 3 s, and a still whose `--particle-time` is past its time runs them on from the world the scripts left. In a span or a list each frame has them at its own moment, up to `--particle-time`. A still with no `--time` or `--particle-time` draws no particles, and says so.

What a capture can't do is a named list, `flint_player::PRESENTATION_ONLY`, and a test fails on a command that is neither done nor on it. Sound, the low-pass, the cursor and the touch controls have nothing to show and are dropped quietly. The rest (`set_time_scale`, since the capture's clock is its fixed step; `set_camera_cut_detection`; `save_living_preset` and `commit_living`, which write files; the A/B view; `load_scene`, `reload_scene` and chunks; `quit_game`; `set_velocity_2d`, since physics doesn't step) is named once on stderr and in the report's `warnings`, as are the HUD and world lines, so whoever reads the capture knows what it isn't showing. Each capture in `--report json` also says the `expression` state the scripts had then.

`crates/flint-cli/tests/render_scripts_cli.rs` keeps this true: a script tints a light by `expression().state`, each state's colour is on the frames at its time, two renders are byte-identical, a tune, a freeze, a step and a preset reach living props, a script switches the boil off and on, an effect it plays and stops is drawn only between the two, and a comet a script flies lays the same trail with `--particle-time` as without it.

A scene with `living_prop` entities draws them in any `flint render`, at time 0 without `--time`. Procgen assets resolve as in the player only in those scenes. Other scenes draw exactly as they did.

## Sweeping a Knob

A wooze key on `--sweep` renders the same moment once per value of a wooze knob, side by side on one image:

```bash
flint render flint-examples/living_props.scene.toml --time 3.5 --sweep wooze.glide=0,0.25,0.5,1 -o glide.png
```

![The same moment in the living oak bench at four values of glide, as labelled columns on a strip of film](../images/render-sweep-glide.png)

It takes `wooze.amplitude`, `wooze.step`, `wooze.glide`, `wooze.jitter` and `wooze.preset` (`wooze.preset=boil,morph,calm`). Each column is a whole run of its own from time 0, since a prop's state at a moment depends on what the knob was all the way there. `--width` and `--height` are each column's size, 640 x 360 by default, as for every sweep.

Echoes, the other knob a living prop is tuned by eye with, sweep the same way (#531). `living.echoes.spread`, `living.echoes.alpha` and `living.echoes.count` write the column's value into that column's own copy of the scene's `[living] echoes` table before anything reads it, so each column is exactly what a scene with that table draws, pixel for pixel. The scene's other `[living]` values stay, and a species' own `echoes` still beats the scene's, as it would in the file:

```bash
flint render flint-examples/living_ease.scene.toml --time 1.5 --sweep living.echoes.spread=0,0.9,1.8 -o spread.png
```

![The held flame at 1.5 s with its echoes at spread 0, 0.9 and 1.8, as labelled columns](../images/render-sweep-echoes-spread.png)

Each value is checked as a spec's echoes are before anything loads: `count` a whole number up to 16, `spread` from 0 to 1.82 steps (where an echo has faded to nothing), `alpha` from 0 to 1. A scene with no living props is refused, since its columns could only be the same picture. An echoes sweep doesn't make the render a moment of the game the way a wooze sweep does (the editor's grid stays unless `--no-grid`), so a column matches a plain render of the scene copy with the same flags. Two keys make a grid as usual: `--sweep living.echoes.spread=0,0.9,1.8 --sweep living.echoes.alpha=0.12,0.35`.

A render with clocks (a `--time`, a wooze key, `--scripts`, `--report json`, or a scene with living props or a `[wooze]` table) draws a world and renderer a column like this whatever its key, so `--sweep ascii.cell=6,8 --time 0..1 -o cells.gif` animates a style sweep and `--report json` gives each of its captures a `column`. They take what a still render takes, cell for cell (#596):

- Two `--sweep` flags make a grid, a world and renderer a cell, the first key across and the second down: `--time 3.5 --sweep wooze.glide=0,0.5,1 --sweep wooze.step=0.25,0.5,1` judges the two knobs together on one sheet, with the moment top right. A cell that turns two wooze knobs takes both, and a preset file's knobs go under the other key's, so a `wooze.glide` row turns the glide a preset column set. `--report json` gives each capture a `row` as well as a `column`.
- `--sweep-crop` and `--sweep-scale` draw each cell at the full size and keep a region or shrink it, as in [Cells at the final scale](../concepts/stylize-passes.md#cells-at-the-final-scale).
- `--reference` and a `--report` file measure each cell at one moment, with the labels' distances and the nearest starred; with `--report json`, each capture carries its `distance` too. A span or a `--time` list is refused, since its frames would each measure differently: measure a moment with `--time T`.
- `--ascii-text` / `--ascii-text-ansi` write the grid of a moment, or one file a frame (`grid_0000.txt`...) for a span, a list or `--frames`. A sweep is refused, as on a still.
- `--gpu-time N` times the first cell's last capture, drawn N times more.
- `--frames N` steps the clocks `--frame-dt` a frame (default 1/60 s) and writes `seq_0000.png`..., with `--orbit`, `--camera-path`, `--flip-stats` and `--no-images` as in [frame sequences](#frame-sequences); the camera's move goes over where any script left it. It's refused with `--time` (both draw a span) and with `--sweep`, as on a still.
- `--ai-refine` redraws the one moment under each candidate look, the clocks never rewound, so a look can be tuned on the Woozy Grove at 3.5 s. A span or a list is refused (it refines one frame), and so is `--report json` (the refine writes its own log).

A sweep sets the scene's global value, the same one a `[wooze]` table would, and a scene without a table gets an empty one. Zones still apply on top. If a zone keeps any prop off the value, the column says what the props really read (`PROPS READ 0.25-0.80`). If two neighbouring columns come out pixel-identical, a warning says so: at this moment, nothing on screen is listening to that knob.

## Sweeping an Entity's Field

`--set` and `--sweep` reach any field of any entity's component, written `<entity>.<component>.<field>` (#1699): a terrain's grass and tiling, a light's direction, a material's roughness. The value is written into the loaded world after the scene's packages settle it and before the renderer binds it, so what a package builds from the field at load is built from the value: a terrain's chunks, its texture tiling and its grass come out as a scene with that value written in would make them.

```bash
flint render tests/fixtures/scenes/terrain_grass.scene.toml --sweep ground.terrain.grass.density=10,30,60 -o density.png
flint render tests/fixtures/scenes/terrain_grass.scene.toml --set sun.light.direction=-0.9,0.35,0.2 -o evening.png
flint render tests/fixtures/scenes/terrain_grass.scene.toml --sweep ground.terrain.texture_tile=4,8,16 \
    --sweep "sun.light.direction=0.6,0.8,0.3|-0.9,0.35,0.2" -o tile_by_sun.png
```

The first part is the entity's name, the second its component and the rest the field, as its schema names it (`grass.density`; `flint schema terrain` lists a component's fields). The value is read as the schema types the field (a number, a whole number, `true` or `false`, a vector as `x,y,z`, one of an enum's values) and held to its range; split a sweep's values on `|` when they are vectors. An entity, component or field the scene doesn't have is refused before a GPU wakes, naming what it does have and the nearest name:

```text
Error: --set groud.terrain.grass.density=30: no entity 'groud' in this scene (did you mean `ground`?); its entities: barrel, ground, sky, sun
```

A sweep of an entity's field draws a world and renderer a column, as a render with clocks does, so it takes what such a render takes (`--time`, a second `--sweep` for a grid). A key with three or more parts is an entity's unless it starts `post.`, `wooze.` or `living.`.

## Variants Side by Side

A sweep turns one key. To compare things that aren't one key (two looks against a style, MSAA on and off, three palettes at two cell sizes), give each its own flags with `--variant "label: --flag value ..."`, as often as needed, and every one is drawn at the same camera onto one labelled sheet:

```bash
flint render flint-examples/ascii_entities.scene.toml --no-grid -o scope.png \
  --variant "smooth: --style ascii:blend=0" \
  --variant "per entity, screen grid:" \
  --variant "full screen: --style ascii:scope=screen" \
  --variant "per entity, object grid: --style ascii:grid=object" \
  --zoom 860,380,1380,620@2
#   [1/4] smooth: --style ascii:blend=0
#   [2/4] per entity, screen grid: (the base command)
#   [3/4] full screen: --style ascii:scope=screen
#   [4/4] per entity, object grid: --style ascii:grid=object
#   Wrote 4 variants as one 3944x842 sheet to scope.png (each variant's frame beside it as .\scope-<label>.png)
#   Wrote zoom 860,380,1380,620@2 as a 4264x782 sheet to .\scope-zoom.png
```

![The ASCII meadow four ways: smooth, per entity on the screen grid, full screen, and per entity on each object's grid, each labelled with its flags](../images/render-variants-scope.png)

![The same four at 2x nearest neighbour: the bench, the lantern on its crate and the barrel, glyph for glyph](../images/render-variants-scope-zoom.png)

A per-entity style's props switch it on themselves, so a scene table's `enabled = false` leaves them in glyphs. `--style ascii:off` is off everywhere, props included (#376), with the rest of the post-processing as authored; `ascii:blend=0`, as the first variant has it, draws the same frame. Before #376 `ascii:off` left the props in glyphs, and the warning about pixel-identical neighbours (below) is what showed it.

Each variant is the whole command line (every flag but `--variant`, `--variants`, `--zoom` and `--output`) with its own flags after it. A flag given in both takes the variant's value, and a repeatable one (`--style`) adds to the base's, so `--width 1280 --look graphite` before the variants applies to all of them. The label is the text before the first `:`; `"label:"` alone is the command as given, and a variant that starts with `-` is labelled with its flags. Each label's flags are written dim under it on the sheet, cut short with `~` when they don't fit the cell (the terminal prints them whole). Without `--no-grid` the editor grid is in every variant, as in a plain `flint render`.

What gets written, for `-o scope.png`:

- `scope.png`: the sheet, its frames shrunk to 960 wide when they're larger (the subtitle says so), each zoom's region outlined in amber.
- `scope-<label>.png`: each variant's own frame at full size, exactly what `flint render` with those flags writes alone.
- `scope-zoom.png` and `scope-<label>-zoom.png`: with `--zoom X0,Y0,X1,Y1@N`, the region (in pixels of the frame) of every variant, N times larger with nearest neighbour, so each pixel is an N x N block and a glyph's strokes can be counted. Without `@N` the crop is as large as fits 640 across, up to 8x. A second `--zoom` writes `-zoom2`.

Lists worth keeping go in a file, `--variants file.toml`:

```toml
title = "ASCII: per entity, full screen, object grid"   # the sheet's title (default: the scene)
zoom = ["860,380,1380,620@2"]                         # as --zoom; the command line's add to these

[[variant]]
label = "full screen"
flags = "--style ascii:scope=screen"    # a line, split as a shell would, or
# flags = ["--style", "ascii:scope=screen"]   # the words themselves
```

[`flint-examples/variants/`](https://github.com/chrischaps/flint-examples/tree/main/variants) has two: `ascii_scope.variants.toml` puts the ASCII spike's (#261) three routes side by side on [`flint-examples/ascii_entities.scene.toml`](https://github.com/chrischaps/flint-examples/blob/main/ascii_entities.scene.toml), and `ascii_rounds.variants.toml` redraws the spike's two rounds of full-screen glyphs on any scene, one command a scene:

```bash
flint render flint-examples/mesh_meadow.scene.toml --no-grid --variants flint-examples/variants/ascii_rounds.variants.toml -o meadow.png --zoom 760,400,1160,625@2
```

![The meadow's lantern at 2x through the spike's rounds: smooth, the continuous ramp, banded tone, and banded tone with edge glyphs](../images/render-variants-rounds-zoom.png)

Every variant renders in the one process on one GPU device, with glTF files decoded once and texture mip chains built once, as `flint goldens` runs its cases. Each still builds its own renderer, since a variant can change what a renderer is built with (MSAA, shadows, the scene's styles). A variant is one still: one that draws `--frames`, a mesh sequence or a `--time` span is refused. Variants that come out a different size are refused too (a sheet has one cell size), and two neighbours that come out pixel-identical are named in a warning, since the flags that differ changed nothing this frame shows.

## A Span of Time as a GIF

Stills can't show motion. Give `--time` a span and `--output` a `.gif`:

```bash
flint render flint-examples/living_props.scene.toml --time 0..4 --fps 12 -o grove.gif
flint render flint-examples/living_props.scene.toml --time 0..4 --sweep wooze.glide=0,1 -o glide.gif
flint gen specs/examples/oak_living.procgen.toml --strip --frames 48 --fps 24 -o oak.gif
```

The span leaves out its last moment, so that a span one cycle long loops cleanly. `--fps` goes up to 50, which is as fast as browsers will honestly play a GIF. A frame is 960 x 540 by default.

Nothing moves in the file that didn't move in the render. All the frames share one palette with no dithering, and a pixel the render left alone is written as transparent over the last frame. On 24 frames of the bench, in which 75.5% of the pixels never change, this keeps all of them still, where the `image` crate's encoder, with a new palette every frame, shimmers 81% of them by as much as 22 levels. That shimmer would look just like the boil you're trying to judge. It also comes out smaller: 1.8 MB to its 2.5 MB.

### A span as a contact sheet

A GIF moves only for a reader that plays it. An agent reviewing renders opens a GIF and sees its first frame. Add `--strip` and the same span is written as one PNG, a tile every `--every` seconds (default 1), each labelled with its time:

```bash
flint render flint-examples/woozy_grove.scene.toml --time 0..8 --strip --every 1 --columns 3 -o grove.png
flint render flint-examples/woozy_grove.scene.toml --time 2,5,9.5 --strip -o moments.png
flint render flint-examples/ascii_story.scene.toml --script-time 0..8 --strip --every 2 --label off -o story.png
```

![The Woozy Grove from 0 to 8 s, a tile a second, three across](../images/render-strip-grove.png)

A strip is for comparing, not for looping, so a span's end is a tile when a step lands on it: `0..8 --every 1` is nine tiles, where the GIF of `0..8` stops before 8. A list's moments are its tiles. Tiles are 640 x 360 unless `--width` and `--height` say otherwise, `--columns` (or `--cols`) sets how many go across (by default, the fewest that keep the sheet no taller than it is wide), and a strip draws at most 100.

Each tile is the frame `--time <t>` draws alone at the tile's size, pixel for pixel. The clocks run as the GIF's do, a `--frame-step` at a time from the span's start, so everything the scene simulates on the way is as it would be. Each tile is then drawn as a first frame, so a style with a history (the ASCII style's, which a GIF's frames follow on from) starts that history fresh at every tile. To check a tile, render its moment alone at that size and compare: on the grove above, `--time 5 --width 640 --height 360` matches its tile exactly.

`--label off` leaves out the title, the times and the borders: the tiles alone with 4 pixels of paper between them, so tile (c, r) of a W x H strip starts at (c x (W + 4), r x (H + 4)) and a script can cut it back out.

### Long spans

A span of any length renders in about the memory of one frame. The palette is learned from every frame, so the GIF can't be encoded until the last one is in, and until then each frame waits on disk beside the output (`x.gif.frames~`, removed when the GIF is written, or if the render fails) as its difference from the frame before, deflated. Footage that is mostly still costs almost nothing there. The GIF comes out the same, byte for byte, as when all the frames were held at once.

To edit the footage, or to encode it yourself, give `--output` a numbered PNG path instead. Each frame is written as it's captured, and nothing waits:

```bash
flint render live.scene.toml --scripts --time 0..900 --fps 8 -o frames/live-%05d.png
ffmpeg -framerate 8 -i frames/live-%05d.png -pix_fmt yuv420p live.mp4
```

`%d` numbers from 0 at its natural width, and `%05d` pads to five digits. A span's clocks, and its scripts, run on to the span's end, though the end itself is never a frame, so a script's log covers all of `0..900` rather than stopping at the last capture.

## What a Prop Was Doing

`--report json` writes one JSON object on stdout, and moves everything else to stderr:

```bash
flint render flint-examples/wooze_field.scene.toml --time 3.5 -o at-3.5.png --report json
```

```json
{
  "scene": "The Wooze Field", "output": "at-3.5.png", "width": 1920, "height": 1080,
  "frame_step": 0.016666666666666666, "wooze_field": true, "wooze_zones": 2,
  "captures": [{
    "time": 3.5,
    "props": [{
      "entity": "oak_00", "asset": "oak_living@7", "lineage_seed": 7,
      "position": [-48.0, 0.0, -30.0], "phase_offset": 0.61965674, "beats": 7.619656741619093,
      "poses": { "index": 7, "weight": 0.13669996, "shape_seed": 11430650338220828881,
                 "lowest": 7, "highest": 8, "gliding_parts": 51, "parts": 243 },
      "wooze": { "amplitude": 1.0, "step": 0.5, "glide": 0.3, "jitter": 1.0 },
      "echoes": 6,
      "species": "oak_living",
      "values": {
        "step": { "value": 0.5, "layer": "global" },
        "glide": { "value": 0.3, "layer": "global" },
        "echoes.count": { "value": 6, "layer": "spec" },
        "stagger": { "value": "per_level", "layer": "spec" },
        "...": "amplitude, jitter, echoes.spread, echoes.alpha and variance.* the same way"
      }
    }]
  }],
  "still_props": [],
  "warnings": ["scripts don't run without --scripts, so what director would do to this scene isn't in it (--script-time T runs them to game time T)"]
}
```

There's one capture per image in the file: per column in a sweep (each with a `column`, the knob's value), and per frame in a span. Props come in order of name.

`poses` is what was drawn, read from the blend: `index` and `weight` are the first part of the skeleton, the trunk's first segment, leaving that pose toward the next, and `shape_seed` regrows it. `lowest` and `highest` are how far a staggered tree's parts have spread, and `gliding_parts` is how many are between poses instead of holding, so a frozen-looking tree has a number that says why. `wooze` is what the field said where the prop stands. `species` is the prop's spec, and `values` has every value a [species](../concepts/procgen.md#species-values) can set, as the prop runs on it, with the layer that set it: `spec`, `entity` (a `living_prop` stagger), `global` (the scene's `[living]` or `[wooze]`), `zone:<name>` where a zone has the last word, or `species`. A zone's `value` can be part way to its own, inside its falloff. `still_props` lists entities that asked to be living and drew as still models; the reason is in stderr.

Why the runtime values are here and not in `flint query`: query reads scene files, and none of this is in one.

## CI Pipeline Integration

Headless rendering works on machines without a display. On one without a GPU, it needs a software adapter: lavapipe (`mesa-vulkan-drivers`) on Linux, WARP on Windows. [Linux and Headless Setup](../getting-started/installation.md#linux-and-headless-setup) has the packages. Use it in CI to catch visual regressions:

```yaml
# Example GitHub Actions step
- name: Render preview
  run: |
    cargo run --bin flint -- render levels/tavern.scene.toml \
      --output screenshots/tavern.png \
      --width 1920 --height 1080

- name: Upload screenshot
  uses: actions/upload-artifact@v4
  with:
    name: screenshots
    path: screenshots/
```

## Golden Suites

`flint goldens` renders a `*.goldens.toml`, a list of cases, as `flint render` would and compares each with a golden PNG (#271). Before #327 this was `render-suite <x>.goldens.toml`; that spelling ran for a release more and is gone since #1141 (#709 moved the music half of `render-suite` to `flint music render`). It exits non-zero when any case moves past its tolerance, so it works as a gate in a script or a test:

```bash
flint goldens crates/flint-cli/tests/golden/stylize.goldens.toml
#   PASS  ascii-full      0.00% past 48 (limit 2.00%), mean 0.00 (limit 3.00), max 0, 1316 ms
#   ...
flint goldens my.goldens.toml --case tavern --out-dir out/goldens
flint goldens my.goldens.toml --bless          # write the renders over the goldens
```

```toml
[suite]
name = "stylize"
root = "../../../.."            # cases run from here; scene paths are relative to it
width = 640                     # default 640 x 360
height = 360
args = ["--schemas", "schemas"] # before every case's own flags

[tolerance]                     # the defaults below; a case may override any
level = 48                      # a pixel differs past this many levels (largest channel, 0-255)
share = 0.02                    # fail when more than this share of pixels differ...
mean = 3.0                      # ...or the mean difference passes this

[[case]]
name = "ascii-full"
scene = "flint-examples/pbr_test.scene.toml"
golden = "ascii_pbr_test.png"   # beside the manifest; default "<name>.png"
args = ["--style", "ascii"]     # any flint render flags
# width, height and tolerance = { ... } override the suite's
text = "ascii_pbr_test.txt"     # optional: the ASCII grid too, compared exactly (#317)
text_cells = 0                  # ...or with at most this many cells different
```

A case with `text` is also a structural golden. It renders with `--ascii-text`, and its character grid must match the checked-in one cell for cell, with the PNG kept as the visual check. When cells move, `<case>.text.diff` lands beside the render. It shows each row that moved, the golden's line over the render's, with a caret under each cell, so a drift can be read without opening an image:

```text
row 4: 2 cell(s)
  golden |-----------------------------=====++++++++++++=====-----------------------------|
  render |-----------------------------=====+=+=++++++++=====-----------------------------|
                                             ^ ^
```

That's `ascii-full` with `brightness=-0.004` added. The PNG check passes it, with 0.19% of pixels moved against a 2% limit. The text check fails it, because 28 cells in 8 rows changed glyph. A structural golden is much stricter than a pixel tolerance, so give a case `text_cells` if its glyphs sit on a tone boundary that another GPU may round the other way.

### Cases that match a second render

Some claims aren't about a picture but about two pictures being the same: "a style that fails to compile draws the frame as if it weren't there". A case with `matches` states that (#417). It has no golden file. It renders the scene with its own `args`, then again with `matches` in their place, and the two must be identical unless the case gives a `tolerance`. Both renders come from one adapter in one run, so the case holds on any GPU and has nothing to bless. The second render is `<case>.reference.png` in the out dir, shown as the golden on the contact sheet.

`error` adds a check on what the render reported: after the case renders, some user style's error must contain that text, which is the message `flint render` prints as a warning (with `--isolate`, the render's whole log is searched).

```toml
[[case]]
name = "user-style-broken"
scene = "crates/flint-cli/tests/golden/fixtures/broken_style.scene.toml"
args = ["--no-grid", "--style", "broken"]   # a style whose WGSL fails
matches = ["--no-grid"]                     # must equal the frame without it
error = "broken.wgsl:9:9"                   # and say where it failed
```

The stylize suite's broken-style case is stricter than it looks. A display-stage user style reads its input through the prelude's sRGB-to-display curve and writes through the inverse, and the passthrough does too. So the frame equals the unstyled one only while the two curves undo each other. With `flint_to_linear`'s exponent changed from 2.4 to 2.2, 98% of the pixels move (mean 7 levels), and the case fails.

### Sequence cases: a shimmer budget

A golden image pins a frame, and shimmer isn't in any one frame: it is a glyph that changes and changes back. A case with `frames` is a sequence instead (#478). It has no golden file. It draws that many frames on one renderer, as [`flint render --frames`](#frame-sequences) does, with the camera moving by `orbit` (degrees a second) or along `camera_path` (a camera path file, from the suite's root), `frame_dt` apart (default 1/60 s). Then it counts the ASCII style's glyph flips and [reversals](#measuring-shimmer) from its own grid, and fails when the mean reversals a frame pass `max_reversals`, or the mean flips pass `max_flips` when it gives one:

```toml
[[case]]
name = "ascii-motion-tone"
scene = "tests/fixtures/scenes/ascii_motion.scene.toml"
args = ["--no-grid", "--style", "ascii:edges=0"]   # any flint render flags but the sequence's own
frames = 30
orbit = 6.8755                  # or camera_path = "path/to/cam.toml"
max_reversals = 0.5             # A-B-A reversals a frame, the mean; required
max_flips = 15.0                # glyph changes a frame, the mean; optional
```

```text
  PASS  ascii-motion-tone   0.00 reversals/frame (limit 0.50), 7.9 flips/frame (limit 15.0), 30 frames, orbit 6.8755 deg/s, 998 ms
  PASS  ascii-motion-edges  0.18 reversals/frame (limit 1.00), 15.3 flips/frame (limit 30.0), 30 frames, orbit 6.8755 deg/s, 985 ms
```

The stylize suite has two, on a frozen copy of `flint-examples/ascii_motion.scene.toml` under the #277 bench's slow orbit: `ascii-motion-tone` (the tone glyphs alone, `edges=0`) and `ascii-motion-edges` (the default look, whose line glyphs keep a history of their own since #477). Each budget sits well under what a broken history measures. These are the numbers at 640 x 360 on an RTX 4070, with DX12 within 0.1:

| `ascii_motion`, 60 frames | tone: reversals | tone: flips | edges: reversals | edges: flips |
|---|---|---|---|---|
| history on (the cases) | 0.0 | 9.4 | 0.16 | 19.1 |
| `hysteresis = 0` | 2.2 | 24.1 | 3.5 | 41.7 |
| `temporal = "off"` | 10.5 | 39.9 | 18.8 | 76.7 |
| the budget | 0.5 | 15 | 1.0 | 30 |

The cases draw 30 frames since #961 (they were 60, about 160 s of CI's WARP job): the means a frame don't depend on the count. At 20, 30 and 60 frames the tone case reads 0.00 reversals each time and 2.39, 2.32 and 2.21 with `hysteresis = 0`; the edges case 0.17, 0.18 and 0.12, and 3.11, 3.46 and 3.50. Flips grow a little with the count (tone 6.1, 7.9, 9.4). WARP reads what the RTX reads (at 60 frames: 0.00 and 9.4, 0.09 and 17.5).

Each case catches its own regression. With the tone glyphs' hold taken out of `ascii_cells.wgsl`, both cases fail (2.21 and 1.84 reversals a frame). With the edge cells' history taken out of `ascii_edge_cells.wgsl`, `ascii-motion-tone` still passes at 0.00 and `ascii-motion-edges` fails at 10.0. `tests/render_goldens.rs` runs the tone case again with `hysteresis=0`, at 20 frames, and requires it to fail, so a budget loosened past that regression fails the test.

A sequence case takes no `golden`, `text`, `matches`, `error` or `tolerance`, and its `args` can't repeat what its keys say (`--frames`, `--orbit`, `--camera-path`, `--frame-dt`, `--flip-json`, `--output`...): the manifest is refused with the case's name. Its frames are drawn with `--flip-json <case>.flips.json --last-frame`, so the out dir has the per-frame counts and `<case>.png`, the last frame. Its `report.json` entry has a `sequence` object (`reversals_per_frame`, `flips_per_frame`, the budget, and the per-frame `flips` and `reversals`), and it never drifts or blesses: a budget changes only by editing the manifest, with the measurement that justifies it. Sequences are deterministic, so the counts are the same run to run on one adapter.

### The contact sheet

Every run writes `index.html` to the out dir (#329): one card a case with the golden, the render and the diff side by side, then a meter for each number against its limit (the tick is the limit), the case's scene and flags, and the text diff when its grid moved. Cases that failed come first, then the ones where any pixel moved, then the identical ones, each group in manifest order; the buttons at the top filter by group. **blink** flips a render with its golden in place, which shows a one-pixel shift that a side-by-side hides. The page reads its images beside itself (`<case>.png`, `<case>.diff.png`, and `golden/<case>.png`, a copy of the golden as it was before the run), so the out dir can be zipped or uploaded whole.

A `--bless` still compares before it writes. Its sheet shows each case's old golden as **was** and the diff as what the bless changes: review that page, not the folder.

A [sequence case](#sequence-cases-a-shimmer-budget) has no golden or diff. Its card charts every frame instead: the reversals as bars against the dashed budget and the solid mean, red when the case is over, and the flips as a faint line on a scale of its own behind them. Beside the chart is the sequence's last frame, and under it are meters for the two means against their limits. The **sequences** filter shows only these cases.

### Drift

A tolerance lets a case pass when it isn't the golden's exact bytes, and those small differences add up across merges. While #273 was blessed, three cases (`ascii-full-detailed-tint`, `style-mask` and `look-sweep-cell`) were found 0.37% to 1.88% off their goldens, each inside its limit. Some earlier merge had moved them and nobody re-blessed, because they still passed. The next real change then had to be told apart from that old drift (#387).

A case that passes but isn't byte-identical (any pixel or any grid cell moved) now prints a `DRIFT` line under its `PASS`, and its `report.json` entry has `"drift": true`. The run ends with a tally, either way:

```text
  PASS  ascii-full-detailed-tint       0.70% past 48 (limit 2.00%), mean 0.96 (limit 3.00), max 255, 2720 ms
  DRIFT ascii-full-detailed-tint     2150 pixel(s) moved (max 255): inside the tolerance, not byte-identical
  PASS  style-mask                     0.00% past 48 (limit 2.00%), mean 0.00 (limit 3.00), max 0, 1159 ms
...
drift: 36 passing case(s) not byte-identical with their golden: ascii-full-detailed-tint, ascii-full-hidpi, ...
  (--bless-drifted re-blesses only those, for a catch-up commit)
```

or `drift: none, every passing case is byte-identical with its golden`. The contact sheet's chip reads **pass, drifted** and its filter is **drifted**, and CI's summary marks the row and lists the drifted cases at the end. On an adapter with no variant for a case, drift is measured against the plain golden, so on WARP it mostly reports the gap between adapters.

`--bless-drifted` blesses only those cases. It is meant for one catch-up commit with nothing else in it, so that the next change's diff shows only what that change moved. Failing cases are left alone and still fail the run. Look at the sheet first: each re-blessed case shows its old golden as **was**.

### One process

Cases run in the `flint goldens` process itself (#329). Each one's flags are parsed as `flint render` parses them and go to the same function, on one GPU device kept for the whole run. Every glTF is decoded once (`flint_import::memoize_imports`) and every texture's mip chain is built once (`flint_render::memoize_mip_chains`). What a renderer builds that nothing writes is kept on the device for the next case too (`flint_render::pipeline_cache`): its pipelines (#911), and its models' and files' textures and its meshes' vertex and index buffers, keyed by their bytes (#961). Each case still builds its own renderer, so it shares only the device, those decoded bytes and those immutable GPU objects with the case before it; the run's last line counts the pipelines, textures and mesh buffers built and reused, and `--fresh-pipelines` builds every case's anew. On WARP the uploads mattered most: a case on a scene with the props' 2048-texel textures uploaded 130 to 180 MB, which took 3 to 13 s a case on most of CI's runners, and the skinned YBot's 3.5 MB of mesh about half a second more. For the 41 stylize cases in a debug build, the run's CPU time went from about 120 s to 55 s. Summing each case's best time over several runs, the suite went from 115 s to 45 s, and a props-scene case from about 3.2 s to 1.1 s.

The cost is crash isolation. A case that panics is run again in its own `flint render` process (the device is dropped and made again for the next case), and its log is the case's message. `--isolate` spawns every case, as before #329.

| Flag | Description |
|------|-------------|
| `--bless` | Write each render (and each `text` grid) over its golden instead of comparing. The contact sheet shows what each replaced. Look at it before committing |
| `--bless-drifted` | Bless only the cases that pass but aren't byte-identical with their golden ([drift](#drift)); failures still fail |
| `--case <name>` | Only this case. A name that is exactly a case's picks that case alone (`--case ascii-silhouette-cell` skips `ascii-silhouette-cell-object`); one that names no case picks every case whose name contains it (`--case ascii-silhouette` runs both). Repeatable: a case runs when any filter picks it |
| `--out-dir <dir>` | Where renders, `<case>.diff.png` (the golden dimmed, amber where a pixel moved, red past the level; written when any pixel moved), `report.json` and the `index.html` contact sheet go; default a folder in the system temp dir |
| `--require-gpu` | Fail instead of skipping when there is no GPU adapter (also `FLINT_REQUIRE_GPU=1`) |
| `--bless-variant` | Write each render as this adapter's variant of its golden, `<stem>.<key>.png` |
| `--isolate` | Run each case as its own `flint render` process: slower, but a crash takes only its case down |

Without a GPU adapter every case is skipped and the suite passes, unless `--require-gpu` or `FLINT_REQUIRE_GPU=1` is given. Under `FLINT_REQUIRE_GPU`, an adapter named by `WGPU_ADAPTER_NAME` that doesn't exist is also a failure; without it, the suite falls back to the default adapter.

### Adapters and golden variants

Two adapters never render exactly alike. The difference is usually small, but a backend can be as far off as a real regression, so a golden can carry a **variant** per adapter beside it: `kuwahara.warp.png` next to `kuwahara.png`. The suite prints the adapter it found and its key: `warp` (WARP, the software DX12 adapter), `lavapipe` (Mesa's software Vulkan), or else the backend's name (`vulkan`, `dx12`, `metal`, `gl`). A case compares with its adapter's variant when there is one, and with the plain golden otherwise. `--bless` rewrites whichever of the two the case compared with, and `--bless-variant` creates the variant. Each case in `report.json` records `adapter`, the `golden` it compared with, and `variant`, the path where this adapter's variant would go.

On CI, the `GPU tests (WARP)` job (`.github/workflows/ci.yml`) runs the stylize GPU tests and the engine goldens on WARP, with `FLINT_REQUIRE_GPU=1` set. Its summary lists every case's margin, and its `stylize-goldens-warp` artifact holds the renders and diffs, with the contact sheet: open its `index.html`. To bless a WARP variant, copy the case's render from that artifact to its report's `variant` path. Since wgpu 30, WARP is listed on a machine that has a GPU too, so `WGPU_BACKEND=dx12 WGPU_ADAPTER_NAME="Microsoft Basic Render Driver"` runs a case on it locally. A local WARP render is not always byte for byte the runner's: on one Windows 11 machine `kuwahara` matched its WARP variant exactly and `invert` had 20 pixels off. So bless WARP variants from the artifact, and use a local run to find a WARP difference before pushing. The job compiles shaders with the DXC linked into every binary, its archive kept in an Actions cache, and fails if `flint dxc status` doesn't say `DXC (static, ...)` ([DX12's shader compiler](../cli-reference/overview.md#dx12s-shader-compiler)). A last step keeps the FXC fallback tested. It runs a few cases with `WGPU_DX12_COMPILER=fxc` (`invert`, `edges-view`, `pencil-full`, `watercolor`; not `kuwahara`, whose WARP variant is DXC's and which FXC draws 1.1% of pixels away) and uploads them as `stylize-goldens-warp-fxc`. Engine styles are pinned by `crates/flint-cli/tests/golden/stylize.goldens.toml` ([Stylize Passes](../concepts/stylize-passes.md#goldens)).

The engine's goldens run as `cargo test -p flint-cli --test render_goldens`. Each run writes to its own `target/tmp/stylize-goldens-<pid>`, so two runs in one target directory don't read each other's half-written output. The folder is removed when the run passes and kept when it fails, and the test prints its path. `FLINT_GOLDENS_OUT=<dir>` names a folder that is kept either way: CI sets it to `target/tmp/stylize-goldens`, the folder its summary and artifact read.

flint-render's own GPU tests (`stylize`, `runtime_mesh`, `quality`, `shading_boil`, `panels`, `pipeline_cache`, `dev_shader`, and the crate's unit tests) share one device per test binary, made on first use by `tests/shared_gpu`. Each test made its own device until a run hung for hours: on Windows with an NVIDIA card, creating a Vulkan device while a finished test's thread exits can deadlock the driver against the Windows loader lock. A test borrows the shared device alongside the others. It takes it alone only when it counts objects across the whole device or switches something the whole process shares (the pipeline cache, the shader folder). Error scopes are no reason to: since wgpu 28 each thread has its own. `FLINT_GPU_TEST_PARALLEL=0` lends the device to one test at a time. That was the default while wgpu 23 stalled DX12 tests that waited side by side; on wgpu 30, sharing is faster on every backend (stylize: 8.8 s to 3.4 s on Vulkan, 13.1 s to 6.6 s on DX12, 18.9 s to 13.2 s on WARP, on an RTX 4070 machine). A watchdog aborts the binary and names the test once any test has held the device longer than `FLINT_GPU_TEST_TIMEOUT` seconds (300 by default), so a hang ends in minutes with a name, not in hours with none.

A GPU wait outside the tests has no watchdog. wgpu 30 waits for as long as the GPU takes (wgpu 23 gave up after 60 s), so Flint's waits go through `flint_render::wait_for_gpu`, which stops at `FLINT_GPU_WAIT_TIMEOUT` seconds when that is set and panics with a message naming it. CI's GPU job sets 120, so a hung GPU in the goldens fails the step in two minutes instead of running to the job's 60-minute limit:

```text
the GPU didn't finish its work within 2 s (FLINT_GPU_WAIT_TIMEOUT): the device is hung (#948)
```

## Visual Regression Testing

For a game's own scenes, a golden suite as above is the shortest path. By hand, the same workflow is:

1. **Baseline** --- render a reference image and commit it:
   ```bash
   flint render levels/tavern.scene.toml --output tests/baseline/tavern.png
   ```

2. **Test** --- after changes, render again and compare:
   ```bash
   flint render levels/tavern.scene.toml --output tests/current/tavern.png
   # Compare with your preferred tool (ImageMagick, pixelmatch, etc.)
   ```

3. **Update** --- if the change is intentional, update the baseline:
   ```bash
   cp tests/current/tavern.png tests/baseline/tavern.png
   ```

Keep baselines on the default flags (no `--msaa`, no `post.fxaa`, no `--grain-time`) so a lever you added for a hero shot never silently changes the gate.

## Rendering Multiple Views

Script multiple renders for different angles:

```bash
#!/bin/bash
SCENE="levels/tavern.scene.toml"

for angle in 0 90 180 270; do
    flint render "$SCENE" \
        --output "screenshots/view_${angle}.png" \
        --yaw $angle --pitch 25 --distance 25 \
        --width 1920 --height 1080
done
```

## Rendering Pipeline Details

Headless rendering uses the same wgpu PBR pipeline as the interactive viewer:

- **Cook-Torrance BRDF** with roughness/metallic workflow and the `[environment]` shading levers
- **Cascaded shadow mapping** for directional light shadows, with PCSS when the light has an `angular_size`
- **glTF mesh rendering** with full material support
- **Skinned mesh rendering** at bind pose (no animation is evaluated headlessly)
- **The full post-processing chain**, including Kuwahara, contour and FXAA when enabled

The only difference from interactive rendering is that the output goes to a texture-to-buffer copy instead of a swapchain surface.

## Further Reading

- [Rendering](../concepts/rendering.md) --- the PBR rendering pipeline
- [Post-Processing](../concepts/post-processing.md) --- what every flag above controls
- [Lighting](../concepts/lighting.md) --- the light component and shading levers
- [AI Agent Workflow](ai-agent-workflow.md) --- using headless renders for agent verification
- [CLI Reference](../cli-reference/overview.md) --- full command options
