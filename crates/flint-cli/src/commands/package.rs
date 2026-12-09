//! `flint package` (#1331, ADR 0136): the engine's packages, from their
//! manifests (`packages/<name>/package.toml`, read by
//! `flint_core::package`).
//!
//! ```bash
//! flint package list            # each package: tier, version, what it owns
//! flint package list --json     # the same as one JSON document
//! flint package list --dir d    # the manifests under another folder
//! ```
//!
//! The folder is the project's engine: `engine/packages` in a game that
//! carries the engine as a subtree, `packages/` in an engine checkout, else
//! the tree this binary was built from. A game's own `packages/` (#1562) is
//! read after it, its packages listed by tier `game` (#1608). Nothing is
//! compiled or built: the answer is the manifests'. A manifest with a mistake is listed among the
//! problems, each naming its file and key, and the command exits 1.

use crate::output::{self, Answer};
use anyhow::Result;
use flint_core::diagnostic::Diagnostic;
use flint_core::package::{self, Kind, Package, Packages};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

mod edit;
mod game;
#[cfg(test)]
mod owners;
mod releases;
pub(crate) mod used;

#[derive(clap::Subcommand)]
pub enum PackageCommands {
    /// Every package: its tier, version, requirements, the features that
    /// build it, and the crates, components, archetypes, scene tables,
    /// script modules and commands it owns
    List(ListArgs),
    /// The packages the project's scenes, prefabs and scripts use, from
    /// their components, scene tables, script calls and procgen specs; with
    /// `--write`, the `[packages]` table of flint.toml that lists them
    Used(used::UsedArgs),
    /// List a package in flint.toml (`living`, `sprite@^0.4`, `--git <url>`,
    /// `--path <dir>`) as a range on the version it resolves to, or delete
    /// a standard package's `= false`; brings what it requires, prints what
    /// it recommends, writes flint.lock
    Add(Box<edit::AddArgs>),
    /// Leave a package out: a standard one is set to `false`, a feature
    /// package's line deleted; refused while a package in the build
    /// requires it
    Remove(Box<edit::RemoveArgs>),
    /// Pick packages again: every git one inside its line, or one by name
    /// (to the newest release this engine admits, or `name@<req>`),
    /// rewriting flint.lock; a release that needs a newer engine is
    /// refused, naming the engine pull
    Update(Box<edit::UpdateArgs>),
    /// Each package in the build against its source's release tags: the
    /// newest this engine admits, and a newer one that needs a newer engine
    Outdated(Box<releases::OutdatedArgs>),
    /// A package's releases, from its source's tags: each version's engine
    /// range, requirements and notes, and what it recommends and what
    /// requires it (`info engine`: the engine's own tags)
    Info(Box<releases::InfoArgs>),
}

#[derive(clap::Args)]
pub struct ListArgs {
    /// The folder holding a folder a package (`<name>/package.toml`).
    /// Without it: the project's `engine/packages`, an engine checkout's
    /// `packages`, else the tree this binary was built from, and then the
    /// game's own `packages/`
    #[arg(long, value_name = "DIR")]
    pub dir: Option<PathBuf>,

    /// Only the packages this flint was compiled with: each whose `[build]
    /// features` the binary has (the kernel's always). A command of one
    /// left out exits 2 naming it
    #[arg(long)]
    pub built: bool,
}

pub fn run(cmd: PackageCommands) -> Result<()> {
    match cmd {
        PackageCommands::List(args) => list(args),
        PackageCommands::Used(args) => used::run(args),
        PackageCommands::Add(args) => edit::add(*args),
        PackageCommands::Remove(args) => edit::remove(*args),
        PackageCommands::Update(args) => edit::update(*args),
        PackageCommands::Outdated(args) => releases::outdated(*args),
        PackageCommands::Info(args) => releases::info(*args),
    }
}

fn list(args: ListArgs) -> Result<()> {
    let (dir, game, root) = match args.dir {
        Some(dir) => (dir, None, None),
        None => {
            let project = flint_core::project::Project::current()?;
            (
                default_dir(&project)?,
                game_dir(&project),
                Some(project.root.clone()),
            )
        }
    };
    // Absolute, so each file prints from the working directory
    let dir = std::path::absolute(&dir).unwrap_or(dir);
    // With what `flint build` fetched for the game (#2171)
    let mut read = Packages::read_for(&dir, game.as_deref(), root.as_deref());
    let game = game.as_deref();
    if !args.built {
        return output::emit(&answer(&read, game));
    }
    let of = read.packages.len();
    read.packages.retain(is_built);
    let mut answer = answer(&read, game);
    answer.text = built_text(&read, of);
    answer.json["built"] = json!(true);
    answer.json["features"] = json!(built_features());
    output::emit(&answer)
}

/// Whether this binary was built with `p`: every feature its manifest
/// builds it with is on (#1333), and a game's own package with Rust for the
/// player is in the run's launcher (#1608): a game package has no feature,
/// so only the game's `flint build` brings it in.
pub(crate) fn is_built(p: &Package) -> bool {
    // A package from a source is built through the game's launcher, its
    // stock feature left off (#2171): the registry says whether it is in
    let features = p.source.is_some()
        || p.features
            .iter()
            .all(|f| crate::commands::absent::built_with(f));
    let player = (p.tier != package::Tier::Game && p.source.is_none())
        || p.player.is_none()
        || flint_player::packages::registry().has(&p.name);
    features && player
}

/// Every package of the tree this flint was built from, each with whether
/// the binary has it (#1336: `flint examples --check` passes over an
/// example whose package is out). Where that tree has gone (a binary
/// copied to another machine), each package feature stands for the package
/// of its name, as every manifest's `[build] features` does today.
pub(crate) fn packages_built() -> Vec<(String, bool)> {
    let read = Packages::read(&built_from().join(package::PACKAGES_DIR));
    if read.packages.is_empty() {
        return crate::commands::absent::built_features()
            .map(|(f, on)| (f.to_string(), *on))
            .collect();
    }
    read.packages
        .iter()
        .map(|p| (p.name.clone(), is_built(p)))
        .collect()
}

/// The Cargo features this binary was compiled with, of those a package
/// can name.
fn built_features() -> Vec<&'static str> {
    crate::commands::absent::built_features()
        .filter(|(_, on)| *on)
        .map(|(f, _)| *f)
        .collect()
}

/// `--built`'s text: one line a package, then what it was built with.
fn built_text(read: &Packages, of: usize) -> String {
    let width = read
        .packages
        .iter()
        .map(|p| p.name.len())
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    for p in &read.packages {
        let from = p
            .source
            .as_ref()
            .map(|s| format!("  (from {s})"))
            .unwrap_or_default();
        out.push_str(&format!(
            "{:width$}  {:<8}  {}  {}{from}\n",
            p.name,
            p.tier.as_str(),
            p.version,
            p.summary
        ));
    }
    out.push_str(&format!(
        "{} of {} packages built into this flint (features: {})\n",
        read.packages.len(),
        of,
        built_features().join(", ")
    ));
    for d in &read.problems {
        out.push_str(&format!("  {}\n", d.one_line()));
    }
    out
}

/// Whether this flint lacks `feature`: one of the package features it
/// can be built with, compiled out (#1333's `BUILT_FEATURES`).
pub fn lacks(feature: &str) -> bool {
    crate::commands::absent::built_features().any(|(f, on)| *f == feature && !on)
}

/// The packages the project at `at` (a scene, or a project's flint.toml)
/// lists that this flint was built without (#1335): what `flint render`
/// refuses and `flint check` reports, naming `flint build`, or the sync
/// script first for one whose folder the launchers don't know yet (#1589).
/// A `[build] features` entry this flint never heard of is one it lacks:
/// it was built from launchers without it. `None` with no `[packages]`
/// table, or schemas that don't resolve (that command says so itself).
pub fn unbuilt_at(at: &Path, flags: &[String]) -> Option<flint_player::packages::Unbuilt> {
    unbuilt_in(&flint_core::project::schema_dirs(Some(at), flags).ok()?)
}

/// [`unbuilt_at`] of schemas already resolved.
pub fn unbuilt_in(
    dirs: &flint_core::project::SchemaDirs,
) -> Option<flint_player::packages::Unbuilt> {
    flint_player::packages::unbuilt(dirs, &flint_player::packages::this_binary(), lacks_features)
}

/// Whether one of `m`'s `[build] features` is compiled out of this flint,
/// or is one it never heard of: [`unbuilt_in`]'s question of a manifest.
fn lacks_features(m: &Package) -> bool {
    let known = |f: &str| crate::commands::absent::built_features().any(|(k, _)| *k == f);
    // A package from a source is the launcher's, not a feature (#2171)
    if m.source.is_some() {
        return m.player.is_some() && !flint_player::packages::registry().has(&m.name);
    }
    m.features.iter().any(|f| lacks(f) || !known(f))
}

/// Whether this flint lacks the package `m`, so a project that lists it
/// is refused by [`unbuilt_in`] (`flint check`, `flint render`): its
/// features are out ([`lacks_features`]), or its player part isn't in the
/// run's registry (`flint_player::packages::unbuilt` asks that itself).
/// `flint init` asks it of each standard package (#2189).
pub fn lacks_package(m: &Package) -> bool {
    lacks_features(m) || (m.player.is_some() && !flint_player::packages::registry().has(&m.name))
}

/// The engine's package folder for the working directory's project.
/// The packages `[packages]` lets into the project the working directory
/// is in (#1334), held to the engine the project's schemas come from: the
/// schema resolver's own answer. `None` with no `[packages]` key, or with
/// schemas that don't resolve for another reason (that command says so).
pub fn project_in_use() -> Result<Option<package::InUse>> {
    use flint_core::project::SchemaDirsError;
    match flint_core::project::schema_dirs(None, &[] as &[&Path]) {
        Ok(dirs) => Ok(dirs.packages),
        Err(e @ SchemaDirsError::Packages { .. }) => Err(e.into()),
        Err(_) => Ok(None),
    }
}

/// The manifests a project's `[packages]` is held to: its engine's
/// ([`packages_dir_for`]), then the game's own `packages/` (#1562), each
/// of those `tier = "game"` (#1608).
pub(crate) fn project_packages(project: &flint_core::project::Project) -> Result<Packages> {
    let dir = packages_dir_for(project)?;
    Ok(Packages::read_for(
        &dir,
        game_dir(project).as_deref(),
        Some(&project.root),
    ))
}

/// A game's own package folder (#1562): `packages/` at the project root,
/// beside its `schemas/` and `flint.toml`, when it is there and is no
/// engine's. `flint build` finds it the same way.
fn game_dir(project: &flint_core::project::Project) -> Option<PathBuf> {
    flint_core::project::game_packages_beside(&project.root.join("schemas"))
}

/// The engine package folder of `project`: the one its schema directories
/// come from, else its `engine/packages` (or an engine checkout's own),
/// else the tree this binary was built from.
fn packages_dir_for(project: &flint_core::project::Project) -> Result<PathBuf> {
    let at = project.root.join(flint_core::project::MANIFEST_FILE);
    if let Ok(dirs) = flint_core::project::schema_dirs(Some(&at), &[] as &[&Path]) {
        if let Some(dir) = flint_core::project::engine_packages_for(&dirs.dirs) {
            return Ok(dir);
        }
    }
    if let Some(dir) = package::engine_packages_dir(&project.root) {
        return Ok(dir);
    }
    let built = built_from().join(package::PACKAGES_DIR);
    anyhow::ensure!(
        built.is_dir(),
        "no engine packages for {}: none beside its schemas, no engine/packages, and no {}",
        flint_core::project::shown(&project.root),
        flint_core::project::shown(&built)
    );
    Ok(built)
}

fn default_dir(project: &flint_core::project::Project) -> Result<PathBuf> {
    if let Some(dir) = package::engine_packages_dir(&project.root) {
        return Ok(dir);
    }
    let built = built_from().join(package::PACKAGES_DIR);
    if built.is_dir() {
        return Ok(built);
    }
    anyhow::bail!(
        "no engine packages here: neither {}/engine/packages nor {} exists (pass --dir)",
        flint_core::project::shown(&project.root),
        flint_core::project::shown(&built)
    )
}

/// The Flint tree this binary was built from.
fn built_from() -> PathBuf {
    let cli = Path::new(env!("CARGO_MANIFEST_DIR"));
    cli.parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| cli.join("../.."))
}

/// A path as the user would type it from here, with forward slashes.
pub(crate) fn shown(path: &Path) -> String {
    let cwd = std::env::current_dir().ok();
    let rel = cwd
        .as_deref()
        .and_then(|cwd| path.strip_prefix(cwd).ok())
        .unwrap_or(path);
    match flint_core::project::shown(rel) {
        here if here.is_empty() => ".".to_string(),
        shown => shown,
    }
}

fn answer(read: &Packages, game: Option<&Path>) -> Answer {
    Answer::new(text(read, game), document(read, game)).failed_if(read.failed())
}

/// One package as the JSON lists it.
pub(crate) fn package_json(p: &Package) -> Value {
    let mut v = json!({
        "name": p.name,
        "tier": p.tier.as_str(),
        "version": p.version,
        "summary": p.summary,
        "engine": p.engine,
        "api": p.api,
        "requires": p.requires,
        "recommends": p.recommends,
        "features": p.features,
        "file": shown(&p.file),
        "source": p.source,
        // #2175: what goes well with it, the crates an outside package
        // builds against, and (the kernel's) where each package the engine
        // doesn't carry lives
        "recommends": p.recommends,
        "public": p.public,
        "outside": p.outside.iter().map(|(name, at)| {
            (name.clone(), json!({ "git": at.git, "version": at.version, "commands": at.commands, "line": at.line(name) }))
        }).collect::<serde_json::Map<_, _>>(),
    });
    for kind in Kind::ALL {
        v[kind.key()] = json!(p.provides.of(kind));
    }
    v
}

pub(crate) fn problem_json(d: &Diagnostic) -> Value {
    let mut v = serde_json::to_value(d).unwrap_or(Value::Null);
    if let Some(file) = &d.file {
        v["file"] = json!(shown(file));
    }
    v
}

fn document(read: &Packages, game: Option<&Path>) -> Value {
    json!({
        "dir": shown(&read.dir),
        "game_dir": game.map(shown),
        "valid": !read.failed(),
        "packages": read.packages.iter().map(package_json).collect::<Vec<_>>(),
        "problems": read.problems.iter().map(problem_json).collect::<Vec<_>>(),
    })
}

fn text(read: &Packages, game: Option<&Path>) -> String {
    let mut out = String::new();
    let width = read
        .packages
        .iter()
        .map(|p| p.name.len())
        .max()
        .unwrap_or(0);
    for p in &read.packages {
        out.push_str(&format!(
            "{:width$}  {:<8}  {}  {}\n",
            p.name,
            p.tier.as_str(),
            p.version,
            p.summary
        ));
        let mut rows: Vec<(&str, String)> = Vec::new();
        match (&p.api, &p.engine) {
            (Some(api), _) => rows.push(("api", api.clone())),
            (None, Some(engine)) => rows.push(("engine", engine.clone())),
            (None, None) => {}
        }
        if !p.requires.is_empty() {
            let reqs: Vec<String> = p
                .requires
                .iter()
                .map(|(name, req)| {
                    if req == "*" {
                        name.clone()
                    } else {
                        format!("{name} {req}")
                    }
                })
                .collect();
            rows.push(("requires", reqs.join(", ")));
        }
        if !p.recommends.is_empty() {
            let names: Vec<&str> = p.recommends.keys().map(String::as_str).collect();
            rows.push(("recommends", names.join(", ")));
        }
        if !p.features.is_empty() {
            rows.push(("features", p.features.join(", ")));
        }
        for (name, why) in &p.recommends {
            rows.push(("recommends", format!("{name}: {why}")));
        }
        if !p.public.is_empty() {
            rows.push(("public", p.public.join(", ")));
        }
        for (name, at) in &p.outside {
            rows.push(("outside", format!("{name} at {} ({})", at.git, at.version)));
        }
        if let Some(source) = &p.source {
            rows.push(("source", source.clone()));
        }
        for kind in Kind::ALL {
            let items = p.provides.of(kind);
            if !items.is_empty() {
                let label = match kind {
                    Kind::SceneTable => "tables",
                    Kind::ScriptModule => "modules",
                    other => other.key(),
                };
                let shown_items: Vec<String> = match kind {
                    Kind::SceneTable => items.iter().map(|t| format!("[{t}]")).collect(),
                    _ => items.to_vec(),
                };
                rows.push((
                    label,
                    format!("{} ({})", shown_items.join(", "), items.len()),
                ));
            }
        }
        for (label, value) in rows {
            let head = format!("{:width$}  {label:<10} ", "");
            out.push_str(&wrapped(&head, &value));
        }
        out.push('\n');
    }
    out.push_str(&format!(
        "{} packages in {}",
        read.packages.len(),
        shown(&read.dir)
    ));
    if let Some(game) = game {
        let own = read
            .packages
            .iter()
            .filter(|p| p.tier == package::Tier::Game)
            .count();
        out.push_str(&format!(
            ", {own} of them the game's own in {}",
            shown(game)
        ));
    }
    if read.problems.is_empty() {
        out.push('\n');
    } else {
        out.push_str(&format!(", {} problems:\n", read.problems.len()));
        for d in &read.problems {
            let mut d = d.clone();
            d.file = d.file.as_deref().map(|f| PathBuf::from(shown(f)));
            out.push_str(&format!("  {}\n", d.one_line()));
        }
    }
    out
}

/// How wide a listed row may run before it wraps.
const WRAP: usize = 100;

/// `head` then `value`, wrapped after a `, ` to [`WRAP`] columns, each
/// line after the first indented under the value.
fn wrapped(head: &str, value: &str) -> String {
    let indent = " ".repeat(head.len());
    let pieces: Vec<&str> = value.split(", ").collect();
    let mut out = String::new();
    let mut line = head.to_string();
    for (i, piece) in pieces.iter().enumerate() {
        let piece = if i + 1 < pieces.len() {
            format!("{piece},")
        } else {
            piece.to_string()
        };
        if i > 0 && line.len() + 1 + piece.len() > WRAP {
            out.push_str(&line);
            out.push('\n');
            line = indent.clone();
        } else if i > 0 {
            line.push(' ');
        }
        line.push_str(&piece);
    }
    out.push_str(&line);
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_row_wraps_under_its_value() {
        let head = format!("{:6}  {:<10} ", "", "crates");
        let value = (0..30).map(|i| format!("crate-{i}")).collect::<Vec<_>>();
        let text = wrapped(&head, &value.join(", "));
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|l| l.len() <= WRAP), "{text}");
        assert!(lines[1].starts_with(&" ".repeat(head.len())));
        assert!(lines[1].as_bytes()[head.len()] != b' ');
        let joined: String = lines.iter().map(|l| l.trim()).collect::<Vec<_>>().join(" ");
        assert_eq!(joined, format!("{}{}", head.trim_start(), value.join(", ")));
    }

    fn repo() -> Packages {
        Packages::read(&built_from().join(package::PACKAGES_DIR))
    }

    #[test]
    fn the_text_lists_each_package_and_what_it_owns() {
        let packages = repo();
        let text = text(&packages, None);
        // The version is the manifest's: a release moves it (#2151)
        let living = &packages.get("living").expect("living's manifest").version;
        assert!(
            text.contains(&format!(
                "living         feature   {living}  Props that hold and glide, and the wooze field\n"
            )),
            "{text}"
        );
        assert!(
            text.contains("               requires   procgen\n"),
            "{text}"
        );
        assert!(
            text.contains("               tables     [living], [wooze] (2)\n"),
            "{text}"
        );
        assert!(
            text.contains(
                "               commands   music validate, music play, music render (3)\n"
            ),
            "{text}"
        );
        assert!(
            text.trim_end().ends_with("30 packages in ") || text.contains("30 packages in "),
            "{text}"
        );
    }

    /// #1335's done-when, in whichever build runs it: a project listing
    /// `living`, held to this flint. CI's headless job runs `package::` on
    /// the build with no package, where it must name `flint build`.
    #[test]
    fn a_flint_without_a_listed_package_names_flint_build() {
        let dir = std::env::temp_dir()
            .join(format!("flint-unbuilt-{}", std::process::id()))
            .join("game");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let schemas = flint_core::project::shown(&built_from().join("schemas"));
        std::fs::write(
            dir.join("flint.toml"),
            format!(
                "[project]
schemas = [\"{schemas}\"]

[packages]
living = \"*\"
"
            ),
        )
        .unwrap();
        let found = unbuilt_at(&dir.join("flint.toml"), &[]);
        if crate::commands::absent::built_with("living") {
            assert_eq!(found, None);
        } else {
            let found = found.expect("a flint without living lacks it");
            assert!(found.packages.contains(&"living".to_string()), "{found:?}");
            let said = found.to_string();
            // The no-package build lacks the standard ones too (`debug-hud`
            // first since #1583), so `living` is somewhere in the list
            assert!(said.contains("built without the `"), "{said}");
            assert!(said.contains("`living`"), "{said}");
            assert!(said.contains("run `flint build`"), "{said}");
        }
        // With no list there is nothing to hold the build to
        std::fs::write(
            dir.join("flint.toml"),
            format!(
                "[project]
schemas = [\"{schemas}\"]
"
            ),
        )
        .unwrap();
        assert_eq!(unbuilt_at(&dir.join("flint.toml"), &[]), None);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// #1589's done-when for `flint check` (and `flint render`, which ask
    /// the same): a copy of this tree's engine with `buoy` dropped into its
    /// `packages/` and the sync not run, listed by a game beside it. This
    /// flint never heard of buoy's feature, so it lacks the package, and the
    /// hint names the sync script before `flint build`; once both launchers
    /// declare the feature, the same package is the plain `flint build`.
    #[test]
    fn a_listed_package_the_launchers_dont_know_names_the_sync_script() {
        let real = built_from();
        let root = std::env::temp_dir().join(format!("flint-unsynced-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let engine = root.join("engine");
        std::fs::create_dir_all(engine.join("schemas")).unwrap();
        for entry in std::fs::read_dir(real.join("packages")).unwrap() {
            let file = entry.unwrap().path().join("package.toml");
            if file.is_file() {
                let to = engine
                    .join("packages")
                    .join(file.parent().unwrap().file_name().unwrap());
                std::fs::create_dir_all(&to).unwrap();
                std::fs::copy(&file, to.join("package.toml")).unwrap();
            }
        }
        std::fs::create_dir_all(engine.join("packages/buoy")).unwrap();
        std::fs::write(
            engine.join("packages/buoy/package.toml"),
            "[package]\nname = \"buoy\"\nversion = \"0.1.0\"\ntier = \"feature\"\n\
             summary = \"A float on the water\"\nengine = \"^0.1\"\n\n\
             [build]\nfeatures = [\"buoy\"]\n\n[rust]\nplayer = \"flint-buoy\"\n\n\
             [provides]\ncrates = [\"flint-buoy\"]\ncomponents = [\"buoy\"]\n",
        )
        .unwrap();
        let launchers = |synced: bool| {
            for launcher in ["flint-player", "flint-cli"] {
                let text =
                    std::fs::read_to_string(real.join("crates").join(launcher).join("Cargo.toml"))
                        .unwrap();
                let text = if synced {
                    text.replacen("[features]", "[features]\nbuoy = []", 1)
                } else {
                    text
                };
                let to = engine.join("crates").join(launcher);
                std::fs::create_dir_all(&to).unwrap();
                std::fs::write(to.join("Cargo.toml"), text).unwrap();
            }
        };
        let game = root.join("game");
        std::fs::create_dir_all(&game).unwrap();
        let schemas = flint_core::project::shown(&engine.join("schemas"));
        std::fs::write(
            game.join("flint.toml"),
            format!("[project]\nschemas = [\"{schemas}\"]\n\n[packages]\nbuoy = \"*\"\n"),
        )
        .unwrap();

        launchers(false);
        let found = unbuilt_at(&game.join("flint.toml"), &[]).expect("this flint lacks buoy");
        // Among others: a flint with no package (CI's headless job) also lacks
        // the standard tier, which the game gets unlisted (#1645). Those the
        // launchers declare, so only buoy is unsynced in every build.
        assert!(found.packages.iter().any(|p| p == "buoy"), "{found:?}");
        assert_eq!(found.unsynced, ["buoy"]);
        let hint = found.hint();
        assert!(
            hint.contains("run `python3 scripts/package-sync.py` in "),
            "{hint}"
        );
        assert!(hint.contains("then `flint build` in the project"), "{hint}");

        launchers(true);
        let found = unbuilt_at(&game.join("flint.toml"), &[]).expect("still not built in");
        assert!(found.unsynced.is_empty(), "{found:?}");
        let hint = found.hint();
        assert!(
            hint.starts_with("run `flint build` in the project"),
            "{hint}"
        );
        assert!(!hint.contains("package-sync"), "{hint}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_json_carries_every_list_by_its_manifest_key() {
        let doc = document(&repo(), None);
        assert_eq!(doc["valid"], true);
        let living = doc["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "living")
            .unwrap();
        assert_eq!(living["scene_tables"], json!(["living", "wooze"]));
        assert_eq!(living["requires"], json!({ "procgen": "*" }));
        assert_eq!(living["api"], Value::Null);
    }
}
