//! Package sources (#2171, ADR 0145 sections 4 to 7 and 9): where a
//! `[packages]` line's folder comes from when it isn't the engine the game
//! carries, and the copy `flint build` writes out for that engine.
//!
//! - **A git repository's tags**: `toy = { version = "^0.2", git = "<url>" }`,
//!   or `tag` / `rev` to pin one. The repository is a bare mirror in the
//!   user cache ([`cache_root`]), cloned and fetched with `--filter=tree:0`,
//!   so it holds every tag object and commit and no trees. The release data
//!   is the annotated `<name>-v<version>` tags' messages (#2117), listed with
//!   one `git for-each-ref`; only the picked commit's folder is read, with a
//!   checkout into a scratch folder (git fetches the trees and blobs it
//!   lacks then).
//! - **A folder**: `toy = { version = "*", path = "../toy" }`, from
//!   `flint.toml`'s folder.
//! - **A bare requirement the carried engine doesn't meet**:
//!   `sprite = "^0.2"`, picked from the default source's tags
//!   (`FLINT_PACKAGE_SOURCE`, else `[sources] default`, else the engine
//!   repository).
//!
//! **The pick** (sections 6 and 7) is the newest release that meets the
//! game's line and every `[requires]` range naming it, and whose `engine`
//! range admits the game's kernel `api`: a small backtracking search,
//! newest first. A pre-release is taken only when the line names one
//! (`semver`'s rule). A newer release passed over is said in one line.
//!
//! **Written out** (section 9): each package lands in
//! `.flint/packages/<name>-<version>/`, its crates' manifests rewritten as
//! `cargo package` would: every `X.workspace = true` replaced by the
//! engine workspace's value, each kernel crate and each package crate a
//! path to the copy this build chose, and the Cargo version
//! `<version>+g<commit, 12 hex>` (`+p<files hash>` for a folder), which
//! never equals a carried crate's. A carried package that depends on a
//! replaced one is written out too (`+e<files hash>`), its dependency
//! pointed at the new copy, so one player never links both; so is a game's
//! own package whose crate does (#2199: `+p<files hash>`, its manifest and
//! crates only), which only the launcher's line names: every other reader
//! takes it where it lies. The record of what was written is
//! `.flint/packages/sources.toml`, which every reader of a game's packages
//! takes ([`flint_core::package::Packages::read_for`]).
//!
//! Git is run with an argument list, never a shell, and with `--` before a
//! URL. Nothing here runs unless a line names a source, so a game without
//! one builds as it did, byte for byte.

use super::*;
use flint_core::package::lock::{self as lockfile, Lock, Locked};
use flint_core::package::source::{self, Fetched, FetchedPackage, From, Pin, Source};
use flint_core::package::{admits, Package, PackageList, Wanted, MANIFEST_FILE};
use sha2::{Digest, Sha256};

/// What the sources came to: a line a package taken from one, and the
/// record written.
#[derive(Debug, Clone, Default)]
pub(super) struct Sourced {
    /// `toy 0.2.0 from <url> (toy-v0.2.0): ...`, a line each.
    pub lines: Vec<String>,
    pub fetched: Fetched,
    /// Each crate of a game's own package written out for cargo (#2199),
    /// by crate name: the folder the launcher's line names in place of the
    /// one in the game's `packages/`.
    pub crates: BTreeMap<String, PathBuf>,
}

impl Sourced {
    pub fn any(&self) -> bool {
        !self.fetched.packages.is_empty()
    }
}

/// One line that wants a source, as the resolver works it.
#[derive(Debug, Clone)]
struct Want {
    name: String,
    /// The requirement: the line's `version`, `"*"` when it has none.
    req: String,
    from: Where,
    /// The line's value as written ([`Wanted::spelled`]).
    spelled: String,
}

#[derive(Debug, Clone)]
enum Where {
    /// A repository's tags; `default` when the line was a bare requirement.
    Git {
        url: String,
        pin: Option<Pin>,
        default: bool,
    },
    Path(PathBuf),
}

/// A release, as its tag's message states it. `flint package outdated`
/// and `info` (#2173) list them too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Release {
    pub name: String,
    pub version: semver::Version,
    /// Its `engine` range (`*` when unstated); the kernel's own `api`.
    pub engine: String,
    pub requires: BTreeMap<String, String>,
    /// Its `[recommends]` (ADR 0145 section 8).
    pub recommends: BTreeMap<String, String>,
    pub tag: String,
    pub commit: String,
    /// The release notes: the message after its head (none for a `rev`).
    pub notes: String,
}

/// The release a `flint.lock` table names, and the commit its tag names
/// now when that has moved.
struct LockedRelease {
    release: Release,
    moved_to: Option<String>,
}

/// A package's place in the pick: its candidates, newest first, or the one
/// version it is fixed at.
#[derive(Debug, Clone)]
struct Slot {
    name: String,
    candidates: Vec<Release>,
}

/// Resolve every sourced line of `project`'s `[packages]` against
/// `carried` (the engine's manifests and the game's own), write each out
/// under `.flint/packages/`, and write the record. A game whose list names
/// no source has nothing written, and a record a past build left is
/// removed.
///
/// With `lock` (the game's `flint.lock`, #2172) a git line takes the
/// release it names while the line still admits it, at the commit it
/// names even when its tag has moved since; `locked` (`--locked`) fetches
/// each repository first and refuses a moved tag, naming both commits.
pub(super) fn resolve(
    project: &Project,
    engine: &Path,
    carried: &Packages,
    offline: bool,
    lock: Option<&Lock>,
    locked: bool,
) -> Result<Sourced> {
    let dir = project.root.join(source::FETCHED_DIR);
    let wants = match &project.packages {
        Some(list) => wants(project, list, carried)?,
        None => Vec::new(),
    };
    if wants.is_empty() {
        forget(&dir)?;
        return Ok(Sourced::default());
    }
    // The engine-folder rule (Measured, case 7): cargo makes a package
    // written under the engine's folder a member of its workspace
    let written = plain(&dir);
    if written.starts_with(plain(engine)) {
        bail!(
            "{} would hold the packages `flint build` writes out ({}), and it is inside the \
             engine's folder {}: cargo would make them members of the engine's workspace. \
             Move the game out of the engine's folder",
            project::shown(&project.root),
            names(&wants),
            project::shown(engine)
        );
    }
    let api = carried
        .packages
        .iter()
        .find(|p| p.tier == Tier::Kernel)
        .and_then(|p| p.api.clone())
        .context("the engine's packages have no kernel with an `api`")?;
    let list = project.packages.as_ref().expect("wants come from a list");
    let mut lines = Vec::new();

    // Folders first: each is one version, fixed
    let mut fixed: BTreeMap<String, Fixed> = BTreeMap::new();
    for want in &wants {
        if let Where::Path(folder) = &want.from {
            let p = read_path_source(want, folder, carried)?;
            lines.push(format!(
                "{} {} from path {}",
                want.name,
                p.version,
                project::shown(folder)
            ));
            fixed.insert(
                want.name.clone(),
                Fixed {
                    version: p.version.clone(),
                    requires: p.requires.clone(),
                    file: p.file.clone(),
                },
            );
        }
    }

    // Each repository once: mirrored, fetched only when what it holds
    // can't meet a line, then its releases read
    let mut mirrors: BTreeMap<String, Mirror> = BTreeMap::new();
    let mut slots = Vec::new();
    let mut pinned: Vec<(Want, Release)> = Vec::new();
    for want in &wants {
        let Where::Git { url, pin, .. } = &want.from else {
            continue;
        };
        let mirror = match mirrors.get(url) {
            Some(m) => m.clone(),
            None => {
                let mut m = Mirror::open(url, offline)?;
                // `--locked` holds the lock to the repository as it is now:
                // a tag moved since is seen (#2172)
                if locked && !offline {
                    m = m.fetch(&want.name, offline)?;
                }
                mirrors.insert(url.clone(), m.clone());
                m
            }
        };
        let held = lock.and_then(|l| l.packages.get(&want.name));
        let from_lock = match held {
            Some(entry) => mirror.locked_release(want, entry, &api, offline, &mut mirrors)?,
            None => None,
        };
        if let Some(LockedRelease {
            moved_to: Some(now),
            release,
        }) = &from_lock
        {
            if locked {
                bail!(
                    "--locked: {}'s tag {} moved: {} now names commit {}, and flint.lock names \
                     {}. Run `flint build` without --locked to build the locked commit, or take \
                     {}'s table out of flint.lock to take the new one",
                    want.name,
                    release.tag,
                    url,
                    now,
                    release.commit,
                    want.name
                );
            }
            lines.push(format!(
                "{}: {} now names commit {}; flint.lock's {} is built (take {}'s table out \
                 of flint.lock to take the new one)",
                want.name,
                release.tag,
                short(now),
                short(&release.commit),
                want.name
            ));
        }
        let from_lock = from_lock.map(|l| l.release);
        match pin {
            Some(pin) => {
                let release = match (&from_lock, pin) {
                    // A tag pin is the lock's commit for that tag
                    (Some(r), Pin::Tag(t)) if &r.tag == t => r.clone(),
                    _ => mirror.pinned(want, pin, offline, &mut mirrors)?,
                };
                fixed.insert(
                    want.name.clone(),
                    Fixed {
                        version: release.version.to_string(),
                        requires: release.requires.clone(),
                        file: PathBuf::from(format!("{} at {}", url, release.tag)),
                    },
                );
                pinned.push((want.clone(), release));
            }
            None => {
                let mut releases = mirror.releases_of(&want.name);
                if !meets_any(&releases, want, &api) {
                    // What the mirror holds can't meet the line: fetch
                    let fresh = mirror.fetch(&want.name, offline)?;
                    mirrors.insert(url.clone(), fresh.clone());
                    releases = fresh.releases_of(&want.name);
                }
                if releases.is_empty() {
                    bail!(
                        "`{} = {}`: {} has no release of it (no annotated `{}-v<version>` tag){}",
                        want.name,
                        want.spelled,
                        url,
                        want.name,
                        default_note(want)
                    );
                }
                let mut candidates: Vec<Release> = releases
                    .iter()
                    .filter(|r| matches_req(&want.req, &r.version) && admits(&r.engine, &api))
                    .cloned()
                    .collect();
                // The lock's release first, so the pick keeps it while every
                // range still admits it (ADR 0145 section 10)
                if let Some(r) = from_lock {
                    candidates.retain(|c| c.version != r.version);
                    candidates.insert(0, r);
                }
                if candidates.is_empty() {
                    bail!("{}", none_meets(want, url, &releases, &api));
                }
                slots.push(Slot {
                    name: want.name.clone(),
                    candidates,
                });
            }
        }
    }

    // The pick, with every range between packages
    let picked = pick(&slots, &fixed, carried, list, &wants)?;
    for want in &wants {
        let Where::Git {
            url,
            pin: None,
            default,
        } = &want.from
        else {
            continue;
        };
        let r = &picked[&want.name];
        let all = mirrors[url].releases_of(&want.name);
        let mut line = format!(
            "{} {} from {} ({}, {})",
            want.name,
            r.version,
            url,
            r.tag,
            short(&r.commit)
        );
        if *default {
            let had = carried
                .get(&want.name)
                .map(|p| format!("the carried {} doesn't meet {:?}", p.version, want.req))
                .unwrap_or_else(|| "the engine carries no such package".to_string());
            line.push_str(&format!(": {had}"));
        } else {
            line.push_str(&format!(
                ": the newest release of {:?} for engine {api}",
                want.req
            ));
        }
        line.push_str(&passed_over(r, &all, &api));
        lines.push(line);
    }
    for (want, r) in &pinned {
        lines.push(format!(
            "{} {} from {} ({}, {}): pinned",
            want.name,
            r.version,
            match &want.from {
                Where::Git { url, .. } => url.as_str(),
                Where::Path(_) => "",
            },
            r.tag,
            short(&r.commit)
        ));
    }

    // Each package's files, in memory: a folder's, or the picked commit's
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", project::shown(&dir)))?;
    let crates = EngineCrates::read(engine, carried)?;
    let mut rows: Vec<Row> = Vec::new();
    for want in &wants {
        let (files, version, tag, commit, source_words, cargo_version) = match &want.from {
            Where::Path(folder) => {
                let files = folder_files(folder)?;
                let v = fixed[&want.name].version.clone();
                let cv = format!("{v}+p{}", short(&files_hash(&files)));
                (
                    files,
                    v,
                    None,
                    None,
                    format!("path {}", project::shown(folder)),
                    cv,
                )
            }
            Where::Git { url, .. } => {
                let r = match picked.get(&want.name) {
                    Some(r) => r.clone(),
                    None => pinned
                        .iter()
                        .find(|(w, _)| w.name == want.name)
                        .map(|(_, r)| r.clone())
                        .expect("a pinned or picked release"),
                };
                let files = mirrors[url].files_at(&want.name, &r, offline, &dir)?;
                check_manifest(want, &r, &files, url)?;
                let v = r.version.to_string();
                let cv = format!("{v}+g{}", short(&r.commit));
                (
                    files,
                    v,
                    Some(r.tag.clone()),
                    Some(r.commit.clone()),
                    url.clone(),
                    cv,
                )
            }
        };
        let folder = format!("{}-{}", want.name, version);
        let into = dir.join(&folder);
        let manifest = manifest_of(&files, &into)?;
        rows.push(Row {
            record: FetchedPackage {
                name: want.name.clone(),
                version,
                folder,
                source: source_words,
                tag,
                commit,
                cargo_version,
                files: Some(lockfile::files_hash(&files)),
                wanted: want.spelled.clone(),
            },
            into,
            files,
            manifest,
        });
    }

    // A carried package that depends on a replaced one comes too (case 8),
    // and so does a game's own (#2199)
    let replaced: BTreeSet<String> = rows.iter().map(|r| r.record.name.clone()).collect();
    let on = on_set(list, carried, &rows);
    for dependent in dependents(carried, &replaced, &on, &crates) {
        let game = dependent.tier == Tier::Game;
        for row in &rows {
            let Some(range) = dependent.requires.get(&row.record.name) else {
                continue;
            };
            if !admits(range, &row.record.version) {
                bail!(
                    "{} requires {} {range:?}, and the build takes {} {} ({}): the carried {} \
                     can't build against it. Ask for a {} its range admits, or list a {} that \
                     admits {}",
                    project::shown(&dependent.file),
                    row.record.name,
                    row.record.name,
                    row.record.version,
                    row.record.source,
                    dependent.name,
                    row.record.name,
                    dependent.name,
                    row.record.version
                );
            }
        }
        // A game package with no crate has nothing for cargo to build
        if game && dependent.provides.crates.is_empty() {
            continue;
        }
        let mut files = folder_files(dependent.dir())?;
        let folder = format!("{}-{}", dependent.name, dependent.version);
        let into = dir.join(&folder);
        let names: Vec<&str> = replaced.iter().map(String::as_str).collect();
        let (source, cargo_version) = if game {
            // Its crates as the launcher will build them: refused here as
            // `launch::plan` would refuse the original, since writing it
            // out would hide what cargo can't read in place
            for krate in &dependent.provides.crates {
                refuse_inheriting(
                    &dependent.dir().join("crates").join(krate),
                    engine,
                    &dependent.file,
                )?;
            }
            files.retain(|path, _| path == MANIFEST_FILE || path.starts_with("crates/"));
            lines.push(format!(
                "{} {} (the game's own) written out to {} for the launcher: its crates \
                 depend on {}'s; everything else reads {}",
                dependent.name,
                dependent.version,
                project::shown(&into),
                names.join(", "),
                project::shown(dependent.dir())
            ));
            (
                lockfile::GAME.to_string(),
                format!("{}+p{}", dependent.version, short(&files_hash(&files))),
            )
        } else {
            lines.push(format!(
                "{} {} written out again from the engine: it depends on {}",
                dependent.name,
                dependent.version,
                names.join(", ")
            ));
            (
                lockfile::ENGINE.to_string(),
                format!("{}+e{}", dependent.version, short(&files_hash(&files))),
            )
        };
        let manifest = manifest_of(&files, &into)?;
        rows.push(Row {
            record: FetchedPackage {
                name: dependent.name.clone(),
                version: dependent.version.clone(),
                folder,
                source,
                tag: None,
                commit: None,
                cargo_version,
                files: None,
                wanted: list
                    .get(&dependent.name)
                    .map(|l| l.wanted.spelled())
                    .unwrap_or_default(),
            },
            into,
            files,
            manifest,
        });
    }

    // Their crates written out, pointed at the copies this build chose;
    // then each folder made to hold exactly that, unchanged files untouched
    let mut chosen = crates.paths.clone();
    // A game package's crate a written one names stays where it lies
    // unless it is written out too
    for p in carried.packages.iter().filter(|p| p.tier == Tier::Game) {
        for krate in &p.provides.crates {
            chosen
                .entry(krate.clone())
                .or_insert_with(|| plain(&p.dir().join("crates").join(krate)));
        }
    }
    for row in &rows {
        for krate in &row.manifest.provides.crates {
            chosen.insert(krate.clone(), plain(&row.into.join("crates").join(krate)));
        }
    }
    for row in &mut rows {
        for krate in row.manifest.provides.crates.clone() {
            let key = format!("crates/{krate}/Cargo.toml");
            let Some(original) = row.files.get(&key).cloned() else {
                bail!(
                    "{}'s [provides] crates names `{krate}`, and its folder has no {key}",
                    row.record.name
                );
            };
            let at = row.into.join("crates").join(&krate);
            let written = written_manifest(
                &String::from_utf8_lossy(&original),
                &at,
                &row.into,
                &crates,
                &chosen,
                &row.record.cargo_version,
            )
            .with_context(|| {
                format!(
                    "writing out {} ({} {})",
                    project::shown(&at.join("Cargo.toml")),
                    row.record.name,
                    row.record.version
                )
            })?;
            row.files.insert(format!("{key}.orig"), original);
            row.files.insert(key, written.into_bytes());
        }
        sync_folder(&row.files, &row.into)?;
    }

    let crates: BTreeMap<String, PathBuf> = rows
        .iter()
        .filter(|r| r.record.for_cargo_only())
        .flat_map(|r| {
            r.manifest
                .provides
                .crates
                .iter()
                .map(|k| (k.clone(), r.into.join("crates").join(k)))
        })
        .collect();
    let fetched = Fetched {
        packages: rows.into_iter().map(|r| r.record).collect(),
    };
    let record = dir.join(source::FETCHED_FILE);
    write_if_changed(&record, fetched.to_text().as_bytes())?;
    remove_unrecorded(&dir, &fetched)?;
    Ok(Sourced {
        lines,
        fetched,
        crates,
    })
}

/// A package being written out: its record, its folder, its files as they
/// will be, and its manifest.
struct Row {
    record: FetchedPackage,
    into: PathBuf,
    files: BTreeMap<String, Vec<u8>>,
    manifest: Package,
}

/// The manifest in `files`, read as the file it will be at `into`.
fn manifest_of(files: &BTreeMap<String, Vec<u8>>, into: &Path) -> Result<Package> {
    let file = into.join(MANIFEST_FILE);
    let Some(bytes) = files.get(MANIFEST_FILE) else {
        bail!("{} has no {MANIFEST_FILE}", project::shown(into));
    };
    flint_core::package::parse(&String::from_utf8_lossy(bytes), &file).map_err(|problems| {
        let lines: Vec<String> = problems.iter().map(|d| d.one_line()).collect();
        anyhow::anyhow!(
            "{} doesn't read:\n  {}",
            project::shown(&file),
            lines.join("\n  ")
        )
    })
}

/// A package whose version is settled before the pick: a folder, a pinned
/// tag, or one the engine carries.
#[derive(Debug, Clone)]
struct Fixed {
    version: String,
    requires: BTreeMap<String, String>,
    file: PathBuf,
}

/// The lines that want a source, as written: `` `toy = { .. }` ``.
fn names(wants: &[Want]) -> String {
    let n: Vec<String> = wants
        .iter()
        .map(|w| format!("`{} = {}`", w.name, w.spelled))
        .collect();
    n.join(", ")
}

/// The lines of `list` that need a source: a table, or a bare requirement
/// the carried package doesn't meet.
fn wants(project: &Project, list: &PackageList, carried: &Packages) -> Result<Vec<Want>> {
    let base = list.file.parent().unwrap_or(Path::new("."));
    let mut out = Vec::new();
    for entry in &list.entries {
        let spelled = entry.wanted.spelled();
        let from = match &entry.wanted {
            Wanted::Off => continue,
            Wanted::Version(req) => match carried.get(&entry.name) {
                Some(p) if admits(req, &p.version) => continue,
                // A name nothing carries is `[packages]`'s own mistake,
                // which the resolve names
                None => continue,
                Some(_) => Want {
                    name: entry.name.clone(),
                    req: req.clone(),
                    from: Where::Git {
                        url: default_source(project)?,
                        pin: None,
                        default: true,
                    },
                    spelled,
                },
            },
            Wanted::Source(Source { version, from }) => Want {
                name: entry.name.clone(),
                req: version.clone(),
                from: match from {
                    From::Git { url, pin } => Where::Git {
                        url: url.clone(),
                        pin: pin.clone(),
                        default: false,
                    },
                    From::Path(p) => Where::Path(plain(&base.join(p))),
                },
                spelled,
            },
        };
        if carried
            .get(&entry.name)
            .is_some_and(|p| p.tier == Tier::Kernel)
        {
            bail!(
                "{}: `{}` is the kernel, which comes with a whole engine (its subtree, or a path), \
                 never from a source (ADR 0145 section 11)",
                project::shown(&list.file),
                entry.name
            );
        }
        out.push(from);
    }
    Ok(out)
}

/// The repository a bare requirement is fetched from (section 5):
/// `FLINT_PACKAGE_SOURCE`, else `[sources] default`, else the engine's.
fn default_source(project: &Project) -> Result<String> {
    let url = flint_core::env::PACKAGE_SOURCE
        .path()
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| project.package_source.clone())
        .unwrap_or_else(|| source::DEFAULT_SOURCE.to_string());
    source::check_url(&url).map_err(|why| anyhow::anyhow!("the default package source {why}"))?;
    Ok(url)
}

fn default_note(want: &Want) -> String {
    match &want.from {
        Where::Git { default: true, .. } => format!(
            ", and the engine's {} doesn't meet {:?}: the default source is \
             FLINT_PACKAGE_SOURCE, else flint.toml's [sources] default, else {}",
            want.name,
            want.req,
            source::DEFAULT_SOURCE
        ),
        _ => String::new(),
    }
}

/// Whether `version` meets `req` by Cargo's rule: a pre-release only when
/// the requirement names one (section 6).
fn matches_req(req: &str, version: &semver::Version) -> bool {
    semver::VersionReq::parse(req).is_ok_and(|r| r.matches(version))
}

fn meets_any(releases: &[Release], want: &Want, api: &str) -> bool {
    releases
        .iter()
        .any(|r| matches_req(&want.req, &r.version) && admits(&r.engine, api))
}

/// Why no release meets `want`, naming each one there is.
fn none_meets(want: &Want, url: &str, releases: &[Release], api: &str) -> String {
    let each: Vec<String> = releases
        .iter()
        .map(|r| format!("{} (engine {})", r.version, r.engine))
        .collect();
    format!(
        "`{} = {}`: no release in {url} meets {:?} for this game's engine {api}: its \
         releases are {}",
        want.name,
        want.spelled,
        want.req,
        each.join(", ")
    )
}

/// What the pick passed over that is newer than `r`: a release needing a
/// newer kernel, and a pre-release.
fn passed_over(r: &Release, all: &[Release], api: &str) -> String {
    let mut out = String::new();
    let newer = all.iter().filter(|o| o.version > r.version);
    if let Some(n) = newer
        .clone()
        .filter(|o| o.version.pre.is_empty() && !admits(&o.engine, api))
        .max_by(|a, b| a.version.cmp(&b.version))
    {
        out.push_str(&format!(
            "; {} is newer and needs engine {} (this game's is {api})",
            n.version, n.engine
        ));
    }
    if let Some(n) = newer
        .filter(|o| !o.version.pre.is_empty())
        .max_by(|a, b| a.version.cmp(&b.version))
    {
        out.push_str(&format!(
            "; {} is a pre-release, taken only when the line names one",
            n.version
        ));
    }
    out
}

pub(super) fn short(commit: &str) -> String {
    commit.chars().take(12).collect()
}

// ── The pick ─────────────────────────────────────────────────────────

/// Each slot's release, newest first, so that every `[requires]` range
/// naming a package admits the version taken (section 7): a backtracking
/// search over the slots in order. A conflict names the ranges.
fn pick(
    slots: &[Slot],
    fixed: &BTreeMap<String, Fixed>,
    carried: &Packages,
    list: &PackageList,
    wants: &[Want],
) -> Result<BTreeMap<String, Release>> {
    let mut taken: BTreeMap<String, Release> = BTreeMap::new();
    if search(slots, 0, fixed, carried, list, &mut taken) {
        return Ok(taken);
    }
    // Name what pulls on the first slot that has no way through
    let mut why = Vec::new();
    for slot in slots {
        let mut ranges = Vec::new();
        if let Some(w) = wants.iter().find(|w| w.name == slot.name) {
            ranges.push(format!("{:?} ({})", w.req, project::shown(&list.file)));
        }
        for (name, f) in fixed {
            if let Some(r) = f.requires.get(&slot.name) {
                ranges.push(format!("{r:?} ({name}, {})", project::shown(&f.file)));
            }
        }
        for p in &carried.packages {
            if let Some(r) = p.requires.get(&slot.name) {
                ranges.push(format!("{r:?} ({}, {})", p.name, project::shown(&p.file)));
            }
        }
        why.push(format!("{}: {}", slot.name, ranges.join(" and ")));
    }
    // What no pick can mend: a range a folder or the engine holds against a
    // version a folder or the engine settles (#2199: a game package's range
    // a path source's version misses)
    let settled = BTreeMap::new();
    let mut held: Vec<String> = ranges_in(fixed, carried, list, &settled)
        .into_iter()
        .filter_map(|(by, name, range)| {
            let v = version_of(fixed, carried, list, &settled, name)?;
            (!admits(range, &v)).then(|| {
                let from = match fixed.get(name.as_str()) {
                    Some(f) => project::shown(&f.file),
                    None => "the engine's".into(),
                };
                format!(
                    "{} requires {name} {range:?}, and the build takes {name} {v} ({from}): \
                     ask for a {name} the range admits, or change the range",
                    by.words()
                )
            })
        })
        .collect();
    if why.is_empty() || !held.is_empty() {
        held.extend(why);
        bail!("the packages' ranges don't meet:\n  {}", held.join("\n  "))
    }
    bail!(
        "no releases meet every range between the packages:\n  {}",
        why.join("\n  ")
    )
}

fn search(
    slots: &[Slot],
    at: usize,
    fixed: &BTreeMap<String, Fixed>,
    carried: &Packages,
    list: &PackageList,
    taken: &mut BTreeMap<String, Release>,
) -> bool {
    let Some(slot) = slots.get(at) else {
        return consistent(fixed, carried, list, taken);
    };
    for r in &slot.candidates {
        taken.insert(slot.name.clone(), r.clone());
        if consistent(fixed, carried, list, taken)
            && search(slots, at + 1, fixed, carried, list, taken)
        {
            return true;
        }
    }
    taken.remove(&slot.name);
    false
}

/// Whether every range among what is taken so far, what is fixed and
/// what the engine carries (those the list keeps on) admits the version it
/// names.
fn consistent(
    fixed: &BTreeMap<String, Fixed>,
    carried: &Packages,
    list: &PackageList,
    taken: &BTreeMap<String, Release>,
) -> bool {
    ranges_in(fixed, carried, list, taken)
        .iter()
        .all(
            |(_, name, range)| match version_of(fixed, carried, list, taken, name) {
                Some(v) => admits(range, &v),
                // Not settled yet, or not in the build: nothing to hold
                None => true,
            },
        )
}

/// The version `name` is at so far: taken, fixed, or the engine's (unless
/// the list sets it `false`).
fn version_of(
    fixed: &BTreeMap<String, Fixed>,
    carried: &Packages,
    list: &PackageList,
    taken: &BTreeMap<String, Release>,
    name: &str,
) -> Option<String> {
    taken
        .get(name)
        .map(|r| r.version.to_string())
        .or_else(|| fixed.get(name).map(|f| f.version.clone()))
        .or_else(|| {
            let off = matches!(list.get(name).map(|l| &l.wanted), Some(Wanted::Off));
            carried
                .get(name)
                .filter(|_| !off)
                .map(|p| p.version.clone())
        })
}

/// Who holds a range: a release taken, a package fixed, or one the engine
/// (or the game) carries. Put in words only for a refusal.
#[derive(Clone, Copy)]
enum Holder<'a> {
    Taken(&'a Release),
    Fixed(&'a str, &'a Fixed),
    Carried(&'a Package),
}

impl Holder<'_> {
    fn words(self) -> String {
        match self {
            Holder::Taken(r) => format!("{} {} ({})", r.name, r.version, r.tag),
            Holder::Fixed(name, f) => {
                format!("{name} {} ({})", f.version, project::shown(&f.file))
            }
            Holder::Carried(p) => {
                format!("{} {} ({})", p.name, p.version, project::shown(&p.file))
            }
        }
    }
}

/// Every range that pulls, as (who holds it, the package it names, the
/// range): what is taken, what is fixed, and what the engine carries in the
/// build.
fn ranges_in<'a>(
    fixed: &'a BTreeMap<String, Fixed>,
    carried: &'a Packages,
    list: &PackageList,
    taken: &'a BTreeMap<String, Release>,
) -> Vec<(Holder<'a>, &'a String, &'a String)> {
    let mut ranges: Vec<(Holder<'a>, &String, &String)> = Vec::new();
    for r in taken.values() {
        ranges.extend(r.requires.iter().map(|(n, v)| (Holder::Taken(r), n, v)));
    }
    for (name, f) in fixed {
        ranges.extend(
            f.requires
                .iter()
                .map(|(n, v)| (Holder::Fixed(name.as_str(), f), n, v)),
        );
    }
    for p in &carried.packages {
        if taken.contains_key(&p.name) || fixed.contains_key(&p.name) {
            continue;
        }
        if matches!(list.get(&p.name).map(|l| &l.wanted), Some(Wanted::Off)) {
            continue;
        }
        // Only a package in the build pulls: the kernel, a standard one,
        // or one listed
        let in_build =
            p.tier == Tier::Kernel || p.tier == Tier::Standard || list.get(&p.name).is_some();
        if in_build {
            ranges.extend(p.requires.iter().map(|(n, v)| (Holder::Carried(p), n, v)));
        }
    }
    ranges
}

/// The names in the build once `rows` replace their carried packages:
/// the kernel, standard packages not `false`, listed ones, and what they
/// require, closed over.
fn on_set(list: &PackageList, carried: &Packages, rows: &[Row]) -> BTreeSet<String> {
    let requires_of = |name: &str| -> BTreeMap<String, String> {
        if let Some(row) = rows.iter().find(|r| r.record.name == name) {
            return row.manifest.requires.clone();
        }
        carried
            .get(name)
            .map(|p| p.requires.clone())
            .unwrap_or_default()
    };
    let off = |name: &str| matches!(list.get(name).map(|l| &l.wanted), Some(Wanted::Off));
    let mut on: BTreeSet<String> = carried
        .packages
        .iter()
        .filter(|p| matches!(p.tier, Tier::Kernel | Tier::Standard) && !off(&p.name))
        .map(|p| p.name.clone())
        .collect();
    on.extend(
        list.entries
            .iter()
            .filter(|e| !matches!(e.wanted, Wanted::Off))
            .map(|e| e.name.clone()),
    );
    let mut queue: Vec<String> = on.iter().cloned().collect();
    while let Some(name) = queue.pop() {
        for dep in requires_of(&name).keys() {
            if on.insert(dep.clone()) {
                queue.push(dep.clone());
            }
        }
    }
    on
}

/// The packages in the build that build against one `replaced`, the
/// engine's and the game's own (#2199): a `[requires]` naming it, or a
/// crate depending on one of its crates, closed over (a dependent of a
/// dependent comes too).
fn dependents<'a>(
    carried: &'a Packages,
    replaced: &BTreeSet<String>,
    on: &BTreeSet<String>,
    crates: &EngineCrates,
) -> Vec<&'a Package> {
    let mut out: Vec<&Package> = Vec::new();
    let mut gone: BTreeSet<String> = replaced.clone();
    let crates_of = |name: &str| -> Vec<String> {
        carried
            .get(name)
            .map(|p| p.provides.crates.clone())
            .unwrap_or_default()
    };
    loop {
        let gone_crates: BTreeSet<String> = gone.iter().flat_map(|n| crates_of(n)).collect();
        let mut more = false;
        for p in &carried.packages {
            if gone.contains(&p.name) || !on.contains(&p.name) || p.tier == Tier::Kernel {
                continue;
            }
            let by_requires = p.requires.keys().any(|r| gone.contains(r));
            let by_crate = p.provides.crates.iter().any(|c| {
                let dir = crates
                    .paths
                    .get(c)
                    .cloned()
                    .unwrap_or_else(|| p.dir().join("crates").join(c));
                crate_deps(&dir).iter().any(|d| gone_crates.contains(d))
            });
            if by_requires || by_crate {
                gone.insert(p.name.clone());
                out.push(p);
                more = true;
            }
        }
        if !more {
            break;
        }
    }
    out
}

/// The crate names a crate's manifest depends on, every kind and target.
fn crate_deps(dir: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(dir.join("Cargo.toml")) else {
        return Vec::new();
    };
    let Ok(t) = text.parse::<toml::Table>() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut take = |deps: Option<&toml::Value>| {
        if let Some(deps) = deps.and_then(|d| d.as_table()) {
            for (key, v) in deps {
                let real = v.get("package").and_then(|p| p.as_str()).unwrap_or(key);
                out.push(real.to_string());
            }
        }
    };
    for kind in ["dependencies", "build-dependencies"] {
        take(t.get(kind));
    }
    if let Some(targets) = t.get("target").and_then(|t| t.as_table()) {
        for (_, target) in targets {
            for kind in ["dependencies", "build-dependencies"] {
                take(target.get(kind));
            }
        }
    }
    out
}

// ── Folders ──────────────────────────────────────────────────────────

/// A path source's manifest, held to its line: its name, its version, and
/// no second copy at the version the engine carries.
fn read_path_source(want: &Want, folder: &Path, carried: &Packages) -> Result<Package> {
    let file = folder.join(MANIFEST_FILE);
    if !file.is_file() {
        bail!(
            "{}: the folder {} has no {MANIFEST_FILE}",
            want.name,
            project::shown(folder)
        );
    }
    let p = flint_core::package::read(&file).map_err(|problems| {
        let lines: Vec<String> = problems.iter().map(|d| d.one_line()).collect();
        anyhow::anyhow!(
            "{} doesn't read:\n  {}",
            project::shown(&file),
            lines.join("\n  ")
        )
    })?;
    if p.name != want.name {
        bail!(
            "[packages] names `{}`, and {} states `{}`: the line's name and the manifest's must be \
             the same",
            want.name,
            project::shown(&file),
            p.name
        );
    }
    let v = semver::Version::parse(&p.version)?;
    if !matches_req(&want.req, &v) && want.req != "*" {
        bail!(
            "[packages] asks for {} {:?}, and {} states {}",
            want.name,
            want.req,
            project::shown(&file),
            p.version
        );
    }
    // Two copies at one version (section 9): Cargo's own words name
    // neither package nor fix
    if let Some(c) = carried.get(&want.name) {
        if c.version == p.version
            && plain(c.dir()) != plain(folder)
            && folder_files(c.dir())? != folder_files(folder)?
        {
            bail!(
                "{} {} is in two folders with different files: {} (the path source) and {} (the \
                 engine's). Bump the version in one of them, so the build can tell them apart",
                want.name,
                p.version,
                project::shown(folder),
                project::shown(c.dir())
            );
        }
    }
    Ok(p)
}

/// Every file under `dir`, by its `/`-separated path, with its bytes;
/// `target/` and `.git/` left out.
pub(super) fn folder_files(dir: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        let entries =
            std::fs::read_dir(&at).with_context(|| format!("reading {}", project::shown(&at)))?;
        for entry in entries {
            let path = entry?.path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if path.is_dir() {
                if name != "target" && name != ".git" {
                    stack.push(path);
                }
                continue;
            }
            let rel = path
                .strip_prefix(dir)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let bytes = std::fs::read(&path)
                .with_context(|| format!("reading {}", project::shown(&path)))?;
            out.insert(rel, bytes);
        }
    }
    Ok(out)
}

fn files_hash(files: &BTreeMap<String, Vec<u8>>) -> String {
    let mut h = Sha256::new();
    for (path, bytes) in files {
        h.update(path.as_bytes());
        h.update([0]);
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Make `into` hold exactly `files`, writing only what changed, so cargo
/// finds an unchanged crate compiled.
fn sync_folder(files: &BTreeMap<String, Vec<u8>>, into: &Path) -> Result<()> {
    std::fs::create_dir_all(into).with_context(|| format!("making {}", project::shown(into)))?;
    for (rel, bytes) in files {
        write_if_changed(&into.join(rel), bytes)?;
    }
    // A file a past copy had and this one doesn't, but a crate's manifest
    // is rewritten in place: it is kept and written again after
    let there = folder_files(into)?;
    for rel in there.keys() {
        if !files.contains_key(rel) {
            let _ = std::fs::remove_file(into.join(rel));
        }
    }
    Ok(())
}

fn write_if_changed(file: &Path, bytes: &[u8]) -> Result<()> {
    if std::fs::read(file).ok().as_deref() == Some(bytes) {
        return Ok(());
    }
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(file, bytes).with_context(|| format!("writing {}", project::shown(file)))
}

/// Take away what the record no longer names: a past build's folders, and
/// the record itself when nothing is sourced.
fn forget(dir: &Path) -> Result<()> {
    if !dir.join(source::FETCHED_FILE).is_file() {
        return Ok(());
    }
    remove_unrecorded(dir, &Fetched::default())?;
    std::fs::remove_file(dir.join(source::FETCHED_FILE)).with_context(|| {
        format!(
            "removing {}",
            project::shown(&dir.join(source::FETCHED_FILE))
        )
    })
}

/// Remove each folder in `dir` that holds a package manifest and isn't in
/// `fetched`: only what this command wrote.
fn remove_unrecorded(dir: &Path, fetched: &Fetched) -> Result<()> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = path.join(MANIFEST_FILE).is_file() || name.starts_with(".checkout-");
        if path.is_dir() && ours && !fetched.packages.iter().any(|p| p.folder == name) {
            std::fs::remove_dir_all(&path)
                .with_context(|| format!("removing {}", project::shown(&path)))?;
        }
    }
    Ok(())
}

// ── For the package commands (#2173) ─────────────────────────────────

/// The repository a bare requirement is fetched from (section 5), which
/// `flint package outdated`, `info` and `update` read a carried package's
/// releases in.
pub(crate) fn default_source_of(project: &Project) -> Result<String> {
    default_source(project)
}

/// Every release `url`'s tags state, newest first by version (ties by
/// name). Its mirror is cloned when the cache has none, then fetched once
/// unless it was just cloned; `offline` fetches nothing, and is an error
/// naming the source when there is no mirror to read.
pub(crate) fn releases_in(url: &str, offline: bool) -> Result<Vec<Release>> {
    let mirror = Mirror::open(url, offline)?;
    let mirror = if offline || mirror.fetched {
        mirror
    } else {
        mirror.fetch("the package commands", false)?
    };
    let mut out = mirror.releases;
    out.sort_by(|a, b| b.version.cmp(&a.version).then(a.name.cmp(&b.name)));
    Ok(out)
}

/// Whether `version` meets `req` by Cargo's rule, a pre-release only when
/// the requirement names one (section 6): the pick's own test.
pub(crate) fn meets(req: &str, version: &semver::Version) -> bool {
    matches_req(req, version)
}

// ── Git ──────────────────────────────────────────────────────────────

/// The folder the bare mirrors live in (section 4): `FLINT_PACKAGE_CACHE`,
/// else the user cache's `flint/git`.
pub(super) fn cache_root() -> Result<PathBuf> {
    if let Some(dir) = flint_core::env::PACKAGE_CACHE.path() {
        return Ok(dir);
    }
    dirs::cache_dir()
        .map(|d| d.join("flint").join("git"))
        .context(
        "this machine has no user cache folder for the package mirrors: set FLINT_PACKAGE_CACHE",
    )
}

/// Where `url`'s mirror goes under the cache: `<host>/<owner>/<repo>.git`.
pub(super) fn mirror_path(url: &str) -> PathBuf {
    let (host, path) = if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("ssh://"))
    {
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host = host.rsplit('@').next().unwrap_or(host);
        let host = host.split(':').next().unwrap_or(host);
        (host.to_string(), path.to_string())
    } else if let Some(rest) = url.strip_prefix("file://") {
        ("file".to_string(), rest.to_string())
    } else if let Some((user_host, path)) = url.split_once(':') {
        let host = user_host.rsplit('@').next().unwrap_or(user_host);
        (host.to_string(), path.to_string())
    } else {
        ("other".to_string(), url.to_string())
    };
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>()
            .trim_matches('.')
            .to_string()
    };
    let mut out = PathBuf::from(clean(&host));
    let parts: Vec<String> = path
        .split('/')
        .map(clean)
        .filter(|p| !p.is_empty())
        .collect();
    for (i, part) in parts.iter().enumerate() {
        if i + 1 == parts.len() {
            out.push(format!("{}.git", part.trim_end_matches(".git")));
        } else {
            out.push(part);
        }
    }
    out
}

/// `git <args>` with no shell and no prompt, its stdout; `offline` stops
/// git fetching what a partial clone lacks.
pub(super) fn git(args: &[&std::ffi::OsStr], offline: bool) -> Result<String> {
    let out = git_raw(args, offline, &[])?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn git_raw(
    args: &[&std::ffi::OsStr],
    offline: bool,
    env: &[(&str, &std::ffi::OsStr)],
) -> Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    if offline {
        cmd.env("GIT_NO_LAZY_FETCH", "1");
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let shown: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let out = cmd
        .output()
        .with_context(|| format!("running git {} (is git installed?)", shown.join(" ")))?;
    if !out.status.success() {
        bail!(
            "git {} failed: {}",
            shown.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
}

/// A repository's bare mirror and the releases its tags hold.
#[derive(Debug, Clone)]
pub(super) struct Mirror {
    pub url: String,
    pub dir: PathBuf,
    pub releases: Vec<Release>,
    /// Whether this run fetched it already.
    pub fetched: bool,
}

impl Mirror {
    /// The mirror of `url`, cloned when the cache has none (`offline`
    /// refuses that), its releases read.
    pub(super) fn open(url: &str, offline: bool) -> Result<Mirror> {
        source::check_url(url).map_err(|why| anyhow::anyhow!("the package source {why}"))?;
        let dir = cache_root()?.join(mirror_path(url));
        let mut fetched = false;
        if !dir.join("HEAD").is_file() {
            if offline {
                bail!(
                    "--offline, and there is no mirror of {url} in {} to read its releases from: \
                     run `flint build` once online",
                    project::shown(&dir)
                );
            }
            if let Some(parent) = dir.parent() {
                std::fs::create_dir_all(parent)?;
            }
            crate::output::progress!("fetching {url} into {}", project::shown(&dir));
            git(
                &[
                    "clone".as_ref(),
                    "--bare".as_ref(),
                    "--quiet".as_ref(),
                    "--filter=tree:0".as_ref(),
                    "--".as_ref(),
                    url.as_ref(),
                    dir.as_os_str(),
                ],
                false,
            )?;
            fetched = true;
        }
        let releases = read_releases(&dir)?;
        Ok(Mirror {
            url: url.to_string(),
            dir,
            releases,
            fetched,
        })
    }

    /// The mirror after fetching its tags and branches again (once a run).
    pub(super) fn fetch(&self, name: &str, offline: bool) -> Result<Mirror> {
        if self.fetched {
            return Ok(self.clone());
        }
        if offline {
            bail!(
                "{name}: --offline, and the mirror of {} ({}) holds no release that meets the line: \
                 a fetch is needed",
                self.url,
                project::shown(&self.dir)
            );
        }
        crate::output::progress!("fetching {}", self.url);
        let d = self.dir.as_os_str();
        git(
            &[
                "-C".as_ref(),
                d,
                "fetch".as_ref(),
                "--quiet".as_ref(),
                "--tags".as_ref(),
                "--force".as_ref(),
                "--prune".as_ref(),
                "--filter=tree:0".as_ref(),
                "origin".as_ref(),
            ],
            false,
        )?;
        Ok(Mirror {
            url: self.url.clone(),
            dir: self.dir.clone(),
            releases: read_releases(&self.dir)?,
            fetched: true,
        })
    }

    fn releases_of(&self, name: &str) -> Vec<Release> {
        let mut out: Vec<Release> = self
            .releases
            .iter()
            .filter(|r| r.name == name)
            .cloned()
            .collect();
        out.sort_by(|a, b| b.version.cmp(&a.version));
        out
    }

    /// The release a `tag` or `rev` pins, its version held to the line.
    fn pinned(
        &self,
        want: &Want,
        pin: &Pin,
        offline: bool,
        mirrors: &mut BTreeMap<String, Mirror>,
    ) -> Result<Release> {
        let mut m = self.clone();
        let find = |m: &Mirror| -> Option<Release> {
            match pin {
                Pin::Tag(tag) => m.releases.iter().find(|r| &r.tag == tag).cloned(),
                Pin::Rev(rev) => m
                    .commit_of(rev)
                    .and_then(|commit| m.release_at(&want.name, &commit, offline).ok()),
            }
        };
        let release = match find(&m) {
            Some(r) => r,
            None => {
                m = m.fetch(&want.name, offline)?;
                mirrors.insert(m.url.clone(), m.clone());
                match find(&m) {
                    Some(r) => r,
                    None => bail!(
                        "{}: {} has no {}",
                        want.name,
                        m.url,
                        match pin {
                            Pin::Tag(t) => format!(
                                "release tag `{t}` (an annotated tag whose message opens with \
                                 the package's manifest head)"
                            ),
                            Pin::Rev(r) => format!("commit `{r}` holding the package"),
                        }
                    ),
                }
            }
        };
        if release.name != want.name {
            bail!(
                "[packages] names `{}`, and {} at {} is `{}`",
                want.name,
                m.url,
                release.tag,
                release.name
            );
        }
        if !matches_req(&want.req, &release.version) && want.req != "*" {
            bail!(
                "[packages] asks for {} {:?}, and {} at {} is {}",
                want.name,
                want.req,
                m.url,
                release.tag,
                release.version
            );
        }
        Ok(release)
    }

    /// The release `entry` (a `flint.lock` table) names, if the line still
    /// admits it: the mirror's release when its tag still names the locked
    /// commit, else the manifest at that commit (fetched by its hash when
    /// the mirror lacks it), with what the tag names now.
    fn locked_release(
        &self,
        want: &Want,
        entry: &Locked,
        api: &str,
        offline: bool,
        mirrors: &mut BTreeMap<String, Mirror>,
    ) -> Result<Option<LockedRelease>> {
        let Where::Git { url, pin, .. } = &want.from else {
            return Ok(None);
        };
        let (Some(tag), Some(commit)) = (&entry.tag, &entry.commit) else {
            return Ok(None);
        };
        let pinned_elsewhere = match pin {
            Some(Pin::Tag(t)) => t != tag,
            Some(Pin::Rev(_)) => true,
            None => false,
        };
        let Ok(version) = semver::Version::parse(&entry.version) else {
            return Ok(None);
        };
        if &entry.source != url || pinned_elsewhere || !matches_req(&want.req, &version) {
            return Ok(None);
        }
        let now = self.releases.iter().find(|r| &r.tag == tag);
        if let Some(r) = now.filter(|r| &r.commit == commit) {
            return Ok(admits(&r.engine, api).then(|| LockedRelease {
                release: r.clone(),
                moved_to: None,
            }));
        }
        let moved_to = now.map(|r| r.commit.clone());
        if self.commit_of(commit).is_none() {
            if offline {
                bail!(
                    "{}: --offline, and the mirror of {url} ({}) lacks commit {commit}, which \
                     flint.lock names",
                    want.name,
                    project::shown(&self.dir)
                );
            }
            crate::output::progress!("fetching {commit} of {url}, which flint.lock names");
            let fetched = git(
                &[
                    "-C".as_ref(),
                    self.dir.as_os_str(),
                    "fetch".as_ref(),
                    "--quiet".as_ref(),
                    "--filter=tree:0".as_ref(),
                    "origin".as_ref(),
                    commit.as_ref(),
                ],
                false,
            );
            if let Err(e) = fetched {
                bail!(
                    "{}: flint.lock names {tag} at commit {commit}, which {url} no longer \
                     has ({e:#}). Take {}'s table out of flint.lock to take what the tag \
                     names now",
                    want.name,
                    want.name
                );
            }
            mirrors.insert(url.clone(), self.clone());
        }
        let mut release = self.release_at(&want.name, commit, offline)?;
        if release.version != version {
            bail!(
                "{}: flint.lock names {} at commit {commit}, and that commit's manifest \
                 states {}",
                want.name,
                entry.version,
                release.version
            );
        }
        release.tag = tag.clone();
        Ok(admits(&release.engine, api).then_some(LockedRelease { release, moved_to }))
    }

    /// The full commit a rev names, if the mirror holds it.
    pub(super) fn commit_of(&self, rev: &str) -> Option<String> {
        let spec = format!("{rev}^{{commit}}");
        git(
            &[
                "-C".as_ref(),
                self.dir.as_os_str(),
                "rev-parse".as_ref(),
                "--verify".as_ref(),
                "--quiet".as_ref(),
                spec.as_ref(),
            ],
            true,
        )
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    }

    /// A release read from the package's manifest at `commit` (a `rev`
    /// pin, which has no tag message).
    fn release_at(&self, name: &str, commit: &str, offline: bool) -> Result<Release> {
        let (prefix, _) = self.prefix_at(name, commit, offline)?;
        let spec = format!("{commit}:{prefix}{MANIFEST_FILE}");
        let text = git(
            &[
                "-C".as_ref(),
                self.dir.as_os_str(),
                "show".as_ref(),
                spec.as_ref(),
            ],
            offline,
        )?;
        let file = PathBuf::from(format!(
            "{}@{}/{prefix}{MANIFEST_FILE}",
            self.url,
            short(commit)
        ));
        let p = flint_core::package::parse(&text, &file).map_err(|problems| {
            let lines: Vec<String> = problems.iter().map(|d| d.one_line()).collect();
            anyhow::anyhow!(
                "{} doesn't read:\n  {}",
                project::shown(&file),
                lines.join("\n  ")
            )
        })?;
        Ok(Release {
            name: p.name,
            version: semver::Version::parse(&p.version)?,
            engine: p.engine.unwrap_or_else(|| "*".into()),
            requires: p.requires,
            recommends: p.recommends,
            tag: format!("rev {}", short(commit)),
            commit: commit.to_string(),
            notes: String::new(),
        })
    }

    /// Where `name`'s folder is at `commit`: `packages/<name>/`, or the
    /// repository's root when its manifest is there (a package repository).
    fn prefix_at(&self, name: &str, commit: &str, offline: bool) -> Result<(String, bool)> {
        let d = self.dir.as_os_str();
        for (prefix, root) in [(format!("packages/{name}/"), false), (String::new(), true)] {
            let spec = format!("{commit}:{prefix}{MANIFEST_FILE}");
            let there = git(
                &[
                    "-C".as_ref(),
                    d,
                    "cat-file".as_ref(),
                    "-e".as_ref(),
                    spec.as_ref(),
                ],
                offline,
            );
            if there.is_ok() {
                return Ok((prefix, root));
            }
        }
        bail!(
            "{name}: {} at {} has neither packages/{name}/{MANIFEST_FILE} nor a {MANIFEST_FILE} at \
             its root{}",
            self.url,
            short(commit),
            if offline {
                " (or, --offline, the mirror lacks that commit's trees)"
            } else {
                ""
            }
        )
    }

    /// The package's files at `r`'s commit, read through a checkout into a
    /// scratch folder under `scratch` (git fetches the trees and blobs it
    /// lacks then, in one go for the blobs).
    fn files_at(
        &self,
        name: &str,
        r: &Release,
        offline: bool,
        scratch: &Path,
    ) -> Result<BTreeMap<String, Vec<u8>>> {
        let (prefix, root) = self.prefix_at(name, &r.commit, offline)?;
        let work = scratch.join(format!(".checkout-{}-{name}", std::process::id()));
        if work.exists() {
            std::fs::remove_dir_all(&work)?;
        }
        std::fs::create_dir_all(&work)?;
        let index = work.with_extension("index");
        let git_dir = format!("--git-dir={}", self.dir.display());
        let work_tree = format!("--work-tree={}", work.display());
        let pathspec = if root {
            ".".to_string()
        } else {
            prefix.clone()
        };
        let done = git_raw(
            &[
                git_dir.as_ref(),
                work_tree.as_ref(),
                "-c".as_ref(),
                "core.autocrlf=false".as_ref(),
                "-c".as_ref(),
                "core.eol=lf".as_ref(),
                "checkout".as_ref(),
                "--quiet".as_ref(),
                r.commit.as_ref(),
                "--".as_ref(),
                pathspec.as_ref(),
            ],
            offline,
            &[("GIT_INDEX_FILE", index.as_os_str())],
        );
        let files = done.and_then(|_| {
            let base = if root {
                work.clone()
            } else {
                work.join(&prefix)
            };
            folder_files(&base)
        });
        let _ = std::fs::remove_dir_all(&work);
        let _ = std::fs::remove_file(&index);
        files.with_context(|| {
            format!(
                "reading {name} at {} ({}) from the mirror {}",
                r.tag,
                short(&r.commit),
                project::shown(&self.dir)
            )
        })
    }
}

/// Every release the mirror's tags state (#2117's data form): an annotated
/// `<name>-v<version>` tag whose message opens with TOML chunks stating
/// that name and version. Any other tag is passed over, as
/// `scripts/package-releases.py list` does.
fn read_releases(dir: &Path) -> Result<Vec<Release>> {
    let format = "--format=%(refname:strip=2)%1f%(objecttype)%1f%(*objectname)%1f%(contents)%1e";
    let out = git(
        &[
            "-C".as_ref(),
            dir.as_os_str(),
            "for-each-ref".as_ref(),
            "refs/tags".as_ref(),
            format.as_ref(),
        ],
        true,
    )?;
    Ok(parse_releases(&out))
}

/// [`read_releases`]' parse of `for-each-ref`'s records.
fn parse_releases(out: &str) -> Vec<Release> {
    let mut releases = Vec::new();
    for rec in out.split('\x1e') {
        let rec = rec.trim_start_matches(['\n', '\r']);
        let fields: Vec<&str> = rec.splitn(4, '\x1f').collect();
        let [tag, kind, commit, message] = fields[..] else {
            continue;
        };
        if kind != "tag" {
            continue;
        }
        let Some((name, version)) = split_tag(tag) else {
            continue;
        };
        let (head, notes) = split_message(message);
        let Ok(data) = head.parse::<toml::Table>() else {
            continue;
        };
        let pkg = data.get("package").and_then(|p| p.as_table());
        let stated = |key: &str| pkg.and_then(|p| p.get(key)).and_then(|v| v.as_str());
        let number = if name == "engine" {
            stated("api")
        } else {
            stated("version")
        };
        if stated("name") != Some(name) || number != Some(version) {
            continue;
        }
        let Ok(v) = semver::Version::parse(version) else {
            continue;
        };
        let strings = |table: &str| -> BTreeMap<String, String> {
            data.get(table)
                .and_then(|r| r.as_table())
                .map(|t| {
                    t.iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                        .collect()
                })
                .unwrap_or_default()
        };
        let requires = strings("requires");
        let recommends = strings("recommends");
        releases.push(Release {
            name: name.to_string(),
            version: v,
            // The kernel's own range is its `api`, as the release script says
            engine: if name == "engine" {
                version.to_string()
            } else {
                stated("engine").unwrap_or("*").to_string()
            },
            requires,
            recommends,
            tag: tag.to_string(),
            commit: commit.trim().to_string(),
            notes,
        });
    }
    releases
}

/// `toy-v0.2.0` as (`toy`, `0.2.0`): the shortest name before a `-v` that
/// a version follows, as the release script's `TAG_RE` reads it.
fn split_tag(tag: &str) -> Option<(&str, &str)> {
    let mut from = 0;
    while let Some(at) = tag[from..].find("-v") {
        let at = from + at;
        let (name, version) = (&tag[..at], &tag[at + 2..]);
        let leads = version
            .split('.')
            .take(3)
            .filter(|p| !p.is_empty() && p.chars().next().is_some_and(|c| c.is_ascii_digit()))
            .count()
            == 3;
        let name_ok = name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if leads && name_ok && !version.chars().any(char::is_whitespace) {
            return Some((name, version));
        }
        from = at + 2;
    }
    None
}

/// A tag message as its head (its leading blank-line-separated chunks that
/// open with `[`) and its notes (the rest, blank lines trimmed), as the
/// release script's `split_message` splits it.
fn split_message(message: &str) -> (String, String) {
    let text = message.replace("\r\n", "\n");
    let chunks: Vec<&str> = text.split("\n\n").collect();
    let n = chunks
        .iter()
        .take_while(|c| c.trim_start().starts_with('['))
        .count();
    let notes = chunks[n..].join("\n\n");
    // The notes open with #2117's `Notes:` line, which says nothing past
    // the message's own head
    let notes = notes.trim_matches('\n');
    let notes = notes.strip_prefix("Notes:").unwrap_or(notes);
    (chunks[..n].join("\n\n"), notes.trim().to_string())
}

/// The written folder's manifest, held to the tag that named it: the
/// same name and version, the version one the line allows.
fn check_manifest(
    want: &Want,
    r: &Release,
    files: &BTreeMap<String, Vec<u8>>,
    url: &str,
) -> Result<()> {
    let Some(bytes) = files.get(MANIFEST_FILE) else {
        bail!("{}: {url} at {} has no {MANIFEST_FILE}", want.name, r.tag);
    };
    let file = PathBuf::from(format!("{url} at {}: {MANIFEST_FILE}", r.tag));
    let p =
        flint_core::package::parse(&String::from_utf8_lossy(bytes), &file).map_err(|problems| {
            let lines: Vec<String> = problems.iter().map(|d| d.one_line()).collect();
            anyhow::anyhow!(
                "{}'s manifest at {} doesn't read:\n  {}",
                want.name,
                r.tag,
                lines.join("\n  ")
            )
        })?;
    if p.name != want.name {
        bail!(
            "[packages] names `{}`, and the manifest at {url}'s {} states `{}`",
            want.name,
            r.tag,
            p.name
        );
    }
    if p.version != r.version.to_string() {
        bail!(
            "{url}'s tag {} says {} {}, and the manifest at its commit states {}",
            r.tag,
            want.name,
            r.version,
            p.version
        );
    }
    Ok(())
}

// ── Written out for this engine (section 9) ──────────────────────────

/// What a written-out manifest needs from the engine's workspace.
#[derive(Debug, Clone)]
pub(super) struct EngineCrates {
    root: PathBuf,
    /// `[workspace.package]`.
    package: toml::Table,
    /// `[workspace.dependencies]`.
    deps: toml::Table,
    /// Every workspace crate a path can name, by crate name: the
    /// workspace's path dependencies and each carried package's crates.
    paths: BTreeMap<String, PathBuf>,
}

impl EngineCrates {
    fn read(engine: &Path, carried: &Packages) -> Result<EngineCrates> {
        let file = engine.join("Cargo.toml");
        let text = std::fs::read_to_string(&file)
            .with_context(|| format!("reading {}", project::shown(&file)))?;
        let t: toml::Table = text
            .parse()
            .with_context(|| format!("parsing {}", project::shown(&file)))?;
        let ws = t
            .get("workspace")
            .and_then(|w| w.as_table())
            .cloned()
            .unwrap_or_default();
        let table = |k: &str| {
            ws.get(k)
                .and_then(|v| v.as_table())
                .cloned()
                .unwrap_or_default()
        };
        let deps = table("dependencies");
        let mut paths = BTreeMap::new();
        for (name, v) in &deps {
            if let Some(p) = v.get("path").and_then(|p| p.as_str()) {
                let real = v.get("package").and_then(|p| p.as_str()).unwrap_or(name);
                paths.insert(real.to_string(), plain(&engine.join(p)));
            }
        }
        for p in &carried.packages {
            if p.source.is_some() || p.tier == Tier::Game {
                continue;
            }
            for c in &p.provides.crates {
                let dir = if p.tier == Tier::Kernel {
                    engine.join("crates").join(c)
                } else {
                    p.dir().join("crates").join(c)
                };
                paths.entry(c.clone()).or_insert_with(|| plain(&dir));
            }
        }
        Ok(EngineCrates {
            root: engine.to_path_buf(),
            package: table("package"),
            deps,
            paths,
        })
    }
}

const WRITTEN: &str = "# Written out by `flint build`";

/// `krate`'s Cargo.toml (`text`, at the copy in `pkg`) written out for this
/// engine: no workspace inheritance, every Flint crate a path to the copy
/// chosen, its version `cargo_version`, no lints table, dev-dependencies or
/// automatic targets beyond its own `[lib]` and `[[bin]]`s.
fn written_manifest(
    text: &str,
    krate: &Path,
    pkg: &Path,
    engine: &EngineCrates,
    chosen: &BTreeMap<String, PathBuf>,
    cargo_version: &str,
) -> Result<String> {
    let mut t: toml::Table = text.parse()?;
    let package = t
        .get_mut("package")
        .and_then(|p| p.as_table_mut())
        .context("no [package]")?;
    for (key, value) in package.iter_mut() {
        if inherits(value) {
            *value = engine.package.get(key).cloned().with_context(|| {
                format!(
                    "`{key}.workspace = true`, and the engine's [workspace.package] has no `{key}`"
                )
            })?;
        }
    }
    package.insert("version".into(), toml::Value::String(cargo_version.into()));
    package.insert("publish".into(), toml::Value::Boolean(false));
    for auto in ["autotests", "autoexamples", "autobenches"] {
        package.insert(auto.into(), toml::Value::Boolean(false));
    }
    t.remove("lints");
    t.remove("dev-dependencies");
    t.remove("workspace");
    let place = |deps: &mut toml::Table| -> Result<()> {
        for (key, value) in deps.iter_mut() {
            *value = dependency(key, value, krate, pkg, engine, chosen)?;
        }
        Ok(())
    };
    for kind in ["dependencies", "build-dependencies"] {
        if let Some(deps) = t.get_mut(kind).and_then(|d| d.as_table_mut()) {
            place(deps)?;
        }
    }
    if let Some(targets) = t.get_mut("target").and_then(|t| t.as_table_mut()) {
        for (_, target) in targets.iter_mut() {
            if let Some(target) = target.as_table_mut() {
                target.remove("dev-dependencies");
                for kind in ["dependencies", "build-dependencies"] {
                    if let Some(deps) = target.get_mut(kind).and_then(|d| d.as_table_mut()) {
                        place(deps)?;
                    }
                }
            }
        }
    }
    // `[package]` first, as a person writes one; the rest in name order
    let mut head = toml::Table::new();
    if let Some(p) = t.remove("package") {
        head.insert("package".into(), p);
    }
    Ok(format!(
        "{WRITTEN} for the engine at {} (ADR 0145 section 9, #2171):\n\
         # the original is Cargo.toml.orig beside it. Written again each build.\n\n{}\n{}",
        project::shown(&engine.root),
        toml::to_string(&head)?,
        toml::to_string(&t)?
    ))
}

/// Whether a manifest value is `{ workspace = true }`.
fn inherits(value: &toml::Value) -> bool {
    value
        .as_table()
        .and_then(|t| t.get("workspace"))
        .and_then(|w| w.as_bool())
        == Some(true)
}

/// One dependency line, written out: the workspace's value laid under the
/// line's own keys, then a path to the copy chosen for a Flint crate.
fn dependency(
    key: &str,
    value: &toml::Value,
    krate: &Path,
    pkg: &Path,
    engine: &EngineCrates,
    chosen: &BTreeMap<String, PathBuf>,
) -> Result<toml::Value> {
    let mut line: toml::Table = match value {
        toml::Value::String(v) => {
            let mut t = toml::Table::new();
            t.insert("version".into(), toml::Value::String(v.clone()));
            t
        }
        toml::Value::Table(t) => t.clone(),
        other => bail!("`{key}` is {other}, not a dependency"),
    };
    if inherits(value) {
        let mut base: toml::Table = match engine.deps.get(key) {
            Some(toml::Value::String(v)) => {
                let mut t = toml::Table::new();
                t.insert("version".into(), toml::Value::String(v.clone()));
                t
            }
            Some(toml::Value::Table(t)) => t.clone(),
            _ => bail!(
                "`{key}.workspace = true`, and the engine's [workspace.dependencies] has no `{key}`"
            ),
        };
        if let Some(p) = base.get("path").and_then(|p| p.as_str()) {
            let abs = plain(&engine.root.join(p));
            base.insert("path".into(), toml::Value::String(slashed(&abs)));
        }
        line.remove("workspace");
        for (k, v) in line {
            if k == "features" {
                let mut all: Vec<toml::Value> = base
                    .get("features")
                    .and_then(|f| f.as_array())
                    .cloned()
                    .unwrap_or_default();
                for f in v.as_array().cloned().unwrap_or_default() {
                    if !all.contains(&f) {
                        all.push(f);
                    }
                }
                base.insert("features".into(), toml::Value::Array(all));
            } else {
                base.insert(k, v);
            }
        }
        line = base;
    }
    let real = line
        .get("package")
        .and_then(|p| p.as_str())
        .unwrap_or(key)
        .to_string();
    if let Some(dir) = chosen.get(&real) {
        line.insert("path".into(), toml::Value::String(slashed(dir)));
        line.remove("version");
    } else if let Some(p) = line.get("path").and_then(|p| p.as_str()).map(String::from) {
        // A path of the package's own (a sibling crate) stays inside the copy
        let at = plain(&krate.join(&p));
        if !at.starts_with(plain(pkg)) {
            bail!(
                "`{key}` is a path ({p}) outside the package's folder, to a crate this engine \
                 doesn't have"
            );
        }
        line.insert("path".into(), toml::Value::String(slashed(&at)));
    }
    Ok(toml::Value::Table(line))
}

/// A path as cargo reads one in a manifest: [`plain`], `/`-separated.
fn slashed(path: &Path) -> String {
    plain(path).to_string_lossy().replace('\\', "/")
}

/// `normal`, less Windows' verbatim prefix (`\\?\C:\..`, which
/// `canonicalize` gives the engine's folder): cargo refuses it in a
/// dependency's `path` ("invalid path url"), and a comparison between a
/// verbatim spelling and a plain one never matches.
pub(super) fn plain(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    let text = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_string()
    } else if let Some(rest) = text.strip_prefix("//?/") {
        rest.to_string()
    } else {
        text.into_owned()
    };
    normal(Path::new(&text))
}

/// Refuse a game package's crate that inherits from a workspace it isn't
/// in (section 9, Measured real case 1): outside the engine's folder cargo
/// finds no workspace to inherit from, and says so only once it builds.
pub(super) fn refuse_inheriting(krate: &Path, engine: &Path, package_file: &Path) -> Result<()> {
    if plain(krate).starts_with(plain(engine)) {
        return Ok(());
    }
    let file = krate.join("Cargo.toml");
    let Ok(text) = std::fs::read_to_string(&file) else {
        return Ok(());
    };
    let mut table = String::new();
    for (n, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            table = trimmed.to_string();
        }
        let code = trimmed.split('#').next().unwrap_or("").replace(' ', "");
        if code.contains("workspace=true") || code.contains(".workspace=true") {
            bail!(
                "{}:{}: `{}`{}: the crate of a game package ({}) inherits from a workspace, and \
                 outside the engine's folder it is in none. Write the value itself (the \
                 template `flint init --package` writes does)",
                project::shown(&file),
                n + 1,
                trimmed,
                if table.is_empty() {
                    String::new()
                } else {
                    format!(" under {table}")
                },
                project::shown(package_file)
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_splits_where_its_version_begins() {
        assert_eq!(split_tag("toy-v0.2.0"), Some(("toy", "0.2.0")));
        assert_eq!(
            split_tag("debug-hud-v1.0.0-rc.1"),
            Some(("debug-hud", "1.0.0-rc.1"))
        );
        assert_eq!(split_tag("rig-2d-v0.1.0"), Some(("rig-2d", "0.1.0")));
        assert_eq!(split_tag("dxc-static-vX"), None);
        assert_eq!(split_tag("v0.1.0"), None);
    }

    #[test]
    fn a_release_is_a_tag_whose_message_states_it() {
        let rec = |tag: &str, kind: &str, msg: &str| {
            format!("{tag}\x1f{kind}\x1f{}\x1f{msg}\x1e", "a".repeat(40))
        };
        let out = [
            rec(
                "toy-v0.2.0",
                "tag",
                "[package]\nname = \"toy\"\nversion = \"0.2.0\"\nengine = \"^0.1\"\n\n[requires]\nphysics = \"^0.1\"\n\nNotes:\n- a note\n",
            ),
            // States another version: not a release
            rec("toy-v0.3.0", "tag", "[package]\nname = \"toy\"\nversion = \"0.2.9\"\n"),
            // A light tag
            rec("toy-v0.4.0", "commit", ""),
            rec("dxc-static-v1", "tag", "x"),
        ]
        .concat();
        let releases = parse_releases(&out);
        assert_eq!(releases.len(), 1);
        let r = &releases[0];
        assert_eq!(
            (r.name.as_str(), r.version.to_string()),
            ("toy", "0.2.0".into())
        );
        assert_eq!(r.engine, "^0.1");
        assert_eq!(r.requires["physics"], "^0.1");
    }

    fn git_in(dir: &Path, args: &[&str]) {
        let o = Command::new("git")
            .args([
                "-c",
                "user.name=flint-test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }

    /// The reader is the release script's (#2117): on one repository of
    /// tags, releases and not, `read_releases` and `package-releases.py
    /// list --json` keep the same tags with the same data.
    #[test]
    fn a_tags_notes_are_what_follows_its_head() {
        let (head, notes) = split_message(
            "[package]\r\nname = \"toy\"\r\n\r\n[recommends]\r\nliving = \"props\"\r\n\r\n\
             Notes:\r\n- adds toy_pull()\r\n\r\n- and more\r\n",
        );
        assert_eq!(
            head,
            "[package]\nname = \"toy\"\n\n[recommends]\nliving = \"props\""
        );
        assert_eq!(notes, "- adds toy_pull()\n\n- and more");
        assert_eq!(split_message("[package]\nname = \"x\"").1, "");
        assert_eq!(split_message("[package]\n\nNotes: none").1, "none");
    }

    #[test]
    fn the_tags_read_as_the_release_script_reads_them() {
        let dir = std::env::temp_dir().join(format!("flint-release-parity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        let engine = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        std::fs::copy(
            engine.join("scripts/package-releases.py"),
            dir.join("scripts/package-releases.py"),
        )
        .unwrap();
        git_in(&dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("README"), "x\n").unwrap();
        git_in(&dir, &["add", "-A"]);
        git_in(&dir, &["commit", "-q", "-m", "one"]);
        let tags: &[(&str, &str)] = &[
            (
                "toy-v0.2.0",
                "[package]\nname = \"toy\"\nversion = \"0.2.0\"\nengine = \"^0.1\"\n\n\
                 [requires]\nphysics = \"^0.1\"\n\nNotes:\n- one\n",
            ),
            (
                "toy-v0.3.0-rc.1",
                "[package]\nname = \"toy\"\nversion = \"0.3.0-rc.1\"\n\nNotes: none",
            ),
            (
                "rig-2d-v0.1.0",
                "[package]\nname = \"rig-2d\"\nversion = \"0.1.0\"\nengine = \"^0.1\"",
            ),
            (
                "engine-v0.1.0",
                "[package]\nname = \"engine\"\nversion = \"0.1.0\"\napi = \"0.1.0\"",
            ),
            // Not releases: another version, another name, no head
            (
                "toy-v0.4.0",
                "[package]\nname = \"toy\"\nversion = \"0.4.1\"",
            ),
            (
                "toy-v0.5.0",
                "[package]\nname = \"boy\"\nversion = \"0.5.0\"",
            ),
            ("toy-v0.6.0", "Notes: a tag with no head"),
            ("dxc-static-v1", "[package]\nname = \"dxc-static\""),
        ];
        for (tag, message) in tags {
            let file = dir.join(".git").join("MSG");
            std::fs::write(&file, message).unwrap();
            let file = file.to_string_lossy().into_owned();
            git_in(&dir, &["tag", "-a", tag, "-F", &file, "--cleanup=verbatim"]);
        }
        git_in(&dir, &["tag", "toy-v0.7.0"]);

        type Row = (String, String, String, String);
        let ours: BTreeSet<Row> = read_releases(&dir)
            .unwrap()
            .into_iter()
            .map(|r| {
                let req: Vec<String> = r.requires.iter().map(|(k, v)| format!("{k}={v}")).collect();
                (r.tag, r.version.to_string(), r.engine, req.join(","))
            })
            .collect();
        let python = if cfg!(windows) { "python" } else { "python3" };
        let o = Command::new(python)
            .arg(dir.join("scripts/package-releases.py"))
            .args(["list", "--json"])
            .output();
        let Some(o) = o.ok().filter(|o| o.status.success()) else {
            eprintln!("skipped: no {python} to run package-releases.py");
            return;
        };
        let rows: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        let theirs: BTreeSet<Row> = rows
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let req: Vec<String> = r["requires"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, v)| format!("{k}={}", v.as_str().unwrap()))
                    .collect();
                (
                    r["tag"].as_str().unwrap().to_string(),
                    r["version"].as_str().unwrap().to_string(),
                    r["engine"].as_str().unwrap().to_string(),
                    req.join(","),
                )
            })
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(ours.len(), 4, "{ours:?}");
        assert_eq!(ours, theirs);
    }

    #[test]
    fn a_mirror_lives_under_its_host_and_path() {
        let p = |u: &str| mirror_path(u).to_string_lossy().replace('\\', "/");
        assert_eq!(
            p("https://github.com/chrischaps/Flint"),
            "github.com/chrischaps/Flint.git"
        );
        assert_eq!(
            p("https://github.com/chrischaps/Flint.git"),
            "github.com/chrischaps/Flint.git"
        );
        assert_eq!(
            p("git@github.com:chrischaps/flint-rhythm.git"),
            "github.com/chrischaps/flint-rhythm.git"
        );
        assert_eq!(p("ssh://git@host:22/a/b"), "host/a/b.git");
        assert_eq!(p("file:///C:/tmp/remote"), "file/C_/tmp/remote.git");
    }

    /// The real build's first failure: cargo refuses a verbatim path.
    #[cfg(windows)]
    #[test]
    fn a_written_path_is_never_verbatim() {
        assert_eq!(
            slashed(Path::new(r"\\?\C:\e\crates\flint-core")),
            "C:/e/crates/flint-core"
        );
        assert_eq!(
            slashed(Path::new(r"\\?\UNC\host\share\e")),
            "//host/share/e"
        );
        assert_eq!(plain(Path::new(r"\\?\C:\e\x")), plain(Path::new(r"C:\e\x")));
    }

    #[test]
    fn a_plain_range_passes_a_pre_release_over() {
        let v = |s: &str| semver::Version::parse(s).unwrap();
        assert!(matches_req("*", &v("0.3.0")));
        assert!(!matches_req("*", &v("0.4.0-rc.1")));
        assert!(!matches_req("^0.4", &v("0.4.0-rc.1")));
        assert!(matches_req("^0.4.0-rc", &v("0.4.0-rc.1")));
    }

    #[test]
    fn a_written_manifest_inherits_nothing_and_points_at_the_copies_chosen() {
        let engine = EngineCrates {
            root: PathBuf::from("/e"),
            package: toml::from_str("version = \"0.1.0\"\nedition = \"2021\"\nlicense = \"MIT\"")
                .unwrap(),
            deps: toml::from_str(
                "flint-core = { path = \"crates/flint-core\" }\n\
                 flint-physics = { path = \"packages/physics/crates/flint-physics\" }\n\
                 toml = \"0.8\"\nclap = { version = \"4.5\", features = [\"derive\"] }",
            )
            .unwrap(),
            paths: BTreeMap::new(),
        };
        let mut chosen = BTreeMap::new();
        chosen.insert(
            "flint-core".to_string(),
            PathBuf::from("/e/crates/flint-core"),
        );
        chosen.insert(
            "flint-physics".to_string(),
            PathBuf::from("/g/.flint/packages/physics-0.2.0/crates/flint-physics"),
        );
        let text = "[package]\nname = \"flint-toy\"\nversion.workspace = true\nedition.workspace = true\n\n\
                    [dependencies]\nflint-core = { workspace = true }\nflint-physics = { workspace = true, optional = true }\n\
                    toml = { workspace = true }\nclap = { workspace = true, features = [\"env\"] }\n\n\
                    [dev-dependencies]\ntempfile = \"3\"\n\n[lints]\nworkspace = true\n";
        let out = written_manifest(
            text,
            Path::new("/g/.flint/packages/toy-0.2.0/crates/flint-toy"),
            Path::new("/g/.flint/packages/toy-0.2.0"),
            &engine,
            &chosen,
            "0.2.0+g0123456789ab",
        )
        .unwrap();
        assert!(!out.contains("workspace"), "{out}");
        let t: toml::Table = out.parse().unwrap();
        assert_eq!(
            t["package"]["version"].as_str(),
            Some("0.2.0+g0123456789ab")
        );
        assert_eq!(t["package"]["edition"].as_str(), Some("2021"));
        let deps = t["dependencies"].as_table().unwrap();
        assert!(deps["flint-core"]["path"]
            .as_str()
            .unwrap()
            .ends_with("crates/flint-core"));
        assert!(deps["flint-physics"]["path"]
            .as_str()
            .unwrap()
            .contains("physics-0.2.0"));
        assert_eq!(deps["flint-physics"]["optional"].as_bool(), Some(true));
        assert_eq!(deps["toml"]["version"].as_str(), Some("0.8"));
        let clap: Vec<&str> = deps["clap"]["features"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(clap, ["derive", "env"]);
        assert!(t.get("dev-dependencies").is_none() && t.get("lints").is_none());
    }
}
