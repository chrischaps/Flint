//! The engine from a tag (#2176, ADR 0145 section 11): a game whose
//! `flint.toml` says `[engine] tag = "engine-v0.3.0"` builds on that
//! release of the engine repository, checked out once a machine in the user
//! cache and shared by every game on the tag, in place of an `engine/`
//! subtree.
//!
//! - **The repository** is `[engine] git`, else section 5's default source
//!   (`FLINT_PACKAGE_SOURCE`, `[sources] default`, the engine repository),
//!   mirrored in the same bare, treeless mirror the packages read
//!   (`build_source.rs`).
//! - **The checkout** is a worktree of that mirror at
//!   `<engines>/<host>/<owner>/<repo>/<tag>/`, where `<engines>` is
//!   `FLINT_PACKAGE_CACHE/engines` when that is set, else the user cache's
//!   `flint/engines`. Git fetches the trees and blobs the treeless mirror
//!   lacks as it checks out, in a handful of batches (2,786 files in 2.6 s,
//!   four fetches, measured over `file://`).
//! - **The commit** is the one `flint.lock`'s `[engine]` names while it
//!   names this tag and repository, else the one the tag names now; a tag
//!   that has moved since the lock is built at the lock's commit, and said.
//!   `--locked` fetches once and refuses a moved tag.
//! - **The record**, `.flint/engine.toml` ([`Checkout`]), names the folder
//!   for every reader: flint-core reads `engine/` in `[project] schemas`
//!   through it, and [`super::find_engine`] builds in it.
//!
//! Flint never runs git on the game's own repository; the checkout is the
//! engine's, in the cache.

use super::sources::{self, Mirror};
use super::*;
use flint_core::package::engine::{Checkout, TAG_PREFIX};
use flint_core::package::lock::Lock;

/// What [`ensure`] did: what is worth saying (a moved tag), a line each.
pub(crate) struct Ensured {
    pub lines: Vec<String>,
}

/// Check out `project`'s tagged engine, when `[engine]` names one, and write
/// the record; `Ok(None)` for a game with no `[engine]` table. `offline`
/// fetches nothing; `locked` (`--locked`) fetches the mirror once so a moved
/// tag is seen, and refuses it; `retake` passes the lock's commit over for
/// the one the tag names now (`flint package update engine`).
pub(crate) fn ensure(
    project: &Project,
    offline: bool,
    locked: bool,
    retake: bool,
) -> Result<Option<Ensured>> {
    let Some(e) = &project.engine else {
        return Ok(None);
    };
    let tag = e.tag.as_str();
    let url = e.url(project.package_source.as_deref());
    flint_core::package::source::check_url(&url)
        .map_err(|why| anyhow::anyhow!("[engine]'s repository {why}"))?;
    let steer = Lock::read_in(&project.root)
        .and_then(Result::ok)
        .map(|l| l.engine)
        .filter(|le| !retake && le.tag.as_deref() == Some(tag) && le.source == url)
        .and_then(|le| le.commit);
    let record = Checkout::read_in(&project.root);

    // Built already at the lock's commit: nothing to fetch, offline or not
    if let (Some(r), Some(commit), false) = (&record, &steer, locked) {
        if r.tag == tag && r.source == url && &r.commit == commit && at_commit(&r.dir, commit) {
            return Ok(Some(Ensured { lines: Vec::new() }));
        }
    }

    let mut mirror = Mirror::open(&url, offline)?;
    let mut now = tag_commit(&mirror, tag);
    let stale = match &steer {
        Some(c) => now.as_deref() != Some(c.as_str()),
        None => now.is_none(),
    };
    if !offline && !mirror.fetched && (locked || stale) {
        mirror = mirror.fetch("the engine", offline)?;
        now = tag_commit(&mirror, tag);
    }
    let mut lines = Vec::new();
    let commit = match (steer, now) {
        (Some(was), Some(now)) if was == now => now,
        (Some(was), now) => {
            if locked {
                bail!(
                    "--locked, and flint.lock names the engine {tag} at commit {was}, while {url}'s \
                     tag names {} now: run `flint build` without --locked to build the locked \
                     commit, or `flint package update engine` to take the new one",
                    now.as_deref().unwrap_or("nothing (the tag is gone)")
                );
            }
            ensure_commit(&mirror, &was, offline)?;
            lines.push(match now {
                Some(now) => format!(
                    "the engine: {tag} names {} in {url} now, and flint.lock names {}: building \
                     the locked commit (`flint package update engine` takes the new one)",
                    sources::short(&now),
                    sources::short(&was)
                ),
                None => format!(
                    "the engine: {url} has no tag {tag} now: building the commit flint.lock \
                     names, {}",
                    sources::short(&was)
                ),
            });
            was
        }
        (None, Some(now)) => now,
        (None, None) => bail!(
            "[engine] tag = \"{tag}\": {url} has no such tag{} (`flint package info engine` \
             lists the engine's releases)",
            if offline {
                " in the mirror, and --offline fetches nothing"
            } else {
                ""
            }
        ),
    };
    let dir = PathBuf::from(
        sources::plain(&engines_root()?.join(key_of(&url)).join(tag))
            .to_string_lossy()
            .replace('\\', "/"),
    );
    check_out(&mirror, &dir, &commit, offline)
        .with_context(|| format!("checking out the engine {tag} from {url}"))?;
    let checkout = Checkout {
        tag: tag.to_string(),
        source: url,
        commit,
        dir,
    };
    if record.as_ref() != Some(&checkout) {
        let file = project
            .root
            .join(flint_core::package::engine::CHECKOUT_FILE);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&file, checkout.to_text())
            .with_context(|| format!("writing {}", project::shown(&file)))?;
    }
    Ok(Some(Ensured { lines }))
}

/// The folder tagged engines are checked out in: `FLINT_PACKAGE_CACHE`'s
/// `engines/` when that is set, else the user cache's `flint/engines`.
pub(crate) fn engines_root() -> Result<PathBuf> {
    if let Some(dir) = flint_core::env::PACKAGE_CACHE.path() {
        return Ok(dir.join("engines"));
    }
    dirs::cache_dir()
        .map(|d| d.join("flint").join("engines"))
        .context("this machine has no user cache folder for the engines: set FLINT_PACKAGE_CACHE")
}

/// `<host>/<owner>/<repo>` for `url`: its mirror's path less `.git`.
fn key_of(url: &str) -> PathBuf {
    let mut path = sources::mirror_path(url);
    if let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) {
        path.set_file_name(name.trim_end_matches(".git"));
    }
    path
}

/// The commit `tag` names in the mirror: its release's (an annotated
/// `engine-v` tag), else any tag of that name.
fn tag_commit(mirror: &Mirror, tag: &str) -> Option<String> {
    mirror
        .releases
        .iter()
        .find(|r| r.tag == tag && r.name == "engine")
        .map(|r| r.commit.clone())
        .or_else(|| mirror.commit_of(&format!("refs/tags/{tag}")))
}

/// Fetch `commit` into the mirror when it lacks it (a lock's commit the
/// tag no longer names).
fn ensure_commit(mirror: &Mirror, commit: &str, offline: bool) -> Result<()> {
    if mirror.commit_of(commit).is_some() {
        return Ok(());
    }
    if offline {
        bail!(
            "--offline, and the mirror of {} ({}) lacks commit {commit}, which flint.lock's \
             [engine] names",
            mirror.url,
            project::shown(&mirror.dir)
        );
    }
    crate::output::progress!(
        "fetching {commit} of {}, which flint.lock names",
        mirror.url
    );
    sources::git(
        &[
            "-C".as_ref(),
            mirror.dir.as_os_str(),
            "fetch".as_ref(),
            "--quiet".as_ref(),
            "--filter=tree:0".as_ref(),
            "origin".as_ref(),
            commit.as_ref(),
        ],
        false,
    )
    .with_context(|| format!("flint.lock's [engine] names commit {commit}, which {} no longer has: take the [engine] table out of flint.lock to build what the tag names now", mirror.url))?;
    Ok(())
}

/// Whether `dir` is a checkout at `commit` that `flint build` can build in.
fn at_commit(dir: &Path, commit: &str) -> bool {
    is_engine_workspace(dir) && head_of(dir).as_deref() == Some(commit)
}

/// The commit a checkout's HEAD is at.
fn head_of(dir: &Path) -> Option<String> {
    if !dir.join(".git").exists() {
        return None;
    }
    sources::git(
        &[
            "-C".as_ref(),
            dir.as_os_str(),
            "rev-parse".as_ref(),
            "--verify".as_ref(),
            "--quiet".as_ref(),
            "HEAD".as_ref(),
        ],
        true,
    )
    .ok()
    .map(|s| s.trim().to_string())
}

/// `dir` a worktree of the mirror at `commit`: made when it isn't there,
/// moved when it is at another commit (a tag that moved), left alone when
/// it is right. A folder there that is no checkout is refused, named.
fn check_out(mirror: &Mirror, dir: &Path, commit: &str, offline: bool) -> Result<()> {
    if at_commit(dir, commit) {
        return Ok(());
    }
    let m = mirror.dir.as_os_str();
    if head_of(dir).is_some() {
        crate::output::progress!(
            "moving the engine at {} to {}",
            project::shown(dir),
            sources::short(commit)
        );
        sources::git(
            &[
                "-C".as_ref(),
                dir.as_os_str(),
                "checkout".as_ref(),
                "--quiet".as_ref(),
                "--detach".as_ref(),
                "--force".as_ref(),
                commit.as_ref(),
            ],
            offline,
        )?;
    } else {
        if dir.exists() {
            let empty = std::fs::read_dir(dir).map_or(true, |mut d| d.next().is_none());
            if !empty {
                bail!(
                    "{} is there and is no engine checkout: delete it and run `flint build` again",
                    project::shown(dir)
                );
            }
            std::fs::remove_dir(dir)?;
        }
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // A worktree whose folder was deleted by hand is still registered
        sources::git(
            &["-C".as_ref(), m, "worktree".as_ref(), "prune".as_ref()],
            true,
        )?;
        crate::output::progress!(
            "checking out the engine at {} into {}",
            sources::short(commit),
            project::shown(dir)
        );
        sources::git(
            &[
                "-C".as_ref(),
                m,
                "worktree".as_ref(),
                "add".as_ref(),
                "--quiet".as_ref(),
                "--detach".as_ref(),
                "--force".as_ref(),
                dir.as_os_str(),
                commit.as_ref(),
            ],
            offline,
        )?;
    }
    anyhow::ensure!(
        is_engine_workspace(dir),
        "{} at {} is no Flint engine workspace (no Cargo.toml with crates/flint-player and \
         crates/flint-cli): is the tag an `{TAG_PREFIX}` release of the engine repository?",
        project::shown(dir),
        sources::short(commit)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_engine_is_kept_under_its_repository_and_tag() {
        assert_eq!(
            key_of("https://github.com/chrischaps/Flint").join("engine-v0.3.0"),
            Path::new("github.com/chrischaps/Flint/engine-v0.3.0")
        );
        assert_eq!(
            key_of("git@github.com:chrischaps/Flint.git"),
            Path::new("github.com/chrischaps/Flint")
        );
    }
}
