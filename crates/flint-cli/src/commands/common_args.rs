//! Flags shared verbatim between subcommands, embedded via
//! `#[command(flatten)]` so each flag is declared exactly once.
//!
//! Only flags whose semantics *and* help text are identical across the
//! commands belong here — a flag whose doc comment differs per command
//! (e.g. `--ladder`, whose `chart replay` help documents the `--render`
//! coupling) stays declared on each command so `--help` keeps saying the
//! right thing.

/// `--style` and `--style-time`, shared by `flint render`, the headless
/// `flint edit --render` paths (#271), `flint play` and the scene viewer
/// (#328, which write the words over every scene load and hot reload).
#[derive(clap::Args, Clone, Debug, Default)]
pub struct StyleArgs {
    /// Turn on a registered style over the scene's post-processing:
    /// `name[:key=value,...]`, e.g. `ascii`, `ascii:cell=12,ramp=blocks`,
    /// `invert:strength=0.5`, `kuwahara:radius=6`, `ascii:off` (off
    /// everywhere, entities' own `ascii_style` included). Repeatable;
    /// a later word wins. `--style help` lists every style and its keys
    #[arg(long = "style", value_parser = parse_style_spec)]
    pub styles: Vec<String>,

    /// Post time in seconds that animated styles (and grain / render
    /// modes) see; headless captures default to 0, so the same value
    /// gives the same pixels
    #[arg(long)]
    pub style_time: Option<f32>,
}

impl StyleArgs {
    /// Check every `--style` word against `styles`. The value parser lets
    /// an unknown name through, since a user-authored style (#274) is known
    /// only once the scene's folder is: call this with the scene's registry
    /// (`SceneBinding::styles`).
    pub fn check(&self, styles: &flint_render::stylize::StyleRegistry) -> Result<(), String> {
        for spec in &self.styles {
            flint_render::stylize::StyleSpec::parse(spec, styles)?;
        }
        Ok(())
    }

    /// Write every `--style` word into `config`, in order.
    pub fn apply(
        &self,
        config: &mut flint_render::PostProcessConfig,
        styles: &flint_render::stylize::StyleRegistry,
    ) {
        for spec in &self.styles {
            if let Err(e) = flint_render::stylize::apply_style_spec(config, spec, styles) {
                eprintln!("warning: --style {spec}: {e}");
            }
        }
    }
    // The editors that laid the words over a renderer (the model previewer
    // and the effect editor) are their packages' since #1621 and #1622: each
    // is handed the words (`ModelEdit::styles`, `EffectEdit::styles`)
}

fn parse_style_spec(s: &str) -> Result<String, String> {
    match flint_render::stylize::StyleSpec::parse(s, &flint_render::stylize::StyleRegistry::new()) {
        Ok(_) => Ok(s.to_string()),
        // Maybe a user style the scene's styles/ folder registers (#274):
        // StyleArgs::check decides once it is loaded
        Err(e) if e.starts_with("unknown style") => Ok(s.to_string()),
        Err(e) => Err(e),
    }
}

/// What `--debug-mode` accepts as a shading mode, and the mode each name
/// selects: the renderer's one table (`DebugMode::NAMES`, the player's too
/// since #1770), so a name can't be accepted and then fall through to
/// plain PBR, or matched and never accepted (#308). Every mode but PBR,
/// the default, has exactly one name (held by
/// `debug_mode_names_cover_every_mode`).
pub(crate) const DEBUG_MODES: &[(&str, flint_render::DebugMode)] = flint_render::DebugMode::NAMES;

/// A `--debug-mode` word: one of the renderer's shading modes, else a
/// debug view a package of this build registered (#1770: the physics
/// package's colliders, joints and contacts).
pub(crate) fn parse_debug_mode(s: &str) -> Result<flint_package::debug_view::DebugChoice, String> {
    flint_package::debug_view::choose(s, flint_player::packages::registry().debug_views())
}

/// The `--debug-mode` name of `mode`, for messages that quote the flag back.
pub(crate) fn debug_mode_name(mode: flint_render::DebugMode) -> &'static str {
    mode.name()
}

/// A vector flag takes a value with a leading minus (`--target -60,2,120`,
/// #1700), so a flag where its value should be (`--target --no-grid`)
/// arrives as the value: name it, as clap's "a value is required" did.
fn not_a_flag(s: &str) -> Result<(), String> {
    let rest = s.strip_prefix('-').unwrap_or("");
    if rest.starts_with('-') || rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return Err(format!("a value is required, not the flag '{s}'"));
    }
    Ok(())
}

pub(crate) fn parse_vec3(s: &str) -> Result<[f32; 3], String> {
    not_a_flag(s)?;
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 3 {
        return Err(format!(
            "expected 3 comma-separated values, got {}",
            parts.len()
        ));
    }
    let x: f32 = parts[0]
        .trim()
        .parse()
        .map_err(|e| format!("invalid x: {}", e))?;
    let y: f32 = parts[1]
        .trim()
        .parse()
        .map_err(|e| format!("invalid y: {}", e))?;
    let z: f32 = parts[2]
        .trim()
        .parse()
        .map_err(|e| format!("invalid z: {}", e))?;
    Ok([x, y, z])
}

pub(crate) fn parse_vec4(s: &str) -> Result<[f32; 4], String> {
    not_a_flag(s)?;
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 4 {
        return Err(format!(
            "expected 4 comma-separated values, got {}",
            parts.len()
        ));
    }
    let mut out = [0.0f32; 4];
    for (i, p) in parts.iter().enumerate() {
        out[i] = p
            .trim()
            .parse::<f32>()
            .map_err(|e| format!("invalid number '{}': {}", p, e))?;
    }
    Ok(out)
}

/// The schemas for a scene, or for the working directory when a command
/// has no scene, from the one resolver (ADR 0114): `--schemas` flags if any
/// were given, else the project manifest's `schemas`, else `schemas/` in
/// the working directory, beside the scene and one level up. Returns the
/// directories too, and where the list came from. A directory that a flag
/// or the manifest names and that isn't there is the error, by name.
pub fn load_schemas(
    scene: Option<&str>,
    flags: &[String],
) -> anyhow::Result<(flint_schema::SchemaRegistry, flint_schema::SchemaDirs)> {
    use anyhow::Context;
    match flint_schema::SchemaRegistry::resolve(scene.map(std::path::Path::new), flags) {
        Ok(loaded) => Ok(loaded),
        // Says which directory and who named it: nothing to add
        Err(flint_core::FlintError::SchemaDirs(e)) => Err(e.into()),
        Err(e) => Err(e).context("Failed to load schemas"),
    }
}

/// The scene at `path`, for a command: [`flint_scene::load_scene`] whose
/// failure names the file ([`flint_scene::load_failed`], #1044), so an
/// agent running a command over a folder of scenes knows which one to
/// open. Every command loads its scene through this, or through
/// [`load_settled`].
pub fn load_scene(
    path: &str,
    registry: &flint_schema::SchemaRegistry,
) -> anyhow::Result<(flint_ecs::FlintWorld, flint_scene::SceneFile)> {
    use anyhow::Context;
    flint_scene::load_scene(path, registry).with_context(|| flint_scene::load_failed(path))
}

/// [`load_scene`], then living props' tables checked and the preset
/// `[wooze] preset` names filled in (`flint_procgen::settle_scene`), as the
/// player loads one: a scene loaded for drawing. They are the living
/// package's tables: a build without it settles nothing (#1543, #1557), so
/// the tables are drawn still, as the player built without `living` reads
/// neither.
pub fn load_settled(
    path: &str,
    registry: &flint_schema::SchemaRegistry,
) -> anyhow::Result<(flint_ecs::FlintWorld, flint_scene::SceneFile)> {
    use anyhow::Context;
    let (world, mut scene_file) = load_scene(path, registry)?;
    // Each package's settle, as the player's (`flint_player::settle_scene`,
    // #1558)
    flint_player::settle_scene(&mut scene_file, std::path::Path::new(path))
        .with_context(|| flint_scene::load_failed(path))?;
    Ok((world, scene_file))
}

/// TEMPORARY, for one release (ADR 0114 decision 3, #765): say on stderr
/// which `schemas/` beside the scene this command used to add to its
/// `--schemas` flags and no longer does. For the commands that did add
/// them: play, render, validate and the spline editor. Never stdout.
pub fn warn_dropped_schemas(dirs: &flint_schema::SchemaDirs) {
    for warning in dirs.dropped_warnings() {
        eprintln!("{warning}");
    }
}

/// The value of a `--max-cost` flag (dollars, `$` allowed, not negative):
/// the Package API's (#1557), since the procgen package's commands read it
/// too, as they and the terrain editor read its `random_seed`. Not in
/// `ai_costs`, so the flag parses alike in a build without the ai package
/// (#1333), whose command then names the package.
pub use flint_package::cli::gen::parse_usd;

#[cfg(test)]
mod tests {
    use super::*;
    use flint_render::DebugMode;

    #[test]
    fn usd_amounts_parse() {
        assert_eq!(parse_usd("1.00"), Ok(1.0));
        assert_eq!(parse_usd("$0.50"), Ok(0.5));
        assert!(parse_usd("-1").is_err());
        assert!(parse_usd("lots").is_err());
    }

    /// #308: `wireframe-overlay` was matched in render.rs and refused here.
    /// Now there is one table; this holds it to the renderer's modes: every
    /// mode but the default has exactly one name, and no name is repeated.
    #[test]
    fn debug_mode_names_cover_every_mode() {
        for mode in DebugMode::ALL {
            let names: Vec<&str> = DEBUG_MODES
                .iter()
                .filter(|&&(_, m)| m == mode)
                .map(|&(name, _)| name)
                .collect();
            let expected = usize::from(mode != DebugMode::Pbr);
            assert_eq!(
                names.len(),
                expected,
                "{mode:?} has --debug-mode names {names:?}; want {expected}"
            );
        }
        let mut names: Vec<&str> = DEBUG_MODES.iter().map(|(name, _)| *name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(
            names.len(),
            DEBUG_MODES.len(),
            "a --debug-mode name repeats"
        );
    }

    #[test]
    fn every_listed_name_parses_to_its_mode_and_back() {
        use flint_package::debug_view::DebugChoice;
        for &(name, mode) in DEBUG_MODES {
            assert_eq!(parse_debug_mode(name), Ok(DebugChoice::Shading(mode)));
            assert_eq!(debug_mode_name(mode), name);
        }
        assert_eq!(
            parse_debug_mode("wireframe-overlay"),
            Ok(DebugChoice::Shading(DebugMode::WireframeOverlay))
        );
        // And each view a package of this build registered (#1770)
        let views = flint_player::packages::registry().debug_views();
        for view in views.map(|v| v.0.as_slice()).unwrap_or_default() {
            assert_eq!(
                parse_debug_mode(view.name),
                Ok(DebugChoice::View(view.name))
            );
        }
    }

    #[test]
    fn an_unknown_name_lists_every_valid_one() {
        let err = parse_debug_mode("sparkles").unwrap_err();
        for (name, _) in DEBUG_MODES {
            assert!(err.contains(name), "{err:?} does not list {name}");
        }
        let views = flint_player::packages::registry().debug_views();
        for view in views.map(|v| v.0.as_slice()).unwrap_or_default() {
            assert!(
                err.contains(view.name),
                "{err:?} does not list {}",
                view.name
            );
        }
    }
}

#[cfg(test)]
#[path = "common_args_signed_tests.rs"]
mod signed_tests;
