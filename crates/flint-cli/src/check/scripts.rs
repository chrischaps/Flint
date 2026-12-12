//! The scripts pass (#694): every `.rhai` a scene runs, every one under a
//! project, and the modules they import, held to the script API by
//! `flint_script::check`. `flint script check` runs only this; `flint
//! check` and `flint validate` run it beside their other checks
//! ([`super::Checks::scripts`]).
//!
//! A game's binary registers functions the engine's API doesn't list (its
//! extensions). [`ScriptApiArgs`] lets them pass: `--allow <name>`, or
//! `--api <file>` with the game's own `flint script api --json` listing.

use flint_core::diagnostic::{codes, Diagnostic};
use flint_core::project::{shown, AssetKind, Project};
use flint_core::vfs;
use flint_script::check::{Api, BusNames, Checker, ScriptFile};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// The flags that name a game's own script functions.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct ScriptApiArgs {
    /// A script function the game binary registers (an extension's) that
    /// the engine's API doesn't list: the script check lets any call of it
    /// pass (repeatable)
    #[arg(long = "allow", value_name = "NAME", action = clap::ArgAction::Append)]
    pub allow: Vec<String>,

    /// A game's own `flint script api --json` listing, from its binary
    /// (extensions included): the script check knows its functions at
    /// their argument counts (repeatable)
    #[arg(long = "api", value_name = "FILE", action = clap::ArgAction::Append)]
    pub api: Vec<PathBuf>,
}

impl ScriptApiArgs {
    /// The engine's API with these names added. A listing that doesn't read
    /// is the error, by name.
    pub fn api(&self) -> anyhow::Result<Api> {
        let mut api = engine_api().clone();
        for path in &self.api {
            add_listing(&mut api, path)?;
        }
        for name in &self.allow {
            api.allow(name.clone());
        }
        Ok(api)
    }
}

/// The engine's own API and Rhai's packages, built once a process.
pub fn engine_api() -> &'static Api {
    static API: OnceLock<Api> = OnceLock::new();
    API.get_or_init(|| Api::of(&mut flint_player::script_system()))
}

/// Add every function of a `flint script api --json` listing.
fn add_listing(api: &mut Api, path: &Path) -> anyhow::Result<()> {
    use anyhow::Context;
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("--api {}: can't read it", shown(path)))?;
    let doc: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .with_context(|| format!("--api {}: not JSON", shown(path)))?;
    let functions = doc["functions"].as_array().with_context(|| {
        format!(
            "--api {}: no `functions` list; it is what `flint script api --json` prints",
            shown(path)
        )
    })?;
    for f in functions {
        let (Some(name), Some(params)) = (f["name"].as_str(), f["params"].as_array()) else {
            anyhow::bail!(
                "--api {}: a function without a `name` and `params`",
                shown(path)
            );
        };
        api.add(name, params.len());
    }
    Ok(())
}

/// The scripts the entities of `scene` run, found as the player finds them
/// (the project's one search from the scene's folder), and a
/// `missing-asset` for each source that isn't there when `report_missing`.
/// This loads the scene's world itself: a run whose scene pass loaded it
/// hands what it found to [`of_scene_sources`] instead (#2000).
pub(super) fn of_scene(
    scene: &Path,
    registry: &flint_schema::SchemaRegistry,
    report_missing: bool,
) -> (Vec<ScriptFile>, Vec<Diagnostic>) {
    let built = flint_scene::load_scene_diagnosed(scene, registry)
        .ok()
        .map(|(world, _, _)| in_world(&world));
    let found = FromScene {
        project: Project::for_scene(scene),
        built,
    };
    of_scene_sources(scene, found, report_missing)
}

/// What the scene pass found that the scripts pass needs (#2000): the
/// scene's project, and the sources of the world it built ([`in_world`]),
/// `None` for a scene that didn't build.
pub(super) struct FromScene {
    pub project: Project,
    pub built: Option<Sources>,
}

/// [`of_scene`] with what the scene pass found: a scene that didn't build
/// has its file's entities, as written, for its sources.
pub(super) fn of_scene_sources(
    scene: &Path,
    found: FromScene,
    report_missing: bool,
) -> (Vec<ScriptFile>, Vec<Diagnostic>) {
    let FromScene { project, built } = found;
    let scene_dir = scene
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut sources = built.unwrap_or_else(|| as_written(scene));
    sources.sort();
    sources.dedup();
    let buses = buses(scene, &project);
    let (mut files, mut missing) = (Vec::new(), Vec::new());
    for (entity, source) in sources {
        let answer = project.explain(AssetKind::Scripts, &source, scene_dir);
        match answer.found {
            Some(path) => {
                let mut file = ScriptFile::in_scene(path, project.clone(), scene_dir);
                file.buses = buses.clone();
                files.push(file);
            }
            None if report_missing => missing.push(
                Diagnostic::error(
                    codes::MISSING_ASSET,
                    format!("script `{source}` is not found"),
                )
                .file(scene)
                .entity(entity)
                .component("script")
                .field("source")
                .tried(answer.tried)
                .hint(format!(
                    "`flint asset where scripts {source} --scene {}` shows the search",
                    shown(scene)
                )),
            ),
            None => {}
        }
    }
    (files, missing)
}

/// The mixer's buses while `scene` is loaded (#2078): the project's and its
/// own. `None` when they can't be said: a build without sound, or a table
/// that doesn't read, which is another pass's line.
pub(super) fn buses(scene: &Path, project: &Project) -> Option<BusNames> {
    let point = flint_player::packages::registry().point::<flint_package::sound::SoundPoint>()?;
    let text = vfs::read_to_string(scene).ok()?;
    let tables: toml::Table = text.parse().ok()?;
    let names = (point.buses)(project, Some((scene, &tables))).ok()?;
    Some(Arc::new(names.into_iter().collect()))
}

/// `files` with each script once, held to the buses of every scene that
/// runs it (#2078): one that any of them has passes, as a sound does. And
/// the buses of every scene in hand, for the modules.
pub(super) fn in_one(files: Vec<ScriptFile>) -> (Vec<ScriptFile>, Option<BusNames>) {
    fn join(into: &mut Option<BusNames>, more: &Option<BusNames>) {
        // Not known in one scene: not judged in any
        *into = match (into.take(), more) {
            (Some(a), Some(b)) => Some(Arc::new(a.union(b).cloned().collect())),
            _ => None,
        };
    }
    let mut out: Vec<ScriptFile> = Vec::new();
    let mut at: BTreeMap<PathBuf, usize> = BTreeMap::new();
    let mut all: Option<Option<BusNames>> = None;
    for file in files {
        match &mut all {
            None => all = Some(file.buses.clone()),
            Some(all) => join(all, &file.buses),
        }
        match at.get(&file.path) {
            Some(&i) => join(&mut out[i].buses, &file.buses),
            None => {
                at.insert(file.path.clone(), out.len());
                out.push(file);
            }
        }
    }
    (out, all.flatten())
}

/// Each `(entity, script.source)` of a scene, an enabled one with a source.
pub(super) type Sources = Vec<(String, String)>;

/// A `script` table's source, when it is on and names one.
fn enabled_source(data: &toml::Value) -> Option<String> {
    let enabled = data
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let source = data.get("source")?.as_str()?;
    (enabled && !source.is_empty()).then(|| source.to_string())
}

/// The sources of a loaded world, so a prefab's scripts are there.
pub(super) fn in_world(world: &flint_ecs::FlintWorld) -> Sources {
    let mut out = Vec::new();
    for &id in world.entities_with_component(flint_core::components::SCRIPT) {
        let data = world
            .get_components(id)
            .and_then(|c| c.get(flint_core::components::SCRIPT).cloned());
        if let Some(source) = data.as_ref().and_then(enabled_source) {
            let name = world.get_name(id).unwrap_or_default().to_string();
            out.push((name, source));
        }
    }
    out
}

/// The sources of a scene that doesn't build: its file's own entities.
fn as_written(scene: &Path) -> Sources {
    let Ok(text) = vfs::read_to_string(scene) else {
        return Vec::new();
    };
    let Ok(file) = toml::from_str::<flint_scene::SceneFile>(&text) else {
        return Vec::new();
    };
    file.entities
        .iter()
        .filter_map(|(name, def)| {
            let source = enabled_source(def.components.get("script")?)?;
            Some((name.clone(), source))
        })
        .collect()
}

/// Check `files` (and what they import) against `api`. The paths are
/// spelled from the working directory with `/`, as the rest of a report.
pub fn check(api: &Api, files: Vec<ScriptFile>) -> (Vec<Diagnostic>, Vec<String>) {
    let checked = super::timing::timed(super::timing::Pass::Scripts, || {
        Checker::new(api.clone()).check(files)
    });
    let spelled = |path: &Path| PathBuf::from(shown(&super::from_here(path)));
    super::timing::scripts(
        checked
            .files
            .iter()
            .zip(&checked.ms)
            .map(|(p, ms)| (shown(&super::from_here(p)), *ms)),
    );
    let diagnostics = checked
        .diagnostics
        .into_iter()
        .map(|mut d| {
            d.file = d.file.map(|f| spelled(&f));
            d.tried = d.tried.iter().map(|p| spelled(p)).collect();
            d
        })
        .collect();
    let read = checked
        .files
        .iter()
        .map(|p| shown(&super::from_here(p)))
        .collect();
    (diagnostics, read)
}
