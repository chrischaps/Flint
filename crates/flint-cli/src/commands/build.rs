//! `flint build` (#1335, ADR 0136 decision 10): the project's player and
//! CLI, built with the packages its `flint.toml` lists and nothing else.
//!
//! ```bash
//! flint build                 # a debug flint-player and flint for this project
//! flint build --release       # an optimized pair
//! flint build --dry-run       # the cargo command(s) and where the binaries land
//! flint build --engine-path ../Flint   # another engine checkout
//! flint build --without sound,gamepad  # leave build options out
//! flint build --web           # the web player from the same list (build_web.rs, #1537)
//! ```
//!
//! It reads `[packages]` (#1334) against the engine's manifests
//! (`packages/<name>/package.toml`), turns each package that is in into
//! the Cargo features its `[build] features` names (on flint-player,
//! flint-cli, or both: whichever crate has the feature), keeps each crate's
//! build options (the default features that are no package's: `sound`,
//! `gamepad`, `frame-history`, `dialogs`) but those flint.toml's `[build]
//! without` and `--without` leave out (#1531), and runs `cargo build
//! --no-default-features --features ...` in the engine workspace. With no
//! `[packages]` table every package is in, which is the default build. A
//! name that is no option is refused naming the options there are (a
//! package's name says `<name> = false` instead), and a game's binary that
//! would turn a left-out option back on is refused naming the line.
//!
//! **One cargo run, or two.** Cargo unifies a crate's features across what
//! one run builds, and flint-cli turns on flint-player's `frame-history`
//! in every build. A project whose player leaves out a feature the CLI
//! forces would get it back in a shared run, so its player is built alone
//! first, then the CLI. `debug-hud` was one until #1583; it is a package
//! feature of both crates now, so `debug-hud = false` is one run.
//!
//! **A game's own binary** (#1532). A game that embeds `PlayerApp` in a
//! crate of its own (a `[package]`, or a workspace's member, at the project
//! root that depends on flint-player or flint-cli) gets one more cargo run,
//! in the project root: `cargo build -p <game> --no-default-features
//! --features flint-player/<f>,...` with the stock player's features from
//! the same plan (and flint-cli's, when it depends on that too), plus the
//! game's own defaults. `cargo metadata` finds the crate. What would bring a
//! left-out package back is refused before anything builds, naming the
//! line: a launcher dependency taking its defaults (every package) or
//! pinning one in `features`, or a default feature of the game's that does.
//! Cargo unifies features across what a build links, so a crate further
//! down the game's tree can do the same: when the plan leaves anything out,
//! the tree is resolved as the run would build it (`build_tree.rs`, #1600)
//! and a left-out package's feature or crate, or a left-out option, in it
//! is refused naming the crate whose line brings it and the path there.
//!
//! **A game's own packages** (#1562): a package in the project's
//! `packages/` (`tier = "game"`) that the list lets in and that has Rust
//! (`[rust] player` or `cli`) is built into a launcher crate `flint build`
//! writes, `<engine>/launch/<id>/`, in place of the stock binaries' run
//! (`build_launch.rs`). A game's own binary builds them in too (#1607): its
//! crate depends on each listed one's crate, its `main` hands the parts to
//! `flint_player::packages::launch_with` (what the launcher's does), and its
//! run turns on `<crate>/player` (and `<crate>/cli` on flint-cli). A missing
//! dependency, or one on a package the list leaves out, is refused naming
//! the lines.
//!
//! **A binary that is running.** Windows refuses to overwrite a running
//! `.exe` (`flint.exe` doing this build, a `flint-player.exe` the game is
//! open in), but lets it be renamed in its folder. So before cargo runs,
//! each output binary that exists is renamed to `<name>.old.exe`; a failed
//! build renames them back, and the next start of each binary deletes its
//! old copy (`flint_player::packages::sweep_set_aside`). Elsewhere nothing
//! is renamed.
//!
//! The engine: `--engine-path`, else the checkout of the release
//! `[engine] tag` names (#2176, `build_engine.rs`: fetched into the user
//! cache before the plan), else the project's `engine/` subtree, else
//! the engine its schemas come from, else the project itself when it is an
//! engine checkout, else the tree this flint was built from. The first
//! build of a game, before any flint exists, is `cargo run -p flint-cli --
//! build` from the engine folder.

use crate::output::{self, say, Answer};
use anyhow::{bail, Context, Result};
use flint_core::package::{InUse, Packages, Tier};
use flint_core::project::{self, Project};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

#[path = "build_copies.rs"]
mod copies;
#[path = "build_engine.rs"]
pub(crate) mod engine;
#[path = "build_launch.rs"]
mod launch;
#[path = "build_lock.rs"]
pub(crate) mod lock;
#[path = "build_source.rs"]
pub(crate) mod sources;
#[path = "build_tree.rs"]
mod tree;
#[path = "build_web.rs"]
pub(crate) mod web;

/// The file in the engine's target folder a build holds while cargo runs.
const LOCK_FILE: &str = "flint-build.lock";

/// The two binaries, by package and target name.
const PLAYER: &str = "flint-player";
const CLI: &str = "flint-cli";
const CLI_BIN: &str = "flint";

#[derive(clap::Args, Debug)]
pub struct BuildArgs {
    /// Build optimized binaries (cargo's `--release`)
    #[arg(long)]
    pub release: bool,

    /// The target triple to build for (cargo's `--target`), e.g.
    /// x86_64-unknown-linux-gnu
    #[arg(long, value_name = "TRIPLE")]
    pub target: Option<String>,

    /// Print the cargo command(s) and where the binaries would land, and
    /// build nothing
    #[arg(long)]
    pub dry_run: bool,

    /// The engine workspace to build in. Without it: the project's
    /// `engine/`, else the engine its schemas come from, else the tree this
    /// flint was built from
    #[arg(long, value_name = "DIR")]
    pub engine_path: Option<PathBuf>,

    /// Build options to leave out, comma-separated: sound, gamepad, dialogs,
    /// frame-history (added to flint.toml's `[build] without`)
    #[arg(long, value_name = "OPTIONS", value_delimiter = ',')]
    pub without: Vec<String>,
    /// Build the web player instead: trunk's build of flint-player's page
    /// with the listed packages, in the site's web-release profile
    #[arg(long, conflicts_with = "target")]
    pub web: bool,

    /// Fetch nothing: a package source the cache's mirror can't meet is an
    /// error naming the package (#2171)
    #[arg(long)]
    pub offline: bool,

    /// Build only what flint.lock names: refuse a missing lock, a
    /// requirement it doesn't meet, a tag whose commit moved or files that
    /// differ, naming the package and both values (#2172)
    #[arg(long, conflicts_with = "web")]
    pub locked: bool,
}

/// A package in the build, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Included {
    name: String,
    tier: Tier,
    why: String,
    /// Where a package from a source came from (#2171).
    source: Option<String>,
}

/// One `cargo build` and the binaries it writes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Run {
    /// The words after `cargo`.
    args: Vec<String>,
    /// Where cargo runs: the engine workspace, or a game's root.
    dir: PathBuf,
    /// The output binaries.
    bins: Vec<Bin>,
}

/// A binary a run writes, by the name a user runs it by, and where it
/// lands.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Bin {
    name: String,
    path: PathBuf,
    /// Where the game's own copy goes, named `name` (#2216): a launcher's
    /// bins are linked under its crate's name and copied here after.
    kept: Option<PathBuf>,
}

impl Bin {
    /// Where the binary the game runs is.
    fn shown(&self) -> &Path {
        self.kept.as_deref().unwrap_or(&self.path)
    }
}

/// A game's own binary crate at the project root (#1532).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Game {
    /// Its `[package] name`.
    package: String,
    /// Its Cargo.toml.
    manifest: PathBuf,
    /// Its bin targets.
    bins: Vec<String>,
    /// The launcher crates it depends on (`flint-player`, `flint-cli`), each
    /// with the name its Cargo.toml gives the dependency.
    launchers: Vec<(&'static str, String)>,
    /// Every `--features` word its run passes, its own defaults last.
    features: Vec<String>,
    /// The game's own packages it builds in (#1607): each listed one whose
    /// crate it depends on, by package name.
    packages: Vec<String>,
}

/// The game's own packages with Rust (#1562), and those from a source
/// (#2171), as a game's binary is held to them (#1607, #2198): those the
/// list lets in, and those it leaves out.
#[derive(Default)]
struct GamePackages<'a> {
    listed: Vec<&'a flint_core::package::Package>,
    left_out: Vec<&'a flint_core::package::Package>,
    /// The engine's `packages/`, so a line on the copy it carries is
    /// named as that.
    engine_packages: PathBuf,
    /// Each game package crate a source build wrote out (#2199), by crate
    /// name: the copy the launcher links in place of `packages/<p>/`.
    written: BTreeMap<String, PathBuf>,
}

/// What `flint build` does, worked out before anything runs.
#[derive(Debug, Clone)]
struct Plan {
    project: PathBuf,
    engine: PathBuf,
    /// How the engine was found, in words.
    engine_from: &'static str,
    /// The `flint.toml` whose `[packages]` decided it, if one did.
    manifest: Option<PathBuf>,
    included: Vec<Included>,
    left_out: Vec<String>,
    /// The packages the player's launcher hands the kernel (#1552): the
    /// kernel, then each package in the build with a part in flint-player.
    launcher: Vec<String>,
    /// Each crate's package features, then its build options.
    player: Features,
    cli: Features,
    /// The build options left out (#1531), each with who named it.
    without: Vec<Without>,
    /// The game's own binary crates at the project root, each built in a
    /// run of its own after the engine's (#1532).
    games: Vec<Game>,
    runs: Vec<Run>,
    /// Why the player builds in a run of its own, when it does.
    split: Option<String>,
    /// The launcher written for the game's own packages, when it has any
    /// with Rust (#1562).
    launch: Option<launch::Launch>,
    /// Where that launcher goes: a build with none takes away one an
    /// earlier build left there.
    launch_dir: PathBuf,
    /// Where it waits between builds (#1608): in the engine's target
    /// folder, outside the workspace, so the engine is left as it was found.
    parked: PathBuf,
    /// Where the game's own pair is copied after a launcher's build
    /// (#2216): a build with no launcher takes away one left there.
    kept: PathBuf,
    /// The packages taken from a source (#2171), written out under the
    /// game's `.flint/packages/`, and a line each saying which and why.
    sources: sources::Sourced,
    /// The file a build holds while cargo runs (ADR 0145 section 9), in the
    /// engine's target folder: two games built from one checkout at once
    /// take turns at `launch/` and `Cargo.lock`.
    lock: PathBuf,
    /// What the plan did with `flint.lock` (#2172): none for a game with
    /// no `[packages]` table.
    package_lock: Option<lock::Settled>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Features {
    packages: Vec<String>,
    options: Vec<String>,
    /// The crate's build options this build leaves out (#1531), so not in
    /// `options`.
    without: Vec<String>,
}

/// A build option left out (#1531), and who named it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Without {
    name: String,
    /// `--without`, `flint.toml`, or both.
    by: &'static str,
}

impl Features {
    pub(crate) fn all(&self) -> Vec<String> {
        self.packages.iter().chain(&self.options).cloned().collect()
    }
}

pub fn run(args: BuildArgs) -> Result<()> {
    if args.web {
        let project = with_engine(Project::current()?, &args, false)?;
        let (engine, engine_from) = find_engine(&project, args.engine_path.as_deref())?;
        return web::run(&project, engine, engine_from, &args);
    }
    let (answer, failed) = run_answer(args)?;
    output::emit(&answer.failed_if(failed))
}

/// `flint build`'s answer and whether it failed, said as it runs but not
/// emitted: `flint package add|remove|update --build` (#2173) puts it in
/// its own document.
pub(crate) fn run_answer(args: BuildArgs) -> Result<(Answer, bool)> {
    let project = with_engine(Project::current()?, &args, false)?;
    let (engine, engine_from) = find_engine(&project, args.engine_path.as_deref())?;
    anyhow::ensure!(!args.web, "the web build answers for itself");
    if let Some(wasm) = args.target.as_deref().filter(|t| t.starts_with("wasm32")) {
        bail!(
            "--target {wasm} would build flint-player's and flint's desktop binaries for the \
             browser, not the web player: `flint build --web` builds that (trunk, flint-player's \
             page) from the same list"
        );
    }
    launch::remove_broken(&launch::dir_for(&project, &engine))?;
    let plan = plan(&project, engine, engine_from, &args)?;
    if args.dry_run {
        return Ok((answer(&plan, &Outcome::DryRun), false));
    }
    say!("{}", plan_text(&plan));
    let began = std::time::Instant::now();
    let outcome = build(&plan);
    let outcome = match outcome {
        Ok(set_aside) => Outcome::Built {
            seconds: began.elapsed().as_secs_f64(),
            set_aside,
        },
        Err(e) => Outcome::Failed(format!("{e:#}")),
    };
    let failed = matches!(outcome, Outcome::Failed(_));
    let mut answer = answer(&plan, &outcome);
    // The plan was said before cargo ran; the text now is how it ended
    answer.text = outcome_text(&plan, &outcome);
    Ok((answer, failed))
}

/// The arguments of a plain `flint build`, which a package command's
/// `--build` runs; `dry_run` and `offline` as asked.
pub(crate) fn plain_args(dry_run: bool, offline: bool) -> BuildArgs {
    BuildArgs {
        release: false,
        target: None,
        dry_run,
        engine_path: None,
        without: Vec::new(),
        web: false,
        offline,
        locked: false,
    }
}

/// What a package command (#2173) asks of a build: the plan `flint build
/// --dry-run` makes, so `.flint/packages/` and `flint.lock` are written as
/// a build writes them (ADR 0145 section 10: `add`, `remove` and `update`
/// write the lock), with the lock's tables of `retake` left out of the
/// pick, so those packages are picked again rather than kept.
pub(crate) struct Settles {
    /// Each package in the build: its version, and where it came from (a
    /// URL, `path <folder>`, or none for one carried or the game's own).
    pub included: Vec<(String, String, Option<String>)>,
    /// What the sources came to, a line each (`toy 0.2.0 from ...`).
    pub lines: Vec<String>,
    /// What was done with `flint.lock`.
    pub lock: Option<lock::Settled>,
}

/// The engine `flint build` would build `project` in, and whether it is the
/// game's own `engine/` subtree.
pub(crate) fn engine_of(project: &Project) -> Result<(PathBuf, bool)> {
    let (engine, _) = find_engine(project, None)?;
    let subtree = normal(&project.root.join("engine")) == normal(&engine);
    Ok((engine, subtree))
}

/// [`Settles`] for `project`: its plan made, its lock settled.
pub(crate) fn settle_packages(
    project: &Project,
    offline: bool,
    retake: &[String],
) -> Result<Settles> {
    let retake_engine = retake.iter().any(|n| n == "engine");
    let fresh = with_engine(project.clone(), &plain_args(true, offline), retake_engine)?;
    let project = &fresh;
    let (engine, engine_from) = find_engine(project, None)?;
    launch::remove_broken(&launch::dir_for(project, &engine))?;
    let args = plain_args(true, offline);
    let plan = plan_with(project, engine, engine_from, &args, retake)?;
    let packages = Packages::read_for(
        &plan.engine.join(flint_core::package::PACKAGES_DIR),
        project::game_packages_beside(&project.root.join("schemas")).as_deref(),
        Some(&project.root),
    );
    let included = plan
        .included
        .iter()
        .map(|i| {
            let version = packages
                .get(&i.name)
                .map(|p| p.version.clone())
                .unwrap_or_default();
            (i.name.clone(), version, i.source.clone())
        })
        .collect();
    Ok(Settles {
        included,
        lines: plan.sources.lines.clone(),
        lock: plan.package_lock.clone(),
    })
}

/// `project` with its tagged engine checked out (#2176) and read again,
/// so `engine/` names the checkout; unchanged for a game with no
/// `[engine]` table, or when `--engine-path` names the engine. `retake`
/// (`flint package update engine`) takes the commit the tag names now,
/// not the lock's.
pub(crate) fn with_engine(project: Project, args: &BuildArgs, retake: bool) -> Result<Project> {
    if args.engine_path.is_some() || project.engine.is_none() {
        return Ok(project);
    }
    let Some(ensured) = engine::ensure(&project, args.offline, args.locked, retake)? else {
        return Ok(project);
    };
    for line in &ensured.lines {
        say!("{line}");
    }
    let found = project.found;
    let mut again = Project::at(&project.root)?;
    again.found = found;
    Ok(again)
}

/// How a build ended.
enum Outcome {
    DryRun,
    Built {
        seconds: f64,
        set_aside: Vec<PathBuf>,
    },
    Failed(String),
}

// ── The engine ───────────────────────────────────────────────────────

/// Whether `dir` is an engine workspace `flint build` can build in.
fn is_engine_workspace(dir: &Path) -> bool {
    dir.join("Cargo.toml").is_file()
        && project::is_engine_checkout(dir)
        && dir.join("crates").join(PLAYER).join("Cargo.toml").is_file()
        && dir.join("crates").join(CLI).join("Cargo.toml").is_file()
}

/// The engine workspace for `project`, and how it was found.
pub(crate) fn find_engine(
    project: &Project,
    flag: Option<&Path>,
) -> Result<(PathBuf, &'static str)> {
    if let Some(dir) = flag {
        let dir = normal(dir);
        if !is_engine_workspace(&dir) {
            bail!(
                "--engine-path {}: not a Flint engine workspace (no Cargo.toml with \
                 crates/flint-player and crates/flint-cli there)",
                project::shown(&dir)
            );
        }
        return Ok((dir, "--engine-path"));
    }
    if let Some(e) = &project.engine {
        return match e.checkout.as_deref().filter(|d| is_engine_workspace(d)) {
            Some(dir) => Ok((normal(dir), "the release its [engine] tag names")),
            None => bail!(
                "{}: [engine] tag = \"{}\" has no checkout on this machine yet: run `flint \
                 build`, which fetches it",
                project::shown(&project.manifest_path()),
                e.tag
            ),
        };
    }
    let subtree = project.root.join("engine");
    if is_engine_workspace(&subtree) {
        return Ok((normal(&subtree), "the project's engine/"));
    }
    let manifest = project.root.join(project::MANIFEST_FILE);
    if let Ok(dirs) = project::schema_dirs(Some(&manifest), &[] as &[&Path]) {
        if let Some(engine) = project::engine_packages_for(&dirs.dirs)
            .as_deref()
            .and_then(Path::parent)
            .filter(|dir| is_engine_workspace(dir))
        {
            return Ok((normal(engine), "the engine its schemas come from"));
        }
    }
    if is_engine_workspace(&project.root) {
        return Ok((normal(&project.root), "the project, an engine checkout"));
    }
    let built = built_from();
    if is_engine_workspace(&built) {
        return Ok((built, "the tree this flint was built from"));
    }
    bail!(
        "no engine to build for {}: no engine/ there, none behind its schemas, and \
         this flint's own tree ({}) is gone (pass --engine-path)",
        project::shown(&project.root),
        project::shown(&built)
    )
}

/// The Flint tree this binary was built from.
fn built_from() -> PathBuf {
    normal(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
}

/// `path` absolute, with `.` and `..` folded away by its words alone.
pub(crate) fn normal(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

// ── The plan ─────────────────────────────────────────────────────────

fn plan(
    project: &Project,
    engine: PathBuf,
    engine_from: &'static str,
    args: &BuildArgs,
) -> Result<Plan> {
    plan_with(project, engine, engine_from, args, &[])
}

/// [`plan`], with the lock's tables of `retake` kept out of the pick
/// (`flint package update`, #2173): the lock written after is compared
/// with the whole lock that was there, so what moved is said.
fn plan_with(
    project: &Project,
    engine: PathBuf,
    engine_from: &'static str,
    args: &BuildArgs,
    retake: &[String],
) -> Result<Plan> {
    let Resolved {
        packages,
        in_use,
        sources,
        old_lock,
    } = resolve_packages(project, &engine, args, retake)?;
    let (included, left_out) = included(in_use.as_ref(), project.packages.as_ref(), &packages);

    let player_toml = cargo_toml(&engine.join("crates").join(PLAYER))?;
    let cli_toml = cargo_toml(&engine.join("crates").join(CLI))?;
    let package_features: BTreeSet<String> = packages
        .packages
        .iter()
        .flat_map(|p| p.features.iter().cloned())
        .collect();
    let mut player = Features::default();
    let mut cli = Features::default();
    let mut launcher = Vec::new();
    for inc in &included {
        let p = packages
            .get(&inc.name)
            .expect("included from the manifests");
        // The kernel registers first, in every launcher
        if p.tier == Tier::Kernel {
            launcher.insert(0, p.name.clone());
        }
        // A package from a source is the generated launcher's own
        // dependency, and the stock feature of the one it replaces is left
        // off (ADR 0145 section 9)
        if p.source.is_some() {
            continue;
        }
        for f in &p.features {
            let on_player = has_feature(&player_toml, f);
            let on_cli = has_feature(&cli_toml, f);
            // A folder newer than the launchers' generated features (#1587)
            if !on_player && !on_cli {
                bail!(
                    "{}'s [build] features names `{f}`, which neither flint-player nor \
                     flint-cli has: the package's folder is newer than the launchers' \
                     features. Run `{}` in {}, then `flint build` again",
                    project::shown(&p.file),
                    flint_package::cli::SYNC,
                    project::shown(&engine)
                );
            }
            if on_player && !player.packages.contains(f) {
                player.packages.push(f.clone());
            }
            if on_player && !launcher.contains(&p.name) {
                launcher.push(p.name.clone());
            }
            if on_cli && !cli.packages.contains(f) {
                cli.packages.push(f.clone());
            }
        }
    }
    player.options = build_options(&player_toml, &package_features);
    cli.options = build_options(&cli_toml, &package_features);
    let without = without(project, args);
    leave_out_options(&without, &mut player, &mut cli, &packages)?;
    // The game's own packages with Rust, and those from a source (#2171),
    // which a generated launcher lists
    let own: Vec<&flint_core::package::Package> = included
        .iter()
        .filter_map(|i| packages.get(&i.name))
        .filter(|p| {
            (p.tier == Tier::Game || p.source.is_some()) && (p.player.is_some() || p.cli.is_some())
        })
        .collect();
    launcher.extend(
        own.iter()
            .filter(|p| p.player.is_some())
            .map(|p| p.name.clone()),
    );
    let launch = if own.is_empty() {
        None
    } else {
        let listed = |name: &str| included.iter().any(|i| i.name == name);
        Some(launch::plan(
            project,
            &engine,
            &own,
            &player,
            &cli,
            &listed,
            &sources.crates,
        )?)
    };

    // What flint-cli turns on in flint-player, which a shared run gives
    // the player too
    let forced = forced_player_features(&cli_toml, &cli.all());
    let player_has = closure(&player_toml, &player.all());
    let missing: Vec<&String> = forced.iter().filter(|f| !player_has.contains(*f)).collect();
    let split = (!missing.is_empty()).then(|| {
        let names: Vec<String> = missing.iter().map(|f| format!("`{f}`")).collect();
        format!(
            "flint-cli turns on flint-player's {}, which this player leaves out: one \
             cargo run would build it in",
            names.join(" and ")
        )
    });

    let tail = |run: &mut Vec<String>| {
        if args.release {
            run.push("--release".into());
        }
        if let Some(t) = &args.target {
            run.push("--target".into());
            run.push(t.clone());
        }
    };
    let qualified = |krate: &str, f: &Features| -> Vec<String> {
        f.all().iter().map(|f| format!("{krate}/{f}")).collect()
    };
    let words = |crates: &[(&str, Vec<String>)], features: Vec<String>| -> Vec<String> {
        let mut run = vec!["build".to_string()];
        for (krate, _) in crates {
            run.push("-p".into());
            run.push(krate.to_string());
        }
        for (_, bins) in crates {
            for bin in bins {
                run.push("--bin".into());
                run.push(bin.clone());
            }
        }
        run.push("--no-default-features".into());
        if !features.is_empty() {
            run.push("--features".into());
            run.push(features.join(","));
        }
        tail(&mut run);
        run
    };
    let engine_target = target_dir(&engine);
    let engine_out = out_dir(&engine_target, args);
    let bins_in = |dir: &Path, names: &[&str]| -> Vec<Bin> {
        names
            .iter()
            .map(|name| Bin {
                name: name.to_string(),
                path: dir.join(exe_name(name, args.target.as_deref())),
                kept: None,
            })
            .collect()
    };
    let one = |names: &[&str]| -> Vec<String> { names.iter().map(|n| n.to_string()).collect() };
    let mut runs = Vec::new();
    if let Some(launch) = &launch {
        if let Some(why) = &split {
            bail!("a game's launcher builds the player and flint in one run, and {why}");
        }
        // Each game's bins under its launcher's name, kept as the game's
        // own `flint-player` and `flint` (#2216)
        let kept = launch::kept_in(&engine_out, project);
        let args_target = args.target.as_deref();
        let mut args = vec!["build".to_string(), "-p".into(), launch.krate.clone()];
        let mut bins = Vec::new();
        for (linked, name) in launch::bins_of(&launch.krate) {
            args.push("--bin".into());
            args.push(linked.clone());
            let exe = |n: &str| exe_name(n, args_target);
            bins.push(Bin {
                name: name.into(),
                path: engine_out.join(exe(&linked)),
                kept: Some(kept.join(exe(name))),
            });
        }
        tail(&mut args);
        runs.push(Run {
            args,
            dir: engine.clone(),
            bins,
        });
    } else if split.is_some() {
        runs.push(Run {
            args: words(&[(PLAYER, one(&[PLAYER]))], qualified(PLAYER, &player)),
            dir: engine.clone(),
            bins: bins_in(&engine_out, &[PLAYER]),
        });
        runs.push(Run {
            args: words(&[(CLI, one(&[CLI_BIN]))], qualified(CLI, &cli)),
            dir: engine.clone(),
            bins: bins_in(&engine_out, &[CLI_BIN]),
        });
    } else {
        let mut features = qualified(PLAYER, &player);
        features.extend(qualified(CLI, &cli));
        runs.push(Run {
            args: words(
                &[(PLAYER, one(&[PLAYER])), (CLI, one(&[CLI_BIN]))],
                features,
            ),
            dir: engine.clone(),
            bins: bins_in(&engine_out, &[PLAYER, CLI_BIN]),
        });
    }

    // The game's own binaries, each from the same features (#1532)
    let launchers = [(PLAYER, &player_toml, &player), (CLI, &cli_toml, &cli)];
    let has_rust = |p: &&flint_core::package::Package| {
        p.tier == Tier::Game && (p.player.is_some() || p.cli.is_some())
    };
    let game_packages = GamePackages {
        written: sources.crates.clone(),
        listed: own.clone(),
        left_out: packages
            .packages
            .iter()
            .filter(has_rust)
            .filter(|p| !included.iter().any(|i| i.name == p.name))
            .collect(),
        engine_packages: engine.join(flint_core::package::PACKAGES_DIR),
    };
    let (games, game_target) = games(
        &project.root,
        &engine,
        &launchers,
        &package_features,
        &game_packages,
    )?;
    // A game's binary on flint-cli is one run, which turns the player's
    // option back on (#1531)
    if let Some((game, f)) = games.iter().find_map(|g| {
        let on_cli = g.launchers.iter().any(|(k, _)| *k == CLI);
        let back = forced.iter().find(|f| player.without.contains(f));
        on_cli.then_some(back).flatten().map(|f| (g, f))
    }) {
        bail!(
            "{}: it depends on flint-cli, which turns on flint-player's `{f}`, so its \
             own binary can't be built without it. Keep `{f}`, or build the game's \
             binary on flint-player alone",
            project::shown(&game.manifest)
        );
    }
    // What the game's dependency tree brings back, past its own lines
    // (#1600): asked only when the plan leaves something out
    let left = tree::LeftOut {
        launchers,
        feature_package: packages
            .packages
            .iter()
            .flat_map(|p| p.features.iter().map(|f| (f.clone(), p.name.clone())))
            .collect(),
        crates: left_out
            .iter()
            .filter_map(|name| packages.get(name))
            .flat_map(|p| {
                p.provides
                    .crates
                    .iter()
                    .map(|c| (c.clone(), p.name.clone()))
            })
            .collect(),
        engine: &engine,
    };
    if !games.is_empty() && left.any() {
        for game in &games {
            tree::check(&project.root, game, &left, args.target.as_deref())?;
        }
    }
    if let Some(target) = game_target {
        let game_out = out_dir(&target, args);
        for game in &games {
            let names: Vec<&str> = game.bins.iter().map(String::as_str).collect();
            runs.push(Run {
                args: words(&[(&game.package, game.bins.clone())], game.features.clone()),
                dir: project.root.clone(),
                bins: bins_in(&game_out, &names),
            });
        }
    }

    // What resolved, beside flint.toml (#2172): written when it moved, or
    // held by --locked
    let package_lock = settle_lock(
        project,
        &engine,
        &packages,
        &included,
        &sources,
        old_lock.as_ref(),
        args.locked,
    )?;

    Ok(Plan {
        project: project.root.clone(),
        package_lock,
        launch_dir: launch::dir_for(project, &engine),
        parked: launch::parked_in(&engine_target, project),
        kept: launch::kept_in(&engine_out, project),
        lock: engine_target.join(LOCK_FILE),
        sources,
        engine,
        engine_from,
        manifest: in_use.map(|u| u.manifest),
        included,
        left_out,
        launcher,
        player,
        cli,
        without,
        games,
        runs,
        split,
        launch,
    })
}

/// What a project's `[packages]` resolve to against the engine at
/// `engine`: the packages (the engine's, the game's own, then those a
/// source brought, fetched and written out for this engine, #2171), the
/// list's answer, what the sources did, and the lock that was there. The
/// desktop plan and the web's (#2197) both start here.
struct Resolved {
    packages: Packages,
    in_use: Option<InUse>,
    sources: sources::Sourced,
    old_lock: Option<flint_core::package::lock::Lock>,
}

fn resolve_packages(
    project: &Project,
    engine: &Path,
    args: &BuildArgs,
    retake: &[String],
) -> Result<Resolved> {
    // The engine's packages, then the game's own (#1562)
    let game_packages = project::game_packages_beside(&project.root.join("schemas"));
    let packages_dir = engine.join(flint_core::package::PACKAGES_DIR);
    let carried = Packages::read_with_game(&packages_dir, game_packages.as_deref());
    if carried.failed() {
        let lines: Vec<String> = carried.problems.iter().map(|d| d.one_line()).collect();
        bail!(
            "the engine's package manifests don't read:\n  {}",
            lines.join("\n  ")
        );
    }
    // Then what the list takes from a source, fetched and written out for
    // this engine (#2171): a game that names none reads as before
    let old_lock = match project.packages {
        Some(_) => lock::read(project, args.locked)?,
        None => None,
    };
    let steer = old_lock.clone().map(|mut l| {
        l.packages.retain(|name, _| !retake.contains(name));
        l
    });
    let sources = sources::resolve(
        project,
        engine,
        &carried,
        args.offline,
        steer.as_ref(),
        args.locked,
    )?;
    let packages = if sources.any() {
        Packages::read_for(&packages_dir, game_packages.as_deref(), Some(&project.root))
    } else {
        carried
    };
    if packages.failed() {
        let lines: Vec<String> = packages.problems.iter().map(|d| d.one_line()).collect();
        bail!(
            "the engine's package manifests don't read:\n  {}",
            lines.join("\n  ")
        );
    }
    let in_use = match &project.packages {
        Some(list) => Some(InUse::resolve(list, &packages).map_err(|problems| {
            let lines: Vec<String> = problems.iter().map(|d| d.one_line()).collect();
            anyhow::anyhow!("[packages] doesn't resolve:\n  {}", lines.join("\n  "))
        })?),
        None => None,
    };
    Ok(Resolved {
        packages,
        in_use,
        sources,
        old_lock,
    })
}

/// Write `flint.lock` for what resolved (#2172), or hold it under
/// `--locked`: none for a game with no `[packages]` table.
#[allow(clippy::too_many_arguments)]
fn settle_lock(
    project: &Project,
    engine: &Path,
    packages: &Packages,
    included: &[Included],
    sources: &sources::Sourced,
    old_lock: Option<&flint_core::package::lock::Lock>,
    locked: bool,
) -> Result<Option<lock::Settled>> {
    let Some(list) = &project.packages else {
        return Ok(None);
    };
    let api = packages
        .packages
        .iter()
        .find(|p| p.tier == Tier::Kernel)
        .and_then(|p| p.api.clone())
        .unwrap_or_default();
    let entry = lock::engine_entry(project, engine, &api, old_lock);
    let on = |name: &str| included.iter().any(|i| i.name == name);
    let now = lock::lock_of(list, packages, on, &sources.fetched, entry);
    Ok(Some(lock::settle(project, &now, old_lock, locked)?))
}

/// `target` with `--target`'s triple and the profile's folder.
fn out_dir(target: &Path, args: &BuildArgs) -> PathBuf {
    let mut dir = target.to_path_buf();
    if let Some(t) = &args.target {
        dir.push(t);
    }
    dir.push(if args.release { "release" } else { "debug" });
    dir
}

/// A binary's file name for `target` (this machine's without one).
fn exe_name(bin: &str, target: Option<&str>) -> String {
    let windows = match target {
        Some(t) => t.contains("windows"),
        None => cfg!(windows),
    };
    format!("{bin}{}", if windows { ".exe" } else { "" })
}

// ── A game's own binary (#1532) ──────────────────────────────────────

/// The launcher crates a game's binary may depend on, each with its
/// Cargo.toml and the plan's features for it.
type Launchers<'a> = [(&'static str, &'a toml::Table, &'a Features); 2];

/// The game's own binary crates at `root`, planned, and the target folder
/// cargo writes them into. None at a root with no Cargo.toml, or one that is
/// the engine's own workspace. Refused when a crate's launcher dependency
/// would bring a left-out package back in.
fn games(
    root: &Path,
    engine: &Path,
    launchers: &Launchers,
    package_features: &BTreeSet<String>,
    game_packages: &GamePackages,
) -> Result<(Vec<Game>, Option<PathBuf>)> {
    let root = normal(root);
    if !root.join("Cargo.toml").is_file() || root == *engine || is_engine_workspace(&root) {
        return Ok((Vec::new(), None));
    }
    let meta = match metadata(&root) {
        Ok(meta) => meta,
        // A line on a sourced package's folder an older version was
        // written to, gone now (#2198): the line to write, not cargo's words
        Err(e) => match copies::stale(&root, &game_packages.listed, &game_packages.written) {
            Some(said) => bail!("{said}"),
            None => return Err(e),
        },
    };
    let members: BTreeSet<&str> = strs(&meta["workspace_members"]).collect();
    let mut games = Vec::new();
    for package in arr(&meta["packages"]) {
        let manifest = normal(Path::new(package["manifest_path"].as_str().unwrap_or("")));
        // The game's crates, not the engine's (a subtree a workspace counts
        // in); a game inside the engine's folder (a scratch game under its
        // `target/`) owns what is under its own root
        let ours = manifest.starts_with(&root)
            && (root.starts_with(engine) || !manifest.starts_with(engine));
        if ours
            && package["id"]
                .as_str()
                .is_some_and(|id| members.contains(id))
        {
            games.extend(game_of(
                package,
                manifest,
                launchers,
                package_features,
                game_packages,
            )?);
        }
    }
    let target = meta["target_directory"].as_str().map(PathBuf::from);
    Ok((games, target.or_else(|| Some(root.join("target")))))
}

/// `cargo metadata --no-deps` of the workspace at `root`.
fn metadata(root: &Path) -> Result<Value> {
    let out = Command::new(cargo())
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .current_dir(root)
        .output()
        .with_context(|| format!("running cargo metadata in {}", project::shown(root)))?;
    if !out.status.success() {
        bail!(
            "{}'s Cargo.toml doesn't read, so its own binary can't be planned \
             (cargo metadata says: {})",
            project::shown(root),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    serde_json::from_slice(&out.stdout).context("reading cargo metadata's answer")
}

/// One workspace package, as a game binary to build: `None` when it is no
/// binary or depends on no launcher. A library of the game's is judged in
/// the tree of each binary that links it (`build_tree.rs`, #1600), with the
/// path there and what comes back, and one no binary links isn't built.
fn game_of(
    package: &Value,
    manifest: PathBuf,
    launchers: &Launchers,
    package_features: &BTreeSet<String>,
    game_packages: &GamePackages,
) -> Result<Option<Game>> {
    let bins: Vec<String> = arr(&package["targets"])
        .filter(|t| strs(&t["kind"]).any(|k| k == "bin"))
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();
    if bins.is_empty() {
        return Ok(None);
    }
    let shown = project::shown(&manifest);
    let mut found = Vec::new();
    let mut features = Vec::new();
    // Each launcher by the name the game gives it, with what it would build
    // in that the list leaves out
    let mut off_by_name = Vec::new();
    for (krate, toml, plan) in launchers {
        let Some(dep) =
            arr(&package["dependencies"]).find(|d| d["kind"].is_null() && d["name"] == *krate)
        else {
            continue;
        };
        let named = dep["rename"].as_str().unwrap_or(krate).to_string();
        let off = |f: &str| -> Option<String> {
            closure(toml, &[f.to_string()]).into_iter().find(|p| {
                package_features.contains(p) && has_feature(toml, p) && !plan.packages.contains(p)
            })
        };
        // A build option `flint build` leaves out that `f` turns back on (#1531)
        let dropped = |f: &str| -> Option<String> {
            let on = closure(toml, &[f.to_string()]);
            plan.without.iter().find(|o| on.contains(*o)).cloned()
        };
        if dep["uses_default_features"].as_bool().unwrap_or(true) {
            bail!(
                "{shown}: its `{krate}` dependency takes the crate's default features, \
                 which build in every package whatever flint.toml lists. Add \
                 `default-features = false` to it (on the `[workspace.dependencies]` \
                 entry when it says `workspace = true`): `flint build` turns on the \
                 packages flint.toml lists"
            );
        }
        if let Some((pin, p)) = strs(&dep["features"]).find_map(|f| Some((f, off(f)?))) {
            bail!(
                "{shown}: its `{krate}` dependency pins `features = [\"{pin}\"]`, which \
                 builds in `{p}`, a package flint.toml leaves out. Take `{pin}` out of \
                 that list: `flint build` turns on each listed package itself"
            );
        }
        if let Some((pin, o)) = strs(&dep["features"]).find_map(|f| Some((f, dropped(f)?))) {
            bail!(
                "{shown}: its `{krate}` dependency pins `features = [\"{pin}\"]`, which \
                 turns on `{o}`, a build option this build leaves out. Take `{pin}` out \
                 of that list: `flint build` turns on the options it keeps itself"
            );
        }
        features.extend(plan.all().iter().map(|f| format!("{named}/{f}")));
        off_by_name.push((named.clone(), off, dropped));
        found.push((*krate, named));
    }
    if found.is_empty() {
        return Ok(None);
    }
    // The game's own default features, refused like a pin when one turns
    // on a left-out package (`trees = ["flint-player/living"]`)
    let own = &package["features"];
    for f in strs(&own["default"]) {
        let mut queue = vec![f];
        let mut seen = BTreeSet::new();
        while let Some(g) = queue.pop() {
            if !seen.insert(g) {
                continue;
            }
            let Some((dep, feat)) = g.split_once('/') else {
                queue.extend(strs(&own[g]));
                continue;
            };
            let dep = dep.trim_end_matches('?');
            let launcher = off_by_name.iter().find(|(n, _, _)| n == dep);
            if let Some(o) = launcher.and_then(|(_, _, dropped)| dropped(feat)) {
                bail!(
                    "{shown}: its default feature `{f}` turns on `{g}`, which turns on \
                     `{o}`, a build option this build leaves out. Take `{f}` out of \
                     `default`, or keep `{o}`"
                );
            }
            if let Some(p) = launcher.and_then(|(_, off, _)| off(feat)) {
                bail!(
                    "{shown}: its default feature `{f}` turns on `{g}`, which builds in \
                     `{p}`, a package flint.toml leaves out. Take `{f}` out of \
                     `default`, or list `{p}` in flint.toml"
                );
            }
        }
        features.push(f.to_string());
    }
    let on: Vec<&str> = found.iter().map(|(k, _)| *k).collect();
    let packages = own_packages(package, &manifest, &on, game_packages, &mut features)?;
    Ok(Some(Game {
        package: package["name"].as_str().unwrap_or_default().to_string(),
        manifest,
        bins,
        launchers: found,
        features,
        packages,
    }))
}

/// The game's own packages a game's binary builds in (#1607), each listed
/// one's part turned on through its dependency: `<dep>/player` on a binary
/// that depends on flint-player, `<dep>/cli` on flint-cli. Cargo can't add
/// a crate to a run, and the binary's `main` hands the parts to
/// `flint_player::packages::launch_with` itself, so the crate's dependency
/// on each is the game's to write: refused naming both lines when it's
/// missing, and when it names a package the list leaves out.
fn own_packages(
    package: &Value,
    manifest: &Path,
    on: &[&str],
    game_packages: &GamePackages,
    features: &mut Vec<String>,
) -> Result<Vec<String>> {
    let shown = project::shown(manifest);
    let deps: Vec<&Value> = arr(&package["dependencies"])
        .filter(|d| d["kind"].is_null())
        .collect();
    let dep_on = |krate: &str| deps.iter().find(|d| d["name"] == krate).copied();
    let named = |d: &Value| {
        d["rename"]
            .as_str()
            .or(d["name"].as_str())
            .unwrap_or("")
            .to_string()
    };
    for p in &game_packages.left_out {
        if let Some(d) = p.player.iter().chain(&p.cli).find_map(|c| dep_on(c)) {
            bail!(
                "{shown}: it depends on `{}`, the crate of the game's own `{}` package, which \
                 flint.toml leaves out. List `{} = \"*\"` under [packages], or take the \
                 dependency out (and its part out of `main`'s `launch_with`)",
                named(d),
                p.name,
                p.name
            );
        }
    }
    let mut built = Vec::new();
    for p in &game_packages.listed {
        let parts = [("player", PLAYER, &p.player), ("cli", CLI, &p.cli)];
        let mut wanted = parts
            .iter()
            .filter(|(_, launcher, krate)| krate.is_some() && on.contains(launcher))
            .peekable();
        if wanted.peek().is_none() {
            continue;
        }
        for (part, _, krate) in wanted {
            let krate = krate.as_deref().expect("filtered on");
            let Some(d) = dep_on(krate) else {
                let path = copies::spelled(
                    &copies::linked_dir(p, krate, &game_packages.written),
                    manifest,
                );
                let call = match *part {
                    "player" => format!(
                        "call `flint_player::packages::launch_with(&[&{}::player::PACKAGE])` \
                         first in `main`",
                        krate.replace('-', "_")
                    ),
                    _ => format!(
                        "hand `{}::cli::extensions()` to `flint_cli::run_with`",
                        krate.replace('-', "_")
                    ),
                };
                bail!(
                    "{shown}: the build takes {}, and this crate doesn't depend on \
                     `{krate}`, its {part} part, so its binary would run without it. Add \
                     `{krate} = {{ path = \"{path}\", features = [\"{part}\"] }}` under \
                     [dependencies], and {call}",
                    copies::taken_at(p, krate, &game_packages.written)
                );
            };
            // The copy the launcher links, not the engine's or another
            // (#2198), the written-out one for a game package on a replaced
            // crate (#2199)
            copies::check(
                manifest,
                d,
                p,
                krate,
                &game_packages.engine_packages,
                &game_packages.written,
            )?;
            let declares = cargo_toml(&p.dir().join("crates").join(krate))
                .map(|toml| has_feature(&toml, part))
                .unwrap_or(false);
            if declares {
                features.push(format!("{}/{part}", named(d)));
            }
        }
        built.push(p.name.clone());
    }
    Ok(built)
}

/// A JSON array's items (none for anything else).
fn arr(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

/// A JSON array's strings.
fn strs(v: &Value) -> impl Iterator<Item = &str> {
    arr(v).filter_map(Value::as_str)
}

/// The packages in the build, each with why, and the names left out.
fn included(
    in_use: Option<&InUse>,
    list: Option<&flint_core::package::PackageList>,
    packages: &Packages,
) -> (Vec<Included>, Vec<String>) {
    let mut included = Vec::new();
    let mut left_out = Vec::new();
    for p in &packages.packages {
        let on = in_use.is_none_or(|u| u.is_on(&p.name));
        if !on {
            left_out.push(p.name.clone());
            continue;
        }
        let listed = list.and_then(|l| l.get(&p.name)).is_some();
        let why = if in_use.is_none() {
            "no [packages]: every package".to_string()
        } else if p.tier == Tier::Kernel {
            "the kernel".to_string()
        } else if listed {
            "listed".to_string()
        } else if p.tier == Tier::Standard {
            "standard".to_string()
        } else {
            let by: Vec<&str> = packages
                .packages
                .iter()
                .filter(|q| {
                    q.requires.contains_key(&p.name) && in_use.is_some_and(|u| u.is_on(&q.name))
                })
                .map(|q| q.name.as_str())
                .collect();
            format!("required by {}", by.join(", "))
        };
        let why = match &p.source {
            Some(from) => format!("{why}, from {from}"),
            None => why,
        };
        included.push(Included {
            name: p.name.clone(),
            tier: p.tier,
            why,
            source: p.source.clone(),
        });
    }
    (included, left_out)
}

/// A crate's Cargo.toml, parsed.
fn cargo_toml(dir: &Path) -> Result<toml::Table> {
    let file = dir.join("Cargo.toml");
    let text = std::fs::read_to_string(&file)
        .with_context(|| format!("reading {}", project::shown(&file)))?;
    text.parse::<toml::Table>()
        .with_context(|| format!("parsing {}", project::shown(&file)))
}

fn features_of(toml: &toml::Table) -> BTreeMap<String, Vec<String>> {
    toml.get("features")
        .and_then(|f| f.as_table())
        .map(|t| {
            t.iter()
                .map(|(k, v)| {
                    let list = v
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    (k.clone(), list)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn has_feature(toml: &toml::Table, feature: &str) -> bool {
    feature != "default" && features_of(toml).contains_key(feature)
}

/// A crate's build options: its default features that are no package's
/// and turn on more than packages (flint-cli's `packages`, which is all
/// five, is not one).
fn build_options(toml: &toml::Table, package_features: &BTreeSet<String>) -> Vec<String> {
    let table = features_of(toml);
    let Some(default) = table.get("default") else {
        return Vec::new();
    };
    default
        .iter()
        .filter(|f| !package_features.contains(*f))
        .filter(|f| {
            let own = table.get(*f).cloned().unwrap_or_default();
            own.is_empty() || !own.iter().all(|g| package_features.contains(g))
        })
        .cloned()
        .collect()
}

/// The build options to leave out (#1531): flint.toml's `[build] without`,
/// then `--without`'s, each once, with who named it.
fn without(project: &Project, args: &BuildArgs) -> Vec<Without> {
    let mut out: Vec<Without> = project
        .build_without
        .iter()
        .map(|name| Without {
            name: name.clone(),
            by: "flint.toml",
        })
        .collect();
    for name in args
        .without
        .iter()
        .map(|n| n.trim())
        .filter(|n| !n.is_empty())
    {
        match out.iter_mut().find(|w| w.name == name) {
            Some(w) if w.by == "flint.toml" => w.by = "flint.toml and --without",
            Some(_) => {}
            None => out.push(Without {
                name: name.to_string(),
                by: "--without",
            }),
        }
    }
    out
}

/// Take each of `without` out of the crates' build options, into their
/// `without`. A name that is no crate's option is refused naming the options
/// there are, and a package's name says how a package is left out.
fn leave_out_options(
    without: &[Without],
    player: &mut Features,
    cli: &mut Features,
    packages: &Packages,
) -> Result<()> {
    let mut options: Vec<&str> = Vec::new();
    for o in player.options.iter().chain(&cli.options) {
        if !options.contains(&o.as_str()) {
            options.push(o);
        }
    }
    let where_named = |w: &Without| match w.by {
        "--without" => format!("--without {}", w.name),
        _ => format!("[build] without's `{}` in flint.toml", w.name),
    };
    for w in without {
        if options.contains(&w.name.as_str()) {
            continue;
        }
        let named = where_named(w);
        let listed = format!("the build options are {}", options.join(", "));
        if let Some(p) = packages.get(&w.name) {
            // The options its devices are, by its manifest's `[rust.devices]`
            // (the audio package's sound card is `sound`, #1707)
            let devices: Vec<String> = options
                .iter()
                .filter(|o| p.devices.contains_key(**o))
                .map(|o| format!("`{o}`"))
                .collect();
            let devices = match devices.len() {
                0 => String::new(),
                1 => format!(" (its device alone is the {} option)", devices[0]),
                _ => format!(
                    " (its devices alone are the {} options)",
                    devices.join(" and ")
                ),
            };
            bail!(
                "{named}: `{}` is a package, not a build option: leave it out with \
                 `{} = false` under [packages] in flint.toml{devices}; {listed}",
                w.name,
                w.name
            );
        }
        let hint = flint_core::diagnostic::did_you_mean(&w.name, options.iter().copied())
            .map(|d| format!(" ({d})"))
            .unwrap_or_default();
        bail!(
            "{named}: no build option of flint-player or flint-cli is called that{hint}; {listed}"
        );
    }
    for f in [player, cli] {
        let (out, kept): (Vec<String>, Vec<String>) = std::mem::take(&mut f.options)
            .into_iter()
            .partition(|o| without.iter().any(|w| &w.name == o));
        f.options = kept;
        f.without = out;
    }
    Ok(())
}

/// `features` and every crate feature they turn on, by the crate's own
/// table (`living` brings `procgen`).
fn closure(toml: &toml::Table, features: &[String]) -> BTreeSet<String> {
    let table = features_of(toml);
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut queue: Vec<String> = features.to_vec();
    while let Some(f) = queue.pop() {
        if !seen.insert(f.clone()) {
            continue;
        }
        for g in table.get(&f).into_iter().flatten() {
            if !g.contains('/') && !g.starts_with("dep:") {
                queue.push(g.clone());
            }
        }
    }
    seen
}

/// The flint-player features flint-cli turns on with `cli_features`: its
/// dependency's own `features`, and each `flint-player/<f>` its chosen
/// features name.
fn forced_player_features(cli: &toml::Table, cli_features: &[String]) -> BTreeSet<String> {
    let mut forced = BTreeSet::new();
    if let Some(dep) = cli
        .get("dependencies")
        .and_then(|d| d.get(PLAYER))
        .and_then(|d| d.get("features"))
        .and_then(|f| f.as_array())
    {
        forced.extend(dep.iter().filter_map(|f| f.as_str().map(str::to_string)));
    }
    let table = features_of(cli);
    for f in closure(cli, cli_features) {
        for g in table.get(&f).into_iter().flatten() {
            let g = g
                .strip_prefix("flint-player/")
                .or_else(|| g.strip_prefix("flint-player?/"));
            if let Some(g) = g {
                forced.insert(g.to_string());
            }
        }
    }
    forced
}

/// Where cargo writes the engine's builds: `cargo metadata`'s answer (so
/// `CARGO_TARGET_DIR` and a `.cargo/config.toml` count), else `target/`.
fn target_dir(dir: &Path) -> PathBuf {
    metadata(dir)
        .ok()
        .and_then(|v| v["target_directory"].as_str().map(PathBuf::from))
        .unwrap_or_else(|| dir.join("target"))
}

/// The cargo to run: the one running this flint (`cargo run` sets
/// `CARGO`), else the one on the path.
fn cargo() -> std::ffi::OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into())
}

impl Plan {
    /// Where `bin` lands.
    #[cfg(test)]
    fn binary(&self, bin: &str) -> PathBuf {
        self.bins()
            .into_iter()
            .find(|b| b.name == bin)
            .map(|b| b.shown().to_path_buf())
            .expect("a binary the plan writes")
    }

    fn bins(&self) -> Vec<&Bin> {
        self.runs.iter().flat_map(|r| &r.bins).collect()
    }
}

// ── Building ─────────────────────────────────────────────────────────

/// Run the plan's cargo runs in order, setting aside each binary about to
/// be replaced. The set-aside copies that are still there after, deleted
/// where they can be.
fn build(plan: &Plan) -> Result<Vec<PathBuf>> {
    // One build at a time in an engine checkout (ADR 0145 section 9)
    let _held = hold(&plan.lock)?;
    let Some(launch) = &plan.launch else {
        launch::remove_stale(&plan.launch_dir)?;
        launch::remove_stale(&plan.parked)?;
        launch::forget_kept(&plan.kept);
        return build_runs(plan);
    };
    // Another game's launcher left in the workspace with one of this
    // game's packages at its version, from another folder: Flint's words,
    // not cargo's (ADR 0145 section 9, #2174). Asked under the lock, so a
    // build running beside this one has parked its launcher first
    launch::refuse_clashes(launch, &plan.engine)?;
    // Back from the last build, with its files' times, so cargo finds the
    // launcher as it compiled it and relinks nothing when nothing changed
    launch::unpark(&plan.parked, &launch.dir)?;
    launch::write(launch)?;
    // The launcher joins the engine's lock while cargo runs; the lock goes
    // back as it was, so a game's subtree stays clean (ADR 0137 decision 6)
    let lock = plan.engine.join("Cargo.lock");
    let before = std::fs::read(&lock).ok();
    // Asked before the lock goes back and the launcher leaves, so cargo
    // sees what the build saw (#2384)
    let built = build_runs(plan).map_err(|e| launch::explain_failure(e, &plan.engine));
    if let Some(before) = before {
        if std::fs::read(&lock).ok().as_ref() != Some(&before) {
            std::fs::write(&lock, before)
                .with_context(|| format!("putting {} back", project::shown(&lock)))?;
        }
    }
    // And out of the workspace again (#1608): a member left there would join
    // the lock of every cargo command in the engine, and a dev checkout's
    // `git status` and arch-analyzer would see it
    let parked = launch::park(&launch.dir, &plan.parked);
    let built = built?;
    parked?;
    // The game's own pair, beside no other game's (#2216)
    let kept: Vec<(PathBuf, PathBuf)> = plan
        .bins()
        .iter()
        .filter_map(|b| Some((b.path.clone(), b.kept.clone()?)))
        .collect();
    launch::keep(&kept)?;
    Ok(built)
}

/// Take the engine's build lock, waiting (and saying so) while another
/// `flint build` holds it. Let go when the file drops.
fn hold(lock: &Path) -> Result<std::fs::File> {
    if let Some(dir) = lock.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("making {}", project::shown(dir)))?;
    }
    let file = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock)
        .with_context(|| format!("opening {}", project::shown(lock)))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            crate::output::progress!(
                "waiting for another flint build in this engine to finish ({})",
                project::shown(lock)
            );
            file.lock()
                .with_context(|| format!("locking {}", project::shown(lock)))?;
        }
        Err(std::fs::TryLockError::Error(e)) => {
            return Err(e).with_context(|| format!("locking {}", project::shown(lock)));
        }
    }
    Ok(file)
}

fn build_runs(plan: &Plan) -> Result<Vec<PathBuf>> {
    let mut kept = Vec::new();
    for run in &plan.runs {
        let aside: Vec<(PathBuf, PathBuf)> = if cfg!(windows) {
            run.bins
                .iter()
                .map(|bin| bin.path.clone())
                .filter(|path| path.is_file())
                .map(|path| set_aside(&path).map(|old| (path, old)))
                .collect::<Result<_>>()?
        } else {
            Vec::new()
        };
        let mut cmd = Command::new(cargo());
        cmd.args(&run.args).current_dir(&run.dir);
        if output::json() {
            // stdout is the document's (#710)
            cmd.stdout(Stdio::from(std::io::stderr()));
        }
        let status = cmd
            .status()
            .with_context(|| format!("running {}", command_line(&run.args)));
        let ok = matches!(&status, Ok(s) if s.success());
        for (path, old) in aside {
            if !ok && !path.exists() {
                // Nothing written in its place: the old binary goes back
                let _ = std::fs::rename(&old, &path);
            } else if std::fs::remove_file(&old).is_err() {
                // Still running: its next start deletes it
                kept.push(old);
            }
        }
        let status = status?;
        if !status.success() {
            bail!("{} failed ({status})", command_line(&run.args));
        }
    }
    Ok(kept)
}

/// Rename `binary` aside (ADR 0136 decision 10), to `<name>.old.exe`, or
/// `<name>.old.<n>.exe` while an earlier copy still runs.
fn set_aside(binary: &Path) -> Result<PathBuf> {
    let first = flint_player::packages::set_aside_name(binary);
    let mut candidates = vec![first.clone()];
    let stem = first.file_stem().map(|s| s.to_string_lossy().into_owned());
    let ext = first.extension().map(|e| e.to_string_lossy().into_owned());
    for n in 2..100 {
        let name = match (&stem, &ext) {
            (Some(stem), Some(ext)) => format!("{stem}.{n}.{ext}"),
            (Some(stem), None) => format!("{stem}.{n}"),
            _ => break,
        };
        candidates.push(first.with_file_name(name));
    }
    for to in candidates {
        if to.exists() && std::fs::remove_file(&to).is_err() {
            continue;
        }
        std::fs::rename(binary, &to).with_context(|| {
            format!(
                "setting {} aside as {} before building over it",
                project::shown(binary),
                project::shown(&to)
            )
        })?;
        return Ok(to);
    }
    bail!(
        "{}: every set-aside name beside it is held by a running copy",
        project::shown(binary)
    )
}

// ── What it says ─────────────────────────────────────────────────────

/// `args` after `cargo`, as one would type it.
fn command_line(args: &[String]) -> String {
    let mut line = String::from("cargo");
    for a in args {
        line.push(' ');
        if a.contains(' ') {
            line.push_str(&format!("\"{a}\""));
        } else {
            line.push_str(a);
        }
    }
    line
}

fn features_line(f: &Features) -> String {
    let mut line = if f.packages.is_empty() {
        "no package features".to_string()
    } else {
        f.packages.join(", ")
    };
    if !f.options.is_empty() {
        line.push_str(&format!(" + {}", f.options.join(", ")));
    }
    if !f.without.is_empty() {
        line.push_str(&format!(" (without {})", f.without.join(", ")));
    }
    line
}

fn plan_text(plan: &Plan) -> String {
    let mut out = String::new();
    out.push_str(&format!("project   {}\n", project::shown(&plan.project)));
    out.push_str(&format!(
        "engine    {} ({})\n",
        project::shown(&plan.engine),
        plan.engine_from
    ));
    let inc: Vec<String> = plan
        .included
        .iter()
        .map(|i| format!("{} ({})", i.name, i.why))
        .collect();
    out.push_str(&format!("packages  {}\n", inc.join(", ")));
    for line in &plan.sources.lines {
        out.push_str(&format!("source    {line}\n"));
    }
    if !plan.left_out.is_empty() {
        out.push_str(&format!("left out  {}\n", plan.left_out.join(", ")));
    }
    if let Some(l) = &plan.package_lock {
        if l.written {
            out.push_str(&format!("lock      {} written\n", project::shown(&l.file)));
            for change in &l.changes {
                out.push_str(&format!("          {change}\n"));
            }
        } else {
            out.push_str(&format!(
                "lock      {} holds what this build takes\n",
                project::shown(&l.file)
            ));
        }
    }
    match &plan.launch {
        Some(launch) => {
            out.push_str(&format!(
                "launcher  {} ({}, written by this build): {PLAYER} and {CLI_BIN} with {}\n",
                launch.krate,
                project::shown(&launch.dir),
                plan.launcher.join(", ")
            ));
            for c in &launch.crates {
                out.push_str(&format!(
                    "          {} ({}'s): {}\n",
                    c.name,
                    c.package,
                    c.features.join(", ")
                ));
            }
        }
        None => out.push_str(&format!(
            "launcher  {PLAYER}, its stock list from these features: {}\n",
            plan.launcher.join(", ")
        )),
    }
    if !plan.without.is_empty() {
        let named: Vec<String> = plan
            .without
            .iter()
            .map(|w| format!("{} ({})", w.name, w.by))
            .collect();
        out.push_str(&format!("without   {}\n", named.join(", ")));
    }
    out.push_str(&format!("player    {}\n", features_line(&plan.player)));
    out.push_str(&format!("flint     {}\n", features_line(&plan.cli)));
    for game in &plan.games {
        let on: Vec<&str> = game.launchers.iter().map(|(k, _)| *k).collect();
        out.push_str(&format!(
            "game      {} ({}): {} on {}'s features",
            game.bins.join(", "),
            project::shown(&game.manifest),
            if game.bins.len() == 1 {
                "its own binary,"
            } else {
                "its own binaries,"
            },
            on.join(" and ")
        ));
        if !game.packages.is_empty() {
            out.push_str(&format!(", with {}", game.packages.join(", ")));
        }
        out.push('\n');
    }
    if let Some(why) = &plan.split {
        out.push_str(&format!("\nTwo runs: {why}.\n"));
    }
    out.push('\n');
    for run in &plan.runs {
        out.push_str(&format!(
            "{}\n  in {}\n",
            command_line(&run.args),
            project::shown(&run.dir)
        ));
    }
    out
}

fn binaries_text(plan: &Plan) -> String {
    let width = plan.bins().iter().map(|b| b.name.len()).max().unwrap_or(0);
    plan.bins()
        .iter()
        .map(|b| format!("  {:width$}  {}\n", b.name, project::shown(b.shown())))
        .collect()
}

fn outcome_text(plan: &Plan, outcome: &Outcome) -> String {
    match outcome {
        Outcome::DryRun => format!(
            "{}\nWould write (--dry-run built nothing):\n{}",
            plan_text(plan),
            binaries_text(plan)
        ),
        Outcome::Built { seconds, set_aside } => {
            let mut out = format!("Built in {seconds:.1} s:\n{}", binaries_text(plan));
            for old in set_aside {
                out.push_str(&format!(
                    "  (set aside {}: it was running, and goes at its next start)\n",
                    project::shown(old)
                ));
            }
            out
        }
        Outcome::Failed(why) => format!("Build failed: {why}\n"),
    }
}

fn answer(plan: &Plan, outcome: &Outcome) -> Answer {
    let binaries: serde_json::Map<String, Value> = plan
        .bins()
        .iter()
        .map(|b| (b.name.clone(), json!(project::shown(b.shown()))))
        .collect();
    let argv = |r: &Run| {
        let mut words = vec!["cargo".to_string()];
        words.extend(r.args.iter().cloned());
        words
    };
    let mut doc = json!({
        "project": project::shown(&plan.project),
        "engine": project::shown(&plan.engine),
        "engine_from": plan.engine_from,
        "manifest": plan.manifest.as_deref().map(project::shown),
        "packages": plan.included.iter().map(|i| json!({
            "name": i.name,
            "tier": i.tier.as_str(),
            "why": i.why,
            "source": i.source,
        })).collect::<Vec<_>>(),
        "sources": plan.sources.fetched.packages.iter().map(|f| json!({
            "name": f.name,
            "version": f.version,
            "source": f.source,
            "tag": f.tag,
            "commit": f.commit,
            "cargo_version": f.cargo_version,
            "folder": project::shown(&plan.project.join(flint_core::package::source::FETCHED_DIR).join(&f.folder)),
        })).collect::<Vec<_>>(),
        "source_lines": plan.sources.lines,
        "lock": plan.package_lock.as_ref().map(|l| json!({
            "file": project::shown(&l.file),
            "written": l.written,
            "changes": l.changes,
        })),
        "left_out": plan.left_out,
        "launcher": match &plan.launch {
            Some(launch) => json!({
                "binary": PLAYER,
                "crate": launch.krate,
                "dir": project::shown(&launch.dir),
                "generated": true,
                "game_packages": launch.packages,
                "crates": launch.crates.iter().map(|c| json!({
                    "name": c.name,
                    "package": c.package,
                    "features": c.features,
                    "path": project::shown(&c.path),
                })).collect::<Vec<_>>(),
                "packages": plan.launcher,
            }),
            None => json!({
                "binary": PLAYER,
                "crate": format!("crates/{PLAYER}"),
                "packages": plan.launcher,
            }),
        },
        "features": {
            PLAYER: {
                "packages": plan.player.packages,
                "options": plan.player.options,
                "without": plan.player.without,
            },
            CLI: {
                "packages": plan.cli.packages,
                "options": plan.cli.options,
                "without": plan.cli.without,
            },
        },
        "without": plan.without.iter().map(|w| json!({
            "name": w.name,
            "by": w.by,
        })).collect::<Vec<_>>(),
        "games": plan.games.iter().map(|g| json!({
            "package": g.package,
            "manifest": project::shown(&g.manifest),
            "bins": g.bins,
            "launchers": g.launchers.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
            "features": g.features,
            "game_packages": g.packages,
        })).collect::<Vec<_>>(),
        "split": plan.split,
        "commands": plan.runs.iter().map(|r| command_line(&r.args)).collect::<Vec<_>>(),
        "argv": plan.runs.iter().map(argv).collect::<Vec<_>>(),
        "runs": plan.runs.iter().map(|r| json!({
            "command": command_line(&r.args),
            "argv": argv(r),
            "dir": project::shown(&r.dir),
            "binaries": r.bins.iter().map(|b| b.name.clone()).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "dir": project::shown(&plan.engine),
        "binaries": binaries,
        "dry_run": matches!(outcome, Outcome::DryRun),
    });
    match outcome {
        Outcome::DryRun => {}
        Outcome::Built { seconds, set_aside } => {
            doc["built"] = json!(true);
            doc["seconds"] = json!(seconds);
            doc["set_aside"] = json!(set_aside
                .iter()
                .map(|p| project::shown(p))
                .collect::<Vec<_>>());
        }
        Outcome::Failed(why) => {
            doc["built"] = json!(false);
            doc["error"] = json!(why);
        }
    }
    Answer::new(outcome_text(plan, outcome), doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> PathBuf {
        built_from()
    }

    /// A game package's `engine` range: the caret on the `api` of the
    /// kernel on disk, as `flint init --package` writes it. Read, never
    /// written as `^0.1`, so a kernel release moves it (#2151).
    fn engine_range() -> String {
        let kernel = flint_core::package::read(&engine().join("packages/engine/package.toml"))
            .expect("the kernel's manifest");
        flint_core::package::caret(&kernel.api.expect("the kernel's api"))
    }

    fn args() -> BuildArgs {
        BuildArgs {
            release: false,
            target: None,
            dry_run: true,
            engine_path: None,
            without: Vec::new(),
            web: false,
            offline: false,
            locked: false,
        }
    }

    /// A project folder with `flint.toml` holding `packages`, or none.
    fn project_with(name: &str, packages: Option<&str>) -> Project {
        let dir = std::env::temp_dir()
            .join(format!("flint-build-{}", std::process::id()))
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut text = "[project]\nid = \"t\"\n".to_string();
        if let Some(p) = packages {
            text.push_str(&format!("\n[packages]\n{p}\n"));
        }
        std::fs::write(dir.join("flint.toml"), text).unwrap();
        Project::at(&dir).unwrap()
    }

    fn plan_for(packages: Option<&str>, name: &str) -> Plan {
        plan(&project_with(name, packages), engine(), "test", &args()).unwrap()
    }

    #[test]
    fn a_project_listing_only_procgen_builds_none_of_the_feature_packages() {
        let plan = plan_for(Some("procgen = \"*\""), "procgen");
        assert_eq!(plan.runs.len(), 1, "{plan:#?}");
        let line = command_line(&plan.runs[0].args);
        assert!(
            line.starts_with("cargo build -p flint-player -p flint-cli"),
            "{line}"
        );
        assert!(line.contains("--no-default-features"), "{line}");
        for left in ["living", "music", "/ai"] {
            assert!(!line.contains(left), "{left} in {line}");
        }
        assert!(line.contains("flint-player/procgen"), "{line}");
        assert!(line.contains("flint-player/debug-hud"), "{line}");
        assert!(line.contains("flint-cli/procgen"), "{line}");
        // The build options are kept, the `packages` bundle is not one
        assert_eq!(plan.player.options, ["sound", "gamepad", "frame-history"]);
        assert_eq!(plan.cli.options, ["sound", "gamepad", "dialogs"]);
        assert_eq!(
            plan.left_out,
            ["ai", "cave", "flight", "living", "music", "rig-2d", "trail", "vehicle"]
        );
    }

    /// A scratch game (#1532): `flint.toml` listing `packages`, and a crate
    /// of its own at the root whose flint-player dependency adds `dep`
    /// after its path, with `extra` lines after the dependencies.
    fn game_with(name: &str, packages: &str, dep: &str, extra: &str) -> Project {
        game_in(name, packages, dep, extra, "")
    }

    /// `game_with`, with `members` (`["game-ui"]`) in its `[workspace]`.
    /// The engine's `[patch.crates-io]` lines and its Cargo.lock come along,
    /// as a game's own workspace needs them (#982), so the tree resolves
    /// offline (#1600).
    fn game_in(name: &str, packages: &str, dep: &str, extra: &str, members: &str) -> Project {
        let project = project_with(name, Some(packages));
        let path = |p: PathBuf| p.to_string_lossy().replace('\\', "/");
        let player = path(engine().join("crates").join(PLAYER));
        let (egui, dxc) = (
            path(engine().join("vendor/egui-winit")),
            path(engine().join("vendor/static-dxc")),
        );
        std::fs::write(
            project.root.join("Cargo.toml"),
            format!(
                "[package]\nname = \"scratch-game\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
                 [workspace]\n{members}\n\n[dependencies]\nflint-player = {{ path = \"{player}\"{dep} }}\n\
                 {extra}\n[patch.crates-io]\negui-winit = {{ path = \"{egui}\" }}\n\
                 mach-dxcompiler-rs = {{ path = \"{dxc}\" }}\n"
            ),
        )
        .unwrap();
        std::fs::copy(engine().join("Cargo.lock"), project.root.join("Cargo.lock")).unwrap();
        std::fs::create_dir_all(project.root.join("src")).unwrap();
        std::fs::write(project.root.join("src/main.rs"), "fn main() {}\n").unwrap();
        project
    }

    /// A scratch game whose own library crate `game-ui` takes flint-player
    /// with `ui_dep` after its path; the game's own line has no defaults.
    fn game_with_library(name: &str, packages: &str, ui_dep: &str, ui_extra: &str) -> Project {
        let project = game_in(
            name,
            packages,
            NO_DEFAULTS,
            "game-ui = { path = \"game-ui\" }\n",
            "members = [\"game-ui\"]",
        );
        let player = engine().join("crates").join(PLAYER);
        let player = player.to_string_lossy().replace('\\', "/");
        let ui = project.root.join("game-ui");
        std::fs::create_dir_all(ui.join("src")).unwrap();
        std::fs::write(
            ui.join("Cargo.toml"),
            format!(
                "[package]\nname = \"game-ui\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
                 [dependencies]\nflint-player = {{ path = \"{player}\"{ui_dep} }}\n{ui_extra}"
            ),
        )
        .unwrap();
        std::fs::write(ui.join("src/lib.rs"), "\n").unwrap();
        project
    }

    /// #1600's first box: a library of the game's taking flint-player with
    /// its defaults, in a project listing only procgen, is refused naming
    /// the library, the path and `living`; with `default-features = false`
    /// it plans. A library's feature turning a left-out package on is named
    /// as that feature.
    #[test]
    fn a_library_in_the_games_tree_that_brings_a_package_back_is_refused() {
        let plan_of = |p: Project| plan(&p, engine(), "test", &args());
        let e = plan_of(game_with_library("lib_defaults", "procgen = \"*\"", "", ""));
        let e = format!("{:#}", e.unwrap_err());
        assert!(
            e.contains("game-ui/Cargo.toml: `game-ui` is in `scratch-game`'s tree"),
            "{e}"
        );
        assert!(
            e.contains("(scratch-game -> game-ui -> flint-player/default"),
            "{e}"
        );
        assert!(
            e.contains("its `flint-player` dependency takes the crate's default"),
            "{e}"
        );
        assert!(e.contains("`living`"), "{e}");
        let ok = plan_of(game_with_library(
            "lib_ok",
            "procgen = \"*\"",
            NO_DEFAULTS,
            "",
        ));
        assert!(ok.is_ok(), "{:#}", ok.unwrap_err());
        // A feature of the library's that the game turns on
        let trees = "[features]\ntrees = [\"flint-player/living\"]\n";
        let p = game_with_library("lib_feature", "procgen = \"*\"", NO_DEFAULTS, trees);
        let root = p.root.join("Cargo.toml");
        let text = std::fs::read_to_string(&root).unwrap().replace(
            "game-ui = { path = \"game-ui\" }",
            "game-ui = { path = \"game-ui\", features = [\"trees\"] }",
        );
        std::fs::write(&root, text).unwrap();
        let e = format!("{:#}", plan_of(p).unwrap_err());
        assert!(
            e.contains("its feature `trees` turns on `flint-player/living`"),
            "{e}"
        );
    }

    fn game_plan(name: &str, packages: &str, dep: &str, extra: &str) -> Result<Plan> {
        plan(
            &game_with(name, packages, dep, extra),
            engine(),
            "test",
            &args(),
        )
    }

    const NO_DEFAULTS: &str = ", default-features = false";

    /// #1532's first box: a game with its own binary and `procgen = "*"`
    /// gets a run naming its binary with none of the other packages.
    #[test]
    fn a_games_own_binary_with_procgen_alone_builds_none_of_the_others() {
        let extra = "[features]\ndefault = [\"hud\"]\nhud = []\n";
        let plan = game_plan("game_procgen", "procgen = \"*\"", NO_DEFAULTS, extra).unwrap();
        assert_eq!(plan.games[0].bins, ["scratch-game"], "{plan:#?}");
        let run = plan.runs.last().unwrap();
        assert_eq!(run.dir, plan.project);
        let line = command_line(&run.args);
        let head = "cargo build -p scratch-game --bin scratch-game --no-default-features";
        assert!(line.starts_with(head) && line.ends_with(",hud"), "{line}");
        for left in ["living", "music", "flint-cli/"] {
            assert!(!line.contains(left), "{left} in {line}");
        }
        // The stock player's features, by the same plan
        for f in plan.player.all() {
            assert!(line.contains(&format!("flint-player/{f}")), "{f}: {line}");
        }
        let bin = plan.binary("scratch-game");
        assert!(
            bin.starts_with(plan.project.join("target/debug")),
            "{bin:?}"
        );
        assert!(plan_text(&plan).contains("game      scratch-game ("));
        let doc = answer(&plan, &Outcome::DryRun).json;
        assert_eq!(doc["runs"][1]["binaries"][0], "scratch-game");
    }

    /// What would bring a left-out package back is refused naming the line:
    /// the player's defaults, a pin, a default feature of the game's own. A
    /// pin of a listed package or a build option is no pin.
    #[test]
    fn a_game_that_would_build_in_a_left_out_package_is_refused() {
        let refused = |name, dep, extra| {
            let e = game_plan(name, "procgen = \"*\"", dep, extra).unwrap_err();
            format!("{e:#}")
        };
        let e = refused("game_defaults", "", "");
        assert!(
            e.contains("Cargo.toml: its `flint-player` dependency takes"),
            "{e}"
        );
        assert!(e.contains("Add `default-features = false`"), "{e}");
        let e = refused(
            "game_pin",
            ", default-features = false, features = [\"living\"]",
            "",
        );
        assert!(
            e.contains("pins `features = [\"living\"]`, which builds in `living`"),
            "{e}"
        );
        let trees = "[features]\ndefault = [\"trees\"]\ntrees = [\"flint-player/living\"]\n";
        let e = refused("game_own", NO_DEFAULTS, trees);
        assert!(
            e.contains("default feature `trees` turns on `flint-player/living`"),
            "{e}"
        );
        let ok = ", default-features = false, features = [\"procgen\", \"audio\"]";
        assert!(game_plan("game_pin_ok", "procgen = \"*\"", ok, "").is_ok());
    }

    /// A game package of `project`'s own, `packages/spin/`, whose crate
    /// `spin-package` has the scaffold's two parts (#1607).
    fn with_spin_package(project: &Project) {
        let dir = project.root.join("packages/spin");
        let krate = dir.join("crates/spin-package");
        std::fs::create_dir_all(krate.join("src")).unwrap();
        std::fs::write(
            dir.join("package.toml"),
            format!(
                "[package]\nname = \"spin\"\nversion = \"0.1.0\"\ntier = \"game\"\n\
                 summary = \"Spins\"\nengine = \"{}\"\n\n[rust]\nplayer = \"spin-package\"\n\
                 cli = \"spin-package\"\n\n[provides]\ncrates = [\"spin-package\"]\n",
                engine_range()
            ),
        )
        .unwrap();
        std::fs::write(
            krate.join("Cargo.toml"),
            "[package]\nname = \"spin-package\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
             [features]\nplayer = []\ncli = []\n",
        )
        .unwrap();
        std::fs::write(krate.join("src/lib.rs"), "").unwrap();
    }

    const SPIN_DEP: &str = "spin-package = { path = \"packages/spin/crates/spin-package\" }\n";

    /// #2197: a game's own package with a player part goes on the web in a
    /// launcher of the game's, `launch/<id>.web/`: the stock page's
    /// `index.html` and `Trunk.toml` with its files named from there, a bin
    /// of its own, the package's player part alone on its line, and trunk
    /// run there with flint-player's features in the launcher's manifest.
    /// Planning writes nothing into the engine.
    #[test]
    fn the_web_player_of_a_game_with_its_own_package_is_a_launcher_of_its_own() {
        let game = project_with("web_spin", Some("spin = \"*\""));
        with_spin_package(&game);
        let stock = web::plan(&engine(), None, None).unwrap();
        let plan = web::plan(&engine(), None, Some(&game)).unwrap();
        let launch = plan.launch.as_ref().expect("a launcher");
        assert_eq!(launch.dir, engine().join("launch").join("t.web"));
        assert!(!launch.dir.exists(), "a plan writes nothing");
        assert_eq!(plan.dir, launch.dir, "trunk runs in the launcher");
        assert_eq!(
            plan.built_in,
            [web::BuiltIn {
                name: "spin".into(),
                version: "0.1.0".into(),
                source: None,
            }]
        );
        assert_eq!(plan.packages.last().map(String::as_str), Some("spin"));
        assert!(
            !plan.args.iter().any(|a| a == "--no-default-features"),
            "{:?}",
            plan.args
        );
        assert_ne!(plan.dist, stock.dist, "a folder of its own");
        let file =
            |name: &str| -> &str { &launch.files.iter().find(|(n, _)| *n == name).unwrap().1 };
        let manifest = file("Cargo.toml");
        assert!(manifest.starts_with(launch::MARK_FOR_TESTS), "{manifest}");
        assert!(
            manifest.contains("name = \"flint-web-launch-t\""),
            "{manifest}"
        );
        assert!(
            manifest.contains("name = \"flint-web-t\"\npath = \"web.rs\""),
            "{manifest}"
        );
        assert!(
            manifest.contains(
                "flint-player = { path = \"../../crates/flint-player\", default-features = false"
            ),
            "{manifest}"
        );
        let spin = manifest
            .lines()
            .find(|l| l.starts_with("spin-package"))
            .unwrap();
        assert!(
            spin.ends_with("features = [\"player\"] }"),
            "the page has no CLI: {spin}"
        );
        assert!(
            file("web.rs").contains("launch_with(&[&::spin_package::player::PACKAGE]);\n    flint_player::web_host::run();"),
            "{}",
            file("web.rs")
        );
        let page = file("index.html");
        assert!(page.contains("data-bin=\"flint-web-t\""), "{page}");
        assert!(!page.contains("data-bin=\"flint-web\""), "{page}");
        assert!(
            page.contains("href=\"../../crates/flint-player/web/scenes\""),
            "{page}"
        );
        assert!(page.contains("href=\"../../target/worklet/"), "{page}");
        assert!(!page.contains("href=\"web/"), "{page}");
        assert!(file("Trunk.toml").contains("[[hooks]]"));

        // Left out of the list, the game's page is the stock one
        let off = web::plan(
            &engine(),
            Some(&BTreeSet::from(["engine".to_string()])),
            Some(&game),
        )
        .unwrap();
        assert!(off.launch.is_none() && off.built_in.is_empty());
        assert!(off.args.iter().any(|a| a == "--no-default-features"));
    }

    /// #1607: a game's own binary builds in the game's own packages: its
    /// crate's dependency on a listed one gets its player part turned on in
    /// the binary's run, beside the launcher that builds them into the stock
    /// pair; with no dependency, and with one on a package the list leaves
    /// out, it is refused naming the lines to change.
    #[test]
    fn a_games_own_binary_builds_in_the_games_own_packages() {
        let listed = "procgen = \"*\"\nspin = \"*\"";
        let game = game_with("game_spin", listed, NO_DEFAULTS, SPIN_DEP);
        with_spin_package(&game);
        let built = plan(&game, engine(), "test", &args()).unwrap();
        assert_eq!(built.games[0].packages, ["spin"], "{built:#?}");
        let line = command_line(&built.runs.last().unwrap().args);
        assert!(line.contains(",spin-package/player"), "{line}");
        assert!(
            !line.contains("spin-package/cli"),
            "on flint-player alone: {line}"
        );
        assert_eq!(built.launch.as_ref().unwrap().packages, ["spin"]);
        let text = plan_text(&built);
        assert!(
            text.contains("on flint-player's features, with spin"),
            "{text}"
        );
        let doc = answer(&built, &Outcome::DryRun).json;
        assert_eq!(doc["games"][0]["game_packages"], json!(["spin"]));

        let bare = game_with("game_spin_missing", listed, NO_DEFAULTS, "");
        with_spin_package(&bare);
        let e = format!("{:#}", plan(&bare, engine(), "test", &args()).unwrap_err());
        assert!(
            e.contains("takes the game's own `spin` package, and this crate doesn't depend"),
            "{e}"
        );
        assert!(
            e.contains(
                "Add `spin-package = { path = \"packages/spin/crates/spin-package\", \
                 features = [\"player\"] }`"
            ),
            "{e}"
        );
        assert!(
            e.contains("launch_with(&[&spin_package::player::PACKAGE])"),
            "{e}"
        );

        let out = game_with("game_spin_out", "procgen = \"*\"", NO_DEFAULTS, SPIN_DEP);
        with_spin_package(&out);
        let e = format!("{:#}", plan(&out, engine(), "test", &args()).unwrap_err());
        assert!(
            e.contains(
                "depends on `spin-package`, the crate of the game's own `spin` package, \
                 which flint.toml leaves out"
            ),
            "{e}"
        );

        // A line on another copy of the crate than the one the launcher
        // links (#2198) is refused with the line to write
        let vendored =
            "spin-package = { path = \"vendor/spin-package\", features = [\"player\"] }\n";
        let other = game_with("game_spin_other", listed, NO_DEFAULTS, vendored);
        with_spin_package(&other);
        let from = other.root.join("packages/spin/crates/spin-package");
        let copy = other.root.join("vendor/spin-package");
        std::fs::create_dir_all(copy.join("src")).unwrap();
        for f in ["Cargo.toml", "src/lib.rs"] {
            std::fs::copy(from.join(f), copy.join(f)).unwrap();
        }
        let e = format!("{:#}", plan(&other, engine(), "test", &args()).unwrap_err());
        assert!(
            e.contains("its `spin-package` dependency is the crate at ")
                && e.contains("vendor/spin-package, and the build takes the game's own `spin`"),
            "{e}"
        );
        assert!(
            e.contains(
                "Write `spin-package = { path = \"packages/spin/crates/spin-package\", \
                 features = [\"player\"] }` under [dependencies]"
            ),
            "{e}"
        );
    }

    fn without_args(names: &[&str]) -> BuildArgs {
        BuildArgs {
            without: names.iter().map(|n| n.to_string()).collect(),
            ..args()
        }
    }

    /// #1531's first box: `--without sound,gamepad,dialogs` builds in one
    /// run whose command names none of the three, and the text and JSON
    /// say what was dropped.
    #[test]
    fn the_device_options_left_out_are_in_no_command() {
        let project = project_with("without_devices", Some("procgen = \"*\""));
        let a = without_args(&["sound", "gamepad", "dialogs"]);
        let plan = plan(&project, engine(), "test", &a).unwrap();
        assert_eq!(plan.runs.len(), 1, "{plan:#?}");
        let line = command_line(&plan.runs[0].args);
        for gone in ["sound", "gamepad", "dialogs"] {
            assert!(!line.contains(gone), "{gone} in {line}");
        }
        assert!(line.contains("flint-player/frame-history"), "{line}");
        assert_eq!(plan.player.options, ["frame-history"]);
        assert_eq!(plan.player.without, ["sound", "gamepad"]);
        assert!(plan.cli.options.is_empty(), "{:?}", plan.cli.options);
        assert_eq!(plan.cli.without, ["sound", "gamepad", "dialogs"]);

        let text = plan_text(&plan);
        assert!(
            text.contains("without   sound (--without), gamepad (--without), dialogs (--without)"),
            "{text}"
        );
        assert!(
            text.contains("+ frame-history (without sound, gamepad)"),
            "{text}"
        );
        let doc = answer(&plan, &Outcome::DryRun).json;
        assert_eq!(
            doc["features"][CLI]["without"],
            json!(["sound", "gamepad", "dialogs"])
        );
        assert_eq!(doc["features"][PLAYER]["options"], json!(["frame-history"]));
        assert_eq!(
            doc["without"][2],
            json!({ "name": "dialogs", "by": "--without" })
        );
    }

    /// flint-cli turns on the player's `frame-history` in every build, so a
    /// player without it is built in a run of its own.
    #[test]
    fn a_player_without_frame_history_builds_alone() {
        let project = project_with("without_history", Some("procgen = \"*\""));
        let plan = plan(
            &project,
            engine(),
            "test",
            &without_args(&["frame-history"]),
        )
        .unwrap();
        assert_eq!(plan.runs.len(), 2, "{plan:#?}");
        let player = command_line(&plan.runs[0].args);
        assert!(
            player.starts_with("cargo build -p flint-player --bin flint-player"),
            "{player}"
        );
        assert!(!player.contains("frame-history"), "{player}");
        assert!(player.contains("flint-player/sound"), "{player}");
        let why = plan.split.as_deref().unwrap_or_default();
        assert!(why.contains("`frame-history`"), "{why}");
    }

    /// flint.toml's `[build] without` and the flag add up, each named once
    /// with who named it.
    #[test]
    fn flint_toml_and_the_flag_name_options_together() {
        let project = project_with("without_manifest", Some("procgen = \"*\""));
        let file = project.root.join("flint.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, format!("{text}\n[build]\nwithout = [\"gamepad\"]\n")).unwrap();
        let project = Project::at(&project.root).unwrap();
        let plan = plan(
            &project,
            engine(),
            "test",
            &without_args(&["gamepad", "dialogs"]),
        )
        .unwrap();
        let by: Vec<(&str, &str)> = plan
            .without
            .iter()
            .map(|w| (w.name.as_str(), w.by))
            .collect();
        assert_eq!(
            by,
            [
                ("gamepad", "flint.toml and --without"),
                ("dialogs", "--without")
            ]
        );
        let line = command_line(&plan.runs[0].args);
        assert!(
            !line.contains("gamepad") && !line.contains("dialogs"),
            "{line}"
        );
        assert!(line.contains("flint-cli/sound"), "{line}");
    }

    /// #1531's second half of the box: a name that is no option is refused
    /// naming the options there are; a package's name says how a package
    /// goes, and `audio` points at `sound`.
    #[test]
    fn a_name_that_is_no_option_is_refused_naming_the_options() {
        let project = project_with("without_typo", Some("procgen = \"*\""));
        let refused = |names: &[&str]| {
            let e = plan(&project, engine(), "test", &without_args(names)).unwrap_err();
            format!("{e:#}")
        };
        let e = refused(&["sound", "gampad"]);
        assert!(e.starts_with("--without gampad: no build option"), "{e}");
        assert!(e.contains("did you mean `gamepad`?"), "{e}");
        assert!(
            e.contains("the build options are sound, gamepad, frame-history, dialogs"),
            "{e}"
        );
        let e = refused(&["audio"]);
        assert!(
            e.contains("`audio` is a package, not a build option"),
            "{e}"
        );
        assert!(e.contains("`audio = false` under [packages]"), "{e}");
        assert!(e.contains("its device alone is the `sound` option"), "{e}");
        let e = refused(&["living"]);
        assert!(
            e.contains("`living = false`") && !e.contains("`sound` option"),
            "{e}"
        );
    }

    /// A game's binary can't take back an option the build leaves out: a
    /// pin of it, or a dependency on flint-cli when the player's
    /// `frame-history` is out.
    #[test]
    fn a_game_that_would_build_a_left_out_option_back_in_is_refused() {
        let refused = |name, dep, extra, names: &[&str]| {
            let project = game_with(name, "procgen = \"*\"", dep, extra);
            let e = plan(&project, engine(), "test", &without_args(names)).unwrap_err();
            format!("{e:#}")
        };
        let pin = ", default-features = false, features = [\"sound\"]";
        let e = refused("game_pin_sound", pin, "", &["sound"]);
        assert!(
            e.contains("pins `features = [\"sound\"]`, which turns on `sound`, a build option"),
            "{e}"
        );
        let own = "[features]\ndefault = [\"noise\"]\nnoise = [\"flint-player/sound\"]\n";
        let e = refused("game_own_sound", NO_DEFAULTS, own, &["sound"]);
        assert!(
            e.contains("default feature `noise` turns on `flint-player/sound`"),
            "{e}"
        );
        let cli = engine().join("crates").join(CLI);
        let cli = cli.to_string_lossy().replace('\\', "/");
        let on_cli = format!("flint-cli = {{ path = \"{cli}\"{NO_DEFAULTS} }}\n");
        let e = refused("game_on_cli", NO_DEFAULTS, &on_cli, &["frame-history"]);
        assert!(
            e.contains("depends on flint-cli, which turns on flint-player's `frame-history`"),
            "{e}"
        );
        // The same game keeping the option plans
        let project = game_with("game_keeps", "procgen = \"*\"", NO_DEFAULTS, "");
        let plan = plan(&project, engine(), "test", &without_args(&["sound"])).unwrap();
        let line = command_line(&plan.runs.last().unwrap().args);
        assert!(!line.contains("sound"), "{line}");
    }

    /// The engine checkout is no game: its own crates depend on the player.
    #[test]
    fn the_engine_checkout_has_no_game_binary() {
        let (none, f) = (toml::Table::new(), Features::default());
        let launchers = [(PLAYER, &none, &f), (CLI, &none, &f)];
        let (games, _) = games(
            &engine(),
            &engine(),
            &launchers,
            &BTreeSet::new(),
            &GamePackages::default(),
        )
        .unwrap();
        assert!(games.is_empty());
    }

    #[test]
    fn no_packages_table_is_every_package_as_the_default_build() {
        let plan = plan_for(None, "none");
        assert!(plan.left_out.is_empty(), "{plan:#?}");
        let mut player = plan.player.packages.clone();
        player.sort();
        assert_eq!(
            player,
            [
                "animation",
                "ascii",
                "audio",
                "cave",
                "contour",
                "debug-hud",
                "display-bloom",
                "first-person",
                "flight",
                "flipbook",
                "grass",
                "invert",
                "kuwahara",
                "living",
                "music",
                "ocean",
                "palette-style",
                "panels",
                "particles",
                "pencil",
                "physics",
                "procgen",
                "reality",
                "rig",
                "rig-2d",
                "sprite",
                "terrain",
                "trail",
                "user-styles",
                "vehicle",
                "watercolor"
            ]
        );
        let mut cli = plan.cli.packages.clone();
        cli.sort();
        assert_eq!(
            cli,
            [
                "ai",
                "animation",
                "ascii",
                "audio",
                "cave",
                "contour",
                "debug-hud",
                "display-bloom",
                "first-person",
                "flight",
                "flipbook",
                "grass",
                "invert",
                "kuwahara",
                "living",
                "music",
                "ocean",
                "palette-style",
                "panels",
                "particles",
                "pencil",
                "physics",
                "procgen",
                "reality",
                "rig",
                "rig-2d",
                "sprite",
                "terrain",
                "trail",
                "user-styles",
                "vehicle",
                "watercolor"
            ]
        );
        assert!(plan.split.is_none());
    }

    #[test]
    fn a_requirement_comes_in_and_says_who_needs_it() {
        // Since rhythm left (#2175) no engine package requires a feature
        // package, so a game's own one does: charts judged against music.
        let project = project_with("requirement", Some("charts = \"*\""));
        let dir = project.root.join("packages/charts");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("package.toml"),
            format!(
                "[package]\nname = \"charts\"\nversion = \"0.1.0\"\ntier = \"game\"\n\
                 summary = \"Charts\"\nengine = \"{}\"\n\n[requires]\nmusic = \"*\"\n",
                engine_range()
            ),
        )
        .unwrap();
        let plan = plan(&project, engine(), "test", &args()).unwrap();
        let music = plan.included.iter().find(|i| i.name == "music").unwrap();
        assert_eq!(music.why, "required by charts");
        assert!(plan.player.packages.contains(&"music".to_string()));
    }

    /// #1583: the CLI's `debug-hud` is its own feature, so a project that
    /// leaves the package out builds it out of both binaries in one run.
    #[test]
    fn a_project_without_the_debug_hud_leaves_it_out_of_both_in_one_run() {
        let plan = plan_for(Some("debug-hud = false"), "no_hud");
        assert_eq!(plan.runs.len(), 1, "{plan:#?}");
        assert!(plan.split.is_none(), "{plan:#?}");
        let line = command_line(&plan.runs[0].args);
        assert!(
            line.starts_with("cargo build -p flint-player -p flint-cli"),
            "{line}"
        );
        assert!(!line.contains("debug-hud"), "{line}");
        assert!(!plan.cli.packages.contains(&"debug-hud".to_string()));
    }

    #[test]
    fn release_and_target_reach_cargo_and_the_binaries_path() {
        let project = project_with("target", Some(""));
        let mut a = args();
        a.release = true;
        a.target = Some("x86_64-unknown-linux-gnu".into());
        let plan = plan(&project, engine(), "test", &a).unwrap();
        let line = command_line(&plan.runs[0].args);
        assert!(
            line.ends_with("--release --target x86_64-unknown-linux-gnu"),
            "{line}"
        );
        let player = plan.binary(PLAYER);
        assert!(
            player.ends_with("x86_64-unknown-linux-gnu/release/flint-player"),
            "{}",
            player.display()
        );
    }

    #[test]
    fn a_list_that_does_not_resolve_is_refused_naming_the_line() {
        let project = project_with("bad", Some("livng = \"*\""));
        let e = plan(&project, engine(), "test", &args()).unwrap_err();
        let e = format!("{e:#}");
        assert!(e.contains("packages.livng"), "{e}");
        assert!(e.contains("living"), "{e}");
    }

    /// #1587: a package folder newer than the launchers' features (the toy
    /// fixture dropped into a copy of the engine's manifests, the sync not
    /// run) is refused naming the sync script and the engine to run it in.
    #[test]
    fn a_package_the_launchers_dont_know_yet_names_the_sync_script() {
        let real = engine();
        let copy = std::env::temp_dir()
            .join(format!("flint-build-{}", std::process::id()))
            .join("unsynced-engine");
        let _ = std::fs::remove_dir_all(&copy);
        for name in [PLAYER, CLI] {
            let to = copy.join("crates").join(name);
            std::fs::create_dir_all(&to).unwrap();
            std::fs::copy(
                real.join("crates").join(name).join("Cargo.toml"),
                to.join("Cargo.toml"),
            )
            .unwrap();
        }
        let packages = real.join(flint_core::package::PACKAGES_DIR);
        for folder in std::fs::read_dir(&packages).unwrap() {
            let folder = folder.unwrap().path();
            let file = folder.join(flint_core::package::MANIFEST_FILE);
            if file.is_file() {
                let to = copy.join("packages").join(folder.file_name().unwrap());
                std::fs::create_dir_all(&to).unwrap();
                std::fs::copy(&file, to.join(flint_core::package::MANIFEST_FILE)).unwrap();
            }
        }
        let toy = copy.join("packages/toy");
        std::fs::create_dir_all(&toy).unwrap();
        std::fs::copy(
            real.join("tests/fixtures/packages/toy/package.toml"),
            toy.join(flint_core::package::MANIFEST_FILE),
        )
        .unwrap();

        let project = project_with("unsynced", Some("toy = \"*\""));
        let e = plan(&project, copy.clone(), "test", &args()).unwrap_err();
        let e = format!("{e:#}");
        assert!(e.contains("names `toy`, which neither flint-player"), "{e}");
        assert!(
            e.contains("Run `python3 scripts/package-sync.py` in"),
            "{e}"
        );
        assert!(e.contains(&project::shown(&copy)), "{e}");
        // A package the launchers have still plans as before
        let project = project_with("synced", Some("procgen = \"*\""));
        assert!(plan(&project, copy.clone(), "test", &args()).is_ok());
        let _ = std::fs::remove_dir_all(&copy);
    }

    #[test]
    fn the_engine_flag_must_name_a_workspace() {
        let project = project_with("flag", None);
        let e = find_engine(&project, Some(&project.root)).unwrap_err();
        assert!(
            e.to_string().contains("not a Flint engine workspace"),
            "{e}"
        );
        let (found, from) = find_engine(&project, Some(&engine())).unwrap();
        assert_eq!(found, engine());
        assert_eq!(from, "--engine-path");
    }

    /// Windows' rule the set-aside is for (ADR 0136 decision 10): a running
    /// image can't be deleted or overwritten, and can be renamed. A copy of
    /// `ping.exe` stands in for a running flint.
    #[cfg(windows)]
    #[test]
    fn a_running_binary_is_set_aside_and_a_running_old_copy_passed_over() {
        let dir = std::env::temp_dir().join(format!("flint-build-aside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ping = Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32/PING.EXE");
        let exe = dir.join("flint.exe");
        std::fs::copy(&ping, &exe).unwrap();
        let run = |exe: &Path| {
            Command::new(exe)
                .args(["-n", "30", "127.0.0.1"])
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        };
        let mut first = run(&exe);
        assert!(
            std::fs::remove_file(&exe).is_err(),
            "a running image can't be deleted"
        );
        let old = set_aside(&exe).unwrap();
        assert_eq!(old, dir.join("flint.old.exe"));
        assert!(!exe.exists());

        // The next build: flint.exe runs again, its old copy still runs
        std::fs::copy(&ping, &exe).unwrap();
        let mut second = run(&exe);
        let next = set_aside(&exe).unwrap();
        assert_eq!(next, dir.join("flint.old.2.exe"));
        for child in [&mut first, &mut second] {
            let _ = child.kill();
            let _ = child.wait();
        }
        // Stopped, an old copy can be deleted, as its next start's sweep does
        std::fs::remove_file(&old).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A game whose own package `toy` (`packages/toy/`, crate `flint-toy`)
    /// has a device line, a part with the standard debug-hud, a part with
    /// the feature package living and a second crate only a device line
    /// names; `packages` is its `[packages]` table, `None` for none.
    fn game_with_toy(name: &str, packages: Option<&str>) -> Project {
        let project = project_with(name, packages);
        let toy = project.root.join("packages/toy");
        for krate in ["flint-toy", "flint-toy-pad"] {
            let dir = toy.join("crates").join(krate);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        }
        std::fs::write(
            toy.join("package.toml"),
            format!(
                "[package]\nname = \"toy\"\nversion = \"0.1.0\"\ntier = \"game\"\n\
                 summary = \"A toy\"\nengine = \"{}\"\n\n\
                 [rust]\nplayer = \"flint-toy\"\ncli = \"flint-toy\"\n\n\
                 [rust.devices]\nsound = [\"flint-toy/device\"]\n\
                 gamepad = [\"flint-toy-pad/rumble\"]\n\n\
                 [with.debug-hud]\nfeatures = [\"flint-toy/debug-hud\"]\n\n\
                 [with.living]\nfeatures = [\"flint-toy/living\"]\n\n\
                 [provides]\ncrates = [\"flint-toy\", \"flint-toy-pad\"]\n",
                engine_range()
            ),
        )
        .unwrap();
        project
    }

    /// The launcher's dependency lines: each crate and its features.
    fn launcher_crates(plan: &Plan) -> Vec<(String, Vec<String>)> {
        let launch = plan.launch.as_ref().expect("a launcher");
        launch
            .crates
            .iter()
            .map(|c| (c.name.clone(), c.features.clone()))
            .collect()
    }

    fn owned(crates: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
        let words = |w: &[&str]| w.iter().map(|w| w.to_string()).collect();
        crates
            .iter()
            .map(|(c, f)| (c.to_string(), words(f)))
            .collect()
    }

    /// #1633: a game package's `[rust.devices]` lines are on its crate's
    /// line exactly when the build has the device, and its `[with]` lines
    /// exactly when the build lists the other package: with no
    /// `[packages]` table every package is in, so both parts are on.
    #[test]
    fn a_game_packages_devices_and_parts_with_others_follow_the_build() {
        let project = game_with_toy("toy_every", None);
        let every = plan(&project, engine(), "test", &args()).unwrap();
        assert_eq!(
            launcher_crates(&every),
            owned(&[
                (
                    "flint-toy",
                    &["player", "cli", "device", "debug-hud", "living"]
                ),
                ("flint-toy-pad", &["rumble"]),
            ])
        );
        let manifest = &every.launch.as_ref().unwrap().files[0].1;
        let line = |krate: &str| {
            manifest
                .lines()
                .find(|l| l.starts_with(&format!("{krate} = ")))
                .unwrap_or_else(|| panic!("no {krate} in {manifest}"))
                .to_string()
        };
        assert!(
            line("flint-toy").ends_with(
                "features = [\"player\", \"cli\", \"device\", \"debug-hud\", \"living\"] }"
            ),
            "{manifest}"
        );
        assert!(
            line("flint-toy-pad").ends_with("features = [\"rumble\"] }"),
            "{manifest}"
        );
        let text = plan_text(&every);
        assert!(
            text.contains("flint-toy (toy's): player, cli, device, debug-hud, living"),
            "{text}"
        );
        let doc = answer(&every, &Outcome::DryRun).json;
        let first = &doc["launcher"]["crates"][0];
        assert_eq!(
            json!({
                "name": first["name"],
                "package": first["package"],
                "features": first["features"],
            }),
            json!({
                "name": "flint-toy",
                "package": "toy",
                "features": ["player", "cli", "device", "debug-hud", "living"],
            })
        );
        // The folder its line names: the package's own (#2199)
        assert!(
            first["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("packages/toy/crates/flint-toy")),
            "{first}"
        );

        // Without the devices, and listing only the toy (a standard package
        // like debug-hud stays in, a feature one like living is out)
        let project = game_with_toy("toy_listed", Some("toy = \"*\""));
        let a = without_args(&["sound", "gamepad"]);
        let listed = plan(&project, engine(), "test", &a).unwrap();
        assert_eq!(
            launcher_crates(&listed),
            owned(&[("flint-toy", &["player", "cli", "debug-hud"])])
        );
        let manifest = &listed.launch.as_ref().unwrap().files[0].1;
        assert!(!manifest.contains("flint-toy-pad"), "{manifest}");

        // debug-hud left out, living listed
        let project = game_with_toy(
            "toy_living",
            Some("toy = \"*\"\nliving = \"*\"\ndebug-hud = false"),
        );
        let living = plan(&project, engine(), "test", &args()).unwrap();
        assert_eq!(
            launcher_crates(&living),
            owned(&[
                ("flint-toy", &["player", "cli", "device", "living"]),
                ("flint-toy-pad", &["rumble"]),
            ])
        );
    }

    /// #2216: a launcher links bins named for its crate, which no other
    /// game's launcher or stock build writes, and the build's binaries are
    /// the game's own copies in `<profile>/flint-games/<id>/`, named
    /// `flint-player` and `flint`. A game with no launcher keeps the stock
    /// pair in the profile folder.
    #[test]
    fn a_launchers_binaries_are_the_games_own_pair_in_a_folder_of_its_own() {
        let project = game_with_toy("toy_kept", None);
        let p = plan(&project, engine(), "test", &args()).unwrap();
        let krate = p.launch.as_ref().unwrap().krate.clone();
        let id = krate.trim_start_matches("flint-launch-").to_string();
        let manifest = &p.launch.as_ref().unwrap().files[0].1;
        for bin in [format!("{krate}-player"), format!("{krate}-flint")] {
            assert!(
                manifest.contains(&format!("[[bin]]\nname = \"{bin}\"")),
                "{manifest}"
            );
        }
        let command = command_line(&p.runs[0].args);
        assert!(
            command.contains(&format!("--bin {krate}-player --bin {krate}-flint")),
            "{command}"
        );
        let debug = target_dir(&engine()).join("debug");
        let exe = |n: &str| exe_name(n, None);
        assert_eq!(p.kept, debug.join("flint-games").join(&id));
        for (name, linked) in [(PLAYER, "player"), (CLI_BIN, "flint")] {
            let bin = p.bins().into_iter().find(|b| b.name == name).unwrap();
            assert_eq!(bin.path, debug.join(exe(&format!("{krate}-{linked}"))));
            assert_eq!(bin.kept.as_deref(), Some(p.kept.join(exe(name)).as_path()));
            assert_eq!(p.binary(name), p.kept.join(exe(name)));
        }
        let doc = answer(&p, &Outcome::DryRun).json;
        let shown = doc["binaries"][CLI_BIN].as_str().unwrap();
        assert!(
            shown.ends_with(&format!("debug/flint-games/{id}/{}", exe(CLI_BIN))),
            "{shown}"
        );
        assert_eq!(doc["runs"][0]["binaries"], json!([PLAYER, CLI_BIN]));

        let stock = plan(&project_with("stock_kept", None), engine(), "test", &args()).unwrap();
        assert_eq!(stock.binary(CLI_BIN), debug.join(exe(CLI_BIN)));
    }

    /// A device name no launcher has as an option, or a line that isn't
    /// one of the package's crates' features, is refused naming the file.
    #[test]
    fn a_game_packages_device_or_part_naming_nothing_is_refused() {
        let project = game_with_toy("toy_rumble", None);
        let file = project.root.join("packages/toy/package.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace("gamepad = [", "rumble = [")).unwrap();
        let err = plan(&project, engine(), "test", &args()).unwrap_err();
        let said = format!("{err:#}");
        assert!(said.contains("[rust.devices] names `rumble`"), "{said}");
        assert!(said.contains("sound"), "{said}");

        let project = game_with_toy("toy_stranger", None);
        let file = project.root.join("packages/toy/package.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(
            &file,
            text.replace("\"flint-toy/living\"", "\"flint-living/living\""),
        )
        .unwrap();
        let err = plan(&project, engine(), "test", &args()).unwrap_err();
        let said = format!("{err:#}");
        assert!(
            said.contains("[with.living] names `flint-living/living`"),
            "{said}"
        );
    }

    /// A game's own binary on the original crate of a game package a source
    /// build wrote out (#2199) is refused before cargo, naming its line and
    /// the copy; on the copy, it passes.
    #[test]
    fn a_games_binary_on_a_written_out_crate_is_refused_naming_the_copy() {
        let root = Path::new(if cfg!(windows) { "C:/game" } else { "/game" });
        let toy = flint_core::package::parse(
            "[package]\nname = \"toy\"\nversion = \"0.1.0\"\ntier = \"game\"\nsummary = \"A toy\"\n\
             engine = \"*\"\n\n[rust]\nplayer = \"flint-toy\"\n\n[provides]\n\
             crates = [\"flint-toy\"]\n",
            &root.join("packages/toy/package.toml"),
        )
        .unwrap();
        let copy = root.join(".flint/packages/toy-0.1.0/crates/flint-toy");
        let game_packages = GamePackages {
            listed: vec![&toy],
            written: BTreeMap::from([("flint-toy".to_string(), copy.clone())]),
            engine_packages: root.join("engine/packages"),
            ..GamePackages::default()
        };
        let binary = |path: &Path| {
            json!({
                "name": "game",
                "dependencies": [{
                    "name": "flint-toy",
                    "kind": null,
                    "rename": null,
                    "path": path.to_string_lossy(),
                }],
            })
        };
        let manifest = root.join("Cargo.toml");
        let original = root.join("packages/toy/crates/flint-toy");
        let err = own_packages(
            &binary(&original),
            &manifest,
            &[PLAYER],
            &game_packages,
            &mut Vec::new(),
        )
        .unwrap_err();
        let said = format!("{err:#}");
        assert!(
            said.contains("its `flint-toy` dependency is the crate at ")
                && said.contains("packages/toy/crates/flint-toy")
                && said.contains(".flint/packages/toy-0.1.0/crates/flint-toy")
                && said.contains("its crate written out for this build"),
            "{said}"
        );
        assert!(
            said.contains("path = \".flint/packages/toy-0.1.0/crates/flint-toy\""),
            "{said}"
        );
        let built = own_packages(
            &binary(&copy),
            &manifest,
            &[PLAYER],
            &game_packages,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(built, ["toy"]);
    }
}
