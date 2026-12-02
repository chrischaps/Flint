#!/usr/bin/env python3
"""No package named in the kernel's source (epic #1548's gate, #1560).

The kernel is every crate `packages/engine/package.toml` lists under
`[provides] crates` (#1591; the launchers, `crates/flint-player/src` and
`crates/flint-cli/src`, alone before it): a package joins it through its
manifest (ADR 0137 section 5) or a point the kernel declares, never by
name. This fails on each way the source can name one:

  1. a Cargo feature gate, `feature = "<f>"` for any `<f>` a manifest's
     `[build] features` lists, in code or test code (a `cfg`, a `cfg_attr`,
     a `cfg!`): the way Phase 1's moves came undone (#1330);
  2. a path through a package's crate (`flint_living::...`, `use
     flint_music`), for any crate a manifest's `[provides] crates` lists,
     outside test code. Tests may name a package's crate: they run where a
     launcher lists it (the dev-dependencies, #1558, #1559);
  3. a string literal that is a package's name, `"living"`, outside test
     code (#1585 in the player, #1595 the CLI, #1591 every kernel crate):
     it builds without the package, but it is still the kernel knowing one
     by name (`registry.has("living")`, a policy, a flag's owner, the
     package a scan credits, a scene table's rule). What the kernel says or
     takes of a package comes from its manifest or its registration.

  4. in the renderer, flint-render (Phase 4a's gate, #1746, epic #1734):
     a package's name as a word of any name in its crate at all, outside
     test code: a file or folder under `src/` (`ocean.rs`, `ocean/`,
     `ocean_shader.wgsl`), an identifier of its Rust (`OceanPipeline`,
     `mod ocean`, `grass_time`, `Draw::Particles`) or its WGSL (`fn
     ocean_wave`), and a Cargo feature of its own (`[features] ocean`).
     Phase 4a moved every feature's render half into its package, on the
     seam (ADR 0141); what is moved back is found under its own name,
     whether or not it names the package's crate or feature. A word is a
     part of a snake_case or CamelCase name, in the package's name or its
     singular or plural (`sprite`, `sprites`; `first_person`). What is still
     named is RENDERER_WORDS, each identifier by its file with the reason,
     and one that matches nothing fails, as for EXCEPTIONS.

  5. in the renderer's style passes (STYLE_PASSES: the style mask, its
     veil, the style albedo, the style bounds and the fog veil; #1911, epic
     #1909): a reach past the answers outside test code (STYLE_PASS_REACHES:
     a `Draw::` variant, a payload type, an item's `.draw`, `.answers`,
     `self.pipelines`, `main_pipe`). They redraw every kind's draws, and ask
     each one what it answers (`scene_renderer/answers.rs`, ADR 0141
     section 3), so the style frame names no kind and the styles can leave
     it. A listed file that is gone fails too.

  6. in a render feature's shaders (every `.wgsl` under a package crate's
     `src/render/`, the feature's half; #1914, epic #1909): a name of the
     style frame's fragment contract (FRAME_PIECES: every `fn` that
     `coverage.wgsl`, `albedo.wgsl` and `fog_veil.wgsl` declare, the veils'
     and the albedo's stages and texels), declared or called, or `style` or
     `veil` as a word of any name. A feature answers `coverage_of`, `light_coverage_of`
     (and `albedo_of`) and composes `wgsl::COVERAGE` (and `wgsl::ALBEDO`),
     whose stages draw the veils and the albedo from those answers, so what a
     veil or albedo pixel means is written once, and the core's meshes speak
     the same contract. A listed piece that is gone fails too.

  7. in the kernel, a built-in style (Phase 4b's gate, #1917, epic #1909,
     ADR 0143): every style a package gives a table (its manifest's
     `[provides] fields` under `post_process.styles.`), the per-entity
     component of a package with styles and every look a package keeps
     (`packages/<p>/styles/*.look.toml`), read off the packages. In
     flint-render, such a name as a word of any name outside test code, as
     rule 4 reads a package's (a name rule 4 already reads as a package's
     is its); STYLE_WORDS excuses what stays, by file and identifier, with
     why (`matrix`, a camera's; `palette`, the kernel's palettes). In every
     kernel crate, a string literal that is one, outside test code, as rule
     3 reads a package's name (the `"style"` EXCEPTIONS). And no list of
     styles stays in the kernel: `register_styles!` lists the frame's two
     views (FRAME_VIEWS) and nothing else, and no kernel crate compiles in a
     look (`include_str!` of a `.look.toml`).

  8. in every kernel crate, a string literal that is the name of a
     component in HELD_COMPONENTS, outside test code (#1688): a package's
     component the kernel has stopped naming. Its readers spell it from the
     package's crate (`flint_physics::components::COLLIDER`), and what the
     scene pass says of it is the package's schema's `[component.<name>.
     scene]` rules. Each listed name must be a component a manifest
     provides, and the list only grows; what is the same word but not the
     component is an EXCEPTIONS entry, (crate, "component", name, file).

Comments are not read, nor are string literals for (2) and (4). A word
inside a longer string (`"[procgen] ..."`) is not (3): only a literal that
is the name. The kernel's own name, `engine`, is its own.

The packages are read from packages/*/package.toml, so a new package is
held with no edit here. What is still named on purpose is EXCEPTIONS, each
with the issue that takes it out; an exception that matches nothing fails
too, so the list only shrinks.

  python3 scripts/package-names-check.py        (scripts/ci.sh runs it)

Standard library only (tomllib: Python 3.11).
"""

import re
import sys
import tomllib
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent


def kernel_crates():
    """Each crate the engine manifest provides, by name: its `src/`. A crate
    the manifest names that has no `crates/<name>/src` fails, so the check
    never shrinks in silence."""
    with open(REPO / "packages/engine/package.toml", "rb") as f:
        listed = tomllib.load(f)["provides"]["crates"]
    return {name: f"crates/{name}/src" for name in listed}


# (crate, "feature" | "crate" | "string" | "style", name): why it is still
# there. A "string" or "style" exception may name a file, (crate, "string",
# name, file): only that file's literal is excused.
EXCEPTIONS = {
    # Rule 8 (#1688): the word, not physics' component
    ("flint-render", "component", "collider", "crates/flint-render/src/scene_renderer/splines.rs"): "a "
    "`spline_mesh`'s own `collider` field (whether its sweep is a static trimesh), the "
    "kernel's spline component's, not physics' `collider` component",
    # Rule 7 (#1917): a kernel string that is a built-in style's name but
    # not the style. `palette` is the palette-style package's style and the
    # kernel's palettes' word (ADR 0143 decision 1: they stay the frame's)
    ("flint-core", "style", "palette", "crates/flint-core/src/project/assets.rs"): "the "
    "palettes asset kind's noun (`AssetKind::Palettes`, `.palette.toml` files under "
    "`palettes/`): the kernel's palettes, which the ascii and palette-style packages read",
    ("flint-render", "style", "palette", "crates/flint-render/src/style_swatch.rs"): "the "
    "test-support toy's `palette` option and colour mode (#1982: ASCII's settings, over the "
    "kernel's `palette_choices`), a style the kernel's tests draw with, not the palette style",
    ("flint-cli", "style", "palette", "crates/flint-cli/src/commands/render_retired.rs"): "the "
    "retired `--ascii-palette` flag's row (#1144): ASCII's colour mode `palette`, not the "
    "palette style, in a table kept as its message is (ADR 0143 decision 4)",
    # The contour package (#1916, ADR 0143): a kernel string that is the
    # word, not the package (pencil's own `contour` key left with it, #1980)
    ("flint-cli", "string", "contour", "crates/flint-cli/src/commands/render_retired.rs"): "the "
    "retired `--contour*` flags' table (#1144), each old flag with the `--style contour:..` "
    "words it is now: a retired flag is a message naming its replacement, kept as it is "
    "(ADR 0143 decision 4), for as long as the message is",
    ("flint-cli", "string", "ascii", "crates/flint-cli/src/commands/render_retired.rs"): "the "
    "retired `--ascii-*` flags' table (#1144), each old flag with the `--style ascii:..` "
    "words it is now: a retired flag is a message naming its replacement, kept as it is "
    "(ADR 0143 decision 4), for as long as the message is",
    ("flint-cli", "string", "kuwahara", "crates/flint-cli/src/commands/render_retired.rs"): "the "
    "retired `--kuwahara-*` flags' table (#1144), each old flag with the `--style "
    "kuwahara:..` words it is now, kept as contour's are (ADR 0143 decision 4, #1957)",
    ("flint-core", "string", "particles", "crates/flint-core/src/project/assets.rs"): "the "
    "asset search's `particles/` folder and the `particles` kind (`AssetKind::Particles`, "
    "`ParticleTextures`): the folder a project keeps its effects and their textures in, "
    "as `models/` and `sprites/` are, which the kernel's one resolver searches (ADR 0114), "
    "not the package's name (#1622)",
    ("flint-cli", "string", "particles", "crates/flint-cli/src/check/references.rs"): "the "
    "asset folders `flint check` looks for a reference under, the resolver's `particles/` "
    "among them (ADR 0114), not the package's name (#1622)",
    ("flint-core", "string", "particles", "crates/flint-core/src/load_report.rs"): "the load "
    "report's `particles` row, the stage of a scene's bring-up the particles package's "
    "builder times (`NoteKind::ParticleLoad`), named for what is loaded there as `models` "
    "and `scripts` are (#1622)",
    ("flint-core", "string", "animation", "crates/flint-core/src/load_report.rs"): "the "
    "load report's `animation` row, the kernel's stage of a scene's bring-up that the "
    "animation package's builder times (`NoteKind::AnimationLoad`), named for what is "
    "loaded there as `models` and `scripts` are",
    ("flint-package", "string", "animation", "crates/flint-package/src/stage.rs"): "the "
    "label of `Stage::Animation` (after the animation, the pose and the particles), a "
    "kernel stage every package may hear, which a profiler scope names",
    ("flint-player", "string", "music", "crates/flint-player/src/logging.rs"): "a log "
    "target the engine's warnings are counted under (`flint_target`), as `load` and "
    "`perf` are: the music package logs as `music`, and so did the player before it",
    ("flint-core", "string", "terrain", "crates/flint-core/src/components.rs"): "the "
    "`terrain` component's name (`components::TERRAIN`), the one spelling the kernel's "
    "readers of a terrain use: frame replay's fresh-only note, the scene check's "
    "lone-collider rule, the CLI's asset fields. The component is the terrain package's "
    "(#1623), and so is its GPU half since #1740 (ADR 0141); #1680 takes the rest",
    ("flint-core", "string", "sprite", "crates/flint-core/src/components.rs"): "the "
    "`sprite` component's name (`components::SPRITE`), the one spelling the kernel's "
    "readers of a sprite's `texture` use (the renderer's texture loads, the player's late "
    "and missing textures, `flint check`'s asset fields) and the packages that read its "
    "size or rect (physics, flipbook). The component and its drawing are the sprite "
    "package's (#1665); #1852 takes the kernel's reads out",
    ("flint-cli", "string", "terrain", "crates/flint-cli/src/check/references.rs"): "a "
    "folder the reference check looks a bare file name up in (`ASSET_DIRS`), where "
    "projects keep their heightmaps: a folder name, not the package",
    # The frame's fixed-step part is named `physics` wherever the kernel
    # times or labels it, whichever package steps in it (#1617): the word,
    # not the package
    ("flint-player", "string", "physics", "crates/flint-player/src/player_app/perf.rs"): "the "
    "frame's `physics` phase (the fixed steps and the eye), as the perf line and the frame "
    "history have always named it",
    ("flint-package", "string", "physics", "crates/flint-package/src/stage.rs"): "`Stage::Physics`'s "
    "label, the stage after the fixed steps, which a profiler scope's detail names",
    ("flint-package", "string", "physics", "crates/flint-package/src/hud.rs"): "the frame graph's "
    "`physics` band, the frame's fixed-step phase",
    ("flint-cli", "string", "physics", "crates/flint-cli/src/commands/frame/open/timing.rs"): "a "
    "capture's `physics` phase, read into the frame graph's band",
    ("flint-cli", "string", "physics", "crates/flint-cli/src/commands/trace/profile.rs"): "a "
    "trace's `physics::*` scopes, banded with the frame's fixed-step phase",
    ("flint-core", "string", "physics", "crates/flint-core/src/load_report.rs"): "the load "
    "report's `physics` row (`NoteKind::PhysicsBuild`'s stage), which the package's build notes",
    ("flint-core", "string", "physics", "crates/flint-core/src/project.rs"): "the manifest's "
    "`[project.physics] layers`, a game's own collision layers, which `flint check` reads in "
    "every build",
    ("flint-runtime", "string", "physics", "crates/flint-runtime/src/state.rs"): "the `physics` "
    "policy name, kept as a constant of the name (ADR 0138 decision 7): a game state that names "
    "it registers in every build",
    # `panels` is the F3/F4 debug panels' word as well as comic panels'
    # package (#1739): the kernel's own panels, and a frame's views
    ("flint-player", "string", "panels", "crates/flint-player/src/player_app/debug_keys.rs"): "the "
    "`panels` debug key action (F3, the debug HUD's panels), the name a game's "
    "`[debug_keys]` rebinds, not the comic panels package",
    ("flint-cli", "string", "panels", "crates/flint-cli/src/commands/frame/show.rs"): "the "
    "`panels` key of `flint frame show --json`, a frame description's views "
    "(`FrameDescription::panels`, ADR 0126's format): the kernel's description of any "
    "view composer's views, not the package",
    # `audio` is a kind of asset as well as a package (#1619): the files a
    # scene finds under `audio/`, which the kernel's asset search, `flint
    # asset`, `flint check` and `flint bundle` know whatever the build has
    ("flint-core", "string", "audio", "crates/flint-core/src/project/assets.rs"): "the "
    "`audio` asset kind and its `audio/` folder (`AssetKind::Audio`), which the "
    "project's one asset search resolves in any build, as it does `models`",
    ("flint-core", "string", "audio", "crates/flint-core/src/load_report.rs"): "the "
    "load report's `audio` row, the scene's sounds loading (`NoteKind::AudioLoad`, "
    "the audio package's builder times it), named for what is loaded as `models` is",
    ("flint-cli", "string", "audio", "crates/flint-cli/src/check/references.rs"): "the "
    "`audio/` folder among the asset folders `flint check` reads a reference from",
    ("flint-cli", "string", "audio", "crates/flint-cli/src/commands/asset.rs"): "the "
    "`audio` asset type of the asset catalog (`flint asset list --type audio`)",
    ("flint-cli", "string", "audio", "crates/flint-cli/src/commands/bundle.rs"): "the "
    "late bundle part `flint bundle` makes of a game's sound files (`<game>.audio."
    "flintpack`, #98): a part of the bundle, named for the files in it",
}


# Rule 4: the renderer, which Phase 4a emptied of features (#1746).
# Rule 8 (#1688): a package's component the kernel names nowhere, each with
# the issue that took it out. A name here must be one a manifest's
# `[provides] components` lists; the list only grows.
HELD_COMPONENTS = {
    "collider": "#1688: the scene pass's needs and layers are collider.toml's own rules",
    "rigidbody": "#1688: read through flint_physics::components",
    "character_controller": "#1688: second-player is character_controller.toml's own rule",
}

RENDERER = "flint-render"

# (file, package): (the identifiers excused there, why). Each identifier of
# the set must still be found in that file, and no other word of that
# package may be: a new one is a new reason.
_BILLBOARD = (
    "the billboard, the kernel's draw kind (#1665 left it in the core: the style "
    "mask, the veils and the selection outline draw it), whose instance still carries "
    "its old name: the sprite package reads the `sprite` component and hands the "
    "core a billboard (`EntityCx::billboard`)"
)
_BAND_2D = (
    "`Band::Sprites` / `Stage::Sprites`, the core's band for 2D draws between the "
    "opaque and blended ones (ADR 0141 decision 16), which any package's layered "
    "2D joins: the core's order, not the package"
)
_VIEWS = (
    "a frame description's `panels`, its views (`PanelDescription`, ADR 0126's "
    "format): what any view composer splits a frame into, as the CLI's `frame show` "
    "exception says, not the comic panels package"
)
_LEGACY = (
    "a field of `FrameInputsState` a capture made before Phase 4a wrote: the "
    "package's feature reads it from such a capture (`InputSection::Legacy`), and "
    "it is written empty since, so old captures still replay"
)
RENDERER_WORDS = {
    **{
        (f"crates/flint-render/src/{file}", "sprite"): (set(idents), _BILLBOARD)
        for file, idents in {
            "billboard_pipeline.rs": ["SpriteInstance", "sprite", "sprite_bounds", "sprite_buffer"],
            "billboard_shader.wgsl": ["SpriteInstance", "sprite", "sprite_sampler", "sprite_texture"],
            "selection_mask_billboard.wgsl": [
                "SpriteInstance", "sprite", "sprite_sampler", "sprite_texture",
            ],
            "style_mask_billboard.wgsl": [
                "SpriteInstance", "sprite", "sprite_alpha", "sprite_sampler", "sprite_texture",
            ],
            "scene_renderer/extract.rs": [
                "SpriteInstance", "sprite_bounds", "sprite_buffer", "sprite_instance",
            ],
        }.items()
    },
    **{
        (f"crates/flint-render/src/{file}", "sprite"): ({"Sprites"}, _BAND_2D)
        for file in [
            "feature.rs", "scene_renderer/draw_list.rs", "scene_renderer/features.rs",
            "scene_renderer/render_passes.rs",
        ]
    },
    ("crates/flint-render/src/model_loader.rs", "sprite"): (
        {"SPRITE", "sprite_texture"},
        "the core's load of a `sprite`'s texture by name, with the models' textures "
        "(the flint-core `sprite` exception above); #1852 takes it out",
    ),
    ("crates/flint-render/src/frame_capture.rs", "panels"): (
        {"PanelDescription", "panel", "panels"}, _VIEWS,
    ),
    ("crates/flint-render/src/scene_renderer/describe.rs", "panels"): (
        {"PanelDescription", "panels"}, _VIEWS,
    ),
    ("crates/flint-render/src/scene_renderer/views.rs", "panels"): ({"panels"}, _VIEWS),
    ("crates/flint-render/src/stylize/component_schema.rs", "panels"): (
        {"panel"},
        "`ComponentSchema::panel`, flint-schema's editor panel a component's fields "
        "show in, which a style's per-entity schema leaves `None`",
    ),
    ("crates/flint-render/src/stylize/reveal.rs", "panels"): (
        {"Panel"},
        "`RevealShape::Panel`, a style reveal's shape (a rectangle opening to the "
        "frame's edges): stylize's word, which leaves with stylize in Phase 4b",
    ),
    ("crates/flint-render/src/camera.rs", "first-person"): (
        {"FirstPerson", "update_first_person"},
        "`CameraMode::FirstPerson`, the kernel camera's mode (a view from a point, "
        "looking): the first-person package's walker drives it, as a game's script can",
    ),
    ("crates/flint-render/src/frame_replay.rs", "first-person"): (
        {"FirstPerson"}, "a capture's camera mode, `CameraMode::FirstPerson` read and written",
    ),
    ("crates/flint-render/src/model_loader.rs", "animation"): (
        {"has_animations", "has_node_animations"},
        "whether a glTF file carries animations: the file format's word, which the "
        "loader reports, not the package",
    ),
    ("crates/flint-render/src/frame_replay.rs", "grass"): (
        {"grass_benders", "grass_time", "grass_wooze"}, _LEGACY,
    ),
    ("crates/flint-render/src/frame_replay.rs", "ocean"): (
        {"OceanTintState", "ocean_tint"}, _LEGACY,
    ),
    ("crates/flint-render/src/frame_replay.rs", "particles"): ({"particles"}, _LEGACY),
    # The ascii package (#1982, ADR 0143 decision 2): the character range a
    # TTF atlas takes, the printable ASCII, is the glyph atlas's (ASCII's and
    # the sprite package's text's), not the style
    ("crates/flint-render/src/glyph_atlas/mod.rs", "ascii"): (
        {"printable_ascii"},
        "the printable ASCII range a TTF glyph atlas takes (#935), not the ASCII style",
    ),
    ("crates/flint-render/src/glyph_atlas/set.rs", "ascii"): (
        {"printable_ascii"},
        "the printable ASCII range a TTF glyph atlas takes (#935), not the ASCII style",
    ),
    # The invert package (#1915, ADR 0143 decision 2): the word is the
    # frame's too, for two things that are not the style
    ("crates/flint-render/src/glyph_atlas/mod.rs", "invert"): (
        {"invert"},
        "a grid image's coverage read inverted (`invert: bool`, dark glyphs on a light "
        "sheet), the glyph atlas's, which ASCII and the sprite package's text share",
    ),
    ("crates/flint-render/src/glyph_atlas/set.rs", "invert"): (
        {"invert"},
        "a glyph set's `invert` key for a grid image (dark glyphs on a light sheet), "
        "the glyph atlas's, not the style",
    ),
    ("crates/flint-render/src/stylize/reveal.rs", "invert"): (
        {"invert"},
        "a reveal's `reveal_invert` (#1180: the style kept outside the region), every "
        "style's reveal, the frame's, not the invert style",
    ),
}


def manifests():
    features, crates, names = {}, {}, set()
    for file in sorted((REPO / "packages").glob("*/package.toml")):
        with open(file, "rb") as f:
            table = tomllib.load(f)
        name = table["package"]["name"]
        for feature in table.get("build", {}).get("features", []):
            features[feature] = name
        if table["package"].get("tier") == "kernel":
            continue
        names.add(name)
        for krate in table.get("provides", {}).get("crates", []):
            crates[krate] = name
    return features, crates, names


def provided_components():
    """Each component a package's manifest provides, by name: its package."""
    owners = {}
    for file in sorted((REPO / "packages").glob("*/package.toml")):
        with open(file, "rb") as f:
            table = tomllib.load(f)
        if table["package"].get("tier") == "kernel":
            continue
        for component in table.get("provides", {}).get("components", []):
            owners[component] = table["package"]["name"]
    return owners


# --- reading Rust well enough --------------------------------------------


def blank(text, keep_strings):
    """`text` with comments (and, unless kept, string and char literals)
    replaced by spaces, newlines kept, so offsets and lines still match."""
    out = list(text)
    i, n = 0, len(text)

    def wipe(a, b):
        for k in range(a, b):
            if out[k] != "\n":
                out[k] = " "

    while i < n:
        c = text[i]
        if text.startswith("//", i):
            j = text.find("\n", i)
            j = n if j < 0 else j
            wipe(i, j)
            i = j
        elif text.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif text.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            wipe(i, j)
            i = j
        elif re.match(r'b?r(#*)"', text[i:i + 8]) and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            m = re.match(r'b?r(#*)"', text[i:])
            end = '"' + m.group(1)
            j = text.find(end, i + m.end())
            j = n if j < 0 else j + len(end)
            if not keep_strings:
                wipe(i + 1, j - 1)
            i = j
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            if not keep_strings:
                wipe(i + 1, j)
            i = j + 1
        elif c == "'":
            # A char literal ('a', '\n', '\u{..}'), else a lifetime
            m = re.match(r"'(\\u\{[0-9a-fA-F]+\}|\\.|[^\\'])'", text[i:])
            if m:
                if not keep_strings:
                    wipe(i + 1, i + m.end() - 1)
                i += m.end()
            else:
                i += 1
        else:
            i += 1
    return "".join(out)


_BLANKED = {}


def blanked(file, keep_strings):
    """`blank` of a file's text, once a run for each (file, keep_strings):
    rule 4 and the module walk read the files the main walk reads."""
    key = (Path(file).resolve(), keep_strings)
    if key not in _BLANKED:
        _BLANKED[key] = blank(Path(file).read_text(encoding="utf-8"), keep_strings)
    return _BLANKED[key]


def item_end(code, at):
    """Where the item starting at `at` ends: its matching `}` or its `;`."""
    depth, i = 0, at
    while i < len(code):
        c = code[i]
        if c == "{":
            depth += 1
        elif c == "}":
            depth -= 1
            if depth == 0:
                return i + 1
        elif c == ";" and depth == 0:
            return i + 1
        i += 1
    return len(code)


TEST_ATTR = re.compile(r"#\[cfg\((?:all\()?test\b[^\]]*\]")


def test_regions(code):
    """(start, end) of each item under `#[cfg(test)]`."""
    regions = []
    for m in TEST_ATTR.finditer(code):
        # The item after this attribute and any others stacked on it
        i = m.end()
        while True:
            nxt = re.match(r"\s*#\[[^\]]*\]", code[i:])
            if not nxt:
                break
            i += nxt.end()
        regions.append((m.start(), item_end(code, i)))
    return regions


def child_modules(code, file):
    """Each `mod x;` of a file: (name, its file, declared under cfg(test))."""
    regions = test_regions(blanked(file, keep_strings=False))
    kept = blanked(file, keep_strings=True)
    out = []
    for m in re.finditer(r"((?:#\[[^\]]*\]\s*)*)(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;", kept):
        attrs, name = m.group(1), m.group(2)
        here = file.parent
        if file.name not in ("lib.rs", "main.rs", "mod.rs"):
            here = here / file.stem
        path = re.search(r'#\[path\s*=\s*"([^"]+)"\]', attrs)
        if path:
            candidates = [file.parent / path.group(1)]
        else:
            candidates = [here / f"{name}.rs", here / name / "mod.rs"]
        found = next((c for c in candidates if c.is_file()), None)
        in_test = bool(TEST_ATTR.search(attrs)) or any(a <= m.start() < b for a, b in regions)
        if found:
            out.append((found.resolve(), in_test))
    return out


def test_files(src):
    """Every file under `src` that is test code: a module declared under
    `#[cfg(test)]`, a file starting `#![cfg(test)]`, and their children."""
    roots = [src / "lib.rs", src / "main.rs", *sorted((src / "bin").glob("*.rs"))]
    test, seen = set(), set()
    queue = [(r.resolve(), False) for r in roots if r.is_file()]
    while queue:
        file, in_test = queue.pop()
        if (file, in_test) in seen:
            continue
        seen.add((file, in_test))
        code = file.read_text(encoding="utf-8")
        if re.match(r"\s*(//[^\n]*\n\s*)*#!\[cfg\(test\)\]", code):
            in_test = True
        if in_test:
            test.add(file)
        for child, child_test in child_modules(code, file):
            queue.append((child, in_test or child_test))
    return test


# --- rule 4: the renderer names no feature ----------------------------------


def package_words(names):
    """Each package's name as words, `("first", "person")`, mapped to the
    package; a one-word name also as its singular and plural."""
    forms = {}
    for name in names:
        words = tuple(name.split("-"))
        forms[words] = name
        if len(words) == 1:
            forms[(name.removesuffix("s"),)] = name
            forms[(name + "s",)] = name
    return forms


def words(ident):
    """`OceanTintState` -> ocean, tint, state; `grass_time` -> grass, time."""
    out = []
    for part in ident.split("_"):
        out += [w.lower() for w in re.findall(r"[A-Z]+(?![a-z])|[A-Z]?[a-z0-9]+", part)]
    return out


def package_in(ident, forms, seen={}):
    """The package whose name is a word (or run of words) of `ident`.
    Memoised, by forms (rule 4's packages, rule 7's styles): an identifier
    is met thousands of times."""
    seen = seen.setdefault(id(forms), {})
    if ident not in seen:
        w = words(ident)
        seen[ident] = next(
            (
                name
                for i in range(len(w))
                for form, name in forms.items()
                if form[0] == w[i] and tuple(w[i:i + len(form)]) == form
            ),
            None,
        )
    return seen[ident]


IDENT = re.compile(r"\b[A-Za-z_][A-Za-z0-9_]*\b")

# Rust's own words (ADR 0143 decision 2, #1982): the standard library's
# `ascii` methods on `str`, `char` and `u8` are not the renderer naming the
# ascii package. One list for every file, of names std defines; rule 4
# passes over them as it passes over comments.
RUST_WORDS = {
    "is_ascii", "as_ascii", "escape_ascii",
    "to_ascii_lowercase", "to_ascii_uppercase", "eq_ignore_ascii_case",
    "make_ascii_lowercase", "make_ascii_uppercase",
    "is_ascii_alphabetic", "is_ascii_alphanumeric", "is_ascii_digit",
    "is_ascii_hexdigit", "is_ascii_lowercase", "is_ascii_uppercase",
    "is_ascii_whitespace", "is_ascii_punctuation", "is_ascii_graphic",
    "is_ascii_control", "is_ascii_octdigit",
}


def renderer_words(forms, skip=None):
    """{(file, package): {identifier: [file:line]}} over flint-render: its
    `src/` files' and folders' names, its Rust outside test code and its
    WGSL (comments not read, nor strings), and its Cargo features. An
    identifier `skip` says is another rule's is passed over."""
    root = REPO / "crates" / RENDERER
    src = root / "src"
    found = {}

    def note(file, at_line, ident):
        if ident in RUST_WORDS or (skip and skip(ident)):
            return
        name = package_in(ident, forms)
        if name:
            shown = file.relative_to(REPO).as_posix()
            found.setdefault((shown, name), {}).setdefault(ident, []).append(
                f"{shown}:{at_line}"
            )

    for path in sorted(src.rglob("*")):
        note(path, 0, path.stem if path.is_file() else path.name)
    tests = test_files(src)
    for file in sorted([*src.rglob("*.rs"), *src.rglob("*.wgsl")]):
        if file.resolve() in tests:
            continue
        bare = blanked(file, keep_strings=False)
        regions = test_regions(bare) if file.suffix == ".rs" else []
        for m in IDENT.finditer(bare):
            if any(a <= m.start() < b for a, b in regions):
                continue
            note(file, bare.count("\n", 0, m.start()) + 1, m.group(0))
    with open(root / "Cargo.toml", "rb") as f:
        for feature in tomllib.load(f).get("features", {}):
            note(root / "Cargo.toml", 0, feature)
    return found


def renderer_failures(names):
    found = renderer_words(package_words(names))
    failures = []
    for (shown, name), idents in sorted(found.items()):
        excused, _why = RENDERER_WORDS.get((shown, name), (set(), ""))
        named = {i: at for i, at in idents.items() if i not in excused}
        if named:
            places = [f"`{i}` at {', '.join(a.removesuffix(':0') for a in at[:3])}" for i, at in named.items()]
            failures.append(
                f"{shown} names the `{name}` package, in {RENDERER} (#1746): "
                + "; ".join(places[:5])
                + (f" and {len(places) - 5} more" if len(places) > 5 else "")
                + f". A feature's render half is its package's, on the render-feature seam "
                f"(ADR 0141): move it to packages/{name}/, or, if the word isn't the package, "
                f"rename it or add it to RENDERER_WORDS with why"
            )
    for (shown, name), (excused, why) in RENDERER_WORDS.items():
        gone = sorted(i for i in excused if i not in found.get((shown, name), {}))
        if gone:
            failures.append(
                f"RENDERER_WORDS excuses {', '.join(f'`{i}`' for i in gone)} in {shown} "
                f"({why}), which matches nothing now: take it out of "
                f"scripts/package-names-check.py"
            )
    held = sum(len(excused) for excused, _ in RENDERER_WORDS.values())
    return failures, held


# --- rule 5: the style passes read the answers ------------------------------

# The files of the passes that redraw other kinds' draws (#1911, epic #1909):
# they ask each item through `SceneRenderer::answers`
# (`scene_renderer/answers.rs`), never its kind's payload or pipelines.
STYLE_PASSES = {
    "crates/flint-render/src/scene_renderer/style_mask.rs": "the style mask, its veil, "
    "the style albedo and the style bounds",
    "crates/flint-render/src/scene_renderer/fog_veil.rs": "the fog veil",
}

# What reaches past the answers into a kind, and what it is.
STYLE_PASS_REACHES = [
    (re.compile(r"\bDraw\s*::"), "a `Draw` variant, a kind's payload"),
    (re.compile(r"\b\w*DrawCall\b|\bFeatureDraw\b"), "a kind's payload type"),
    (re.compile(r"\.\s*draw\b(?!\s*\()"), "an item's `draw`, its kind's payload"),
    (
        re.compile(r"\.\s*answers\b(?!\s*\()"),
        "a kind's `KindAnswers`, read past `SceneRenderer::answers`",
    ),
    (re.compile(r"\bself\s*\.\s*pipelines\b"), "the scene's pipelines, where each kind's are"),
    (re.compile(r"\b(?:main_pipe|MainPipe)\b"), "the main pass's pipeline for a kind"),
]


def style_pass_failures():
    """Each reach past the answers in a style pass's file, outside test
    code (comments and strings are not read); and a listed file that is
    gone, so the rule never shrinks in silence."""
    failures = []
    for shown, what in STYLE_PASSES.items():
        file = REPO / shown
        if not file.is_file():
            failures.append(
                f"STYLE_PASSES lists {shown} ({what}), which is gone: list the file its "
                f"passes moved to in scripts/package-names-check.py"
            )
            continue
        bare = blanked(file, keep_strings=False)
        regions = test_regions(bare)
        for pattern, reach in STYLE_PASS_REACHES:
            for m in pattern.finditer(bare):
                if any(a <= m.start() < b for a, b in regions):
                    continue
                line = bare.count("\n", 0, m.start()) + 1
                failures.append(
                    f"{shown}:{line} ({what}) reaches past the answers (#1911): "
                    f"`{m.group(0)}`, {reach}. A style pass asks an item what it "
                    f"answers (`self.answers(item)`, ADR 0141 section 3); an answer "
                    f"a pass lacks goes in scene_renderer/answers.rs"
                )
    return failures


# --- rule 6: a feature's shader names no part of the style frame ------------

# The style frame's fragment contract (#1914, epic #1909, ADR 0141 section
# 7): the pieces whose stages draw every kind's veils and albedo from the
# answers its module gives (`coverage_of`, `light_coverage_of`, `albedo_of`).
FRAME_PIECES = {
    "crates/flint-render/src/coverage.wgsl": "wgsl::COVERAGE, the veils' stages",
    "crates/flint-render/src/albedo.wgsl": "wgsl::ALBEDO, the style albedo's stage",
    "crates/flint-render/src/fog_veil.wgsl": "wgsl::FOG_VEIL, the fog veil's texels",
}

# The frame's words: a feature's name with one in is the style frame's or a
# style's (`style_tint`), or a veil stage of its own (`fs_veil_additive`).
FRAME_WORDS = {"style", "styles", "veil", "veils"}

WGSL_FN = re.compile(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)")


def frame_names():
    """{name: the piece declaring it} over FRAME_PIECES, and the failures
    for a piece that is gone."""
    names, failures = {}, []
    for shown, what in FRAME_PIECES.items():
        file = REPO / shown
        if not file.is_file():
            failures.append(
                f"FRAME_PIECES lists {shown} ({what}), which is gone: list the file the "
                f"frame's stages moved to in scripts/package-names-check.py"
            )
            continue
        for m in WGSL_FN.finditer(blanked(file, keep_strings=False)):
            names[m.group(1)] = what
    return names, failures


def feature_shaders():
    """Every render feature's WGSL: the `.wgsl` files under a package
    crate's `src/render/`."""
    return sorted((REPO / "packages").glob("*/crates/*/src/render/**/*.wgsl"))


def feature_shader_failures():
    """Each name of the style frame in a render feature's shader (comments
    are not read): a stage or texel of its pieces, or the frame's word."""
    names, failures = frame_names()
    for file in feature_shaders():
        shown = file.relative_to(REPO).as_posix()
        bare = blanked(file, keep_strings=False)
        for m in IDENT.finditer(bare):
            ident = m.group(0)
            if ident in names:
                why = f"a stage or texel of {names[ident]}"
            elif FRAME_WORDS & set(words(ident)):
                why = "a word of the style frame's (a style, or a veil stage of its own)"
            else:
                continue
            line = bare.count("\n", 0, m.start()) + 1
            failures.append(
                f"{shown}:{line} names the style frame (#1914): `{ident}`, {why}. A "
                f"feature's shader answers `coverage_of` / `light_coverage_of` (and "
                f"`albedo_of`) and composes wgsl::COVERAGE (and wgsl::ALBEDO), whose "
                f"stages draw its veils and albedo (ADR 0141 section 7)"
            )
    return failures


# --- rule 7: the kernel names no built-in style -----------------------------

# The style frame's own styles (ADR 0143 decision 4, #1982): the two views
# `register_styles!` lists. Every other built-in is a package's, registered
# on the Package API (decision 5).
FRAME_VIEWS = {"mask_view", "edges_view"}
STYLE_MODULES = "crates/flint-render/src/stylize/mod.rs"
STYLE_TABLE = "post_process.styles."
LOOK_INCLUDE = re.compile(r'include_(?:str|bytes)!\s*\(\s*"([^"]*\.look\.toml)"')
STYLE_STRING = re.compile(r'(?<![\w#])"([a-z][a-z0-9_-]*)"')


def built_in_styles():
    """{name: [(package, what)]}: each style a package's manifest gives a
    table (`[provides] fields` under `post_process.styles.`), the components
    of a package that has styles (each its per-entity one) and each look a
    package keeps (`packages/<p>/styles/*.look.toml`). Read off the
    packages, so a new family is held with no edit here."""
    out = {}
    for file in sorted((REPO / "packages").glob("*/package.toml")):
        with open(file, "rb") as f:
            table = tomllib.load(f)
        package = table["package"]["name"]
        provides = table.get("provides", {})
        styles = [
            x.removeprefix(STYLE_TABLE)
            for x in provides.get("fields", [])
            if x.startswith(STYLE_TABLE) and "*" not in x and "." not in x.removeprefix(STYLE_TABLE)
        ]
        for name in styles:
            out.setdefault(name, []).append((package, "style"))
        if styles:
            for name in provides.get("components", []):
                out.setdefault(name, []).append((package, "style component"))
        for look in sorted((file.parent / "styles").glob("*.look.toml")):
            out.setdefault(look.name.removesuffix(".look.toml"), []).append((package, "look"))
    return out


def home(owners):
    """The package a name's code goes to: its style's, else the first."""
    return next((p for p, what in owners if what == "style"), owners[0][0])


def whose(owners):
    """`the `reality` package's style and the `ascii` package's look`."""
    return " and ".join(f"the `{p}` package's {what}" for p, what in owners)


# (file, style): (the identifiers excused there, why), as RENDERER_WORDS.
_MATRIX = (
    "a 4x4 matrix (a camera's, a model's, a light's, a bone's): linear algebra's word "
    "for what the renderer multiplies, not the `matrix` style (the reality package's) "
    "or look (the ascii package's)"
)
_PALETTE = (
    "the kernel's palettes (`palette.rs`, `palette.wgsl`, the prelude's `PALETTE`: the "
    "colour lists the ascii and palette-style packages and the toy read, ADR 0143 "
    "decision 1), not the `palette` style, which is the palette-style package's"
)
STYLE_WORDS = {
    **{
        (f"crates/flint-render/src/{file}", "matrix"): (set(idents), _MATRIX)
        for file, idents in {
            "camera.rs": [
                "inverse_projection_matrix", "inverse_view_projection_matrix",
                "orthographic_matrix", "perspective_matrix", "projection_matrix",
                "view_matrix", "view_projection_matrix",
            ],
            "feature.rs": ["held_matrix", "matrix"],
            "frame_replay.rs": ["BoneMatrix", "HeldMatrix", "matrix"],
            "motion_hold.rs": ["HeldMatrix", "matrix"],
            "postprocess.rs": [
                "inverse_projection_matrix", "inverse_view_projection_matrix", "projection_matrix",
            ],
            "scene_renderer/extract.rs": ["model_matrix"],
            "scene_renderer/features.rs": ["matrix"],
            "scene_renderer/frame.rs": ["identity_matrix", "view_projection_matrix"],
            "scene_renderer/helpers.rs": ["identity_matrix"],
            "scene_renderer/kept_draws.rs": ["matrix"],
            "scene_renderer/lights.rs": ["get_world_matrix", "matrix"],
            "scene_renderer/mod.rs": ["get_world_matrix", "matrix", "model_matrix", "to_matrix"],
            "scene_renderer/render_passes.rs": ["identity_matrix", "inverse_view_projection_matrix"],
            "scene_renderer/sky.rs": ["identity_matrix", "projection_matrix", "view_matrix"],
            "scene_renderer/style_mask.rs": ["view_projection_matrix"],
            "scene_renderer/style_stages.rs": [
                "inverse_view_projection_matrix", "view_projection_matrix",
            ],
            "shadow.rs": ["compute_light_matrix", "light_matrix"],
            "style_mask.rs": ["get_world_matrix", "matrix", "to_matrix"],
        }.items()
    },
    **{
        (f"crates/flint-render/src/{file}", "palette"): (set(idents), _PALETTE)
        for file, idents in {
            "frame_replay.rs": ["PaletteEntry", "PaletteKind"],
            "lib.rs": ["palette"],
            "palette.rs": [
                "PALETTE_SUFFIX", "PALETTE_WGSL", "Palette", "PaletteCache", "PaletteError",
                "PaletteFile", "PaletteMatch", "palette", "palette_choices",
            ],
            "palette.wgsl": ["palette", "palette_ink", "palette_ink_lab"],
            "style_swatch.rs": ["palette", "palette_choices"],
            "stylize/prelude.rs": ["PALETTE", "PALETTE_WGSL", "palette"],
        }.items()
    },
}


def style_word_failures(styles, package_names):
    """Rule 7 in flint-render: a built-in style's, look's or style
    component's name as a word of a name outside test code, past what rule
    4 reads as a package's, and every STYLE_WORDS excuse that matches
    nothing."""
    forms = {tuple(name.split("_")): name for name in styles}
    packages = package_words(package_names)
    found = renderer_words(forms, skip=lambda ident: package_in(ident, packages))
    failures = []
    for (shown, name), idents in sorted(found.items()):
        excused, _why = STYLE_WORDS.get((shown, name), (set(), ""))
        named = {i: at for i, at in idents.items() if i not in excused}
        if named:
            places = [
                f"`{i}` at {', '.join(a.removesuffix(':0') for a in at[:3])}"
                for i, at in named.items()
            ]
            failures.append(
                f"{shown} names `{name}`, {whose(styles[name])}, in {RENDERER} (#1917): "
                + "; ".join(places[:5])
                + (f" and {len(places) - 5} more" if len(places) > 5 else "")
                + ". A built-in style is its family's package's, registered on the Package "
                f"API (ADR 0143): move it to packages/{home(styles[name])}/, or, if the word "
                f"isn't the style, rename it or add it to STYLE_WORDS with why"
            )
    for (shown, name), (excused, why) in STYLE_WORDS.items():
        gone = sorted(i for i in excused if i not in found.get((shown, name), {}))
        if gone:
            failures.append(
                f"STYLE_WORDS excuses {', '.join(f'`{i}`' for i in gone)} in {shown} "
                f"({why}), which matches nothing now: take it out of "
                f"scripts/package-names-check.py"
            )
    return failures, sum(len(excused) for excused, _ in STYLE_WORDS.values())


def style_list_failures(kernel):
    """Rule 7's list: `register_styles!` names the frame's views alone, and
    no kernel crate compiles in a look."""
    failures = []
    file = REPO / STYLE_MODULES
    if not file.is_file():
        return [
            f"{STYLE_MODULES}, where `register_styles!` lists the frame's views, is gone: "
            f"name the file it moved to in scripts/package-names-check.py"
        ]
    bare = blanked(file, keep_strings=False)
    calls = list(re.finditer(r"\bregister_styles!\s*\(([^)]*)\)", bare))
    if len(calls) != 1:
        failures.append(
            f"{STYLE_MODULES} calls `register_styles!` {len(calls)} times; the kernel's "
            f"styles are one list, the frame's views ({', '.join(sorted(FRAME_VIEWS))})"
        )
    else:
        listed = set(IDENT.findall(calls[0].group(1)))
        line = bare.count("\n", 0, calls[0].start()) + 1
        for name in sorted(listed - FRAME_VIEWS):
            failures.append(
                f"{STYLE_MODULES}:{line} registers `{name}` as a built-in style (#1917): the "
                f"kernel's styles are the frame's views ({', '.join(sorted(FRAME_VIEWS))}); a "
                f"style is its package's, registered with `Registry::style` (ADR 0143 decision 5)"
            )
        for name in sorted(FRAME_VIEWS - listed):
            failures.append(
                f"{STYLE_MODULES}:{line} no longer registers `{name}`, a view of the style "
                f"frame's: take it out of FRAME_VIEWS in scripts/package-names-check.py if "
                f"it went on purpose"
            )
    for launcher, src in kernel.items():
        src = REPO / src
        if not src.is_dir():
            continue
        tests = test_files(src)
        for path in sorted(src.rglob("*.rs")):
            if path.resolve() in tests:
                continue
            kept = blanked(path, keep_strings=True)
            regions = test_regions(blanked(path, keep_strings=False))
            for m in LOOK_INCLUDE.finditer(kept):
                if any(a <= m.start() < b for a, b in regions):
                    continue
                shown = path.relative_to(REPO).as_posix()
                failures.append(
                    f"{shown}:{kept.count(chr(10), 0, m.start()) + 1} compiles in a look, "
                    f"`{m.group(1)}` (#1917): the kernel compiles in none; a look is its "
                    f"family's package's (`packages/<p>/styles/`, `Registry::look`)"
                )
    return failures


# --- the check -------------------------------------------------------------


def main():
    features, crates, names = manifests()
    kernel = kernel_crates()
    styles = built_in_styles()
    components = provided_components()
    found = {}  # (crate, kind, name[, file]) -> [file:line]
    failures = [
        f"HELD_COMPONENTS lists `{name}`, which no package's manifest provides: take it out "
        f"of scripts/package-names-check.py, or name the component as its manifest does"
        for name in HELD_COMPONENTS
        if name not in components
    ]
    for launcher, src in kernel.items():
        src = REPO / src
        if not src.is_dir():
            failures.append(
                f"packages/engine/package.toml lists {launcher}, which has no {kernel[launcher]}"
            )
            continue
        tests = test_files(src)
        for file in sorted(src.rglob("*.rs")):
            code = blanked(file, keep_strings=True)
            bare = blanked(file, keep_strings=False)
            shown = file.relative_to(REPO).as_posix()
            line = lambda at: code.count("\n", 0, at) + 1  # noqa: E731
            for m in re.finditer(r'feature\s*=\s*"([^"]+)"', code):
                if m.group(1) in features:
                    key = (launcher, "feature", m.group(1))
                    found.setdefault(key, []).append(f"{shown}:{line(m.start())}")
            whole_test = file.resolve() in tests
            regions = [] if whole_test else test_regions(bare)
            for krate in crates:
                ident = krate.replace("-", "_")
                for m in re.finditer(rf"(?<![\w:]){ident}\b", bare):
                    if whole_test or any(a <= m.start() < b for a, b in regions):
                        continue
                    key = (launcher, "crate", krate)
                    found.setdefault(key, []).append(f"{shown}:{line(m.start())}")
            if whole_test:
                continue
            for m in re.finditer(r'(?<![\w#])"([a-z][a-z0-9-]*)"', code):
                if m.group(1) not in names:
                    continue
                if any(a <= m.start() < b for a, b in regions):
                    continue
                key = (launcher, "string", m.group(1), shown)
                if key not in EXCEPTIONS:
                    key = (launcher, "string", m.group(1))
                found.setdefault(key, []).append(f"{shown}:{line(m.start())}")
            # Rule 8: a package's component the kernel stopped naming
            for m in STYLE_STRING.finditer(code):
                if m.group(1) not in HELD_COMPONENTS:
                    continue
                if any(a <= m.start() < b for a, b in regions):
                    continue
                key = (launcher, "component", m.group(1), shown)
                if key not in EXCEPTIONS:
                    key = (launcher, "component", m.group(1))
                found.setdefault(key, []).append(f"{shown}:{line(m.start())}")
            # Rule 7: a built-in style's name that isn't a package's (those
            # are the string rule's above)
            for m in STYLE_STRING.finditer(code):
                name = m.group(1)
                if name not in styles or name in names:
                    continue
                if any(a <= m.start() < b for a, b in regions):
                    continue
                key = (launcher, "style", name, shown)
                if key not in EXCEPTIONS:
                    key = (launcher, "style", name)
                found.setdefault(key, []).append(f"{shown}:{line(m.start())}")

    for key, places in sorted(found.items()):
        if key in EXCEPTIONS:
            continue
        launcher, kind, name = key[:3]
        if kind == "style":
            failures.append(
                f'{kernel[launcher]} names the built-in style "{name}", {whose(styles[name])} '
                f"(#1917): the string at " + ", ".join(places[:5])
                + (f" and {len(places) - 5} more" if len(places) > 5 else "")
                + ". The kernel names a style through the registry (`StyleRegistry::find`), "
                "never by name; if the word isn't the style, add it to EXCEPTIONS with why"
            )
            continue
        if kind == "component":
            failures.append(
                f'{kernel[launcher]} names "{name}", {components.get(name, "no package")}\'s '
                f"component (#1688): the string at " + ", ".join(places[:5])
                + (f" and {len(places) - 5} more" if len(places) > 5 else "")
                + f". The kernel names it nowhere ({HELD_COMPONENTS[name]}): read it from "
                "the package's crate (`<crate>::components`), say what is wrong with its use "
                "in its schema's `[component.<name>.scene]`, or, if the word isn't the "
                "component, add it to EXCEPTIONS with why"
            )
            continue
        package = {"feature": features, "crate": crates}.get(kind, {}).get(name, name)
        what = {
            "feature": f'`feature = "{name}"`',
            "crate": f"the crate {name}",
            "string": f'the string "{name}"',
        }[kind]
        failures.append(
            f"{kernel[launcher]} names the `{package}` package: {what} at "
            + ", ".join(places[:5])
            + (f" and {len(places) - 5} more" if len(places) > 5 else "")
        )
    for key, why in EXCEPTIONS.items():
        if key not in found:
            launcher, kind, name = key[:3]
            failures.append(
                f"the exception for {kind} `{name}` in {launcher} matches nothing now "
                f"({why}): take it out of EXCEPTIONS in scripts/package-names-check.py"
            )
    renderer, renderer_held = renderer_failures(names)
    failures += renderer
    failures += style_pass_failures()
    failures += feature_shader_failures()
    style_words, style_held = style_word_failures(styles, names)
    failures += style_words
    failures += style_list_failures(kernel)
    if failures:
        for f in failures:
            print(f"package-names-check: {f}", file=sys.stderr)
        print(
            "package-names-check: a package joins the kernel through its manifest "
            "(ADR 0137 section 5): move the code into the package's crate, behind a "
            "point the kernel declares",
            file=sys.stderr,
        )
        return 1
    held = sum(1 for k in EXCEPTIONS)
    print(
        f"package-names-check: no package named in the {len(kernel)} kernel crates' src/ "
        f"({len(features)} features, {len(crates)} crates, {len(names)} names; "
        f"{held} exceptions, each with its reason); {RENDERER} names no feature "
        f"({renderer_held} words excused, each by its file and reason), and its "
        f"{len(STYLE_PASSES)} style pass files read only the answers; the "
        f"{len(feature_shaders())} render feature shaders name no part of the style frame; "
        f"the kernel names none of the {len(styles)} built-in styles, looks and style "
        f"components ({style_held} words excused in {RENDERER}, each by its file and reason) "
        f"and registers only {' and '.join(sorted(FRAME_VIEWS))}; it names none of the "
        f"{len(HELD_COMPONENTS)} package components held out of it "
        f"({', '.join(sorted(HELD_COMPONENTS))})"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
