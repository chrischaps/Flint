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
/// other package).
pub(super) fn plan(
    project: &Project,
    engine: &Path,
    own: &[&Package],
    player: &Features,
    cli: &Features,
    listed: &dyn Fn(&str) -> bool,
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
        for (name, features) in crate_features(p, player, cli, listed)? {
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
            deps.push_str(&format!(
                "{name} = {{ path = \"{}\", features = {features:?} }}\n",
                slashed(&dir)
            ));
            crate_lines.push(Crate {
                package: p.name.clone(),
                name,
                features,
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
    let files = vec![
        (
            "Cargo.toml",
            format!(
                "{MARK}{id} (#1562): the game's flint-player and\n\
                 # flint, with the packages its flint.toml lists. Gitignored.\n\
                 [package]\nname = \"{krate}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
                 publish = false\n\n[[bin]]\nname = \"{PLAYER}\"\npath = \"player.rs\"\n\n\
                 [[bin]]\nname = \"{CLI_BIN}\"\npath = \"flint.rs\"\n\n[lints]\nworkspace = true\n\n\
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
