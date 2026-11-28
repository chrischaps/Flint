//! The particle effects a project ships (#1724): each `*.particles.toml`
//! is loaded as the scene loader loads it, through the particles package.
//!
//! The loader skips an effect file that doesn't load with one warning among
//! the load's lines, and a `particle_effect` naming it then draws nothing,
//! while `flint_scene::diagnose` finds the file by the name it states (#804)
//! and passes it. So a scene's check loads every effect it can see
//! (`Project::list(Particles)`, the loader's own list): a file that fails is
//! a `bad-effect` on that file, and a `particle_effect` whose effect is in
//! one is a `missing-asset` at the entity, with the search. A folder's check
//! loads the effect files no scene sees as well. Each file is loaded once a
//! run, and said once.
//!
//! The loader is the particles package's (#1622): a flint without it loads
//! no effect, as its player doesn't, and says nothing of them here.

use flint_core::components::PARTICLE_EFFECT;
use flint_core::diagnostic::{codes, Diagnostic};
use flint_core::project::{shown, AssetKind, Project};
use flint_core::vfs::normalize;
use flint_ecs::FlintWorld;
use flint_package::particles::Particles;
use flint_scene::SceneFile;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// How an effect file's name ends.
const EFFECT_SUFFIX: &str = ".particles.toml";

/// What a run has loaded: each effect file once, however many scenes see
/// it.
#[derive(Default)]
pub struct Effects {
    /// Each file by its absolute path, spelled with `/`: the name it
    /// registers under, or why it doesn't load.
    loaded: BTreeMap<String, Result<String, String>>,
    /// The files whose `bad-effect` has been said.
    said: BTreeSet<String>,
}

impl Effects {
    /// `path` loaded, or as it was the first time; with the `bad-effect`
    /// to say when this is the first time it is asked about and it fails.
    fn load(
        &mut self,
        point: &Particles,
        path: &Path,
    ) -> (Result<String, String>, Option<Diagnostic>) {
        let key = key(path);
        let result = self
            .loaded
            .entry(key.clone())
            .or_insert_with(|| (point.effect_load)(path))
            .clone();
        let said = match &result {
            Err(e) if self.said.insert(key) => Some(bad_effect(path, e)),
            _ => None,
        };
        (result, said)
    }
}

/// A path as one key, however it was spelled.
fn key(path: &Path) -> String {
    normalize(&std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()))
}

/// The particles package's loader, when this flint has it.
fn point() -> Option<&'static Particles> {
    crate::points().get::<Particles>()
}

/// An effect file that doesn't load, said on the file.
fn bad_effect(path: &Path, said: &str) -> Diagnostic {
    Diagnostic::error(codes::BAD_EFFECT, said.trim_end())
        .file(path)
        .hint(format!(
            "the loader skips it with one warning, so a particle_effect naming it draws \
             nothing; `flint edit {}` opens it in the effect editor",
            shown(path)
        ))
}

/// Every effect file `scene` can see, loaded: each that fails is a
/// `bad-effect` on its file, and each `particle_effect` whose effect is in
/// one that fails is a `missing-asset` at the entity. The entities are the
/// loaded world's, prefabs' included, else the file's own. An effect found
/// nowhere is `diagnose`'s `missing-asset` already.
pub(super) fn scene(
    scene: &Path,
    scene_dir: &Path,
    file: &SceneFile,
    world: Option<&FlintWorld>,
    project: &Project,
    effects: &mut Effects,
    found: &mut Vec<Diagnostic>,
) {
    let Some(point) = point() else {
        return;
    };
    // The loader's list, each name the nearest file's
    let mut names: BTreeSet<String> = BTreeSet::new();
    let mut failed: BTreeMap<String, String> = BTreeMap::new();
    for listed in project.list(AssetKind::Particles, scene_dir) {
        let (result, said) = effects.load(point, &listed.path);
        found.extend(said);
        match result {
            Ok(name) => {
                names.insert(name);
            }
            Err(e) => {
                failed.insert(key(&listed.path), e);
            }
        }
    }
    if failed.is_empty() {
        return;
    }

    // A particle_effect whose file failed: the loader registered nothing
    // under its name, and it draws nothing
    let mut misses: Vec<(String, String)> = match world {
        Some(world) => world
            .entities_with_component(PARTICLE_EFFECT)
            .iter()
            .filter_map(|&id| {
                let name = world
                    .get_components(id)?
                    .get(PARTICLE_EFFECT)?
                    .get("effect")?
                    .as_str()?
                    .to_string();
                Some((world.get_name(id).unwrap_or("").to_string(), name))
            })
            .collect(),
        None => file
            .entities
            .iter()
            .filter_map(|(entity, def)| {
                let name = def
                    .components
                    .get(PARTICLE_EFFECT)?
                    .get("effect")?
                    .as_str()?;
                Some((entity.clone(), name.to_string()))
            })
            .collect(),
    };
    misses.sort();
    for (entity, name) in misses {
        if name.is_empty() || names.contains(&name) {
            continue;
        }
        let answer = project.explain_registered(AssetKind::Particles, &name, scene_dir);
        let Some(path) = answer.found else {
            continue;
        };
        let Some(why) = failed.get(&key(&path)) else {
            continue;
        };
        let first_line = why.lines().next().unwrap_or("").trim_end();
        let mut tried = answer.tried;
        tried.push(path.clone());
        found.push(
            Diagnostic::error(
                codes::MISSING_ASSET,
                format!(
                    "particle effect `{name}` is in {}, which does not load ({first_line}), \
                     so the entity draws nothing",
                    shown(&path)
                ),
            )
            .file(scene)
            .entity(entity)
            .component(PARTICLE_EFFECT)
            .field("effect")
            .tried(tried)
            .hint(format!(
                "the file's `bad-effect` says what is wrong with it; `flint asset where \
                 particles {name} --scene {}` shows the search",
                shown(scene)
            )),
        );
    }
}

/// Every effect file among `files` that no scene's check loaded: a folder's
/// own, each that fails a `bad-effect` on it.
pub(super) fn files(
    subject: &super::Subject,
    files: &BTreeSet<String>,
    effects: &mut Effects,
) -> Vec<Diagnostic> {
    let Some(point) = point() else {
        return Vec::new();
    };
    files
        .iter()
        .filter(|key| key.ends_with(EFFECT_SUFFIX))
        .filter_map(|key| effects.load(point, &subject.path(key)).1)
        .collect()
}
