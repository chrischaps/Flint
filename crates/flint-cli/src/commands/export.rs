//! `flint export web`: any Flint game as a folder a static server can
//! serve (#106, epic #94).
//!
//! ```bash
//! flint export web flint-examples/             # flint-examples/dist/web: index.html, the player, games/demo/
//! flint export web ../Float --out site         # into site/, beside any game already exported there
//! flint export web . --player play-dist        # a player trunk already built, instead of building one
//! flint export web . --meta title="My Game" --meta line="One sentence."
//! python -m http.server -d flint-examples/dist/web  # then open http://localhost:8000/
//! ```
//!
//! Three steps, the ones play.chaps.dev's deploy takes:
//!
//! 1. **The bundle.** `flint bundle` into `games/<id>/`, with the game's
//!    own `bundle.toml` rules (include, exclude, late parts, mounts).
//! 2. **The player.** One folder has one player, so it is the player for
//!    every game the folder will list (#1537). `--player <dir>` copies a
//!    `trunk build` of `crates/flint-player` that's already made. Without it
//!    the command builds one with `flint build --web`'s plan (trunk,
//!    `--release --cargo-profile web-release`, the site's build) holding the
//!    packages the games' `[packages]` lists let in, their union, or every
//!    package when one of them has no list; from the Flint tree this CLI was
//!    built from, or `--engine <dir>`. The default keeps the packer and the
//!    player from one tree, so the bundle format they speak is the same
//!    (`flint_core::bundle::FORMAT_VERSION`, checked by the player at load: a
//!    mismatch says so instead of drawing nothing). Either way the player's
//!    `player.json` (none: every package) is held to each game's list, and a
//!    player that lacks a package one of them needs is refused, naming the
//!    game, before anything is moved into place. So is a game whose list
//!    lets in one of its own packages with Rust for the player (#1608):
//!    `flint build` builds that into the game's launcher, and no web player
//!    holds it.
//! 3. **The listing.** `games.json`: this game's entry (from `bundle.toml`'s
//!    `[web]`, then `--meta`, and `packages`, what its list lets in),
//!    replacing one of the same id and keeping the rest. A folder holding one
//!    game plays it at its bare address; with several, the bare address is
//!    the chooser and `?game=<id>` plays one. An entry with no `packages` (no
//!    list, or an export from before #1537) needs every package.
//!
//! A `video` or `poster` that's a path in the game, not a URL, is copied
//! beside the bundle. The output folder must be empty, missing, or a past
//! export (it has a `games.json`); `--clean` empties a past export first.
//!
//! **One scene** (#1803): given a `.scene.toml` instead of a folder, the game
//! is that scene and what it reaches, packed from its project's root as
//! `flint bundle <scene>` packs it (#382), so one project holding many demos
//! (flint-demos) exports each on its own:
//!
//! ```bash
//! flint export web demos/relief/relief.scene.toml --out site   # games/relief/
//! ```
//!
//! The id is `--name`, else the scene's stem; the words are `--meta`, else
//! the title is the scene's `[scene] name`. The root's `bundle.toml` speaks
//! for the whole project, so its `name` and `[web]` aren't this scene's. A
//! `video` or `poster` path is from the project root, and `--out` defaults
//! to `dist/web` beside the scene.
//!
//! **A site's own front page** (#1813): `--home <url>` records in games.json
//! where the player's bare address sends a visitor, instead of listing the
//! games itself, and where a script's `quit_game()` goes back to. A site that
//! exports its games into `play/` and keeps its own page at `/` passes
//! `--home ../` (play.chaps.dev, chrischaps/play.chaps.dev). An iframe
//! (`?embed=1`) keeps the player's own list.

use super::build::{self, web};
use super::bundle::{self, BundleArgs, WebMeta};
use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use flint_core::package::{Package, Packages, Tier};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub enum ExportCommands {
    /// A folder any static server can serve: the web player, the game's
    /// bundles under games/<id>/, and games.json
    Web(WebArgs),
}

#[derive(Args)]
pub struct WebArgs {
    /// The game's root folder (where its bundle.toml is, if it has one), or
    /// one .scene.toml of a project: that scene and what it reaches (#1803)
    #[arg(default_value = ".")]
    pub game: PathBuf,

    /// The folder to write (default: dist/web in the game root)
    #[arg(long)]
    pub out: Option<PathBuf>,

    /// A trunk build of crates/flint-player to copy, instead of building one
    #[arg(long, value_name = "DIR")]
    pub player: Option<PathBuf>,

    /// The Flint checkout to build the player from (default: the one this
    /// CLI was built from)
    #[arg(long, value_name = "DIR")]
    pub engine: Option<PathBuf>,

    /// The game's id: its bundle name and its ?game= value (default:
    /// bundle.toml's name, else flint.toml's `[project] id`, else the
    /// folder's name, lowercased)
    #[arg(long)]
    pub name: Option<String>,

    /// The scene the player starts (overrides bundle.toml; not with a scene
    /// given as the game)
    #[arg(long)]
    pub scene: Option<String>,

    /// A games.json key for this game, over bundle.toml's [web]: title,
    /// line, controls, touch, orientation, page, video, poster, film.
    /// Repeatable; an empty value clears it
    #[arg(long = "meta", value_name = "KEY=VALUE")]
    pub meta: Vec<String>,

    /// The site's front page, a URL or a path from this folder (../): the
    /// player's bare address goes there instead of listing the games, and
    /// quit_game() goes back to it. Kept in games.json; empty clears it
    #[arg(long, value_name = "URL")]
    pub home: Option<String>,

    /// Empty the output folder first (only a past export: one with games.json)
    #[arg(long)]
    pub clean: bool,
}

/// What `orientation` may say; unset, a phone turns the game freely.
const ORIENTATIONS: &[&str] = &["landscape"];

pub fn run(cmd: ExportCommands) -> Result<()> {
    match cmd {
        ExportCommands::Web(args) => web(args),
    }
}

fn web(args: WebArgs) -> Result<()> {
    let game = Game::of(&args)?;
    let root = game.root.as_path();
    let id = match args.name.clone().or(game.name.clone()) {
        Some(name) => {
            if !valid_id(&name) {
                bail!("the game's id {name:?} must be lowercase letters, digits, - and _");
            }
            name
        }
        None => id_from(&game.fallback).with_context(|| {
            format!(
                "no id to be made from the {} name {:?}: pass --name <id>",
                if game.one_scene { "scene" } else { "folder" },
                game.fallback
            )
        })?,
    };

    let mut meta = game.web.clone();
    apply_meta(&mut meta, &args.meta)?;
    if let Some(home) = &args.home {
        check_home(home)?;
    }
    if let Some(o) = &meta.orientation {
        if !ORIENTATIONS.contains(&o.as_str()) {
            bail!("orientation must be one of {ORIENTATIONS:?}, not {o:?}");
        }
    }

    let out = args
        .out
        .clone()
        .unwrap_or_else(|| game.home.join("dist/web"));
    check_out(&out, root)?;
    if let Some(dir) = &args.player {
        check_player(dir)?;
    }

    // Everything checks before anything is removed: pack into a staging
    // folder, then move it into place.
    let games = out.join("games");
    let staging = out.join(format!(".games-{id}.staging"));
    if staging.exists() {
        std::fs::remove_dir_all(&staging)?;
    }
    let packed = bundle::pack(BundleArgs {
        game: args.game.clone(),
        out_dir: Some(staging.clone()),
        scene: args.scene.clone(),
        name: Some(id.clone()),
        list: false,
        dry_run: false,
    })
    .inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&staging);
        remove_if_empty(&out);
    })?;
    let unstage = || {
        let _ = std::fs::remove_dir_all(&staging);
        remove_if_empty(&out);
    };
    if meta.title.is_none() {
        meta.title = Some(scene_title(&root.join(&packed.scene)).unwrap_or_else(|| id.clone()));
    }
    copy_media(&mut meta, root, &staging, &id).inspect_err(|_| unstage())?;
    // A game package's Rust runs only in the game's own launcher (#1608),
    // whichever player this export would copy
    refuse_own_player_parts(root, packed.packages.as_ref()).inspect_err(|_| unstage())?;
    // A package from a source has no web launcher yet (#2171)
    let list =
        flint_core::project::Project::for_path(&root.join(flint_core::project::MANIFEST_FILE))
            .ok()
            .and_then(|p| p.packages);
    build::web::refuse_sources(root, list.as_ref()).inspect_err(|_| unstage())?;

    // The player: one for every game the folder will list (#1537), built
    // from their package lists unless --player gives one, and held to them
    let listing = out.join("games.json");
    // --clean empties the folder below, so its earlier games aren't listed
    let earlier = if args.clean {
        Err(std::io::ErrorKind::NotFound.into())
    } else {
        std::fs::read_to_string(&listing)
    };
    let existing: Option<serde_json::Value> = match earlier {
        Ok(text) => Some(
            serde_json::from_str(&text)
                .with_context(|| format!("reading {}", listing.display()))
                .inspect_err(|_| unstage())?,
        ),
        Err(_) => None,
    };
    let needs = folder_needs(existing.as_ref(), &id, packed.packages.as_ref());
    let (player, lacks) = (|| -> Result<(PathBuf, BTreeSet<String>)> {
        let player = match &args.player {
            Some(dir) => dir.clone(),
            None => build_player(args.engine.as_deref(), union(&needs).as_ref(), root)?,
        };
        check_player(&player)?;
        let lacks = web::lacks(&player)?;
        check_needs(&needs, &lacks, &player)?;
        Ok((player, lacks))
    })()
    .inspect_err(|_| unstage())?;

    if args.clean && out.join("games.json").is_file() {
        for entry in std::fs::read_dir(&out)? {
            let path = entry?.path();
            if path == staging {
                continue;
            }
            if path.is_dir() {
                std::fs::remove_dir_all(&path)?;
            } else {
                std::fs::remove_file(&path)?;
            }
        }
    }
    copy_dir(&player, &out)?;
    if !player.join(web::PLAYER_FILE).is_file() {
        // A player that doesn't say has every package; an earlier one's
        // word mustn't stay behind for it
        let _ = std::fs::remove_file(out.join(web::PLAYER_FILE));
    }
    let dest = games.join(&id);
    if dest.exists() {
        std::fs::remove_dir_all(&dest)?;
    }
    std::fs::create_dir_all(&games)?;
    std::fs::rename(&staging, &dest)
        .with_context(|| format!("moving the bundle into {}", dest.display()))?;

    let (mut merged, count) = merge_listing(existing, &id, &meta, packed.packages.as_ref())?;
    if let Some(home) = &args.home {
        set_home(&mut merged, home);
    }
    std::fs::write(&listing, serde_json::to_string_pretty(&merged)? + "\n")?;

    let size: u64 = packed.files.iter().map(|(_, s)| s).sum();
    crate::output::say!();
    crate::output::say!(
        "exported {id} to {} ({} in {} bundle{}; {count} game{} listed)",
        out.display(),
        mb(size),
        packed.files.len(),
        if packed.files.len() == 1 { "" } else { "s" },
        if count == 1 { "" } else { "s" },
    );
    crate::output::say!("  player:    {}", player_words(&lacks));
    crate::output::say!("  serve it:  python -m http.server -d {}", out.display());
    let open = if count == 1 {
        "http://localhost:8000/".to_string()
    } else {
        format!("http://localhost:8000/?game={id}")
    };
    crate::output::say!("  then open: {open}");
    crate::output::when_json(|| {
        serde_json::json!({
            "game": id,
            "out_dir": out.display().to_string().replace('\\', "/"),
            "scene": packed.scene,
            "bundles": packed.files.iter().map(|(file, bytes)| {
                serde_json::json!({ "file": format!("games/{id}/{file}"), "bytes": bytes })
            }).collect::<Vec<_>>(),
            "games_listed": count,
            "packages": packed.packages,
            "stale_lock": packed.stale_lock,
            "player_lacks": lacks,
            "serve": format!("python -m http.server -d {}", out.display()),
            "open": open,
        })
    });
    Ok(())
}

/// What is exported: a game folder, or one scene of a project (#1803).
struct Game {
    /// What the bundle's paths are keyed from: the folder, or the scene's
    /// project root
    root: PathBuf,
    /// Where `dist/web` goes by default: the folder, or the scene's own
    home: PathBuf,
    /// The id the game's files give, before `--name`
    name: Option<String>,
    /// What an id is made from when nothing names one: the folder's name,
    /// or the scene's stem
    fallback: String,
    web: WebMeta,
    one_scene: bool,
}

impl Game {
    fn of(args: &WebArgs) -> Result<Game> {
        let given = args.game.as_path();
        if bundle::is_scene_file(given) {
            if args.scene.is_some() {
                bail!(
                    "--scene names a game's start scene; {} is the scene already",
                    given.display()
                );
            }
            let project = flint_core::project::Project::for_path(given)
                .map_err(|e| anyhow::anyhow!("reading the project manifest: {e}"))?;
            let file = given
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            return Ok(Game {
                root: project.root.clone(),
                home: given.parent().unwrap_or(Path::new(".")).to_path_buf(),
                name: None,
                fallback: file.trim_end_matches(".scene.toml").to_string(),
                web: WebMeta::default(),
                one_scene: true,
            });
        }
        if !given.is_dir() {
            bail!("{} is not a folder or a .scene.toml", given.display());
        }
        let config = bundle::read_config(given)?;
        // bundle.toml's name, else the project manifest's id (ADR 0114)
        let project = bundle::read_project(given)?;
        let fallback = std::fs::canonicalize(given)?
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(Game {
            root: given.to_path_buf(),
            home: given.to_path_buf(),
            name: config.name.clone().or(project.id),
            fallback,
            web: config.web,
            one_scene: false,
        })
    }
}

fn mb(bytes: u64) -> String {
    format!("{:.2} MB", bytes as f64 / 1_000_000.0)
}

/// A bundle name the page's `?game=` takes (`flint_web.rs`'s `game_bundle`).
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// A folder name as an id: lowercased, anything else a `-`.
fn id_from(folder: &str) -> Option<String> {
    let mut id = String::new();
    for c in folder.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
            id.push(c);
        } else if !id.ends_with('-') {
            id.push('-');
        }
    }
    let id = id.trim_matches('-').to_string();
    valid_id(&id).then_some(id)
}

fn apply_meta(meta: &mut WebMeta, pairs: &[String]) -> Result<()> {
    for pair in pairs {
        let Some((key, value)) = pair.split_once('=') else {
            bail!("--meta {pair:?}: write it KEY=VALUE");
        };
        let Some(slot) = meta.get_mut(key.trim()) else {
            bail!(
                "--meta: no key {key:?}; the keys are {}",
                WebMeta::KEYS.join(", ")
            );
        };
        *slot = (!value.is_empty()).then(|| value.to_string());
    }
    Ok(())
}

/// The start scene's `[scene] name`, the gate's title when `[web]` gives none.
fn scene_title(scene: &Path) -> Option<String> {
    let value: toml::Value = std::fs::read_to_string(scene).ok()?.parse().ok()?;
    let name = value.get("scene")?.get("name")?.as_str()?.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// A folder this command may write into: missing, empty or a past export,
/// and never the game itself or a folder holding it.
fn check_out(out: &Path, root: &Path) -> Result<()> {
    if let (Ok(o), Ok(r)) = (std::fs::canonicalize(out), std::fs::canonicalize(root)) {
        if r.starts_with(&o) {
            bail!(
                "--out {} holds the game itself; write the export somewhere else",
                out.display()
            );
        }
    }
    if !out.exists() {
        return Ok(());
    }
    if !out.is_dir() {
        bail!("--out {} is a file", out.display());
    }
    let empty = std::fs::read_dir(out)?.next().is_none();
    if !empty && !out.join("games.json").is_file() {
        bail!(
            "{} isn't empty and isn't an export (no games.json); pick an empty folder",
            out.display()
        );
    }
    Ok(())
}

fn remove_if_empty(dir: &Path) {
    if std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_none()) {
        let _ = std::fs::remove_dir(dir);
    }
}

/// A trunk build of the player: its page and its wasm.
fn check_player(dir: &Path) -> Result<()> {
    if !dir.join("index.html").is_file() {
        bail!(
            "{} has no index.html: give --player a `trunk build` of crates/flint-player",
            dir.display()
        );
    }
    let wasm = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .any(|e| e.path().extension().is_some_and(|x| x == "wasm"));
    if !wasm {
        bail!("{} has an index.html but no .wasm", dir.display());
    }
    Ok(())
}

/// The game's own packages (#1562) that `on` lets in (`None`, no
/// `[packages]` table: all of them) with Rust for the player.
fn own_player_parts(root: &Path, on: Option<&BTreeSet<String>>) -> Vec<Package> {
    let Some(dir) = flint_core::project::game_packages_beside(&root.join("schemas")) else {
        return Vec::new();
    };
    // Read alone, a game package's requirement on an engine package is a
    // problem across files: only the manifests that read matter here
    Packages::read(&dir)
        .packages
        .into_iter()
        .filter(|p| p.tier == Tier::Game && p.player.is_some())
        .filter(|p| on.is_none_or(|on| on.contains(&p.name)))
        .collect()
}

/// Refuse a game that lets in one of its own packages with a player part
/// (#1608): `flint build` builds that crate into the game's launcher, and
/// the web player is flint-player's own page, which holds none of it, so
/// the scenes that use it would play without it.
fn refuse_own_player_parts(root: &Path, on: Option<&BTreeSet<String>>) -> Result<()> {
    let own = own_player_parts(root, on);
    if own.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = own.iter().map(|p| format!("`{}`", p.name)).collect();
    let each: Vec<String> = own
        .iter()
        .map(|p| {
            format!(
                "`{}` ([rust] player = \"{}\" in {})",
                p.name,
                p.player.as_deref().unwrap_or_default(),
                flint_core::project::shown(&flint_core::project::clean_path(&p.file))
            )
        })
        .collect();
    let leave = match on {
        Some(_) => "take its line out of [packages] to export the game without it",
        None => "list the packages the game needs under [packages], without it, to export the rest",
    };
    bail!(
        "the web player can't run {}: {} {} the game's own, with Rust for the player, which \
         `flint build` builds into the game's own flint-player; the web player is \
         flint-player's stock page and holds no game's crate. Play it natively (`flint build`, \
         then `flint play`), or {leave}",
        names.join(" and "),
        each.join(", "),
        if own.len() == 1 { "is" } else { "are" },
    )
}

/// Build the web player with trunk for the packages in `on` (`None`: every
/// package), in the site's profile: `flint build --web`'s plan (#1537).
fn build_player(
    engine: Option<&Path>,
    on: Option<&BTreeSet<String>>,
    root: &Path,
) -> Result<PathBuf> {
    let engine = match engine {
        Some(dir) => dir.to_path_buf(),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
    };
    let crate_dir = engine.join("crates/flint-player");
    if !crate_dir.join("Trunk.toml").is_file() {
        bail!(
            "no Flint source at {} to build the web player from: pass --player <a trunk build> \
             or --engine <a Flint checkout>",
            engine.display()
        );
    }
    let engine = build::normal(&engine);
    let game_packages = flint_core::project::game_packages_beside(&root.join("schemas"));
    let plan = web::plan(&engine, on, game_packages.as_deref())?;
    crate::output::say!(
        "building the web player ({}) with trunk (release, web-release) into {}",
        player_words(&plan.lacks.iter().cloned().collect()),
        plan.dist.display()
    );
    web::build(&plan)?;
    Ok(plan.dist)
}

/// What a player holds, in words.
fn player_words(lacks: &BTreeSet<String>) -> String {
    if lacks.is_empty() {
        "every package".to_string()
    } else {
        let names: Vec<&str> = lacks.iter().map(String::as_str).collect();
        format!("without {}", names.join(", "))
    }
}

/// The packages a game needs, by name: `None` for every package.
type Needs = Option<BTreeSet<String>>;

/// Every game the folder will list, by id, with the packages each needs:
/// this one's from its list, the others' from their games.json entries. An
/// entry with no `packages` (a game with no list, or one exported before
/// #1537) needs every package.
fn folder_needs(
    existing: Option<&serde_json::Value>,
    id: &str,
    this: Option<&BTreeSet<String>>,
) -> Vec<(String, Needs)> {
    let mut needs = vec![(id.to_string(), this.cloned())];
    let games = existing
        .and_then(|l| l.get("games"))
        .and_then(|g| g.as_array());
    for game in games.into_iter().flatten() {
        let Some(other) = game.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        if other == id {
            continue;
        }
        let packages = game.get("packages").and_then(|p| p.as_array()).map(|p| {
            p.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        });
        needs.push((other.to_string(), packages));
    }
    needs
}

/// The packages a player for all of `needs` holds: their union, or `None`
/// (every package) when any game needs every package.
fn union(needs: &[(String, Needs)]) -> Needs {
    let mut all = BTreeSet::new();
    for (_, need) in needs {
        all.extend(need.as_ref()?.iter().cloned());
    }
    Some(all)
}

/// Refuse a player that lacks a package one of the folder's games needs.
fn check_needs(needs: &[(String, Needs)], lacks: &BTreeSet<String>, player: &Path) -> Result<()> {
    let mut lines = Vec::new();
    for (id, need) in needs {
        let missing: Vec<&str> = lacks
            .iter()
            .filter(|p| need.as_ref().is_none_or(|n| n.contains(*p)))
            .map(String::as_str)
            .collect();
        if missing.is_empty() {
            continue;
        }
        lines.push(match need {
            Some(_) => format!("`{id}` lists {}", missing.join(", ")),
            None => format!(
                "`{id}` has no [packages] list, so it needs every package, {} among them",
                missing.join(", ")
            ),
        });
    }
    if lines.is_empty() {
        return Ok(());
    }
    bail!(
        "the web player at {} ({}) can't play every game this folder lists:\n  {}\n\
         Leave out --player and the export builds one that can, or give it a player built \
         with them",
        player.display(),
        player_words(lacks),
        lines.join("\n  ")
    )
}

/// Copy a folder's contents over another's, leaving what's already there.
/// A player's own `games/` or `games.json` (a site built into its dist)
/// aren't the player's: they stay behind.
fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "games" || name == "games.json" {
            continue;
        }
        copy_tree(&entry.path(), &to.join(&name))?;
    }
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else {
        std::fs::copy(from, to).with_context(|| format!("copying {}", from.display()))?;
    }
    Ok(())
}

/// A `video` or `poster` that's a path in the game, not a URL, goes beside
/// the bundle, and the listing names it there.
fn copy_media(meta: &mut WebMeta, root: &Path, into: &Path, id: &str) -> Result<()> {
    let root = std::fs::canonicalize(root)?;
    for key in ["video", "poster"] {
        let slot = meta.get_mut(key).unwrap();
        let Some(value) = slot.clone() else {
            continue;
        };
        if value.starts_with("https://") || value.starts_with("http://") {
            continue;
        }
        let path = std::fs::canonicalize(root.join(&value))
            .ok()
            .filter(|p| p.is_file() && p.starts_with(&root));
        let Some(path) = path else {
            bail!("{key} {value:?} is not a file in the game");
        };
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        std::fs::copy(&path, into.join(&name))?;
        *slot = Some(format!("games/{id}/{name}"));
    }
    Ok(())
}

/// A `--home` the page can follow: a path, or an http(s) URL. Any other
/// scheme (`javascript:`, `data:`) is refused, since the page navigates to it.
fn check_home(home: &str) -> Result<()> {
    let home = home.trim();
    let scheme = home
        .split_once(':')
        .filter(|(before, _)| !before.contains(['/', '?', '#']))
        .map(|(before, _)| before.to_ascii_lowercase());
    match scheme.as_deref() {
        None | Some("http") | Some("https") => Ok(()),
        Some(other) => bail!("--home {home:?}: a path or an http(s) URL, not a {other}: address"),
    }
}

/// games.json's `home` (#1813): set it, or with an empty value remove it.
fn set_home(listing: &mut serde_json::Value, home: &str) {
    let Some(fields) = listing.as_object_mut() else {
        return;
    };
    let home = home.trim();
    if home.is_empty() {
        fields.remove("home");
    } else {
        fields.insert("home".into(), home.into());
    }
}

/// `games.json` with this game's entry in place of one of the same id, or
/// added at the end; and how many games it lists.
fn merge_listing(
    existing: Option<serde_json::Value>,
    id: &str,
    meta: &WebMeta,
    packages: Option<&BTreeSet<String>>,
) -> Result<(serde_json::Value, usize)> {
    let mut entry = serde_json::Map::new();
    entry.insert("id".into(), id.into());
    if let serde_json::Value::Object(fields) = serde_json::to_value(meta)? {
        entry.extend(fields);
    }
    // What the game's list lets in, so a later export into this folder
    // builds or checks its player for this game too (#1537)
    if let Some(packages) = packages {
        entry.insert("packages".into(), serde_json::json!(packages));
    }
    let mut root = existing.unwrap_or_else(|| serde_json::json!({ "games": [] }));
    let Some(games) = root.get_mut("games").and_then(|g| g.as_array_mut()) else {
        bail!("games.json has no \"games\" list");
    };
    let entry = serde_json::Value::Object(entry);
    match games
        .iter_mut()
        .find(|g| g.get("id").and_then(|v| v.as_str()) == Some(id))
    {
        Some(slot) => *slot = entry,
        None => games.push(entry),
    }
    let count = games.len();
    Ok((root, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_from_folders() {
        assert_eq!(id_from("Float").as_deref(), Some("float"));
        assert_eq!(id_from("FlintKart").as_deref(), Some("flintkart"));
        assert_eq!(id_from("My Game!").as_deref(), Some("my-game"));
        assert_eq!(id_from("signal_106").as_deref(), Some("signal_106"));
        assert_eq!(id_from("..."), None);
        assert!(valid_id("kart") && !valid_id("Kart") && !valid_id("a/b") && !valid_id(""));
    }

    #[test]
    fn meta_flags_set_and_clear_keys() {
        let mut meta = WebMeta {
            title: Some("Old".into()),
            film: Some("A film".into()),
            ..Default::default()
        };
        apply_meta(
            &mut meta,
            &[
                "title=New = Better".into(),
                "film=".into(),
                "line=Hi".into(),
            ],
        )
        .unwrap();
        assert_eq!(
            meta.title.as_deref(),
            Some("New = Better"),
            "only the first = splits"
        );
        assert_eq!(meta.film, None, "an empty value clears");
        assert_eq!(meta.line.as_deref(), Some("Hi"));
        assert!(apply_meta(&mut meta, &["colour=red".into()]).is_err());
        assert!(apply_meta(&mut meta, &["title".into()]).is_err());
    }

    #[test]
    fn the_listing_replaces_an_id_and_keeps_the_rest_in_order() {
        let meta = |t: &str| WebMeta {
            title: Some(t.into()),
            line: Some("l".into()),
            ..Default::default()
        };
        let (one, n) = merge_listing(None, "float", &meta("SET + DRIFT"), None).unwrap();
        assert_eq!(n, 1);
        assert_eq!(
            one,
            serde_json::json!({ "games": [{ "id": "float", "title": "SET + DRIFT", "line": "l" }] })
        );
        let (two, n) = merge_listing(Some(one), "kart", &meta("Flint Kart"), None).unwrap();
        assert_eq!(n, 2);
        let (again, n) = merge_listing(Some(two), "float", &meta("Float, again"), None).unwrap();
        assert_eq!(n, 2);
        let ids: Vec<_> = again["games"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["id"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(ids, ["float", "kart"], "replaced in place, not moved");
        assert_eq!(again["games"][0]["title"], "Float, again");
        let keys: Vec<_> = again["games"][0]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(keys.len(), 3, "unset keys stay out: {keys:?}");
    }

    #[test]
    fn home_is_a_path_or_a_web_address_and_empty_clears_it() {
        for ok in [
            "../",
            "/",
            "https://play.chaps.dev/",
            "http://localhost:8000/",
            "front.html?x=a:b",
        ] {
            assert!(check_home(ok).is_ok(), "{ok}");
        }
        for bad in ["javascript:alert(1)", "data:text/html,hi", " JavaScript:x"] {
            assert!(check_home(bad).is_err(), "{bad}");
        }
        let (mut listing, _) = merge_listing(None, "float", &WebMeta::default(), None).unwrap();
        set_home(&mut listing, "../");
        assert_eq!(listing["home"], "../");
        let (mut again, _) =
            merge_listing(Some(listing), "kart", &WebMeta::default(), None).unwrap();
        assert_eq!(
            again["home"], "../",
            "a later export without --home keeps it"
        );
        set_home(&mut again, "");
        assert!(again.get("home").is_none());
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn a_games_list_is_kept_in_its_entry_and_read_back_as_its_needs() {
        let lean = set(&["engine", "physics"]);
        let (one, _) = merge_listing(None, "kart", &WebMeta::default(), Some(&lean)).unwrap();
        assert_eq!(
            one["games"][0]["packages"],
            serde_json::json!(["engine", "physics"])
        );
        let (two, _) = merge_listing(Some(one), "float", &WebMeta::default(), None).unwrap();
        assert!(two["games"][1].get("packages").is_none(), "no list, no key");

        // Exporting a third: each listed game's needs, this one's first
        let needs = folder_needs(Some(&two), "sun", Some(&set(&["engine"])));
        assert_eq!(
            needs,
            [
                ("sun".to_string(), Some(set(&["engine"]))),
                ("kart".to_string(), Some(lean.clone())),
                ("float".to_string(), None),
            ]
        );
        assert_eq!(union(&needs), None, "float needs every package");
        // Re-exporting float with a list: its old entry is this export's
        let needs = folder_needs(Some(&two), "float", Some(&set(&["engine", "music"])));
        assert_eq!(needs.len(), 2);
        assert_eq!(union(&needs), Some(set(&["engine", "music", "physics"])));
    }

    #[test]
    fn a_player_lacking_a_package_a_listed_game_needs_is_refused_naming_both() {
        let lacks = set(&["music", "procgen"]);
        let player = Path::new("slim");
        let fits = [
            ("kart".to_string(), Some(set(&["engine", "physics"]))),
            ("sun".to_string(), Some(set(&["engine"]))),
        ];
        assert!(check_needs(&fits, &lacks, player).is_ok());
        assert!(check_needs(&[("float".into(), None)], &BTreeSet::new(), player).is_ok());

        let why = check_needs(
            &[
                ("kart".into(), Some(set(&["engine", "physics"]))),
                ("song".into(), Some(set(&["engine", "music"]))),
                ("float".into(), None),
            ],
            &lacks,
            player,
        )
        .unwrap_err()
        .to_string();
        assert!(why.contains("without music, procgen"), "{why}");
        assert!(why.contains("`song` lists music"), "{why}");
        assert!(why.contains("`float` has no [packages] list"), "{why}");
        assert!(!why.contains("`kart`"), "{why}");
    }
}
