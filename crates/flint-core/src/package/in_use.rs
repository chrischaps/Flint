//! `[packages]` in `flint.toml`: which packages a game uses (ADR 0136
//! decision 9, #1334).
//!
//! ```toml
//! [packages]
//! living = "*"      # a feature package, any version
//! debug-hud = false # drop a standard package
//! ```
//!
//! [`PackageList`] is the table as written, checked for its shape when the
//! manifest is read (a name, a version requirement's syntax, `false`).
//! [`InUse`] is that list held to the engine's manifests: the kernel, every
//! standard package not set to `false`, every feature package listed, and
//! what those require. A name no package has, a `false` that can't be, a
//! requirement left out and a version requirement the package's version on
//! disk doesn't meet (#2116) are its errors, each a `bad-manifest` naming
//! the line. `"*"` is any version, a pre-release too. With no `[packages]` key there is no `InUse` and every package is
//! in, as before the key existed.
//!
//! A package the manifests don't know (a player newer than the project's
//! `engine/` subtree has one the subtree predates) is not left out: the
//! list had no way to name it ([`InUse::is_on`], #1678).
//!
//! What it decides: which packages' schemas load
//! ([`crate::project::schema_dirs`]), which script modules `flint script
//! api` lists and `flint script check` accepts, and how `flint check` words
//! a component, scene table or script function of a package left out:
//! `unlisted-package`, with the line to add ([`InUse::name_unlisted`]).

use super::{Kind, Package, Packages, Tier};
use crate::diagnostic::{codes, did_you_mean, Diagnostic};
use crate::project::shown;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The table `flint.toml` lists packages in.
pub const TABLE: &str = "packages";

/// What one line of `[packages]` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    /// A version requirement (`"*"`, `"^0.1"`), its syntax checked when
    /// read and held to the package's version on disk by [`InUse::resolve`]
    /// (#2116).
    Version(String),
    /// `false`: a standard package left out.
    Off,
    /// A table naming where it comes from (ADR 0145 section 4, #2171): a
    /// git repository's tags or a folder. `flint build` fetches it into
    /// `.flint/packages/`, where every other reader finds it.
    Source(super::Source),
}

impl Wanted {
    /// The line's value as one canonical line: `"^0.2"`, `false`, or
    /// `{ version = "^0.2", git = "<url>", tag = "<t>" }`. What `flint
    /// build` records a fetch for, so a reader can tell the line moved.
    pub fn spelled(&self) -> String {
        use super::source::{From, Pin};
        match self {
            Wanted::Version(req) => format!("{req:?}"),
            Wanted::Off => "false".into(),
            Wanted::Source(src) => {
                let from = match &src.from {
                    From::Git { url, pin } => {
                        let pin = match pin {
                            Some(Pin::Tag(t)) => format!(", tag = {t:?}"),
                            Some(Pin::Rev(r)) => format!(", rev = {r:?}"),
                            None => String::new(),
                        };
                        format!("git = {url:?}{pin}")
                    }
                    From::Path(p) => format!("path = {:?}", p.to_string_lossy().replace('\\', "/")),
                };
                format!("{{ version = {:?}, {from} }}", src.version)
            }
        }
    }

    /// The version requirement the line holds the package to, if any.
    pub fn requirement(&self) -> Option<&str> {
        match self {
            Wanted::Version(req) => Some(req),
            Wanted::Source(src) => Some(&src.version),
            Wanted::Off => None,
        }
    }
}

/// One line of `[packages]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub wanted: Wanted,
}

/// `[packages]` as `flint.toml` writes it, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageList {
    /// The manifest it is in.
    pub file: PathBuf,
    pub entries: Vec<Listed>,
}

/// Why a `[packages]` line can't be read: its dotted key and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListError {
    pub key: String,
    pub message: String,
}

impl PackageList {
    /// Read the `[packages]` value of `file`: a table of names to a version
    /// requirement, `false`, or a source's table (`{ version, git }`,
    /// `{ version, path }`; [`super::Source::read`], #2171).
    pub fn read(value: &toml::Value, file: &Path) -> Result<PackageList, ListError> {
        let Some(table) = value.as_table() else {
            return Err(ListError {
                key: TABLE.into(),
                message: format!(
                    "must be a table of package names (`[packages]`, then `living = \"*\"`), not {}",
                    super::a(value.type_str())
                ),
            });
        };
        let mut entries = Vec::new();
        for (name, value) in table {
            let key = format!("{TABLE}.{name}");
            if !super::is_name(name) {
                return Err(ListError {
                    key,
                    message: format!(
                        "`{name}` is no package name (lowercase letters, digits and `-`)"
                    ),
                });
            }
            let wanted = match value {
                toml::Value::String(req) => match semver::VersionReq::parse(req) {
                    Ok(_) => Wanted::Version(req.clone()),
                    Err(e) => {
                        return Err(ListError {
                            key,
                            message: format!(
                                "`{req}` is no version requirement ({e}); write `\"*\"` for any"
                            ),
                        })
                    }
                },
                toml::Value::Boolean(false) => Wanted::Off,
                toml::Value::Boolean(true) => {
                    return Err(ListError {
                        key,
                        message: format!(
                            "a package is listed with a version requirement: `{name} = \"*\"`, \
                             not `true`"
                        ),
                    })
                }
                toml::Value::Table(t) => match super::Source::read(t) {
                    Ok(src) => Wanted::Source(src),
                    Err(message) => return Err(ListError { key, message }),
                },
                other => {
                    return Err(ListError {
                        key,
                        message: format!(
                            "a version requirement (`\"*\"`) or `false`, not {}",
                            super::a(other.type_str())
                        ),
                    })
                }
            };
            entries.push(Listed {
                name: name.clone(),
                wanted,
            });
        }
        Ok(PackageList {
            file: file.to_path_buf(),
            entries,
        })
    }

    pub fn get(&self, name: &str) -> Option<&Listed> {
        self.entries.iter().find(|e| e.name == name)
    }

    /// Whether `[packages]` sets `name = false`.
    pub fn is_off(&self, name: &str) -> bool {
        self.get(name).is_some_and(|e| e.wanted == Wanted::Off)
    }
}

/// The packages a game is built and checked with: a [`PackageList`] held
/// to the engine's manifests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InUse {
    /// The `flint.toml` whose `[packages]` decided it.
    pub manifest: PathBuf,
    /// Every package in, by name: the kernel, the standard packages not
    /// set to `false`, the feature packages listed and what they require.
    pub on: BTreeSet<String>,
    /// The manifests of every package left out, by tier then name. Every
    /// package the manifests know is here or in `on`.
    pub left_out: Vec<Package>,
    /// The names set to `false`.
    pub off: BTreeSet<String>,
}

impl InUse {
    /// Hold `list` to the manifests of `packages`. Every mistake at once,
    /// each a `bad-manifest` on `list.file` with the line's key as field.
    pub fn resolve(list: &PackageList, packages: &Packages) -> Result<InUse, Vec<Diagnostic>> {
        let mut problems = Vec::new();
        let problem = |key: &str, message: String| {
            Diagnostic::error(codes::BAD_MANIFEST, message)
                .file(&list.file)
                .field(format!("{TABLE}.{key}"))
        };
        let names = || packages.packages.iter().map(|p| p.name.as_str());
        let mut on: BTreeSet<String> = BTreeSet::new();
        for p in &packages.packages {
            if matches!(p.tier, Tier::Kernel | Tier::Standard) {
                on.insert(p.name.clone());
            }
        }
        let unfetched = |name: &str, src: &super::Source, why: &str| {
            problem(
                name,
                format!(
                    "`{name}` comes from {}, and {why}: run `flint build`",
                    src.spelled()
                ),
            )
            .hint(format!(
                "`flint build` fetches it into {}/ (ADR 0145 section 4); no other command \
                 fetches",
                super::source::FETCHED_DIR
            ))
        };
        for entry in &list.entries {
            let Some(package) = packages.get(&entry.name) else {
                if let Wanted::Source(src) = &entry.wanted {
                    problems.push(unfetched(&entry.name, src, "it isn't fetched"));
                    continue;
                }
                // One the engine doesn't carry, which the kernel says where
                // to find (rhythm, #2175): the line that brings it in
                if let Some(at) = packages.outside(&entry.name) {
                    problems.push(
                        problem(
                            &entry.name,
                            format!(
                                "the engine doesn't carry `{}`: it lives in its own repository, {}",
                                entry.name, at.git
                            ),
                        )
                        .hint(format!(
                            "write `{}` in its place, then run `flint build`",
                            at.line(&entry.name)
                        )),
                    );
                    continue;
                }
                let all: Vec<&str> = names().collect();
                problems.push(
                    problem(
                        &entry.name,
                        format!(
                            "no package `{}` (the packages are {})",
                            entry.name,
                            all.join(", ")
                        ),
                    )
                    .hint_opt(did_you_mean(&entry.name, names())),
                );
                continue;
            };
            match (&entry.wanted, package.tier) {
                (Wanted::Source(src), _) => {
                    match &package.source {
                        None => problems.push(unfetched(&entry.name, src, "it isn't fetched")),
                        Some(from)
                            if package.fetched_for.as_deref()
                                != Some(entry.wanted.spelled().as_str()) =>
                        {
                            problems.push(unfetched(
                                &entry.name,
                                src,
                                &format!(
                                    "the copy fetched is from {from}, for the line {}",
                                    package.fetched_for.as_deref().unwrap_or("?")
                                ),
                            ))
                        }
                        Some(_) if !super::admits(&src.version, &package.version) => {
                            problems.push(unfetched(
                                &entry.name,
                                src,
                                &format!(
                                    "the copy fetched is {}, outside `{}`",
                                    package.version, src.version
                                ),
                            ))
                        }
                        Some(_) => {}
                    }
                    on.insert(package.name.clone());
                }
                (Wanted::Version(req), _) => {
                    // Held to the version on disk (#2116), or the copy the
                    // default source gave (#2171); the package is still in,
                    // so what it requires is checked too
                    if !super::admits(req, &package.version) {
                        problems.push(
                            problem(
                                &entry.name,
                                format!(
                                    "`{} = \"{req}\"` asks for a version the engine doesn't \
                                     have: `{}` is {} ({})",
                                    entry.name,
                                    entry.name,
                                    package.version,
                                    shown(&package.file)
                                ),
                            )
                            .hint(format!(
                                "write `{} = \"{}\"` (the version on disk) or `{} = \"*\"`; \
                                 or run `flint build`, which fetches one the line admits from \
                                 the engine repository's release tags (ADR 0145 section 5)",
                                entry.name,
                                super::caret(&package.version),
                                entry.name
                            )),
                        );
                    }
                    on.insert(package.name.clone());
                }
                (Wanted::Off, Tier::Standard) if !package.features.is_empty() => {
                    on.remove(&package.name);
                }
                (Wanted::Off, Tier::Standard) => problems.push(problem(
                    &entry.name,
                    format!(
                        "`{}` can't be left out yet: it has no build switch until Phase 3",
                        entry.name
                    ),
                )),
                (Wanted::Off, Tier::Kernel) => problems.push(problem(
                    &entry.name,
                    format!("`{}` is the kernel: every game has it", entry.name),
                )),
                (Wanted::Off, tier) => problems.push(
                    problem(
                        &entry.name,
                        format!(
                            "`{}` is a {tier} package: it is out unless listed, so `false` \
                             says nothing",
                            entry.name
                        ),
                    )
                    .hint(format!("remove the line `{} = false`", entry.name)),
                ),
            }
        }
        // What the listed packages need comes with them, unless it was
        // left out by name
        let mut queue: Vec<String> = on.iter().cloned().collect();
        while let Some(name) = queue.pop() {
            let Some(package) = packages.get(&name) else {
                continue;
            };
            for needed in package.requires.keys() {
                if list.is_off(needed) {
                    problems.push(
                        problem(
                            needed,
                            format!(
                                "`{name}` requires `{needed}`, which `{needed} = false` leaves out"
                            ),
                        )
                        .hint(format!(
                            "remove `{needed} = false`, or leave `{name}` out as well"
                        )),
                    );
                } else if on.insert(needed.clone()) {
                    queue.push(needed.clone());
                }
            }
        }
        if !problems.is_empty() {
            return Err(problems);
        }
        let left_out = packages
            .packages
            .iter()
            .filter(|p| !on.contains(&p.name))
            .cloned()
            .collect();
        let off = list
            .entries
            .iter()
            .filter(|e| e.wanted == Wanted::Off)
            .map(|e| e.name.clone())
            .collect();
        Ok(InUse {
            manifest: list.file.clone(),
            on,
            left_out,
            off,
        })
    }

    /// Whether the list lets `package` in: every package but those it
    /// leaves out.
    ///
    /// One its manifests don't know is let in too, whatever its tier
    /// (#1678). A run asks about the packages its launcher registered, and a
    /// player newer than the project's engine has some the project's
    /// manifests predate: what they run was the kernel's in that engine, or
    /// is new, and the list could neither name it nor refuse it (a name no
    /// manifest has is an error).
    pub fn is_on(&self, package: &str) -> bool {
        self.on.contains(package) || !self.left_out.iter().any(|p| p.name == package)
    }

    /// The left-out package that provides `item`, if one does.
    pub fn left_out_owner(&self, kind: Kind, item: &str) -> Option<&Package> {
        self.left_out.iter().find(|p| p.provides.lists(kind, item))
    }

    /// The left-out package whose style `name` is (#2018), as
    /// [`Packages::style_owner`](super::Packages::style_owner) reads it.
    pub fn left_out_style(&self, name: &str) -> Option<&Package> {
        super::style_owner_in(&self.left_out, name)
    }

    /// The left-out package whose look `name` is (#2018), as
    /// [`Packages::look_owner`](super::Packages::look_owner) reads it.
    pub fn left_out_look(&self, name: &str) -> Option<&Package> {
        super::look_owner_in(&self.left_out, name)
    }

    /// What to write to bring `package` in: `add `living = "*"` under
    /// [packages] in flint.toml`, or for a package set to `false`, to take
    /// that line out.
    pub fn hint_for(&self, package: &str) -> String {
        // Spelled from the working directory where it lies under it
        let manifest = std::env::current_dir()
            .ok()
            .and_then(|cwd| self.manifest.strip_prefix(cwd).ok().map(shown))
            .unwrap_or_else(|| shown(&self.manifest));
        if self.off.contains(package) {
            format!("remove `{package} = false` from [packages] in {manifest}")
        } else {
            format!("add `{package} = \"*\"` under [packages] in {manifest}")
        }
    }

    /// The error for `item` of `kind`, which `package` provides and the
    /// list leaves out: one wording for every place that says it.
    pub fn unlisted(&self, kind: Kind, item: &str, package: &str) -> Diagnostic {
        Diagnostic::error(
            codes::UNLISTED_PACKAGE,
            format!(
                "{} `{item}` is the `{package}` package's, and [packages] doesn't list it",
                article_noun(kind)
            ),
        )
        .hint(self.hint_for(package))
    }

    /// Turn each `unknown-component`, `unknown-table` and
    /// `unknown-archetype` whose name a left-out package provides into the
    /// `unlisted-package` error that names the package and the line to add,
    /// keeping its file, entity, component and place. One error a file and
    /// item: the first entity's, counting the others and naming them in
    /// [`Diagnostic::others`].
    pub fn name_unlisted(&self, found: &mut Vec<Diagnostic>) {
        for d in found.iter_mut() {
            let (kind, item) = match d.code {
                codes::UNKNOWN_COMPONENT => (Kind::Component, d.component.clone()),
                codes::UNKNOWN_TABLE => (Kind::SceneTable, d.table.clone()),
                codes::UNKNOWN_ARCHETYPE => (Kind::Archetype, quoted(&d.message)),
                _ => continue,
            };
            let Some(item) = item else {
                continue;
            };
            let Some(package) = self.left_out_owner(kind, &item) else {
                continue;
            };
            let named = self.unlisted(kind, &item, &package.name);
            d.severity = named.severity;
            d.code = named.code;
            d.message = named.message;
            d.hint = named.hint;
        }
        // The same item in many entities is one line to add: say it once
        let key = |d: &Diagnostic| {
            (d.code == codes::UNLISTED_PACKAGE).then(|| {
                (
                    d.file.clone(),
                    d.component.clone(),
                    d.table.clone(),
                    d.message.clone(),
                )
            })
        };
        let mut kept: Vec<Diagnostic> = Vec::with_capacity(found.len());
        let mut others: Vec<usize> = Vec::new();
        for d in found.drain(..) {
            let k = key(&d);
            match k
                .as_ref()
                .and_then(|k| kept.iter().position(|e| key(e).as_ref() == Some(k)))
            {
                Some(at) => {
                    others[at] += 1;
                    // Named, so a reader that files by entity (`flint
                    // describe --files`) flags each one (#2228)
                    if let Some(entity) = d.entity {
                        kept[at].others.push(entity);
                    }
                }
                None => {
                    kept.push(d);
                    others.push(0);
                }
            }
        }
        for (d, n) in kept.iter_mut().zip(others) {
            if n > 0 {
                let entities = if n == 1 { "entity" } else { "entities" };
                d.message.push_str(&format!(" ({n} other {entities} too)"));
            }
        }
        *found = kept;
    }
}

/// A package the running binary was built without, by what a scene names
/// of it: its `[provides]` components and scene tables (#1601).
///
/// A player that lacks a package doesn't read its schemas (#1529), so a
/// scene's `living_prop` would be an `unknown-component` with the hint for
/// a name nobody has heard of. The player says what it is instead, once,
/// at the scene's entry: the package's line, with `flint build` as its
/// hint. So it hands these to the registry it loads with
/// (`SchemaRegistry::set_built_without`) and the load's summary leaves
/// their names to that line ([`names`](Self::names)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltWithout {
    /// Its `[package] name`.
    pub package: String,
    /// `[provides] components`.
    pub components: Vec<String>,
    /// `[provides] scene_tables`.
    pub scene_tables: Vec<String>,
    /// `[provides] archetypes` (#1618: first-person's `player`, terrain's `terrain`).
    pub archetypes: Vec<String>,
}

impl BuiltWithout {
    /// Whether `d` is an `unknown-component`, `unknown-table` or
    /// `unknown-archetype` for a name this package provides: the binary's
    /// line for the package says it.
    pub fn names(&self, d: &Diagnostic) -> bool {
        let has = |names: &[String], item: &Option<String>| {
            item.as_ref().is_some_and(|i| names.contains(i))
        };
        match d.code {
            codes::UNKNOWN_COMPONENT => has(&self.components, &d.component),
            codes::UNKNOWN_TABLE => has(&self.scene_tables, &d.table),
            codes::UNKNOWN_ARCHETYPE => has(&self.archetypes, &quoted(&d.message)),
            _ => false,
        }
    }
}

/// `the component`, `the scene table`, `the script module`.
fn article_noun(kind: Kind) -> String {
    format!("the {}", kind.noun())
}

/// The first `` `name` `` a message quotes: how `unknown-archetype` names
/// its archetype.
fn quoted(message: &str) -> Option<String> {
    let start = message.find('`')? + 1;
    let len = message[start..].find('`')?;
    Some(message[start..start + len].to_string())
}

#[cfg(test)]
#[path = "in_use_tests.rs"]
mod tests;
