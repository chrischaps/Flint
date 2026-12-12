//! What a Flint project is and where its root lies (ADR 0114, #706).
//!
//! [`Project::discover`] finds the project a scene or a folder belongs to the
//! way cargo finds a workspace: it walks up to the nearest directory carrying
//! a project marker, then reads that directory's manifest, `flint.toml`, if
//! it has one. Every read goes through the [`vfs`], so the player and the
//! web build see the same project a command does.
//!
//! A directory is a project root when it holds, in order of strength:
//!
//! 1. a `flint.toml` file, the manifest;
//! 2. a `.flint/` directory, except in the home directory, where
//!    `~/.flint/config.toml` is the *global* config and says nothing about
//!    which project you are in;
//! 3. the layout `flint init` makes and the game repos keep: `schemas/`
//!    beside `levels/` or `scenes/`.
//!
//! A Flint engine checkout (`crates/flint-core/Cargo.toml`) is passed through
//! when there is a project above it, so a path inside a game's `engine/`
//! subtree lands in the game. With nothing above, the engine checkout is its
//! own project. With no marker anywhere, the starting directory is the root,
//! which is what every command did before there were markers.
//!
//! # The manifest
//!
//! ```toml
//! [project]
//! id = "float"                              # saves, web bundle id, user files
//! schemas = ["engine/schemas", "schemas"]   # in override order, later wins
//! scene = "scenes/main.scene.toml"          # the scene to open by default
//! input = "config/input.toml"
//! strict = true                             # an undeclared component field is an error
//! save_version = 2                          # the version saves are written at
//!
//! [project.diagnostics]
//! allow = ["unknown-field:material.wetness"] # diagnostics this project accepts (#795)
//! ```
//!
//! Every key is optional and so is the table: an empty `flint.toml` is a
//! marker and nothing more. Paths are relative to the root. A key of the
//! wrong type, or a key in `[project]` this version doesn't know, is a
//! [`ProjectError`] naming the file and the key, so a typo is never silently
//! ignored. `[packages]` (ADR 0136 decision 9, #1334) is read into
//! [`Project::packages`]; other tables are left alone.
//!
//! ```
//! use flint_core::project::{Found, Project};
//! use flint_core::vfs::{self, MemorySource};
//! use std::path::PathBuf;
//! use std::sync::Arc;
//!
//! let mut files = MemorySource::new();
//! files.insert("flint.toml", "[project]\nid = \"float\"\nschemas = [\"engine/schemas\", \"schemas\"]\n");
//! files.insert("scenes/deep/a.scene.toml", "");
//! vfs::scoped(Arc::new(files), || {
//!     let project = Project::discover("scenes/deep/a.scene.toml".as_ref()).unwrap();
//!     assert_eq!(project.found, Found::Manifest);
//!     assert_eq!(project.id.as_deref(), Some("float"));
//!     assert_eq!(project.schemas, [PathBuf::from("engine/schemas"), PathBuf::from("schemas")]);
//! });
//! ```
//!
//! # Relative paths
//!
//! A relative start is taken from the working directory, as a command's
//! arguments are. When the working directory is not in the file source at
//! all (a bundle in memory, the web), relative paths are the source's own and
//! are walked as given, up to the source's root.

use crate::vfs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use thiserror::Error;

mod assets;
pub use assets::{
    shown, AssetKind, AssetScope, KindInfo, Listed, NotFound, OrderChange, Resolution,
};
mod root;
pub use root::guessed_root;
mod ui_points;
pub use ui_points::UiPoints;

/// The manifest's file name, at the project root.
pub const MANIFEST_FILE: &str = "flint.toml";

/// The keys `[project]` may hold.
const PROJECT_KEYS: [&str; 9] = [
    "id",
    "schemas",
    "scene",
    "input",
    "strict",
    "save_version",
    "diagnostics",
    "physics",
    "ui",
];

/// How many layers `[project.physics] layers` may name besides `default`:
/// Rapier has 32 collision groups and `default` is the first (#729).
pub const MAX_PHYSICS_LAYERS: usize = 31;

/// Why a directory was taken as the project root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// `--project <dir>` (or [`Project::at`]) named it.
    Override,
    /// A `flint.toml` file.
    Manifest,
    /// A `.flint/` directory.
    StateDir,
    /// `schemas/` beside `levels/` or `scenes/`.
    Layout,
    /// A Flint engine checkout with no project above it.
    Engine,
    /// No marker anywhere above: the starting directory.
    Fallback,
}

impl Found {
    pub fn describe(self) -> &'static str {
        match self {
            Found::Override => "--project",
            Found::Manifest => "flint.toml",
            Found::StateDir => ".flint/",
            Found::Layout => "schemas/ + scenes/ or levels/",
            Found::Engine => "engine checkout",
            Found::Fallback => "no project marker found; using the working directory",
        }
    }
}

/// A project that could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProjectError {
    /// The directory named as the root isn't one.
    #[error("{}: not a directory", dir.display())]
    NotADirectory { dir: PathBuf },

    /// The manifest is there and could not be read.
    #[error("{}: {message}", file.display())]
    Read { file: PathBuf, message: String },

    /// The manifest is not TOML.
    #[error("{}: {message}", file.display())]
    Syntax { file: PathBuf, message: String },

    /// A key holds the wrong kind of value.
    #[error("{}: `{key}` must be {expected}, found {got}", file.display())]
    WrongType {
        file: PathBuf,
        /// Dotted, as written: `project.schemas`, `project.schemas[1]`.
        key: String,
        expected: &'static str,
        got: &'static str,
    },

    /// `[project]` holds a key this version doesn't know.
    #[error(
        "{}: unknown key `{key}` in [project] (the keys are id, schemas, scene, input, strict, save_version, diagnostics, physics, ui)",
        file.display()
    )]
    UnknownKey { file: PathBuf, key: String },

    /// `[project.physics]` that can't be the project's collision layers: a
    /// key other than `layers`, a name twice or empty, or too many (#729).
    #[error("{}: `{key}`: {message}", file.display())]
    BadPhysics {
        file: PathBuf,
        key: String,
        message: String,
    },

    /// `[project.ui]` that can't lay a HUD out (#2113): a key other than
    /// `points_wide` and `points_high`, a side that is no number of points
    /// over 0, or neither side.
    #[error("{}: `{key}`: {message}", file.display())]
    BadUi {
        file: PathBuf,
        /// `project.ui`, `project.ui.points_wide`, or the unknown key.
        key: String,
        message: String,
    },

    /// A line of `[packages]` that can't be one (ADR 0136 decision 9,
    /// #1334): a bad name, a version requirement that doesn't parse, a
    /// table or `true`.
    #[error("{}: `{key}`: {message}", file.display())]
    BadPackages {
        file: PathBuf,
        /// `packages`, or `packages.<name>`.
        key: String,
        message: String,
    },

    /// `[sources]` that can't be read (#2171): a key other than `default`,
    /// or a `default` that is no repository URL git may be handed.
    #[error("{}: `{key}`: {message}", file.display())]
    BadSources {
        file: PathBuf,
        /// `sources`, `sources.default`, or the unknown key.
        key: String,
        message: String,
    },

    /// `[engine]` that can't be read (#2176): not a table, an unknown key,
    /// a tag that is no `engine-v<api>`, or a `git` that is no URL.
    #[error("{}: `{key}`: {message}", file.display())]
    BadEngine {
        file: PathBuf,
        key: String,
        message: String,
    },

    /// `[engine]` beside an `engine/` subtree (#2176): a game builds on one
    /// engine.
    #[error(
        "{}: `[engine] tag = \"{tag}\"` and the subtree {} both name this game's engine: \
         keep one (delete the subtree's folder to build on the tag, or the `[engine]` table to \
         build on the subtree)",
        file.display(),
        subtree.display()
    )]
    TwoEngines {
        file: PathBuf,
        tag: String,
        subtree: PathBuf,
    },

    /// `[build]` that can't be read (#1531): a key other than `without`, or
    /// a `without` that is no list of names.
    #[error("{}: `{key}`: {message}", file.display())]
    BadBuild {
        file: PathBuf,
        /// `build`, `build.without`, `build.without[1]`, or the unknown key.
        key: String,
        message: String,
    },

    /// An entry of `[project.diagnostics] allow` that names no code a
    /// project may allow (#795), or a key of `[project.diagnostics]` other
    /// than `allow`.
    #[error("{}: `{key}`: {message}", file.display())]
    BadDiagnostics {
        file: PathBuf,
        /// `project.diagnostics.allow[2]`, or the unknown key.
        key: String,
        message: String,
    },
}

/// A located project: its root, how it was found, and what its manifest says.
///
/// Made by [`Project::discover`], [`Project::for_path`], [`Project::current`]
/// or [`Project::at`]; more fields will come (engine mounts), so it can't be
/// built field by field outside this crate.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Project {
    pub root: PathBuf,
    pub found: Found,
    /// `[project] id`: what saves, the web bundle and user files are keyed
    /// on. `None` when the manifest doesn't say (or there is none).
    pub id: Option<String>,
    /// `[project] schemas`: schema directories relative to the root, in
    /// override order (a later one wins). Empty when the manifest doesn't
    /// say. [`schema_dirs`](Self::schema_dirs) gives them under the root.
    pub schemas: Vec<PathBuf>,
    /// `[project] scene`: the scene to open by default, relative to the root.
    pub scene: Option<PathBuf>,
    /// `[project] input`: the input config, relative to the root.
    pub input: Option<PathBuf>,
    /// `[project] strict`: a field no schema declares is an error, not a
    /// warning (ADR 0115), as `flint validate --strict` makes it for a run.
    pub strict: bool,
    /// `[project] save_version`: the version the game's save data is at
    /// (#726). A save file at a lower one is handed to the scripts'
    /// `on_persist_migrate(from)`. 0 when the manifest doesn't say.
    pub save_version: i64,
    /// `[packages]` (ADR 0136 decision 9, #1334): the packages the game
    /// uses, as written. `None` when the manifest has no such table: every
    /// package is in, as before the key existed.
    pub packages: Option<crate::package::PackageList>,
    /// `[project.diagnostics] allow` (#795): the diagnostics this project
    /// accepts, left out of what `flint_scene::diagnose`, the loaders,
    /// `flint validate` and `flint check` report (they say how many).
    pub allow: Vec<crate::diagnostic::Allow>,
    /// `[project.physics] layers` (#729): the collision layers a
    /// `collider.layer` and `collider.mask` may name, besides `default`,
    /// which is always the first. Empty when the manifest doesn't say.
    pub physics_layers: Vec<String>,
    /// `[project.physics] gravity` (#1774): the world's gravity in metres a
    /// second a second, `[x, y, z]`, for every scene of the project that
    /// doesn't say its own (`[physics] gravity`). `None` when the manifest
    /// doesn't say: Earth's, 9.81 down.
    pub physics_gravity: Option<Gravity>,
    /// `[project.ui]` (#2113): how many points across (and down) the game's
    /// HUD and UI documents are laid out for, whatever the window's pixels
    /// and the display's scale. `None` when the manifest doesn't say: a
    /// point is what the display makes it, as before the key existed.
    pub ui_points: Option<UiPoints>,
    /// `[build] without` (#1531): the build options `flint build` leaves
    /// out of the binaries it builds (`sound`, `gamepad`, `dialogs`,
    /// `frame-history`), as written. `flint build` checks each name against
    /// the engine's crates, which only it reads. Empty when the manifest
    /// doesn't say: every option is kept.
    pub build_without: Vec<String>,
    /// `[sources] default` (ADR 0145 section 5, #2171): the git repository
    /// whose release tags meet a bare `[packages]` requirement the carried
    /// engine doesn't. `None`: `FLINT_PACKAGE_SOURCE`, else the engine
    /// repository.
    pub package_source: Option<String>,
    /// `[engine]` (ADR 0145 section 11, #2176): the engine release the game
    /// builds on, checked out in the user cache in place of an `engine/`
    /// subtree, and where this machine keeps it. `None`: the subtree (or an
    /// engine found another way), as before the key existed.
    pub engine: Option<crate::package::engine::TaggedEngine>,
}

/// A world's gravity, metres a second a second (`[project.physics] gravity`,
/// #1774): three finite numbers, so two compare equal or not, always.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gravity([f32; 3]);

impl Eq for Gravity {}

impl Gravity {
    /// `None` unless all three are finite.
    pub fn new(xyz: [f32; 3]) -> Option<Self> {
        xyz.iter().all(|v| v.is_finite()).then_some(Self(xyz))
    }

    /// `[x, y, z]`.
    pub fn get(self) -> [f32; 3] {
        self.0
    }
}

static OVERRIDE: OnceLock<Project> = OnceLock::new();

/// Pin the project for the rest of the process (the CLI's `--project`).
/// Every later [`Project::current`] and [`Project::for_path`] returns it.
/// The first call wins.
pub fn set_override(project: Project) {
    let _ = OVERRIDE.set(project);
}

/// The project pinned by [`set_override`], if any.
pub fn overridden() -> Option<&'static Project> {
    OVERRIDE.get()
}

impl Project {
    /// The project rooted at `root`, as `--project root` names it: no walk,
    /// and its manifest read if it has one. An error if `root` isn't a
    /// directory.
    pub fn at(root: impl AsRef<Path>) -> Result<Self, ProjectError> {
        let root = anchor(root.as_ref());
        if !vfs::is_dir(&root) {
            return Err(ProjectError::NotADirectory { dir: root });
        }
        Self::read(root, Found::Override)
    }

    /// The project for this process: the [`set_override`] one if set, else
    /// the one discovered from the working directory.
    pub fn current() -> Result<Self, ProjectError> {
        if let Some(project) = OVERRIDE.get() {
            return Ok(project.clone());
        }
        Self::discover(Path::new("."))
    }

    /// The project a file belongs to (a scene, say): the [`set_override`]
    /// one if set, else the one discovered from the file's folder. Unlike
    /// [`discover`](Self::discover), a path that doesn't exist yet is taken
    /// as a file to be written, and the walk starts at its folder.
    pub fn for_path(path: &Path) -> Result<Self, ProjectError> {
        if let Some(project) = OVERRIDE.get() {
            return Ok(project.clone());
        }
        let dir = anchor(path);
        let dir = if vfs::is_dir(&dir) {
            dir
        } else {
            parent_of(&dir)
        };
        Self::walk(dir, home_dir().as_deref())
    }

    /// Walk up from a scene file or a directory to the nearest project root
    /// (see the module docs for the markers) and read its manifest.
    pub fn discover(scene_or_dir: &Path) -> Result<Self, ProjectError> {
        Self::discover_with_home(scene_or_dir, home_dir().as_deref())
    }

    /// [`discover`](Self::discover) with the home directory given, so tests
    /// don't depend on the machine's.
    pub fn discover_with_home(
        scene_or_dir: &Path,
        home: Option<&Path>,
    ) -> Result<Self, ProjectError> {
        let start = anchor(scene_or_dir);
        let start = if vfs::is_file(&start) {
            parent_of(&start)
        } else {
            start
        };
        Self::walk(start, home)
    }

    fn walk(start: PathBuf, home: Option<&Path>) -> Result<Self, ProjectError> {
        let home = home.map(anchor);
        let mut engine: Option<PathBuf> = None;
        let mut dir = Some(start.clone());
        while let Some(d) = dir {
            if is_engine_checkout(&d) {
                // An engine checkout: a game above it owns the project.
                engine.get_or_insert_with(|| d.clone());
            } else if let Some(found) = marker(&d, home.as_deref()) {
                return Self::read(d, found);
            }
            dir = parent_dir(&d);
        }
        match engine {
            Some(root) => Self::read(root, Found::Engine),
            None => Self::read(start, Found::Fallback),
        }
    }

    /// A project at `root` with no marker and no manifest read.
    fn bare(root: PathBuf) -> Self {
        Self {
            root,
            found: Found::Fallback,
            id: None,
            schemas: Vec::new(),
            scene: None,
            input: None,
            strict: false,
            save_version: 0,
            packages: None,
            allow: Vec::new(),
            physics_layers: Vec::new(),
            physics_gravity: None,
            ui_points: None,
            build_without: Vec::new(),
            package_source: None,
            engine: None,
        }
    }

    /// The project at `root`, with whatever `root/flint.toml` says.
    fn read(root: PathBuf, found: Found) -> Result<Self, ProjectError> {
        let mut project = Self {
            found,
            ..Self::bare(root)
        };
        let file = project.manifest_path();
        if !vfs::is_file(&file) {
            return Ok(project);
        }
        let text = vfs::read_to_string(&file).map_err(|e| ProjectError::Read {
            file: file.clone(),
            message: e.to_string(),
        })?;
        project.apply_manifest(&file, &text)?;
        Ok(project)
    }

    fn apply_manifest(&mut self, file: &Path, text: &str) -> Result<(), ProjectError> {
        let doc: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| ProjectError::Syntax {
                file: file.to_path_buf(),
                message: e.to_string().trim_end().to_string(),
            })?;
        if let Some(value) = doc.get("packages") {
            self.packages = Some(crate::package::PackageList::read(value, file).map_err(|e| {
                ProjectError::BadPackages {
                    file: file.to_path_buf(),
                    key: e.key,
                    message: e.message,
                }
            })?);
        }
        if let Some(value) = doc.get("build") {
            self.build_without = read_build_without(file, value)?;
        }
        if let Some(value) = doc.get("sources") {
            self.package_source =
                crate::package::source::read_sources(value).map_err(|(key, message)| {
                    ProjectError::BadSources {
                        file: file.to_path_buf(),
                        key,
                        message,
                    }
                })?;
        }
        if let Some(value) = doc.get("engine") {
            self.engine = Some(self.read_engine(file, value)?);
        }
        let Some(section) = doc.get("project") else {
            return Ok(());
        };
        let wrong =
            |key: String, expected: &'static str, got: &toml::Value| ProjectError::WrongType {
                file: file.to_path_buf(),
                key,
                expected,
                got: kind_of(got),
            };
        let table = section
            .as_table()
            .ok_or_else(|| wrong("project".into(), "a table", section))?;
        if let Some(key) = table.keys().find(|k| !PROJECT_KEYS.contains(&k.as_str())) {
            return Err(ProjectError::UnknownKey {
                file: file.to_path_buf(),
                key: key.clone(),
            });
        }
        let string = |key: &str| -> Result<Option<&str>, ProjectError> {
            match table.get(key) {
                None => Ok(None),
                Some(toml::Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.as_str())),
                Some(toml::Value::String(_)) => Err(ProjectError::WrongType {
                    file: file.to_path_buf(),
                    key: format!("project.{key}"),
                    expected: "a non-empty string",
                    got: "an empty string",
                }),
                Some(other) => Err(wrong(format!("project.{key}"), "a string", other)),
            }
        };
        self.id = string("id")?.map(str::to_string);
        self.scene = string("scene")?.map(PathBuf::from);
        self.input = string("input")?.map(PathBuf::from);
        match table.get("strict") {
            None => {}
            Some(toml::Value::Boolean(strict)) => self.strict = *strict,
            Some(other) => return Err(wrong("project.strict".into(), "true or false", other)),
        }
        self.save_version = match table.get("save_version") {
            None => 0,
            Some(toml::Value::Integer(v)) if *v >= 0 => *v,
            Some(toml::Value::Integer(_)) => {
                return Err(ProjectError::WrongType {
                    file: file.to_path_buf(),
                    key: "project.save_version".into(),
                    expected: "a whole number, 0 or more",
                    got: "a negative number",
                })
            }
            Some(other) => {
                return Err(wrong(
                    "project.save_version".into(),
                    "a whole number, 0 or more",
                    other,
                ))
            }
        };
        if let Some(value) = table.get("diagnostics") {
            self.allow = read_allow(file, value)?;
        }
        if let Some(value) = table.get("physics") {
            self.physics_layers = read_physics_layers(file, value)?;
            self.physics_gravity = read_physics_gravity(file, value)?;
        }
        if let Some(value) = table.get("ui") {
            self.ui_points = Some(ui_points::read_ui_points(file, value)?);
        }
        if let Some(value) = table.get("schemas") {
            let list = value
                .as_array()
                .ok_or_else(|| wrong("project.schemas".into(), "a list of strings", value))?;
            self.schemas = list
                .iter()
                .enumerate()
                .map(|(i, entry)| match entry {
                    toml::Value::String(s) if !s.trim().is_empty() => Ok(PathBuf::from(s)),
                    toml::Value::String(_) => Err(ProjectError::WrongType {
                        file: file.to_path_buf(),
                        key: format!("project.schemas[{i}]"),
                        expected: "a non-empty string",
                        got: "an empty string",
                    }),
                    other => Err(wrong(format!("project.schemas[{i}]"), "a string", other)),
                })
                .collect::<Result<_, _>>()?;
        }
        Ok(())
    }

    /// `[engine]` read, refused beside an `engine/` subtree, and its
    /// checkout looked up in the record `flint build` wrote (#2176).
    fn read_engine(
        &self,
        file: &Path,
        value: &toml::Value,
    ) -> Result<crate::package::engine::TaggedEngine, ProjectError> {
        use crate::package::engine;
        let (tag, git) =
            engine::read_engine(value).map_err(|(key, message)| ProjectError::BadEngine {
                file: file.to_path_buf(),
                key,
                message,
            })?;
        let subtree = self.root.join("engine");
        if is_engine_checkout(&subtree) {
            return Err(ProjectError::TwoEngines {
                file: file.to_path_buf(),
                tag,
                subtree,
            });
        }
        let mut tagged = engine::TaggedEngine {
            tag,
            git,
            checkout: None,
        };
        let url = tagged.url(self.package_source.as_deref());
        tagged.checkout = engine::checkout_for(&self.root, &tagged.tag, &url);
        Ok(tagged)
    }

    /// The engine folder `engine/` stands for: the tagged engine's checkout
    /// when `[engine]` names one and `flint build` has made it (#2176), else
    /// `<root>/engine`, the subtree, which may not be there.
    pub fn engine_dir(&self) -> PathBuf {
        self.engine
            .as_ref()
            .and_then(|e| e.checkout.clone())
            .unwrap_or_else(|| self.root.join("engine"))
    }

    /// A path from the root with its leading `engine/` read through
    /// [`engine_dir`](Self::engine_dir): `engine/schemas` names the tagged
    /// engine's `schemas/`. Any other path is under the root.
    pub fn under_root(&self, path: &Path) -> PathBuf {
        if self.engine.is_some() && starts_with_engine(path) {
            let mut parts = path.components();
            parts.next();
            return self.engine_dir().join(parts.as_path());
        }
        self.root.join(path)
    }

    /// Where this project's manifest is, or would be: `<root>/flint.toml`.
    pub fn manifest_path(&self) -> PathBuf {
        self.root.join(MANIFEST_FILE)
    }

    /// The manifest's schema directories under the root, in override order.
    /// Empty when the manifest names none.
    /// A leading `engine/` names a tagged engine's checkout (#2176).
    pub fn schema_dirs(&self) -> Vec<PathBuf> {
        self.schemas.iter().map(|s| self.under_root(s)).collect()
    }

    /// The manifest's default scene under the root.
    pub fn scene_path(&self) -> Option<PathBuf> {
        self.scene.as_ref().map(|s| self.root.join(s))
    }

    /// The manifest's input config under the root.
    pub fn input_path(&self) -> Option<PathBuf> {
        self.input.as_ref().map(|s| self.root.join(s))
    }

    /// The scene to open when none was named (`flint play` with no
    /// argument): the manifest's `[project] scene`, spelled from the
    /// working directory where it lies under it. With no such key, or a
    /// key naming a file that isn't there, the error says what to pass and
    /// where a default can be named.
    pub fn default_scene(&self) -> Result<PathBuf, NoDefaultScene> {
        // A root of `.` (a bundle's) adds nothing to the path
        let path = match &self.scene {
            Some(scene) if self.root == Path::new(".") => Some(scene.clone()),
            _ => self.scene_path(),
        };
        let Some(path) = path else {
            return Err(NoDefaultScene {
                manifest: self.manifest_path(),
                has_manifest: vfs::is_file(self.manifest_path()),
                names: None,
            });
        };
        if !vfs::is_file(&path) {
            return Err(NoDefaultScene {
                manifest: self.manifest_path(),
                has_manifest: true,
                names: Some(path),
            });
        }
        let from_here = std::env::current_dir()
            .ok()
            .and_then(|cwd| path.strip_prefix(cwd).ok().map(Path::to_path_buf));
        Ok(from_here.unwrap_or(path))
    }
}

/// No scene was named and the project names no default (or names one that
/// isn't there). Its message is the whole of what to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoDefaultScene {
    /// Where the manifest is, or would be.
    pub manifest: PathBuf,
    pub has_manifest: bool,
    /// The file `[project] scene` names, when it names one that is missing.
    pub names: Option<PathBuf>,
}

impl std::fmt::Display for NoDefaultScene {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let manifest = shown(&self.manifest);
        if let Some(scene) = &self.names {
            return write!(
                f,
                "no scene given, and the default scene is not a file: {} (named by \
                 `[project] scene` in {manifest}). Pass a scene, or fix the key",
                shown(scene)
            );
        }
        write!(
            f,
            "no scene given: pass one (a path to a .scene.toml), or name the project's \
             default with `scene = \"scenes/main.scene.toml\"` under [project] in {manifest}"
        )?;
        if !self.has_manifest {
            write!(f, " (there is no such file yet)")?;
        }
        Ok(())
    }
}

impl std::error::Error for NoDefaultScene {}

/// Where a list of schema directories came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaSource {
    /// `--schemas` flags: the whole list, nothing added.
    Flags,
    /// `[project] schemas` in this manifest file.
    Manifest(PathBuf),
    /// A list the host handed over (a bundle's manifest, a game embedding
    /// the player), with any `schemas/` beside the scene or one level up.
    Host,
    /// No flags and no manifest list: `schemas/` in the working directory,
    /// beside the scene and one level up, whichever exist.
    Discovery,
}

impl SchemaSource {
    /// One word for reports: `flags`, `manifest`, `host` or `discovery`.
    pub fn name(&self) -> &'static str {
        match self {
            SchemaSource::Flags => "flags",
            SchemaSource::Manifest(_) => "manifest",
            SchemaSource::Host => "host",
            SchemaSource::Discovery => "discovery",
        }
    }
}

impl std::fmt::Display for SchemaSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SchemaSource::Flags => f.write_str("--schemas"),
            SchemaSource::Manifest(file) => write!(f, "`schemas` in {}", file.display()),
            SchemaSource::Host => f.write_str("the bundle or the embedding game"),
            SchemaSource::Discovery => f.write_str(
                "discovery: schemas/ in the working directory, beside the scene and one level up",
            ),
        }
    }
}

/// The schema directories a run loads, in override order (a later one wins),
/// and where the list came from. Made by [`schema_dirs`] (every command and
/// the viewer) or [`host_schema_dirs`] (a bundle, an embedding game).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaDirs {
    pub dirs: Vec<PathBuf>,
    pub source: SchemaSource,
    /// TEMPORARY, for one release (ADR 0114, decision 3: a change of order
    /// is logged for one release, then the log goes; #765). With flags and
    /// a scene: the `schemas/` beside the scene or one level up that the
    /// commands used to add to the flags and no longer do, less any the
    /// flags name themselves. Empty otherwise.
    /// [`dropped_warnings`](Self::dropped_warnings) words them.
    pub dropped: Vec<PathBuf>,
    /// The packages the project's `[packages]` lets in, held to the engine's
    /// manifests (#1334): only theirs are among `dirs`. `None` with no
    /// `[packages]` key (every package's schemas load), or with no engine
    /// among the directories to read the manifests from.
    pub packages: Option<crate::package::InUse>,
}

impl Default for SchemaDirs {
    /// No directories yet, to be discovered: what a player holds before its
    /// host says anything.
    fn default() -> Self {
        Self {
            dirs: Vec::new(),
            source: SchemaSource::Discovery,
            dropped: Vec::new(),
            packages: None,
        }
    }
}

/// Why the schema directories could not be named.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SchemaDirsError {
    /// A directory named by a flag or the manifest isn't there.
    #[error("schema directory not found: {} (named by {named_by})", dir.display())]
    Missing {
        dir: PathBuf,
        named_by: SchemaSource,
    },
    /// The project's manifest could not be read.
    #[error(transparent)]
    Project(#[from] ProjectError),
    /// `[engine] tag` names an engine this machine has no checkout of yet,
    /// and the schema list names `engine/` (#2176).
    #[error(
        "{}: `[engine] tag = \"{tag}\"` has no checkout on this machine yet, and \
         `[project] schemas` names engine/: run `flint build`, which fetches it",
        file.display()
    )]
    EngineNotCheckedOut { file: PathBuf, tag: String },
    /// `[packages]` names a package the engine doesn't have, or leaves out
    /// one that can't be (#1334): each line's `bad-manifest`.
    #[error("{}: [packages]: {}", file.display(), problems.iter().map(|d| d.one_line()).collect::<Vec<_>>().join("; "))]
    Packages {
        file: PathBuf,
        problems: Vec<crate::diagnostic::Diagnostic>,
    },
}

/// The one answer to "which schema directories?" (ADR 0114, decision 3).
///
/// - `flags` (the `--schemas` values) if any were given: they are the whole
///   list.
/// - Else `[project] schemas` of the project `scene` belongs to (the working
///   directory's when there is no scene, the `--project` one when given).
/// - Else discovery, as before there were manifests: `schemas/` in the
///   working directory, beside the scene and one level up, whichever exist.
///
/// A directory that a flag or the manifest names and that isn't there is an
/// error naming it and who named it. Discovery only returns what exists, so
/// its list may be empty.
///
/// Whichever way, an engine schema directory brings its packages' schemas
/// right after it ([`package_schema_dirs`], #1332): `--schemas schemas` in
/// this checkout is `schemas`, `packages/living/schemas`,
/// `packages/music/schemas`.
pub fn schema_dirs(
    scene: Option<&Path>,
    flags: &[impl AsRef<Path>],
) -> Result<SchemaDirs, SchemaDirsError> {
    if !flags.is_empty() {
        let dirs = flags.iter().map(|f| f.as_ref().to_path_buf()).collect();
        // The flags name the directories; the project still says which
        // packages are in (a manifest that doesn't read lets every one in,
        // as the flags never read it before)
        let project = match scene {
            Some(scene) => Project::for_path(scene),
            None => Project::current(),
        };
        let list = project.ok().and_then(|p| p.packages);
        let mut resolved = named(dirs, SchemaSource::Flags, list.as_ref())?;
        // TEMPORARY, for one release (ADR 0114 decision 3): what the old
        // rule would have added to these flags
        if let Some(scene) = scene {
            let mut beside = Vec::new();
            add_dirs_beside(scene, &mut beside);
            let named: Vec<String> = resolved.dirs.iter().map(|d| same_dir_key(d)).collect();
            beside.retain(|d| !named.contains(&same_dir_key(d)));
            resolved.dropped = beside;
        }
        return Ok(resolved);
    }
    let project = match scene {
        Some(scene) => Project::for_path(scene)?,
        None => Project::current()?,
    };
    if !project.schemas.is_empty() {
        if let Some(e) = project.engine.as_ref().filter(|e| e.checkout.is_none()) {
            if project.schemas.iter().any(|s| starts_with_engine(s)) {
                return Err(SchemaDirsError::EngineNotCheckedOut {
                    file: project.manifest_path(),
                    tag: e.tag.clone(),
                });
            }
        }
        let source = SchemaSource::Manifest(project.manifest_path());
        return named(project.schema_dirs(), source, project.packages.as_ref());
    }
    let mut dirs = Vec::new();
    if vfs::is_dir("schemas") {
        dirs.push(PathBuf::from("schemas"));
    }
    if let Some(scene) = scene {
        add_dirs_beside(scene, &mut dirs);
    }
    let (dirs, packages) = with_packages(dirs, project.packages.as_ref())?;
    Ok(SchemaDirs {
        dirs,
        source: SchemaSource::Discovery,
        dropped: Vec::new(),
        packages,
    })
}

/// The directories of a list the host already settled (a bundle's manifest,
/// a game embedding the player): those of `listed` that exist, then any
/// `schemas/` beside `scene` or one level up. Nothing here is an error; the
/// packer checked the list when it wrote it.
pub fn host_schema_dirs(listed: &[impl AsRef<Path>], scene: Option<&Path>) -> SchemaDirs {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for dir in listed {
        let dir = dir.as_ref();
        if vfs::is_dir(dir) && !dirs.iter().any(|d| d == dir) {
            dirs.push(dir.to_path_buf());
        }
    }
    if let Some(scene) = scene {
        add_dirs_beside(scene, &mut dirs);
    }
    SchemaDirs {
        dirs: bring_packages(dirs),
        source: SchemaSource::Host,
        dropped: Vec::new(),
        packages: None,
    }
}

/// The schema directories of a game whose files were packed where the
/// packer put the engine's schemas, as an Android APK unpacks into the app's
/// files (#797): the scene's manifest list when its project names one, as
/// every other host reads it (so a game that lists `engine/schemas/examples`
/// gets the room-builder archetypes), else `packed` as a host list, the
/// pair the packer copied in for a game with no manifest list. A manifest
/// naming a directory that wasn't packed is [`schema_dirs`]'s error.
pub fn packed_schema_dirs(
    scene: &Path,
    packed: &[impl AsRef<Path>],
) -> Result<SchemaDirs, SchemaDirsError> {
    let resolved = schema_dirs(Some(scene), &[] as &[&Path])?;
    if resolved.source != SchemaSource::Discovery {
        return Ok(resolved);
    }
    Ok(host_schema_dirs(packed, Some(scene)))
}

impl SchemaDirs {
    /// The list less every package schema directory (`<..>/packages/<name>/schemas`,
    /// [`package_named_by`]) of a package `lacks` names: what a player that
    /// was built or launched without a package reads (#1529), so it doesn't
    /// know that package's components and tables, whatever the disk or a
    /// bundle holds. The engine's own directories and the game's stay.
    ///
    /// A package's part with another (#1863, [`with_part_named_by`]) goes
    /// when either package is lacking: what it extends, or whose it is.
    pub fn without_packages(mut self, lacks: impl Fn(&str) -> bool) -> Self {
        self.dirs.retain(|dir| {
            package_named_by(dir).is_none_or(|name| !lacks(&name))
                && with_part_named_by(dir).is_none_or(|(of, with)| !lacks(&of) && !lacks(&with))
        });
        self
    }

    /// TEMPORARY, for one release (ADR 0114 decision 3, #765): one line for
    /// each directory in [`dropped`](Self::dropped), for a command that
    /// used to add it to its `--schemas` flags (play, render, validate, the
    /// spline editor, `flint-player`) to print on stderr. Never stdout:
    /// `flint render --report json` owns that.
    pub fn dropped_warnings(&self) -> Vec<String> {
        self.dropped
            .iter()
            .map(|dir| {
                format!(
                    "warning: {} is no longer added to --schemas: the flags are the whole \
                     list now. Pass it with another --schemas, or list it under \
                     [project] schemas in flint.toml",
                    dir.display()
                )
            })
            .collect()
    }

    /// The directories for the scene a transition leads to. Flags stay as
    /// they are. A manifest's list is read again, since the new scene may
    /// belong to another project. A discovered or host list keeps what it
    /// has and gains whatever lies beside the new scene, as the player
    /// always did.
    pub fn for_scene(&self, scene: &Path) -> Result<SchemaDirs, SchemaDirsError> {
        match self.source {
            SchemaSource::Flags => Ok(self.clone()),
            SchemaSource::Host => {
                let mut next = self.clone();
                add_dirs_beside(scene, &mut next.dirs);
                next.dirs = bring_packages(next.dirs);
                Ok(next)
            }
            SchemaSource::Manifest(_) | SchemaSource::Discovery => {
                let mut next = schema_dirs(Some(scene), &[] as &[&Path])?;
                if self.source == SchemaSource::Discovery && next.source == SchemaSource::Discovery
                {
                    let found = std::mem::replace(&mut next.dirs, self.dirs.clone());
                    for dir in found {
                        if !next.dirs.contains(&dir) {
                            next.dirs.push(dir);
                        }
                    }
                }
                Ok(next)
            }
        }
    }
}

/// A list somebody named: every directory in it has to be there.
fn named(
    dirs: Vec<PathBuf>,
    source: SchemaSource,
    list: Option<&crate::package::PackageList>,
) -> Result<SchemaDirs, SchemaDirsError> {
    if let Some(dir) = dirs.iter().find(|d| !vfs::is_dir(d)) {
        return Err(SchemaDirsError::Missing {
            dir: dir.clone(),
            named_by: source,
        });
    }
    let (dirs, packages) = with_packages(dirs, list)?;
    Ok(SchemaDirs {
        dirs,
        source,
        dropped: Vec::new(),
        packages,
    })
}

/// The schema directories the engine's packages bring with an engine schema
/// directory (ADR 0136 decision 8, #1332), as `(package, directory)` in the
/// fixed order, by package name: `<engine>/packages/<name>/schemas` for each
/// package that has one, spelled from `dir` (`schemas` brings
/// `packages/living/schemas`, `engine/schemas` brings
/// `engine/packages/living/schemas`).
///
/// `dir` is an engine schema directory when the kernel's manifest,
/// `packages/engine/package.toml`, stands beside it: the engine's own
/// checkout, a game's `engine/` subtree, `--schemas ../Flint/schemas`, an
/// Android game's unpacked `engine/`. Any other directory brings nothing.
/// Read through the vfs; nothing here is an error.
pub fn package_schema_dirs(dir: &Path) -> Vec<(String, PathBuf)> {
    let Some(engine) = dir.parent() else {
        return Vec::new();
    };
    let packages = engine.join(crate::package::PACKAGES_DIR);
    let kernel = packages
        .join(KERNEL_PACKAGE)
        .join(crate::package::MANIFEST_FILE);
    if !vfs::is_file(&kernel) {
        return Vec::new();
    }
    schemas_in(&packages)
}

/// Each package `flint build` fetched for the game at `root` that has a
/// schema directory (#2171), by name.
fn fetched_schemas(root: Option<&Path>) -> Vec<(String, PathBuf)> {
    let Some(root) = root else {
        return Vec::new();
    };
    crate::package::source::fetched_manifests(root)
        .into_iter()
        .filter_map(|(row, file)| {
            let schemas = file.parent()?.join(PACKAGE_SCHEMAS_DIR);
            vfs::is_dir(&schemas).then_some((row.name, schemas))
        })
        .collect()
}

/// Each package's schema directory in a package folder, by name.
fn schemas_in(packages: &Path) -> Vec<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = vfs::read_dir(packages)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|package| {
            let name = package.file_name()?.to_string_lossy().into_owned();
            let schemas = package.join(PACKAGE_SCHEMAS_DIR);
            vfs::is_dir(&schemas).then_some((name, schemas))
        })
        .collect();
    found.sort();
    found
}

/// A game's own package folder (#1562): the `packages/` beside a schema
/// directory that is no engine's (a game's `schemas`), in a folder with a
/// `flint.toml`, when it is there. Its packages' schemas follow that
/// directory as the engine's follow the engine's, and a `[packages]` list
/// is held to its manifests too.
pub fn game_packages_beside(dir: &Path) -> Option<PathBuf> {
    let root = dir.parent()?;
    let packages = root.join(crate::package::PACKAGES_DIR);
    (vfs::is_dir(&packages)
        && vfs::is_file(root.join(MANIFEST_FILE))
        && !is_engine_packages(&packages)
        && !is_engine_checkout(root))
    .then_some(packages)
}

/// The root of the game whose schema directory is among `dirs`: the
/// folder above one that holds a `flint.toml` and is no engine checkout.
/// Where `flint build` wrote the packages it fetched (#2171).
pub fn game_root_of(dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter().find_map(|d| {
        let root = d.parent()?;
        (vfs::is_file(root.join(MANIFEST_FILE)) && !is_engine_checkout(root))
            .then(|| root.to_path_buf())
    })
}

/// The kernel's package, whose manifest marks an engine tree.
const KERNEL_PACKAGE: &str = "engine";

/// A package's schemas: the folder of that name beside its manifest, laid
/// out as the engine's are (ADR 0136 decision 8).
pub const PACKAGE_SCHEMAS_DIR: &str = "schemas";

/// The folder of a package's schema parts with other packages (#1863):
/// `packages/<name>/schemas/with/<other>/`, each laid out as a schema
/// directory is, the schema half of the manifest's `[with.<other>]`. The
/// grass package's `with/terrain/` adds the `grass.*` fields to the
/// terrain's component. A part comes into a list only when both packages'
/// schemas do ([`with_parts`]), so a project without one of them reads
/// none of it. A schema directory's loader reads only its `components/`,
/// `archetypes/` and `scene/`, so the part is no part of the package's own
/// directory.
pub const WITH_PARTS_DIR: &str = "with";

/// `(package, other)` when `dir` is a package's schema part with another,
/// `<..>/packages/<package>/schemas/with/<other>` ([`WITH_PARTS_DIR`]).
/// Read from the path alone, as [`package_named_by`] is.
pub fn with_part_named_by(dir: &Path) -> Option<(String, String)> {
    let other = dir.file_name()?.to_string_lossy().into_owned();
    let with = dir.parent()?;
    if with.file_name()? != WITH_PARTS_DIR {
        return None;
    }
    Some((package_named_by(with.parent()?)?, other))
}

/// `dirs` with each package schema directory's parts with the others
/// (#1863): a part of package P with Q, when the list has both P's and Q's
/// schema directories, goes right after the later of the two, so what it
/// extends has loaded, and before whatever the list has next (a game's own
/// layer, which may extend it in turn). A part the list already names is
/// left where it is.
fn with_parts(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let named: Vec<Option<String>> = dirs.iter().map(|d| package_named_by(d)).collect();
    let listed: Vec<String> = dirs.iter().map(|d| same_dir_key(d)).collect();
    let mut after: Vec<Vec<PathBuf>> = vec![Vec::new(); dirs.len()];
    for (at, dir) in dirs.iter().enumerate() {
        if named[at].is_none() {
            continue;
        }
        let mut parts = vfs::read_dir(dir.join(WITH_PARTS_DIR)).unwrap_or_default();
        parts.retain(|p| vfs::is_dir(p));
        parts.sort();
        for part in parts {
            let Some(other) = part.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            let Some(theirs) = named
                .iter()
                .position(|n| n.as_deref() == Some(other.as_str()))
            else {
                continue;
            };
            if !listed.contains(&same_dir_key(&part)) {
                after[at.max(theirs)].push(part);
            }
        }
    }
    dirs.into_iter()
        .zip(after)
        .flat_map(|(dir, parts)| std::iter::once(dir).chain(parts))
        .collect()
}

/// [`with_packages`] with every package in: a host's list, which the
/// packer settled.
fn bring_packages(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    with_packages(dirs, None)
        .map(|(dirs, _)| dirs)
        .unwrap_or_default()
}

/// `dirs` with each engine schema directory followed by the package
/// directories it brings ([`package_schema_dirs`]), in their fixed order. A
/// package directory the list already names, anywhere, is left where the
/// list put it, so a list that spells them out (a bundle's) reads the same.
///
/// With a `[packages]` list (#1334) only the packages it lets in are
/// brought, and a package directory the list names for one it leaves out is
/// dropped; the [`InUse`](crate::package::InUse) that decided it comes back
/// beside them. Its mistakes are [`SchemaDirsError::Packages`]. With no
/// engine among `dirs` there are no manifests to hold the list to, and
/// nothing is left out.
fn with_packages(
    dirs: Vec<PathBuf>,
    list: Option<&crate::package::PackageList>,
) -> Result<(Vec<PathBuf>, Option<crate::package::InUse>), SchemaDirsError> {
    let game = dirs.iter().find_map(|d| game_packages_beside(d));
    let in_use = packages_in_use(list, &dirs)?;
    // What `flint build` fetched for the game (#2171): each in place of the
    // engine's package of its name
    let fetched = fetched_schemas(list.and_then(|l| l.file.parent()));
    let wanted = |name: &str| in_use.as_ref().is_none_or(|u| u.is_on(name));
    let dirs: Vec<PathBuf> = dirs
        .into_iter()
        .filter(|d| package_of_schema_dir(d).is_none_or(|(_, name)| wanted(&name)))
        .filter(|d| with_part_named_by(d).is_none_or(|(of, with)| wanted(&of) && wanted(&with)))
        .collect();
    let mut listed: Vec<String> = Vec::new();
    let mut out = Vec::with_capacity(dirs.len());
    for dir in &dirs {
        listed.push(same_dir_key(dir));
    }
    for dir in dirs {
        let mut brings = package_schema_dirs(&dir);
        if !brings.is_empty() && !fetched.is_empty() {
            brings.retain(|(name, _)| !fetched.iter().any(|(f, _)| f == name));
            brings.extend(fetched.iter().cloned());
            brings.sort();
        }
        if let Some(own) = game_packages_beside(&dir).filter(|own| Some(own) == game.as_ref()) {
            brings.extend(schemas_in(&own));
        }
        out.push(dir);
        for (name, package) in brings {
            if !wanted(&name) {
                continue;
            }
            let key = same_dir_key(&package);
            if !listed.contains(&key) {
                listed.push(key);
                out.push(package);
            }
        }
    }
    Ok((with_parts(out), in_use))
}

/// What `list` (a project's `[packages]`) lets in, held to the manifests of
/// the first engine among `dirs` ([`engine_packages_for`]): the answer every
/// schema list is filtered by, and what `flint bundle` packs by (#1529).
/// `None` with no list, or with no engine among `dirs` to read the
/// manifests from; the list's mistakes are [`SchemaDirsError::Packages`].
pub fn packages_in_use(
    list: Option<&crate::package::PackageList>,
    dirs: &[PathBuf],
) -> Result<Option<crate::package::InUse>, SchemaDirsError> {
    let (Some(list), Some(packages_dir)) = (list, engine_packages_for(dirs)) else {
        return Ok(None);
    };
    // The engine's packages, then the game's own (#1562)
    let game = dirs.iter().find_map(|d| game_packages_beside(d));
    let packages =
        crate::package::Packages::read_for(&packages_dir, game.as_deref(), list.file.parent());
    crate::package::InUse::resolve(list, &packages)
        .map(Some)
        .map_err(|problems| SchemaDirsError::Packages {
            file: list.file.clone(),
            problems,
        })
}

/// The engine's package folder (`<engine>/packages`) of the first engine
/// schema directory, or package schema directory, in `dirs`: where the
/// manifests that hold a `[packages]` list are read (#1334).
pub fn engine_packages_for(dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter().find_map(|d| engine_packages_of(d))
}

/// The engine package folder an engine schema directory, or a package's
/// schema directory, belongs to: `<engine>/packages`.
fn engine_packages_of(dir: &Path) -> Option<PathBuf> {
    if let Some((packages, _)) = package_of_schema_dir(dir) {
        return Some(packages);
    }
    let packages = dir.parent()?.join(crate::package::PACKAGES_DIR);
    is_engine_packages(&packages).then_some(packages)
}

/// Whether `dir` is an engine's package folder: the kernel's manifest is
/// in it.
fn is_engine_packages(dir: &Path) -> bool {
    vfs::is_file(dir.join(KERNEL_PACKAGE).join(crate::package::MANIFEST_FILE))
}

/// The package whose schema directory `dir` is laid out as: `name` for
/// `<..>/packages/<name>/schemas`, the place the engine's tree and a bundle
/// both keep one (#1332). Unlike the resolver's own test it reads no
/// manifest, since a bundle packs only the schemas: it is for a host that
/// knows which packages it has and drops the rest
/// ([`SchemaDirs::without_packages`]).
pub fn package_named_by(dir: &Path) -> Option<String> {
    if dir.file_name()? != PACKAGE_SCHEMAS_DIR {
        return None;
    }
    let package = dir.parent()?;
    (package.parent()?.file_name()? == crate::package::PACKAGES_DIR)
        .then(|| {
            package
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .flatten()
}

/// `(<engine>/packages, name)` when `dir` is a package's schema directory,
/// `<engine>/packages/<name>/schemas`.
fn package_of_schema_dir(dir: &Path) -> Option<(PathBuf, String)> {
    if dir.file_name()? != PACKAGE_SCHEMAS_DIR {
        return None;
    }
    let package = dir.parent()?;
    let name = package.file_name()?.to_string_lossy().into_owned();
    let packages = package.parent()?;
    (packages.file_name()? == crate::package::PACKAGES_DIR && is_engine_packages(packages))
        .then(|| (packages.to_path_buf(), name))
}

/// Whether `path`, from a project's root, starts with `engine/`.
fn starts_with_engine(path: &Path) -> bool {
    path.components().next() == Some(Component::Normal("engine".as_ref()))
}

/// Whether `dir` is the root of a Flint engine checkout: the one marker
/// [`Project::discover`] passes through (`crates/flint-core/Cargo.toml`).
pub fn is_engine_checkout(dir: &Path) -> bool {
    vfs::is_file(dir.join("crates/flint-core/Cargo.toml"))
}

/// Whether `path` lies inside a Flint engine checkout: the engine's own
/// repository, or the `engine/` subtree a game carries. How a schema file is
/// told to be the engine's rather than a game's (ADR 0115 decision 3: an old
/// type spelling is rewritten in the engine's files and warned about in a
/// game's), wherever the checkout is and however the directory was named
/// (`--schemas ../Flint/schemas` as much as `engine/schemas`).
pub fn in_engine_checkout(path: &Path) -> bool {
    let mut dir = Some(anchor(path));
    while let Some(d) = dir {
        if is_engine_checkout(&d) {
            return true;
        }
        dir = parent_dir(&d);
    }
    false
}

/// One spelling for a directory, so `schemas`, `./schemas` and an absolute
/// path to the same folder compare equal: taken from the working directory
/// as [`anchor`] does, `.` and `..` folded, and without case on Windows.
/// Whether two paths name one file or folder, however each is spelled
/// (relative or absolute, `.` and `..`, and without case on Windows).
/// Nothing is read: a link is not followed.
pub fn same_path(a: &Path, b: &Path) -> bool {
    a == b || same_dir_key(a) == same_dir_key(b)
}

fn same_dir_key(dir: &Path) -> String {
    let key = vfs::normalize(&anchor(dir));
    if cfg!(windows) {
        key.to_lowercase()
    } else {
        key
    }
}

/// `schemas/` beside a scene and one level up, appended where they exist
/// and aren't listed yet. The whole of what "discovery" means for a scene.
fn add_dirs_beside(scene: &Path, dirs: &mut Vec<PathBuf>) {
    // `shots/../x.scene.toml`'s folder one level up is the game's parent,
    // not `shots` (#1703)
    let scene = clean_path(scene);
    let scene_dir = scene.parent().unwrap_or_else(|| Path::new("."));
    for dir in [Some(scene_dir), scene_dir.parent()].into_iter().flatten() {
        let schemas = dir.join("schemas");
        if vfs::is_dir(&schemas) && !dirs.contains(&schemas) {
            dirs.push(schemas);
        }
    }
}

fn marker(dir: &Path, home: Option<&Path>) -> Option<Found> {
    if vfs::is_file(dir.join(MANIFEST_FILE)) {
        return Some(Found::Manifest);
    }
    if vfs::is_dir(dir.join(".flint")) && Some(dir) != home {
        return Some(Found::StateDir);
    }
    if vfs::is_dir(dir.join("schemas"))
        && (vfs::is_dir(dir.join("levels")) || vfs::is_dir(dir.join("scenes")))
    {
        return Some(Found::Layout);
    }
    None
}

/// `[project.diagnostics]`: a table holding `allow`, a list of
/// [`Allow`](crate::diagnostic::Allow) entries.
/// `[project.physics]`: `layers`, a list of distinct non-empty names
/// (`default` may be among them; it is always the first layer), at most
/// [`MAX_PHYSICS_LAYERS`] others; and `gravity`, which
/// [`read_physics_gravity`] reads.
fn read_physics_layers(file: &Path, value: &toml::Value) -> Result<Vec<String>, ProjectError> {
    let bad = |key: &str, message: String| ProjectError::BadPhysics {
        file: file.to_path_buf(),
        key: key.to_string(),
        message,
    };
    let table = value.as_table().ok_or_else(|| ProjectError::WrongType {
        file: file.to_path_buf(),
        key: "project.physics".into(),
        expected: "a table",
        got: kind_of(value),
    })?;
    if let Some(key) = table.keys().find(|k| !PHYSICS_KEYS.contains(&k.as_str())) {
        return Err(bad(
            &format!("project.physics.{key}"),
            "unknown key (the keys are `layers` and `gravity`)".into(),
        ));
    }
    let Some(list) = table.get("layers") else {
        return Ok(Vec::new());
    };
    let list = list.as_array().ok_or_else(|| ProjectError::WrongType {
        file: file.to_path_buf(),
        key: "project.physics.layers".into(),
        expected: "a list of layer names",
        got: kind_of(list),
    })?;
    let mut names: Vec<String> = Vec::new();
    for (i, entry) in list.iter().enumerate() {
        let key = format!("project.physics.layers[{i}]");
        let Some(name) = entry.as_str() else {
            return Err(ProjectError::WrongType {
                file: file.to_path_buf(),
                key,
                expected: "a string",
                got: kind_of(entry),
            });
        };
        let name = name.trim();
        if name.is_empty() {
            return Err(bad(&key, "a layer name is empty".into()));
        }
        if names.iter().any(|n| n == name) {
            return Err(bad(&key, format!("`{name}` is listed twice")));
        }
        names.push(name.to_string());
    }
    let others = names.iter().filter(|n| n.as_str() != "default").count();
    if others > MAX_PHYSICS_LAYERS {
        return Err(bad(
            "project.physics.layers",
            format!(
                "{others} layers besides `default`; Rapier has 32 collision groups, so at most {MAX_PHYSICS_LAYERS}"
            ),
        ));
    }
    Ok(names)
}

/// The keys `[project.physics]` takes.
const PHYSICS_KEYS: [&str; 2] = ["layers", "gravity"];

/// `[project.physics] gravity` (#1774): three finite numbers, metres a
/// second a second (`[0, -1.62, 0]` is the Moon's). The table is known to
/// be one: [`read_physics_layers`] reads it first.
/// `[build] without = ["sound", "gamepad"]` (#1531): a list of names, each
/// once. Whether a name is an option is `flint build`'s to say.
fn read_build_without(file: &Path, value: &toml::Value) -> Result<Vec<String>, ProjectError> {
    let bad = |key: String, message: String| ProjectError::BadBuild {
        file: file.to_path_buf(),
        key,
        message,
    };
    let table = value.as_table().ok_or_else(|| {
        bad(
            "build".into(),
            format!("must be a table, found {}", kind_of(value)),
        )
    })?;
    if let Some(key) = table.keys().find(|k| k.as_str() != "without") {
        return Err(bad(
            format!("build.{key}"),
            "unknown key (the one key is `without`, the build options to leave out)".into(),
        ));
    }
    let Some(list) = table.get("without") else {
        return Ok(Vec::new());
    };
    let list = list.as_array().ok_or_else(|| {
        bad(
            "build.without".into(),
            format!("must be a list of option names, found {}", kind_of(list)),
        )
    })?;
    let mut names: Vec<String> = Vec::new();
    for (i, entry) in list.iter().enumerate() {
        let key = format!("build.without[{i}]");
        match entry {
            toml::Value::String(s) if !s.trim().is_empty() => {
                if names.contains(s) {
                    return Err(bad(key, format!("`{s}` is named twice")));
                }
                names.push(s.clone());
            }
            toml::Value::String(_) => return Err(bad(key, "an empty name".into())),
            other => {
                return Err(bad(
                    key,
                    format!("must be an option's name, found {}", kind_of(other)),
                ))
            }
        }
    }
    Ok(names)
}

fn read_physics_gravity(file: &Path, value: &toml::Value) -> Result<Option<Gravity>, ProjectError> {
    let Some(gravity) = value.get("gravity") else {
        return Ok(None);
    };
    let key = "project.physics.gravity";
    let wrong = || ProjectError::WrongType {
        file: file.to_path_buf(),
        key: key.into(),
        expected: "three numbers, [x, y, z] in metres a second a second",
        got: kind_of(gravity),
    };
    let list = gravity
        .as_array()
        .filter(|l| l.len() == 3)
        .ok_or_else(wrong)?;
    let mut out = [0.0f32; 3];
    for (slot, entry) in out.iter_mut().zip(list) {
        let v = crate::toml_util::toml_f64(entry).ok_or_else(wrong)?;
        if !v.is_finite() {
            return Err(ProjectError::BadPhysics {
                file: file.to_path_buf(),
                key: key.into(),
                message: format!("{v} is not a finite number"),
            });
        }
        *slot = v as f32;
    }
    // A finite f64 past f32's range is no gravity either
    Gravity::new(out)
        .map(Some)
        .ok_or_else(|| ProjectError::BadPhysics {
            file: file.to_path_buf(),
            key: key.into(),
            message: format!("{out:?} is past what an f32 holds"),
        })
}

fn read_allow(
    file: &Path,
    value: &toml::Value,
) -> Result<Vec<crate::diagnostic::Allow>, ProjectError> {
    let wrong = |key: &str, expected: &'static str, got: &toml::Value| ProjectError::WrongType {
        file: file.to_path_buf(),
        key: key.to_string(),
        expected,
        got: kind_of(got),
    };
    let table = value
        .as_table()
        .ok_or_else(|| wrong("project.diagnostics", "a table", value))?;
    if let Some(key) = table.keys().find(|k| k.as_str() != "allow") {
        return Err(ProjectError::BadDiagnostics {
            file: file.to_path_buf(),
            key: format!("project.diagnostics.{key}"),
            message: "unknown key (the one key is `allow`)".to_string(),
        });
    }
    let Some(list) = table.get("allow") else {
        return Ok(Vec::new());
    };
    let list = list.as_array().ok_or_else(|| {
        wrong(
            "project.diagnostics.allow",
            "a list of strings like \"unknown-field:material.wetness\"",
            list,
        )
    })?;
    list.iter()
        .enumerate()
        .map(|(i, entry)| {
            let key = format!("project.diagnostics.allow[{i}]");
            let text = entry
                .as_str()
                .ok_or_else(|| wrong(&key, "a string", entry))?;
            crate::diagnostic::Allow::parse(text).map_err(|message| ProjectError::BadDiagnostics {
                file: file.to_path_buf(),
                key,
                message,
            })
        })
        .collect()
}

fn kind_of(value: &toml::Value) -> &'static str {
    match value {
        toml::Value::String(_) => "a string",
        toml::Value::Integer(_) => "an integer",
        toml::Value::Float(_) => "a float",
        toml::Value::Boolean(_) => "a boolean",
        toml::Value::Datetime(_) => "a date",
        toml::Value::Array(_) => "a list",
        toml::Value::Table(_) => "a table",
    }
}

/// A path with its `.` parts dropped and each `..` folded into the part
/// before it, without asking the disk (#1703). A `..` with nothing before it
/// to fold stays, so a relative path stays relative and means the same; one
/// at a root (`/..`, `C:\..`) is dropped, as the system takes it. Nothing is
/// read, so a link is not followed: `a/link/..` is `a`. The empty path, and
/// one that folds away whole, is `.`. A path with no `.` or `..` part comes
/// back as it was spelled, slashes and all.
///
/// What a walk up from a file starts from: `shots/../x.scene.toml`'s folder
/// is spelled `shots/..`, which has no parent by its spelling, so a walk
/// from it stopped at once and found no project.
pub fn clean_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let dotted = path
        .components()
        .any(|c| matches!(c, Component::CurDir | Component::ParentDir));
    if dotted || path.as_os_str().is_empty() {
        fold_parts(path)
    } else {
        path.to_path_buf()
    }
}

/// [`clean_path`]'s folding, the path always put back together by part.
fn fold_parts(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut parts: Vec<Component> = Vec::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => match parts.last() {
                Some(Component::Normal(_)) => {
                    parts.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => parts.push(part),
            },
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return PathBuf::from(".");
    }
    parts.iter().collect()
}

/// Where a path is walked from, [`clean_path`]ed so its spelling is where it
/// really is. An absolute path is itself. A relative one is taken from the
/// working directory when that directory is in the file source (the disk),
/// and otherwise is the source's own: cleaned of `.` and folded `..`, with
/// `.` for the source's root.
fn anchor(p: &Path) -> PathBuf {
    if p.is_absolute() {
        return clean_path(p);
    }
    match std::env::current_dir() {
        // Put back together by part, so `.` is the working directory itself
        Ok(cwd) if vfs::is_dir(&cwd) => fold_parts(&cwd.join(p)),
        _ => {
            let clean = vfs::normalize(p);
            if clean.is_empty() {
                PathBuf::from(".")
            } else {
                PathBuf::from(clean)
            }
        }
    }
}

/// The directory above `dir` in the walk, if there is one. A relative path
/// climbs to `.`, the file source's root, and stops there; one that leads out
/// of the source (`..`) stops where it is.
fn parent_dir(dir: &Path) -> Option<PathBuf> {
    if dir == Path::new(".") || dir.file_name().is_none() {
        // `.`, a filesystem root, or a path ending in `..`.
        return None;
    }
    let parent = dir.parent()?;
    Some(if parent.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        parent.to_path_buf()
    })
}

/// The folder a file is in; the path itself when it has none.
fn parent_of(path: &Path) -> PathBuf {
    parent_dir(path).unwrap_or_else(|| path.to_path_buf())
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfs::MemorySource;
    use std::sync::Arc;

    /// Run `f` over a memory source holding `files`. A path ending in `/`
    /// stands for a directory: it gets a placeholder file inside.
    fn with_files<R>(files: &[(&str, &str)], f: impl FnOnce() -> R) -> R {
        let mut source = MemorySource::new();
        for (path, text) in files {
            if path.ends_with('/') {
                source.insert(format!("{path}.keep"), *text);
            } else {
                source.insert(path, *text);
            }
        }
        vfs::scoped(Arc::new(source), f)
    }

    fn discover(start: &str) -> Result<Project, ProjectError> {
        Project::discover_with_home(Path::new(start), None)
    }

    const FULL: &str = r#"
[project]
id = "float"
schemas = ["engine/schemas", "schemas"]
scene = "scenes/main.scene.toml"
input = "config/input.toml"
strict = true
"#;

    #[test]
    fn manifest_is_found_from_a_scene_and_every_key_is_read() {
        with_files(
            &[
                ("game/flint.toml", FULL),
                ("game/scenes/deep/a.scene.toml", ""),
            ],
            || {
                let p = discover("game/scenes/deep/a.scene.toml").unwrap();
                assert_eq!(p.root, Path::new("game"));
                assert_eq!(p.found, Found::Manifest);
                assert_eq!(p.id.as_deref(), Some("float"));
                assert_eq!(
                    p.schemas,
                    [PathBuf::from("engine/schemas"), PathBuf::from("schemas")]
                );
                assert_eq!(
                    p.scene.as_deref(),
                    Some(Path::new("scenes/main.scene.toml"))
                );
                assert_eq!(p.input.as_deref(), Some(Path::new("config/input.toml")));
                assert!(p.strict, "[project] strict (ADR 0115)");
                assert_eq!(p.manifest_path(), Path::new("game").join("flint.toml"));
                assert_eq!(
                    p.schema_dirs(),
                    [
                        Path::new("game").join("engine/schemas"),
                        Path::new("game").join("schemas")
                    ]
                );
                assert_eq!(
                    p.scene_path(),
                    Some(Path::new("game").join("scenes/main.scene.toml"))
                );
                assert_eq!(
                    p.input_path(),
                    Some(Path::new("game").join("config/input.toml"))
                );
                // The same project from a directory, and from the root.
                assert_eq!(discover("game/scenes/deep").unwrap(), p);
                assert_eq!(discover("game").unwrap(), p);
            },
        );
    }

    #[test]
    fn a_manifest_at_the_sources_root_is_found() {
        with_files(
            &[
                ("flint.toml", "[project]\nid = \"kart\"\n"),
                ("levels/a.scene.toml", ""),
            ],
            || {
                let p = discover("levels/a.scene.toml").unwrap();
                assert_eq!(p.root, Path::new("."));
                assert_eq!(p.found, Found::Manifest);
                assert_eq!(p.id.as_deref(), Some("kart"));
                assert_eq!(discover("./levels/../levels").unwrap(), p);
                assert_eq!(discover(".").unwrap(), p);
            },
        );
    }

    #[test]
    fn the_default_scene_is_the_manifests_or_an_error_that_says_what_to_do() {
        with_files(
            &[
                ("game/flint.toml", FULL),
                ("game/scenes/main.scene.toml", ""),
            ],
            || {
                let p = discover("game").unwrap();
                assert_eq!(
                    p.default_scene().unwrap(),
                    Path::new("game").join("scenes/main.scene.toml")
                );
            },
        );
        // Named, and not there
        with_files(&[("game/flint.toml", FULL)], || {
            let err = discover("game").unwrap().default_scene().unwrap_err();
            let said = err.to_string();
            assert!(said.contains("game/scenes/main.scene.toml"), "{said}");
            assert!(said.contains("`[project] scene`"), "{said}");
            assert!(said.contains("game/flint.toml"), "{said}");
        });
        // A manifest with no scene key; and no manifest at all
        for (files, has) in [
            (&[("game/flint.toml", "[project]\nid = \"x\"\n")][..], true),
            (&[("game/scenes/a.scene.toml", "")][..], false),
        ] {
            with_files(files, || {
                let err = discover("game").unwrap().default_scene().unwrap_err();
                assert_eq!(err.has_manifest, has);
                let said = err.to_string();
                assert!(said.contains("pass one"), "{said}");
                assert!(said.contains("scene = \""), "{said}");
                assert!(said.contains("[project]"), "{said}");
                assert!(said.contains("game/flint.toml"), "{said}");
                assert_eq!(said.contains("no such file yet"), !has, "{said}");
            });
        }
    }

    #[test]
    fn an_empty_manifest_and_one_without_project_are_bare_markers() {
        for text in [
            "",
            "# just a marker\n",
            "[web]\ntitle = \"x\"\n",
            "[project]\n",
        ] {
            with_files(&[("g/flint.toml", text), ("g/scenes/", "")], || {
                let p = discover("g/scenes").unwrap();
                assert_eq!(p.found, Found::Manifest, "{text:?}");
                assert_eq!(p.id, None);
                assert!(p.schemas.is_empty());
                assert_eq!((p.scene, p.input), (None, None));
            });
        }
    }

    #[test]
    fn each_key_alone_is_enough() {
        with_files(&[("flint.toml", "[project]\nschemas = []\n")], || {
            assert!(discover(".").unwrap().schemas.is_empty());
        });
        with_files(
            &[("flint.toml", "[project]\nscene = \"a.scene.toml\"\n")],
            || {
                let p = discover(".").unwrap();
                assert_eq!(p.scene.as_deref(), Some(Path::new("a.scene.toml")));
                assert_eq!(p.id, None);
            },
        );
    }

    /// #726: the version the game's saves are at.
    #[test]
    fn save_version_is_a_whole_number_and_0_when_unsaid() {
        with_files(
            &[(
                "flint.toml",
                "[project]
id = \"x\"
",
            )],
            || {
                assert_eq!(discover(".").unwrap().save_version, 0);
            },
        );
        with_files(
            &[(
                "flint.toml",
                "[project]
save_version = 3
",
            )],
            || {
                assert_eq!(discover(".").unwrap().save_version, 3);
            },
        );
        for (text, got) in [
            (
                "[project]
save_version = -1
",
                "a negative number",
            ),
            (
                "[project]
save_version = \"2\"
",
                "a string",
            ),
            (
                "[project]
save_version = 1.5
",
                "a float",
            ),
        ] {
            with_files(&[("flint.toml", text)], || {
                assert_eq!(
                    discover(".").unwrap_err(),
                    ProjectError::WrongType {
                        file: Path::new(".").join("flint.toml"),
                        key: "project.save_version".into(),
                        expected: "a whole number, 0 or more",
                        got,
                    },
                    "{text}"
                );
            });
        }
    }

    #[test]
    fn a_wrong_type_names_the_file_and_the_key() {
        let cases: [(&str, &str, &str, &str); 8] = [
            (
                "[project]\nid = 7\n",
                "project.id",
                "a string",
                "an integer",
            ),
            (
                "[project]\nschemas = \"schemas\"\n",
                "project.schemas",
                "a list of strings",
                "a string",
            ),
            (
                "[project]\nschemas = [\"schemas\", 2.5]\n",
                "project.schemas[1]",
                "a string",
                "a float",
            ),
            (
                "[project]\nscene = true\n",
                "project.scene",
                "a string",
                "a boolean",
            ),
            (
                "[project]\ninput = [\"a\"]\n",
                "project.input",
                "a string",
                "a list",
            ),
            (
                "[project]\nstrict = \"yes\"\n",
                "project.strict",
                "true or false",
                "a string",
            ),
            ("project = \"float\"\n", "project", "a table", "a string"),
            (
                "[project]\nid = \"\"\n",
                "project.id",
                "a non-empty string",
                "an empty string",
            ),
        ];
        for (text, key, expected, got) in cases {
            with_files(&[("game/flint.toml", text)], || {
                let err = discover("game").unwrap_err();
                let file = Path::new("game").join("flint.toml");
                assert_eq!(
                    err,
                    ProjectError::WrongType {
                        file: file.clone(),
                        key: key.to_string(),
                        expected,
                        got,
                    }
                );
                let said = err.to_string();
                assert!(said.contains(&file.display().to_string()), "{said}");
                assert!(said.contains(&format!("`{key}`")), "{said}");
            });
        }
    }

    /// `[project.physics] layers` (#729): the collision layers, as written;
    /// a name twice, an empty one, too many or another key is refused by key.
    #[test]
    fn the_manifest_names_the_collision_layers() {
        let text = "[project]\nid = \"x\"\n\n[project.physics]\n\
                    layers = [\"world\", \"player\", \"pickup\"]\n";
        with_files(&[("game/flint.toml", text)], || {
            let project = discover("game").unwrap();
            assert_eq!(project.physics_layers, ["world", "player", "pickup"]);
        });
        let many: Vec<String> = (0..32).map(|i| format!("\"l{i}\"")).collect();
        let many = format!("[project.physics]\nlayers = [{}]\n", many.join(", "));
        let refused = [
            (
                "[project.physics]\nlayers = [\"a\", \"a\"]\n",
                "project.physics.layers[1]",
                "listed twice",
            ),
            (
                "[project.physics]\nlayers = [\"\"]\n",
                "project.physics.layers[0]",
                "empty",
            ),
            (
                "[project.physics]\nlayer = []\n",
                "project.physics.layer",
                "the keys are `layers` and `gravity`",
            ),
            (many.as_str(), "project.physics.layers", "at most 31"),
        ];
        for (text, key, says) in refused {
            with_files(&[("game/flint.toml", text)], || {
                let err = discover("game").unwrap_err();
                assert!(
                    matches!(&err, ProjectError::BadPhysics { key: k, .. } if k == key),
                    "{text}: {err}"
                );
                assert!(err.to_string().contains(says), "{err}");
            });
        }
    }

    /// `[project.ui]` (#2113): the HUD's layout, read through the manifest
    /// as every other key; unsaid is `None`, the display's own scale.
    #[test]
    fn the_manifest_says_how_many_points_the_hud_is_laid_out_across() {
        let text = "[project]\nid = \"g\"\n\n[project.ui]\npoints_wide = 1280\n";
        with_files(&[("game/flint.toml", text)], || {
            let ui = discover("game").unwrap().ui_points.unwrap();
            assert_eq!((ui.wide(), ui.high()), (Some(1280.0), None));
            assert_eq!(ui.pixels_per_point(1920.0, 1080.0), 1.5);
        });
        with_files(&[("game/flint.toml", "[project]\nid = \"g\"\n")], || {
            assert_eq!(discover("game").unwrap().ui_points, None);
        });
        with_files(&[("game/flint.toml", "[project.ui]\npoints = 1\n")], || {
            let err = discover("game").unwrap_err();
            assert!(
                matches!(&err, ProjectError::BadUi { key, .. } if key == "project.ui.points"),
                "{err}"
            );
        });
    }

    /// `[project.physics] gravity` (#1774): three numbers, integers too;
    /// unsaid is `None` (Earth's), anything else refused by key.
    #[test]
    fn the_manifest_sets_the_gravity() {
        let text = "[project.physics]
gravity = [0, -1.62, 0.5]
";
        with_files(&[("game/flint.toml", text)], || {
            let project = discover("game").unwrap();
            assert_eq!(
                project.physics_gravity.map(Gravity::get),
                Some([0.0, -1.62, 0.5])
            );
        });
        let text = "[project.physics]
layers = [\"a\"]
";
        with_files(&[("game/flint.toml", text)], || {
            assert_eq!(discover("game").unwrap().physics_gravity, None);
        });
        for text in [
            "[project.physics]
gravity = -1.62
",
            "[project.physics]
gravity = [0, -1.62]
",
            "[project.physics]
gravity = [0, \"down\", 0]
",
            "[project.physics]
gravity = [0, nan, 0]
",
        ] {
            with_files(&[("game/flint.toml", text)], || {
                let err = discover("game").unwrap_err().to_string();
                assert!(err.contains("project.physics.gravity"), "{text}: {err}");
            });
        }
    }

    /// `[project.diagnostics] allow` (#795): each entry a code a project may
    /// allow, with or without its place; anything else is refused by key.
    #[test]
    fn the_manifest_allows_diagnostics_by_code_and_place() {
        let text = "[project]\nid = \"x\"\n\n[project.diagnostics]\n\
                    allow = [\"unknown-field:material.wetness\", \"unknown-table\"]\n";
        with_files(&[("game/flint.toml", text)], || {
            let project = discover("game").unwrap();
            let allowed: Vec<String> = project.allow.iter().map(|a| a.to_string()).collect();
            assert_eq!(allowed, ["unknown-field:material.wetness", "unknown-table"]);
        });
        let refused = [
            (
                "[project.diagnostics]\nallow = [\"unknown-feild\"]\n",
                "project.diagnostics.allow[0]",
                "did you mean `unknown-field`?",
            ),
            (
                "[project.diagnostics]\nallow = [\"bad-type\", \"toml-parse\"]\n",
                "project.diagnostics.allow[1]",
                "did not load",
            ),
            (
                "[project.diagnostics]\nalow = []\n",
                "project.diagnostics.alow",
                "the one key is `allow`",
            ),
        ];
        for (text, key, says) in refused {
            with_files(&[("game/flint.toml", text)], || {
                let err = discover("game").unwrap_err();
                assert!(
                    matches!(&err, ProjectError::BadDiagnostics { key: k, .. } if k == key),
                    "{err:?}"
                );
                let said = err.to_string();
                assert!(said.contains(says), "{said}");
                assert!(said.contains("flint.toml"), "{said}");
            });
        }
        with_files(
            &[(
                "game/flint.toml",
                "[project.diagnostics]\nallow = \"bad-type\"\n",
            )],
            || {
                let err = discover("game").unwrap_err();
                assert!(
                    matches!(&err, ProjectError::WrongType { key, .. } if key == "project.diagnostics.allow"),
                    "{err:?}"
                );
            },
        );
    }

    #[test]
    fn an_unknown_project_key_names_the_file_and_the_key() {
        with_files(
            &[("game/flint.toml", "[project]\nid = \"x\"\nshcemas = []\n")],
            || {
                let err = discover("game").unwrap_err();
                let file = Path::new("game").join("flint.toml");
                assert_eq!(
                    err,
                    ProjectError::UnknownKey {
                        file: file.clone(),
                        key: "shcemas".into()
                    }
                );
                let said = err.to_string();
                assert!(said.contains(&file.display().to_string()), "{said}");
                assert!(said.contains("`shcemas`"), "{said}");
                assert!(said.contains("schemas"), "it lists the real keys: {said}");
            },
        );
    }

    /// #1531: `[build] without` is read as written, and a key or entry that
    /// can't be one is refused naming it.
    #[test]
    fn build_without_is_read_and_a_mistake_names_its_key() {
        with_files(
            &[(
                "game/flint.toml",
                "[project]\nid = \"x\"\n\n[build]\nwithout = [\"sound\", \"frame-history\"]\n",
            )],
            || {
                let project = discover("game").unwrap();
                assert_eq!(project.build_without, ["sound", "frame-history"]);
            },
        );
        with_files(&[("game/flint.toml", "[project]\nid = \"x\"\n")], || {
            assert!(discover("game").unwrap().build_without.is_empty());
        });
        for (text, key) in [
            ("[build]\nwithot = [\"sound\"]\n", "build.withot"),
            ("[build]\nwithout = \"sound\"\n", "build.without"),
            ("[build]\nwithout = [\"sound\", 3]\n", "build.without[1]"),
            (
                "[build]\nwithout = [\"sound\", \"sound\"]\n",
                "build.without[1]",
            ),
            ("build = 1\n", "build"),
        ] {
            with_files(&[("game/flint.toml", text)], || {
                let err = discover("game").unwrap_err();
                assert!(
                    matches!(&err, ProjectError::BadBuild { key: k, .. } if k == key),
                    "{text}: {err}"
                );
                assert!(err.to_string().contains(&format!("`{key}`")), "{err}");
            });
        }
    }

    #[test]
    fn unknown_top_level_tables_are_left_alone() {
        with_files(
            &[(
                "flint.toml",
                "name = \"x\"\n[project]\nid = \"x\"\n[tool.other]\nschemas = 3\n",
            )],
            || assert_eq!(discover(".").unwrap().id.as_deref(), Some("x")),
        );
    }

    #[test]
    fn broken_toml_names_the_file() {
        with_files(&[("game/flint.toml", "[project\nid = ")], || {
            let err = discover("game").unwrap_err();
            assert!(matches!(err, ProjectError::Syntax { .. }), "{err:?}");
            let file = Path::new("game").join("flint.toml");
            assert!(err.to_string().contains(&file.display().to_string()));
        });
    }

    #[test]
    fn engine_subtree_passes_through_to_the_game() {
        with_files(
            &[
                ("game/flint.toml", "[project]\nid = \"game\"\n"),
                ("game/engine/crates/flint-core/Cargo.toml", ""),
                // Markers inside the subtree's root don't claim it.
                ("game/engine/.flint/assets/", ""),
                ("game/engine/schemas/", ""),
                ("game/engine/scenes/", ""),
                ("game/engine/specs/oak.procgen.toml", ""),
            ],
            || {
                let p = discover("game/engine/specs/oak.procgen.toml").unwrap();
                assert_eq!(p.root, Path::new("game"));
                assert_eq!(p.found, Found::Manifest);
                assert_eq!(p.id.as_deref(), Some("game"));
                assert_eq!(discover("game/engine").unwrap(), p);
            },
        );
    }

    #[test]
    fn standalone_engine_is_its_own_project() {
        with_files(
            &[
                ("flint/crates/flint-core/Cargo.toml", ""),
                ("flint/levels/a.scene.toml", ""),
            ],
            || {
                let p = discover("flint/levels/a.scene.toml").unwrap();
                assert_eq!(p.root, Path::new("flint"));
                assert_eq!(p.found, Found::Engine);
                assert_eq!(p.id, None);
            },
        );
    }

    #[test]
    fn state_dir_marks_a_root_and_the_nearest_marker_wins() {
        with_files(
            &[
                ("outer/flint.toml", ""),
                ("outer/sub/.flint/config.toml", ""),
                ("outer/sub/x/a.scene.toml", ""),
            ],
            || {
                let p = discover("outer/sub/x/a.scene.toml").unwrap();
                assert_eq!(p.root, Path::new("outer/sub"));
                assert_eq!(p.found, Found::StateDir);
                assert_eq!(discover("outer").unwrap().found, Found::Manifest);
            },
        );
    }

    #[test]
    fn home_dot_flint_is_not_a_project() {
        with_files(
            &[("home/.flint/config.toml", ""), ("home/loose/folder/", "")],
            || {
                let start = Path::new("home/loose/folder");
                let p = Project::discover_with_home(start, Some(Path::new("home"))).unwrap();
                assert_eq!(p.found, Found::Fallback);
                assert_eq!(p.root, start);
                let p = Project::discover_with_home(start, None).unwrap();
                assert_eq!(
                    (p.root.as_path(), p.found),
                    (Path::new("home"), Found::StateDir)
                );
            },
        );
    }

    #[test]
    fn layout_marks_a_root() {
        for scenes in ["scenes/", "levels/"] {
            with_files(
                &[
                    ("game/schemas/components/a.toml", ""),
                    (&format!("game/{scenes}"), ""),
                    ("game/specs/deep/", ""),
                ],
                || {
                    let p = discover("game/specs/deep").unwrap();
                    assert_eq!(p.root, Path::new("game"));
                    assert_eq!(p.found, Found::Layout);
                    assert_eq!(p.id, None);
                    assert!(p.schemas.is_empty());
                },
            );
        }
        // schemas/ alone is not a project.
        with_files(&[("game/schemas/", ""), ("game/specs/", "")], || {
            assert_eq!(discover("game/specs").unwrap().found, Found::Fallback);
        });
    }

    #[test]
    fn no_marker_falls_back_to_the_start() {
        with_files(&[("loose/folder/a.scene.toml", "")], || {
            // A scene: its folder. A directory: itself.
            let p = discover("loose/folder/a.scene.toml").unwrap();
            assert_eq!(p.root, Path::new("loose/folder"));
            assert_eq!(p.found, Found::Fallback);
            assert_eq!(discover("loose/folder").unwrap(), p);
            assert_eq!((p.id, p.scene, p.input), (None, None, None));
            assert!(p.schemas.is_empty());
        });
    }

    #[test]
    fn for_path_starts_at_the_folder_of_a_file_not_yet_written() {
        if overridden().is_some() {
            return;
        }
        with_files(&[("game/flint.toml", ""), ("game/scenes/", "")], || {
            let p = Project::for_path(Path::new("game/scenes/new.scene.toml")).unwrap();
            assert_eq!(p.root, Path::new("game"));
            assert_eq!(p.found, Found::Manifest);
        });
    }

    #[test]
    fn at_reads_the_manifest_and_refuses_what_is_not_a_directory() {
        with_files(&[("game/flint.toml", FULL), ("bare/scenes/", "")], || {
            let p = Project::at("game").unwrap();
            assert_eq!(p.found, Found::Override);
            assert_eq!(p.id.as_deref(), Some("float"));
            assert_eq!(p.schemas.len(), 2);

            let bare = Project::at("bare").unwrap();
            assert_eq!((bare.found, bare.id), (Found::Override, None));

            for missing in ["nope", "game/flint.toml"] {
                let err = Project::at(missing).unwrap_err();
                assert_eq!(
                    err,
                    ProjectError::NotADirectory {
                        dir: PathBuf::from(missing)
                    }
                );
                assert!(err.to_string().contains("not a directory"));
            }
        });
        with_files(&[("game/flint.toml", "[project]\nid = 1\n")], || {
            assert!(matches!(
                Project::at("game"),
                Err(ProjectError::WrongType { .. })
            ));
        });
    }

    const NO_FLAGS: &[&str] = &[];
    const GAME: &[(&str, &str)] = &[
        (
            "flint.toml",
            "[project]\nschemas = [\"engine/schemas\", \"schemas\"]\n",
        ),
        ("engine/schemas/", ""),
        ("schemas/", ""),
        ("scenes/a.scene.toml", ""),
        ("scenes/schemas/", ""),
        ("elsewhere/schemas/", ""),
    ];

    fn paths(dirs: &SchemaDirs) -> Vec<String> {
        dirs.dirs.iter().map(|d| vfs::normalize(d)).collect()
    }

    #[test]
    fn schema_flags_are_the_whole_list() {
        with_files(GAME, || {
            let dirs =
                schema_dirs(Some("scenes/a.scene.toml".as_ref()), &["elsewhere/schemas"]).unwrap();
            assert_eq!(dirs.source, SchemaSource::Flags);
            // Not the manifest's, and nothing beside the scene
            assert_eq!(paths(&dirs), ["elsewhere/schemas"]);
            // In the order given
            let dirs = schema_dirs(None, &["schemas", "engine/schemas"]).unwrap();
            assert_eq!(paths(&dirs), ["schemas", "engine/schemas"]);
        });
    }

    /// TEMPORARY with `SchemaDirs::dropped` (one release, ADR 0114
    /// decision 3).
    #[test]
    fn flags_say_what_the_old_rule_would_have_added() {
        let dropped = |scene: &str, flags: &[&str]| -> Vec<String> {
            let dirs = schema_dirs(Some(scene.as_ref()), flags).unwrap();
            assert_eq!(dirs.dropped_warnings().len(), dirs.dropped.len());
            dirs.dropped.iter().map(|d| vfs::normalize(d)).collect()
        };
        with_files(GAME, || {
            // The engine's alone: the game's own, one level up from the
            // scene, and the one beside the scene were both added before
            assert_eq!(
                dropped("scenes/a.scene.toml", &["engine/schemas"]),
                ["scenes/schemas", "schemas"]
            );
            let dirs =
                schema_dirs(Some("scenes/a.scene.toml".as_ref()), &["engine/schemas"]).unwrap();
            let said = &dirs.dropped_warnings()[1];
            assert!(
                said.starts_with("warning: schemas is no longer added"),
                "{said}"
            );
            assert!(said.contains("another --schemas"), "{said}");
            assert!(said.contains("flint.toml"), "{said}");

            // Named by the flags, however it is spelled: nothing to say
            assert_eq!(
                dropped("scenes/a.scene.toml", &["engine/schemas", "./schemas"]),
                ["scenes/schemas"]
            );
            assert_eq!(
                dropped(
                    "scenes/a.scene.toml",
                    &["engine/schemas", "scenes/../schemas", "scenes/schemas/"]
                ),
                [] as [&str; 0]
            );
            // A game root's usual flags, and the goldens' `--schemas schemas`
            assert_eq!(
                dropped("elsewhere/a.scene.toml", &["engine/schemas", "schemas"]),
                ["elsewhere/schemas"]
            );
            assert_eq!(
                dropped("engine/a.scene.toml", &["schemas"]),
                ["engine/schemas"]
            );
        });
        with_files(
            &[
                ("engine/schemas/", ""),
                ("schemas/", ""),
                ("scenes/a.scene.toml", ""),
                ("levels/b.scene.toml", ""),
            ],
            || {
                assert!(dropped("scenes/a.scene.toml", &["engine/schemas", "schemas"]).is_empty());
                assert!(dropped("levels/b.scene.toml", &["schemas"]).is_empty());
                assert!(dropped("levels/b.scene.toml", &["./schemas"]).is_empty());
                // No scene, no flags, a manifest, a host: never
                assert!(schema_dirs(None, &["engine/schemas"])
                    .unwrap()
                    .dropped
                    .is_empty());
                assert!(schema_dirs(Some("scenes/a.scene.toml".as_ref()), NO_FLAGS)
                    .unwrap()
                    .dropped
                    .is_empty());
                assert!(host_schema_dirs(
                    &["engine/schemas"],
                    Some("scenes/a.scene.toml".as_ref())
                )
                .dropped
                .is_empty());
            },
        );
    }

    /// An absolute flag and a relative discovery are the same folder (on
    /// the disk, where the working directory anchors both).
    #[test]
    fn an_absolute_flag_names_the_same_folder_as_a_relative_one() {
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(
            same_dir_key(&cwd.join("schemas")),
            same_dir_key(Path::new("./schemas"))
        );
        assert_eq!(
            same_dir_key(&cwd.join("scenes").join("..").join("schemas")),
            same_dir_key(Path::new("schemas"))
        );
        assert_ne!(
            same_dir_key(Path::new("a/schemas")),
            same_dir_key(Path::new("schemas"))
        );
    }

    #[test]
    fn the_manifest_names_the_schemas_when_no_flag_does() {
        with_files(GAME, || {
            for scene in [Some("scenes/a.scene.toml"), None] {
                let dirs = schema_dirs(scene.map(Path::new), NO_FLAGS).unwrap();
                assert_eq!(
                    dirs.source,
                    SchemaSource::Manifest(PathBuf::from("./flint.toml")),
                    "{scene:?}"
                );
                assert_eq!(dirs.source.name(), "manifest");
                // In the manifest's order, and nothing beside the scene
                assert_eq!(paths(&dirs), ["engine/schemas", "schemas"], "{scene:?}");
            }
        });
        // The scene's project, not the working directory's
        with_files(
            &[
                ("game/flint.toml", "[project]\nschemas = [\"s\"]\n"),
                ("game/s/", ""),
                ("game/scenes/deep/a.scene.toml", ""),
                ("schemas/", ""),
            ],
            || {
                let dirs =
                    schema_dirs(Some("game/scenes/deep/a.scene.toml".as_ref()), NO_FLAGS).unwrap();
                assert_eq!(paths(&dirs), ["game/s"]);
            },
        );
    }

    #[test]
    fn a_named_schema_directory_that_is_missing_is_an_error() {
        with_files(GAME, || {
            let err = schema_dirs(None, &["schemas", "nope"]).unwrap_err();
            assert_eq!(
                err,
                SchemaDirsError::Missing {
                    dir: PathBuf::from("nope"),
                    named_by: SchemaSource::Flags,
                }
            );
            assert_eq!(
                err.to_string(),
                "schema directory not found: nope (named by --schemas)"
            );
        });
        // A manifest naming engine/schemas in a project with no engine subtree
        with_files(
            &[
                (
                    "flint.toml",
                    "[project]\nschemas = [\"engine/schemas\", \"schemas\"]\n",
                ),
                ("schemas/", ""),
                ("scenes/a.scene.toml", ""),
            ],
            || {
                let err = schema_dirs(Some("scenes/a.scene.toml".as_ref()), NO_FLAGS).unwrap_err();
                let SchemaDirsError::Missing { dir, named_by } = &err else {
                    panic!("{err:?}");
                };
                assert_eq!(vfs::normalize(dir), "engine/schemas");
                assert_eq!(named_by.name(), "manifest");
                let said = err.to_string();
                assert!(said.contains("engine/schemas"), "{said}");
                assert!(said.contains("`schemas` in"), "{said}");
                assert!(said.contains("flint.toml"), "{said}");
                // The flags get round it
                assert!(schema_dirs(Some("scenes/a.scene.toml".as_ref()), &["schemas"]).is_ok());
            },
        );
        // A manifest that doesn't read is the error, unless flags were given
        with_files(
            &[("flint.toml", "[project]\nschemas = 3\n"), ("s/", "")],
            || {
                assert!(matches!(
                    schema_dirs(None, NO_FLAGS),
                    Err(SchemaDirsError::Project(ProjectError::WrongType { .. }))
                ));
                assert!(schema_dirs(None, &["s"]).is_ok());
            },
        );
    }

    /// Android (#797): what the APK unpacked is read by the manifest like
    /// every other host, so a game can list the examples layer; with no list
    /// it is the pair the packer copied in, as before.
    #[test]
    fn a_packed_game_reads_its_manifest_else_the_packed_pair() {
        let packed = ["data/engine/schemas", "data/schemas"];
        let scene = Path::new("data/scenes/a.scene.toml");
        let tree = |manifest: Option<&'static str>| {
            let mut files = vec![
                ("data/engine/schemas/", ""),
                ("data/engine/schemas/examples/", ""),
                ("data/schemas/", ""),
                ("data/scenes/a.scene.toml", ""),
            ];
            if let Some(text) = manifest {
                files.push(("data/flint.toml", text));
            }
            files
        };
        let listed =
            "[project]\nschemas = [\"engine/schemas\", \"engine/schemas/examples\", \"schemas\"]\n";
        with_files(&tree(Some(listed)), || {
            let dirs = packed_schema_dirs(scene, &packed).unwrap();
            assert_eq!(dirs.source.name(), "manifest");
            assert_eq!(
                paths(&dirs),
                [
                    "data/engine/schemas",
                    "data/engine/schemas/examples",
                    "data/schemas"
                ]
            );
        });
        // A manifest with no list, or none at all: the packed pair
        for manifest in [Some("[project]\nid = \"kart\"\n"), None] {
            with_files(&tree(manifest), || {
                let dirs = packed_schema_dirs(scene, &packed).unwrap();
                assert_eq!(dirs.source, SchemaSource::Host, "{manifest:?}");
                assert_eq!(paths(&dirs), packed, "{manifest:?}");
            });
        }
        // A list naming what wasn't packed says so
        let missing = "[project]\nschemas = [\"engine/schemas\", \"extra\"]\n";
        with_files(&tree(Some(missing)), || {
            let err = packed_schema_dirs(scene, &packed).unwrap_err();
            assert!(err.to_string().contains("extra"), "{err}");
        });
    }

    #[test]
    fn with_no_flags_and_no_list_schemas_are_discovered() {
        // The working directory's, beside the scene, one level up: those
        // that exist, in that order, each once
        with_files(
            &[
                ("schemas/", ""),
                ("game/schemas/", ""),
                ("game/levels/schemas/", ""),
                ("game/levels/a.scene.toml", ""),
            ],
            || {
                let dirs =
                    schema_dirs(Some("game/levels/a.scene.toml".as_ref()), NO_FLAGS).unwrap();
                assert_eq!(dirs.source, SchemaSource::Discovery);
                assert_eq!(
                    paths(&dirs),
                    ["schemas", "game/levels/schemas", "game/schemas"]
                );
                // No scene: the working directory's alone
                assert_eq!(paths(&schema_dirs(None, NO_FLAGS).unwrap()), ["schemas"]);
            },
        );
        // An engine checkout's demo scene: no manifest list, so discovery
        with_files(
            &[
                ("crates/flint-core/Cargo.toml", ""),
                ("schemas/", ""),
                ("levels/a.scene.toml", ""),
            ],
            || {
                let dirs = schema_dirs(Some("levels/a.scene.toml".as_ref()), NO_FLAGS).unwrap();
                assert_eq!(dirs.source, SchemaSource::Discovery);
                assert_eq!(paths(&dirs), ["schemas"]);
            },
        );
        // A manifest with no `schemas` key is a marker: discovery
        with_files(
            &[
                ("flint.toml", "[project]\nid = \"x\"\n"),
                ("schemas/", ""),
                ("engine/schemas/", ""),
            ],
            || {
                let dirs = schema_dirs(None, NO_FLAGS).unwrap();
                assert_eq!(dirs.source, SchemaSource::Discovery);
                assert_eq!(paths(&dirs), ["schemas"]);
            },
        );
        // Nothing anywhere: an empty list, not an error
        with_files(&[("a.scene.toml", "")], || {
            let dirs = schema_dirs(Some("a.scene.toml".as_ref()), NO_FLAGS).unwrap();
            assert_eq!(dirs, SchemaDirs::default());
        });
    }

    #[test]
    fn a_hosts_list_keeps_what_exists_and_adds_what_is_beside_the_scene() {
        with_files(
            &[
                ("engine/schemas/", ""),
                ("schemas/", ""),
                ("levels/schemas/", ""),
                ("levels/a.scene.toml", ""),
            ],
            || {
                let dirs = host_schema_dirs(
                    &["engine/schemas", "gone", "schemas"],
                    Some("levels/a.scene.toml".as_ref()),
                );
                assert_eq!(dirs.source, SchemaSource::Host);
                // `schemas` one level up is already listed
                assert_eq!(
                    paths(&dirs),
                    ["engine/schemas", "schemas", "levels/schemas"]
                );
            },
        );
    }

    /// #1863: a package's part with another (`packages/<p>/schemas/with/<q>`)
    /// comes in only when both packages' schemas do, right after the later
    /// of the two and before the game's own layer, and goes when either is
    /// left out. A part with a package that brings no schemas is no part.
    #[test]
    fn a_packages_part_with_another_comes_only_with_both() {
        let files = [
            ("engine/schemas/", ""),
            ("engine/packages/engine/package.toml", ""),
            ("engine/packages/grass/package.toml", ""),
            ("engine/packages/grass/schemas/components/", ""),
            ("engine/packages/grass/schemas/with/terrain/components/", ""),
            ("engine/packages/grass/schemas/with/rhythm/components/", ""),
            ("engine/packages/rhythm/package.toml", ""),
            ("engine/packages/terrain/package.toml", ""),
            ("engine/packages/terrain/schemas/components/", ""),
            ("schemas/", ""),
        ];
        with_files(&files, || {
            let part = Path::new("engine/packages/grass/schemas/with/terrain");
            assert_eq!(
                with_part_named_by(part),
                Some(("grass".to_string(), "terrain".to_string()))
            );
            assert_eq!(
                with_part_named_by(Path::new("engine/packages/grass/schemas")),
                None
            );
            let both = host_schema_dirs(&["engine/schemas", "schemas"], None);
            assert_eq!(
                paths(&both),
                [
                    "engine/schemas",
                    "engine/packages/grass/schemas",
                    "engine/packages/terrain/schemas",
                    "engine/packages/grass/schemas/with/terrain",
                    "schemas",
                ]
            );
            let lacks = |gone: &'static str| move |name: &str| name == gone;
            assert_eq!(
                paths(&both.clone().without_packages(lacks("terrain"))),
                ["engine/schemas", "engine/packages/grass/schemas", "schemas"]
            );
            assert_eq!(
                paths(&both.without_packages(lacks("grass"))),
                [
                    "engine/schemas",
                    "engine/packages/terrain/schemas",
                    "schemas"
                ]
            );
        });
    }

    /// #1332: an engine schema directory brings its packages' schemas, right
    /// after it and by package name, however the list was made. A directory
    /// with no kernel manifest beside it brings nothing.
    #[test]
    fn an_engine_schema_directory_brings_its_packages_schemas() {
        let engine = [
            ("engine/schemas/", ""),
            ("engine/packages/engine/package.toml", ""),
            ("engine/packages/music/package.toml", ""),
            ("engine/packages/music/schemas/", ""),
            ("engine/packages/living/package.toml", ""),
            ("engine/packages/living/schemas/", ""),
            // a package with no schemas of its own brings no directory
            ("engine/packages/rhythm/package.toml", ""),
            ("schemas/", ""),
            ("levels/a.scene.toml", ""),
        ];
        let game = [
            "engine/schemas",
            "engine/packages/living/schemas",
            "engine/packages/music/schemas",
            "schemas",
        ];
        let manifest = "[project]\nschemas = [\"engine/schemas\", \"schemas\"]\n";
        let mut files = engine.to_vec();
        files.push(("flint.toml", manifest));
        with_files(&files, || {
            let scene = Some(Path::new("levels/a.scene.toml"));
            assert_eq!(
                package_schema_dirs(Path::new("engine/schemas")),
                [
                    (
                        "living".to_string(),
                        PathBuf::from("engine/packages/living/schemas")
                    ),
                    (
                        "music".to_string(),
                        PathBuf::from("engine/packages/music/schemas")
                    ),
                ]
            );
            assert!(package_schema_dirs(Path::new("schemas")).is_empty());
            // The manifest, flags and a host's list read alike
            assert_eq!(paths(&schema_dirs(scene, NO_FLAGS).unwrap()), game);
            assert_eq!(
                paths(&schema_dirs(scene, &["engine/schemas", "schemas"]).unwrap()),
                game
            );
            assert_eq!(
                paths(&host_schema_dirs(&["engine/schemas", "schemas"], scene)),
                game
            );
            // A list that spells them out already keeps its own order
            let spelled = ["engine/schemas", "schemas", "engine/packages/music/schemas"];
            assert_eq!(
                paths(&host_schema_dirs(&spelled, scene)),
                [
                    "engine/schemas",
                    "engine/packages/living/schemas",
                    "schemas",
                    "engine/packages/music/schemas"
                ]
            );
        });
        // No kernel manifest: the directory is a game's, and brings nothing
        let mut files: Vec<_> = engine
            .iter()
            .copied()
            .filter(|(p, _)| *p != "engine/packages/engine/package.toml")
            .collect();
        files.push(("flint.toml", manifest));
        with_files(&files, || {
            let dirs = schema_dirs(None, NO_FLAGS).unwrap();
            assert_eq!(paths(&dirs), ["engine/schemas", "schemas"]);
        });
        // The engine's own checkout, discovered from its root
        with_files(
            &[
                ("schemas/", ""),
                ("packages/engine/package.toml", ""),
                ("packages/living/schemas/", ""),
            ],
            || {
                let dirs = schema_dirs(None, NO_FLAGS).unwrap();
                assert_eq!(paths(&dirs), ["schemas", "packages/living/schemas"]);
            },
        );
    }

    #[test]
    fn a_transition_asks_again_for_the_new_scene() {
        with_files(
            &[
                ("schemas/", ""),
                ("a/x.scene.toml", ""),
                ("a/schemas/", ""),
                ("b/y.scene.toml", ""),
                ("b/schemas/", ""),
                ("game/flint.toml", "[project]\nschemas = [\"s\"]\n"),
                ("game/s/", ""),
                ("game/z.scene.toml", ""),
            ],
            || {
                // Flags stay as they are
                let flags = schema_dirs(Some("a/x.scene.toml".as_ref()), &["schemas"]).unwrap();
                assert_eq!(flags.for_scene("b/y.scene.toml".as_ref()).unwrap(), flags);
                assert_eq!(
                    flags.for_scene("game/z.scene.toml".as_ref()).unwrap(),
                    flags
                );

                // Discovery keeps what it had and gains the new scene's
                let found = schema_dirs(Some("a/x.scene.toml".as_ref()), NO_FLAGS).unwrap();
                assert_eq!(paths(&found), ["schemas", "a/schemas"]);
                let next = found.for_scene("b/y.scene.toml".as_ref()).unwrap();
                assert_eq!(next.source, SchemaSource::Discovery);
                assert_eq!(paths(&next), ["schemas", "a/schemas", "b/schemas"]);

                // Into a project with a manifest: its list, and back out again
                let game = next.for_scene("game/z.scene.toml".as_ref()).unwrap();
                assert_eq!(game.source.name(), "manifest");
                assert_eq!(paths(&game), ["game/s"]);
                let back = game.for_scene("b/y.scene.toml".as_ref()).unwrap();
                assert_eq!(paths(&back), ["schemas", "b/schemas"]);

                // A host's list only grows
                let host = host_schema_dirs(&["schemas"], Some("a/x.scene.toml".as_ref()));
                let next = host.for_scene("b/y.scene.toml".as_ref()).unwrap();
                assert_eq!(next.source, SchemaSource::Host);
                assert_eq!(paths(&next), ["schemas", "a/schemas", "b/schemas"]);

                // A player nobody told anything discovers on its first ask
                let first = SchemaDirs::default()
                    .for_scene("a/x.scene.toml".as_ref())
                    .unwrap();
                assert_eq!(paths(&first), ["schemas", "a/schemas"]);
            },
        );
    }

    #[test]
    fn the_working_directory_is_spelled_plainly() {
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(anchor(Path::new(".")), cwd);
        assert_eq!(anchor(Path::new("")), cwd);
        assert_eq!(anchor(Path::new("./src")), cwd.join("src"));
        assert_eq!(anchor(Path::new("../x")), cwd.parent().unwrap().join("x"));
        assert_eq!(anchor(&cwd.join("a/../b/./c")), cwd.join("b").join("c"));
    }

    #[test]
    fn the_disk_is_walked_from_the_working_directory() {
        // No scoped source: the real disk. This crate sits inside an engine
        // checkout, whatever is above it.
        let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let p = Project::discover_with_home(&here, None).unwrap();
        assert!(p.root.is_absolute());
        assert!(here.starts_with(&p.root));
        assert_ne!(p.found, Found::Fallback);
    }

    #[test]
    fn a_path_is_cleaned_by_its_spelling_alone() {
        let clean = |p: &str| clean_path(Path::new(p));
        assert_eq!(
            clean("a/shots/../x.scene.toml"),
            Path::new("a/x.scene.toml")
        );
        assert_eq!(clean("./a/./b/"), Path::new("a/b"));
        assert_eq!(clean("../x"), Path::new("../x"));
        assert_eq!(clean("a/../../x"), Path::new("../x"));
        assert_eq!(clean("a/.."), Path::new("."));
        assert_eq!(clean(""), Path::new("."));
        assert_eq!(clean("/.."), Path::new("/"));
        assert_eq!(clean("/a/b/../../../c"), Path::new("/c"));
        if cfg!(windows) {
            assert_eq!(clean(r"C:\a\shots\..\x"), Path::new(r"C:\a\x"));
            assert_eq!(clean(r"C:\.."), Path::new(r"C:\"));
        }
    }

    /// #1703: a shot list in `demos/relief/shots/` names its scene
    /// `../relief.scene.toml`, and `flint capture` joined that to the list's
    /// folder. The walk up from `<game>/demos/relief/shots/..` stopped at
    /// once (a spelling ending in `..` has no parent), so the flint.toml at
    /// the game's root was never found: no schemas, and `load_data` read
    /// under `shots/`.
    #[test]
    fn a_scene_spelled_through_a_subfolder_and_back_finds_its_project() {
        let game = std::env::temp_dir().join(format!("flint-1703-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&game);
        let relief = game.join("demos").join("relief");
        std::fs::create_dir_all(relief.join("shots")).unwrap();
        std::fs::create_dir_all(game.join("schemas")).unwrap();
        std::fs::write(
            game.join("flint.toml"),
            "[project]\nschemas = [\"schemas\"]\n",
        )
        .unwrap();
        std::fs::write(relief.join("x.scene.toml"), "[scene]\nname = \"x\"\n").unwrap();
        let through = relief.join("shots").join("..").join("x.scene.toml");
        let found = Project::discover_with_home(&through, None).unwrap();
        assert_eq!(found.found, Found::Manifest, "{}", found.root.display());
        assert!(same_path(&found.root, &game), "{}", found.root.display());
        let for_path = Project::for_path(&through).unwrap();
        assert!(
            same_path(&for_path.root, &game),
            "{}",
            for_path.root.display()
        );
        let dirs = schema_dirs(Some(&through), &[] as &[&Path]).unwrap();
        assert!(
            matches!(dirs.source, SchemaSource::Manifest(_)),
            "{:?}",
            dirs.source
        );
        assert!(
            same_path(&dirs.dirs[0], &game.join("schemas")),
            "{:?}",
            dirs.dirs
        );
        let _ = std::fs::remove_dir_all(&game);
    }

    /// A player without a package drops that package's schema folders
    /// (#1529), spelled as the engine's tree keeps them or as a bundle packs
    /// them (no manifests packed beside them), and nothing else.
    #[test]
    fn a_host_without_a_package_drops_its_schema_folders_only() {
        assert_eq!(
            package_named_by(Path::new("engine/packages/living/schemas")).as_deref(),
            Some("living")
        );
        assert_eq!(
            package_named_by(Path::new("C:/Flint/packages/music/schemas")).as_deref(),
            Some("music")
        );
        assert_eq!(package_named_by(Path::new("engine/schemas")), None);
        assert_eq!(package_named_by(Path::new("living/schemas")), None);
        assert_eq!(package_named_by(Path::new("packages/living")), None);

        let dirs = SchemaDirs {
            dirs: [
                "engine/schemas",
                "engine/packages/living/schemas",
                "engine/packages/music/schemas",
                "schemas",
            ]
            .map(PathBuf::from)
            .to_vec(),
            source: SchemaSource::Host,
            dropped: Vec::new(),
            packages: None,
        };
        let kept = dirs.clone().without_packages(|p| p == "living");
        assert_eq!(
            paths(&kept),
            ["engine/schemas", "engine/packages/music/schemas", "schemas"]
        );
        assert_eq!(dirs.clone().without_packages(|_| false), dirs);
    }

    /// #2176: `[engine] tag` puts the checkout `flint build` recorded where
    /// `engine/` was, for the schema list and the engine's packages; with
    /// no record (or one for another tag) the list names `flint build`; and
    /// a game with a subtree too is refused, naming both.
    #[test]
    fn a_tagged_engine_stands_where_the_subtree_was() {
        const TAGGED: &str = "[project]\nschemas = [\"engine/schemas\", \"schemas\"]\n\n\
                              [engine]\ntag = \"engine-v0.3.0\"\ngit = \"file:///remote\"\n";
        let record = |tag: &str| {
            format!(
                "tag = \"{tag}\"\nsource = \"file:///remote\"\ncommit = \"{}\"\n\
                 dir = \"cache/engines/engine-v0.3.0\"\n",
                "a".repeat(40)
            )
        };
        let checked_out = record("engine-v0.3.0");
        let engine = [
            (
                "cache/engines/engine-v0.3.0/crates/flint-core/Cargo.toml",
                "",
            ),
            ("cache/engines/engine-v0.3.0/schemas/", ""),
            (
                "cache/engines/engine-v0.3.0/packages/engine/package.toml",
                "[package]\nname = \"engine\"\n",
            ),
            ("schemas/", ""),
        ];
        let mut files = vec![("flint.toml", TAGGED), (".flint/engine.toml", &checked_out)];
        files.extend(engine);
        with_files(&files, || {
            let p = Project::current().unwrap();
            let checkout = PathBuf::from("cache/engines/engine-v0.3.0");
            assert_eq!(p.engine_dir(), checkout);
            assert_eq!(
                p.schema_dirs(),
                [checkout.join("schemas"), p.root.join("schemas")]
            );
            assert_eq!(p.under_root(Path::new("scenes")), p.root.join("scenes"));
            let dirs = schema_dirs(None, NO_FLAGS).unwrap();
            assert_eq!(dirs.dirs[0], checkout.join("schemas"));
            assert_eq!(
                crate::package::engine_packages_dir(Path::new("")),
                Some(checkout.join("packages"))
            );
        });

        // No checkout yet, or one for another tag: run flint build
        let other = record("engine-v0.2.0");
        for record in [None, Some(other.as_str())] {
            let mut files = vec![("flint.toml", TAGGED)];
            files.extend(record.map(|r| (".flint/engine.toml", r)));
            files.extend(engine);
            with_files(&files, || {
                let p = Project::current().unwrap();
                assert_eq!(p.engine.as_ref().unwrap().checkout, None);
                let e = schema_dirs(None, NO_FLAGS).unwrap_err();
                assert!(
                    matches!(e, SchemaDirsError::EngineNotCheckedOut { ref tag, .. } if tag == "engine-v0.3.0"),
                    "{e}"
                );
                assert!(e.to_string().contains("run `flint build`"), "{e}");
            });
        }

        // A subtree and a tag: refused, naming both
        let mut files = vec![
            ("flint.toml", TAGGED),
            ("engine/crates/flint-core/Cargo.toml", ""),
        ];
        files.extend(engine);
        with_files(&files, || {
            let e = Project::current().unwrap_err();
            assert!(matches!(e, ProjectError::TwoEngines { .. }), "{e}");
            let said = e.to_string();
            assert!(said.contains("engine-v0.3.0"), "{said}");
            assert!(said.contains("engine"), "{said}");
        });

        // A tag that is no engine release names the key
        with_files(&[("flint.toml", "[engine]\ntag = \"v0.3.0\"\n")], || {
            let e = Project::current().unwrap_err();
            assert!(e.to_string().contains("`engine.tag`"), "{e}");
        });
    }
}
