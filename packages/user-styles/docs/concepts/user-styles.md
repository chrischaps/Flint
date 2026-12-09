# User-Authored Styles

> **Package:** `user-styles`: standard, so every game has it unless its `flint.toml` writes `user-styles = false` under `[packages]` ([Packages](packages.md)), as the 2d template does. Without it neither launcher links the `flint-user-styles` crate and no style file loads: a scene draws without its `.shader.toml` styles, `flint check` names the package wherever a scene names one of them, the player says once which files went unloaded, and `flint style new`, `check` and `prelude` name the package. `flint style list` is the kernel's.

The kernel draws a user style as it draws any other: the style frame reads no style file. The package registers a *style source* on the Package API (`Registry::style_source`), and every host asks its scene's style registry, which asks the source ([ADR 0143](https://github.com/chrischaps/Flint/blob/main/docs/adr/0143-the-style-frame-stays-the-kernels-and-the-styles-leave.md), As built (#1929)).

*Experimental, format version 1 ([ADR 0112](https://github.com/chrischaps/Flint/blob/main/docs/adr/0112-user-authored-styles.md); #274, #275). `flint render`, `flint edit`, `flint-player`, `flint bundle` and the web player all load them.*

A game can write a style without touching the engine: a `styles/<name>.shader.toml` and one WGSL function beside it. Flint finds them by [the one asset search](assets.md#where-the-engine-looks-for-a-file) (kind `styles`): every `*.shader.toml` in the `styles/` beside the scene, in each directory above it up to the project root, and in the mounted engine. So a game with `levels/` and `styles/` side by side needs nothing else, and neither does a scene three folders down. Of two styles of one name the nearest to the scene wins, whichever scene loaded first: when a later scene's nearest is another file, it takes the name over in place. A style's WGSL and images are read from beside its `.shader.toml`, wherever that was found. Start one with `flint style new` (#416), from the game's folder:

```bash
flint style new dusk                         # styles/dusk.shader.toml + styles/dusk.wgsl
flint style new dusk --stage hdr --inputs depth,mask --dir styles
flint style check styles/dusk.shader.toml    # no GPU; exit 1 on an error
flint style check styles                     # every *.shader.toml in a folder
flint style prelude styles/dusk.shader.toml  # the generated code the WGSL is compiled inside
flint style prelude styles/dusk.shader.toml --composed   # ...with the WGSL and entry points
flint style list levels/a.scene.toml         # the same list as flint render --list-styles
flint render levels/a.scene.toml --style dusk:amount=1
```

`new` writes a commented passthrough: its header lists every field of `p` and `flint`, and every helper the chosen stage and inputs give (and which inputs would give more), with commented-out calls to the input helpers and one example parameter, `amount`, that does nothing at its default (so the new style renders byte-identical to no style until you change it). It refuses a built-in's name, a name that isn't lowercase letters, digits and `_`, and files that are already there (`--force` overwrites them), and it checks what it wrote. `check` runs the same naga check the hosts run on load, prints `file:line:col` errors with the line quoted (and the hint for a helper of an undeclared input) and the loop and texture-read warnings, and exits 1 if any style failed: the fast loop for an agent, or for CI. Paths print with `/` on every platform (`styles/dusk.wgsl:38:15`, never `styles\dusk.wgsl`). With the global `--json` it prints one document instead (#567): `valid`, `failed`, and a `styles` entry for each file with `file`, `ok`, `loops`, `bounded_loops` and `texture_reads` (`null` when it doesn't compile), `warnings`, and `errors`, each error in parts (`file`, `line`, `col`, `message`, the quoted `source` line and `hints`), plus `error`, the whole text a host shows:

```bash
flint style check styles --json
```

For a longer worked example, [`flint-examples/styles/template.shader.toml`](https://github.com/chrischaps/flint-examples/blob/main/styles/template.shader.toml) and `template.wgsl` are a split tone.

```toml
# styles/greyscale.shader.toml
version = 1
name = "greyscale"         # the file stem; lowercase, digits and _
stage = "display"          # or "hdr"
shader = "greyscale.wgsl"
inputs = []                # any of "depth", "mask", "edges"; colour is always there
# feeds_bloom = true       # hdr only: bloom reads this style's result (#300)

[params.amount]
default = 1.0
min = 0.0
max = 1.0
label = "Amount"           # optional, with help = "..." and integer = true
```

```wgsl
// styles/greyscale.wgsl
fn style(p: StylePixel) -> vec4<f32> {
    let grey = vec3<f32>(flint_luma(p.color.rgb));
    return vec4<f32>(mix(p.color.rgb, grey, params.amount), 1.0);
}
```

It is then a style like the built-ins: `[post_process.styles.greyscale]` turns it on, `--style greyscale:amount=0.5` and `--sweep greyscale.amount=0,0.5,1` reach it, and the F4 menu draws its sliders (`<base>_r/_g/_b` params become one colour picker, named and explained by the `_r` param's `label` and `help`, as a built-in colour is).

Flint writes everything around the function: the bindings, a `params` struct with one `f32` per parameter, and the entry points. `p.uv` is 0..1 from the top left, `p.pos` the pixel, `p.color` the input there. At the display stage colours in and out are display values on any target, so a style never decodes sRGB itself. At the hdr stage they are linear HDR.

| | |
|---|---|
| `flint.resolution`, `flint.texel`, `flint.time`, `flint.frame`, `flint.pixels_per_point` | the frame |
| `flint.near`, `flint.far`, `flint.camera_pos`, `flint.inv_view_proj` | the camera |
| `flint_sample(uv)` | the input anywhere, in the same space as `p.color` |
| `flint_luma(c)`, `flint_to_display(c)`, `flint_to_linear(c)` | small helpers, `stylize/prelude_core.wgsl`, the same text the built-in styles include (#743) |
| `flint_hash(v)`, `flint_hash1(x, y, seed)`, `flint_hash3(x, y, seed)`, `flint_vnoise(p, seed)` | `stylize/noise.wgsl`, the hash and value noise pencil, contour, Kuwahara, watercolor and ASCII's dissolve boil and grain with (#1256): a stable 0..1 for any `vec2` (by its bits, so every distinct value gets its own), for an integer lattice point under a seed (and three of them), and smooth value noise in 0..1. All integer PCG, so they read the same on every GPU and far from the origin |
| `flint_unproject(inv_view_proj, uv, depth)`, `flint_unproject_h(..)`, `flint_safe_w(w)` | depth to world, as the built-ins do it: the world point, the homogeneous one, and a w held off 0 at the far plane |
| `flint_depth(uv)`, `flint_view_depth(uv)`, `flint_world_pos(uv)` | with `inputs = ["depth"]`: raw depth, metres from the eye, the world position |
| `flint_mask_id(uv)`, `flint_style_blend(uv)` | with `inputs = ["mask"]`: the [style mask](stylize-passes.md#the-entity-style-mask) id, and 0..1 for entities whose `style_mask` or `<name>_style` names this style (their `blend`), 0 elsewhere and on an opt-out. A shader that never calls `flint_style_blend` is [cross-faded](stylize-passes.md#blend-for-free) by the framework; one that calls it draws the blend itself and isn't (decided when the `.shader.toml` is read, so adding or removing the call takes effect at the next load or `.shader.toml` edit). With them `flint_mask_load(texel)` (the id and the blend 0..65535, clamped), `flint_mask_texel(uv)`, `flint_mask_blend(m)` and `flint_slot(id)`: `stylize/mask_read.wgsl` and `mask_slot.wgsl`, the readers the built-in styles use (#1256) |
| `flint_params_at(uv)` | with `inputs = ["mask"]`: the settings of the entity at `uv`, for reading a neighbour's (`params` is already this pixel's) |
| `flint_edges(uv)`, `flint_edge(uv)` | with `inputs = ["edges"]`: the [shared edges](stylize-passes.md#shared-edges) (silhouette, crease, direction), and the stronger of the two strengths; 1 is an edge |

**Per entity (#414).** A style with `"mask"` in its `inputs` is per-entity, like ASCII, pencil and watercolor. A `style_mask { style = "<name>" }` on an entity switches it on with no `[post_process.styles.<name>]` table, and the style gets a component of its own, `<name>_style`, whose fields are its parameters (plus `enabled` and `blend`, as on `ascii_style`). Each distinct set of settings is a variant with its own mask id, and the framework uploads a row of `Params` for each, so in the WGSL `params` holds the settings of the entity the pixel shows, each field falling back on the scene's table, then the default. A pixel that no entity of the style covers reads the scene's row. `enabled = false` opts an entity out: its pixels read `flint_style_blend` as 0. Scripts reach the component the way they reach ASCII's: `set_entity_style(id, "hologram")`, `set_style_param(id, "glow", 1.5)`, `tween_style_param`. The component needs no schema file in your game: its schema is made from the `.shader.toml` (see [Using a style](stylize-passes.md#using-a-style)), and a host loading the scene leaves `<name>_style` to the style it finds in `styles/` (#1320). A `<name>_style` on an entity for a style without `"mask"` in its `inputs` does nothing, and `flint check` and a drawing host warn about it (`bad-style-setting`), naming the fix.

```toml
[entities.ybot.style_mask]        # on, with the scene's settings (or the defaults)
style = "hologram"

[entities.barrel.hologram_style]  # on, with its own
glow = 2.0
lines = 6.0
blend = 0.6
```

**Reach (#538).** A per-entity style that gives back `p.color` everywhere but near its entities can say so, and then costs only what its entities cover. `reach = <points>` at the top of the `.shader.toml` (0 to 512, `inputs = ["mask"]` only) promises that further than that from every one of its entities, `style` returns `p.color` unchanged. The framework then draws the style's last pass only inside its entities' screen bounds grown by the reach (the same rect [pencil and ASCII scissor to](stylize-passes.md#drawn-only-where-the-entities-are)), and around it the style's own passthrough: the same prelude and entry point around `return p.color`, so those pixels are the ones the style would have returned. The hologram draws only on its entities' own pixels (its rim is inside them), so it says `reach = 0`; a style that draws a glow 4 points out around its props, or reads the mask 4 points away, says `reach = 4`. Passes that write a target still run over the whole frame, since nothing says how far a later pass reads them. The promise is the author's to keep: a pixel the shader changes past its reach is cut back to the input. `FLINT_STYLE_SCISSOR=0` draws the whole pass, for checking that the two frames match.

Every variant gets a row of the settings table and every mask id a slot: `flint_params.rows` is a storage array as long as the frame needs, and `flint_params_at(uv)` reads a neighbour's (before #740 a frame held 15 variants and ids up to 255). The component has no schema file, so the scene loader neither fills in defaults nor checks its fields' types. A style that doesn't read the mask can't tell entities apart, so it stays whole-frame: only its table switches it on, and a `style_mask` naming it does nothing. The same holds for the built-ins without a component (`invert`, `mask_view`, `edges_view`, `palette`).

| ![two holograms, one frame](../images/user-style-hologram-per-entity.png) |
|---|
| [`flint-examples/user_styles.scene.toml`](https://github.com/chrischaps/flint-examples/blob/main/user_styles.scene.toml) with no hologram table. The YBot's `style_mask` takes the defaults (`glow = 0.8`, 3-point lines). The barrel's `hologram_style` sets a brighter rim and wider lines at `blend = 0.6` |

**When it goes wrong.** Flint checks the composed shader with naga before the GPU sees it. An error names your file, line and column, quotes the line, and gives a hint if you called a depth or mask helper without declaring the input. A style that doesn't compile still loads and draws its input unchanged, so the scene keeps its other styles.

**Loops are guarded.** Natively, every loop in your code gets a counter: one run of a loop turns at most `LOOP_LIMIT` = 4096 times, then breaks out. A loop that ends by itself within that (a blur, a kernel, a march of a few hundred steps) draws exactly as written. A loop that never ends draws whatever its pixel had reached after 4096 turns, a wrong colour you can see and fix, instead of hanging the GPU until the driver resets it. Each loop counts on its own and starts again each time it is entered, so nested loops multiply (a 64x64 kernel is fine). A loop Flint can prove ends within the limit is left exactly as you wrote it (#424): a `for` whose counter starts at a constant, is compared with a constant and is stepped by a constant, with nothing else writing it, as in `for (var i = 0; i < 3; i++)` over octaves or `for (var x = -4; x <= 4; x++)` over kernel taps. A bound read from a parameter or a texture is guarded. Flint compiles naga's rewrite of your module when it guards a loop, but errors still name the lines of your file. The web player has no naga to guard with, so `flint bundle` packs the guarded module beside your style (`styles/<name>.guarded.wgsl`, one a pass for a style of several) and the browser compiles that instead (#550). A style with no loop to guard packs nothing extra. The module records the text it was made from, and a module made from another version of your WGSL or the engine is not used: the loop then runs as written, so pack the bundle again after an edit.

**Hot reload.** Natively, both files reload while the player or viewer runs, a few times a second:

- Save the `.wgsl` and the next frames draw it. If the edit doesn't compile, the last good build keeps drawing. Nothing else is rebuilt: under `flint edit --watch`, which reloads the whole scene for most files under its folder, a style's `.wgsl` and `.shader.toml` are left to the style (#429), so the world, the selection and any unsaved entity edits stay as they were.
- Save the `.shader.toml` and the style is replaced where it stands in the chain, with its new parameters, label, stage, inputs or shader. The scene's `[post_process.styles.<name>]` is read again against them (other F4 edits stay). A description that no longer reads keeps the old style and reports.
- A new `*.shader.toml` dropped into any `styles/` folder the scene searches is picked up too. One dropped nearer the scene than the style of its name takes over from it, and gives the name back when it is deleted.

**Headless, with `flint render --watch`** (#432). Leave a render running and it writes the same `--output` (or `--sweep` sheet) again after every save, in one process:

```bash
flint render levels/garden.scene.toml -o print.png --watch
flint render levels/garden.scene.toml -o sheet.png --sweep cyanotype.exposure=0.8,1.3,2.2 --watch
```

A save of a style's `.wgsl` is drawn again on the GPU, scene and renderer that drew the last frame, so only the style's own pass is built again. On the Sun Prints garden at 960x540 (debug build, RTX 4070) the PNG was rewritten 0.14 to 0.19 s after the save, where a fresh `flint render` took 1.2 to 1.6 s. The image is the one a fresh render of the same files writes, byte for byte. Any other save loads the scene again on the same GPU (0.75 s there): the scene, a model, a schema, the `--look` file, or a `.shader.toml` whose description changed, since the scene's table for the style must be read against its new parameters. A render with clocks (`--time`, `--scripts`, a `--frames` sequence) always loads again. Each render prints one line, then each style's error as it stands:

```text
watch: render 2 in 0.04 s (same renderer; styles/cyanotype.wgsl changed)
watch: render 3 in 0.06 s (same renderer; styles/cyanotype.wgsl changed)
  style 'cyanotype': styles/cyanotype.wgsl:39:5: expected ';', found 'let'
```

A broken shader keeps its last good build in the PNG, as in the player. The files the render writes (`-o` and the files named after it, `--report`, `--ascii-text`) aren't changes, so an output inside the scene's folder doesn't loop.

Until a broken style compiles, a card in the bottom-left corner of the player and the viewer shows its error with the line it points at, and the style's F4 header is tagged `error` (hover it for the message; the `user` tag beside it names both files). `flint render` prints the same message and renders the passthrough. The goldens hold both of those to account (#417): `user-style-broken` renders a bench with a fixture style that fails (`crates/flint-cli/tests/golden/fixtures/styles/broken.*`), requires the frame to equal the same bench rendered without the style, and requires the error to name `broken.wgsl:9:9`. Next to it, `user-styles`, `user-style-risograph` and `user-style-contour-map` pin the three demo styles over [`flint-examples/user_styles.scene.toml`](https://github.com/chrischaps/flint-examples/blob/main/user_styles.scene.toml).

| ![a cyanotype from a game folder, drawn by flint-player](../images/user-style-cyanotype.png) | ![the same style mid-edit: a typo, the card, the last good build](../images/user-style-error-card.png) |
|---|---|
| A game outside the engine (`levels/`, `styles/cyanotype.*`) in `flint-player`, after its `.wgsl` was edited live | The next save had a typo (`params.exposre`): the card names `cyanotype.wgsl:7:57` and quotes the line while the last good build keeps drawing |

**A description that never loads** is on the card too (#425). A new `.shader.toml` with a TOML typo, a `name` that isn't the file's, a stage or input Flint doesn't know, or a default outside its range registers nothing, so the scene's `[post_process.styles.<name>]` for it is warned of as an unknown style and nothing of it draws. The card says the style "doesn't load", names the file and the mistake, and stays until the file loads (save it fixed and the next poll, a few times a second, picks it up) or is deleted. `flint render` prints the same line as a warning.

![flint-player over flint-examples/user_styles.scene.toml a moment after a new styles/wash.shader.toml was saved with stage = "hrd": the card reads style 'wash' doesn't load and names the file and the stage](../images/user-style-load-error.png)

**On the web.** `flint bundle` packs `styles/` with the rest of the game. It loads every user style each scene sees from the packed files, the way the browser will, and refuses the bundle if a description doesn't read, its shader isn't packed or the shader doesn't compile. In the browser the style is checked by the browser's own compiler, and nothing reloads. The compiler answers a frame or two after the style is built: until then the style draws its input, and if the compiler refused it, the same card shows its error with the line in your file, and the console logs it (#415). The browser is stricter than naga in one place: it refuses a derivative (`dpdx`, `dpdy`, `fwidth`, and `textureSample`, which takes its own) where the pixels of a 2x2 quad may not all arrive together: under an `if` or `switch` on a value that can differ from pixel to pixel, in a loop whose turns can, or after a `return` only some pixels take. A branch on a parameter counts, since `params` is a per-pixel `var<private>` in the prelude; one on `flint.*` (a uniform) or a constant doesn't. `flint style check`, `flint render`, `flint check` and `flint bundle` warn about each at its line and column (#573) and still pack the style, since it draws natively. Take the derivative before the branch and use the result inside it, or, when a quad's pixels always agree, put `@diagnostic(off, derivative_uniformity)` on the function that takes it. (`flint_sample` reads at mip 0, so it is fine anywhere.)

![the web player at ?game=frost: the card names frost.wgsl:12:42, 'fwidth' must only be called from uniform control flow](../images/user-style-web-error.png)

| ![hologram](../images/user-style-hologram.png) `hologram`: `inputs = ["mask"]`; the YBot and the barrel carry `style_mask { style = "hologram" }`, the barrel at `blend = 0.6` (rendered before #414, with the table the scene then needed; [per entity](#user-authored-styles) shows it now) | ![contour map](../images/user-style-contour-map.png) `--style contour_map` (named `contour` until #599 gave the name to the built-in ink): `inputs = ["depth"]`; height lines from `flint_world_pos`, range rings round the eye |
|---|---|
| ![risograph](../images/user-style-risograph.png) `--style risograph` (a crop at 1:1): two dot screens out of register, colour only | Each is one `.shader.toml` and under 50 lines of WGSL in [`flint-examples/styles/`](https://github.com/chrischaps/flint-examples/tree/main/styles); none needed a rebuild of the engine |

## Images and options

*#413.* A style can read images of its own (a LUT, a paper, a brush or glyph sheet) and take string options. Both are declared in the `.shader.toml`:

```toml
# A fixed image, a file beside the .shader.toml (subfolders allowed, no ..)
[images.brush]
file = "brushes/dry.png"
srgb = false               # true: decode sRGB to linear as it's read (a colour picture for an hdr style)

# A choice: params.finish is a u32 index into the choices, and each choice
# that is a word gets a constant, FLINT_FINISH_MATTE = 0u, FLINT_FINISH_GLOSS = 1u
[options.finish]
default = "matte"
choices = ["matte", "gloss"]
label = "Finish"           # optional, with help

# An image the scene picks by file name: read as flint_image_paper(uv), and
# its index in params.paper. Without choices it offers every image in its
# default's folder (papers/ here), listed again while the game runs.
[options.paper]
kind = "image"
default = "papers/cotton.png"
mips = true                # a mip chain, for a paper tiled smaller than its texels (#558)
```

The scene picks with strings, as for any built-in's options: `[post_process.styles.darkroom] paper = "papers/washi.png"`, `--style darkroom:finish=gloss`, `--sweep darkroom.grade=luts/neutral.png,luts/bleach.png`. F4 draws each option as a combo box of its choices. A value outside them is warned when the scene loads, naming the choices and the default it draws as (#318), and `--style` refuses it.

Each image `<name>` gets four helpers. They read through the input's sampler, so images add no sampler to the bind group (DX12's sampler heap; `crates/flint-render/CLAUDE.md`, "Frame and GPU rules"):

| | |
|---|---|
| `flint_image_<name>(uv)` | bilinear, 0..1 across the image, clamped at its edges |
| `flint_image_tiled_<name>(uv)` | bilinear and repeating: uv 1.25 is 0.25, with no seam |
| `flint_image_size_<name>()` | its size in texels, e.g. to tile it at one texel a point: `p.pos / (flint_image_size_paper() * flint.pixels_per_point)` |
| `flint_lut_<name>(rgb)` | the image read as a 3D LUT strip: N slices of N x N side by side (N*N wide, N high), blue choosing the slice left to right, red across a slice and green down it, as Unreal's `RGBTable16x1.png` is laid out. Trilinear |

Images are PNG or JPEG, 8 bits a channel, read through the vfs (so a bundle carries them; `flint bundle` refuses one that names an image it didn't pack). Without `srgb`, the shader gets the values as stored: at the display stage those are display values like `p.color`, and a LUT wants them untouched. A style may bind up to 8 images, image options among them, in group 3. Every file an image may read must exist when the style loads; a missing one is reported, and until it reads the style draws its input unchanged.

**A folder of choices is listed again while the game runs** (#558, natively). An image option with no `choices` offers the images in its default's folder, and the hot-reload poll that watches the `.shader.toml` lists that folder too, without waiting on the disk. When another set of images is there (a PNG dropped into `luts/`, one deleted), the style is installed again with the new choices: F4's combo offers it, `--style` and a scene's table take it, and the settings the game has are kept, since no parameter changed. A scene that names a file before it exists is warned and draws the default, then draws the file once it lands. Saving an image that is already a choice was always picked up, by the image's own poll. On the web a bundle never changes, so nothing is listed again.

**Mips** (#558). An image read smaller than its texels aliases: a paper tiled at `paper_scale = 0.25` puts sixteen texels under each pixel and keeps one of them, so the fibres turn into a hard grit the paper doesn't have. `mips = true`, on an `[images.<name>]` table or an image option, uploads a mip chain (each level a box filter of the one above, in linear light for an `srgb` image), and the helpers read the level the screen asks for:

| | |
|---|---|
| `flint_image_<name>(uv)`, `flint_image_tiled_<name>(uv)` | as above, at the level `flint_image_lod_<name>(uv)` gives, two levels mixed (trilinear) |
| `flint_image_lod_<name>(uv)` | log2 of how many of the image's texels one pixel spans along `uv`, from its screen derivatives; 0 when one or fewer |
| `flint_image_level_<name>(uv, level)`, `flint_image_tiled_level_<name>(uv, level)` | at a level you give (0 is the file; a fraction mixes two) |

`flint_lut_<name>` and `flint_image_size_<name>` still read level 0, the file. Leave `mips` off for a LUT: there a texel is a colour, not a detail, and its neighbours aren't its average. The level comes from derivatives, which WGSL defines only where neighbouring pixels run the same code: `flint_image_lod_<name>` waives the rule for itself, so a helper called inside an `if` still compiles in a browser, but where neighbours take different branches its level is a guess at the branch's edge. Pass a level there. An image without `mips` has exactly the helpers it had before, and draws the same bytes.

On [`flint-examples/user_styles.scene.toml`](https://github.com/chrischaps/flint-examples/blob/main/user_styles.scene.toml) at `--style darkroom:paper_scale=0.25`, against a 4x supersample (the paper at one texel a pixel, box-filtered down), the sky's luma was off by 2.6, 3.8 and 4.9 levels RMS on cotton, kraft and washi with one mip, and by 1.2, 1.2 and 1.3 with mips. At `paper_scale = 1` the two renders are the same file. `darkroom`'s paper has `mips = true`; its LUTs don't.

A per-entity style (one with `inputs = ["mask"]`) takes options from each entity's `<name>_style` too, a row each. An image is one binding for the whole frame, so an image option always shows the scene's file, and an entity's value changes only its index in `params`.

Natively, images reload like the shader: save a PNG and the next poll (a few times a second) reads it again. A file that no longer decodes keeps the last good picture drawing and shows its error on the card.

`flint-examples/styles/darkroom.*` uses all three: a LUT grade and a paper as image options (`luts/`, `papers/`, made by `tools/darkroom_images.py`), and a matte or gloss finish.

| ![darkroom on the user styles scene: warm print grade on cotton paper, with a white border](../images/user-style-darkroom.png) | ![four LUTs: neutral, warm print, bleach bypass, cyanotype](../images/user-style-darkroom-grades.png) |
|---|---|
| `--style darkroom`: the warm print LUT on cotton paper, matte | `--sweep darkroom.grade=...`: the four LUTs in [`flint-examples/styles/luts/`](https://github.com/chrischaps/flint-examples/tree/main/styles/luts) |

![The three papers across, matte and gloss down, over the neutral LUT](../images/user-style-darkroom-papers.png)

`--style darkroom:grade=luts/neutral.png --sweep darkroom.paper=papers/cotton.png,papers/kraft.png,papers/washi.png --sweep darkroom.finish=matte,gloss`: an image option and a choice option as the two axes of one sheet.

## Passes and targets of its own

*#412.* Four of the six built-ins need more than one pass: a blur is two (across, then down), a wash is painted and then read, ASCII keeps last frame's cells. A user style does this with `[[passes]]` in place of the top-level `shader`. Each pass is a WGSL `fn style` of its own, run in the order listed. Every pass but the last writes a **target** of the style's own, and the last writes the stage's output:

```toml
# styles/orton.shader.toml (flint-examples/styles/orton.*): a blurred, overexposed copy screened over the frame
version = 1
name = "orton"
stage = "display"

[[passes]]
name = "expose"              # optional: pass1, pass2... by place
shader = "orton_expose.wgsl"
target = "exposed"           # what it writes
format = "rgba16f"           # or "rgba8" (0..1, stored as written) or "r32f" (one float)
scale = 0.5                  # of the stage's size, 0.0625..1 (default 1)

[[passes]]
name = "blur_x"
shader = "orton_blur_x.wgsl"
target = "wide"
scale = 0.5
reads = ["exposed"]          # earlier passes' targets

[[passes]]
name = "blur_y"
shader = "orton_blur_y.wgsl"
target = "soft"
scale = 0.5
reads = ["wide"]

[[passes]]
name = "sandwich"            # the last: no target
shader = "orton.wgsl"
reads = ["soft"]
```

A pass reads what it lists in `reads` with helpers the framework writes for each one:

| | |
|---|---|
| `flint_target_<name>(uv)` | the target at `uv`, filtered (nearest for `r32f`, which most web GPUs can't filter) |
| `flint_target_<name>_load(texel)` | one texel, clamped to the edge |
| `flint_target_<name>_size()` | its size in pixels |
| `flint.pass_size`, `flint.pass_index` | the size of what this pass draws (its target, or the output) and its place, 0 first |

A target holds what its pass returns, unchanged: there is no sRGB encode, so a display-stage pass that writes `p.color` into an `rgba16f` target and a later pass that reads it see the same display values. Only the last pass's result is encoded for the output. `params` are shared by every pass, and `inputs` (depth, mask, edges) reach every pass.

**History.** `history = true` on a pass's target keeps it from frame to frame. The framework keeps two textures and swaps them each frame, so a pass at or before the writer that reads the target gets **last frame's**, and passes after the writer get this frame's. A target can therefore read itself:

```toml
[[passes]]
name = "trail"
shader = "trail.wgsl"
target = "trail"
history = true
reads = ["trail"]            # last frame's trail
```

Last frame's is kept only if it is this picture's past, the rule ASCII's cells follow (#277). On a first frame, a frame after [`reset_style_history`](stylize-passes.md#temporal-stability) (a camera cut or a new scene), after a resize, or when the style was off the frame before, the history texture is cleared to transparent black and `flint.history` is 0. Otherwise it is 1. Fade with `mix(now, past, keep * flint.history)` and a cut starts clean.

**What is checked when the description loads** (each error names the passes):

- A read of a target before the pass that writes it: `pass "a" reads target "tb" before pass "b" writes it; move "a" after "b" (or add history = true to read last frame's)`.
- A cycle: `a cycle: passes "a" -> "b" -> "a" each read what the next writes`. A pass reading its own target without `history` is one too.
- The shape: a target on every pass but the last and none on the last; one writer a target; known formats; `scale` within 0.0625..1; no pass reading a target nobody writes. A target nobody reads loads, with a warning.
- **The caps.** At most 8 passes and 4 targets, and together the targets may cost no more than four full-size `rgba16f` targets: 32 bytes for each pixel of the stage, a history target counting twice. That is 66 MB at 1920x1080. The orton demo's three half-size targets cost 6 bytes a pixel (12 MB at 1080p).

A shader that doesn't compile is reported as before, with its own file, line and column. A helper of a target the pass doesn't read gets a hint (`add "soft" to reads of pass "blur_y"`). Until every pass has compiled once the style draws its input unchanged, and after that a broken edit keeps that pass's last good build. Each pass's `.wgsl` reloads on its own.

**What it costs.** `flint render --gpu-time` times the style as one row and then lists every texture of the style chain with its size, format and bytes. A user style's targets are named `<style>.<target>`, with `.a`/`.b` for a history pair:

```text
  Hologram       0.012 ms
  Orton glow     0.032 ms
  frame          0.912 ms
Style targets: 7 (16.70 MB)
  orton.exposed          640x360   Rgba16Float        1.76 MB
  orton.soft             640x360   Rgba16Float        1.76 MB
  orton.wide             640x360   Rgba16Float        1.76 MB
  style display in      1280x720   Rgba8UnormSrgb     3.52 MB
  ...
```

That is `flint-examples/user_styles.scene.toml --style orton --gpu-time 240` at 1280x720 on an RTX 4070: the four passes of the Orton glow together cost 0.032 ms.

The player's F2 overlay lists the same textures while the style runs: under its `Style targets` total, a row for each with its name, size and MB, in name order, so a style's own targets and a history pair's `.a`/`.b` sit together (past 16 textures, the rest share one row). F4's `user` tag lists each pass's file and each target when you hover it.

![flint-examples/user_styles.scene.toml under --style orton: the yard's light blooms softly, edges stay crisp](../images/user-style-orton.png)

**Passes, images and per-entity settings together.** A pass that reads targets binds them in group 3 after the style's [images](#images-and-options), so `flint_image_<name>` and `flint_target_<name>` work side by side in any pass. Every pass reads the same `params`, and for a per-entity style (`inputs = ["mask"]`) that is the pixel's own entity's settings in every pass.

**What a user style can't do yet:** compute passes, mip chains of its own targets (its images can have one, [above](#images-and-options)), or targets whose size isn't a fraction of the stage's. The built-ins that need those stay in Rust. The demos in [`flint-examples/styles/`](https://github.com/chrischaps/flint-examples/tree/main/styles) show what user styles reach: `risograph` (two misregistered inks), `contour_map` (survey lines from depth; `contour` before #599), `darkroom` (a LUT and a paper picked by the scene), `neon` (an hdr style that feeds bloom, [`flint-examples/neon_bloom.scene.toml`](https://github.com/chrischaps/flint-examples/blob/main/neon_bloom.scene.toml)), `hologram` (a style mask on chosen props, [`flint-examples/user_styles.scene.toml`](https://github.com/chrischaps/flint-examples/blob/main/user_styles.scene.toml)) and `orton` (four passes through three half-size targets).
