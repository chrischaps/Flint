//! The pre-flight (#687, ADR 0115 step 5): one pass over a project, a scene
//! or a packed bundle that reports everything wrong with it as
//! [`Diagnostic`]s, never stopping at the first.
//!
//! Three commands call it, and none has a copy of a check:
//!
//! - `flint check <dir|scene>` runs all of it ([`Checks::ALL`]) over the
//!   disk and prints the list as text or JSON;
//! - `flint bundle` runs [`Checks::BUNDLE`] over the files it is about to
//!   pack, as a `MemorySource`, and writes nothing if there is an error;
//! - `flint validate <scene>` runs [`Checks::VALIDATE`] over one scene
//!   ([`scene`]) and adds what it alone does: the constraint report with
//!   `--fix` and `--dry-run`.
//!
//! Everything is read through `flint_core::vfs`, which is what lets one
//! implementation serve the disk and a bundle. It lives in the CLI crate
//! because it needs most of the engine at once: `flint-scene`'s diagnostics,
//! `flint-constraint`, `flint-render`'s style and look loaders (the shader
//! compiler included), `flint-procgen`'s specs and `flint-player`'s species
//! check. Nothing below the CLI depends on all of those.
//!
//! What each check is, and which are new with `flint check`:
//!
//! | Check | From | Codes |
//! |---|---|---|
//! | the scene reads, parses, expands its prefabs | `flint_scene::diagnose` (#683) | `file-unreadable` `toml-parse` `bad-prefab` |
//! | archetypes, components and fields fit the schemas | the same | `unknown-archetype` `unknown-component` `unknown-field` `bad-type` `bad-enum-value` `out-of-range` `missing-field` `no-schemas` |
//! | entity and asset references (every `parent`, every field a schema types `entity` or `asset`; an `ik_two_bone.tip` that is not a child) | `flint_scene::diagnose` (#684; the tip, #687) | `unknown-entity` `missing-asset` `not-a-child` |
//! | the scene builds | new | `scene-load` |
//! | each inline `particle_emitter` against the emitter's reader (its keys, its values parse and resolve); replaces the schema's form checks of it | new (#690, [`scene`]) | `bad-emitter` |
//! | every particle effect file a scene can see, and every one a folder holds, loads as the loader loads it; a `particle_effect` whose file doesn't is an error at the entity | new (#1724, [`effects`]) | `bad-effect` `missing-asset` |
//! | the assets a scene names by kind, through the resolver | new ([`scene::ASSET_FIELDS`], and each field a schema types `asset` with `kind = "files"`, #1680, or a component's own texture, #1852) | `missing-asset` |
//! | the procgen spec behind a model or texture parses | new | `bad-spec` |
//! | the input config is there and parses | new | `missing-asset` `bad-input-config` |
//! | every other file a scene, prefab, effect, glyph set, chunk, style or script names | `flint bundle` | `missing-file` `toml-parse` |
//! | user styles load and compile | `flint bundle` | `bad-user-style` |
//! | `[post_process.styles]`, the look | `flint validate`, `flint bundle` | `bad-style-setting` `bad-look` |
//! | every look file the subject holds reads, and its tables for user and game styles name a style some folder that can take it has | new (#1272, [`looks`]) | `bad-look` `bad-style-setting` |
//! | `[wooze]`, `[living.species]` | `flint validate` | `bad-wooze` `bad-species` |
//! | `[field.<name>]`, each declared field's keys and zones | new (#1014, [`scene`]) | `bad-field` |
//! | constraints, and that each can be evaluated | `flint validate`; the second is new | `constraint` `bad-constraint` |
//! | the manifest reads, its schema directories exist, its scene is there | new | `bad-manifest` `bad-schemas` `missing-asset` |
//! | the scripts compile, and their calls, callbacks and imports fit the script API | `flint script check` (#694, [`scripts`]) | `script-syntax` `unknown-function` `wrong-arity` `bad-argument` `unknown-callback` `callback-arity` `missing-module` `deprecated-function` `mixed-numbers` `unknown-global` |
//! | a project with a `Cargo.toml` names the `[patch.crates-io]` of the engine it builds by path (a folder only) | new (#982, [`cargo`]) | `missing-cargo-patch` |
//! | that project's `Cargo.lock` gives gpu-allocator the `windows` crate wgpu-hal has | new (#995, [`cargo`]) | `stale-cargo-lock` |
//!
//! The scripts pass reads every `.rhai` a project holds (or that a scene
//! runs) and the modules they import; their string literals are also read
//! for the files they name ([`references`]).

pub mod cargo;
mod effects;
mod looks;
pub(crate) mod references;
pub mod report;
pub mod scene;
pub mod scripts;
pub mod timing;

pub use report::{json, text};

/// The component that asks for a living prop. flint-living's
/// `components::LIVING_PROP`, written here because a check (and a render's
/// still-props note) reads it in a build without the living package too
/// (#1333); `tests::the_living_prop_name_is_flint_livings` holds the two.
pub const LIVING_PROP: &str = "living_prop";

use flint_constraint::ConstraintRegistry;
use flint_core::diagnostic::{self, codes, Allow, Diagnostic};
use flint_core::project::{shown, Project, SchemaDirs};
use flint_core::vfs::{self, normalize};
use flint_schema::SchemaRegistry;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Which checks a run makes. The module table says what each one is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checks {
    /// Every component and field against the schemas, and the entity
    /// references. Off, a scene is asked only whether it loads and whether
    /// its archetypes are known.
    pub schema: bool,
    /// Files and assets: the scene's assets through the resolver, and every
    /// file named by path.
    pub files: bool,
    /// User styles, `[post_process.styles]` and the look.
    pub styles: bool,
    /// `[wooze]` and `[living.species]`.
    pub tables: bool,
    /// The constraints of the schema directories.
    pub constraints: bool,
    /// The scripts, against the script API (#694).
    pub scripts: bool,
}

impl Checks {
    /// Everything: `flint check`.
    pub const ALL: Checks = Checks {
        schema: true,
        files: true,
        styles: true,
        tables: true,
        constraints: true,
        scripts: true,
    };

    /// What makes a bundle a whole one: every scene loads from the packed
    /// files with its archetypes known, every file and asset named is
    /// packed, and the styles and looks load. A field of the wrong type
    /// plays (with a warning) and is `flint check`'s to report.
    pub const BUNDLE: Checks = Checks {
        schema: false,
        files: true,
        styles: true,
        tables: false,
        constraints: false,
        scripts: false,
    };

    /// What `flint validate` has always asked of a scene, less the
    /// constraints, which it evaluates itself (it can fix them).
    pub const VALIDATE: Checks = Checks {
        schema: true,
        files: false,
        styles: true,
        tables: true,
        constraints: false,
        scripts: true,
    };

    /// The scripts alone: `flint script check`.
    pub const SCRIPTS: Checks = Checks {
        schema: false,
        files: false,
        styles: false,
        tables: false,
        constraints: false,
        scripts: true,
    };

    /// Whether anything is asked of the scenes themselves.
    fn scene_pass(self) -> bool {
        self.schema || self.files || self.styles || self.tables || self.constraints
    }
}

/// Where a run's schemas come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Schemas {
    /// The one resolver (ADR 0114), for each scene: these `--schemas` flags
    /// if there are any, else the project manifest's list, else discovery.
    Resolve(Vec<String>),
    /// A list the host settled (a bundle's): those directories, plus a
    /// `schemas/` beside the scene, as the player reads them.
    Listed(Vec<String>),
}

/// The schemas one scene is checked against, and the constraints of the
/// same directories.
pub struct SceneSchemas {
    pub registry: SchemaRegistry,
    pub dirs: SchemaDirs,
    pub constraints: ConstraintRegistry,
    /// What is wrong with the schema files themselves: a game's schema
    /// lints (#684: an old type spelling, an unknown type, a key the loader
    /// ignores; warnings, and never about an engine checkout's files), then
    /// a constraint file that doesn't read or a query that doesn't parse
    /// (`bad-constraint`).
    pub problems: Vec<Diagnostic>,
    /// Why there are none, when the load failed on a mistake the run has
    /// already reported (#2147): the scene's `no-schemas` then names it.
    unloaded: Option<Unloaded>,
}

/// Why a scene's schemas didn't load, said once already as an error of its
/// own.
#[derive(Debug, Clone)]
enum Unloaded {
    /// `[packages]` in this `flint.toml` doesn't resolve: its `bad-manifest`s.
    Packages(PathBuf),
    /// Any other schema error: the scene's `bad-schemas`.
    Schemas,
}

impl Unloaded {
    /// `d`, a `no-schemas` warning, saying why no schema is loaded and
    /// where that was reported, in place of the hint to pass `--schemas`,
    /// which can't help here.
    fn explain(&self, d: Diagnostic) -> Diagnostic {
        let (why, hint) = match self {
            Self::Packages(file) => (
                format!(
                    "{}'s [packages] doesn't resolve (its bad-manifest error)",
                    shown(&from_here(file))
                ),
                "fix the [packages] line as its bad-manifest error says: the scene is checked \
                 once the schemas load"
                    .to_string(),
            ),
            Self::Schemas => (
                "the schemas failed to load (the scene's bad-schemas error)".to_string(),
                "fix what its bad-schemas error names: the scene is checked once the schemas \
                 load"
                    .to_string(),
            ),
        };
        Diagnostic {
            message: format!(
                "no schema is loaded because {why}, so no archetype or component was checked"
            ),
            hint: Some(hint),
            ..d
        }
    }
}

impl SceneSchemas {
    /// The schemas the one resolver names for `scene` (or for the working
    /// directory), with their constraints.
    pub fn resolve(scene: Option<&Path>, flags: &[String]) -> flint_core::Result<Self> {
        let (registry, dirs) = SchemaRegistry::resolve(scene, flags)?;
        Ok(Self::with_constraints(registry, dirs))
    }

    /// The schemas of a list the host settled, for `scene`.
    pub fn listed(listed: &[String], scene: &Path) -> flint_core::Result<Self> {
        let dirs = flint_core::project::host_schema_dirs(listed, Some(scene));
        let registry = SchemaRegistry::load_from_directories(&dirs.dirs)?;
        Ok(Self::with_constraints(registry, dirs))
    }

    /// No schema at all: what a scene is checked against when its schemas
    /// could not be loaded (the reason is its own diagnostic, `why`).
    fn none(why: Unloaded) -> Self {
        Self {
            registry: SchemaRegistry::new(),
            dirs: SchemaDirs::default(),
            constraints: ConstraintRegistry::new(),
            problems: Vec::new(),
            unloaded: Some(why),
        }
    }

    /// `found`, a scene's diagnostics, with its `no-schemas` saying why
    /// none loaded when the run knows (#2147).
    fn explain_none(&self, found: Vec<Diagnostic>) -> Vec<Diagnostic> {
        let Some(why) = &self.unloaded else {
            return found;
        };
        found
            .into_iter()
            .map(|d| {
                if d.code == codes::NO_SCHEMAS {
                    why.explain(d)
                } else {
                    d
                }
            })
            .collect()
    }

    fn with_constraints(mut registry: SchemaRegistry, dirs: SchemaDirs) -> Self {
        // The scene pass asks the registry which packages are in (a field
        // a left-out package provides, #1581): a settled list's registry
        // is read without them
        if registry.packages().is_none() {
            registry.set_packages(dirs.packages.clone());
        }
        // And where each package the engine doesn't carry lives (#2175)
        if registry.outside().is_empty() {
            registry.set_outside(flint_core::package::outside_for(&dirs.dirs));
        }
        let mut constraints = ConstraintRegistry::new();
        let mut problems = registry.game_lints();
        for dir in &dirs.dirs {
            // Spelled from here, so a constraint's file reads as the
            // scene's does in a report
            let dir = &from_here(dir);
            match ConstraintRegistry::load_from_directory(dir) {
                Ok(loaded) => constraints.extend(loaded),
                // The message names the file
                Err(e) => problems.push(
                    Diagnostic::error(codes::BAD_CONSTRAINT, e.to_string())
                        .file(dir.join("constraints"))
                        .hint("no constraint of this directory was checked"),
                ),
            }
        }
        for bad in constraints.problems() {
            let d = Diagnostic::error(
                codes::BAD_CONSTRAINT,
                format!(
                    "constraint `{}`: `{}` can't be evaluated: {}",
                    bad.name, bad.query, bad.error
                ),
            )
            .field(bad.field)
            .hint(
                "a query is one resource and at most one condition: \
                 `entities where archetype == 'door'`; the constraint is not checked until \
                 it parses",
            );
            problems.push(match &bad.file {
                Some(file) => d.file(file),
                None => d,
            });
        }
        Self {
            registry,
            dirs,
            constraints,
            problems,
            unloaded: None,
        }
    }
}

/// What a run looks at: a set of files under one root, and the scenes
/// among them. Paths are `/`-separated and relative to `root`, which is
/// empty for a bundle.
#[derive(Debug, Clone)]
pub struct Subject {
    pub root: PathBuf,
    /// The files read for the references they hold.
    pub files: Vec<String>,
    /// The scenes checked.
    pub scenes: Vec<String>,
    pub schemas: Schemas,
    /// `--strict`: a field no schema declares is an error.
    pub strict: bool,
    /// A single scene's check goes on to the scripts, prefabs and effects
    /// the scene names; a project's has them all in `files` already.
    pub follow: bool,
    /// What was wrong before a file was read: a manifest that doesn't.
    pub preliminary: Vec<Diagnostic>,
    /// What the scripts are held to: the engine's API when `None`, else
    /// with a game's functions added (`--allow`, `--api`).
    pub script_api: Option<flint_script::check::Api>,
    /// The project's `[project.diagnostics] allow` (#795), for what is
    /// found outside a scene's own check (its scripts, the files it names).
    /// Each scene's check applies its own project's list.
    pub allow: Vec<Allow>,
    /// What `[packages]` lets in, for schemas the host listed
    /// ([`Schemas::Listed`]): a bundle's, whose packer resolved the list
    /// against the engine it packed (#1529). A left-out package's component
    /// or table is then `unlisted-package`, as `flint check` names it.
    /// `Schemas::Resolve` finds its own.
    pub packages: Option<flint_core::package::InUse>,
}

impl Subject {
    /// The files of a bundle about to be written, read from the vfs.
    pub fn packed(files: Vec<String>, schemas: Schemas) -> Self {
        let scenes = files
            .iter()
            .filter(|p| p.ends_with(".scene.toml"))
            .cloned()
            .collect();
        Self {
            root: PathBuf::new(),
            files,
            scenes,
            schemas,
            strict: false,
            follow: false,
            preliminary: Vec::new(),
            script_api: None,
            allow: Vec::new(),
            packages: None,
        }
    }

    /// Every scene under `dir` on the disk, and every file there that names
    /// others. `walk` lists `dir`'s files, relative to it: the caller's, so
    /// that what a project *is* (no `target/`, no `dist/`, no engine
    /// subtree) is said in one place, `flint bundle`'s default excludes.
    pub fn project(dir: &Path, files_under_dir: Vec<String>, flags: &[String]) -> Self {
        let (project, preliminary) = project_of(dir);
        // Paths are spelled from the project root, so the walk up from a
        // file reaches it; a folder outside its project is its own root.
        let (root, prefix) = match relative_to(dir, &project.root) {
            Some(prefix) => (project.root.clone(), prefix),
            None => (dir.to_path_buf(), String::new()),
        };
        let files: Vec<String> = files_under_dir
            .into_iter()
            .map(|file| match prefix.is_empty() {
                true => file,
                false => format!("{prefix}/{file}"),
            })
            .collect();
        let mut subject = Self::packed(files, Schemas::Resolve(flags.to_vec()));
        subject.root = from_here(&root);
        subject.preliminary = preliminary;
        subject.allow = project.allow.clone();
        // A game with Rust of its own builds the engine from its own
        // workspace, where only its own [patch] applies
        subject.preliminary.extend(cargo::patches(&project.root));
        subject.preliminary.extend(cargo::lock(&project.root));
        // The manifest's own promises
        if let Some(scene) = project.scene_path() {
            if !vfs::is_file(&scene) {
                subject.preliminary.push(
                    Diagnostic::error(
                        codes::MISSING_ASSET,
                        format!("the start scene `{}` is not there", shown(&scene)),
                    )
                    .file(project.manifest_path())
                    .field("project.scene")
                    .tried([scene])
                    .hint("`flint play` with no scene opens this one"),
                );
            }
        }
        subject
    }

    /// One scene on the disk, and what it names.
    pub fn scene(scene: &Path, flags: &[String]) -> Self {
        let (project, preliminary) = project_of(scene);
        let dir = scene
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let (root, key) = match relative_to(scene, &project.root) {
            Some(key) => (project.root.clone(), key),
            None => (
                dir.to_path_buf(),
                scene
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ),
        };
        let mut subject = Self::packed(vec![key], Schemas::Resolve(flags.to_vec()));
        subject.root = from_here(&root);
        subject.follow = true;
        subject.preliminary = preliminary;
        subject.allow = project.allow.clone();
        subject
    }

    /// The path of one of the subject's files, as the vfs reads it.
    pub fn path(&self, key: &str) -> PathBuf {
        if self.root.as_os_str().is_empty() || self.root == Path::new(".") {
            PathBuf::from(key)
        } else {
            self.root.join(key)
        }
    }
}

/// `path` as it is spelled from the working directory when it is under it
/// (a project root is found as an absolute path), so that a report reads
/// `scenes/dock.scene.toml` and not the whole path to the checkout.
fn from_here(path: &Path) -> PathBuf {
    std::env::current_dir()
        .ok()
        .and_then(|cwd| path.strip_prefix(cwd).ok().map(Path::to_path_buf))
        .unwrap_or_else(|| path.to_path_buf())
}

/// The project `path` belongs to, or the one without its manifest and the
/// `bad-manifest` that says why.
fn project_of(path: &Path) -> (Project, Vec<Diagnostic>) {
    match Project::for_path(path) {
        // The manifest's `[audio.buses]` too (#730), which the player reads
        // at start and keeps its buses when it doesn't: the audio package's
        // to read (#1619), in a build that has it
        Ok(project) => {
            let point =
                flint_player::packages::registry().point::<flint_package::sound::SoundPoint>();
            let buses = match point.map_or(Ok(Vec::new()), |p| (p.buses)(&project, None)) {
                Ok(_) => Vec::new(),
                Err(e) => vec![Diagnostic::error(codes::BAD_MANIFEST, e)
                    .file(from_here(&project.manifest_path()))
                    .hint("the game plays with the built-in buses, sfx and music")],
            };
            (project, buses)
        }
        Err(e) => (
            Project::for_scene(path),
            vec![Diagnostic::error(codes::BAD_MANIFEST, e.to_string())
                .hint("the project is checked as if it had no manifest")],
        ),
    }
}

/// Every problem of the package manifests the schema directories `dirs`
/// reach: the first engine's `packages/`, then the game's own (#1562), read
/// as `flint build` reads them (#2116). None when `dirs` names no engine,
/// as in a bundle, which packs no manifest.
fn manifest_problems(dirs: &[PathBuf]) -> Vec<Diagnostic> {
    let Some(engine) = flint_core::project::engine_packages_for(dirs) else {
        return Vec::new();
    };
    let game = dirs
        .iter()
        .find_map(|d| flint_core::project::game_packages_beside(d));
    let root = flint_core::project::game_root_of(dirs);
    flint_core::package::Packages::read_for(&engine, game.as_deref(), root.as_deref()).problems
}

/// The `bad-manifest`s of a `[packages]` list the schemas couldn't be
/// resolved with (#1334), if that is what `e` is.
pub(crate) fn package_problems(e: &flint_core::FlintError) -> Option<&[Diagnostic]> {
    match e {
        flint_core::FlintError::SchemaDirs(flint_core::project::SchemaDirsError::Packages {
            problems,
            ..
        }) => Some(problems),
        _ => None,
    }
}

/// The `flint.toml` whose `[packages]` didn't resolve, if that is what `e`
/// is.
fn packages_file(e: &flint_core::FlintError) -> Option<PathBuf> {
    match e {
        flint_core::FlintError::SchemaDirs(flint_core::project::SchemaDirsError::Packages {
            file,
            ..
        }) => Some(file.clone()),
        _ => None,
    }
}

/// `path` as a `/`-separated path under `root`, if it is under it (`""` for
/// the root itself). The two may be spelled differently (one relative, one
/// absolute), so they are compared as absolute paths.
fn relative_to(path: &Path, root: &Path) -> Option<String> {
    if let Ok(rel) = path.strip_prefix(root) {
        return Some(normalize(rel));
    }
    let absolute = |p: &Path| std::path::absolute(p).ok();
    let (path, root) = (absolute(path)?, absolute(root)?);
    path.strip_prefix(&root).ok().map(normalize)
}

/// What a run found.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// The scenes checked, as they were read.
    pub scenes: Vec<String>,
    /// How many files were read for references.
    pub files: usize,
    /// The scripts the scripts pass read, modules included.
    pub scripts: Vec<String>,
    /// Everything wrong, in the order found, each once, with `/` in every
    /// path on every platform.
    pub diagnostics: Vec<Diagnostic>,
    /// How many the projects' `[project.diagnostics] allow` left out
    /// (#795).
    pub allowed: usize,
    /// Where the run's time went, when `--load-report` asked (#1402).
    pub times: Option<timing::CheckTimes>,
}

impl Report {
    pub fn has_errors(&self) -> bool {
        diagnostic::has_errors(&self.diagnostics)
    }

    /// `2 errors, 1 warning`, or `no problems`, and how many were allowed.
    pub fn counts(&self) -> String {
        format!(
            "{}{}",
            diagnostic::counts_line(&self.diagnostics),
            diagnostic::allowed_note(self.allowed)
        )
    }
}

/// Run `checks` over `subject`, through the vfs that is current: the disk,
/// or a bundle's files inside `vfs::scoped`.
/// A UI document's problems (#731), each a `bad-ui` on its file: what
/// `load_ui` would refuse, with the style file it names. Its paths are from
/// the project root, as a script's `load_ui` path is.
///
/// A style file the layout names that isn't there is a `missing-file` on
/// the layout with the path in `tried`, where load_ui's own message would
/// be a `bad-ui` naming nothing to find: `flint bundle` of a scene packs
/// what a missing file's `tried` names, so that is how its pack reaches the
/// style file a packed layout names (#2194).
fn ui_document(path: &Path) -> Vec<Diagnostic> {
    let dir = path.parent().unwrap_or(Path::new(""));
    let root = flint_core::project::Project::for_scene(path).root_for(dir);
    if let Some(style) = flint_script::ui::style_file_of(path, &root) {
        if !vfs::is_file(&style.path) {
            return vec![Diagnostic::error(
                codes::MISSING_FILE,
                format!("`[ui] style` names `{}`, which isn't there", style.named),
            )
            .file(path)
            .field("ui.style")
            .tried([style.path])
            .hint(
                "a style file is a path from the project root, as load_ui's layout path is; \
                 load_ui refuses this document until it reads",
            )];
        }
    }
    flint_script::ui::check_document_at(path, &root)
        .into_iter()
        .map(|(file, message)| {
            Diagnostic::error(codes::BAD_UI, message)
                .file(file)
                .hint("load_ui refuses this document, naming the same element")
        })
        .collect()
}

pub fn run(subject: &Subject, checks: Checks) -> Report {
    let mut found = subject.preliminary.clone();
    let mut allowed = 0;
    let mut memo = scene::Memo::default();
    let mut loaded: BTreeMap<PathBuf, Rc<SceneSchemas>> = BTreeMap::new();
    let mut files: BTreeSet<String> = subject.files.iter().cloned().collect();
    let mut scenes = Vec::new();
    // What each scene's check asked the resolver about by schema (#1680)
    let mut asked = BTreeMap::new();
    // Each file a scene's field names, and where (#1845)
    let mut named: Vec<scene::Named> = Vec::new();
    // A scene's scripts first, so each is checked with its scene's search
    let mut script_files: Vec<flint_script::check::ScriptFile> = Vec::new();
    // The schemas of the first scene with a `[packages]` (#1334): the
    // packages it lets in, as the schemas found them
    let mut dirs: Option<SchemaDirs> = None;

    for key in &subject.scenes {
        let path = subject.path(key);
        let began = timing::scene_clock();
        scenes.push(shown(&path));
        // Scenes of one folder share their schemas
        let dir = path.parent().unwrap_or(Path::new("")).to_path_buf();
        let schemas = match loaded.get(&dir) {
            Some(schemas) => schemas.clone(),
            None => {
                let _span = timing::span(timing::Pass::Schemas);
                let schemas = match &subject.schemas {
                    Schemas::Resolve(flags) => SceneSchemas::resolve(Some(&path), flags),
                    Schemas::Listed(listed) => {
                        SceneSchemas::listed(listed, &path).map(|mut schemas| {
                            schemas.dirs.packages = subject.packages.clone();
                            schemas
                        })
                    }
                };
                let schemas = Rc::new(schemas.unwrap_or_else(|e| {
                    let why = match package_problems(&e) {
                        // `[packages]`'s own lines, once for the project
                        Some(problems) => {
                            for d in problems {
                                if !found.contains(d) {
                                    found.push(d.clone());
                                }
                            }
                            Unloaded::Packages(packages_file(&e).unwrap_or_default())
                        }
                        None => {
                            found.push(
                                Diagnostic::error(codes::BAD_SCHEMAS, e.to_string())
                                    .file(&path)
                                    .hint("the scene is checked without schemas until they load"),
                            );
                            Unloaded::Schemas
                        }
                    };
                    SceneSchemas::none(why)
                }));
                loaded.insert(dir, schemas.clone());
                schemas
            }
        };
        if dirs.is_none() && schemas.dirs.packages.is_some() {
            dirs = Some(schemas.dirs.clone());
        }
        if !checks.scene_pass() {
            // `flint script check <scene>`: no scene pass to build the
            // world, so the search loads it
            if checks.scripts {
                let (of_scene, missing) = timing::timed(timing::Pass::ScriptSearch, || {
                    scripts::of_scene(&path, &schemas.registry, !checks.files)
                });
                script_files.extend(of_scene);
                found.extend(missing);
            }
            continue;
        }
        let mut scene = scene::check(&path, &schemas, checks, subject.strict, &mut memo);
        if checks.scripts {
            // The scripts of the world the scene pass built: a scene loads
            // once (#2000). A missing source is the asset pass's, when it
            // runs
            let from_scene = scene.scripts.take();
            let (of_scene, missing) =
                timing::timed(timing::Pass::ScriptSearch, || match from_scene {
                    Some(found) => scripts::of_scene_sources(&path, found, !checks.files),
                    None => scripts::of_scene(&path, &schemas.registry, !checks.files),
                });
            script_files.extend(of_scene);
            found.extend(missing);
        }
        if let Some(began) = began {
            timing::scene(shown(&path), began.elapsed().as_secs_f64() * 1000.0);
        }
        found.extend(schemas.explain_none(scene.diagnostics));
        allowed += scene.allowed;
        asked.insert(key.clone(), scene.asked);
        named.extend(scene.named);
        if subject.follow {
            files.extend(
                scene
                    .reached
                    .iter()
                    .filter_map(|path| references::key_under(&subject.root, path))
                    .filter(|key| references::is_scanned(key) && !key.ends_with(".scene.toml")),
            );
        }
    }
    if checks.schema {
        // Every particle effect the subject holds, seen by a scene or not
        // (#1724)
        found.extend(timing::timed(timing::Pass::Effects, || {
            effects::files(subject, &files, &mut memo.effects)
        }));
    }
    if checks.styles {
        // Every look the subject holds, named by a scene or not (#1272)
        found.extend(timing::timed(timing::Pass::Styles, || {
            looks::check(subject, &files, &mut memo)
        }));
    }
    if checks.files {
        // The package manifests a build of the project reads (#2116): what
        // `flint build` refuses, a range the versions on disk miss among
        // it, `flint check` names
        let listed = loaded
            .values()
            .map(|s| s.dirs.dirs.clone())
            .find(|dirs| !dirs.is_empty())
            .or_else(|| match &subject.schemas {
                Schemas::Resolve(flags) => {
                    let at = subject.root.join(flint_core::project::MANIFEST_FILE);
                    flint_core::project::schema_dirs(Some(&at), flags)
                        .ok()
                        .map(|d| d.dirs)
                }
                Schemas::Listed(_) => None,
            });
        if let Some(listed) = listed {
            found.extend(manifest_problems(&listed));
        }
    }
    if checks.files {
        let _span = timing::span(timing::Pass::References);
        let read = references::check(subject, &files, &asked);
        // A file that doesn't parse is said once (#1845): by its own reader
        // when one has (an effect's `bad-effect` on the file), or where a
        // scene's field names it when what reads it there said so (a
        // terrain's `bad-terrain-spec` on its `spec`), else here, on the file
        let said_already = |d: &Diagnostic| {
            d.code == codes::TOML_PARSE
                && d.file.as_deref().is_some_and(|file| {
                    let by_its_reader = found.iter().any(|f| {
                        f.severity == diagnostic::Severity::Error
                            && f.file.as_deref().is_some_and(|f| scene::same_file(f, file))
                    });
                    by_its_reader
                        || named.iter().any(|n| {
                            scene::same_file(file, &n.file) && found.iter().any(|f| n.said_by(f))
                        })
                })
        };
        let read: Vec<Diagnostic> = read.into_iter().filter(|d| !said_already(d)).collect();
        found.extend(read);
        // Every UI document, as load_ui reads it (#731)
        for key in files.iter().filter(|key| key.ends_with(".ui.toml")) {
            found.extend(ui_document(&subject.path(key)));
        }
    }
    let mut scripts_read = Vec::new();
    if checks.scripts {
        // What each may call a mixer bus (#2078)
        let (of_scenes, buses) = scripts::in_one(script_files);
        script_files = of_scenes;
        // A project's every script, a scene's own
        if !subject.follow {
            script_files.extend(
                files
                    .iter()
                    .filter(|key| key.ends_with(".rhai"))
                    .map(|key| flint_script::check::ScriptFile::found(subject.path(key))),
            );
        }
        let mut api = match &subject.script_api {
            Some(api) => api.clone(),
            None => scripts::engine_api().clone(),
        };
        // No scene said which packages are in: the project's list, from
        // its root
        if dirs.is_none() {
            if let Schemas::Resolve(flags) = &subject.schemas {
                let at = subject.root.join(flint_core::project::MANIFEST_FILE);
                dirs = flint_core::project::schema_dirs(Some(&at), flags).ok();
            }
        }
        if let Some(dirs) = &dirs {
            with_packages(&mut api, dirs);
        }
        if let Some(buses) = buses {
            api.with_buses(buses);
        }
        let (diagnostics, read) = scripts::check(&api, script_files);
        found.extend(diagnostics);
        scripts_read = read;
    }

    // Each problem once (scenes of a folder share their constraint files and
    // their styles), and every path with `/`
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    for mut d in found {
        let spelled = |path: &Path| PathBuf::from(shown(&from_here(path)));
        d.file = d.file.map(|file| spelled(&file));
        d.tried = d.tried.iter().map(|path| spelled(path)).collect();
        if !diagnostics.contains(&d) {
            diagnostics.push(d);
        }
    }
    allowed += diagnostic::drop_allowed(&mut diagnostics, &subject.allow);
    Report {
        scenes,
        files: files.iter().filter(|f| references::is_scanned(f)).count(),
        scripts: scripts_read,
        diagnostics,
        allowed,
        times: None,
    }
}

/// Hold `api`'s calls to the packages `dirs`' `[packages]` lets in (#1334),
/// and know the script functions of each listed one this flint was built
/// without (#1641): a call of one names the package and `flint build`.
fn with_packages(api: &mut flint_script::check::Api, dirs: &SchemaDirs) {
    let Some(in_use) = &dirs.packages else {
        return;
    };
    api.with_packages(in_use.clone());
    if let Some(unbuilt) = crate::commands::package::unbuilt_in(dirs) {
        let hint = unbuilt.hint();
        for (package, functions) in &unbuilt.script_functions {
            api.unbuilt(&unbuilt.binary, package, functions, &hint);
        }
    }
}

/// [`run`] for one scene with schemas already in hand, without the pass
/// over the files it names: what `flint validate` asks. What the scene's
/// project allows is left out and counted (`allowed`); `reached` is empty.
pub fn scene(
    scene: &Path,
    schemas: &SceneSchemas,
    checks: Checks,
    strict: bool,
    script_api: &flint_script::check::Api,
) -> scene::SceneFound {
    let mut memo = scene::Memo::default();
    let scene::SceneFound {
        diagnostics: mut found,
        allowed,
        scripts: from_scene,
        ..
    } = scene::check(scene, schemas, checks, strict, &mut memo);
    if checks.scripts {
        let (files, missing) = match from_scene {
            Some(found) => scripts::of_scene_sources(scene, found, !checks.files),
            None => scripts::of_scene(scene, &schemas.registry, !checks.files),
        };
        found.extend(missing);
        let mut api = script_api.clone();
        with_packages(&mut api, &schemas.dirs);
        found.extend(scripts::check(&api, files).0);
    }
    // A constraint that can't be evaluated is the schemas' problem whether
    // or not the caller evaluates the rest itself
    for problem in &schemas.problems {
        if !found.contains(problem) {
            found.push(problem.clone());
        }
    }
    let allowed = allowed + diagnostic::drop_allowed(&mut found, &Project::for_scene(scene).allow);
    scene::SceneFound {
        diagnostics: found,
        reached: Vec::new(),
        asked: Default::default(),
        named: Vec::new(),
        allowed,
        scripts: None,
        built: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_core::vfs::MemorySource;
    use std::sync::Arc;

    /// flint-living is a dev-dependency, so this holds in every build.
    #[test]
    fn the_living_prop_name_is_flint_livings() {
        assert_eq!(LIVING_PROP, flint_living::components::LIVING_PROP);
    }

    const FILES: &[(&str, &str)] = &[
        ("flint.toml", "[project]\nschemas = [\"schemas\"]\n"),
        (
            "schemas/archetypes/prop.toml",
            "[archetype.prop]\ncomponents = []\n",
        ),
        (
            "scenes/act1/dock.scene.toml",
            "[scene]\nname = \"Dock\"\n\n[post_process]\nlook = \"gone\"\n\n\
             [prefabs.one]\ntemplate = \"kart\"\nprefix = \"k\"\n\n\
             [entities.crate]\narchetype = \"porp\"\n\n\
             [entities.boat.model]\nasset = \"boat\"\n\n\
             [entities.sign.script]\nsource = \"sign.rhai\"\n\n\
             [entities.sign.material]\ntexture = \"textures/paint.png\"\n",
        ),
        (
            "scenes/torn.scene.toml",
            "[scene]\nname = \"Torn\"\n\n[entities.sail\n",
        ),
        (
            "prefabs/kart.prefab.toml",
            "[prefab]\nname = \"kart\"\n\n[entities.body.model]\nasset = \"kart_body\"\n",
        ),
        (
            "scripts/sign.rhai",
            "fn on_init() { play_sound(\"audio/creak.ogg\"); }\n",
        ),
        (
            "particles/smoke.particles.toml",
            "[effect]\nname = \"smoke\"\ntexture = \"puff.png\"\n",
        ),
    ];

    /// A diagnostic without its hint (which may name the scene by path),
    /// its paths spelled from `root`.
    fn told(d: &Diagnostic, root: &str) -> String {
        let under = |p: &Path| shown(p).trim_start_matches(root).to_string();
        format!(
            "{} {:?} {d} {:?}",
            d.file.as_deref().map(under).unwrap_or_default(),
            d.field,
            d.tried.iter().map(|p| under(p)).collect::<Vec<_>>()
        )
        .replace(root, "")
    }

    /// One implementation, two sources (#687): the files of a project give
    /// the same findings read from the disk as read from a bundle's
    /// `MemorySource`, down to the paths tried.
    #[test]
    fn the_disk_and_a_bundle_give_the_same_findings() {
        let dir = std::env::temp_dir().join(format!("flint-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut source = MemorySource::new();
        for (path, text) in FILES {
            let file = dir.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
            source.insert(*path, *text);
        }
        let keys: Vec<String> = FILES.iter().map(|(path, _)| path.to_string()).collect();

        let on_disk = run(&Subject::project(&dir, keys.clone(), &[]), Checks::BUNDLE);
        let packed = Subject::packed(keys, Schemas::Listed(vec!["schemas".to_string()]));
        let in_bundle = vfs::scoped(Arc::new(source), || run(&packed, Checks::BUNDLE));
        let _ = std::fs::remove_dir_all(&dir);

        let root = format!("{}/", shown(&dir));
        let disk: Vec<String> = on_disk.diagnostics.iter().map(|d| told(d, &root)).collect();
        let bundle: Vec<String> = in_bundle.diagnostics.iter().map(|d| told(d, "")).collect();
        assert_eq!(disk, bundle);

        // And they are findings: one of each kind the bundle refuses
        let codes_found: BTreeSet<&str> = in_bundle.diagnostics.iter().map(|d| d.code).collect();
        let expected: BTreeSet<&str> = [
            codes::TOML_PARSE,
            codes::UNKNOWN_ARCHETYPE,
            codes::MISSING_ASSET,
            codes::MISSING_FILE,
            codes::BAD_LOOK,
        ]
        .into();
        assert_eq!(codes_found, expected, "{bundle:#?}");
        assert_eq!(in_bundle.scenes.len(), 2);
        let missing: Vec<&str> = in_bundle
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::MISSING_ASSET || d.code == codes::MISSING_FILE)
            .map(|d| d.message.split('`').nth(1).unwrap_or_default())
            .collect();
        assert_eq!(
            missing,
            [
                "boat",
                "textures/paint.png",
                "puff.png",
                "kart_body.glb",
                "audio/creak.ogg"
            ]
        );
    }

    /// `flint validate`'s set leaves the files alone, and `flint check`'s
    /// adds the schema pass the bundle leaves out.
    #[test]
    fn the_three_callers_ask_for_different_checks_of_one_pass() {
        let mut source = MemorySource::new();
        for (path, text) in FILES {
            source.insert(*path, *text);
        }
        source.insert(
            "scenes/act1/dock.scene.toml",
            "[scene]\nname = \"Dock\"\n\n[entities.boat.model]\nasset = \"boat\"\n\n\
             [entities.buoy.lihgt]\non = true\n",
        );
        let keys: Vec<String> = FILES.iter().map(|(path, _)| path.to_string()).collect();
        let subject = Subject::packed(keys, Schemas::Listed(vec!["schemas".to_string()]));
        let codes_of = |checks: Checks| -> BTreeSet<&'static str> {
            run(&subject, checks)
                .diagnostics
                .iter()
                .map(|d| d.code)
                .collect()
        };
        vfs::scoped(Arc::new(source), || {
            let all = codes_of(Checks::ALL);
            let bundle = codes_of(Checks::BUNDLE);
            let validate = codes_of(Checks::VALIDATE);
            assert!(all.contains(codes::UNKNOWN_COMPONENT) && all.contains(codes::MISSING_ASSET));
            assert!(!bundle.contains(codes::UNKNOWN_COMPONENT), "{bundle:?}");
            assert!(bundle.contains(codes::MISSING_ASSET));
            assert!(validate.contains(codes::UNKNOWN_COMPONENT));
            assert!(!validate.contains(codes::MISSING_ASSET), "{validate:?}");
            assert!(bundle.is_subset(&all) && validate.is_subset(&all));
        });
    }
}
