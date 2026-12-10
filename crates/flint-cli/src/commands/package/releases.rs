//! `flint package outdated` and `info` (#2173, ADR 0145 sections 5, 7, 8
//! and 11): what a source's release tags say about the game's packages,
//! read from the tags' messages in the cache's mirror, with no tree fetched.
//!
//! ```bash
//! flint package outdated          # each package: what it is at, the newest this kernel admits, and newer
//! flint package info sprite       # every release, its engine range and notes; what it recommends
//! flint package info engine       # every engine-v* tag and its notes
//! ```
//!
//! Each fetches the mirror once (`--offline`: none, and a source with no
//! mirror is said, not failed). A carried package's releases are the
//! default source's (section 5): `FLINT_PACKAGE_SOURCE`, else `[sources]
//! default`, else the engine repository.

use super::game::{engine_move, needs_older, newest, newest_stable, Game, Release, Releases};
use super::shown;
use crate::commands::build::sources;
use crate::output::{self, Answer};
use anyhow::{bail, Result};
use flint_core::package::source::From as SourceFrom;
use flint_core::package::{admits, Tier, Wanted};
use serde_json::{json, Value};

#[derive(clap::Args)]
pub struct OutdatedArgs {
    /// Fetch nothing: compare against what the cache's mirrors hold
    #[arg(long)]
    pub offline: bool,
}

#[derive(clap::Args)]
pub struct InfoArgs {
    /// The package, or `engine` for the engine's own release tags
    #[arg(value_name = "NAME")]
    pub package: String,

    /// Fetch nothing: list what the cache's mirror holds
    #[arg(long)]
    pub offline: bool,
}

fn short(commit: &str) -> String {
    commit.chars().take(12).collect()
}

/// How a package is in the build, in a word: `locked`, `carried`, `path`,
/// `game`.
fn how(game: &Game, name: &str) -> &'static str {
    if let Some(l) = game.lock.as_ref().and_then(|l| l.packages.get(name)) {
        if l.is_sourced() {
            return "locked";
        }
    }
    match game.packages.get(name) {
        Some(p) if p.tier == Tier::Game => "game",
        Some(p) if p.source.as_deref().is_some_and(|s| s.starts_with("path ")) => "path",
        Some(p) if p.source.is_some() => "fetched",
        _ => "carried",
    }
}

// ── outdated ─────────────────────────────────────────────────────────

pub(super) fn outdated(args: OutdatedArgs) -> Result<()> {
    let game = Game::open()?;
    let mut releases = Releases::new(args.offline);
    let on = game.in_build();
    let engine_source = game.engine_source()?;
    let mut rows: Vec<Value> = Vec::new();
    for p in game
        .packages
        .packages
        .iter()
        .filter(|p| on.contains(&p.name))
    {
        if p.tier == Tier::Kernel {
            rows.push(engine_row(&game, &mut releases, &engine_source));
            continue;
        }
        let at = game
            .version_now(&p.name)
            .unwrap_or_else(|| p.version.clone());
        let how = how(&game, &p.name);
        let mut row = json!({
            "name": p.name,
            "version": at,
            "how": how,
            "source": Value::Null,
            "newest": Value::Null,
            "newer": Value::Null,
            "outdated": false,
            "command": Value::Null,
            "error": Value::Null,
        });
        if matches!(how, "game" | "path") {
            rows.push(row);
            continue;
        }
        let url = match game.source_of(&p.name) {
            Ok(Some(u)) => u,
            Ok(None) => {
                rows.push(row);
                continue;
            }
            Err(e) => {
                row["error"] = json!(format!("{e:#}"));
                rows.push(row);
                continue;
            }
        };
        row["source"] = json!(url);
        let all: Vec<Release> = match releases.of(&url) {
            Ok(all) => all.iter().filter(|r| r.name == p.name).cloned().collect(),
            Err(e) => {
                row["error"] = json!(e);
                rows.push(row);
                continue;
            }
        };
        let current = semver::Version::parse(&at).ok();
        let fits = newest(&all, "*", &game.api);
        if let Some(r) = fits {
            row["newest"] =
                json!({ "version": r.version.to_string(), "tag": r.tag, "engine": r.engine });
            let newer = current.as_ref().is_none_or(|c| &r.version > c);
            row["outdated"] = json!(newer);
            if newer {
                let line = game
                    .line(&p.name)
                    .and_then(|l| l.wanted.requirement().map(str::to_string));
                let admitted = line
                    .as_deref()
                    .is_none_or(|req| sources::meets(req, &r.version));
                let bare = !matches!(
                    game.line(&p.name).map(|l| &l.wanted),
                    Some(Wanted::Source(s)) if matches!(s.from, SourceFrom::Git { .. })
                );
                row["command"] = json!(if admitted || bare {
                    format!("flint package update {}", p.name)
                } else {
                    format!("flint package update {}@^{}", p.name, r.version)
                });
            }
        }
        if let Some(n) = newest_stable(&all).filter(|n| {
            !admits(&n.engine, &game.api)
                && !needs_older(&n.engine, &game.api)
                && fits.is_none_or(|f| n.version > f.version)
        }) {
            let (tag, words) = engine_move(&game, &mut releases, &engine_source, n);
            row["newer"] = json!({
                "version": n.version.to_string(),
                "tag": n.tag,
                "engine": n.engine,
                "engine_tag": tag,
                "engine_move": words,
            });
        }
        rows.push(row);
    }

    let mut text = String::new();
    let width = rows
        .iter()
        .filter_map(|r| r["name"].as_str())
        .map(str::len)
        .max()
        .unwrap_or(0);
    let mut quiet = 0;
    let mut no_release = 0;
    let mut errors: std::collections::BTreeMap<String, usize> = Default::default();
    for r in &rows {
        let name = r["name"].as_str().unwrap_or_default();
        let version = r["version"].as_str().unwrap_or_default();
        let how = r["how"].as_str().unwrap_or_default();
        if let Some(e) = r["error"].as_str() {
            *errors.entry(e.to_string()).or_default() += 1;
            continue;
        }
        let mut words = Vec::new();
        if r["outdated"] == true && name == "engine" {
            words.push(format!(
                "{} is the newest engine release",
                r["newest"]["version"].as_str().unwrap_or_default()
            ));
        } else if r["outdated"] == true {
            words.push(format!(
                "{} newest for engine {}",
                r["newest"]["version"].as_str().unwrap_or_default(),
                game.api
            ));
        }
        if !r["newer"].is_null() {
            words.push(format!(
                "{} newer, needs engine {}",
                r["newer"]["version"].as_str().unwrap_or_default(),
                r["newer"]["engine"].as_str().unwrap_or_default()
            ));
        }
        if words.is_empty() {
            if r["newest"].is_null() && !r["source"].is_null() {
                no_release += 1;
            } else {
                quiet += 1;
            }
            continue;
        }
        text.push_str(&format!(
            "{name:width$}  {version} {how}; {}\n",
            words.join("; ")
        ));
        if let Some(c) = r["command"].as_str() {
            text.push_str(&format!("{:width$}  {c}\n", ""));
        }
        if let Some(m) = r["newer"]["engine_move"].as_str() {
            text.push_str(&format!("{:width$}  {m}\n", ""));
        }
    }
    let outdated = rows
        .iter()
        .filter(|r| r["outdated"] == true && r["name"] != "engine")
        .count();
    text.push_str(&format!(
        "{outdated} of {} packages have a newer release this engine admits; {quiet} are at their \
         newest{}\n",
        rows.len(),
        if no_release > 0 {
            format!(", {no_release} have no release in their source")
        } else {
            String::new()
        }
    ));
    for (e, n) in &errors {
        text.push_str(&format!("{n} not compared: {e}\n"));
    }
    let doc = json!({
        "api": game.api,
        "offline": args.offline,
        "packages": rows,
        "outdated": outdated,
    });
    output::emit(&Answer::new(text, doc))
}

/// The kernel's row: the engine's `api` against its `engine-v*` tags.
fn engine_row(game: &Game, releases: &mut Releases, url: &str) -> Value {
    let mut row = json!({
        "name": "engine",
        "version": game.api,
        "how": if game.tagged() {
            "tag"
        } else if game.subtree {
            "subtree"
        } else {
            "path"
        },
        "source": url,
        "newest": Value::Null,
        "newer": Value::Null,
        "outdated": false,
        "command": Value::Null,
        "error": Value::Null,
    });
    match releases.named(url, "engine") {
        Ok(all) => {
            if let Some(n) = newest_stable(&all) {
                row["newest"] =
                    json!({ "version": n.version.to_string(), "tag": n.tag, "engine": n.engine });
                let newer = semver::Version::parse(&game.api).is_ok_and(|a| n.version > a);
                row["outdated"] = json!(newer);
                if newer && game.tagged() {
                    row["command"] = json!(format!(
                        "flint package update engine@^{}",
                        if n.version.major > 0 {
                            n.version.major.to_string()
                        } else {
                            format!("0.{}", n.version.minor)
                        }
                    ));
                } else if newer && game.subtree {
                    row["command"] = json!(format!(
                        "git subtree pull --prefix engine {url} {} --squash",
                        n.tag
                    ));
                }
            }
        }
        Err(e) => row["error"] = json!(format!("{e:#}")),
    }
    row
}

// ── info ─────────────────────────────────────────────────────────────

pub(super) fn info(args: InfoArgs) -> Result<()> {
    let game = Game::open()?;
    let name = args.package.trim().to_string();
    let mut releases = Releases::new(args.offline);
    let manifest = game.packages.get(&name).cloned();
    let is_engine = name == "engine" || manifest.as_ref().is_some_and(|p| p.tier == Tier::Kernel);
    let url = if is_engine {
        Some(game.engine_source()?)
    } else {
        game.source_of(&name)?
    };
    let (list, error) = match &url {
        Some(u) => match releases.named(u, &name) {
            Ok(r) => (r, None),
            Err(e) => (Vec::new(), Some(format!("{e:#}"))),
        },
        None => (Vec::new(), None),
    };
    if manifest.is_none() && list.is_empty() && error.is_none() {
        bail!(
            "no package `{name}`: the engine carries none{}",
            url.as_deref()
                .map(|u| format!(", and {u} has no release of it"))
                .unwrap_or_default()
        );
    }
    let on = game.in_build();
    let at = if is_engine {
        Some(game.api.clone())
    } else {
        game.version_now(&name)
    };
    let required_by: Vec<String> = game
        .packages
        .packages
        .iter()
        .filter(|p| p.name != name && p.requires.contains_key(&name))
        .map(|p| p.name.clone())
        .collect();
    let recommends: Vec<Value> = manifest
        .iter()
        .flat_map(|p| p.recommends.iter())
        .map(|(r, why)| {
            json!({
                "name": r,
                "why": why,
                "in_build": on.contains(r),
                "command": (!on.contains(r)).then(|| format!("flint package add {r}")),
            })
        })
        .collect();
    let rows: Vec<Value> = list
        .iter()
        .map(|r| {
            json!({
                "version": r.version.to_string(),
                "engine": r.engine,
                "admits_this_engine": is_engine || admits(&r.engine, &game.api),
                "tag": r.tag,
                "commit": r.commit,
                "requires": r.requires,
                "recommends": r.recommends,
                "notes": r.notes,
                "pre_release": !r.version.pre.is_empty(),
            })
        })
        .collect();

    let mut text = String::new();
    let summary = manifest
        .as_ref()
        .map(|p| p.summary.clone())
        .unwrap_or_default();
    match &at {
        Some(v) => text.push_str(&format!(
            "{name} {v}{}{}\n",
            if is_engine {
                format!(
                    " ({})",
                    if let Some(e) = &game.project.engine {
                        format!("{}, from the [engine] tag", e.tag)
                    } else if game.subtree {
                        "the game's engine/ subtree".into()
                    } else {
                        "this game's engine".into()
                    }
                )
            } else if on.contains(&name) {
                format!(" ({}, in the build)", how(&game, &name))
            } else {
                " (not in the build)".into()
            },
            if summary.is_empty() {
                String::new()
            } else {
                format!(": {summary}")
            }
        )),
        None => text.push_str(&format!("{name}: not in this game's engine\n")),
    }
    if !required_by.is_empty() {
        text.push_str(&format!("  required by {}\n", required_by.join(", ")));
    }
    if let Some(p) = &manifest {
        if !p.requires.is_empty() {
            let r: Vec<String> = p.requires.iter().map(|(n, v)| format!("{n} {v}")).collect();
            text.push_str(&format!("  requires {}\n", r.join(", ")));
        }
    }
    if !recommends.is_empty() {
        text.push_str("  recommends:\n");
        for r in &recommends {
            text.push_str(&format!(
                "    {}: {}{}\n",
                r["name"].as_str().unwrap_or_default(),
                r["why"].as_str().unwrap_or_default(),
                r["command"]
                    .as_str()
                    .map(|c| format!(" (not listed: {c})"))
                    .unwrap_or_default()
            ));
        }
    }
    match (&url, &error) {
        (_, Some(e)) => text.push_str(&format!("releases: not read: {e}\n")),
        (None, _) => text.push_str("releases: none to read: its line is a folder\n"),
        (Some(u), None) if list.is_empty() => {
            text.push_str(&format!("releases: {u} has no `{name}-v<version>` tag\n"))
        }
        (Some(u), None) => {
            text.push_str(&format!(
                "releases in {u}, newest first (this game's engine is {}):\n",
                game.api
            ));
            for r in &list {
                let fits = is_engine || admits(&r.engine, &game.api);
                text.push_str(&format!(
                    "  {}  {}{}  {} {}\n",
                    r.version,
                    if is_engine {
                        format!("api {}", r.version)
                    } else {
                        format!("engine {}", r.engine)
                    },
                    if fits { "" } else { " (needs a newer engine)" },
                    r.tag,
                    short(&r.commit)
                ));
                if !r.requires.is_empty() {
                    let req: Vec<String> =
                        r.requires.iter().map(|(n, v)| format!("{n} {v}")).collect();
                    text.push_str(&format!("      requires {}\n", req.join(", ")));
                }
                for line in r.notes.lines() {
                    text.push_str(&format!("      {line}\n"));
                }
            }
        }
    }
    let doc = json!({
        "name": name,
        "version": at,
        "in_build": on.contains(&name) || is_engine,
        "summary": summary,
        "file": manifest.as_ref().map(|p| shown(&p.file)),
        "source": url,
        "required_by": required_by,
        "requires": manifest.as_ref().map(|p| json!(p.requires)).unwrap_or(json!({})),
        "recommends": recommends,
        "releases": rows,
        "error": error,
    });
    output::emit(&Answer::new(text, doc))
}
