//! A package's manifest, `package.toml` (ADR 0136 decision 8, #1331).
//!
//! A package is a name a game lists and everything that name brings: its
//! crates, components, archetypes, scene tables, script modules and CLI
//! commands. Its manifest says what it owns, so tools learn it without
//! compiling anything (`flint package list`, and from #1334 `flint check`).
//! Every item of the engine has exactly one owner; flint-cli's completeness
//! test holds that against the tree.
//!
//! ```toml
//! [package]
//! name = "living"            # required: [a-z][a-z0-9-]*, unique; the key a game lists
//! version = "0.1.0"          # required: semver; the package's own (ADR 0145 section 1)
//! tier = "feature"           # required: kernel | standard | feature | game
//! summary = "Props that hold and glide, and the wooze field"   # required, one line
//! engine = "^0.1"            # required except on the kernel: the engine API range, held to `api`
//! # api = "0.1.0"            # the kernel's manifest only: the engine API version
//!
//! [requires]                 # other packages it needs: name = a requirement their version meets
//! procgen = "*"
//!
//! [build]                    # how flint build turns it on (Phase 1)
//! features = ["living"]      # features of flint-player and flint-cli, same names
//!
//! [rust]                     # where its Rust joins the launchers (ADR 0137, #1554, #1555)
//! player = "flint-living"    # the crate whose `player::PACKAGE` flint-player lists; one of `crates`
//! cli = "flint-living"       # the crate whose `cli::extensions()` flint lists; one of `crates`
//!
//! [rust.devices]             # its crates' device features (#1568), as `crate/feature`: what
//! # audio = ["flint-music/device"]   the launchers' `audio`, `gamepad` or `dialogs` turns on
//!
//! [provides]                 # what it owns; every item has exactly one owner
//! crates = ["flint-living", "flint-wooze"]
//! components = ["living_prop", "shallow_wooze"]
//! archetypes = []
//! scene_tables = ["living", "wooze"]
//! script_modules = ["living", "wooze", "debug"]
//! script_functions = ["tune_living", "wooze_at", ...]   # all those modules declare (#1641)
//! commands = []              # paths below `flint`: "music chart", "asset generate"
//! flags = []                 # its flags on a command it doesn't own: "render --ai-refine",
//!                            #   or one value of one: "asset resolve --strategy ai_generate"
//! ```
//!
//! Every read goes through the [`vfs`]. A mistake is a [`Diagnostic`]
//! (`bad-package`) naming the file and the key, as `flint.toml`'s are, and
//! every mistake of a file is reported at once, not only the first.
//!
//! ```
//! use flint_core::package::{self, Tier};
//! use std::path::Path;
//!
//! let living = package::parse(
//!     "[package]\nname = \"living\"\nversion = \"0.1.0\"\ntier = \"feature\"\n\
//!      summary = \"Props that hold and glide\"\nengine = \"^0.1\"\n\
//!      [requires]\nprocgen = \"*\"\n[provides]\ncrates = [\"flint-living\"]\n",
//!     Path::new("packages/living/package.toml"),
//! )
//! .unwrap();
//! assert_eq!(living.tier, Tier::Feature);
//! assert_eq!(living.provides.crates, ["flint-living"]);
//!
//! let typo = package::parse(
//!     "[package]\nname = \"living\"\nversoin = \"0.1.0\"\n",
//!     Path::new("packages/living/package.toml"),
//! )
//! .unwrap_err();
//! assert!(typo[0].one_line().contains("did you mean `version`?"));
//! ```

use crate::diagnostic::{codes, did_you_mean, Diagnostic};
use crate::vfs;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub mod engine;
mod in_use;
pub mod lock;
pub mod source;
pub use in_use::{BuiltWithout, InUse, ListError, Listed, PackageList, Wanted};
pub use lock::{Lock, Locked, LockedEngine, LOCK_FILE};
pub use source::{Fetched, FetchedPackage, Source};

/// A package's manifest file name, in the package's own folder.
pub const MANIFEST_FILE: &str = "package.toml";

/// The folder of an engine checkout that holds a folder a package (ADR 0136
/// decision 4): `packages/<name>/package.toml`.
pub const PACKAGES_DIR: &str = "packages";

/// The tables a manifest may hold.
const TABLES: [&str; 9] = [
    "package",
    "requires",
    "recommends",
    "build",
    "rust",
    "with",
    "provides",
    "without",
    "outside",
];

/// The keys `[package]` may hold.
const PACKAGE_KEYS: [&str; 6] = ["name", "version", "tier", "summary", "engine", "api"];

/// The keys `[build]` may hold.
const BUILD_KEYS: [&str; 1] = ["features"];

/// The keys `[rust]` may hold.
const RUST_KEYS: [&str; 4] = ["player", "cli", "devices", "public"];

/// The keys an `[outside.<package>]` table may hold (the kernel's, #2175).
const OUTSIDE_KEYS: [&str; 3] = ["git", "version", "commands"];

/// Where a package the engine doesn't carry lives (the kernel's
/// `[outside]`, ADR 0145 section 12, #2175): rhythm left for a repository
/// of its own, so a game that writes `rhythm = "*"`, or a scene that writes
/// a field rhythm gives its meaning, is told the line that brings it in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Outside {
    /// The repository its release tags are in.
    pub git: String,
    /// The requirement the line names.
    pub version: String,
    /// The commands it adds, as its own `[provides] commands` words them
    /// (`music chart`): what an engine-only `flint` names it for, since no
    /// manifest of it is compiled in.
    pub commands: Vec<String>,
}

impl Outside {
    /// The `[packages]` line that brings `name` in from where it lives:
    /// `rhythm = { version = "^0.1", git = "https://..." }`.
    pub fn line(&self, name: &str) -> String {
        format!(
            "{name} = {{ version = \"{}\", git = \"{}\" }}",
            self.version, self.git
        )
    }
}

/// The keys a `[with.<package>]` table may hold.
const WITH_KEYS: [&str; 1] = ["features"];

/// The keys `[without]` may hold.
const WITHOUT_KEYS: [&str; 2] = ["does", "policies"];

/// What a player built without the package still knows of it (`[without]`,
/// ADR 0137 decision 8, #1585), so the kernel names no package: the line a
/// scene that uses it hears is written from `[provides]`' components and
/// scene tables and [`does`](Without::does), and each of
/// [`policies`](Without::policies) is a name a game state may give in every
/// build.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Without {
    /// What the scene's parts do in a build without the package, after
    /// "the scene's <parts>": `stand still`. `None`: the kernel's words.
    pub does: Option<String>,
    /// The names a game state's policy may pause this package's subsystem
    /// by (#727): `living`. A state naming one registers in a build
    /// without the package too, and does nothing there.
    pub policies: Vec<String>,
}

/// A package's tier (ADR 0136 decision 3): who has it without asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// Every game links it. Never listed; always there.
    Kernel,
    /// On unless a game drops it (`name = false`).
    Standard,
    /// Off unless a game lists it (`name = "*"`).
    Feature,
    /// Lives in the game's repo, in the same form (Phase 2).
    Game,
}

impl Tier {
    pub const ALL: [Tier; 4] = [Tier::Kernel, Tier::Standard, Tier::Feature, Tier::Game];

    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Kernel => "kernel",
            Tier::Standard => "standard",
            Tier::Feature => "feature",
            Tier::Game => "game",
        }
    }

    pub fn parse(s: &str) -> Option<Tier> {
        Tier::ALL.into_iter().find(|t| t.as_str() == s)
    }
}

impl std::fmt::Display for Tier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One kind of thing a package owns: a list in `[provides]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Crate,
    Component,
    Archetype,
    SceneTable,
    ScriptModule,
    Command,
    /// A flag on a command another package (or the kernel) owns (#1572).
    Flag,
    /// A kind of spec file the package makes assets from, as a pattern of
    /// its name (`*.procgen.toml`, #1595): a scene naming one uses it.
    Spec,
    /// A field of a component another package owns, which this package
    /// gives its meaning (`music_session.chart`, rhythm's, #1581): a scene
    /// that writes it uses this package.
    Field,
    /// A part of a glTF model that draws only with this package, one of
    /// [`MODEL_PARTS`] (`skin`, the rig's, #1811): a scene or prefab whose
    /// model has one uses it.
    ModelPart,
    /// A function one of its script modules declares (#1641): a flint built
    /// without the package never declared the module, so this is how it
    /// knows a script's call of one is the package's.
    ScriptFunction,
}

/// The parts of a glTF model the package scan reads off its file
/// (`flint package used`, the goldens' placement check): `skin`, a model
/// with skins, which only a build with GPU skinning draws (#1744, #1811).
/// The package that draws one lists it under `[provides] model_parts`.
pub const MODEL_PARTS: &[&str] = &["skin"];

impl Kind {
    pub const ALL: [Kind; 11] = [
        Kind::Crate,
        Kind::Component,
        Kind::Archetype,
        Kind::SceneTable,
        Kind::ScriptModule,
        Kind::Command,
        Kind::Flag,
        Kind::Spec,
        Kind::Field,
        Kind::ModelPart,
        Kind::ScriptFunction,
    ];

    /// Its key in `[provides]`: `scene_tables`.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Crate => "crates",
            Kind::Component => "components",
            Kind::Archetype => "archetypes",
            Kind::SceneTable => "scene_tables",
            Kind::ScriptModule => "script_modules",
            Kind::Command => "commands",
            Kind::Flag => "flags",
            Kind::Spec => "specs",
            Kind::Field => "fields",
            Kind::ModelPart => "model_parts",
            Kind::ScriptFunction => "script_functions",
        }
    }

    /// One of it, in a sentence: `scene table`.
    pub fn noun(self) -> &'static str {
        match self {
            Kind::Crate => "crate",
            Kind::Component => "component",
            Kind::Archetype => "archetype",
            Kind::SceneTable => "scene table",
            Kind::ScriptModule => "script module",
            Kind::Command => "command",
            Kind::Flag => "flag",
            Kind::Spec => "spec",
            Kind::Field => "field",
            Kind::ModelPart => "model part",
            Kind::ScriptFunction => "script function",
        }
    }
}

/// What a package owns (`[provides]`), each list in the manifest's order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Provides {
    pub crates: Vec<String>,
    pub components: Vec<String>,
    pub archetypes: Vec<String>,
    pub scene_tables: Vec<String>,
    pub script_modules: Vec<String>,
    /// Paths below `flint`, words split by one space: `music chart`.
    pub commands: Vec<String>,
    /// Its flags on a command it doesn't own, as a line spells them: the
    /// command's path, the flag and at most one value of it (`render
    /// --ai-refine`, `asset resolve --strategy ai_generate`), #1572.
    pub flags: Vec<String>,
    /// The spec files it makes assets from, each a pattern of a file's
    /// name, `*` and then its ending (`*.procgen.toml`), #1595.
    pub specs: Vec<String>,
    /// Its fields of a component another package owns, each
    /// `<component>.<field>` (`music_session.chart`, #1581): a scene that
    /// writes one needs this package, though the component is the other's.
    pub fields: Vec<String>,
    /// The parts of a glTF model only it draws, each one of
    /// [`MODEL_PARTS`] (`skin`, #1811): a scene whose model has one needs
    /// this package.
    pub model_parts: Vec<String>,
    /// Every function its script modules declare (#1641), so a flint built
    /// without it can name a script's call of one as the package's, with
    /// `flint build` to fix it, not as an unknown function. Held to the
    /// modules by flint-cli's completeness test; the kernel, in every
    /// build, lists none.
    pub script_functions: Vec<String>,
}

impl Provides {
    pub fn of(&self, kind: Kind) -> &[String] {
        match kind {
            Kind::Crate => &self.crates,
            Kind::Component => &self.components,
            Kind::Archetype => &self.archetypes,
            Kind::SceneTable => &self.scene_tables,
            Kind::ScriptModule => &self.script_modules,
            Kind::Command => &self.commands,
            Kind::Flag => &self.flags,
            Kind::Spec => &self.specs,
            Kind::Field => &self.fields,
            Kind::ModelPart => &self.model_parts,
            Kind::ScriptFunction => &self.script_functions,
        }
    }

    /// Whether `item` of `kind` is one this package provides: the same
    /// name, or for a field, one an entry names ([`field_names`], so each
    /// field of a family, #1896).
    pub fn lists(&self, kind: Kind, item: &str) -> bool {
        self.entry_for(kind, item).is_some()
    }

    /// The entry of `kind` that names `item`, as the manifest writes it:
    /// `terrain.grass.*` for the field `terrain.grass.density` (#1896),
    /// else `item` itself.
    pub fn entry_for(&self, kind: Kind, item: &str) -> Option<&str> {
        self.of(kind)
            .iter()
            .find(|e| match kind {
                Kind::Field => field_names(e, item),
                _ => *e == item,
            })
            .map(String::as_str)
    }

    /// Whether `file` (a path, or a file's name) is a spec file one of
    /// [`Provides::specs`]' patterns names.
    pub fn makes_from(&self, file: &str) -> bool {
        self.specs
            .iter()
            .filter_map(|p| spec_ending(p))
            .any(|ending| file.len() > ending.len() && file.ends_with(ending))
    }

    fn of_mut(&mut self, kind: Kind) -> &mut Vec<String> {
        match kind {
            Kind::Crate => &mut self.crates,
            Kind::Component => &mut self.components,
            Kind::Archetype => &mut self.archetypes,
            Kind::SceneTable => &mut self.scene_tables,
            Kind::ScriptModule => &mut self.script_modules,
            Kind::Command => &mut self.commands,
            Kind::Flag => &mut self.flags,
            Kind::Spec => &mut self.specs,
            Kind::Field => &mut self.fields,
            Kind::ModelPart => &mut self.model_parts,
            Kind::ScriptFunction => &mut self.script_functions,
        }
    }
}

/// One package's manifest, read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub tier: Tier,
    pub summary: String,
    /// The engine API range it builds against; `None` only on the kernel.
    pub engine: Option<String>,
    /// The engine API version; the kernel's manifest only.
    pub api: Option<String>,
    /// The packages it needs, each with its version requirement.
    pub requires: BTreeMap<String, String>,
    /// `[recommends]` (ADR 0145 section 8, #2173): packages that go well
    /// with it, each with a one-line reason. `flint package add`, `update`
    /// and `info` print the ones a game doesn't list, and never add one.
    /// The name may be one this engine doesn't carry (music's `rhythm`,
    /// #2175).
    pub recommends: BTreeMap<String, String>,
    /// The Cargo features of flint-player and flint-cli that turn it on.
    pub features: Vec<String>,
    /// The crate of its own (one of `provides.crates`) whose
    /// `player::PACKAGE` the player launcher lists when the build has the
    /// package (`[rust] player`, #1555); `None`: its player part, if any,
    /// is still in flint-player.
    pub player: Option<String>,
    /// The crate of its own (one of `provides.crates`) whose
    /// `cli::extensions()` the CLI launcher lists when the build has the
    /// package (`[rust] cli`, #1554); `None` adds no command.
    pub cli: Option<String>,
    /// `[with.<package>] features` (ADR 0137 decision 9, #1558): a part of
    /// this package that needs another one listed too, neither requiring
    /// the other, and the Cargo features (`crate/feature`) that turn it on
    /// when the game lists both. Living's `debug` module and panel are its
    /// `[with.debug-hud]`.
    pub with: BTreeMap<String, Vec<String>>,
    /// `[rust.devices]` (#1568): for each of the launchers' device features
    /// (`audio`, `gamepad`, `dialogs`), the features of this package's
    /// crates it turns on, as `crate/feature` (each crate one of
    /// `provides.crates`): flint-music's `device` is the sound card.
    /// `scripts/package-sync.py` checks which names a launcher has, and
    /// writes them into the launchers' `packages-<device>` features.
    pub devices: BTreeMap<String, Vec<String>>,
    /// `[rust] public` (#2175): crates of its own that a package outside
    /// this repository builds against (music's flint-music, which rhythm's
    /// crates depend on). Nothing in the workspace depends on them any
    /// more, so `scripts/package-api-check.py --rust` finds them by this
    /// list.
    pub public: Vec<String>,
    /// `[outside]`, the kernel's alone (#2175): each package the engine
    /// doesn't carry, and where it lives.
    pub outside: BTreeMap<String, Outside>,
    pub provides: Provides,
    /// What a build without it still knows of it (`[without]`, #1585).
    pub without: Without,
    /// The manifest it was read from.
    pub file: PathBuf,
    /// Where a package from a source came from (ADR 0145 section 4, #2171):
    /// the URL or `path <folder>` of its `[packages]` line, or `engine` for
    /// a carried package written out again beside one that replaced what
    /// it depends on. `None` for a package read where it lies: the engine
    /// the game carries, or the game's own `packages/`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The `[packages]` line a fetched copy was written for, as
    /// [`Wanted::spelled`] writes it: a reader tells a line that moved
    /// since the build by it.
    #[serde(skip)]
    pub fetched_for: Option<String>,
}

impl Package {
    /// The folder the manifest is in: where, from #1332, its schemas are.
    pub fn dir(&self) -> &Path {
        self.file.parent().unwrap_or(Path::new(""))
    }
}

/// Read a manifest through the vfs.
pub fn read(file: &Path) -> Result<Package, Vec<Diagnostic>> {
    match vfs::read_to_string(file) {
        Ok(text) => parse(&text, file),
        Err(e) => Err(vec![Diagnostic::error(
            codes::BAD_PACKAGE,
            format!("could not be read: {e}"),
        )
        .file(file)]),
    }
}

/// Parse a manifest's text; `file` is named in each diagnostic.
pub fn parse(text: &str, file: &Path) -> Result<Package, Vec<Diagnostic>> {
    let table: toml::Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            return Err(vec![Diagnostic::error(
                codes::BAD_PACKAGE,
                format!("not TOML: {}", e.message()),
            )
            .file(file)])
        }
    };
    let mut p = Parse {
        file,
        problems: Vec::new(),
    };
    let package = p.package(&table);
    p.unknown_tables(&table);
    let requires = p.requires(&table, package.as_ref().map(|(name, _)| name.as_str()));
    let recommends = p.recommends(&table, package.as_ref().map(|(name, _)| name.as_str()));
    let features = p.features(&table);
    let provides = p.provides(&table);
    let (player, cli) = p.rust(&table, &provides);
    let public = p.public(&table, &provides);
    let outside = p.outside(&table, package.as_ref().map(|(_, head)| head.tier));
    let devices = p.devices(&table, &provides);
    let with = p.with(&table, package.as_ref().map(|(name, _)| name.as_str()));
    let without = p.without(&table);
    match package {
        Some((name, head)) if p.problems.is_empty() => Ok(Package {
            name,
            version: head.version,
            tier: head.tier,
            summary: head.summary,
            engine: head.engine,
            api: head.api,
            requires,
            recommends,
            features,
            player,
            cli,
            with,
            devices,
            public,
            outside,
            provides,
            without,
            file: file.to_path_buf(),
            source: None,
            fetched_for: None,
        }),
        _ => Err(p.problems),
    }
}

/// [`Packages::style_owner`] among `packages`.
pub(crate) fn style_owner_in<'p>(packages: &'p [Package], name: &str) -> Option<&'p Package> {
    if !is_plain_name(name) {
        return None;
    }
    let table = format!("post_process.styles.{name}");
    packages
        .iter()
        .find(|p| p.provides.lists(Kind::Field, &table))
}

/// [`Packages::look_owner`] among `packages`.
pub(crate) fn look_owner_in<'p>(packages: &'p [Package], name: &str) -> Option<&'p Package> {
    if !is_plain_name(name) {
        return None;
    }
    let file = format!("{name}.look.toml");
    packages.iter().find(|p| {
        p.file
            .parent()
            .is_some_and(|dir| vfs::is_file(dir.join("styles").join(&file)))
    })
}

/// Whether `name` could be a style's or a look's name, `[a-z0-9_-]+`, so a
/// path or a variant (`ascii{ramp=blocks}`) is no lookup.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Whether `name` is a package name: `[a-z][a-z0-9-]*`.
pub fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The kernel's `[outside]` (#2175) of the first engine among schema
/// directories `dirs` ([`project::engine_packages_for`](crate::project::engine_packages_for)):
/// where each package the engine doesn't carry lives. Empty with no engine
/// there, or a kernel manifest that doesn't read (its own check says so).
pub fn outside_for(dirs: &[PathBuf]) -> BTreeMap<String, Outside> {
    crate::project::engine_packages_for(dirs)
        .and_then(|packages| read(&packages.join("engine").join(MANIFEST_FILE)).ok())
        .map(|kernel| kernel.outside)
        .unwrap_or_default()
}

/// The engine's package folder for a project at `root`: the `engine/`
/// subtree's (a game), or its tagged engine's checkout (#2176), else the root's own when the root is an engine
/// checkout. `None` when neither is there.
pub fn engine_packages_dir(root: &Path) -> Option<PathBuf> {
    // A tagged engine's checkout stands where the subtree would (#2176)
    let engine = crate::project::Project::at(root)
        .ok()
        .and_then(|p| p.engine.as_ref().map(|_| p.engine_dir()))
        .unwrap_or_else(|| root.join("engine"));
    let subtree = engine.join(PACKAGES_DIR);
    if vfs::is_dir(&subtree) {
        return Some(subtree);
    }
    let own = root.join(PACKAGES_DIR);
    (crate::project::is_engine_checkout(root) && vfs::is_dir(&own)).then_some(own)
}

/// Every manifest of a package folder, read and checked against each other.
#[derive(Debug, Clone, Default)]
pub struct Packages {
    /// The folder read: `<dir>/<name>/package.toml` for each.
    pub dir: PathBuf,
    /// The manifests that read, by tier and then name.
    pub packages: Vec<Package>,
    /// Every mistake, each file's and those between files.
    pub problems: Vec<Diagnostic>,
}

impl Packages {
    /// Read `dir/*/package.toml`. A folder without a manifest is skipped;
    /// a manifest that doesn't read is left out of `packages` and its
    /// mistakes are in `problems`. Then, across the manifests: a name used
    /// twice, a name other than its folder's, a requirement naming no
    /// package, more than one kernel, and an item two packages provide; and
    /// since #2116 the versions on disk: an `engine` range the kernel's `api`
    /// is outside, and a `[requires]` range the required package's version
    /// is outside, each naming both numbers and both files.
    pub fn read(dir: &Path) -> Packages {
        Packages::read_with_game(dir, None)
    }

    /// [`read`](Self::read) of the engine's folder, then of a game's own
    /// `packages/` (#1562), whose every package is `tier = "game"`, checked
    /// against each other as one set.
    pub fn read_with_game(dir: &Path, game: Option<&Path>) -> Packages {
        Packages::read_for(dir, game, None)
    }

    /// [`read_with_game`](Self::read_with_game), then the packages `flint
    /// build` fetched for the game at `root` (ADR 0145 section 4, #2171):
    /// each in `.flint/packages/` that [`source::fetched_in`] lists, its
    /// [`Package::source`] set, in place of the engine's package of that
    /// name. A fetched kernel is refused: the kernel comes only with a whole
    /// engine (section 11).
    pub fn read_for(dir: &Path, game: Option<&Path>, root: Option<&Path>) -> Packages {
        let mut out = Packages {
            dir: dir.to_path_buf(),
            ..Packages::default()
        };
        out.read_folder(dir, false);
        if let Some(game) = game {
            out.read_folder(game, true);
        }
        if let Some(root) = root {
            for (row, file) in source::fetched_manifests(root) {
                match read(&file) {
                    Ok(p) if p.tier == Tier::Kernel => self_problem(
                        &mut out.problems,
                        &file,
                        "the kernel comes with a whole engine, never from a source (ADR 0145 \
                         section 11)",
                    ),
                    Ok(p) if p.name != row.name => self_problem(
                        &mut out.problems,
                        &file,
                        &format!(
                            "fetched as `{}`, and its manifest says `{}`: run `flint build`",
                            row.name, p.name
                        ),
                    ),
                    Ok(mut p) => {
                        p.source = Some(row.source.clone());
                        p.fetched_for = Some(row.wanted.clone());
                        out.packages.retain(|q| q.name != p.name);
                        out.packages.push(p);
                    }
                    Err(problems) => out.problems.extend(problems),
                }
            }
        }
        out.packages
            .sort_by(|a, b| (a.tier, &a.name).cmp(&(b.tier, &b.name)));
        out.problems.extend(across(dir, &out.packages));
        out
    }

    /// The packages a source brought (#2171), by name.
    pub fn sourced(&self) -> impl Iterator<Item = &Package> {
        self.packages.iter().filter(|p| p.source.is_some())
    }

    fn read_folder(&mut self, dir: &Path, game: bool) {
        let mut folders = match vfs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) => {
                self.problems.push(
                    Diagnostic::error(codes::BAD_PACKAGE, format!("no package folder here: {e}"))
                        .file(dir),
                );
                return;
            }
        };
        folders.sort();
        for folder in folders {
            let file = folder.join(MANIFEST_FILE);
            if !vfs::is_file(&file) {
                continue;
            }
            match read(&file) {
                Ok(p) if game && p.tier != Tier::Game => self.problems.push(
                    Diagnostic::error(
                        codes::BAD_PACKAGE,
                        format!("a game's own package is `tier = \"game\"`, not {}", p.tier),
                    )
                    .file(&file)
                    .field("package.tier"),
                ),
                Ok(package) => self.packages.push(package),
                Err(problems) => self.problems.extend(problems),
            }
        }
    }

    pub fn get(&self, name: &str) -> Option<&Package> {
        self.packages.iter().find(|p| p.name == name)
    }

    /// Where `name` lives when the engine doesn't carry it: the kernel's
    /// `[outside]` entry (#2175), unless a package of that name is here
    /// (fetched, or the game's own).
    pub fn outside(&self, name: &str) -> Option<&Outside> {
        if self.get(name).is_some() {
            return None;
        }
        self.packages
            .iter()
            .find(|p| p.tier == Tier::Kernel)
            .and_then(|k| k.outside.get(name))
    }

    /// The package whose `[provides] specs` names `file` (a path, or a
    /// file's name) as one of its spec files, if one does (#1595).
    pub fn spec_owner(&self, file: &str) -> Option<&Package> {
        self.packages.iter().find(|p| p.provides.makes_from(file))
    }

    /// The package that provides `item` of `kind`, if one does.
    pub fn owner(&self, kind: Kind, item: &str) -> Option<&Package> {
        self.packages.iter().find(|p| p.provides.lists(kind, item))
    }

    /// The package whose style `name` is: the one whose `[provides] fields`
    /// names its table, `post_process.styles.<name>` (#2018: a script's
    /// `set_entity_style(e, "ascii")` is ascii's).
    pub fn style_owner(&self, name: &str) -> Option<&Package> {
        style_owner_in(&self.packages, name)
    }

    /// The package whose look `name` is: the one that keeps
    /// `styles/<name>.look.toml` in its folder, where its player part
    /// registers its looks from (#2018: `set_look("graphite")` is pencil's).
    pub fn look_owner(&self, name: &str) -> Option<&Package> {
        look_owner_in(&self.packages, name)
    }

    /// Whether any problem is an error.
    pub fn failed(&self) -> bool {
        crate::diagnostic::has_errors(&self.problems)
    }
}

/// A `bad-package` on a fetched manifest.
fn self_problem(problems: &mut Vec<Diagnostic>, file: &Path, message: &str) {
    problems.push(Diagnostic::error(codes::BAD_PACKAGE, message.to_string()).file(file));
}

/// The checks between manifests (see [`Packages::read`]).
fn across(dir: &Path, packages: &[Package]) -> Vec<Diagnostic> {
    let mut problems = Vec::new();
    let names: Vec<&str> = packages.iter().map(|p| p.name.as_str()).collect();
    // The first kernel's engine API version, which every `engine` range is
    // held to (a second kernel is its own mistake, below)
    let kernel_api = packages
        .iter()
        .find(|p| p.tier == Tier::Kernel)
        .and_then(|k| k.api.as_deref().map(|api| (k, api)));
    let mut seen: BTreeMap<&str, &Path> = BTreeMap::new();
    for p in packages {
        if let Some(first) = seen.insert(&p.name, &p.file) {
            problems.push(
                Diagnostic::error(
                    codes::BAD_PACKAGE,
                    format!(
                        "the package `{}` is also named in {}: a name is one package",
                        p.name,
                        near(dir, first)
                    ),
                )
                .file(&p.file)
                .field("package.name"),
            );
        }
        // A fetched package's folder is `<name>-<version>` (#2171)
        let folder = p.dir().file_name().and_then(|f| f.to_str());
        if p.source.is_none() && folder.is_some_and(|f| f != p.name) {
            problems.push(
                Diagnostic::error(
                    codes::BAD_PACKAGE,
                    format!(
                        "the package `{}` is in the folder `{}`: a package's folder is its name",
                        p.name,
                        folder.unwrap_or_default()
                    ),
                )
                .file(&p.file)
                .field("package.name"),
            );
        }
        // The engine range, held to the kernel's `api` (ADR 0145 section 1)
        if let (Some(range), Some((kernel, api))) = (&p.engine, kernel_api) {
            if !admits(range, api) {
                problems.push(
                    Diagnostic::error(
                        codes::BAD_PACKAGE,
                        format!(
                            "`engine = \"{range}\"` doesn't admit the engine API on disk: the \
                             kernel's `api` is {api} ({})",
                            near(dir, &kernel.file)
                        ),
                    )
                    .file(&p.file)
                    .field("package.engine")
                    .hint(format!(
                        "a range that admits {api} (`engine = \"{}\"`), or a kernel whose `api` \
                         this range admits",
                        caret(api)
                    )),
                );
            }
        }
        for (wanted, range) in &p.requires {
            let Some(needed) = packages.iter().find(|q| &q.name == wanted) else {
                continue;
            };
            if !admits(range, &needed.version) {
                problems.push(
                    Diagnostic::error(
                        codes::BAD_PACKAGE,
                        format!(
                            "requires `{wanted} = \"{range}\"`, and `{wanted}` is {} ({})",
                            needed.version,
                            near(dir, &needed.file)
                        ),
                    )
                    .file(&p.file)
                    .field(format!("requires.{wanted}"))
                    .hint(format!(
                        "a range that admits {} (`{wanted} = \"{}\"`)",
                        needed.version,
                        caret(&needed.version)
                    )),
                );
            }
        }
        for wanted in p.requires.keys() {
            if !names.contains(&wanted.as_str()) {
                problems.push(
                    Diagnostic::error(
                        codes::BAD_PACKAGE,
                        format!("requires `{wanted}`, and no package is named that"),
                    )
                    .file(&p.file)
                    .field(format!("requires.{wanted}"))
                    .hint_opt(did_you_mean(wanted, names.iter().copied())),
                );
            }
        }
        for other in p.with.keys() {
            if !names.contains(&other.as_str()) {
                problems.push(
                    Diagnostic::error(
                        codes::BAD_PACKAGE,
                        format!("has a part with `{other}`, and no package is named that"),
                    )
                    .file(&p.file)
                    .field(format!("with.{other}"))
                    .hint_opt(did_you_mean(other, names.iter().copied())),
                );
            }
        }
    }
    let kernels: Vec<&Package> = packages.iter().filter(|p| p.tier == Tier::Kernel).collect();
    for extra in kernels.iter().skip(1) {
        problems.push(
            Diagnostic::error(
                codes::BAD_PACKAGE,
                format!(
                    "a second kernel (the first is `{}`): there is one kernel",
                    kernels[0].name
                ),
            )
            .file(&extra.file)
            .field("package.tier"),
        );
    }
    for kind in Kind::ALL {
        let mut owners: BTreeMap<&str, &Package> = BTreeMap::new();
        for p in packages {
            for item in p.provides.of(kind) {
                if let Some(first) = owners.insert(item, p) {
                    if first.name != p.name {
                        problems.push(
                            Diagnostic::error(
                                codes::BAD_PACKAGE,
                                format!(
                                    "the {} `{item}` is also provided by `{}` ({}): an item has one owner",
                                    kind.noun(),
                                    first.name,
                                    near(dir, &first.file)
                                ),
                            )
                            .file(&p.file)
                            .field(format!("provides.{}", kind.key())),
                        );
                    }
                }
            }
        }
    }
    problems
}

/// Whether the requirement `req` admits `version` (#2116): Cargo's rule,
/// which `semver::VersionReq` applies (`^0.1` is `>=0.1.0, <0.2.0`), except
/// that `"*"` admits every version, a pre-release too, as it always has
/// (ADR 0136 decision 3: `"*"` is "any version"). A requirement or version
/// that doesn't parse is admitted: its file's own check names it.
pub fn admits(req: &str, version: &str) -> bool {
    let (Ok(req), Ok(version)) = (
        semver::VersionReq::parse(req),
        semver::Version::parse(version),
    ) else {
        return true;
    };
    req.comparators.is_empty() || req.matches(&version)
}

/// The caret range on `version`'s breaking number, which a hint offers:
/// `0.1.0` is `^0.1`, `1.2.3` is `^1.2` (#2116).
pub fn caret(version: &str) -> String {
    match semver::Version::parse(version) {
        Ok(v) => format!("^{}.{}", v.major, v.minor),
        Err(_) => "*".into(),
    }
}

/// `an integer`, `a string`: a TOML type with its article.
fn a(type_str: &str) -> String {
    let article = if type_str.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    };
    format!("{article} {type_str}")
}

/// Another manifest, as a message names it: from the package folder's
/// own name down (`packages/procgen/package.toml`), wherever it is.
fn near(dir: &Path, file: &Path) -> String {
    let below = file.strip_prefix(dir).unwrap_or(file);
    let named = match dir.file_name() {
        Some(name) if below != file => Path::new(name).join(below),
        _ => below.to_path_buf(),
    };
    crate::project::shown(&named)
}

/// `[package]`'s values, before the package is whole.
struct Head {
    version: String,
    tier: Tier,
    summary: String,
    engine: Option<String>,
    api: Option<String>,
}

struct Parse<'a> {
    file: &'a Path,
    problems: Vec<Diagnostic>,
}

impl Parse<'_> {
    fn error(&mut self, field: impl Into<String>, message: impl Into<String>) -> &mut Diagnostic {
        self.problems.push(
            Diagnostic::error(codes::BAD_PACKAGE, message)
                .file(self.file)
                .field(field),
        );
        self.problems.last_mut().unwrap()
    }

    fn unknown_tables(&mut self, table: &toml::Table) {
        for key in table.keys() {
            if !TABLES.contains(&key.as_str()) {
                let hint = did_you_mean(key, TABLES);
                self.error(
                    key.clone(),
                    format!(
                        "unknown table `[{key}]` (the tables are [package], [requires], [recommends], [build], [rust], [with], [provides], [without], [outside])"
                    ),
                )
                .hint = hint;
            }
        }
    }

    /// A sub-table, or `None` with a mistake when it is something else.
    fn sub<'t>(&mut self, table: &'t toml::Table, key: &str) -> Option<&'t toml::Table> {
        match table.get(key)? {
            toml::Value::Table(t) => Some(t),
            other => {
                self.error(
                    key,
                    format!("`{key}` is {}, not a table", a(other.type_str())),
                );
                None
            }
        }
    }

    fn unknown_keys(&mut self, table: &toml::Table, at: &str, known: &[&str]) {
        for key in table.keys() {
            if !known.contains(&key.as_str()) {
                let hint = did_you_mean(key, known.iter().copied());
                let list = known.join(", ");
                self.error(
                    format!("{at}.{key}"),
                    format!("unknown key `{key}` in [{at}] (the keys are {list})"),
                )
                .hint = hint;
            }
        }
    }

    fn string(&mut self, table: &toml::Table, at: &str, key: &str) -> Option<String> {
        match table.get(key)? {
            toml::Value::String(s) => Some(s.clone()),
            other => {
                self.error(
                    format!("{at}.{key}"),
                    format!("a string, not {}", a(other.type_str())),
                );
                None
            }
        }
    }

    fn required(&mut self, table: &toml::Table, at: &str, key: &str, what: &str) -> Option<String> {
        if !table.contains_key(key) {
            self.error(format!("{at}.{key}"), format!("missing: {what}"));
            return None;
        }
        self.string(table, at, key)
    }

    fn package(&mut self, table: &toml::Table) -> Option<(String, Head)> {
        let Some(head) = self.sub(table, "package") else {
            if !table.contains_key("package") {
                self.error(
                    "package",
                    "no [package] table: a manifest names its package, version, tier and summary",
                );
            }
            return None;
        };
        self.unknown_keys(head, "package", &PACKAGE_KEYS);
        let name = self.required(
            head,
            "package",
            "name",
            "the package's name, the key a game lists",
        );
        let version = self.required(head, "package", "version", "its semver, `0.1.0`");
        let tier = self.required(head, "package", "tier", "kernel, standard, feature or game");
        let summary = self.required(head, "package", "summary", "one line on what it is");
        let engine = self.string(head, "package", "engine");
        let api = self.string(head, "package", "api");

        if let Some(name) = &name {
            if !is_name(name) {
                self.error(
                    "package.name",
                    format!("`{name}` is no package name: a lowercase letter, then lowercase letters, digits and `-`"),
                );
            }
        }
        if let Some(v) = &version {
            if let Err(e) = semver::Version::parse(v) {
                self.error(
                    "package.version",
                    format!("`{v}` is no semver version: {e}"),
                );
            }
        }
        let tier = tier.and_then(|t| match Tier::parse(&t) {
            Some(tier) => Some(tier),
            None => {
                let hint = did_you_mean(&t, Tier::ALL.map(Tier::as_str));
                self.error(
                    "package.tier",
                    format!("`{t}` is no tier (the tiers are kernel, standard, feature, game)"),
                )
                .hint = hint;
                None
            }
        });
        if let Some(s) = &summary {
            if s.trim().is_empty() || s.contains('\n') {
                self.error("package.summary", "one line, not empty");
            }
        }
        if let Some(e) = &engine {
            if let Err(err) = semver::VersionReq::parse(e) {
                self.error(
                    "package.engine",
                    format!("`{e}` is no version requirement: {err}"),
                );
            }
        }
        if let Some(a) = &api {
            if let Err(err) = semver::Version::parse(a) {
                self.error("package.api", format!("`{a}` is no semver version: {err}"));
            }
        }
        match tier {
            Some(Tier::Kernel) => {
                if engine.is_some() {
                    self.error(
                        "package.engine",
                        "the kernel is the engine API: it states `api`, not a range of it",
                    );
                }
                if !head.contains_key("api") {
                    self.error(
                        "package.api",
                        "missing: the kernel states the engine API version, `api = \"0.1.0\"`",
                    );
                }
            }
            Some(_) => {
                if !head.contains_key("engine") {
                    self.error(
                        "package.engine",
                        "missing: the engine API range it builds against, `engine = \"^0.1\"`",
                    );
                }
                if api.is_some() {
                    self.error(
                        "package.api",
                        "only the kernel states the engine API version; a package states its range in `engine`",
                    );
                }
            }
            None => {}
        }
        Some((
            name?,
            Head {
                version: version?,
                tier: tier?,
                summary: summary?,
                engine,
                api,
            },
        ))
    }

    fn requires(&mut self, table: &toml::Table, own: Option<&str>) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let Some(requires) = self.sub(table, "requires") else {
            return out;
        };
        for (name, value) in requires {
            let field = format!("requires.{name}");
            if !is_name(name) {
                self.error(field.clone(), format!("`{name}` is no package name"));
            }
            if Some(name.as_str()) == own {
                self.error(field.clone(), "a package does not require itself");
            }
            match value {
                toml::Value::String(req) => match semver::VersionReq::parse(req) {
                    Ok(_) => {
                        out.insert(name.clone(), req.clone());
                    }
                    Err(e) => {
                        self.error(field, format!("`{req}` is no version requirement: {e}"));
                    }
                },
                other => {
                    self.error(
                        field,
                        format!(
                            "a version requirement string (`\"*\"`, `\"^0.1\"`), not {}",
                            a(other.type_str())
                        ),
                    );
                }
            }
        }
        out
    }

    /// `[recommends]`: a package name to a one-line reason (#2173).
    fn recommends(&mut self, table: &toml::Table, own: Option<&str>) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let Some(recommends) = self.sub(table, "recommends") else {
            return out;
        };
        for (name, value) in recommends {
            let field = format!("recommends.{name}");
            if !is_name(name) {
                self.error(field.clone(), format!("`{name}` is no package name"));
            }
            if Some(name.as_str()) == own {
                self.error(field.clone(), "a package does not recommend itself");
            }
            match value {
                toml::Value::String(why) if !why.trim().is_empty() && !why.contains('\n') => {
                    out.insert(name.clone(), why.clone());
                }
                toml::Value::String(_) => {
                    self.error(field, "the reason is one line of text, not empty");
                }
                other => {
                    self.error(
                        field,
                        format!(
                            "a one-line reason (`flipbook = \"sprite sheets played as clips\"`), \
                             not {}",
                            a(other.type_str())
                        ),
                    );
                }
            }
        }
        out
    }

    fn strings(&mut self, table: &toml::Table, at: &str, key: &str) -> Vec<String> {
        let field = format!("{at}.{key}");
        let Some(value) = table.get(key) else {
            return Vec::new();
        };
        let Some(items) = value.as_array() else {
            self.error(
                field,
                format!("a list of strings, not {}", a(value.type_str())),
            );
            return Vec::new();
        };
        let mut out: Vec<String> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            match item.as_str() {
                Some(s) if out.iter().any(|o| o == s) => {
                    self.error(format!("{field}[{i}]"), format!("`{s}` is listed twice"));
                }
                Some(s) if s.trim().is_empty() || s.trim() != s => {
                    self.error(
                        format!("{field}[{i}]"),
                        format!("`{s}` is no name: empty, or with spaces at an end"),
                    );
                }
                Some(s) => out.push(s.to_string()),
                None => {
                    self.error(
                        format!("{field}[{i}]"),
                        format!("a string, not {}", a(item.type_str())),
                    );
                }
            }
        }
        out
    }

    fn features(&mut self, table: &toml::Table) -> Vec<String> {
        let Some(build) = self.sub(table, "build") else {
            return Vec::new();
        };
        self.unknown_keys(build, "build", &BUILD_KEYS);
        self.strings(build, "build", "features")
    }

    /// `[rust] player` and `cli`: each a crate the package provides, or a
    /// mistake.
    fn rust(
        &mut self,
        table: &toml::Table,
        provides: &Provides,
    ) -> (Option<String>, Option<String>) {
        let Some(rust) = self.sub(table, "rust") else {
            return (None, None);
        };
        self.unknown_keys(rust, "rust", &RUST_KEYS);
        let mut crate_of = |key: &str| {
            let krate = self.string(rust, "rust", key)?;
            if !provides.crates.contains(&krate) {
                self.error(
                    format!("rust.{key}"),
                    format!("`{krate}` is no crate of this package: name one of [provides] crates"),
                );
            }
            Some(krate)
        };
        (crate_of("player"), crate_of("cli"))
    }

    /// `[rust] public`: crates of its own a package outside the repository
    /// builds against.
    fn public(&mut self, table: &toml::Table, provides: &Provides) -> Vec<String> {
        let Some(rust) = table.get("rust").and_then(toml::Value::as_table) else {
            return Vec::new();
        };
        let crates = self.strings(rust, "rust", "public");
        for (i, krate) in crates.iter().enumerate() {
            if !provides.crates.contains(krate) {
                self.error(
                    format!("rust.public[{i}]"),
                    format!("`{krate}` is no crate of this package: name one of [provides] crates"),
                );
            }
        }
        crates
    }

    /// `[outside.<package>]`, the kernel's alone: its `git` and `version`.
    fn outside(&mut self, table: &toml::Table, tier: Option<Tier>) -> BTreeMap<String, Outside> {
        let mut out = BTreeMap::new();
        let Some(outside) = self.sub(table, "outside") else {
            return out;
        };
        if tier.is_some_and(|t| t != Tier::Kernel) {
            self.error(
                "outside",
                "only the kernel's manifest says where the packages the engine doesn't carry live",
            );
            return out;
        }
        for (name, value) in outside {
            let field = format!("outside.{name}");
            if !is_name(name) {
                self.error(field, format!("`{name}` is no package name"));
                continue;
            }
            let Some(entry) = value.as_table() else {
                self.error(field, format!("a table, not {}", a(value.type_str())));
                continue;
            };
            self.unknown_keys(entry, &field, &OUTSIDE_KEYS);
            let git = self.required(entry, &field, "git", "the repository it lives in");
            let version = self.required(entry, &field, "version", "the requirement a line names");
            let commands = self.strings(entry, &field, "commands");
            if let Some(Err(why)) = git.as_deref().map(source::check_url) {
                self.error(format!("{field}.git"), format!("the URL {why}"));
            }
            if let Some(Err(e)) = version.as_deref().map(semver::VersionReq::parse) {
                self.error(
                    format!("{field}.version"),
                    format!("no version requirement: {e}"),
                );
            }
            if let (Some(git), Some(version)) = (git, version) {
                out.insert(
                    name.clone(),
                    Outside {
                        git,
                        version,
                        commands,
                    },
                );
            }
        }
        out
    }

    /// `[rust.devices]`: device names, each a list of `crate/feature`, the
    /// crate one of the package's own.
    fn devices(
        &mut self,
        table: &toml::Table,
        provides: &Provides,
    ) -> BTreeMap<String, Vec<String>> {
        let mut out = BTreeMap::new();
        let Some(value) = table
            .get("rust")
            .and_then(toml::Value::as_table)
            .and_then(|rust| rust.get("devices"))
        else {
            return out;
        };
        let Some(devices) = value.as_table() else {
            self.error(
                "rust.devices",
                format!("a table, not {}", a(value.type_str())),
            );
            return out;
        };
        for name in devices.keys() {
            let field = format!("rust.devices.{name}");
            if !is_name(name) {
                self.error(
                    field,
                    format!("`{name}` is no feature name: [a-z][a-z0-9-]*"),
                );
                continue;
            }
            let features = self.strings(devices, "rust.devices", name);
            for (i, f) in features.iter().enumerate() {
                let mistake = match f.split_once('/') {
                    Some((krate, feature)) if !feature.is_empty() && !feature.contains('/') => {
                        (!provides.crates.iter().any(|c| c == krate)).then(|| {
                            format!(
                                "`{krate}` is no crate of this package: name one of [provides] crates"
                            )
                        })
                    }
                    _ => Some(format!("`{f}` is no crate's feature: write `crate/feature`")),
                };
                if let Some(message) = mistake {
                    self.error(format!("{field}[{i}]"), message);
                }
            }
            out.insert(name.clone(), features);
        }
        out
    }

    /// `[with.<package>]`: each a table of `features`, naming a package
    /// other than this one (whether it is one is the cross-file check's).
    fn with(&mut self, table: &toml::Table, own: Option<&str>) -> BTreeMap<String, Vec<String>> {
        let mut out = BTreeMap::new();
        let Some(with) = self.sub(table, "with") else {
            return out;
        };
        for (name, part) in with {
            let field = format!("with.{name}");
            if Some(name.as_str()) == own {
                self.error(
                    field,
                    "a package's part with itself is the package: put it in [build]",
                );
                continue;
            }
            let Some(part) = part.as_table() else {
                self.error(field, format!("a table, not {}", a(part.type_str())));
                continue;
            };
            self.unknown_keys(part, &field, &WITH_KEYS);
            out.insert(name.clone(), self.strings(part, &field, "features"));
        }
        out
    }

    /// `[without]`: `does`, a phrase, and `policies`, names.
    fn without(&mut self, table: &toml::Table) -> Without {
        let Some(without) = self.sub(table, "without") else {
            return Without::default();
        };
        self.unknown_keys(without, "without", &WITHOUT_KEYS);
        let does = self.string(without, "without", "does");
        if does.as_deref().is_some_and(|d| d.trim().is_empty()) {
            self.error(
                "without.does",
                "empty: say what the parts do, or leave the key out",
            );
        }
        Without {
            does,
            policies: self.strings(without, "without", "policies"),
        }
    }

    fn provides(&mut self, table: &toml::Table) -> Provides {
        let mut out = Provides::default();
        let Some(provides) = self.sub(table, "provides") else {
            return out;
        };
        let keys = Kind::ALL.map(Kind::key);
        self.unknown_keys(provides, "provides", &keys);
        for kind in Kind::ALL {
            *out.of_mut(kind) = self.strings(provides, "provides", kind.key());
        }
        for (i, command) in out.commands.clone().iter().enumerate() {
            let words: Vec<&str> = command.split(' ').collect();
            if words.iter().any(|w| w.is_empty() || w.starts_with('-')) {
                self.error(
                    format!("provides.commands[{i}]"),
                    format!("`{command}` is no command path: words below `flint`, one space apart, no flags"),
                );
            }
        }
        for (i, flag) in out.flags.clone().iter().enumerate() {
            if FlagLine::parse(flag).is_none() {
                self.error(
                    format!("provides.flags[{i}]"),
                    format!(
                        "`{flag}` is no flag line: a command's words below `flint`, then `--flag`, \
                         then at most one value, one space apart"
                    ),
                );
            }
        }
        for (i, spec) in out.specs.clone().iter().enumerate() {
            if spec_ending(spec).is_none() {
                self.error(
                    format!("provides.specs[{i}]"),
                    format!(
                        "`{spec}` is no spec pattern: `*` and then the files' ending, as \
                         `*.procgen.toml`"
                    ),
                );
            }
        }
        if !out.script_functions.is_empty() && out.script_modules.is_empty() {
            self.error(
                "provides.script_functions",
                "script functions with no script module: list the module that declares them \
                 under [provides] script_modules",
            );
        }
        for (i, field) in out.fields.clone().iter().enumerate() {
            if field_of(field).is_none() {
                self.error(
                    format!("provides.fields[{i}]"),
                    format!(
                        "`{field}` is no field: a component's name, `.` and one of its \
                         fields, as `music_session.chart`, or a family of them ending in \
                         `.*`, as `terrain.grass.*`"
                    ),
                );
            }
        }
        out
    }
}

/// A `[provides] fields` entry read: `("music_session", "chart")` of
/// `music_session.chart`. The field may be a dotted key, as a schema
/// declares `"grass.enabled"` on `terrain`, and its last part may be `*`
/// (#1896): `terrain.grass.*` names every `grass.<key>` field of a
/// terrain, one entry for a family of keys. `None` unless it is a
/// component's name, `.`, then the field's names one `.` apart, a `*`
/// only last and only after a name.
pub fn field_of(entry: &str) -> Option<(&str, &str)> {
    let (component, field) = entry.split_once('.')?;
    let name = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let parts: Vec<&str> = field.split('.').collect();
    let (last, before) = parts.split_last()?;
    let fits =
        before.iter().all(|p| name(p)) && (name(last) || (*last == "*" && !before.is_empty()));
    (name(component) && fits).then_some((component, field))
}

/// Whether the `[provides] fields` entry `entry` names `item`, a field as
/// a scene writes it (`<component>.<key>`, the key whole:
/// `terrain.grass.enabled`): the same text, or under an entry's `.*`, a
/// field the part before the `*` starts (`terrain.grass.*` names
/// `terrain.grass.density`, never `terrain.grass` or `terrain.grassy`).
pub fn field_names(entry: &str, item: &str) -> bool {
    match entry.strip_suffix('*') {
        Some(prefix) => item.len() > prefix.len() && item.starts_with(prefix),
        None => entry == item,
    }
}

/// Whether an entity writes a field the `[provides] fields` entry `entry`
/// names, `component` being its table of a component by name (#1896): the
/// question a host asks of a package's fields when the package isn't there
/// to read them, an entry a family or one field alike.
pub fn writes_field<'v>(entry: &str, component: impl Fn(&str) -> Option<&'v toml::Value>) -> bool {
    let Some((name, _)) = field_of(entry) else {
        return false;
    };
    component(name)
        .and_then(toml::Value::as_table)
        .is_some_and(|t| t.keys().any(|k| field_names(entry, &format!("{name}.{k}"))))
}

/// The style whose table a `[provides] fields` entry names (#2016):
/// `ascii` of `post_process.styles.ascii`, the table of a style a package
/// brings under the kernel's `[post_process.styles]`. A `style_mask`
/// names that style by the same name (`style = "ascii"`), so the entry is
/// how a host that lacks the package finds a mask that uses it. `None` for
/// any other entry, a family (`post_process.styles.*`) among them.
pub fn style_of_field(entry: &str) -> Option<&str> {
    entry
        .strip_prefix("post_process.styles.")
        .filter(|style| is_style_name(style))
}

/// A style's name as a `post_process.styles.<name>` key gives it: one part,
/// letters, digits and `_`.
fn is_style_name(style: &str) -> bool {
    !style.is_empty() && style.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether a scene's top-level tables (`tables`, as written) write what a
/// `[provides] fields` entry on a scene table names (#1915): the invert
/// package's `post_process.styles.invert`, the table of a style it brings
/// under the kernel's `[post_process.styles]`. The entry's parts are
/// followed as nested tables (a dotted key written whole counts too, as a
/// component's field is), and a last `*` is any key there.
pub fn table_writes_field(entry: &str, tables: &toml::Table) -> bool {
    let Some((table, field)) = field_of(entry) else {
        return false;
    };
    let Some(mut at) = tables.get(table) else {
        return false;
    };
    let parts: Vec<&str> = field.split('.').collect();
    for (i, part) in parts.iter().enumerate() {
        let Some(t) = at.as_table() else {
            return false;
        };
        if *part == "*" {
            return !t.is_empty();
        }
        if i + 1 < parts.len() && t.contains_key(&parts[i..].join(".")) {
            return true;
        }
        match t.get(*part) {
            Some(v) => at = v,
            None => return false,
        }
    }
    true
}

/// A `[provides] specs` pattern's ending: `.procgen.toml` of
/// `*.procgen.toml`. `None` for anything else: the one `*` comes first, then
/// a `.`, and no folder.
pub fn spec_ending(pattern: &str) -> Option<&str> {
    pattern
        .strip_prefix('*')
        .filter(|e| e.len() > 1 && e.starts_with('.') && !e.contains(['*', '/', '\\', ' ']))
}

/// A `[provides] flags` line read: `asset resolve --strategy ai_generate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlagLine<'a> {
    /// The command's words below `flint`: `["asset", "resolve"]`.
    pub command: Vec<&'a str>,
    /// The flag as written, dashes and all: `--strategy`.
    pub flag: &'a str,
    /// One value of it, when the line names one: `ai_generate`.
    pub value: Option<&'a str>,
}

impl<'a> FlagLine<'a> {
    /// The line, or `None` when it isn't one.
    pub fn parse(line: &'a str) -> Option<Self> {
        let words: Vec<&str> = line.split(' ').collect();
        let at = words.iter().position(|w| w.starts_with("--"))?;
        let (command, rest) = words.split_at(at);
        let named = |w: &&str| !w.is_empty() && !w.starts_with('-');
        let flag = rest[0];
        let ok = !command.is_empty()
            && command.iter().all(named)
            && flag.len() > 2
            && rest.len() <= 2
            && rest[1..].iter().all(named);
        ok.then(|| Self {
            command: command.to_vec(),
            flag,
            value: rest.get(1).copied(),
        })
    }

    /// Whether the line's value names `given`: the same word, or for a
    /// value ending `.*` (`render --sweep wooze.*`, #1595) any word that
    /// starts with what comes before the `*`, more after it.
    pub fn names_value(&self, given: &str) -> bool {
        match self.value {
            Some(value) => match value.strip_suffix('*').filter(|p| p.ends_with('.')) {
                Some(prefix) => given.len() > prefix.len() && given.starts_with(prefix),
                None => value == given,
            },
            None => false,
        }
    }
}

#[cfg(test)]
mod tests;
