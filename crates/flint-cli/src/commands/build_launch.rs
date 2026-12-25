//! A game's launcher (#1562, ADR 0137 decision 6): when a package the game
//! lists is the game's own (`packages/<name>/`, `tier = "game"`) and has
//! Rust, `flint build` writes `<engine>/launch/<id>/`, a crate of the
//! engine's workspace (the `launch/*` members glob, gitignored) whose bins
//! are the game's `flint-player` and `flint`: the stock list of the build's
//! features, then each game package's `player::PACKAGE` and
//! `cli::extensions()`, each crate's line turning on its parts and the
//! package's device and `[with]` features this build has (#1633). Cargo
//! runs in the engine, so its crates stay
//! compiled and its `.cargo/config.toml` applies (the 8 MB stack), and
//! `Cargo.lock` is put back byte for byte after, so a subtree stays clean.
//!
//! Only while cargo runs (#1608): after the build the launcher is parked in
//! the engine's target folder (`<target>/flint-launch/<id>/`, outside the
//! workspace) and moved back by the next, its files' times kept, so cargo
//! finds it compiled. The engine is left as the build found it: a launcher
//! left in `launch/` would join the lock of every cargo command run there,
//! which in a dev checkout a game's `--engine path` names is `git status`
//! noise, and `flint-arch-analyzer --check-book` would count it.
//!
//! Each game keeps its own binaries (#2216): the launcher's bins are named
//! for its crate, `flint-launch-<id>-player` and `-flint`, and after the
//! build they are copied to `<profile>/flint-games/<id>/` as `flint-player`
//! and `flint`, which the build's `binaries` name. Two games built from one
//! checkout each have their pair at once, and a stock build's `flint` in
//! the profile folder is never a launcher's.

use super::*;
use flint_core::package::Package;

/// The generated crate, worked out before anything is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Launch {
    /// `<engine>/launch/<id>`.
    pub dir: PathBuf,
    /// Its `[package] name`, `flint-launch-<id>`.
    pub krate: String,
    /// The game packages it builds in, by name.
    pub packages: Vec<String>,
    /// Each of their crates it depends on, with the features its line
    /// turns on (#1633).
    pub crates: Vec<Crate>,
    /// Each file, by its name in `dir`, and its text.
    pub files: Vec<(&'static str, String)>,
}

/// A game package's crate in the launcher's `[dependencies]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Crate {
    /// The package it is of.
    pub package: String,
    pub name: String,
    /// What its line turns on: its parts (`player`, `cli`), then the
    /// features its package's `[rust.devices]` names for a device this
    /// build has, then those of each `[with.<other>]` whose other package
    /// the build lists.
    pub features: Vec<String>,
    /// The folder its line names: its package's `crates/<name>/`, or the
    /// copy a source build wrote out of a game's own package (#2199).
    pub path: PathBuf,
}

/// The id a launcher is named by: the project's `[project] id`, else its
/// folder's name, in lowercase letters, digits and `-`.
fn id_of(project: &Project) -> String {
    let named = project.id.clone().unwrap_or_else(|| {
        let name = project.root.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    });
    let mut id = String::new();
    for c in named.chars() {
        match c.to_ascii_lowercase() {
            c if c.is_ascii_alphanumeric() => id.push(c),
            _ if !id.is_empty() && !id.ends_with('-') => id.push('-'),
            _ => {}
        }
    }
    let id = id.trim_end_matches('-');
    if id.is_empty() { "game" } else { id }.to_string()
}

/// A path as a manifest takes it: forward slashes.
fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// The launcher for `own`, the game packages with Rust the build lists;
/// `listed` says whether a package is in the build (a `[with]` part's
/// other package); `written` is each game package crate a source build
/// wrote out (#2199, [`super::sources::Sourced::crates`]), named in place
/// of its folder in the game's `packages/`.
pub(super) fn plan(
    project: &Project,
    engine: &Path,
    own: &[&Package],
    player: &Features,
    cli: &Features,
    listed: &dyn Fn(&str) -> bool,
    written: &BTreeMap<String, PathBuf>,
) -> Result<Launch> {
    let id = id_of(project);
    let krate = format!("flint-launch-{id}");
    let quoted = |f: &Features| -> String {
        let all: Vec<String> = f.all().iter().map(|f| format!("{f:?}")).collect();
        all.join(", ")
    };
    let mut deps = format!(
        "flint-player = {{ path = \"../../crates/{PLAYER}\", default-features = false, \
         features = [{}] }}\nflint-cli = {{ path = \"../../crates/{CLI}\", \
         default-features = false, features = [{}] }}\nanyhow = {{ workspace = true }}\n",
        quoted(player),
        quoted(cli)
    );
    let (mut players, mut commands) = (Vec::new(), String::new());
    let mut crate_lines = Vec::new();
    for p in own {
        for (name, features) in crate_features(p, player, cli, listed, true)? {
            let dir = normal(&p.dir().join("crates").join(&name));
            // A game's own crate outside the engine's folder inherits from
            // no workspace (ADR 0145 section 9); one from a source was
            // written out with nothing inherited
            if p.source.is_none() && dir.join("Cargo.toml").is_file() {
                super::sources::refuse_inheriting(&dir, engine, &p.file)?;
            }
            if !dir.join("Cargo.toml").is_file() {
                bail!(
                    "{}'s [rust] names `{name}`, and {} has no Cargo.toml: a package's crate \
                     is in its folder's crates/<crate>/",
                    project::shown(&p.file),
                    project::shown(&dir)
                );
            }
            // Its copy, pointed at a replaced package's (#2199)
            let dir = match written.get(&name) {
                Some(copy) if p.source.is_none() => normal(copy),
                _ => dir,
            };
            deps.push_str(&format!(
                "{name} = {{ path = \"{}\", features = {features:?} }}\n",
                slashed(&dir)
            ));
            crate_lines.push(Crate {
                package: p.name.clone(),
                name,
                features,
                path: dir,
            });
        }
        let lib = |c: &String| c.replace('-', "_");
        if let Some(c) = &p.player {
            players.push(format!("&::{}::player::PACKAGE", lib(c)));
        }
        if let Some(c) = &p.cli {
            commands.push_str(&format!(
                "    commands.extend(::{}::cli::extensions());\n",
                lib(c)
            ));
        }
    }
    let head = format!(
        "// Written by `flint build` for {id} (#1562); written again each build.\n\
         // The stock list of this build's features, then the game's own packages.\n"
    );
    // The call a game's own binary makes too (#1607)
    let list = format!(
        "    flint_player::packages::launch_with(&[{}]);\n",
        players.join(", ")
    );
    let [(player_bin, _), (cli_bin, _)] = bins_of(&krate);
    let files = vec![
        (
            "Cargo.toml",
            format!(
                "{MARK}{id} (#1562): the game's flint-player and\n\
                 # flint, with the packages its flint.toml lists. Gitignored.\n\
                 [package]\nname = \"{krate}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
                 publish = false\n\n[[bin]]\nname = \"{player_bin}\"\npath = \"player.rs\"\n\n\
                 [[bin]]\nname = \"{cli_bin}\"\npath = \"flint.rs\"\n\n[lints]\nworkspace = true\n\n\
                 [dependencies]\n{deps}"
            ),
        ),
        (
            "player.rs",
            format!(
                "{head}fn main() -> anyhow::Result<()> {{\n{list}    \
                 flint_player::packages::sweep_set_aside();\n    \
                 let cli = flint_player::PlayerCli::parse_launched();\n    \
                 flint_player::logging::init(&cli.args.log);\n    cli.run()\n}}\n"
            ),
        ),
        (
            "flint.rs",
            format!(
                "{head}fn main() -> std::process::ExitCode {{\n{list}    \
                 #[allow(unused_mut)]\n    let mut commands = Vec::new();\n{commands}    \
                 flint_cli::run_with(commands)\n}}\n"
            ),
        ),
    ];
    Ok(Launch {
        dir: dir_for(project, engine),
        krate,
        packages: own.iter().map(|p| p.name.clone()).collect(),
        crates: crate_lines,
        files,
    })
}

/// Each crate of `p` the launcher depends on, with what its line turns on
/// (#1633). An engine package's devices and parts with others are weak
/// lines in the launchers' features (`scripts/package-sync.py`); a game
/// package's crate is the generated launcher's own dependency, so they go
/// on its line, worked out here: a `[rust.devices]` line when the build
/// has that device (flint-player's option or flint-cli's: the launcher's
/// two bins are one cargo run, so a device either has is on for both), a
/// `[with.<other>]` line when the build lists `<other>`. A crate of the
/// package only such a line names joins the dependencies while it is on.
fn crate_features(
    p: &Package,
    player: &Features,
    cli: &Features,
    listed: &dyn Fn(&str) -> bool,
    cli_part: bool,
) -> Result<Vec<(String, Vec<String>)>> {
    let mut crates: Vec<(String, Vec<String>)> = Vec::new();
    let mut turn_on = |krate: &str, feature: &str| {
        let at = match crates.iter().position(|(c, _)| c == krate) {
            Some(at) => at,
            None => {
                crates.push((krate.to_string(), Vec::new()));
                crates.len() - 1
            }
        };
        let features = &mut crates[at].1;
        if !features.iter().any(|f| f == feature) {
            features.push(feature.to_string());
        }
    };
    for (part, krate) in [("player", &p.player), ("cli", &p.cli)] {
        if part == "cli" && !cli_part {
            continue;
        }
        if let Some(krate) = krate {
            turn_on(krate, part);
        }
    }
    let shown = project::shown(&p.file);
    let split = |entry: &str, table: &str| -> Result<(String, String)> {
        match entry.split_once('/') {
            Some((krate, feature))
                if !feature.is_empty()
                    && !feature.contains('/')
                    && p.provides.crates.iter().any(|c| c == krate) =>
            {
                Ok((krate.to_string(), feature.to_string()))
            }
            _ => bail!(
                "{shown}'s {table} names `{entry}`: write `crate/feature`, the crate one of \
                 its [provides] crates"
            ),
        }
    };
    let options: BTreeSet<&String> = [player, cli]
        .into_iter()
        .flat_map(|f| f.options.iter().chain(&f.without))
        .collect();
    for (device, entries) in &p.devices {
        if !options.contains(device) {
            let names: Vec<&str> = options.iter().map(|o| o.as_str()).collect();
            bail!(
                "{shown}'s [rust.devices] names `{device}`, which is no build option of \
                 {PLAYER} or {CLI}: they are {}",
                names.join(", ")
            );
        }
        let on = player.options.contains(device) || cli.options.contains(device);
        for entry in entries {
            let (krate, feature) = split(entry, &format!("[rust.devices] {device}"))?;
            if on {
                turn_on(&krate, &feature);
            }
        }
    }
    for (other, entries) in &p.with {
        for entry in entries {
            let (krate, feature) = split(entry, &format!("[with.{other}]"))?;
            if listed(other) {
                turn_on(&krate, &feature);
            }
        }
    }
    Ok(crates)
}

// ── The web launcher (#2197) ─────────────────────────────────────────

/// The folder name a game's web launcher takes beside its desktop one:
/// `<id>.web`, which no id (letters, digits and `-`) can spell.
const WEB_SUFFIX: &str = ".web";

/// The launcher `flint build --web` writes for `own`, the packages a
/// stock page can't hold (those from a source, and the game's own with
/// `[rust] player`): `<engine>/launch/<id>.web/`, a crate whose one bin is
/// the page's wasm, with its own `index.html` and `Trunk.toml`, each the
/// stock page's (`crates/flint-player/`) with its paths pointed there. Its
/// `main` registers the stock list of `player`'s features, then each of
/// `own`'s `player::PACKAGE`, then runs `flint_player::web_host::run`.
/// The CLI half of a package isn't the page's: only player parts, and a
/// device line only for a build option the player has (`cli_options` are
/// named so a manifest's `[rust.devices]` reads as on desktop). `written`
/// is [`plan`]'s: a game package's crate a source build wrote out (#2199),
/// named in place of its folder, so the page links the one copy the
/// desktop launcher links.
pub(super) fn plan_web(
    project: &Project,
    engine: &Path,
    own: &[&Package],
    player: &Features,
    cli_options: &[String],
    listed: &dyn Fn(&str) -> bool,
    written: &BTreeMap<String, PathBuf>,
) -> Result<Launch> {
    let id = id_of(project);
    let krate = format!("flint-web-launch-{id}");
    let bin = web_bin(project);
    let quoted: Vec<String> = player.all().iter().map(|f| format!("{f:?}")).collect();
    let mut deps = format!(
        "flint-player = {{ path = \"../../crates/{PLAYER}\", default-features = false, \
         features = [{}] }}\n",
        quoted.join(", ")
    );
    // The CLI's options are names here, never on: the page has no CLI
    let cli = Features {
        without: cli_options.to_vec(),
        ..Features::default()
    };
    let mut players = Vec::new();
    let mut crate_lines = Vec::new();
    for p in own.iter().filter(|p| p.player.is_some()) {
        for (name, features) in crate_features(p, player, &cli, listed, false)? {
            let dir = normal(&p.dir().join("crates").join(&name));
            if p.source.is_none() && dir.join("Cargo.toml").is_file() {
                super::sources::refuse_inheriting(&dir, engine, &p.file)?;
            }
            if !dir.join("Cargo.toml").is_file() {
                bail!(
                    "{}'s [rust] names `{name}`, and {} has no Cargo.toml: a package's crate \
                     is in its folder's crates/<crate>/",
                    project::shown(&p.file),
                    project::shown(&dir)
                );
            }
            // Its copy, pointed at a replaced package's (#2199)
            let dir = match written.get(&name) {
                Some(copy) if p.source.is_none() => normal(copy),
                _ => dir,
            };
            deps.push_str(&format!(
                "{name} = {{ path = \"{}\", features = {features:?} }}\n",
                slashed(&dir)
            ));
            crate_lines.push(Crate {
                package: p.name.clone(),
                name,
                features,
                path: dir,
            });
        }
        if let Some(c) = &p.player {
            players.push(format!("&::{}::player::PACKAGE", c.replace('-', "_")));
        }
    }
    let page = engine.join("crates").join(PLAYER);
    let files = vec![
        (
            "Cargo.toml",
            format!(
                "{MARK}{id}{WEB_SUFFIX} (#2197): the game's web player, the\n\
                 # stock page with the packages its flint.toml lists. Gitignored.\n\
                 [package]\nname = \"{krate}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
                 publish = false\n\n[[bin]]\nname = \"{bin}\"\npath = \"web.rs\"\n\n\
                 [lints]\nworkspace = true\n\n[dependencies]\n{deps}"
            ),
        ),
        (
            "web.rs",
            format!(
                "// Written by `flint build --web` for {id} (#2197); written again each build.\n\
                 // The stock list of this build's features, then the packages the stock\n\
                 // page can't hold, then the page.\n\n\
                 #[cfg(not(target_arch = \"wasm32\"))]\nfn main() {{\n    \
                 eprintln!(\"{bin} is a page: `flint build --web` builds it with trunk\");\n}}\n\n\
                 #[cfg(target_arch = \"wasm32\")]\nfn main() {{\n    \
                 flint_player::packages::launch_with(&[{}]);\n    \
                 flint_player::web_host::run();\n}}\n",
                players.join(", ")
            ),
        ),
        ("index.html", web_index(&page, &bin, &id)?),
        ("Trunk.toml", web_trunk(&page, &id)?),
    ];
    Ok(Launch {
        dir: web_dir_for(project, engine),
        krate,
        packages: own
            .iter()
            .filter(|p| p.player.is_some())
            .map(|p| p.name.clone())
            .collect(),
        crates: crate_lines,
        files,
    })
}

/// The web launcher's bin, which names the page's script and wasm:
/// `flint-web-<id>`, so it never shares cargo's output file with the
/// stock page's `flint-web`.
pub(super) fn web_bin(project: &Project) -> String {
    format!("flint-web-{}", id_of(project))
}

/// Where the game's web launcher goes: `<engine>/launch/<id>.web`.
pub(super) fn web_dir_for(project: &Project, engine: &Path) -> PathBuf {
    engine
        .join("launch")
        .join(format!("{}{WEB_SUFFIX}", id_of(project)))
}

/// Where it waits between builds, beside the desktop launcher's.
pub(super) fn web_parked_in(target: &Path, project: &Project) -> PathBuf {
    target
        .join("flint-launch")
        .join(format!("{}{WEB_SUFFIX}", id_of(project)))
}

/// The folder a page's own files are copied from, from a launcher two
/// folders under the engine: `crates/flint-player/` seen from `launch/<x>/`.
const PAGE_FROM_LAUNCHER: &str = "../../crates/flint-player/";

/// The stock page's `index.html` for the launcher: its bin is `bin`, and
/// each file trunk copies from beside it (`web/...`) is named from the
/// launcher's folder. The worklet's wasm is named from the engine already
/// (`../../target/...`), which the launcher, two folders down as the page
/// is, reaches the same. A page that names another file of its own is
/// refused, naming it, rather than built without it.
fn web_index(page: &Path, bin: &str, id: &str) -> Result<String> {
    let file = page.join("index.html");
    let text = std::fs::read_to_string(&file)
        .with_context(|| format!("reading the stock page {}", project::shown(&file)))?;
    const STOCK_BIN: &str = "data-bin=\"flint-web\"";
    if text.matches(STOCK_BIN).count() != 1 {
        bail!(
            "{} has no one `{STOCK_BIN}`: the web launcher names its own bin there",
            project::shown(&file)
        );
    }
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        let mut line = line.replace(STOCK_BIN, &format!("data-bin=\"{bin}\""));
        if line.contains("data-trunk") {
            if let Some(at) = line.find("href=\"") {
                let href = &line[at + 6..];
                if !href.starts_with("../../") && !href.starts_with("http") {
                    line.insert_str(at + 6, PAGE_FROM_LAUNCHER);
                }
            }
        }
        out.push_str(&line);
        if line
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("<!doctype")
        {
            out.push_str(&format!(
                "<!-- Written by `flint build --web` for {id} (#2197) from \
                 crates/flint-player/index.html, its files named from here. -->\n"
            ));
        }
    }
    Ok(out)
}

/// The stock page's `Trunk.toml`, as it is: its hook names the worklet's
/// paths from the engine (`../../`), the same from the launcher.
fn web_trunk(page: &Path, id: &str) -> Result<String> {
    let file = page.join("Trunk.toml");
    let text = std::fs::read_to_string(&file)
        .with_context(|| format!("reading {}", project::shown(&file)))?;
    Ok(format!(
        "# Written by `flint build --web` for {id} (#2197): crates/flint-player/Trunk.toml.\n\n\
         {text}"
    ))
}

/// Where the game's launcher goes: `<engine>/launch/<id>`.
pub(super) fn dir_for(project: &Project, engine: &Path) -> PathBuf {
    engine.join("launch").join(id_of(project))
}

/// Where the launcher for `project` waits between builds: the engine's
/// target folder, which no `members` glob reaches and git ignores.
pub(super) fn parked_in(target: &Path, project: &Project) -> PathBuf {
    target.join("flint-launch").join(id_of(project))
}

/// Move the launcher at `dir` to `parked`, out of the workspace. A rename
/// keeps each file's time; across volumes the files are copied with theirs.
pub(super) fn park(dir: &Path, parked: &Path) -> Result<()> {
    move_launcher(dir, parked).with_context(|| {
        format!(
            "parking the launcher {} out of the workspace",
            project::shown(dir)
        )
    })
}

/// Move a launcher parked by [`park`] back to `dir`, unless one is there
/// already (a build that stopped before parking): that one is newer.
pub(super) fn unpark(parked: &Path, dir: &Path) -> Result<()> {
    if !parked.is_dir() {
        return Ok(());
    }
    if dir.exists() {
        return std::fs::remove_dir_all(parked)
            .with_context(|| format!("removing {}", project::shown(parked)));
    }
    move_launcher(parked, dir)
        .with_context(|| format!("moving the launcher back to {}", project::shown(dir)))
}

/// `from`'s files to `to`, replacing it: a launcher's folder holds files only.
fn move_launcher(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.exists() {
        std::fs::remove_dir_all(to)?;
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let file = entry?.path();
        let into = to.join(file.file_name().unwrap_or_default());
        std::fs::copy(&file, &into)?;
        let modified = std::fs::metadata(&file)?.modified()?;
        std::fs::File::options()
            .write(true)
            .open(&into)?
            .set_modified(modified)?;
    }
    std::fs::remove_dir_all(from)
}

/// Take away the launcher an earlier build wrote at `dir`, once the game
/// lists no package with Rust: a member naming a crate that is gone would
/// fail every cargo command in the engine. Only a folder this command
/// wrote, by its manifest's first line.
pub(super) fn remove_stale(dir: &Path) -> Result<()> {
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap_or_default();
    if manifest.starts_with(MARK) {
        std::fs::remove_dir_all(dir)
            .with_context(|| format!("removing the old launcher {}", project::shown(dir)))?;
    }
    Ok(())
}

/// [`remove_stale`] when a crate the launcher names is gone (a game
/// package's folder deleted): until then every cargo command in the
/// engine fails, `cargo metadata --no-deps` too, which planning asks
/// first. A dry run takes it away as well.
pub(super) fn remove_broken(dir: &Path) -> Result<()> {
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap_or_default();
    let gone = manifest
        .lines()
        .filter_map(|line| line.split_once("{ path = \"")?.1.split_once('"'))
        .any(|(path, _)| !dir.join(path).join("Cargo.toml").is_file());
    if gone {
        remove_stale(dir)?;
    }
    Ok(())
}

/// How a launcher's manifest begins.
const MARK: &str = "# Written by `flint build` for ";
#[cfg(test)]
pub(super) const MARK_FOR_TESTS: &str = MARK;

// ── Each game's own binaries (#2216) ─────────────────────────────────
//
// A launcher's bins were named `flint` and `flint-player`, so every game's
// launcher wrote the same two files in the engine's target folder, and on
// Windows cargo names a bin in `deps/` without a hash too. The last game
// built owned them; a game whose launcher was fresh kept another's, and
// #2174 had to touch its sources to make cargo link it again. Now each
// launcher's bins carry its crate's name, so no two games (and no stock
// build) write one file, and cargo's own freshness is right again. What a
// game runs is still `flint` and `flint-player`: after the build they are
// copied to `<profile>/flint-games/<id>/` under those names, so the
// binary's name, the `.old` copies it sweeps and every message naming it
// read as before, and each game built from one checkout keeps its pair.

/// The launcher crate `krate`'s two bin targets, each with the name its
/// game's copy takes: `<krate>-player` as `flint-player`, `<krate>-flint`
/// as `flint`. The suffixes differ, so no id's bin is another id's.
pub(super) fn bins_of(krate: &str) -> [(String, &'static str); 2] {
    [
        (format!("{krate}-player"), PLAYER),
        (format!("{krate}-flint"), CLI_BIN),
    ]
}

/// Where the game's own `flint` and `flint-player` go: `out` (the target
/// folder's profile, `--target`'s triple included) `/flint-games/<id>`.
pub(super) fn kept_in(out: &Path, project: &Project) -> PathBuf {
    out.join(KEPT).join(id_of(project))
}

/// The folder in a profile holding each game's binaries.
const KEPT: &str = "flint-games";

/// After a build, each of `bins` (what cargo linked, where the game's copy
/// goes) copied to its place: only when its length or time differs from
/// the copy's, so a build that linked nothing copies nothing. The copy
/// takes the linked file's time. A copy being replaced is set aside first
/// on Windows (a game's `flint-player` may be open), where the next start
/// of the new one deletes it; elsewhere the new file is renamed over it.
pub(super) fn keep(bins: &[(PathBuf, PathBuf)]) -> Result<()> {
    for (linked, kept) in bins {
        let from = std::fs::metadata(linked)
            .with_context(|| format!("reading {}, which cargo linked", project::shown(linked)))?;
        let modified = from.modified()?;
        if let Ok(to) = std::fs::metadata(kept) {
            if to.len() == from.len() && to.modified().ok() == Some(modified) {
                continue;
            }
        }
        let dir = kept.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir).with_context(|| format!("making {}", project::shown(dir)))?;
        let name = kept.file_name().unwrap_or_default().to_string_lossy();
        let fresh = dir.join(format!("{name}.new"));
        std::fs::copy(linked, &fresh).with_context(|| {
            format!(
                "copying {} to {}",
                project::shown(linked),
                project::shown(&fresh)
            )
        })?;
        std::fs::File::options()
            .write(true)
            .open(&fresh)
            .and_then(|f| f.set_modified(modified))
            .with_context(|| format!("dating {}", project::shown(&fresh)))?;
        if cfg!(windows) && kept.exists() {
            super::set_aside(kept)?;
        }
        std::fs::rename(&fresh, kept).with_context(|| {
            format!(
                "moving {} to {}",
                project::shown(&fresh),
                project::shown(kept)
            )
        })?;
    }
    Ok(())
}

/// Take away a game's kept binaries once its build has no launcher (its
/// list lost its last package with Rust): its pair is the stock one in the
/// profile folder again, and an old pair left here would answer as the
/// game's. A copy still running stays, for the next build to take.
pub(super) fn forget_kept(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

/// A package a launcher's manifest reaches outside the engine, by path:
/// a game's own package or a fetched one's written-out copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Reached {
    pub name: String,
    /// Its `package.toml`'s version.
    pub version: String,
    /// The folder holding that `package.toml`.
    pub folder: PathBuf,
    /// Each of its crates the launcher reaches, with its Cargo version.
    pub crates: BTreeMap<String, String>,
}

/// Every package the launcher manifest `text` (in `dir`) reaches outside
/// `engine`: its path dependencies, and theirs, each crate's package the
/// folder two above it (`<package>/crates/<crate>`) that holds a
/// `package.toml`.
pub(super) fn reached(text: &str, dir: &Path, engine: &Path) -> Vec<Reached> {
    let engine = super::sources::plain(engine);
    let mut out: Vec<Reached> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut queue = vec![(text.to_string(), dir.to_path_buf())];
    while let Some((text, dir)) = queue.pop() {
        let Ok(manifest) = text.parse::<toml::Table>() else {
            continue;
        };
        let mut tables: Vec<&toml::Table> = Vec::new();
        if let Some(t) = manifest.get("dependencies").and_then(|d| d.as_table()) {
            tables.push(t);
        }
        for target in manifest
            .get("target")
            .and_then(|t| t.as_table())
            .into_iter()
        {
            for (_, cfg) in target {
                if let Some(t) = cfg.get("dependencies").and_then(|d| d.as_table()) {
                    tables.push(t);
                }
            }
        }
        for dep in tables.into_iter().flat_map(|t| t.values()) {
            let Some(path) = dep.get("path").and_then(|p| p.as_str()) else {
                continue;
            };
            let krate = super::sources::plain(&dir.join(path));
            if krate.starts_with(&engine) || !seen.insert(krate.clone()) {
                continue;
            }
            let Ok(crate_text) = std::fs::read_to_string(krate.join("Cargo.toml")) else {
                continue;
            };
            let crate_toml = crate_text.parse::<toml::Table>().unwrap_or_default();
            let field = |t: &toml::Table, table: &str, key: &str| {
                t.get(table)
                    .and_then(|p| p.get(key))
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            };
            let folder = krate.parent().and_then(Path::parent).map(Path::to_path_buf);
            let package = folder.as_ref().and_then(|f| {
                let text = std::fs::read_to_string(f.join("package.toml")).ok()?;
                let t = text.parse::<toml::Table>().ok()?;
                Some((
                    field(&t, "package", "name")?,
                    field(&t, "package", "version")?,
                ))
            });
            if let (Some(folder), Some((name, version))) = (folder, package) {
                let crate_name = field(&crate_toml, "package", "name").unwrap_or_default();
                let crate_version = field(&crate_toml, "package", "version").unwrap_or_default();
                match out.iter_mut().find(|r| r.folder == folder) {
                    Some(r) => {
                        r.crates.insert(crate_name, crate_version);
                    }
                    None => out.push(Reached {
                        name,
                        version,
                        folder,
                        crates: BTreeMap::from([(crate_name, crate_version)]),
                    }),
                }
            }
            queue.push((crate_text, krate));
        }
    }
    out.sort_by(|a, b| (&a.name, &a.folder).cmp(&(&b.name, &b.folder)));
    out
}

/// A package folder's files as its package wrote them: a crate's
/// `Cargo.toml` written out for this engine (`Cargo.toml.orig` beside it)
/// read as the original, since the written one names the game's own paths.
fn original_files(folder: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut files = super::sources::folder_files(folder)?;
    let origs: Vec<String> = files
        .keys()
        .filter(|k| k.ends_with("Cargo.toml.orig"))
        .cloned()
        .collect();
    for orig in origs {
        if let Some(bytes) = files.remove(&orig) {
            files.insert(orig.trim_end_matches(".orig").to_string(), bytes);
        }
    }
    Ok(files)
}

/// Refuse, before cargo, a build whose launcher would share the workspace
/// with another game's launcher left in `launch/` (a build that stopped
/// before parking it, or one moved back by hand) holding the same package
/// at the same version from another folder (ADR 0145 section 9, #2174).
/// Two versions share one `Cargo.lock`; one version from two folders is
/// either two sets of files under one number, or one crate version cargo
/// can write to the lock once (`package collision in the lockfile`, which
/// names neither game nor fix).
pub(super) fn refuse_clashes(launch: &Launch, engine: &Path) -> Result<()> {
    let Some((_, text)) = launch.files.iter().find(|(n, _)| *n == "Cargo.toml") else {
        return Ok(());
    };
    let ours = reached(text, &launch.dir, engine);
    if ours.is_empty() {
        return Ok(());
    }
    let Some(launch_root) = launch.dir.parent() else {
        return Ok(());
    };
    let Ok(entries) = std::fs::read_dir(launch_root) else {
        return Ok(());
    };
    let mut others: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir() && super::sources::plain(p) != super::sources::plain(&launch.dir))
        .collect();
    others.sort();
    for other in others {
        let text = std::fs::read_to_string(other.join("Cargo.toml")).unwrap_or_default();
        if !text.starts_with(MARK) {
            continue;
        }
        let id = other.file_name().unwrap_or_default().to_string_lossy();
        for theirs in reached(&text, &other, engine) {
            let Some(mine) = ours
                .iter()
                .find(|m| m.name == theirs.name && m.version == theirs.version)
            else {
                continue;
            };
            if mine.folder == theirs.folder {
                continue;
            }
            let take_out = format!(
                "take {} out of the workspace (a `flint build` of that game parks it when it \
                 finishes; deleting the folder is safe too)",
                project::shown(&other)
            );
            if original_files(&mine.folder)? != original_files(&theirs.folder)? {
                bail!(
                    "{} {} is in two folders with different files: {} (this game's) and {} \
                     (game `{id}`'s, whose launcher {} is in the engine's workspace beside this \
                     one). Bump the version in one of them, so the build can tell them apart, or \
                     {take_out}",
                    mine.name,
                    mine.version,
                    project::shown(&mine.folder),
                    project::shown(&theirs.folder),
                    project::shown(&other)
                );
            }
            let same: Vec<&String> = mine
                .crates
                .iter()
                .filter(|(c, v)| theirs.crates.get(*c) == Some(*v))
                .map(|(c, _)| c)
                .collect();
            if !same.is_empty() {
                let names: Vec<String> = same
                    .iter()
                    .map(|c| format!("{c} {}", mine.crates[*c]))
                    .collect();
                bail!(
                    "{} {} is in two folders at once: {} (this game's) and {} (game `{id}`'s, \
                     whose launcher {} is in the engine's workspace beside this one). Their \
                     files are the same, but cargo writes {} to the lock once, from one folder: \
                     {take_out}",
                    mine.name,
                    mine.version,
                    project::shown(&mine.folder),
                    project::shown(&theirs.folder),
                    project::shown(&other),
                    names.join(" and ")
                );
            }
        }
    }
    Ok(())
}

/// Write the launcher's files that differ from what is there.
pub(super) fn write(launch: &Launch) -> Result<()> {
    std::fs::create_dir_all(&launch.dir)
        .with_context(|| format!("creating {}", project::shown(&launch.dir)))?;
    for (name, text) in &launch.files {
        let file = launch.dir.join(name);
        if std::fs::read_to_string(&file).ok().as_deref() != Some(text) {
            std::fs::write(&file, text)
                .with_context(|| format!("writing {}", project::shown(&file)))?;
        }
    }
    Ok(())
}

/// A launcher's cargo run that failed, with Flint's words on top when the
/// cause is the engine's `Cargo.lock` (#2384): a game package's dependency
/// wants a newer version of a crate the lock holds for an engine crate.
/// Cargo's own words name the crates but not whose lock it is, and the
/// game can't move it: the build puts the lock back after. Asked of `cargo
/// metadata` in the engine only once the run has failed, while the
/// launcher is still a member, so a build that passes costs nothing.
pub(super) fn explain_failure(failed: anyhow::Error, engine: &Path) -> anyhow::Error {
    let said = Command::new(super::cargo())
        .args(["metadata", "--format-version", "1"])
        .current_dir(engine)
        .env("CARGO_TERM_COLOR", "never")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output();
    match said {
        Ok(out) if !out.status.success() => {
            match lock_conflict(&String::from_utf8_lossy(&out.stderr), engine) {
                Some(words) => failed.context(words),
                None => failed,
            }
        }
        _ => failed,
    }
}

/// Flint's words for cargo's "failed to select a version" when what holds
/// the crate back is a version selected before: the lock's. None for any
/// other error.
fn lock_conflict(cargo_said: &str, engine: &Path) -> Option<String> {
    let lines: Vec<&str> = cargo_said.lines().map(str::trim).collect();
    let quoted = |line: &str, after: &str| -> Option<String> {
        let rest = &line[line.find(after)? + after.len()..];
        let named = &rest[..rest.find('`')?];
        // A path package is `name v0.1.0 (<its folder>)`: the folder is noise
        Some(named.split(" (").next().unwrap_or(named).to_string())
    };
    let first = lines
        .iter()
        .position(|l| l.contains("failed to select a version for `"))?;
    let krate = quoted(lines[first], "failed to select a version for `")?;
    let wanted_at = first
        + lines[first..]
            .iter()
            .position(|l| l.starts_with("versions that meet the requirements `"))?;
    let wanted = quoted(lines[wanted_at], "versions that meet the requirements `")?;
    // The chain from the crate that asks up to the launcher
    let chain = &lines[first + 1..wanted_at];
    let asker = chain
        .iter()
        .find_map(|l| quoted(l, "required by package `"))?;
    let brought_by = chain
        .iter()
        .filter_map(|l| quoted(l, "of package `"))
        .filter(|p| !p.starts_with("flint-launch-"))
        .last();
    let held_at = wanted_at
        + lines[wanted_at..]
            .iter()
            .position(|l| l.starts_with("previously selected package `"))?;
    let held = quoted(lines[held_at], "previously selected package `")?;
    let holder = lines[held_at + 1..]
        .iter()
        .take_while(|l| l.starts_with("..."))
        .find_map(|l| quoted(l, "of package `"));
    let held_version = held
        .rsplit(' ')
        .next()
        .unwrap_or(&held)
        .trim_start_matches('v');
    let asker_name = asker.split(' ').next().unwrap_or(&asker);
    let through = match brought_by {
        Some(p) if p != asker => format!(", which {p} brings,"),
        _ => String::new(),
    };
    let held_for = holder.map(|h| format!(" for {h}")).unwrap_or_default();
    Some(format!(
        "{asker}{through} wants {krate} {wanted}, and the engine's Cargo.lock holds {held}{held_for}. \
         That lock is the engine's: flint build puts it back after every build, so the game can't \
         move it. Move it in the engine, where the crate holding it allows a newer one: `cargo \
         update -p {krate}` in {}, then commit the lock there; or take a version of {asker_name} \
         that takes {krate} {held_version}",
        project::shown(engine)
    ))
}

#[cfg(test)]
mod lock_conflict_tests {
    use super::*;

    /// Cargo's words from #2384: a game package's tokio wants mio ^1.2,
    /// and the engine's lock holds mio 1.1.1 for notify.
    const MIO: &str = "    Updating crates.io index
error: failed to select a version for `mio`.
    ... required by package `tokio v1.54.1`
    ... which satisfies dependency `tokio = \"^1\"` (locked to 1.54.1) of package `net-package v0.1.0 (C:\\ski\\packages\\net\\crates\\net-package)`
    ... which satisfies path dependency `net-package` of package `flint-launch-ski v0.1.0 (C:\\ski\\engine\\launch\\ski)`
versions that meet the requirements `^1.2.0` are: 1.2.6, 1.2.5, 1.2.4

all possible versions conflict with previously selected packages.

  previously selected package `mio v1.1.1`
    ... which satisfies dependency `mio = \"^1.0\"` (locked to 1.1.1) of package `notify v7.0.0`
    ... which satisfies dependency `notify = \"^7\"` of package `flint-cli v0.1.0 (C:\\ski\\engine\\crates\\flint-cli)`

failed to select a version for `mio` which could resolve this conflict
";

    #[test]
    fn a_crate_the_engines_lock_holds_back_is_named_with_whose_lock_it_is() {
        let words = lock_conflict(MIO, Path::new("engine")).expect("a lock conflict");
        for part in [
            "tokio v1.54.1, which net-package v0.1.0",
            "wants mio ^1.2.0",
            "the engine's Cargo.lock holds mio v1.1.1 for notify v7.0.0",
            "`cargo update -p mio` in engine",
            "a version of tokio that takes mio 1.1.1",
        ] {
            assert!(words.contains(part), "{part:?} not in {words}");
        }
        assert!(!words.contains("flint-launch"), "{words}");
    }

    #[test]
    fn a_direct_dependency_is_not_said_twice() {
        let direct = MIO
            .replace("required by package `tokio v1.54.1`", "required by package `net-package v0.1.0`")
            .replace(
                "    ... which satisfies dependency `tokio = \"^1\"` (locked to 1.54.1) of package `net-package v0.1.0 (C:\\ski\\packages\\net\\crates\\net-package)`\n",
                "",
            );
        let words = lock_conflict(&direct, Path::new("engine")).unwrap();
        assert!(
            words.starts_with("net-package v0.1.0 wants mio ^1.2.0"),
            "{words}"
        );
    }

    #[test]
    fn any_other_failure_keeps_cargos_words_alone() {
        assert_eq!(
            lock_conflict("error[E0425]: cannot find value `x`", Path::new("e")),
            None
        );
        // A missing feature also fails to select a version, with nothing selected before
        let feature =
            "error: failed to select a version for `tokio`.\n    ... required by package \
                       `a v0.1.0`\nversions that meet the requirements `^1` are: 1.54.1\n\nthe \
                       package `a` depends on `tokio`, with features: `nett` but `tokio` does not \
                       have these features.\n";
        assert_eq!(lock_conflict(feature, Path::new("e")), None);
    }
}

#[cfg(test)]
mod clash_tests {
    use super::*;

    /// A written-out package in `root`: `package.toml` at `version`, one
    /// crate at `cargo_version` whose `src/lib.rs` is `lib`, its original
    /// manifest the same in every case. Returns the crate's folder.
    fn package(root: &Path, version: &str, cargo_version: &str, lib: &str) -> PathBuf {
        let folder = root.join(format!(".flint/packages/toy-{version}"));
        let krate = folder.join("crates/flint-toy");
        std::fs::create_dir_all(krate.join("src")).unwrap();
        std::fs::write(
            folder.join("package.toml"),
            format!("[package]\nname = \"toy\"\nversion = \"{version}\"\n"),
        )
        .unwrap();
        // Written out: its own Cargo version, the engine's crates by path
        std::fs::write(
            krate.join("Cargo.toml"),
            format!(
                "[package]\nname = \"flint-toy\"\nversion = \"{cargo_version}\"\n\n\
                 [dependencies]\nflint-core = {{ path = \"{}\" }}\n",
                slashed(&root.join("../engine/crates/flint-core"))
            ),
        )
        .unwrap();
        std::fs::write(
            krate.join("Cargo.toml.orig"),
            "[package]\nname = \"flint-toy\"\nversion.workspace = true\n",
        )
        .unwrap();
        std::fs::write(krate.join("src/lib.rs"), lib).unwrap();
        krate
    }

    fn launcher_text(id: &str, krate: &Path) -> String {
        format!(
            "{MARK}{id} (#1562): test.\n[package]\nname = \"flint-launch-{id}\"\n\n\
             [dependencies]\nflint-player = {{ path = \"../../crates/flint-player\" }}\n\
             flint-toy = {{ path = \"{}\", features = [\"player\"] }}\n",
            slashed(krate)
        )
    }

    /// Game `a`'s launcher left in `launch/a`, holding toy 0.1.0 from its
    /// tag; game `c`'s launch, toy at `version` from its own folder.
    fn case(name: &str, version: &str, cargo_version: &str, lib: &str) -> Result<()> {
        let tmp = std::env::temp_dir()
            .join(format!("flint-launch-clash-{}", std::process::id()))
            .join(name);
        let _ = std::fs::remove_dir_all(&tmp);
        let engine = tmp.join("engine");
        std::fs::create_dir_all(engine.join("crates/flint-core")).unwrap();
        let a = package(
            &tmp.join("a"),
            "0.1.0",
            "0.1.0+gaaaaaaaaaaaa",
            "pub fn a() {}\n",
        );
        std::fs::create_dir_all(engine.join("launch/a")).unwrap();
        std::fs::write(engine.join("launch/a/Cargo.toml"), launcher_text("a", &a)).unwrap();
        let c = package(&tmp.join("c"), version, cargo_version, lib);
        let launch = Launch {
            dir: engine.join("launch/c"),
            krate: "flint-launch-c".into(),
            packages: vec!["toy".into()],
            crates: Vec::new(),
            files: vec![("Cargo.toml", launcher_text("c", &c))],
        };
        let got = refuse_clashes(&launch, &engine);
        let _ = std::fs::remove_dir_all(&tmp);
        got
    }

    /// #2174: with another game's launcher in the workspace, two versions
    /// pass (one lock holds both), and one version from two folders is
    /// refused in Flint's words: other files, or the same crate version
    /// cargo can write to the lock once.
    #[test]
    fn another_launcher_with_one_version_from_another_folder_is_refused_naming_both() {
        case(
            "two_versions",
            "0.2.0",
            "0.2.0+gbbbbbbbbbbbb",
            "pub fn c() {}\n",
        )
        .unwrap();
        let e = case(
            "other_files",
            "0.1.0",
            "0.1.0+pcccccccccccc",
            "pub fn c() {}\n",
        )
        .unwrap_err()
        .to_string();
        assert!(
            e.contains("toy 0.1.0 is in two folders with different files"),
            "{e}"
        );
        assert!(e.contains("game `a`'s") && e.contains("launch/a"), "{e}");
        assert!(
            e.contains("/c/.flint/packages/toy-0.1.0") && e.contains("/a/.flint/"),
            "{e}"
        );
        assert!(e.contains("Bump the version"), "{e}");
        let e = case(
            "same_tag",
            "0.1.0",
            "0.1.0+gaaaaaaaaaaaa",
            "pub fn a() {}\n",
        )
        .unwrap_err()
        .to_string();
        assert!(
            e.contains("flint-toy 0.1.0+gaaaaaaaaaaaa to the lock once"),
            "{e}"
        );
        assert!(e.contains("out of the workspace"), "{e}");
        // The same files at another Cargo version: cargo holds both
        case(
            "same_files",
            "0.1.0",
            "0.1.0+pdddddddddddd",
            "pub fn a() {}\n",
        )
        .unwrap();
    }

    /// #2216: each launcher's bins are named for its crate, so no two ids
    /// (and no stock build) link one file, whatever the ids are spelled.
    #[test]
    fn no_two_launchers_link_a_binary_of_one_name() {
        let ids = ["a", "b", "a-player", "a-flint", "player", "flint", "game"];
        let mut names = BTreeSet::new();
        for id in ids {
            let krate = format!("flint-launch-{id}");
            let [(player, as_player), (cli, as_cli)] = bins_of(&krate);
            assert_eq!((as_player, as_cli), (PLAYER, CLI_BIN));
            for name in [player, cli] {
                assert!(name != PLAYER && name != CLI_BIN, "{name}");
                assert!(names.insert(name.clone()), "{name} twice");
            }
        }
    }

    /// #2216: the game's copies take the linked binaries' bytes and time;
    /// a build that linked nothing copies nothing, and one that linked
    /// anew replaces the copy (set aside first on Windows, where it may be
    /// running).
    #[test]
    fn a_games_binaries_are_copied_to_its_own_folder_when_they_change() {
        let tmp = std::env::temp_dir().join(format!("flint-launch-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let debug = tmp.join("target/debug");
        std::fs::create_dir_all(&debug).unwrap();
        let kept = debug.join(KEPT).join("a");
        let exe = |name: &str| format!("{name}{}", if cfg!(windows) { ".exe" } else { "" });
        let bins = vec![
            (
                debug.join(exe("flint-launch-a-flint")),
                kept.join(exe("flint")),
            ),
            (
                debug.join(exe("flint-launch-a-player")),
                kept.join(exe("flint-player")),
            ),
        ];
        let linked_at =
            |secs: u64| std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        let link = |text: &str, secs: u64| {
            for (linked, _) in &bins {
                std::fs::write(linked, text).unwrap();
                let f = std::fs::File::options().write(true).open(linked).unwrap();
                f.set_modified(linked_at(secs)).unwrap();
            }
        };
        let read = |p: &Path| std::fs::read_to_string(p).unwrap();

        link("game a's", 1_000_000);
        keep(&bins).unwrap();
        for (linked, copy) in &bins {
            assert_eq!(read(copy), read(linked));
            let t = std::fs::metadata(copy).unwrap().modified().unwrap();
            assert_eq!(t, linked_at(1_000_000), "the copy keeps the link's time");
        }
        // Nothing linked since: the copy is left as it is (a stand-in with
        // the same length and time shows it wasn't written)
        let (_, copy) = &bins[0];
        std::fs::write(copy, "game A's").unwrap();
        std::fs::File::options()
            .write(true)
            .open(copy)
            .unwrap()
            .set_modified(linked_at(1_000_000))
            .unwrap();
        keep(&bins).unwrap();
        assert_eq!(read(copy), "game A's", "an unchanged build copies nothing");
        // Linked anew: replaced
        link("game a's, again", 2_000_000);
        keep(&bins).unwrap();
        assert_eq!(read(copy), "game a's, again");
        let aside = flint_player::packages::set_aside_name(copy);
        let set_aside = aside.exists();
        let leftovers: Vec<String> = std::fs::read_dir(&kept)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".new"))
            .collect();
        forget_kept(&kept);
        let gone = !kept.exists();
        let _ = std::fs::remove_dir_all(&tmp);
        assert_eq!(set_aside, cfg!(windows), "{}", aside.display());
        assert!(leftovers.is_empty(), "{leftovers:?}");
        assert!(gone, "forget_kept takes the game's folder away");
    }

    #[test]
    fn a_launcher_reaches_its_packages_outside_the_engine_only() {
        let tmp = std::env::temp_dir().join(format!("flint-launch-reach-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let engine = tmp.join("engine");
        std::fs::create_dir_all(engine.join("crates/flint-core")).unwrap();
        let a = package(&tmp.join("a"), "0.1.0", "0.1.0+gaaaaaaaaaaaa", "\n");
        let got = reached(&launcher_text("a", &a), &engine.join("launch/a"), &engine);
        let _ = std::fs::remove_dir_all(&tmp);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            (got[0].name.as_str(), got[0].version.as_str()),
            ("toy", "0.1.0")
        );
        assert_eq!(
            got[0].crates,
            BTreeMap::from([("flint-toy".to_string(), "0.1.0+gaaaaaaaaaaaa".to_string())])
        );
    }
}
