//! `flint.lock` (#2172, ADR 0145 section 10): what `flint build` resolved,
//! written beside `flint.toml` and held by `--locked`.
//!
//! - [`lock_of`] is the lock a build of what is on disk makes: the kernel's
//!   `api` and how the engine is carried, then every package in the build
//!   but the kernel. A carried one is its version; a sourced one is its
//!   source, tag, commit and files hash, from the record
//!   (`.flint/packages/sources.toml`) the resolver just wrote.
//! - [`settle`] writes it when it differs from the file there (by what it
//!   says, so a CRLF checkout of the same lock is left alone), or under
//!   `--locked` refuses any difference, naming each package and both values.
//! - [`stale`] is the same comparison for a reader that doesn't resolve
//!   (`flint check`, `flint bundle`, `flint export web`): the lock a build
//!   would write from what `.flint/packages/` holds now, a path package's
//!   folder hashed again, and the engine's packages as they are on disk.
//!
//! A game with no `[packages]` table has no lock, and nothing here runs.

use super::*;
use flint_core::package::lock::{self as lockfile, Lock, Locked, LockedEngine};
use flint_core::package::source::{Fetched, From};
use flint_core::package::{InUse, PackageList, Wanted};

/// What a build did with the lock.
#[derive(Debug, Clone)]
pub(crate) struct Settled {
    pub file: PathBuf,
    /// Whether this build wrote the file.
    pub written: bool,
    /// What differs from the lock that was there, a line each (every
    /// package, for a new lock).
    pub changes: Vec<String>,
}

/// The lock beside `project`'s `flint.toml`, read. `Ok(None)` when there
/// is none, or (without `locked`) when it doesn't read, which a build then
/// writes again.
pub(super) fn read(project: &Project, locked: bool) -> Result<Option<Lock>> {
    let file = project.root.join(lockfile::LOCK_FILE);
    match Lock::read_in(&project.root) {
        None => Ok(None),
        Some(Ok(lock)) => Ok(Some(lock)),
        Some(Err(why)) if locked => bail!(
            "--locked, and {} doesn't read ({why}): run `flint build` without --locked to write it \
             again, and commit it",
            project::shown(&file)
        ),
        Some(Err(_)) => Ok(None),
    }
}

/// `[engine]`: the kernel's `api`, `subtree` for the game's own `engine/`
/// (and the engine commit its last subtree pull names), the repository,
/// tag and commit for the release `[engine] tag` names (#2176), else
/// `path`. A
/// commit git can't find (a shallow clone) keeps the one `old` names, so a
/// CI checkout writes what the machine with the history did.
pub(crate) fn engine_entry(
    project: &Project,
    engine: &Path,
    api: &str,
    old: Option<&Lock>,
) -> LockedEngine {
    if let Some(c) = flint_core::package::engine::Checkout::read_in(&project.root)
        .filter(|c| project.engine.as_ref().is_some_and(|e| e.tag == c.tag))
        .filter(|c| normal(&c.dir) == normal(engine))
    {
        return LockedEngine {
            api: api.to_string(),
            source: c.source,
            tag: Some(c.tag),
            commit: Some(c.commit),
        };
    }
    let subtree = normal(&project.root.join("engine")) == normal(engine);
    let source = if subtree {
        lockfile::SUBTREE
    } else {
        lockfile::PATH
    };
    let mut commit = if subtree {
        subtree_commit(&project.root)
    } else {
        None
    };
    if commit.is_none() {
        commit = old
            .map(|l| &l.engine)
            .filter(|e| e.api == api && e.source == source)
            .and_then(|e| e.commit.clone());
    }
    LockedEngine {
        api: api.to_string(),
        source: source.to_string(),
        tag: None,
        commit,
    }
}

/// The engine commit the game's `engine/` subtree was last pulled at: the
/// `git-subtree-split` of the newest commit whose message says
/// `git-subtree-dir: engine`. None outside git, or with no such commit.
fn subtree_commit(root: &Path) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "log",
            "-1",
            "--format=%B",
            "--extended-regexp",
            "--grep=^git-subtree-dir: (.*/)?engine/?$",
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.trim().strip_prefix("git-subtree-split:"))
        .map(|c| c.trim().to_string())
        .filter(|c| c.len() >= 7 && c.chars().all(|c| c.is_ascii_hexdigit()))
}

/// The lock of a build: `engine`, then each package of `packages` that
/// `on` lets in but the kernel. A package in `fetched` from a source is its
/// source, tag, commit and files; a path one names the folder as `list`
/// writes it; every other is its version, carried by the engine or the
/// game's own.
pub(crate) fn lock_of(
    list: &PackageList,
    packages: &Packages,
    on: impl Fn(&str) -> bool,
    fetched: &Fetched,
    engine: LockedEngine,
) -> Lock {
    let mut lock = Lock {
        engine,
        ..Lock::default()
    };
    for p in packages.packages.iter().filter(|p| on(&p.name)) {
        if p.tier == Tier::Kernel {
            continue;
        }
        // A carried package written out again, or a game's own written out
        // for cargo (#2199), is locked as what it is: its version
        let row = fetched
            .get(&p.name)
            .filter(|r| r.source != lockfile::ENGINE && !r.for_cargo_only());
        let entry = match row {
            Some(row) => {
                let path = match list.get(&p.name).map(|l| &l.wanted) {
                    Some(Wanted::Source(src)) => match &src.from {
                        From::Path(folder) => Some(folder.to_string_lossy().replace('\\', "/")),
                        From::Git { .. } => None,
                    },
                    _ => None,
                };
                match path {
                    Some(path) => Locked {
                        version: p.version.clone(),
                        source: lockfile::PATH.into(),
                        path: Some(path),
                        files: row.files.clone(),
                        ..Locked::default()
                    },
                    None => Locked {
                        version: p.version.clone(),
                        source: row.source.clone(),
                        // A `rev` pin has no tag: its record says `rev <hex>`
                        tag: row.tag.clone().filter(|t| !t.starts_with("rev ")),
                        commit: row.commit.clone(),
                        files: row.files.clone(),
                        ..Locked::default()
                    },
                }
            }
            None if p.tier == Tier::Game => Locked::carried(&p.version, lockfile::GAME),
            None => Locked::carried(&p.version, lockfile::ENGINE),
        };
        lock.packages.insert(p.name.clone(), entry);
    }
    lock
}

/// Write `now` beside `flint.toml` when it says something else than the
/// lock there (`old`, as [`read`] gave it), or under `locked` refuse any
/// difference. A missing lock is refused by `locked`, and written by a
/// build.
pub(super) fn settle(
    project: &Project,
    now: &Lock,
    old: Option<&Lock>,
    locked: bool,
) -> Result<Settled> {
    let file = project.root.join(lockfile::LOCK_FILE);
    if locked {
        let Some(old) = old else {
            bail!(
                "--locked, and there is no {} beside {}: run `flint build` without --locked to \
                 write it, and commit it",
                lockfile::LOCK_FILE,
                project::MANIFEST_FILE
            );
        };
        let changes = old.changes(now);
        if !changes.is_empty() {
            bail!(
                "--locked, and this build differs from {}:\n  {}\nRun `flint build` without \
                 --locked to write the lock again, and commit it",
                project::shown(&file),
                changes.join("\n  ")
            );
        }
        return Ok(Settled {
            file,
            written: false,
            changes,
        });
    }
    if old == Some(now) {
        return Ok(Settled {
            file,
            written: false,
            changes: Vec::new(),
        });
    }
    let changes = match old {
        Some(old) => old.changes(now),
        None if file.is_file() => vec![format!(
            "{} didn't read: written again",
            lockfile::LOCK_FILE
        )],
        None => vec![format!(
            "{} written: {} package{} and the engine",
            lockfile::LOCK_FILE,
            now.packages.len(),
            if now.packages.len() == 1 { "" } else { "s" }
        )],
    };
    std::fs::write(&file, now.to_text().as_bytes())
        .with_context(|| format!("writing {}", project::shown(&file)))?;
    Ok(Settled {
        file,
        written: true,
        changes,
    })
}

/// What a lock beside `project`'s `flint.toml` and a build of what is on
/// disk disagree on, for a reader that doesn't resolve: `None` when the
/// project has no `[packages]` or no lock, or when its list doesn't resolve
/// (its own diagnostics say why). A lock that doesn't read is one line.
pub(crate) fn stale(project: &Project) -> Option<(PathBuf, Vec<String>)> {
    let list = project.packages.as_ref()?;
    let file = project.root.join(lockfile::LOCK_FILE);
    let old = match Lock::read_in(&project.root)? {
        Ok(lock) => lock,
        Err(why) => {
            return Some((
                file,
                vec![format!(
                    "{} doesn't read ({why}): run `flint build`",
                    lockfile::LOCK_FILE
                )],
            ))
        }
    };
    // Each line against its table first: this needs no resolve, so a line
    // the record no longer matches (a `bad-manifest` of its own) is said too
    let mut changes = line_changes(list, &old);
    let named: Vec<String> = changes
        .iter()
        .filter_map(|c| c.split(':').next().map(str::to_string))
        .collect();
    let mut rest = whole_changes(project, list, &old).unwrap_or_default();
    rest.retain(|c| !named.iter().any(|n| c.starts_with(&format!("{n}:"))));
    changes.extend(rest);
    (!changes.is_empty()).then_some((file, changes))
}

/// Each `[packages]` line that the lock's table for it no longer meets: a
/// range that doesn't admit its version, another repository, folder or tag.
fn line_changes(list: &PackageList, lock: &Lock) -> Vec<String> {
    let mut out = Vec::new();
    for entry in &list.entries {
        let Some(held) = lock.packages.get(&entry.name) else {
            continue;
        };
        let name = &entry.name;
        if let Some(req) = entry.wanted.requirement() {
            if !flint_core::package::admits(req, &held.version) {
                out.push(format!(
                    "{name}: flint.toml asks for {req:?}, and flint.lock names {}",
                    held.said()
                ));
                continue;
            }
        }
        let Wanted::Source(src) = &entry.wanted else {
            continue;
        };
        let moved = match &src.from {
            From::Git { url, pin } => {
                let tag = match pin {
                    Some(flint_core::package::source::Pin::Tag(t)) => Some(t),
                    _ => None,
                };
                if &held.source != url {
                    Some(format!("flint.toml names {url}"))
                } else if tag.is_some_and(|t| held.tag.as_ref() != Some(t)) {
                    Some(format!("flint.toml pins {}", tag.unwrap()))
                } else {
                    None
                }
            }
            From::Path(folder) => {
                let folder = folder.to_string_lossy().replace('\\', "/");
                (held.source != lockfile::PATH || held.path.as_deref() != Some(&folder))
                    .then(|| format!("flint.toml names the folder {folder}"))
            }
        };
        if let Some(moved) = moved {
            out.push(format!(
                "{name}: {moved}, and flint.lock names {}",
                held.said()
            ));
        }
    }
    out
}

/// The whole lock a build of what is on disk would write, against `old`:
/// `None` when the list doesn't resolve (its own diagnostics say why).
fn whole_changes(project: &Project, list: &PackageList, old: &Lock) -> Option<Vec<String>> {
    let packages = super::super::package::project_packages(project).ok()?;
    let in_use = InUse::resolve(list, &packages).ok()?;
    let mut fetched = flint_core::package::source::fetched_in(&project.root);
    // A path package's folder as it is now: edited since the build, the
    // files differ
    let base = list.file.parent().unwrap_or(Path::new("."));
    for row in &mut fetched.packages {
        if let Some(Wanted::Source(src)) = list.get(&row.name).map(|l| &l.wanted) {
            if let From::Path(folder) = &src.from {
                if let Ok(files) = sources::folder_files(&base.join(folder)) {
                    row.files = Some(lockfile::files_hash(&files));
                }
            }
        }
    }
    let api = packages
        .packages
        .iter()
        .find(|p| p.tier == Tier::Kernel)
        .and_then(|p| p.api.clone())?;
    let engine = match find_engine(project, None) {
        Ok((engine, _)) => engine_entry(project, &engine, &api, Some(old)),
        Err(_) => old.engine.clone(),
    };
    let now = lock_of(list, &packages, |n| in_use.is_on(n), &fetched, engine);
    Some(old.changes(&now))
}
