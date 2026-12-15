//! The prefabs scripts spawn at run time (#2347): each template read once a
//! scene, through the project's one asset search, and the instance names
//! handed out (`bolt#1`, `bolt#2`, ...). The spawning is
//! `flint_scene::spawn_prefab`; the `prefab` module (`api/prefab.rs`) calls
//! it with the world it is lent.

use crate::context::ScriptCallContext;
use flint_core::project::Project;
use flint_ecs::FlintWorld;
use flint_scene::PrefabFile;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

/// What the run's scripts have read and named, for one scene: cleared with
/// it, so the next scene's search finds its own templates and its names
/// start again at `#1`.
#[derive(Default)]
pub struct Prefabs {
    /// Each template read, by the name a script gave it
    files: HashMap<String, Arc<PrefabFile>>,
    /// The next number each template's instances take, by name
    next: HashMap<String, u64>,
}

impl Prefabs {
    pub fn clear(&mut self) {
        self.files.clear();
        self.next.clear();
    }

    /// How many templates are read and held.
    pub fn held(&self) -> usize {
        self.files.len()
    }
}

/// The prefab `name`: held, or read now through the current scene's
/// project (`prefabs/<name>.prefab.toml` beside the scene, above it up to
/// the root, then the engine's) and held for the scene. A miss is an error
/// listing every path tried.
pub(crate) fn prefab(c: &mut ScriptCallContext, name: &str) -> Result<Arc<PrefabFile>, String> {
    if let Some(held) = c.prefabs.files.get(name) {
        return Ok(held.clone());
    }
    let scene = Path::new(&c.current_scene_path);
    let scene_dir = scene
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let read = match &c.project {
        Some(project) => flint_scene::read_prefab(project, name, scene_dir),
        None => flint_scene::read_prefab(&Project::for_scene(scene), name, scene_dir),
    };
    let file = Arc::new(read.map_err(|e| one_line(&e.to_string()))?);
    c.prefabs.files.insert(name.to_string(), file.clone());
    Ok(file)
}

impl Prefabs {
    /// The name an instance of `name` takes when the script gives none: the
    /// template's file name and the next number its instances haven't used,
    /// passing over one an entity already has (a root or any of its
    /// entities'), so `bolt#17`.
    pub(crate) fn next_name(
        &mut self,
        world: &FlintWorld,
        name: &str,
        prefab: &PrefabFile,
    ) -> String {
        let base = base_name(name);
        let next = self.next.entry(base.to_string()).or_insert(1);
        loop {
            let candidate = format!("{base}#{next}");
            *next += 1;
            let free = flint_scene::instance_entities(prefab, &candidate)
                .map(|defs| defs.iter().all(|(n, _)| !world.contains_name(n)))
                .unwrap_or(true);
            if free {
                return candidate;
            }
        }
    }
}

/// A read's error on one line, as a script error shows one: the paths a
/// miss tried, which the loader lists a line each, joined after `Tried:`,
/// and the loader's `Parse error: ` left off.
fn one_line(error: &str) -> String {
    let error = error.strip_prefix("Parse error: ").unwrap_or(error);
    let mut lines = error.lines().map(str::trim).filter(|l| !l.is_empty());
    let head = lines.next().unwrap_or_default().to_string();
    let rest: Vec<&str> = lines.collect();
    if rest.is_empty() {
        head
    } else {
        format!("{head} {}", rest.join(", "))
    }
}

/// `ships/bolt` and `bolt.prefab.toml` are `bolt`.
fn base_name(name: &str) -> &str {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    file.strip_suffix(".prefab.toml").unwrap_or(file)
}

#[cfg(test)]
mod tests {
    use super::{base_name, one_line};

    #[test]
    fn a_miss_names_every_path_on_one_line() {
        let text = "Parse error: prefab 'cannon' not found. Tried:\n  a/prefabs/cannon.prefab.toml\n  prefabs/cannon.prefab.toml";
        assert_eq!(
            one_line(text),
            "prefab 'cannon' not found. Tried: a/prefabs/cannon.prefab.toml, prefabs/cannon.prefab.toml"
        );
    }

    #[test]
    fn an_instance_is_named_for_its_templates_file() {
        assert_eq!(base_name("bolt"), "bolt");
        assert_eq!(base_name("ships/bolt"), "bolt");
        assert_eq!(base_name("bolt.prefab.toml"), "bolt");
    }
}
