//! What `flint package add|remove|update|outdated|info` (#2173) share: the
//! game as the commands see it (its `flint.toml` as a document, its
//! packages, its lock, its engine), the releases a source's tags state, and
//! the pick over them (ADR 0145 sections 5 to 7).

use super::{project_packages, shown};
use crate::commands::build::{self, sources};
use anyhow::{bail, Context, Result};
use flint_core::package::lock::Lock;
use flint_core::package::source::{From, Pin};
use flint_core::package::{admits, InUse, Listed, Package, Packages, Tier, Wanted};
use flint_core::project::{self, Project};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

pub(super) use sources::Release;

/// The game the working directory is in, read once for a command.
pub(super) struct Game {
    pub project: Project,
    /// Its `flint.toml`.
    pub file: PathBuf,
    /// Every package its list is held to: the engine's, the game's own, and
    /// what `flint build` fetched.
    pub packages: Packages,
    /// The kernel's `api`.
    pub api: String,
    /// Its `flint.lock`, when there is one that reads.
    pub lock: Option<Lock>,
    /// Whether the engine is the game's own `engine/` subtree (section 11).
    pub subtree: bool,
    /// The engine's folder, when there is one `flint build` can build in.
    pub engine: Option<PathBuf>,
}

impl Game {
    pub fn open() -> Result<Game> {
        let project = Project::current()?;
        let file = project.root.join(project::MANIFEST_FILE);
        anyhow::ensure!(
            file.is_file(),
            "{} has no {}: the package commands edit a game's list (`flint init` writes one)",
            shown(&project.root),
            project::MANIFEST_FILE
        );
        let packages = project_packages(&project)?;
        let api = packages
            .packages
            .iter()
            .find(|p| p.tier == Tier::Kernel)
            .and_then(|p| p.api.clone())
            .context("the engine's packages have no kernel with an `api`")?;
        let lock = Lock::read_in(&project.root).and_then(Result::ok);
        let (engine, subtree) = match build::engine_of(&project) {
            Ok((dir, subtree)) => (Some(dir), subtree),
            Err(_) => (None, false),
        };
        Ok(Game {
            project,
            file,
            packages,
            api,
            lock,
            subtree,
            engine,
        })
    }

    /// The repository the engine's `engine-v*` tags are read from: the
    /// `[engine]` table's (#2176), else the default source (section 5).
    pub fn engine_source(&self) -> Result<String> {
        match &self.project.engine {
            Some(e) => Ok(e.url(self.project.package_source.as_deref())),
            None => sources::default_source_of(&self.project),
        }
    }

    /// Whether the engine is the release an `[engine] tag` names (#2176).
    pub fn tagged(&self) -> bool {
        self.project.engine.is_some()
    }

    /// The `[packages]` line of `name`, if the list has one.
    pub fn line(&self, name: &str) -> Option<&Listed> {
        self.project.packages.as_ref().and_then(|l| l.get(name))
    }

    /// Every package in the build, by name: the list held to the
    /// manifests, or (with no table, or one that doesn't resolve yet) the
    /// kernel, the standard packages not set false and every line.
    pub fn in_build(&self) -> BTreeSet<String> {
        let Some(list) = &self.project.packages else {
            return self
                .packages
                .packages
                .iter()
                .map(|p| p.name.clone())
                .collect();
        };
        if let Ok(u) = InUse::resolve(list, &self.packages) {
            return u.on;
        }
        let mut on: BTreeSet<String> = self
            .packages
            .packages
            .iter()
            .filter(|p| matches!(p.tier, Tier::Kernel | Tier::Standard) && !list.is_off(&p.name))
            .map(|p| p.name.clone())
            .collect();
        on.extend(
            list.entries
                .iter()
                .filter(|e| e.wanted != Wanted::Off)
                .map(|e| e.name.clone()),
        );
        on
    }

    /// The version `name` resolved to: the lock's, else the manifest's.
    pub fn version_now(&self, name: &str) -> Option<String> {
        if let Some(l) = self.lock.as_ref().and_then(|l| l.packages.get(name)) {
            return Some(l.version.clone());
        }
        self.packages.get(name).map(|p| p.version.clone())
    }

    /// Where `name`'s releases are read: its line's repository, else the
    /// default source (section 5). A path line has none.
    pub fn source_of(&self, name: &str) -> Result<Option<String>> {
        match self.line(name).map(|l| &l.wanted) {
            Some(Wanted::Source(src)) => match &src.from {
                From::Git { url, .. } => Ok(Some(url.clone())),
                From::Path(_) => Ok(None),
            },
            _ => sources::default_source_of(&self.project).map(Some),
        }
    }

    /// The `tag` or `rev` a git line pins, if it does.
    pub fn pin_of(&self, name: &str) -> Option<Pin> {
        match self.line(name).map(|l| &l.wanted) {
            Some(Wanted::Source(src)) => match &src.from {
                From::Git { pin, .. } => pin.clone(),
                From::Path(_) => None,
            },
            _ => None,
        }
    }

    /// The packages in the build that require `name`, by name.
    pub fn required_by(&self, name: &str, on: &BTreeSet<String>) -> Vec<&Package> {
        self.packages
            .packages
            .iter()
            .filter(|p| p.name != name && on.contains(&p.name) && p.requires.contains_key(name))
            .collect()
    }
}

/// `sprite@^0.4` as (`sprite`, `Some("^0.4")`), each part checked.
pub(super) fn split_spec(spec: &str) -> Result<(String, Option<String>)> {
    let (name, req) = match spec.split_once('@') {
        Some((n, r)) => (n.trim(), Some(r.trim())),
        None => (spec.trim(), None),
    };
    if !flint_core::package::is_name(name) {
        bail!("`{name}` is no package name (lowercase letters, digits and `-`)");
    }
    if let Some(r) = req {
        if let Err(e) = semver::VersionReq::parse(r) {
            bail!("`{r}` is no version requirement ({e}): write `{name}@^0.2`, say");
        }
    }
    Ok((name.to_string(), req.map(str::to_string)))
}

/// The range a line is written with for a version it resolved: `^0.2.7`
/// (ADR 0145 section 14), never `"*"`.
pub(super) fn range_on(version: &str) -> String {
    format!("^{version}")
}

/// Each source's releases, read once a command: cloned or fetched unless
/// `offline` (section 4), a failure kept so each package that reads there
/// says it.
pub(super) struct Releases {
    pub offline: bool,
    read: BTreeMap<String, Result<Vec<Release>, String>>,
}

impl Releases {
    pub fn new(offline: bool) -> Releases {
        Releases {
            offline,
            read: BTreeMap::new(),
        }
    }

    /// Every release `url`'s tags state, newest first.
    pub fn of(&mut self, url: &str) -> Result<&[Release], String> {
        let offline = self.offline;
        let read = self
            .read
            .entry(url.to_string())
            .or_insert_with(|| sources::releases_in(url, offline).map_err(|e| format!("{e:#}")));
        match read {
            Ok(r) => Ok(r.as_slice()),
            Err(e) => Err(e.clone()),
        }
    }

    /// `name`'s releases in `url`, newest first.
    pub fn named(&mut self, url: &str, name: &str) -> Result<Vec<Release>> {
        let all = self.of(url).map_err(anyhow::Error::msg)?;
        Ok(all.iter().filter(|r| r.name == name).cloned().collect())
    }
}

/// The newest release of `releases` that meets `req` (a pre-release only
/// when it names one) and whose `engine` range admits `api`: the pick's
/// rule for one package (section 7).
pub(super) fn newest<'r>(releases: &'r [Release], req: &str, api: &str) -> Option<&'r Release> {
    releases
        .iter()
        .filter(|r| sources::meets(req, &r.version) && admits(&r.engine, api))
        .max_by(|a, b| a.version.cmp(&b.version))
}

/// The newest stable release that meets `req` whatever kernel it needs.
pub(super) fn newest_any<'r>(releases: &'r [Release], req: &str) -> Option<&'r Release> {
    releases
        .iter()
        .filter(|r| sources::meets(req, &r.version))
        .max_by(|a, b| a.version.cmp(&b.version))
}

/// The newest stable release whatever its range or kernel.
pub(super) fn newest_stable(releases: &[Release]) -> Option<&Release> {
    releases
        .iter()
        .filter(|r| r.version.pre.is_empty())
        .max_by(|a, b| a.version.cmp(&b.version))
}

/// Whether `range`, which doesn't admit `api`, lies below it (#2246): a
/// release for an older kernel than the game's, which no engine move
/// should be offered for (it would be a downgrade). A range lies above
/// `api` when one of its comparators fails it for being too low; else
/// below. What doesn't parse reads as above, the engine move's case.
pub(super) fn needs_older(range: &str, api: &str) -> bool {
    use semver::{Op, Version, VersionReq};
    let (Ok(req), Ok(api)) = (VersionReq::parse(range), Version::parse(api)) else {
        return false;
    };
    if req.comparators.is_empty() || req.matches(&api) {
        return false;
    }
    !req.comparators.iter().any(|c| {
        let floor = Version {
            major: c.major,
            minor: c.minor.unwrap_or(0),
            patch: c.patch.unwrap_or(0),
            pre: c.pre.clone(),
            build: Default::default(),
        };
        !c.matches(&api)
            && match c.op {
                Op::Less | Op::LessEq => false,
                _ => api <= floor,
            }
    })
}

/// `0.3` of `engine-v0.3.1`, `1` of `engine-v1.2.0`: the caret a tag's
/// release is reached by.
fn admits_version(tag: &str) -> String {
    match flint_core::package::engine::api_of(tag) {
        Some(v) if v.major > 0 => v.major.to_string(),
        Some(v) => format!("0.{}", v.minor),
        None => tag.to_string(),
    }
}

/// What moving to `r`, which needs another kernel, takes (section 11): on
/// a subtree, the pull of the newest `engine-v*` tag `r`'s range admits,
/// found by the same pick over the engine's own tags in `engine_source`;
/// with an engine found another way, that engine moved to it. Flint never
/// runs git on a game's repository: the line is the user's to run.
pub(super) fn engine_move(
    game: &Game,
    releases: &mut Releases,
    engine_source: &str,
    r: &Release,
) -> (Option<String>, String) {
    let engines = releases.named(engine_source, "engine").unwrap_or_default();
    let tag = engines
        .iter()
        .filter(|e| e.version.pre.is_empty() && admits(&r.engine, &e.version.to_string()))
        .max_by(|a, b| a.version.cmp(&b.version))
        .map(|e| e.tag.clone());
    let Some(tag) = tag else {
        return (
            None,
            format!(
                "{engine_source} has no `engine-v*` release tag that {} admits yet",
                r.engine
            ),
        );
    };
    let words = if game.tagged() {
        let v = admits_version(&tag);
        format!("flint package update engine@^{v}")
    } else if game.subtree {
        format!("git subtree pull --prefix engine {engine_source} {tag} --squash")
    } else {
        let at = game
            .engine
            .as_deref()
            .map(project::shown)
            .unwrap_or_else(|| "the engine".into());
        format!("move the engine at {at} to {tag} (it is no subtree of this game)")
    };
    (Some(tag), words)
}

#[cfg(test)]
mod tests {
    use super::needs_older;

    #[test]
    fn a_range_below_the_kernel_needs_an_older_one() {
        // terrain-v0.2.0's `^0.1` on a 0.2.0 kernel (#2246)
        assert!(needs_older("^0.1", "0.2.0"));
        assert!(needs_older("<0.2.0", "0.2.0"));
        assert!(needs_older(">=0.1, <0.2", "0.2.0"));
        assert!(needs_older("~1.3", "1.4.0"));
        assert!(needs_older("=0.1.5", "0.2.0"));
        // Above it: an engine move takes it
        assert!(!needs_older("^9.0", "0.2.0"));
        assert!(!needs_older("^0.3", "0.2.0"));
        assert!(!needs_older(">0.2.0", "0.2.0"));
        assert!(!needs_older(">=0.1, >=0.3", "0.2.0"));
        assert!(!needs_older("0.3.*", "0.2.0"));
        // Admitted, any version, or unreadable: never older
        assert!(!needs_older("^0.2", "0.2.0"));
        assert!(!needs_older("*", "0.2.0"));
        assert!(!needs_older("not a range", "0.2.0"));
    }
}
