//! Which copy of a package's crate a game's own binary links (#2198).
//!
//! A game's root binary (#1532) builds in each listed package of the game's
//! own, and each package taken from a source (#2171), through its own
//! `[dependencies]` line on the package's crate (#1607): cargo can't add a
//! crate to a run, so the line is the game's to write. The generated
//! launcher links the crate where the plan put it: a game package's
//! `packages/<p>/crates/<crate>`, a sourced package's copy written out
//! under `.flint/packages/<name>-<version>/crates/<crate>`, and a game
//! package's crate written out there because it depends on a replaced
//! package's (#2199) the same way ([`linked_dir`]). A binary whose
//! line names the crate elsewhere (the copy the engine carries, a vendored
//! one, an older version's folder) would link that copy while the game's
//! `flint` and `flint-player` link this one, and nothing would say so.
//!
//! So the plan holds the binary's line to the folder, and refuses one
//! that names another copy, with the line to write. A sourced package's
//! folder moves with each version flint.toml's line takes, and cargo can't
//! patch a path dependency, so the refusal is the way the line follows:
//! the folder an older version was written to is gone by the time cargo
//! reads the game, so when `cargo metadata` fails, [`stale`] looks for a
//! `Cargo.toml` naming one and says the line in place of cargo's error.

use super::{normal, project, sources};
use flint_core::package::{source::FETCHED_DIR, Package};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// Where `p`'s crate `krate` is, in its package's folder.
pub(super) fn crate_dir(p: &Package, krate: &str) -> PathBuf {
    normal(&p.dir().join("crates").join(krate))
}

/// Where the generated launcher links `p`'s crate `krate`: the copy a
/// source build wrote out of a game's own package (#2199, `written`, by
/// crate name), else [`crate_dir`].
pub(super) fn linked_dir(p: &Package, krate: &str, written: &BTreeMap<String, PathBuf>) -> PathBuf {
    match written.get(krate) {
        Some(copy) if p.source.is_none() => normal(copy),
        _ => crate_dir(p, krate),
    }
}

/// [`taken`], saying so when `p`'s crate `krate` is a written-out copy
/// (#2199).
pub(super) fn taken_at(p: &Package, krate: &str, written: &BTreeMap<String, PathBuf>) -> String {
    if p.source.is_none() && written.contains_key(krate) {
        format!(
            "the game's own `{}` package, its crate written out for this build (it depends \
             on a package taken from a source)",
            p.name
        )
    } else {
        taken(p)
    }
}

/// `dir` as a dependency line in `manifest` spells it: from the manifest's
/// folder (`../` up to where the two meet), or whole when they share no
/// root (another drive); `/`-separated.
pub(super) fn spelled(dir: &Path, manifest: &Path) -> String {
    let dir = sources::plain(dir);
    let from = sources::plain(manifest.parent().unwrap_or(Path::new("")));
    let a: Vec<Component> = dir.components().collect();
    let b: Vec<Component> = from.components().collect();
    let shared = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let path = if shared == 0 {
        dir.clone()
    } else {
        let mut path: PathBuf = b[shared..].iter().map(|_| Component::ParentDir).collect();
        path.extend(&a[shared..]);
        path
    };
    path.to_string_lossy().replace('\\', "/")
}

/// A dependency line: `key = { path = "..", .. }`, with `package` when the
/// key renames the crate and the features and default it already had.
pub(super) fn line(
    key: &str,
    krate: &str,
    path: &str,
    features: &[String],
    defaults: bool,
) -> String {
    let mut parts = vec![format!("path = {path:?}")];
    if key != krate {
        parts.push(format!("package = {krate:?}"));
    }
    if !defaults {
        parts.push("default-features = false".into());
    }
    if !features.is_empty() {
        let quoted: Vec<String> = features.iter().map(|f| format!("{f:?}")).collect();
        parts.push(format!("features = [{}]", quoted.join(", ")));
    }
    format!("{key} = {{ {} }}", parts.join(", "))
}

/// Whether two folders are one: the same spelling, or the same folder on
/// disk (a drive letter's case, a junction).
fn same_dir(a: &Path, b: &Path) -> bool {
    if sources::plain(a) == sources::plain(b) {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// How the plan came to `p`, in words: `toy 0.2.0 from <url>`, or the
/// game's own.
pub(super) fn taken(p: &Package) -> String {
    match p.source.as_deref() {
        Some("engine") => format!(
            "`{}` {}, the engine's, written out again for this build (it depends on a \
             package taken from a source)",
            p.name, p.version
        ),
        Some(from) => format!("`{}` {} from {from}", p.name, p.version),
        None => format!("the game's own `{}` package", p.name),
    }
}

/// Refuse the binary's dependency `d` (cargo metadata's) on `p`'s crate
/// `krate` when it names another copy than the plan's ([`linked_dir`]): the
/// copy the engine carries under `engine_packages`, another folder (a game
/// package's own, when the build wrote its crate out), or no folder at all.
pub(super) fn check(
    manifest: &Path,
    d: &Value,
    p: &Package,
    krate: &str,
    engine_packages: &Path,
    written: &BTreeMap<String, PathBuf>,
) -> anyhow::Result<()> {
    let dir = linked_dir(p, krate, written);
    let theirs = d["path"].as_str().map(PathBuf::from);
    if theirs.as_deref().is_some_and(|t| same_dir(t, &dir)) {
        return Ok(());
    }
    let key = d["rename"].as_str().unwrap_or(krate);
    let features: Vec<String> = d["features"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f.as_str().map(str::to_string))
        .collect();
    let defaults = d["uses_default_features"].as_bool().unwrap_or(true);
    let write = line(key, krate, &spelled(&dir, manifest), &features, defaults);
    let is = match &theirs {
        Some(t) if sources::plain(t).starts_with(sources::plain(engine_packages)) => format!(
            "the copy the engine carries, {}",
            project::shown(&sources::plain(t))
        ),
        Some(t) => format!("the crate at {}", project::shown(&sources::plain(t))),
        None => format!(
            "from {}, not a folder",
            d["source"].as_str().unwrap_or("a registry")
        ),
    };
    let moves = if p.source.is_some() {
        ". The folder moves with each version flint.toml's line takes; `flint build` \
         names the line again when it does"
    } else if dir != crate_dir(p, krate) {
        ". The folder moves with the package's version; `flint build` names the line \
         again when it does"
    } else {
        ""
    };
    anyhow::bail!(
        "{}: its `{key}` dependency is {is}, and the build takes {}, whose `{krate}` is \
         {}: the binary would link that copy while the game's flint and flint-player link \
         this one. Write `{write}` under [dependencies]{moves}",
        project::shown(manifest),
        taken_at(p, krate, written),
        project::shown(&dir),
    )
}

/// When `cargo metadata` can't read the game: a `Cargo.toml` under `root`
/// whose dependency names a folder under `.flint/packages/` that this build
/// no longer writes out (a version flint.toml's line has moved on from),
/// said with the line to write for each of `listed`'s packages that has
/// the crate now (a sourced one's, or a game package's crate written out
/// for `written`, #2199). None when no line names such a folder.
pub(super) fn stale(
    root: &Path,
    listed: &[&Package],
    written: &BTreeMap<String, PathBuf>,
) -> Option<String> {
    let fetched = sources::plain(&root.join(FETCHED_DIR));
    let mut said = Vec::new();
    for file in cargo_files(root) {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Ok(toml) = text.parse::<toml::Table>() else {
            continue;
        };
        let at = file.parent().unwrap_or(Path::new(""));
        for (key, spec) in dependency_lines(&toml) {
            let Some(path) = spec.get("path").and_then(|p| p.as_str()) else {
                continue;
            };
            let named = sources::plain(&at.join(path));
            let Ok(rest) = named.strip_prefix(&fetched) else {
                continue;
            };
            let Some(Component::Normal(folder)) = rest.components().next() else {
                continue;
            };
            if fetched.join(folder).join("package.toml").is_file() {
                continue;
            }
            let krate = spec
                .get("package")
                .and_then(|p| p.as_str())
                .unwrap_or(&key)
                .to_string();
            let folder = folder.to_string_lossy();
            let now = listed
                .iter()
                .filter(|p| p.source.is_some() || written.contains_key(&krate))
                .find(|p| p.provides.crates.contains(&krate));
            let fix = match now {
                Some(p) => {
                    let mut spec = spec.clone();
                    let dir = linked_dir(p, &krate, written);
                    spec.insert("path".into(), toml::Value::String(spelled(&dir, &file)));
                    format!(
                        "the build takes {} now, written out at {}. Write `{key} = {}` there",
                        taken_at(p, &krate, written),
                        project::shown(&dir),
                        toml::Value::Table(spec)
                    )
                }
                None => format!(
                    "flint.toml takes no package with `{krate}` from a source now. Take the \
                     line out, or depend on the crate where the package is"
                ),
            };
            said.push(format!(
                "{}: its `{key}` dependency is {}, the copy of {folder} an earlier build wrote \
                 out and this one doesn't: {fix}",
                project::shown(&file),
                project::shown(&named)
            ));
        }
    }
    (!said.is_empty()).then(|| said.join("\n"))
}

/// Each dependency line of a manifest with a table value: its own kinds,
/// each target's, and `[workspace.dependencies]`.
fn dependency_lines(toml: &toml::Table) -> Vec<(String, toml::Table)> {
    const KINDS: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];
    let mut tables: Vec<&toml::Table> = KINDS
        .iter()
        .filter_map(|k| toml.get(*k).and_then(|t| t.as_table()))
        .collect();
    if let Some(targets) = toml.get("target").and_then(|t| t.as_table()) {
        for target in targets.values().filter_map(|t| t.as_table()) {
            tables.extend(
                KINDS
                    .iter()
                    .filter_map(|k| target.get(*k).and_then(|t| t.as_table())),
            );
        }
    }
    if let Some(ws) = toml
        .get("workspace")
        .and_then(|w| w.get("dependencies"))
        .and_then(|t| t.as_table())
    {
        tables.push(ws);
    }
    tables
        .into_iter()
        .flat_map(|t| t.iter())
        .filter_map(|(k, v)| Some((k.clone(), v.as_table()?.clone())))
        .collect()
}

/// The `Cargo.toml` files a game's workspace can hold: the root's and
/// those a few folders down, past build output, git, `.flint` and the
/// engine.
fn cargo_files(root: &Path) -> Vec<PathBuf> {
    const SKIP: [&str; 4] = ["target", "engine", "node_modules", "dist"];
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let file = dir.join("Cargo.toml");
        if file.is_file() {
            out.push(file);
        }
        if depth == 3 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || SKIP.contains(&name.as_ref()) {
                continue;
            }
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push((entry.path(), depth + 1));
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_keeps_what_the_dependency_had() {
        assert_eq!(
            line(
                "flint-toy",
                "flint-toy",
                ".flint/packages/toy-0.2.0/crates/flint-toy",
                &["player".into()],
                true
            ),
            "flint-toy = { path = \".flint/packages/toy-0.2.0/crates/flint-toy\", \
             features = [\"player\"] }"
        );
        assert_eq!(
            line("toy", "flint-toy", "x", &[], false),
            "toy = { path = \"x\", package = \"flint-toy\", default-features = false }"
        );
    }

    fn package(dir: &Path, name: &str, version: &str, source: Option<&str>) -> Package {
        let file = dir.join("package.toml");
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            &file,
            format!(
                "[package]\nname = \"{name}\"\nversion = \"{version}\"\ntier = \"feature\"\n\
                 summary = \"s\"\nengine = \"*\"\n\n[rust]\nplayer = \"flint-{name}\"\n\n\
                 [provides]\ncrates = [\"flint-{name}\"]\n"
            ),
        )
        .unwrap();
        let mut p = flint_core::package::read(&file).unwrap();
        p.source = source.map(str::to_string);
        p
    }

    #[test]
    fn a_line_naming_a_version_no_longer_written_out_says_the_new_one() {
        let root = std::env::temp_dir().join(format!("flint-copies-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let now = root.join(".flint/packages/toy-0.2.0");
        let toy = package(&now, "toy", "0.2.0", Some("file:///toys"));
        std::fs::create_dir_all(root.join("game")).unwrap();
        std::fs::write(
            root.join("game/Cargo.toml"),
            "[package]\nname = \"g\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
             flint-toy = { path = \"../.flint/packages/toy-0.1.0/crates/flint-toy\", \
             features = [\"player\"] }\n\
             fine = { path = \"../.flint/packages/toy-0.2.0/crates/flint-toy\" }\n",
        )
        .unwrap();
        let said = stale(&root, &[&toy], &BTreeMap::new()).expect("the 0.1.0 line is stale");
        assert!(
            said.contains("the copy of toy-0.1.0 an earlier build wrote out"),
            "{said}"
        );
        assert!(said.contains("`toy` 0.2.0 from file:///toys"), "{said}");
        assert!(
            said.contains(
                "flint-toy = { features = [\"player\"], path = \
                 \"../.flint/packages/toy-0.2.0/crates/flint-toy\" }"
            ),
            "{said}"
        );
        assert!(!said.contains("`fine`"), "{said}");
        // Taken from a source no more
        let said = stale(&root, &[], &BTreeMap::new()).unwrap();
        assert!(said.contains("takes no package with `flint-toy`"), "{said}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
