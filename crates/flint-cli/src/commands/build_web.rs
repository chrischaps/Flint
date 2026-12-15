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
//! **What can't reach the web yet.** A game's own package with Rust for the
//! player (`[rust] player`, #1562) is built into a launcher crate of the
//! game's, which has no page for trunk: refused, naming it. A game's own
//! binary crate (#1532) is the desktop's alone.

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
}

/// The web player for the packages in `on` (`None`: every package), from the
/// engine at `engine`, with the game's own packages at `game_packages`.
pub(crate) fn plan(
    engine: &Path,
    on: Option<&BTreeSet<String>>,
    game_packages: Option<&Path>,
) -> Result<WebPlan> {
    plan_without(engine, on, game_packages, &[])
}

/// [`plan`], leaving out the build options `without` names (#1531): checked
/// against both launchers' options, as the desktop build checks them (so a
/// `dialogs` that flint.toml names for flint is no mistake here), and taken
/// out of the player's. A player missing an option never lands in the
/// every-package folder, which `flint export web` builds with all of them.
pub(super) fn plan_without(
    engine: &Path,
    on: Option<&BTreeSet<String>>,
    game_packages: Option<&Path>,
    without: &[Without],
) -> Result<WebPlan> {
    let packages = Packages::read_with_game(
        &engine.join(flint_core::package::PACKAGES_DIR),
        game_packages,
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
        if p.tier == Tier::Game && p.player.is_some() {
            bail!(
                "{} is a game's own package with Rust for the player ([rust] player), which \
                 `flint build` builds into a launcher crate of the game's; the web player is \
                 flint-player's own page and can't hold it yet",
                project::shown(&p.file)
            );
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
    if !without.is_empty() {
        let cli_toml = cargo_toml(&engine.join("crates").join(CLI))?;
        let mut cli = Features {
            options: build_options(&cli_toml, &package_features),
            ..Features::default()
        };
        leave_out_options(without, &mut features, &mut cli, &packages)?;
    }
    let every = lacks.is_empty();
    let dist = target_dir(engine).join(if every && features.without.is_empty() {
        EVERY.to_string()
    } else {
        format!("{EVERY}-{}", key(&features))
    });
    let mut args: Vec<String> = [
        "build",
        "--release",
        "--cargo-profile",
        "web-release",
        "--no-default-features",
    ]
    .map(String::from)
    .to_vec();
    let all = features.all();
    if !all.is_empty() {
        args.push("--features".into());
        args.push(all.join(","));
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
        dir,
        dist,
    })
}

/// A short name for a feature set: FNV-1a over the sorted features, as hex.
/// The same features, the same folder, on any machine.
fn key(features: &Features) -> String {
    let mut all = features.all();
    all.sort();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in all.join(",").bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{:08x}", hash >> 32)
}

/// Run trunk for `plan`, then write `player.json` beside the page.
pub(crate) fn build(plan: &WebPlan) -> Result<()> {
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
    let facts = json!({
        "format": FORMAT,
        "packages": plan.packages,
        "every_package": plan.every,
        "lacks": plan.lacks,
        "features": plan.features.all(),
    });
    let file = plan.dist.join(PLAYER_FILE);
    std::fs::write(&file, serde_json::to_string_pretty(&facts)? + "\n")
        .with_context(|| format!("writing {}", project::shown(&file)))
}

/// The packages a web player's folder says it lacks: none for every
/// package (a `player.json` that says so, or none at all: a plain `trunk
/// build` has every package).
pub(crate) fn lacks(dir: &Path) -> Result<BTreeSet<String>> {
    let file = dir.join(PLAYER_FILE);
    let Ok(text) = std::fs::read_to_string(&file) else {
        return Ok(BTreeSet::new());
    };
    let facts: Value =
        serde_json::from_str(&text).with_context(|| format!("reading {}", file.display()))?;
    if facts["format"] != FORMAT {
        bail!("{} isn't a web player's {PLAYER_FILE}", file.display());
    }
    Ok(strs(&facts["lacks"]).map(str::to_string).collect())
}

/// `args` after `trunk`, as one would type it.
pub(crate) fn trunk_line(args: &[String]) -> String {
    command_line(args).replacen("cargo", "trunk", 1)
}

/// Refuse a game whose list takes a package from a source (#2171): its
/// crates build only into the desktop launcher `flint build` writes, and
/// the web player's page has no launcher yet, so a web build would play the
/// carried copy (or none) in its place.
pub(crate) fn refuse_sources(
    root: &Path,
    list: Option<&flint_core::package::PackageList>,
) -> Result<()> {
    use flint_core::package::Wanted;
    let mut named: Vec<String> = list
        .map(|l| {
            l.entries
                .iter()
                .filter(|e| matches!(e.wanted, Wanted::Source(_)))
                .map(|e| e.name.clone())
                .collect()
        })
        .unwrap_or_default();
    for p in flint_core::package::source::fetched_in(root).packages {
        if !p.for_cargo_only() && !named.contains(&p.name) {
            named.push(p.name);
        }
    }
    if named.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = named.iter().map(|n| format!("`{n}`")).collect();
    bail!(
        "{} comes from a package source, which builds only into the desktop launcher `flint          build` writes (#2171): the web player has no launcher for it yet. Build the desktop          binaries, or list the engine's copy",
        names.join(", ")
    )
}

// ── `flint build --web` ──────────────────────────────────────────────

pub(super) fn run(
    project: &Project,
    engine: PathBuf,
    engine_from: &'static str,
    args: &BuildArgs,
) -> Result<()> {
    let game_packages = project::game_packages_beside(&project.root.join("schemas"));
    let packages = Packages::read_with_game(
        &engine.join(flint_core::package::PACKAGES_DIR),
        game_packages.as_deref(),
    );
    let in_use = match &project.packages {
        Some(list) => Some(InUse::resolve(list, &packages).map_err(|problems| {
            let lines: Vec<String> = problems.iter().map(|d| d.one_line()).collect();
            anyhow::anyhow!("[packages] doesn't resolve:\n  {}", lines.join("\n  "))
        })?),
        None => None,
    };
    refuse_sources(&project.root, project.packages.as_ref())?;
    let without = without(project, args);
    let web = plan_without(
        &engine,
        in_use.as_ref().map(|u| &u.on),
        game_packages.as_deref(),
        &without,
    )?;
    let text = plan_text(project, &engine, engine_from, in_use.as_ref(), &web);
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
            ["procgen", "cave", "flight", "living", "music", "rig-2d", "vehicle"]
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
            lacks(&dir).unwrap().is_empty(),
            "no player.json: every package"
        );

        let mut web = plan(&built_from(), Some(&on("procgen = false")), None).unwrap();
        web.dist = dir.clone();
        write_facts(&web).unwrap();
        let said: Vec<String> = lacks(&dir).unwrap().into_iter().collect();
        assert_eq!(
            said,
            ["cave", "flight", "living", "music", "procgen", "rig-2d", "vehicle"]
        );

        std::fs::write(dir.join(PLAYER_FILE), "{\"format\": \"something-else\"}").unwrap();
        assert!(lacks(&dir).is_err(), "another file of that name is refused");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
