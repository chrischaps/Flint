# ADR 0143: The style frame stays the kernel's: what two families share stays with it, and each built-in style family leaves as a package that registers its styles

Status: proposed, 2026-11-29 (#1910). Epic #1909 (Modularity, Phase 4b).
Every decision under "Decisions" is Chris's; each has its recommendation
written first.
Builds on [ADR 0141](0141-the-render-feature-seam.md) (section 15 and its
decision 15: the style frame is a frame-wide service, not a render
feature, and the styles can leave),
[ADR 0129](0129-the-style-registry-is-a-value.md) (the registry is a value:
built-ins, then game styles, then user styles),
[ADR 0111](0111-stylized-rendering.md) (a style is a descriptor and a pass
over a `StyleFrame`), [ADR 0112](0112-user-authored-styles.md) (user
styles), [ADR 0136](0136-the-package-model.md),
[ADR 0137](0137-the-public-package-api.md) and
[ADR 0138](0138-the-standard-packages.md) (packages, their `Registry` and
the standard tier). It shapes #1911 to #1917.

## Context

ADR 0141 section 15 walked stylize through the render-feature seam and
found two parts. The **style frame** is what every draw has to answer: the
mask, the albedo, the veils, the bounds, `StyleTargets` and the post
chain's two style places. The **styles** are values in a registry. That
section accepted the split but left the line, the packages and their order
to this record.

### What is there (main at `86f1e1564`, counted by file)

`crates/flint-render/src/stylize/` is 38,193 lines in 109 files (31,140 of
them Rust), plus `style_mask.rs` (3,619), `look.rs` (962), `entity_style.rs`
(991), `palette.rs` (812), `look_fade.rs` (570), `post_style.rs` (447),
`render_mode.rs` (248), `tear_mask.wgsl` and `palette.wgsl`. Fifteen styles
are registered (`register_styles!` in `stylize/mod.rs`). By the code only
they read:

| Family | Styles | Lines (Rust + WGSL) | Files | Per-entity component | Golden cases naming it |
|---|---|---:|---:|---|---:|
| ASCII | `ascii` | 8,761 | 22 | `ascii_style` | 31 |
| pencil | `pencil` | 2,748 | 7 | `pencil_style` | 20 |
| watercolor | `watercolor` | 979 | 3 | `watercolor_style` | 5 |
| reality | `matrix`, `blood`, `drunk`, `tron`, `underwater` | 975 (364 of them the shared `reality.rs` pass) | 12 | none | 11 |
| Kuwahara | `kuwahara` | 547 | 4 | none | 4 |
| display bloom | `display_bloom` | 492 | 2 | none | 1 |
| contour | `contour` | 470 | 2 | none | 3 |
| palette | `palette` | 371 | 2 | none | 3 |
| invert | `invert` | 125 | 2 | none | 1 |
| the frame's views | `mask_view`, `edges_view` | 404 | 4 | none | 3 |

The golden counts are the cases, over every list, whose `--style` argument
or per-entity bench switches the style on (a case can count for two). The
17 `look-*` cases are left out; each goes with its look's family. Most are
in `packages/rig/goldens/rig.goldens.toml`, since the props benches' YBot
is skinned (#1811).

The rest of `stylize/` is the frame's: 13,346 lines (the registry,
descriptors, `StyleFrame`, `StyleSet`, settings, specs, the catalog,
component schemas, the kit, hot reload, targets, the variant table, history,
images, glyph text, the blend, fade, ownership and reveal passes, the shared
edges and the WGSL prelude). User styles' runtime, `stylize/custom/`, is
8,975 lines (2,843 of them tests).

### What the families share

| Part | Read by | |
|---|---|---|
| shared edges (`edges.rs`, `edges.wgsl`) | ASCII, pencil, contour, `edges_view` | three families |
| variant table (`variant_table.rs`) | ASCII, pencil, watercolor, user styles | three families and user styles |
| style images (`images.rs`: papers, strokes) | pencil, watercolor, contour | three families |
| palettes (`palette.rs`, `palette.wgsl`, `PaletteCache`) | ASCII, palette | two families; `flint asset where` and the project's `Palettes` kind |
| glyph atlas (`glyph_atlas/`, `GlyphSetCache`) | ASCII, `ui_text` fonts (`BitmapFont`, `SceneRenderer::load_ui_font`) | a family and the sprite package's text |
| history and held targets (`history.rs`, `HeldTargets`) | ASCII, user styles | the capture format's (ADR 0126) |
| prelude, noise, mask and slot readers | every style | the public prelude |
| `tear_mask.wgsl` | the composite, reveal, reality | the core's |
| `reality.rs`, `reality.wgsl` | the five reality styles | one family |
| pencil's `paper_choices`, `image_entry`, `image_stack_entry`, `NO_IMAGE` | pencil, watercolor, contour | three families, through `super::pencil::` |
| ASCII's `palette_choices` | ASCII, palette | two families, through `super::ascii::` |

The last two rows are the only places a family reaches into another
today (every `super::<family>::` path in `stylize/`).

### Where the kernel names a built-in style today

Outside the styles' own files and outside test code, flint-render names one
in these places:

1. `register_styles!` lists all fifteen modules (`stylize/mod.rs`).
2. `look.rs`'s `BUILTIN` compiles in nine looks. Each uses one family:
   `ascii_noir` and `matrix` ASCII; `graphite`, `charcoal`,
   `coloured_pencil`, `blueprint` and `rotoscope` pencil; `watercolor`
   watercolor; `ink_wash` Kuwahara.
3. `render_mode.rs`: the deprecated render-mode shim (#746) writes the five
   reality styles by name (`STYLES`), and the ocean package reads its
   `RenderMode` for its tint.
4. `scene_renderer/post.rs`: `DebugMode::StyleEdges` switches ASCII on
   (`ascii_forced`), since ASCII draws the edges view (#349); its legend,
   `EDGE_VIEW_LEGEND` and `edge_view_thresholds`, is ASCII's, re-exported
   for the CLI's `render` and flint-widgets' render panel.
5. `postprocess.rs`: `boil_amounts` / `set_boil_amounts`, the shading boil's
   two amounts, are Kuwahara's and contour's `boil` params.
6. `scene_renderer/post.rs`: `ensure_kuwahara_resources`, the old name of
   `ensure_style_resources`.
7. `stylize/dev_shader.rs`: `FLINT_STYLE_SHADER_DIR` is checked by looking
   for `invert.wgsl` in it.
8. `packages/engine/package.toml` lists `ascii_style`, `pencil_style` and
   `watercolor_style` as the kernel's components.

Outside the renderer, flint-scene's `LEGACY_STYLE_KEYS` folds the flat
`kuwahara_*` and `contour_*` keys into their tables (#298, #599), and
`PostProcessDef::boil` reads the same two. The other kernel crates that name
a style by name are listed under "Outside the renderer" below.

The frame's own unit tests use ASCII, Kuwahara and invert as their example
styles (`entity_style.rs`, `post_style.rs`, `spec.rs`, `catalog.rs`,
`history.rs` and more), and `tests/stylize.rs` is 5,561 lines of GPU tests,
104 functions, most of them about one style.

### What the package checks will say

`scripts/package-names-check.py` will hold the move, unasked, once a
package exists:

- **Rule 4** (#1746) fails flint-render on a package's name as a word of any
  name outside test code. Simulated over flint-render without the styles'
  own files: `palette` hits the kernel's palette module (`PaletteCache`,
  `PALETTE_WGSL`, `palette.wgsl`'s `palette_ink`) and `frame_replay.rs`'s
  `PaletteEntry`; `invert` hits the glyph atlas's `invert` (a grid image's
  inverted coverage, `glyph_atlas/mod.rs` and `set.rs`) and reveal's
  `invert`; `ascii` hits Rust's own `to_ascii_lowercase`,
  `eq_ignore_ascii_case`, `is_ascii_alphanumeric` and their kin in 13
  files (four of them in `custom/`) and the glyph atlas's
  `printable_ascii`; `styles` hits almost every file.
  `pencil`, `watercolor`, `kuwahara`, `contour`, `reality` and
  `display-bloom` hit nothing that stays.
- **The string rule** (#1591) fails every kernel crate on a string literal
  that is a package's name outside test code. So once the `kuwahara`
  package exists, flint-scene's `LEGACY_STYLE_KEYS` and `boil_amounts`'
  `"kuwahara"` fail, and the same for each family's name wherever a kernel
  crate writes it.

Both are the gate #1917 wants, arriving a family at a time.

### Outside the renderer

Searched across every crate and package outside flint-render (code, not
comments or help text):

- **ASCII**, the most named:
  - The CLI reads its glyph grid by name. `renderer.style_text(&device,
    "ascii")` backs `--ascii-text`, flip counts (`frame_seq.rs`) and the text
    goldens (`render_still.rs`, `render_sequence.rs`, `render_stages.rs`,
    `render_goldens.rs`). `look_measure.rs`'s `AsciiMeasures` reads its
    `font` and `ramp` options.
  - `render_still.rs` and flint-widgets' render panel draw the edges view's
    legend from `EDGE_VIEW_LEGEND`.
  - `render_retired.rs` maps the retired `--ascii-*` flags to `--style
    ascii:..`.
- **Kuwahara and contour**, through the shading boil:
  - flint-scene keeps the 14 flat keys as `PostProcessDef` fields, and
    `set_boil` matches on the two names. `schemas/scene/post_process.toml`
    declares the same keys.
  - Two other packages name the pair. Living's tuning
    (`player/tuning.rs`, `panel/knobs.rs`) checks `is_enabled("kuwahara")`
    and `is_enabled("contour")`. Procgen's `scene_tables` has `Boil {
    kuwahara, contour }` and writes `kuwahara_boil` / `contour_boil`.
- **The reality styles**, through the render-mode shim:
  - The CLI's deprecated `--render-mode` (`render_post.rs`).
  - The player's `RenderModeShim` behind Rhai's `set_render_mode` and
    `set_render_mode_params` (`state.rs`, `headless_game.rs`).
  - The ocean package's `OceanTint::of_render_mode`.
- **Pencil, watercolor, invert, display bloom, palette**: only in help
  text and doc examples.
- **Components**: `schemas/components/ascii_style.toml`,
  `pencil_style.toml` and `watercolor_style.toml` are in the engine's
  schema layer, and the engine manifest claims them. Tests in flint-scene,
  flint-schema, flint-cli (16 files) and flint-player (4 files) load them or
  name a style.
- **Generic use** (the registry, descriptors, settings, looks, naming no
  style): about 390 references in eleven crates, most in flint-player (127)
  and flint-cli (125). These stay as they are.

## Decision

### 1. Where the line falls: a part stays with the frame when the core or two packages read it

The rule is the one ADR 0141 used for features and the kernel's own test
(a primitive moves down only when a second client from another package
needs it): **a part stays with the style frame when the core's passes read
it, or when two families (or a family and another package) read it. A part
one family alone reads goes with that family.**

What that keeps with the frame:

- **The frame proper**: `StyleTargets`, the style mask and its veil, the
  albedo, the bounds, `StyleSet` and the stage chains, the blend, tear,
  fade, reveal and ownership passes, `StyleFrame`, the kit and hot reload.
- **The registry and its language**: `StyleRegistry`, `StyleDescriptor`,
  `StyleParam` / `StyleOption` / `StyleColor`, `StyleSettings`, specs,
  the catalog, `component_schema`, `entity_style.rs` and `post_style.rs`
  (generic over the registry already: they name a style only in tests).
- **What two families share**: the shared edges, the variant table, style
  images, palettes, the glyph atlas, history and held targets, the WGSL
  prelude (`prelude_core.wgsl`, `noise.wgsl`, `mask_read.wgsl`,
  `mask_slot.wgsl`, `style_image*.wgsl`, `blit.wgsl`, `blend_tear.wgsl`)
  and `tear_mask.wgsl` (the composite's too; #1912 puts it in the public
  prelude).
- **Looks as a mechanism**: `look.rs`'s reading, resolving and listing,
  `look_fade.rs`, commits. The nine built-in looks are not the mechanism:
  each goes with its family (decision 4).
- **The frame's own views**: `mask_view` and `edges_view` draw the mask and
  the shared edges, which are the frame's, and stay with it.

What leaves with a family: its descriptor module, its WGSL, its pass state,
its per-entity component (decision 3), its looks, its golden cases and its
GPU tests. `reality.rs` and `reality.wgsl` leave with the reality family,
which is all that reads them.

**Before any family that uses them leaves**, the two reaches between
families end: pencil's four shared helpers (`paper_choices`, `image_entry`,
`image_stack_entry`, `NO_IMAGE`) move into the frame's `images` module,
since three families read them, and ASCII's `palette_choices` moves into
the frame's palettes, since two do. The palette style's test that it and
ASCII compile one matcher (`ascii_and_palette_compile_one_matcher`) becomes
the frame's: each package's shader holds `PALETTE_WGSL` once.

### 2. One package per family: nine, in the standard tier

A family is a set of styles that share code no other style reads. There are
nine (the table above): ASCII, pencil, watercolor, reality, Kuwahara,
display bloom, contour, palette and invert. **Each is a package of its own**,
in `packages/<name>/` with its crate (`flint-<name>`), manifest, shaders,
goldens and book page.

Why per family, not one `styles` package: the phase is for a game that
pulls the subset it draws (Chris, 2026-11-27: the corpus, not the bytes). A
pixel-art game wants palette and not ASCII's 8,761 lines; a game built on
the reality looks wants that family and not pencil's. With one package, leaving out ASCII means leaving
out every style. Nothing in a family reads another family once decision 1's
helpers have moved, so the packages need no `[requires]` between them.

Why not finer: the five reality styles share one pass and one WGSL file
(`reality::create`, `RealityUniforms`), and the deprecated render mode maps
onto all five. Splitting them would put that pass in the kernel for one
family.

**The tier is standard** (on unless a game writes `<name> = false`), so
every scene in the repo and in the three games draws as it does today,
which is what the epic's all-on byte-identical goldens hold. The 2d
template writes `= false` for each (#1897's template test holds the text).

**Names.** A package is named for its family where names-check rule 4
lets it be, so `pencil`, `watercolor`, `kuwahara`, `contour`, `reality`
and `display-bloom`. Three need a choice:

- **ASCII as `ascii`**: Rust's own method names (`to_ascii_lowercase`,
  `eq_ignore_ascii_case`, `is_ascii_alphanumeric`, `make_ascii_*`) are not
  the renderer naming a package. Rule 4 learns them as Rust's words, one
  list for every file, and the glyph atlas's `printable_ascii` (the
  character range a TTF atlas takes, not the style) is excused by file with
  that reason.
- **Palette as `palette-style`**: the kernel keeps palettes (decision 1),
  and a package called `palette` would make the kernel's whole palette
  module read as the package. The style keeps its name, `palette`, so
  `[post_process.styles.palette]` and `--style palette:..` don't change;
  only `[packages]` says `palette-style`.
- **Invert as `invert`**: two kernel words are the same word and not the
  style (the glyph atlas's inverted grid, reveal's inverted mask). Each is
  excused by file with that reason in `RENDERER_WORDS`, as #1746's excuses
  are.

### 3. A per-entity style's component goes with its style

`ascii_style`, `pencil_style` and `watercolor_style` are each one
descriptor's `component`. **Each leaves the engine manifest's `[provides]
components` for its family's manifest, and its schema file
(`schemas/components/<style>_style.toml`) goes to the package's
`schemas/components/`**, as the sprite and grass packages keep theirs. The
run-time schema (`component_schema`, #556) is made from the descriptor
either way, and `style_mask::tests::built_in_style_schemas_carry_their_params_ranges`
moves with each file, holding the package's schema to its descriptor. The
package's `[without] does` line tells a scene that uses the component what
it lost, as the sprite package's does.

`style_mask` stays the kernel's: it is the frame's own component (the mask
names a style through the registry, by string). `entity_style.rs` stays:
`set_entity_style`, `set_style_param`, `clear_entity_style` and
`per_entity_styles` are generic over the registry and name no style outside
their tests. A scene's `style_mask { style = "pencil" }` in a game without
pencil is a style the registry doesn't have, which `flint check` already
names; #1915 makes it say which package has it.

### 4. What the kernel says of a style becomes the descriptor's answer

Each place the kernel names a style today (the list in Context) is turned
into something the style answers, as ADR 0141 turned a pass's question
about a kind into a `KindAnswers` field. No list of styles stays anywhere in
the kernel.

| Today | After |
|---|---|
| `register_styles!` names the fifteen | it names the two frame views; each family's package registers its own (decision 5) |
| a style's chain place is its registration index | each style that leaves carries its index today as `default_order(<n>)` (Kuwahara 0, watercolor 1, ASCII 2, pencil 3, palette 4, display bloom 5, invert 6, contour 9, reality `reality::ORDER`), and a game or user style's index counts on from 15 whatever packages are in, so a scene's `order` means what it does today |
| `look.rs`'s nine built-in looks | each look's file moves to its family's package, which registers it as a built-in look; the kernel compiles in none |
| `DebugMode::StyleEdges` forces ASCII on; its legend is ASCII's | a descriptor answers which debug view it draws, with its legend (`debug_view`); the kernel switches on the style that answers it, and with none the view is unavailable and says so |
| `boil_amounts` reads Kuwahara's and contour's `boil` | a param marked as part of the shading boil (`StyleParam::shading_boil()`); the kernel reads and writes every marked param through the registry, and living's tuning and procgen's `[wooze]` commit go through that instead of naming the two (otherwise each would name another package's style without requiring it) |
| the CLI reads ASCII's glyph grid by name (`style_text(.., "ascii")`), and look measures read its `font` and `ramp` | a descriptor answers that it keeps a text grid (`GlyphText`, already the frame's `stylize::text`); `--ascii-text`, the flip counts, the text goldens and the look measures ask the registry for the drawn style that keeps one. The flags keep their names |
| flint-scene's `LEGACY_STYLE_KEYS`, `PostProcessDef::boil` / `set_boil` and the 14 keys in `schemas/scene/post_process.toml` | a descriptor's `legacy_keys` (the flat key and its param); the fold runs where a scene's `[post_process]` is read against its registry (`SceneBinding`), and the keys' schema entries go to the package, claimed as fields of the kernel's table (`[provides] fields = ["post_process.kuwahara_*"]`, the form #1896 gave `terrain.grass.*`), so flint-scene names no style and a scene with the old keys in a game without the package hears which package they were |
| the CLI's retired `--ascii-*`, `--kuwahara-*` and `--contour*` flags (`render_retired.rs`) | left as they are: a retired flag is a message naming its replacement, and the names sit inside longer strings, which the string rule doesn't read |
| the render-mode shim's `STYLES` and style writes | the shim's style half is the reality package's; `RenderMode` itself (mode, mix, params) stays plain kernel data, which the ocean reads, and the tear keys stay the kernel's |
| `ensure_kuwahara_resources` | removed (an alias whose one caller is `tests/shading_boil.rs`) |
| `dev_shader`'s `invert.wgsl` check | `FLINT_STYLE_SHADER_DIR` is checked for `prelude_core.wgsl`, and a package's style finds its own files under its shader folder (one directory per package beneath the variable's, or the variable's own) |

**The frame's own tests use a toy style.** A test-support style,
`style_swatch` (beside #1736's `feature_swatch`), with a param, an option, a
colour, a per-entity component and a history target, stands in for ASCII,
Kuwahara and invert in the kernel's unit tests. A kernel test that needs a
real family takes it as a dev-dependency, never under `cfg(feature)`
(names-check refuses that).

### 5. A package registers styles on the Package API

Today a game's Rust styles come through `PlayerExtension::styles`, which a
package can't reach. **The Package API's `Registry` gets
`style(&'static StyleDescriptor)`**, and its looks `look(name, text)`. The
hosts put the package list's styles into the base `StyleRegistry` before a
scene is bound, as they make render features from the package list (ADR
0141 section 11): the player's `init`, the CLI's `Points` (copied from the
player's registry, as `points_of` copies the scene binders), the viewer and
`flint render`'s still and stage. `SceneBinding::over(scope, &base)`
already layers a scene's user styles over such a base. A style package's
descriptors are game styles to the registry (`is_game_style`), registered
in package-list order; decision 4's ranks keep the chain's order apart from
that.

A style package has **no render feature and no `Subsystem`**. A style is a
value and the frame draws it (ADR 0141 section 15). Its F4 rows are the
descriptor-driven `StylesEditor`'s, which stays the kernel's. Its pipelines
come through the kit, as a game style's do. Its crate's `render` part is the
whole crate: it depends on flint-render and flint-package and nothing else.

### 6. User styles stay the kernel's through Phase 4b, then leave as `user-styles`

(Done by #1929: "As built (#1929)" below.)

`stylize/custom/` is the registry's third source (ADR 0129: `Style::User`),
and it is woven through the hosts: `SceneBinding` loads a scene's styles,
the player, the viewer and `flint render --watch` reload them, `flint check`
reads them (`check/references.rs`, `check/scene.rs`), bundles carry them
(flint-core's `bundle.rs` and the `Styles` asset kind), flint-widgets lists
their errors, and `flint style new | check | prelude` makes and checks
them. It names no built-in style.

The kernel's test is that every game needs a thing (ADR 0139), and not
every game writes a `.shader.toml`. So user styles should leave too. But
leaving takes a seam the built-ins don't need: a **style source** a
package registers (`for_scene(scope)`, `reload_changed`, `check(scope)`, its
failures), which the six host paths ask instead of calling `custom::`. It
has one client. And #1917's gate (flint-render names no built-in style)
doesn't need it.

**Recommended: user styles stay the kernel's until ASCII has left, then
move as a standard `user-styles` package through a style-source seam, in a
ticket of its own** (#1929, filed naming #1909, for Chris to place). Its
seam is designed then, against a frame that by then serves nine packages. Until
then `flint style new`, `check` and `prelude` are the kernel's, and when
the package lands they go with it; `flint style list` (every style a scene
can use) stays the kernel's for good.

### 7. The order: invert first, ASCII last

**#1915's pilot is invert**: 125 lines, two files, one full-screen pass,
no component, no look, no legacy key, no history, one golden case
(`invert`, in the rig's list). It is
the smallest family, so the pilot tests the package shape (manifest,
registration on the Package API, the 2d template, `check` and the player
saying what a scene lost, goldens in the package's list, the package
matrix) and not a style's internals. It also clears the two things every
later move needs: `dev_shader`'s marker (decision 4) and the first
`RENDERER_WORDS` excuse for a style package.

The five reality styles were the other candidate: they are smaller one by
one, but as a family they are 975 lines, and the deprecated render mode and
the ocean's tint come with them.

**#1916's order** follows size, with each move bringing one new kind of
thing, so a PR that goes wrong goes wrong for one reason:

| | Package | Lines | What it brings first |
|---|---|---:|---|
| 1 | `palette-style` | 371 | a package reading the kernel's palettes; the named-package excuse case |
| 2 | `contour` | 470 | the shared edges and a style image read from a package; the first `legacy_keys` and `shading_boil()` |
| 3 | `kuwahara` | 547 | the second of each (so `LEGACY_STYLE_KEYS` and `boil_amounts` leave the kernel here); its look `ink_wash` |
| 4 | `display-bloom` | 492 | a style's mip chain of targets (`target_sized`) |
| 5 | `reality` | 975 | five styles in one package; the render-mode shim's style half; the tear |
| 6 | `watercolor` | 979 | the first per-entity component and variant table; its look |
| 7 | `pencil` | 2,748 | a component, the shared edges and images together; five looks |
| 8 | `ascii` | 8,761 | the glyph atlas, palettes, history, held targets, the edges debug view and its legend, two looks |

Then `user-styles` (decision 6, #1929). Kuwahara goes third, ahead of display
bloom's smaller count, so the two styles that share `LEGACY_STYLE_KEYS` and
the shading boil move one after the other and the kernel's last name for
either goes in the second PR.

### 8. Which of #1911 to #1917 this changes

- **#1911, #1912, #1913, #1914**: unchanged in scope. They are the frame's
  own work, and the answers are pass-neutral (ADR 0141 section 3).
- **#1915**: the family is invert. It adds the Package API's
  `Registry::style` and `look`, the hosts' step putting the package list's
  styles under the registry, `default_order` ranks for the moving styles
  and the index base for game and user styles, `dev_shader`'s marker, the
  `style_swatch` test style, and the `invert` excuses in `RENDERER_WORDS`.
- **#1916**: the families, their package names and their order are
  decision 7's; ASCII's `palette_choices` moves into the frame before
  `palette-style`, and pencil's image helpers before contour;
  each family's descriptor answers (decision 4) go in its PR; one
  sub-issue per family, as the ticket already says.
- **#1917**: the gate holds flint-render to no built-in style by path,
  identifier or string, rule 4 learns Rust's ASCII method names, and the
  `style` command's split follows decision 6 (`new`, `check`, `prelude`
  stay the kernel's until `user-styles` exists).

## Alternatives considered

- **One `styles` package.** One move instead of nine and one `= false` in
  the 2d template, but a game takes every style or none, which is the
  coupling the phase exists to remove. It also keeps pencil's and ASCII's
  shared helpers where they are, and so hides the two reaches between
  families.
- **Stylize as one render feature** (ADR 0141 section 15's alternative,
  declined there): the frame's questions are every draw's, so the
  feature would be named by every kind.
- **A package per style** (fifteen): the reality styles would need their
  shared pass in the kernel for one family, and `mask_view` / `edges_view`
  would be packages viewing the kernel's own targets.
- **Palettes and the glyph atlas with ASCII.** ASCII is the largest
  reader of both, but palettes are the palette style's too and the atlas is
  the sprite package's text's; with ASCII left out those would lose them.
- **User styles as a package now.** It would put the style-source seam
  ahead of the families, while the frame's public surface is still being
  found by the built-ins, and it isn't on the gate's path (decision 6).
- **User styles as the kernel's for good.** Simpler, but every game links
  8,975 lines it may never use, which the kernel's test (ADR 0139) refuses.
- **Keep the legacy keys and the boil pair in the kernel as excused
  names.** Smaller PRs, but the kernel would know two styles' keys after
  they left, and the string rule would need an exception per key.

## Consequences

- After #1916 flint-render holds the frame and the two views, about 13,750
  lines of `stylize/` (the frame's 13,346 and the views' 404) plus
  `custom/` until decision 6's ticket. The families' 15,468 lines are in
  nine packages.
- A game lists the styles it draws. A game that lists none draws with the
  frame and no style: the mask, albedo and targets are made only when a
  style asks (#1912 holds that a run with no style allocates none).
- The 2d template gains nine `= false` lines.
- A scene or look that names a style its game left out is one diagnosis
  per package, through the manifests (`flint check`, the player's log),
  as #1896 gave grass.
- Every golden stays byte-identical all-on; each style's cases move to its
  package's list (a case that also needs rig into `<p>-with-rig`, as
  #1811's did).
- `tests/stylize.rs` is split by family as each leaves: a family's GPU tests
  go to its crate, the frame's stay on `style_swatch`.
- The standard tier goes from fourteen packages to twenty-three.
- Size is context, not a gate (Chris, 2026-11-27).

## Decisions

Each one is Chris's. The recommendation is written first; the alternative
named is the one most worth his weighing.

1. **The line** (section 1): a part stays with the frame when the core or
   two packages read it; pencil's and ASCII's shared helpers move into the
   frame first. Recommended as written. Alternative: palettes and the glyph
   atlas with ASCII.
2. **A package per family, nine, standard tier, named `ascii`, `pencil`,
   `watercolor`, `reality`, `kuwahara`, `display-bloom`, `contour`,
   `palette-style` and `invert`** (section 2). Recommended as written.
   Alternative: one `styles` package.
3. **Per-entity components and their schema files go with their style**;
   `style_mask` and `entity_style.rs` stay (section 3). Recommended as
   written.
4. **Every place the kernel names a style becomes a descriptor answer**
   (section 4): ranks, looks, `debug_view`, `shading_boil()`, a text grid,
   `legacy_keys`, the render-mode shim's style half to reality, a toy
   `style_swatch` for the kernel's tests. Recommended as written.
   Alternative: keep the legacy keys and the boil pair as excused names.
5. **Styles and looks registered on the Package API's `Registry`**, no
   render feature (section 5). Recommended as written.
6. **User styles: the kernel's until ASCII has left, then `user-styles`
   through a style-source seam** (section 6, #1929). Recommended as
   written. Alternatives: a package now, or the kernel's for good.
7. **Invert first, then palette-style, contour, Kuwahara, display bloom,
   reality, watercolor, pencil, ASCII** (section 7). Recommended as
   written. Alternative: the reality family as the pilot.
8. **#1915, #1916 and #1917 rewritten to these; #1911 to #1914 unchanged**
   (section 8).

## As built

Filled in by #1915 to #1917; the frame's own tickets add theirs here too.

**As built (#1929, decision 6): user styles are the `user-styles`
package's, through a style source.** `stylize/custom/` (9,800 lines with
its tests) is `packages/user-styles/crates/flint-user-styles`, a standard
package. What the kernel keeps is a 425-line seam,
`flint_render::stylize::source`.

- **The seam is the registry's, and has one client.** A `StyleSource`
  (`for_scene`, `load_file`, `reload_changed`, `load_errors`,
  `compile_errors`, `report_build_panic`, `poll_files_now`, and, without a
  GPU, `check_file` and `packed_files`) is registered on the Package API
  (`Registry::style_source`), and every host's base registry holds it
  (`PackageStyles::install`, `StyleRegistry::add_source`). The hosts ask the
  registry, never the source: `SceneBinding::over`, the player's reload
  poll, the viewer's `--watch`, `render --watch`, `flint check`'s
  references and scene passes, bundles and flint-widgets' error card all
  call `StyleRegistry::for_scene`, `reload_changed_for`, `errors`,
  `check_file` or `packed_files`. A loaded style is an `OwnedStyle`, held
  as `Style { kind: Kind::Owned(Arc<dyn OwnedStyle>) }`. `Style::User` and
  `Kind::User` are gone, and the source downcasts its own. What a source
  keeps between calls (failed files, the folders it polls, the guard
  switch) is its state in the registry (`source_state_mut::<T>()`), so it is
  cloned with the registry and a scene's registry never sees another's
  (#742's rule still holds).
- **No kernel crate calls `stylize::custom` or names `Style::User`**,
  `tests/check_cli.rs`'s gone list included. The kernel's own lib tests
  that drew user styles moved with the package (`component_schema_tests.rs`,
  the source's packed-module tests). The integration tests that need a file
  style take the package as a dev-dependency (flint-render's `stylize.rs`,
  `style_registry.rs`, `reload_memory.rs`).
- **Without the source a style file is still named.** A host that knows
  which package brings it (`note_missing_source`: the player for a package
  its build lacks, when the manifest's `[provides] specs` reads
  `*.shader.toml`; `PackageStyles` for one `[packages]` leaves out) has
  every style file the scene's search lists noted as that package's
  (`note_unloaded_style_files`). So `[post_process.styles.neon]`, a
  `style_mask "hologram"` and a `hologram_style` component (`flint check`'s
  `say_unmasked_user_styles`, a warning, no longer `unknown-component`) say
  `the user-styles package's style, and ...`. The player's load says it
  once (`missing_features::style_files_read_by` in a build without it,
  the package's `when_left_out` in one whose list leaves it out): `the
  scene's 9 style files (contour_map, darkroom, ...) load nothing, so the
  scene draws without them`, the `[without] does`.
- **A style file is a use by being there.** `flint package used` counts
  each `.shader.toml` it scans as the package's spec (`Kind::Spec`), and a
  golden case's `--style <name>` that names a style file counts too
  (`golden_lists::style_file_uses`), as does a scene string naming one
  (`NAMED_KINDS` gains `Styles`).
- **The commands.** `flint style new | check | prelude` are the package's
  CLI extension (`flint_user_styles::cli`, `[provides] commands`).
  `flint style list` stays the kernel's (`packages/engine/package.toml`
  now lists `style list`, not `style`, since a command and the one above it
  can't have two owners). Without the package, `flint style new` is
  `absent::missing_command`'s exit 2 naming it.
- **The goldens.** Eight cases moved, no pixel. The three broken styles'
  passthroughs and their bench are `packages/user-styles/goldens/`
  (`user-styles.goldens.toml`, the bench `goldens/scenes/`, once
  `crates/flint-cli/tests/golden/fixtures/`). The four over the grass meadow
  are `user-styles-with-grass-rig`, and grass's last list
  (`grass-with-rig`) is gone. `edges-inkline-scale05` is
  `user-styles-with-rig`, once the rig's.
- **The 2d template** writes `user-styles = false`, its eighteenth line.
- **Measured.** All-on goldens: 151 cases, 168 renders SHA-identical with
  the branch base's (the two watercolor cases that fail tolerance on this
  laptop fail on main too). The kernel CLI and player (`--no-default-features`)
  load, render and play `tests/fixtures/scenes/user_styles.scene.toml`
  unstyled, saying which package each part needs.

**As built (#1917, 4b-H): the gate. flint-render names no built-in
style, and the style script modules stay the kernel's.**

- **Rule 7 of `scripts/package-names-check.py`** reads the built-in
  styles off the packages (`built_in_styles`): every style a manifest
  gives a table (`post_process.styles.<name>` in `[provides] fields`),
  the components of a package with styles, and every look under
  `packages/<p>/styles/`. That is 23 names today, and a new family is held
  with no edit. It checks three things:
  - In flint-render, such a name as a word of any name outside test code
    fails, as rule 4 reads a package's name. A name rule 4 already reads
    as a package's is rule 4's. What stays is `STYLE_WORDS`, by file and
    identifier, with why: `matrix` (a camera's, a model's, a light's, a
    bone's; 18 files) and `palette` (the kernel's palettes, decision 1; 6
    files).
  - In every kernel crate, a string literal that is one (and no
    package's name) fails, as rule 3 reads a package's. Three `palette`
    strings are excused by file: the palettes asset kind's noun, the toy's
    colour mode, and the retired `--ascii-palette` row.
  - `register_styles!` lists `FRAME_VIEWS` (`mask_view`, `edges_view`)
    and nothing else, and an `include_str!` of a `.look.toml` in a kernel
    crate fails. `look.rs`'s empty `BUILTIN` went: `PACKAGE_LOOKS` is
    every compiled-in look. Its test of the old list is flint-player's
    `tests/package_looks.rs`, over every package's looks.
- **Rule 4 reads Rust's own `*_ascii_*` names as Rust's** (`RUST_WORDS`,
  #1982), and each `RENDERER_WORDS` excuse the style packages added
  (invert's three, ASCII's `printable_ascii`) carries its reason.
- **Planted**, every one failed:
  - reality's `tron.rs` and `tron.wgsl` copied back into `stylize/` and
    registered (six failures: the file names, `tron_step`, the
    registration, the descriptor's `"tron"`, and rule 4 on `reality`);
  - `find("blood")` in flint-player;
  - an `include_str!` of pencil's `graphite.look.toml` in `look.rs`;
  - a `MatrixUniforms` in `camera.rs`.

  An `"ink_wash"` under `#[cfg(test)]` passed. The PR names the CI run
  of the same plant.
- **The script modules with no style package**: flint-player's
  `tests/style_script_no_package.rs` takes the base registry of a game
  whose `[packages]` holds the kernel alone. That registry is the two
  views; a game's style (the toy's `GLYPH`) is registered over it. A
  script then sets, tunes, reads back (through `StyleReader`) and clears
  that style, and draws a style-field disc. Asking for `ascii` is refused
  with the package's name: `StyleRegistry::missing_clause` now ends
  `set_entity_style`'s and `set_post_style`'s unknown-style errors with
  `(the `ascii` package's style, and [packages] in flint.toml leaves it
  out)`.
- **The `style` command stays the kernel's**: `list` for good, `new`,
  `check` and `prelude` until #1929 (decision 6). The engine manifest
  says so beside `commands`.
- **CI's no-package step** (`Kernel goldens with no package`, the WARP
  job) now also asks the built flint's `render --list-styles --json` and
  fails unless it is the two views.
- **Measured.** Every golden list ran on main's binary and on this branch's (RTX 4070, Vulkan, debug): 148 cases pass on both, and 314 of 314 render files are SHA-identical between the two. The same 6 cases drift from their blessed files on both (panels-page, panels-scripted-cut, style-terrain, terrain-forest, terrain-lod-seams, terrain-range-ridge): the machine, not the change. With no package, the kernel's 3 cases pass with no drift, 145 are skipped by package, and the built flint registers `edges_view` and `mask_view` alone. By git blob, 134 of the 142 golden files from
  before the phase (`af5b60d7a^`, this ADR's parent) hold their bytes on
  `main`: 26 in place and 108 moved into packages. The 8 that changed came
  from #1960 (the terrain's splat map, 7) and #1833 (instanced boxes,
  `vehicle-mid-corner`), not from a style PR.
- **Sizes, as context** (decision 8 of ADR 0138: no budget):
  - flint-render's `stylize/` went from 31,140 lines of Rust and 54 WGSL
    files to 22,360 and 16. What is left is the frame, and user styles'
    `custom/` (#1929).
  - The nine packages' crates hold 11,529 lines and 38 shaders.
  - flint-render's `src/` went from 88,835 lines of Rust to 82,137.

**As built (#1982, family 8 of 8): ASCII is the `ascii` package's, and
the frame draws no family of its own.** `packages/ascii/` (standard tier,
crate `flint-ascii`) holds the style's descriptor and passes (`ascii.rs`,
`ascii/{cells,pass,state,uniforms}.rs`), its seventeen WGSL files,
`ascii_style`'s schema and the looks `ascii_noir` and `matrix`. With it
gone, `stylize::register_styles!` lists the frame's two views alone
(`mask_view`, `edges_view`), and `look.rs`'s `BUILTIN` is empty.

- **The kernel asked ASCII two things by name; both are descriptor
  answers now** (decision 4):
  - `StyleDescriptor::debug_view(DebugView { mode, legend, thresholds })`
    names the style that draws a debug view. `--debug-mode edges` runs
    `StyleRegistry::debug_view(DebugMode::StyleEdges)`'s style alone, and
    the CLI's legend card and F4's legend come from it too. With no such
    style registered, the frame is the plain scene and the renderer warns
    once (`debug_view_missing_said`). `EDGE_VIEW_LEGEND` and
    `edge_view_thresholds` are the package's.
  - `.keeps_text()` marks a style whose glyph grid reads back as text.
    `StyleRegistry::text_styles()` lists them, and
    `SceneRenderer::drawn_text(device)` reads the first that drew. That
    covers `--ascii-text`, `--reference-text`, the text goldens and
    `look_measure`'s font and ramp.
- **Staying with the frame** (decision 1): the glyph atlas, the palettes
  (`palette::BUILTIN_PALETTES`, `palette_choices`) and the text read-back
  (`text::TEXT_NONE`, `unpack_rgb`, now `pub`), which the sprite package's
  text and the palette style read too, and `frame::swap_view_state`.
- **The kernel's tests**: `style_swatch::GLYPH` (`glyph_swatch`) stands
  where ASCII stood, a display style with ASCII's params and options, its
  place 2 and a `glyph_swatch_style` component.
  - The chain test now holds the built-in chain to the two views.
  - `style_mask`'s `#492` range test is the package's
    `tests/schema.rs`, along with the palette and font asset fields. The
    kernel holds instead that no built-in has a component.
  - A unit test holds the two registry answers on a toy.
  - flint-render's GPU tests take flint-ascii as a dev-dependency, as most
    of them draw it. They bind their scenes over it
    (`SceneBinding::over`), since `for_scene` starts from the kernel's
    registry.
- **Goldens**: 61 cases draw ASCII. 49 of them sit on the shared fixtures
  and move with their goldens, byte for byte, to five lists:
  - `ascii` (the kernel's 6, its `ascii_edges` bench);
  - `ascii-with-rig` (32);
  - `ascii-with-grass-rig`, `ascii-with-pencil-rig` and
    `ascii-with-reality-rig` (3, 5 and 3).

  The other 12 sit on their own package's scenes and stay with them:
  - six lists whose every case draws ASCII add it to their `with`
    (`living`, `living-with-rig`, `particles`, `pencil-with-sprite`,
    `sprite`, `display-bloom-with-rig`);
  - terrain's two go to `terrain-with-ascii` beside its scene.
- **Names**: rule 4 now passes over Rust's own `ascii` words
  (`RUST_WORDS`: `to_ascii_lowercase`, `eq_ignore_ascii_case`, ...).
  `printable_ascii` (the glyph atlas's character range) and
  `render_retired.rs`'s `--ascii-*` table are excused with their reasons.
- **2d template**: `ascii = false` (seventeen lines).
- **Measured** (RTX 4070, Vulkan, debug): every golden list, with the
  base commit's binary on the base commit's tree, then this branch's on
  its own. 148 cases pass on both sides, and **314 of 314 render files are
  SHA-identical**, with the same 89 pipelines built and ASCII's glyph
  pipeline built once and reused 63 times. Six cases drift identically on
  both sides (main's: `panels-page`, `panels-scripted-cut`, the four
  terrain ones). A flint with no package runs the kernel's 3 cases with no
  drift and skips the other 145 by package name. In a `flint init`
  project with `ascii = false`:
  - `flint check` says `error[unlisted-package]` for the
    `[post_process.styles.ascii]` table and for an `ascii_style` entity,
    and warns that a `style_mask { style = "ascii" }` draws nothing;
  - `flint playtest` says once that they `draw as the plain scene`;
  - `flint render --debug-mode edges` warns that no style the scene can
    see draws the view, and draws the plain scene.
- **Not done**:
  - The look gap #1973 noted: a left-out package's looks are still found
    by name.
  - The flint-book half of all eight families.
  - The `--ascii-text*` flags keep their names, though any style that
    `keeps_text` answers them.

**As built (#1980, family 7 of 8): pencil is the `pencil` package's.**
`packages/pencil/` (standard tier, crate `flint-pencil`) holds the style's
descriptor and passes (`style.rs`: prep, the tensor flow's blur, the draw
and its draw-on twin), its six WGSL files, `pencil_style`'s schema and the
five looks (`graphite`, `coloured_pencil`, `blueprint`, `charcoal`,
`rotoscope`). It reads more of the frame than any family before it: the
shared edges, the style albedo, the variant table and the style images.
All of these stay the frame's (decision 1), and all were public but the
albedo's format, now `flint_render::ALBEDO_FORMAT`.

- **Shaders**: `prep_shader`, `draw_shader` / `draw_on_shader` (one
  `pencil.wgsl` behind each head, `pencil_fade.wgsl` or
  `pencil_draw_on.wgsl`, so the plain draw compiles as before #879's draw
  on) and `flow_shader`, each `Wgsl::compose` of the prelude's pieces and
  its own, in the built-in's order.
- **Component and looks**: as watercolor's (#1973). `tests/schema.rs`
  holds the schema to the descriptor, both image fields included.
  `look.rs`'s `BUILTIN` keeps ASCII's two looks.
- **A `style_mask` naming a style is a use of its package.**
  `package used`'s scan (which the golden lists share) counted only an
  entity's components and fields, so the mixed bench (`stylize_props`,
  whose cask and crate are `style_mask { style = "pencil" }`) read as the
  rig's. Now a `style_mask.style` naming a package's style counts, and so
  do a prefab instance's `overrides`, where that bench writes its styles.
  40 cases move: 34 from the rig's list to `pencil-with-rig`, two
  rotoscope meadows from grass's (its last two, so `grass.goldens.toml` is
  gone) to `pencil-with-grass`, three billboards from sprite's to
  `pencil-with-sprite` (their scene with them, `goldens/scenes/`), and
  the kernel list's `pencil-local` to `pencil`, byte for byte.
- **`flint check` names a `style_mask` whose style the scene can't see**
  (`say_unknown_mask_styles`, `bad-style-setting`), with the package when
  the registry knows it (`StyleRegistry::missing`), else the nearest name.
  Section 3 said check already named one; nothing did, for any style.
- **The kernel's tests**: pencil stood for "another per-entity style"
  across the frame's tests, and ASCII leaves next, so they take toys:
  - `style_mask`'s tests have `sketch`, a display style with pencil's four
    anchors and a `sketch_style` component (the local frame is read by
    option name);
  - the chain order has `utest_sketch` at place 3;
  - the toml, tear, reveal, closed-option and fade tests use
    `style_swatch`. The cross-fade's own test has `utest_draws_on`, which
    holds what pencil's draw-on transition test did of `fade::owner_table`;
  - the look tests have two looks over the swatch (`swatch_wash`,
    `swatch_glaze`), registered as a package's look is.
  - The GPU test of local strokes (#544) is the package's
    `tests/pencil.rs`; the frame's GPU tests that draw pencil beside ASCII
    and contour, and flint-widgets' styles-editor tests, take flint-pencil
    as a dev-dependency.
- **Names**: pencil's own `contour` words (`contour_width`, the WGSL's
  `contour` and `contour_front`, the `contour` key) left with it, so their
  three excuses in `package-names-check.py` are gone.
- **2d template**: `pencil = false` (sixteen lines).
- **Not done**: the look gap #1973 noted (a left-out package's looks are
  still found by name).

**As built (#1973, family 6 of 8): watercolor is the `watercolor`
package's.** `packages/watercolor/` (standard tier, crate
`flint-watercolor`) holds the style's descriptor and pass (`style.rs`), its
two shaders, its component and its look. The first package with a
per-entity component (decision 3):

- **The component** `watercolor_style` left the engine manifest's
  `[provides] components` for the package's, and
  `schemas/components/watercolor_style.toml` moved to the package's
  `schemas/components/`, which the schema resolver brings after the
  engine's as it brings every package's. The kernel's
  `built_in_style_schemas_carry_their_params_ranges` and
  `the_asset_fields_name_the_built_ins_their_loaders_take` stopped naming
  it. The crate's `tests/schema.rs` holds its schema to its descriptor
  (ranges, colours, blend, the paper's `Papers` kind and `none`).
- **The variant table and paper images** stay the frame's (decision 1).
  The package reads `variant_table::{VariantTable, storage_entry,
  report_drop}` and `images::{ImageStack, image_stack_entry,
  paper_choices, NO_IMAGE}`, all public already.
- **Shaders**: the paint pass is `CORE`, `STYLE_IMAGE_LAYER`, `NOISE`,
  `MASK_READ`, `MASK_SLOT`, its own `watercolor.wgsl` and `STYLE_IMAGE`,
  in the built-in's order; the wash is its own file alone.
- **Its look** `watercolor` left `look.rs`'s `BUILTIN` for
  `packages/watercolor/styles/`, registered with `Registry::look`.
- **Ranks**: it keeps `default_order(1.0)`. A tie needed more than the
  rank: two styles a scene gives one `order` kept registration order,
  and a package's style registers after the kernel's, so watercolor at
  `order = 2` ran after pencil at `order = 2` once it left (and palette,
  display bloom and Kuwahara had flipped the same way since their moves).
  The chain now sorts by `(order, unordered_place)`
  (`stylize::by_chain_key`: the `default_order`, else the rank), so a tie
  keeps the built-in order. `order_keys_rearrange_a_stage...` holds it
  with a package style at watercolor's place.
- **`flint check` reads the project's `[packages]` for its styles**:
  `check::Memo::styles_for` built its registry from every package's styles,
  so a left-out package's component got a schema from its descriptor and
  an entity carrying it passed. It is `base_styles_for(scene_dir)` now, as
  the player's and `flint render`'s are, so the entity is `unlisted-package`.
- **The kernel's tests**: the order test's watercolor is a toy package
  style at its place; the toml-order and tear tests use pencil; the look
  tests use graphite and charcoal. flint-render's scissor and variant-table
  GPU tests and flint-widgets' chain-line and blend-slider tests take
  flint-watercolor as a dev-dependency.
- **Goldens**: `watercolor`, `watercolor-paper-image` and `look-watercolor`
  from the rig's list to `watercolor-with-rig`; `watercolor-entities` and
  `watercolor-papers` from grass's to `watercolor-with-grass` (`with =
  ["grass", "rig"]`); `watercolor-kuwahara` from Kuwahara's to
  `watercolor-with-kuwahara` (`with = ["kuwahara", "rig"]`), byte for
  byte with their `.warp.png`s.
- **Names**: none. `watercolor` names nothing that stays in flint-render.
- **2d template**: `watercolor = false` (fifteen lines).
- **Not done**: a look a left-out package ships is still found (package
  looks are installed for every run), so `flint check` names its table's
  style but not the look; the player's line names the look.

**As built (#1971, family 5 of 8): the reality styles are the `reality`
package's.** `packages/reality/` (standard tier, crate `flint-reality`)
holds the five styles (`matrix`, `blood`, `drunk`, `tron`, `underwater`),
their shared pass (`reality.rs`, `reality.wgsl`) and the deprecated render
modes' style half (`mode.rs`). The first package with several styles: one
`STYLES` list, registered one by one on the Package API.

- **The render-mode shim splits** as the table above said. The kernel's
  `render_mode` keeps `RenderMode` (mode, mix, params, which the ocean's
  tint reads), the tear writes and `RenderModeShim`'s save and put back.
  Which styles a mode switches on, and how, is a `ModeStyles { styles,
  apply }` the package registers with `render_mode::set_mode_styles` as
  it registers (a run-wide value, as the legacy keys are). `STYLES` is
  gone from the kernel; without the package a mode draws its tear alone.
- **The deprecated flags** `render --render-mode`, `--mode-mix` and
  `--mode-params` are the package's `[provides] flags`, and
  `golden_lists::arg_uses` now counts any `render` flag a manifest lists
  as a use of its package, so `render-mode-shim-matrix` (which names no
  style) is the package's case.
- **Shaders**: each style's is `reality::shader(OWN)`, the prelude's
  `CORE` and `TEAR_MASK`, the shared `reality.wgsl` and its own file, in
  the built-in's order.
- **Ranks**: each keeps `default_order(0.5)` (`flint_reality::ORDER`),
  first of the display chain.
- **The kernel's tests**: the chain-order and draw-over lists drop the
  five (the kernel's draw-over styles are its two views now). The
  tear-following test uses the two swatches and watercolor. The shim's
  test uses a toy `ModeStyles`; the old one, with the five, is the
  package's. `tests/pipeline_cache.rs`'s preload test takes flint-reality
  as a dev-dependency.
- **Goldens**: nine cases from the rig's list (the five's, `ascii-tear-matrix`,
  `render-mode-shim-matrix`, `ascii-tear-calm`, `tear-default-params`) to
  `packages/reality/goldens/reality-with-rig.goldens.toml`, and the
  kernel list's `reality-tron-ground` to `reality.goldens.toml`, byte for
  byte.
- **Names**: none. No kernel name runs `reality` as a word but its
  registration line, and the five styles' names are no package's.
- **2d template**: `reality = false` (fourteen lines).

**As built (#1966, family 4 of 8): display bloom is the `display-bloom`
package's.** `packages/display-bloom/` (standard tier, crate
`flint-display-bloom`) holds the style's descriptor, pass and
`display_bloom.wgsl`. The style is still `display_bloom`; only
`[packages]` says `display-bloom`. It is the first package style that
keeps a chain of targets at sizes of its own: its mips are
`StyleFrame::target_sized` in the frame's `StyleTargets`, which a package
reaches as a built-in did.

- **The kit**: the pass called `postprocess::fullscreen_pass` (crate
  private) to draw its up steps and composite over their targets;
  `kit::fullscreen_pass_over` is that call without the clear, beside
  `kit::fullscreen_pass`, so the bytes are the same.
- **Ranks**: display bloom keeps `default_order(5.0)` (it carried it since
  #1916); nothing after it needed one.
- **The kernel's tests**: the chain-order test and `style_mask`'s
  draw-over-entities list drop it; flint-widgets' chain-line test uses
  pencil. It had no GPU test in `tests/stylize.rs`; the crate's unit tests
  validate its shader and keep its levels, mip sizes and slots.
- **Goldens**: `display-bloom` moved from the rig's list to
  `packages/display-bloom/goldens/display-bloom-with-rig.goldens.toml`
  (pbr_test draws the YBot), byte for byte.
- **Names**: none. Rule 4 reads `display-bloom` as `display` then `bloom`,
  which no name left in flint-render runs together, and the string rule
  reads the style's `"display_bloom"` as no package's name.
- **2d template**: `display-bloom = false` (thirteen lines).
- **Measured** (RTX 4070, Vulkan, debug): every golden list with the
  base commit's binary on the base commit's tree, then this branch's on
  its own: 147 cases pass on both, **312 of 312 render files
  SHA-identical**, the same 88 pipelines built; `terrain-forest` and
  `terrain-lod-seams` drift identically on both sides (main's). A flint
  with no package runs the kernel's 11 cases with drift none and skips
  display-bloom's list by name. The player with display-bloom alone is 299
  crates. In a `flint init` project with `display-bloom = false`, a
  scene's `[post_process.styles.display_bloom]` is
  `error[unlisted-package] ... is the display-bloom package's`, and
  `flint playtest` passes saying it `draws no glow`.

**As built (#1957, family 3 of 8): Kuwahara is the `kuwahara` package's.**
`packages/kuwahara/` (standard tier, crate `flint-kuwahara`) holds the
style's descriptor, pass and three shaders, and its look `ink_wash`
(`styles/ink_wash.look.toml` there, registered with `Registry::look`).
With it gone, the kernel names neither half of the shading boil and keeps
no old flat key: decision 4's `LEGACY_STYLE_KEYS` and `boil_amounts` rows
are done.

- **The kernel's last names**: flint-scene's `LEGACY_STYLE_KEYS`, the
  typed `kuwahara_*` fields and `set_boil`'s `"kuwahara"` arm are gone;
  every old flat key is a registered style's (`legacy_style_keys()` is the
  run's list alone), and the six `kuwahara_*` schema lines are the
  package's `schemas/scene/post_process.toml`.
  `ensure_kuwahara_resources` is removed. Living's tuning asks
  `stylize::shading_boil(part)` whether the paint's and ink's styles are
  on; procgen's look commit finds a flat boil key through
  `legacy_style_keys()`. Procgen's preset format still has `[boil]
  kuwahara / contour` keys, its file format's words.
- **Ranks**: Kuwahara keeps `default_order(0.0)`; watercolor, ASCII and
  pencil, which stood after it, carry 1, 2 and 3.
- **The kernel's tests**: about twenty unit tests used Kuwahara as their
  whole-frame HDR example. They draw `style_swatch::HDR` (`hdr_swatch`: an
  HDR style with `radius`, `sharpness`, `anisotropy` and two old flat
  keys) from `style_swatch::registry()`, the look tests use `watercolor`,
  and flint-widgets' blend-slider test uses watercolor. `tests/stylize.rs`'s
  chain and blend tests take flint-kuwahara as a dev-dependency (its
  `invert_styles()` registers both). `tests/shading_boil.rs` moved whole
  to the package's `tests/kuwahara.rs`. The player's style-script tests
  read the player's `packages::base_styles`, as the player does.
- **A package's look**: `golden_lists::arg_uses` counts `--look <name>`
  as a use of the package whose folder ships `styles/<name>.look.toml`.
- **Goldens**: `kuwahara`, `kuwahara-blend-zero`, `watercolor-kuwahara`
  and `look-ink-wash` moved from the rig's list to
  `packages/kuwahara/goldens/kuwahara-with-rig.goldens.toml`, and
  `contour-over-kuwahara` from contour's list to
  `kuwahara-with-contour.goldens.toml` (`with = ["rig", "contour"]`), all
  byte for byte, `.warp.png` variants with them.
- **Names**: the string rule excuses `render_retired.rs`'s `--kuwahara-*`
  table, as it does contour's; rule 4 found only the removed alias.
- **2d template**: `kuwahara = false` (twelve lines).
- **The root CLAUDE.md**: the `AudioManager` / `Gilrs` gotcha moved to
  `crates/flint-player/CLAUDE.md`, which leaves room for the families
  after this.
- **Measured** (RTX 4070, Vulkan, debug): every golden list with the
  base commit's binary on the base commit's tree, then this branch's on
  its own: 147 cases pass on both, **312 of 312 render files
  SHA-identical** (the five Kuwahara cases among them), the same 88
  pipelines built. `terrain-forest` and `terrain-lod-seams` drift
  identically on both sides (main's). A flint with no package runs the
  kernel's 11 cases with drift none and skips both Kuwahara lists by
  name. The matrix's trees hold (the player with kuwahara alone is 299
  crates). In a `flint init` project with `kuwahara = false`, the old
  `kuwahara_enabled` / `kuwahara_radius` are `error[unlisted-package]
  ... is the kuwahara package's`, and `flint playtest` passes saying the
  scene's flat key, or its `look = "ink_wash"`, `draws unpainted`; with
  the package in, `flint check` finds nothing. `flint check` doesn't yet
  name the package for a left-out package's look.

**As built (#1955, family 2 of 8): contour is the `contour` package's.**
`packages/contour/` (standard tier, crate `flint-contour`) holds the
style's descriptor, pass and `contour.wgsl`, the first package that reads
the frame's shared edges, and the first family to give the kernel two of
decision 4's answers. The family's sub-issue is #1955, under #1916.

- **The reach ended first** (decision 1): pencil's `paper_choices`,
  `image_entry` and `image_stack_entry` are the frame's `images` module's
  (`NO_IMAGE` already was), and watercolor and contour read them there.
  No `super::<family>::` path is left in `stylize/`.
- **`legacy_keys`**: `StyleDescriptor::legacy_keys(&[(flat, key)])`.
  `StyleRegistry::register`, and the Package API's `Registry::style` (so
  every host knows them at start, before any scene is read), call
  `stylize::note_known`, which hands them to
  `flint_scene::add_legacy_style_keys`, a run-wide list beside the
  kernel's `LEGACY_STYLE_KEYS` (Kuwahara's six, until family 3).
  `PostProcessDef` lost its eight typed `contour_*` fields for `flat`
  (`#[serde(flatten)]`, every key no field reads, as written);
  `style_tables`, `fold_legacy_style_keys`, `field_names` and the patcher
  read `legacy_style_keys()`. The keys' schema is the package's
  `schemas/scene/post_process.toml` (`extend = true` of the kernel's
  table), claimed by its manifest's `fields`; the completeness test
  learned that a file which only extends kernel items may sit in a
  package's own folder, and that a scene table's fields are fields.
- **`shading_boil()`**: `StyleParam::shading_boil(ShadingBoil::Paint |
  Ink)`, one of the boil's two amounts, as the kernel's model has two
  (living's paint and ink knobs, a preset's `[boil]`). `stylize::shading_boil(part)`
  finds the marked param among the built-ins and every descriptor noted
  this run, so `PostProcessConfig::boil_amounts` / `set_boil_amounts` name
  no style; Kuwahara's `boil` carries `Paint` already, so family 3 only
  moves it. `PostProcessDef::set_boil` on a style with no table keeps the
  boil by name (`boils`), laid over the folded tables in a table that
  leaves the style off, so a wooze preset needs no registration either.
- **Not done here**: living's tuning and procgen's `[wooze]` commit still
  name `"kuwahara"` and `"contour"` (they are packages, which the string
  rule doesn't read, and a preset's `[boil] kuwahara / contour` keys are
  procgen's format). Moving them to the generic API is family 3's, with
  `LEGACY_STYLE_KEYS` and the typed `kuwahara_*` fields.
- **Ranks**: contour keeps `default_order(9.0)` (`flint_contour::ORDER`).
- **The kernel's tests**: `style_mask`'s two ownership tests use a toy
  whole-frame HDR style, `INK`, registered as a game style (Kuwahara was
  the only such style left). `tests/stylize.rs`'s shared-edges test takes
  `flint-contour` as a dev-dependency. `tests/shading_boil.rs` keeps the
  paint's tests; the ink's left for the package's `tests/contour.rs`, with
  the boil's ink found through the registry and the old flat keys held to
  the schema.
- **Goldens**: `contour`, `contour-over-kuwahara` and `contour-blend-zero`
  moved from the rig's list to `packages/contour/goldens/contour-with-rig.goldens.toml`,
  byte for byte.
- **Names**: rule 4 excuses pencil's own outlines (`contour_width` in
  `pencil.rs`, `contour` and `contour_front` in `pencil.wgsl`), which
  leave with pencil; the string rule excuses pencil's `contour` param and
  `render_retired.rs`'s table of the retired `--contour*` flags (decision
  4 keeps them; the section above thought their names sat inside longer
  strings, but `StyleOn("contour")` is the name alone).
- **2d template**: `contour = false` (eleven lines).
- **Measured** (RTX 4070, Vulkan, debug): every golden list with the
  base commit's binary on the base commit's tree, then this branch's on
  its own: 147 cases pass on both, **312 of 312 render files
  SHA-identical** (the three contour cases among them), the same 86
  pipelines built. `terrain-forest` and `terrain-lod-seams` drift from
  their goldens identically on both sides (main's). A flint with no
  package runs the kernel's 11 cases with drift none and skips contour's
  list by name. The package matrix's trees hold in every configuration
  (the CLI with contour alone is 318 crates, as with any one style
  package). In a `flint init` project with `contour = false`, a scene's
  `[post_process.styles.contour]`, or its old `contour_enabled` /
  `contour_width`, is `error[unlisted-package] ... is the contour
  package's ... hint: remove contour = false`, and `flint playtest`
  passes saying `[contour] [packages] in flint.toml leaves out contour:
  the scene's [post_process] contour_enabled draws no ink lines`; with the
  package in, `flint check` finds nothing.

**As built (#1916, family 1 of 8): palette is the `palette-style`
package's.** `packages/palette-style/` (standard tier, crate
`flint-palette-style`) holds the style's descriptor, pass and its own
`quantize.wgsl` (the built-in's `stylize/palette.wgsl`, renamed so it
can't be mistaken for the kernel's `src/palette.wgsl`). The style is still
`palette`; only `[packages]` says `palette-style`.

- **The reach ended first** (decision 1): ASCII's `palette_choices` is
  the frame's `palette::palette_choices`, and the matcher is a public
  piece, `stylize::prelude::PALETTE` (`../palette.wgsl`,
  `palette::PALETTE_WGSL`, composed after the reader's own file, which
  defines `palette_ink` and `palette_ink_lab`). The palette style's
  `ascii_and_palette_compile_one_matcher` became the frame's
  `shared_wgsl_tests::the_palette_matcher_is_written_once` (ASCII's glyph
  shader holds the piece once, whole; no file in the kernel or a package
  declares any of its `pal_*` functions) and the package's
  `the_shader_holds_the_frames_matcher_once`.
- **Ranks**: palette carries `default_order(4.0)`, and display bloom, the
  one built-in after it without one, `default_order(5.0)`. The rest (7, 8,
  9, the reality styles' 0.5) already had theirs.
- **The kernel's tests**: two `style_mask` ownership tests used palette as
  their whole-frame-only style that yields and reads no mask; they use
  contour, the other such style that stays until family 2. flint-widgets'
  chain-line test uses display bloom. The palette GPU test left
  `tests/stylize.rs` for the package's `tests/palette.rs`, on flint-render's
  `tests/shared_gpu` by `#[path]` (as panels' and sprite's do), with a
  second test that the kernel alone has no palette and draws its table
  plain.
- **Goldens**: `palette-phosphor-dither` and `palette-cga16` moved from
  the rig's list to `packages/palette-style/goldens/palette-style-with-rig.goldens.toml`
  (`with = ["rig"]`: the plain props bench draws the YBot), byte for byte.
- **Names**: none. Rule 4 reads `palette-style` as the words `palette`
  then `style`, which no name left in flint-render runs together, so
  `RENDERER_WORDS` gained nothing (the section above predicted it).
- **2d template**: `palette-style = false` (ten lines).
- **Measured** (RTX 4070, Vulkan, debug): every golden list with the
  branch base's binary on the base commit's tree, then with this branch's
  on its own: 146 cases pass on both, **310 of 310 render files
  SHA-identical** (the two palette cases among them), the same 86
  pipelines built. `terrain-forest` and `terrain-lod-seams` drift from
  their goldens identically on both sides (main's). A flint with no
  package runs the kernel's 11 cases with drift none and skips
  palette-style's list by name. The package matrix:
  a player with `palette-style` alone is 299 crates, the no-package
  player's 298 and the package's one. A `flint init` project whose scene
  has a `[post_process.styles.palette]`, with `palette-style = false`:
  `flint check` gives `error[unlisted-package] ... the field
  post_process.styles.palette is the palette-style package's ... hint:
  remove palette-style = false`, and `flint playtest` passes saying
  `[palette-style] [packages] in flint.toml leaves out palette-style: the
  scene's [post_process.styles.palette] draws in its own colours`.

**As built (#1915): invert is a package.** `packages/invert/` (standard
tier, crate `flint-invert`) holds the style's descriptor, pass and WGSL; the
kernel registers fourteen styles and names invert nowhere outside tests.

- **The Package API registers styles** (decision 5):
  `Registry::style(&'static StyleDescriptor)` and `Registry::look(name,
  text)` fill a `flint_package::styles::PackageStyles`, which
  `Registry::styles()` hands out and the CLI's points carry (`points_of`
  inserts it beside the render features). Every host's base registry is
  `PackageStyles::base(in_use)`: the player's `GameCore::styles`
  (`packages::base_styles`), the CLI's `base_styles` / `base_styles_for`
  (every `--style` parser, `flint check`, `flint schema`, `flint style
  list`, `--list-styles`, `flint render`'s binding, the replay's), and the
  viewer's (`app::base_styles`, from the points). A package's style
  registers as a game style through `StyleRegistry::register_from(package,
  d)`, so `package_of(name)` says whose it is: `--list-styles --json` gives
  `"source": "package"` and `"package"`, and F4 tags the row with the
  package's name. `RendererConfig::styles` lets a host hand a renderer its
  base before a binding does (the GPU tests use it). Looks a package
  registers go to `look::add_package_look`, a list beside the compiled-in
  nine, found by name the same way; no package registers one yet.
- **Ranks, with one more than the record said.** Invert carries
  `default_order(6.0)`. Taking it out of the list also moved the indices
  of the three styles after it, so `mask_view`, `edges_view` and `contour`
  carry theirs too (7, 8, 9). A game or user style's place is
  `StyleRegistry::rank(index)`: `stylize::OPEN_RANK` (15) plus the game and
  user styles before it, a package's style counting none, so it is 15 on
  whatever packages are in. `chain_order` takes the rank. A tie between
  equal explicit orders still breaks by registry position, where a package's
  style now sits after the built-ins; nothing in the repository writes
  such a tie.
- **The frame's WGSL is public** (part of #1939): `stylize::prelude`
  (`CORE`, `NOISE`, `MASK_READ`, `MASK_SLOT`, `STYLE_IMAGE`,
  `STYLE_IMAGE_LAYER`, `BLIT`, `BLEND_TEAR`, `TEAR_MASK`) as `Piece`s, and
  `kit::Wgsl::compose(&[pieces])` concatenates them at run time (interned,
  one copy a process) with each file's name kept. A package's own piece is
  `Piece::own(package, file, text)`, named `<package>:<file>`; with
  `FLINT_STYLE_SHADER_DIR` set it is read from `<dir>/<package>/<file>`
  when that is there, else `<dir>/<file>` (`dev_shader::file_path`), and
  the folder is recognised by `prelude_core.wgsl` (`dev_shader::MARKER`).
  `shared_wgsl_tests.rs` holds every `flint_*` prelude function to its
  piece across the kernel and every package crate's WGSL (a pasted
  `flint_luma` in `invert.wgsl` failed it).
- **What a scene lost** (the done-when's `check` and player): a
  `[provides] fields` entry may name a scene table's field
  (`post_process.styles.invert`, the form #1896 gave components), read by
  `flint_core::package::table_writes_field`. `flint_scene::unlisted_fields`
  makes it `unlisted-package` when `[packages]` leaves the package out,
  `flint package used` names the package for it, the player's unbuilt line
  (`missing_features::uses`) counts it in a build without the package, and
  the package's own `when_left_out` line says it for a build that has it.
  The registry carries what it lacks (`note_missing`, from the package list
  and the player's `WITHOUT`), so `[post_process.styles.invert]` warns
  `unknown style 'invert' ...: the `invert` package's style, and [packages]
  in flint.toml leaves it out, so its table draws nothing` instead of
  listing the registered names. `owners.rs` accepts a field entry under a
  scene table's open table.
- **Goldens**: the case moved from the rig's list to
  `packages/invert/goldens/invert-with-rig.goldens.toml` (`with = ["rig"]`:
  pbr_test draws the skinned YBot), its goldens byte for byte. A case's own
  `--style <name>` counts as a use of the package that brings the style
  (`golden_lists::arg_uses`), so a case that draws invert by its flag alone
  is invert's.
- **The kernel's tests**: `style_swatch` (`test-support`, beside
  `feature_swatch`) has a param, an option, a colour, a component and a
  history target (`style_swatch.past`); the frame's unit tests that used
  invert use it (a whole-frame-only mask test uses the palette style
  instead, since the swatch is per-entity). flint-render's GPU tests that
  draw invert take `flint-invert` as a dev-dependency
  (`tests/stylize.rs`, `tests/dev_shader.rs`, which now reads the
  package's file from `<dir>/invert/`, and `tests/pipeline_cache.rs`, which
  reads it from the folder itself).
- **Names**: `RENDERER_WORDS` excuses `invert` in `glyph_atlas/mod.rs`,
  `glyph_atlas/set.rs` and `stylize/reveal.rs`, each with its reason.
- **The 2d template** writes `invert = false` (nine lines), which
  `init::tests` and `scripts/package-kernel-2d.py` hold.
- **Measured** (RTX 4070, Vulkan, debug): every golden list with the
  branch base's binary, then with this one: 146 cases, 168 render files
  SHA-identical, the same 86 pipelines built (the drift on
  `terrain-forest` and `terrain-lod-seams` is main's, the same bytes
  before and after). A flint with no package runs the kernel's 11 cases
  with drift none and skips invert's list by name. `flint check` and
  `flint playtest` were run on a `flint init` project whose scene has a
  `[post_process.styles.invert]`, with the package left out and with a
  flint built without it; each names the package and what to do.

**As built (#1913): the style frame's state leaves `SceneRenderer`.** The
renderer holds no style state. `style_frame_serial` and `style_history_epoch`
are `StyleSet`'s (`frame_serial`, `history_epoch`; `next_frame`,
`last_frame`, `reset_history`), and the motion hold's pass over local
frames is `StyleMaskState::hold_local_frames`.

- **Panels had one history between them.** ADR 0120 said a style in a
  panel keeps its history per panel. It didn't: the views swapped their
  targets but shared `StyleSet`, whose passes hold their history (ASCII's
  `last` frame, parity, edge past and sized textures; a user style's
  `History`), and the serial counted every view's frames. Two panels took
  turns: frames never followed on, so ASCII drew as with history off, and
  panels of one size read each other's past. On the wobble bench, the right
  panel differed from its camera drawn alone from frame 0.
- **A style's state now trades per view.** `StylePass::swap_view(&mut self,
  &mut Option<Box<dyn Any + Send>>)`, default nothing, is called by
  `StyleSet::swap_view` around each view's draw with that view's
  `ViewStyles` (a `ViewSlot` field): its own frame serial and an entry a
  built style, dropped when the pass is built again. ASCII trades an
  `AsciiView` (history, edge past, edge, outline, stats, variant, owner and
  dissolve textures), the user style its `History`. That is ADR 0141 section
  13's pattern for features, applied to styles. The epoch stays frame-wide.
- **A run number beside the frame number.** With frames counted per view,
  two views can draw the same frame number, so the blend's and reveal's
  slot rings, which reset when the number changes, key on
  `StyleFrame::run` (every run of the chain), which is the old serial.
- **Measured.** `tests/stylize.rs::ascii_keeps_one_history_a_panel`: of two
  panels, under a wobbling camera, 12 frames each equal their camera alone,
  byte for byte (main: left off by a cell every other frame, right by 2-3
  cells every frame). The comic page with two panels in ASCII, orbiting,
  40 frames at 960x540: the moving panel's blocks changing a frame 5.56%
  before, 5.64% with history off, 1.90% after; the still panel's 0.43%
  before, 0 after. Goldens: all 144 cases' 164 renders SHA-identical with
  the branch base's binary (panels' two included), and the kernel's 11
  cases (15 renders) with a no-package build of each (RTX 4070, Vulkan).
- **The other built-ins need nothing.** Their sized textures are
  `frame.target`s, already the view's; what they hold themselves (variant
  tables, images, palettes) is frame-wide.
- **Not done.** A capture of a panelled frame exports the history of the
  frame's own view, which panels never draw, so it exports none and a
  replay draws its panels fresh (before, it exported the last panel's
  turn of the shared history). Per-view export is #1938.

**As built (#1912): the post chain owns its targets.** Before any style
moves, the chain stands without them. `StyleTargets` was a field of
`PostProcessResources` and `StyleSet` of
`PostProcessPipeline`; the composite drew into the style target "style
display in", FXAA's intermediate was the display stage's `Final` slot,
bloom asked the HDR styles whether one `feeds_bloom`, and the fog veil was
left out by asking whether the HDR stage returned anything.

- **The hand-offs are the chain's.** `post_targets::StageTargets`
  (`PostProcessResources::stage`) holds the HDR stage's ping-pong, the
  composite's output when display styles follow it and the display ping,
  each made the first frame a stage asks. The style frame borrows them
  (`StyleFrame::stage`). Their labels and description ids are unchanged.
- **What the HDR stage hands back is a value the chain reads**,
  `post_targets::HdrStage`: its result, `feeds_bloom`, the result's name.
  `ran()` leaves the fog veil out; `bloom_source` is the result only when a
  style that ran feeds bloom.
- **The style frame's state is beside the chain**, in
  `SceneRenderer::style_frame`: the built `StyleSet` and the view's
  `StyleTargets` (a comic panel's view swaps its own targets, and its
  `ViewStyles` through `StyleSet::swap_view`, #1913).
- **The chain's code names no style type**, held by
  `tests/post_chain_names_no_style.rs` over `postprocess.rs`,
  `post_targets.rs`, `auto_exposure.rs` and `scene_renderer/post_chain.rs`.
  The chain calls the style frame's hooks in `scene_renderer/style_stages.rs`
  at its two places. The `[post_process]` config, which holds the styles'
  tables, moved to `post_config.rs`.
- **`tear_mask.wgsl` is the public prelude's `wgsl::TEAR_MASK`.**
- **A run with no style registered** (`StyleRegistry::empty()`, what a game
  with no style package will draw with) makes no style target, and draws
  the frame the built-ins draw with none on.
- Every golden is byte-identical, all-on and kernel (the PR lists the run).
