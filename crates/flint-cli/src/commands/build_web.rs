//! `flint build --web` (#1537): the web player built from the packages a
//! project's `flint.toml` lists, as `flint build` builds the desktop pair.
//!
//! ```bash
//! flint build --web              # target/web-player-<key>/: index.html, the wasm, player.json
//! flint build --web --dry-run    # the trunk command and the folder, building nothing
//! ```
//!
//! The web player is one binary, flint-player's `flint-web`, which trunk
//! builds from `crates/flint-player` (its `index.html`). So the plan is the
//! player's half of `flint build`'s: each package that is in turns on the
//! flint-player features its `[build] features` names, the crate's build
//! options stay (`sound`, `gamepad`, `frame-history`) but those `--without`
//! and flint.toml's `[build] without` leave out (#1531), and trunk runs with
//! `--release --cargo-profile web-release --no-default-features --features
//! ...`, the site's profile (docs/design/web.md, Size). There is no debug web
//! player: `--release` changes nothing here.
//!
//! **Where it lands.** A player with every package goes to
//! `<target>/web-player`, where `flint export web` has always built one; any
//! other to `<target>/web-player-<key>`, the key a hash of its features, so
//! the players of several lists sit side by side and each rebuilds only
//! when its own features change.
//!
//! **`player.json`.** Beside the player's `index.html` it writes what it was
//! built with: the packages it registers, its features, and `lacks`, the
//! engine's packages with a part in the player that it leaves out (a package
//! with none, `ai`, is never lacked). `flint export web` reads `lacks` to
//! hold every game a folder lists to the player there. A player with no
//! `player.json` (a `trunk build` by hand) is taken for what a plain `trunk
//! build` makes: every package.
//!
//! **A package the stock page can't hold** (#2197): one from a source
//! (#2171, written out under the game's `.flint/packages/`), or the game's
//! own with `[rust] player` (#1562). The page is then a launcher of the
//! game's, `<engine>/launch/<id>.web/` (`launch::plan_web`): a crate whose
//! one bin, `flint-web-<id>`, registers the stock list of the build's
//! features and then those packages' `player::PACKAGE`, and runs
//! `flint_player::web_host::run`, the stock page's own body; its
//! `index.html` and `Trunk.toml` are the stock page's, their files named
//! from there. Trunk runs in it, under the engine's build lock, and it is
//! parked out of the workspace after, as the desktop launcher is (#1608).
//! The stock feature of an engine package a source replaces is left off.
//! `player.json` names each such package by version and source
//! (`built_in`), which `flint export web` holds each game's to. A game's
//! own binary crate (#1532) is the desktop's alone.

use super::*;

/// The file beside a web player's `index.html` that says what it holds.
pub(crate) const PLAYER_FILE: &str = "player.json";
/// `player.json`'s `format`.
const FORMAT: &str = "flint-web-player";
/// The folder under the target directory a player with every package goes.
const EVERY: &str = "web-player";

/// The web player one list makes, worked out before anything runs.
#[derive(Debug, Clone)]
pub(crate) struct WebPlan {
    /// The packages the player registers: the kernel first, then each one in
    /// with a part in flint-player.
    pub packages: Vec<String>,
    /// The engine's packages it leaves out.
    pub left_out: Vec<String>,
    /// Those of them with a part in flint-player: what a game needing them
    /// would miss here (`ai`, the CLI's alone, is never missed).
    pub lacks: Vec<String>,
    /// Whether it holds every package the engine has a player part of.
    pub every: bool,
    /// flint-player's features: the packages', then the build options.
    pub features: Features,
    /// The words after `trunk`.
    pub args: Vec<String>,
    /// Where trunk runs: `<engine>/crates/flint-player`.
    pub dir: PathBuf,
    /// Where the player lands.
    pub dist: PathBuf,
    /// The packages the stock page can't hold, each by version and source
    /// (#2197): what `player.json`'s `built_in` says.
    pub built_in: Vec<BuiltIn>,
    /// The game's web launcher, when it has any of them.
    pub(super) launch: Option<launch::Launch>,
    /// Where the game's web launcher goes and waits between builds, and
    /// the engine's build lock: none without a game.
    pub places: Option<Places>,
}

/// A package a web player holds that isn't the engine's stock one: from a
/// source, or a game's own (#2197).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct BuiltIn {
    pub name: String,
    pub version: String,
    /// Where it came from, as `flint build` recorded it (a URL, `path
    /// <folder>`, `engine` for a carried dependent written out again);
    /// none for a game's own package.
    pub source: Option<String>,
}

impl BuiltIn {
    /// `toy 0.2.0 from <source>`, or `spin 0.1.0 (the game's own)`.
    pub fn words(&self) -> String {
        match &self.source {
            Some(from) => format!("{} {} from {from}", self.name, self.version),
            None => format!("{} {} (the game's own)", self.name, self.version),
        }
    }
}

/// Where a game's web launcher goes and parks, and the build lock.
#[derive(Debug, Clone)]
pub(crate) struct Places {
    pub dir: PathBuf,
    pub parked: PathBuf,
    pub lock: PathBuf,
}

/// The web player for the packages in `on` (`None`: every package), from the
/// engine at `engine`, for the game `game` (its own packages, those
/// `flint build` fetched for it, and its launcher's name), if any.
pub(crate) fn plan(
    engine: &Path,
    on: Option<&BTreeSet<String>>,
    game: Option<&Project>,
) -> Result<WebPlan> {
    plan_without(engine, on, game, &[])
}

/// [`plan`], leaving out the build options `without` names (#1531): checked
/// against both launchers' options, as the desktop build checks them (so a
/// `dialogs` that flint.toml names for flint is no mistake here), and taken
/// out of the player's. A player missing an option never lands in the
/// every-package folder, which `flint export web` builds with all of them.
pub(super) fn plan_without(
    engine: &Path,
    on: Option<&BTreeSet<String>>,
    game: Option<&Project>,
    without: &[Without],
) -> Result<WebPlan> {
    let game_packages = game.and_then(|g| project::game_packages_beside(&g.root.join("schemas")));
    let packages = Packages::read_for(
        &engine.join(flint_core::package::PACKAGES_DIR),
        game_packages.as_deref(),
        game.map(|g| g.root.as_path()),
    );
    if packages.failed() {
        let lines: Vec<String> = packages.problems.iter().map(|d| d.one_line()).collect();
        bail!(
            "the engine's package manifests don't read:\n  {}",
            lines.join("\n  ")
        );
    }
    let dir = engine.join("crates").join(PLAYER);
    let player_toml = cargo_toml(&dir)?;
    let package_features: BTreeSet<String> = packages
        .packages
        .iter()
        .flat_map(|p| p.features.iter().cloned())
        .collect();
    let mut features = Features::default();
    let mut names = Vec::new();
    let mut left_out = Vec::new();
    let mut lacks = Vec::new();
    let mut own: Vec<&flint_core::package::Package> = Vec::new();
    for p in &packages.packages {
        let player_part: Vec<&String> = p
            .features
            .iter()
            .filter(|f| has_feature(&player_toml, f))
            .collect();
        if !on.is_none_or(|on| on.contains(&p.name)) {
            left_out.push(p.name.clone());
            if !player_part.is_empty() {
                lacks.push(p.name.clone());
            }
            continue;
        }
        // From a source, or the game's own with Rust for the player: the
        // launcher's own dependency, and the stock feature of an engine
        // package it replaces left off (#2197)
        if p.source.is_some() || (p.tier == Tier::Game && p.player.is_some()) {
            own.push(p);
            continue;
        }
        if p.tier == Tier::Kernel {
            names.insert(0, p.name.clone());
        } else if !player_part.is_empty() {
            names.push(p.name.clone());
        }
        for f in player_part {
            if !features.packages.contains(f) {
                features.packages.push(f.clone());
            }
        }
    }
    features.options = build_options(&player_toml, &package_features);
    let cli_toml = cargo_toml(&engine.join("crates").join(CLI))?;
    let mut cli = Features {
        options: build_options(&cli_toml, &package_features),
        ..Features::default()
    };
    if !without.is_empty() {
        leave_out_options(without, &mut features, &mut cli, &packages)?;
    }
    let built_in: Vec<BuiltIn> = own
        .iter()
        .filter(|p| p.player.is_some())
        .map(|p| BuiltIn {
            name: p.name.clone(),
            version: p.version.to_string(),
            source: p.source.clone(),
        })
        .collect();
    names.extend(built_in.iter().map(|b| b.name.clone()));
    let target = target_dir(engine);
    let places = game.map(|g| Places {
        dir: launch::web_dir_for(g, engine),
        parked: launch::web_parked_in(&target, g),
        lock: target.join(LOCK_FILE),
    });
    let launch = match game {
        Some(g) if !built_in.is_empty() => {
            let options: Vec<String> = cli.options.iter().chain(&cli.without).cloned().collect();
            let listed = |name: &str| on.is_none_or(|on| on.contains(name));
            let written = written_crates(&g.root);
            Some(launch::plan_web(
                g, engine, &own, &features, &options, &listed, &written,
            )?)
        }
        _ => None,
    };
    let every = lacks.is_empty();
    let dist = target.join(
        if every && features.without.is_empty() && built_in.is_empty() {
            EVERY.to_string()
        } else {
            format!("{EVERY}-{}", key(&features, &built_in))
        },
    );
    let mut args: Vec<String> = ["build", "--release", "--cargo-profile", "web-release"]
        .map(String::from)
        .to_vec();
    // A launcher turns flint-player's features on in its own manifest
    if launch.is_none() {
        args.push("--no-default-features".into());
        let all = features.all();
        if !all.is_empty() {
            args.push("--features".into());
            args.push(all.join(","));
        }
    }
    // The page finds its script and wasm beside itself, so the folder plays
    // at any path (play.chaps.dev's is play/; trunk's default is the root)
    args.push("--public-url".into());
    args.push("./".into());
    args.push("--dist".into());
    args.push(dist.display().to_string());
    Ok(WebPlan {
        packages: names,
        left_out,
        lacks,
        every,
        features,
        args,
        dir: launch.as_ref().map_or(dir, |l| l.dir.clone()),
        dist,
        built_in,
        launch,
        places,
    })
}

/// A short name for a feature set and the packages a launcher adds:
/// FNV-1a over the sorted features, then each added package's name,
/// version and source, as hex. The same player, the same folder, on any
/// machine; a feature set alone hashes as it did before #2197.
fn key(features: &Features, built_in: &[BuiltIn]) -> String {
    let mut all = features.all();
    all.sort();
    let mut text = all.join(",");
    for b in built_in {
        text.push_str(&format!(
            ";{}@{}@{}",
            b.name,
            b.version,
            b.source.as_deref().unwrap_or("")
        ));
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{:08x}", hash >> 32)
}

/// Run trunk for `plan`, then write `player.json` beside the page. A
/// plan with a launcher writes it into the engine's workspace under the
/// engine's build lock, runs trunk there, puts `Cargo.lock` back and parks
/// the launcher out of the workspace again, pass or fail; one without
/// takes away a web launcher an earlier build of the game left.
pub(crate) fn build(plan: &WebPlan) -> Result<()> {
    let Some(places) = &plan.places else {
        return trunk(plan);
    };
    let _held = super::hold(&places.lock)?;
    let Some(launch) = &plan.launch else {
        launch::remove_stale(&places.dir)?;
        launch::remove_stale(&places.parked)?;
        return trunk(plan);
    };
    launch::refuse_clashes(launch, engine_of(launch))?;
    launch::unpark(&places.parked, &launch.dir)?;
    launch::write(launch)?;
    let lock = engine_of(launch).join("Cargo.lock");
    let before = std::fs::read(&lock).ok();
    let built = trunk(plan).map_err(|e| launch::explain_failure(e, engine_of(launch)));
    if let Some(before) = before {
        if std::fs::read(&lock).ok().as_ref() != Some(&before) {
            std::fs::write(&lock, before)
                .with_context(|| format!("putting {} back", project::shown(&lock)))?;
        }
    }
    let parked = launch::park(&launch.dir, &places.parked);
    built?;
    parked
}

/// The engine a launcher at `<engine>/launch/<x>` is in.
fn engine_of(launch: &launch::Launch) -> &Path {
    launch
        .dir
        .parent()
        .and_then(Path::parent)
        .expect("a launcher is two folders under its engine")
}

/// Trunk in the plan's folder, then `player.json`.
fn trunk(plan: &WebPlan) -> Result<()> {
    let status = Command::new("trunk")
        .args(&plan.args)
        .current_dir(&plan.dir)
        // trunk reads NO_COLOR=1 as its own --no-color flag and refuses "1"
        .env_remove("NO_COLOR")
        // Under --json stdout is the document: trunk's lines go to stderr
        .stdout(if output::json() {
            Stdio::from(std::io::stderr())
        } else {
            Stdio::inherit()
        })
        .status();
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => bail!("{} failed ({s})", trunk_line(&plan.args)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!(
            "trunk isn't installed: `cargo install trunk --locked` (and `rustup target add \
             wasm32-unknown-unknown`)"
        ),
        Err(e) => return Err(e).context("running trunk"),
    }
    write_facts(plan)
}

/// `player.json`, beside the page trunk wrote.
fn write_facts(plan: &WebPlan) -> Result<()> {
    let mut facts = json!({
        "format": FORMAT,
        "packages": plan.packages,
        "every_package": plan.every,
        "lacks": plan.lacks,
        "features": plan.features.all(),
    });
    // Left out with none, so a stock player's file reads as before (#2197)
    if !plan.built_in.is_empty() {
        facts["built_in"] = json!(plan.built_in);
    }
    let file = plan.dist.join(PLAYER_FILE);
    std::fs::write(&file, serde_json::to_string_pretty(&facts)? + "\n")
        .with_context(|| format!("writing {}", project::shown(&file)))
}

/// What a web player's folder says it holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Holds {
    /// The engine's packages it lacks.
    pub lacks: BTreeSet<String>,
    /// The packages it holds that aren't the engine's stock ones (#2197).
    pub built_in: Vec<BuiltIn>,
}

/// What a web player's folder says it holds: every package and nothing
/// more for a `player.json` that says so, or none at all (a plain `trunk
/// build` of the stock page has every package).
pub(crate) fn holds(dir: &Path) -> Result<Holds> {
    let file = dir.join(PLAYER_FILE);
    let Ok(text) = std::fs::read_to_string(&file) else {
        return Ok(Holds::default());
    };
    let facts: Value =
        serde_json::from_str(&text).with_context(|| format!("reading {}", file.display()))?;
    if facts["format"] != FORMAT {
        bail!("{} isn't a web player's {PLAYER_FILE}", file.display());
    }
    let built_in = match facts.get("built_in") {
        Some(v) => serde_json::from_value(v.clone())
            .with_context(|| format!("reading {}'s built_in", file.display()))?,
        None => Vec::new(),
    };
    Ok(Holds {
        lacks: strs(&facts["lacks"]).map(str::to_string).collect(),
        built_in,
    })
}

/// The packages a stock page can't hold that the game at `root` lets in
/// (`on`; `None`: every one), as `flint build` left them: its own with
/// `[rust] player`, and each it fetched or copied from a source with a
/// player part, at the version and from the source its record says
/// (#2197). What `flint export web` holds the folder's player to, without
/// building one.
pub(crate) fn built_in_of(root: &Path, on: Option<&BTreeSet<String>>) -> Vec<BuiltIn> {
    let lets_in = |name: &str| on.is_none_or(|on| on.contains(name));
    let mut out = Vec::new();
    if let Some(dir) = project::game_packages_beside(&root.join("schemas")) {
        // Read alone, a game package's requirement on an engine package is
        // a problem across files: only the manifests that read matter here
        for p in Packages::read(&dir).packages {
            if p.tier == Tier::Game && p.player.is_some() && lets_in(&p.name) {
                out.push(BuiltIn {
                    name: p.name,
                    version: p.version.to_string(),
                    source: None,
                });
            }
        }
    }
    for (row, file) in flint_core::package::source::fetched_manifests(root) {
        let Ok(p) = flint_core::package::read(&file) else {
            continue;
        };
        if p.player.is_some() && lets_in(&row.name) {
            out.retain(|b| b.name != row.name);
            out.push(BuiltIn {
                name: row.name,
                version: p.version.to_string(),
                source: Some(row.source),
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Each crate of a game's own package that `flint build` wrote out for
/// cargo (#2199: the `game` rows of `.flint/packages/sources.toml`), by
/// crate name: the copy the web launcher names, as the desktop launcher's
/// `Sourced::crates`. Read from the record, which the build's resolve has
/// just written, so `--web` and the desktop launcher link one copy.
fn written_crates(root: &Path) -> BTreeMap<String, PathBuf> {
    use flint_core::package::source;
    let dir = root.join(source::FETCHED_DIR);
    let mut out = BTreeMap::new();
    for row in source::fetched_in(root)
        .packages
        .iter()
        .filter(|r| r.for_cargo_only())
    {
        let folder = dir.join(&row.folder);
        let Ok(p) = flint_core::package::read(&folder.join(flint_core::package::MANIFEST_FILE))
        else {
            continue;
        };
        for k in &p.provides.crates {
            out.insert(k.clone(), folder.join("crates").join(k));
        }
    }
    out
}

/// `args` after `trunk`, as one would type it.
pub(crate) fn trunk_line(args: &[String]) -> String {
    command_line(args).replacen("cargo", "trunk", 1)
}

// ── `flint build --web` ──────────────────────────────────────────────

pub(super) fn run(
    project: &Project,
    engine: PathBuf,
    engine_from: &'static str,
    args: &BuildArgs,
) -> Result<()> {
    // What the list resolves to, a source's packages fetched and written
    // out for this engine as the desktop build does (#2197)
    let super::Resolved {
        packages,
        in_use,
        sources,
        old_lock,
    } = super::resolve_packages(project, &engine, args, &[])?;
    let without = without(project, args);
    let web = plan_without(
        &engine,
        in_use.as_ref().map(|u| &u.on),
        Some(project),
        &without,
    )?;
    let (included, _) = super::included(in_use.as_ref(), project.packages.as_ref(), &packages);
    let package_lock = super::settle_lock(
        project,
        &engine,
        &packages,
        &included,
        &sources,
        old_lock.as_ref(),
        args.locked,
    )?;
    let text = plan_text(
        project,
        &engine,
        engine_from,
        in_use.as_ref(),
        &web,
        &sources.lines,
    );
    // `flint build`'s own keys where they mean the same (`dry_run`, `built`,
    // `commands`, `argv`, `error`), and `web` to tell the two apart
    let mut doc = json!({
        "web": true,
        "project": project::shown(&project.root),
        "engine": project::shown(&engine),
        "engine_from": engine_from,
        "manifest": in_use.as_ref().map(|u| project::shown(&u.manifest)),
        "packages": web.packages,
        "left_out": web.left_out,
        "lacks": web.lacks,
        "every_package": web.every,
        "built_in": web.built_in,
        "source_lines": sources.lines,
        "lock": package_lock.as_ref().map(|l| json!({
            "file": project::shown(&l.file),
            "written": l.written,
            "changes": l.changes,
        })),
        "launcher": web.launch.as_ref().map(|l| json!({
            "crate": l.krate,
            "dir": project::shown(&l.dir),
            "generated": true,
            "packages": l.packages,
            "crates": l.crates.iter().map(|c| json!({
                "name": c.name,
                "package": c.package,
                "features": c.features,
                "path": project::shown(&c.path),
            })).collect::<Vec<_>>(),
        })),
        "features": { PLAYER: {
            "packages": web.features.packages,
            "options": web.features.options,
            "without": web.features.without,
        } },
        "without": without.iter().map(|w| json!({ "name": w.name, "by": w.by })).collect::<Vec<_>>(),
        "commands": [trunk_line(&web.args)],
        "argv": [std::iter::once("trunk".to_string()).chain(web.args.iter().cloned()).collect::<Vec<_>>()],
        "dir": project::shown(&web.dir),
        "dist": project::shown(&web.dist),
        "dry_run": args.dry_run,
    });
    if args.dry_run {
        let text = format!(
            "{text}\nWould write (--dry-run built nothing):\n  {}\n",
            project::shown(&web.dist)
        );
        return output::emit(&Answer::new(text, doc));
    }
    say!("{text}");
    let began = std::time::Instant::now();
    match build(&web) {
        Ok(()) => {
            let seconds = began.elapsed().as_secs_f64();
            let text = format!(
                "Built the web player in {seconds:.1} s:\n  {}\n",
                project::shown(&web.dist)
            );
            doc["built"] = json!(true);
            doc["seconds"] = json!(seconds);
            output::emit(&Answer::new(text, doc))
        }
        Err(e) => {
            let why = format!("{e:#}");
            let text = format!("Build failed: {why}\n");
            doc["built"] = json!(false);
            doc["error"] = json!(why);
            output::emit(&Answer::new(text, doc).failed_if(true))
        }
    }
}

fn plan_text(
    project: &Project,
    engine: &Path,
    engine_from: &str,
    in_use: Option<&InUse>,
    web: &WebPlan,
    source_lines: &[String],
) -> String {
    let mut out = String::new();
    out.push_str(&format!("project   {}\n", project::shown(&project.root)));
    out.push_str(&format!(
        "engine    {} ({engine_from})\n",
        project::shown(engine)
    ));
    match in_use {
        Some(u) => out.push_str(&format!("list      {}\n", project::shown(&u.manifest))),
        None => out.push_str("list      none ([packages] absent): every package\n"),
    }
    out.push_str(&format!("player    {}\n", web.packages.join(", ")));
    if !web.left_out.is_empty() {
        out.push_str(&format!("left out  {}\n", web.left_out.join(", ")));
    }
    out.push_str(&format!("features  {}\n", features_line(&web.features)));
    for line in source_lines {
        out.push_str(&format!("source    {line}\n"));
    }
    if let Some(launch) = &web.launch {
        let words: Vec<String> = web.built_in.iter().map(BuiltIn::words).collect();
        out.push_str(&format!(
            "launcher  {}: the stock page, then {}\n",
            project::shown(&launch.dir),
            words.join(", ")
        ));
    }
    out.push('\n');
    out.push_str(&format!(
        "{}\n  in {}\n",
        trunk_line(&web.args),
        project::shown(&web.dir)
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_core::package::{PackageList, PACKAGES_DIR};

    /// What `lines` under `[packages]` let in, against this tree's manifests.
    fn on(lines: &str) -> BTreeSet<String> {
        let packages = Packages::read(&built_from().join(PACKAGES_DIR));
        let value = toml::Value::Table(lines.parse::<toml::Table>().unwrap());
        let list = PackageList::read(&value, Path::new("flint.toml")).unwrap();
        InUse::resolve(&list, &packages).unwrap().on
    }

    #[test]
    fn every_package_is_the_sites_plain_build_in_web_player() {
        let plan = plan(&built_from(), None, None).unwrap();
        assert!(plan.every && plan.lacks.is_empty() && plan.left_out.is_empty());
        assert_eq!(plan.dist.file_name().unwrap(), EVERY);
        assert_eq!(plan.packages[0], "engine", "the kernel first");
        assert_eq!(
            plan.args[..5],
            [
                "build",
                "--release",
                "--cargo-profile",
                "web-release",
                "--no-default-features"
            ]
        );
        for f in ["procgen", "living", "music", "physics"] {
            assert!(plan.features.packages.iter().any(|p| p == f), "{f}");
        }
        // The crate's build options stay; `packages` (all of them) is none
        for f in ["sound", "gamepad", "frame-history"] {
            assert!(plan.features.options.iter().any(|o| o == f), "{f}");
        }
        assert!(!plan.features.all().iter().any(|f| f == "packages"));
    }

    #[test]
    fn a_list_leaves_its_packages_out_of_the_web_player_in_a_folder_of_its_own() {
        let without_procgen = plan(&built_from(), Some(&on("procgen = false")), None).unwrap();
        assert!(!without_procgen.every);
        // The feature packages nothing lists are out too (vehicle)
        assert_eq!(
            without_procgen.lacks,
            ["procgen", "cave", "flight", "living", "music", "rig-2d", "trail", "vehicle"]
        );
        assert!(
            without_procgen.left_out.iter().any(|p| p == "ai"),
            "ai is out, but has no part in the player to lack"
        );
        let all = without_procgen.features.all();
        for out in &without_procgen.lacks {
            assert!(!all.contains(out), "{out}: {all:?}");
        }
        let name = without_procgen.dist.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with("web-player-"), "{name}");

        // Another list, another folder; the same list, the same folder
        let kart = plan(
            &built_from(),
            Some(&on("procgen = false\nvehicle = \"*\"")),
            None,
        )
        .unwrap();
        assert!(kart.packages.iter().any(|p| p == "vehicle"));
        assert_ne!(kart.dist, without_procgen.dist);
        let again = plan(&built_from(), Some(&on("procgen = false")), None).unwrap();
        assert_eq!(again.dist, without_procgen.dist);
    }

    /// #1531 on the web: the options `--without` names leave the trunk
    /// command, `dialogs` (flint's alone) is no mistake, a name no crate has
    /// is refused, and a player missing an option has a folder of its own.
    #[test]
    fn the_web_player_leaves_out_the_options_named() {
        let named = |names: &[&str]| -> Vec<Without> {
            names
                .iter()
                .map(|n| Without {
                    name: n.to_string(),
                    by: "--without",
                })
                .collect()
        };
        let web = plan_without(
            &built_from(),
            None,
            None,
            &named(&["sound", "dialogs", "frame-history"]),
        )
        .unwrap();
        let line = trunk_line(&web.args);
        for gone in ["sound", "frame-history", "dialogs"] {
            assert!(!line.contains(gone), "{gone} in {line}");
        }
        assert!(line.contains("gamepad"), "{line}");
        assert_eq!(web.features.without, ["sound", "frame-history"]);
        assert!(web.every, "every package is still in");
        let name = web.dist.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with("web-player-"), "{name}");

        let e = plan_without(&built_from(), None, None, &named(&["gampad"])).unwrap_err();
        let e = format!("{e:#}");
        assert!(e.contains("did you mean `gamepad`?"), "{e}");
    }

    #[test]
    fn player_json_says_what_the_player_lacks() {
        let dir = std::env::temp_dir().join(format!("flint-web-player-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            holds(&dir).unwrap().lacks.is_empty(),
            "no player.json: every package"
        );

        let mut web = plan(&built_from(), Some(&on("procgen = false")), None).unwrap();
        web.dist = dir.clone();
        write_facts(&web).unwrap();
        let said: Vec<String> = holds(&dir).unwrap().lacks.into_iter().collect();
        assert_eq!(
            said,
            ["cave", "flight", "living", "music", "procgen", "rig-2d", "trail", "vehicle"]
        );

        std::fs::write(dir.join(PLAYER_FILE), "{\"format\": \"something-else\"}").unwrap();
        assert!(holds(&dir).is_err(), "another file of that name is refused");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
