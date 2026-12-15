//! Where a package comes from (ADR 0145 sections 4 and 5, #2171): a
//! `[packages]` line's table form, the URLs a `git` source takes, and the
//! record of what `flint build` fetched and wrote out.
//!
//! ```toml
//! [packages]
//! sprite = "^0.2"                                              # the default source
//! vehicle = { version = "^0.3", git = "https://github.com/chrischaps/Flint" }
//! rhythm = { version = "^0.1", git = "https://github.com/chrischaps/flint-rhythm", tag = "rhythm-v0.1.2" }
//! toy = { version = "*", path = "../toy" }
//!
//! [sources]
//! default = "https://github.com/chrischaps/Flint"             # what a bare requirement reads
//! ```
//!
//! flint-core only reads these: no network and no `git` in a runtime crate.
//! The resolver that fetches is flint-cli's (`commands/package_source`).
//! What it fetched is written out in the game's `.flint/packages/`, one
//! folder a package (`<name>-<version>/`), and listed in
//! `.flint/packages/sources.toml` ([`Fetched`]), which every reader of a
//! game's packages reads through the vfs ([`fetched_in`]).

use std::path::{Path, PathBuf};

/// The engine repository: what a bare requirement the carried engine can't
/// meet resolves against, unless `[sources] default` or
/// `FLINT_PACKAGE_SOURCE` says another (section 5).
pub const DEFAULT_SOURCE: &str = "https://github.com/chrischaps/Flint";

/// The folder under a game's root where fetched packages are written out.
pub const FETCHED_DIR: &str = ".flint/packages";

/// The record of what is in [`FETCHED_DIR`].
pub const FETCHED_FILE: &str = "sources.toml";

/// The keys a `[packages]` table value may hold.
pub const SOURCE_KEYS: [&str; 6] = ["version", "git", "tag", "rev", "path", "registry"];

/// A `[packages]` line in its table form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The version requirement, as written (`"*"` when a `path` line leaves
    /// it out; a `git` line pinned by `tag` or `rev` may leave it out too,
    /// and is then `"*"`).
    pub version: String,
    pub from: From,
}

/// Where a [`Source`] reads the package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum From {
    /// A git repository's `<name>-v<version>` tags, or one of them.
    Git { url: String, pin: Option<Pin> },
    /// A folder holding a `package.toml`, as written: relative to
    /// `flint.toml`'s folder unless absolute.
    Path(PathBuf),
}

/// A `git` source pinned to one tag or commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pin {
    Tag(String),
    Rev(String),
}

impl Source {
    /// Read a `[packages]` line's table. `Err` is the message, without the
    /// key (the caller names `packages.<name>`).
    pub fn read(table: &toml::Table) -> Result<Source, String> {
        if let Some(key) = table.keys().find(|k| !SOURCE_KEYS.contains(&k.as_str())) {
            return Err(format!(
                "`{key}` is no key of a package's source: they are `version`, and `git` \
                 (with `tag` or `rev`) or `path`"
            ));
        }
        if table.contains_key("registry") {
            return Err(
                "no registry: name a git repository (`git = \"https://...\"`) or a \
                        folder (`path = \"../x\"`)"
                    .into(),
            );
        }
        let text = |key: &str| -> Result<Option<String>, String> {
            match table.get(key) {
                None => Ok(None),
                Some(toml::Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.clone())),
                Some(toml::Value::String(_)) => Err(format!("`{key}` is empty")),
                Some(other) => Err(format!(
                    "`{key}` is text, not {}",
                    super::a(other.type_str())
                )),
            }
        };
        let version = text("version")?;
        if let Some(req) = &version {
            semver::VersionReq::parse(req).map_err(|e| {
                format!(
                    "`version = \"{req}\"` is no version requirement ({e}); write `\"*\"` for any"
                )
            })?;
        }
        let (git, path, tag, rev) = (text("git")?, text("path")?, text("tag")?, text("rev")?);
        let from = match (git, path) {
            (Some(_), Some(_)) => {
                return Err("a source is `git` or `path`, not both".into());
            }
            (None, None) => {
                return Err(
                    "a table names where the package comes from: `git = \"<url>\"` \
                            or `path = \"<folder>\"` (a bare requirement, `\"^0.2\"`, reads \
                            the default source)"
                        .into(),
                );
            }
            (Some(url), None) => {
                check_url(&url)?;
                let pin = match (tag, rev) {
                    (Some(_), Some(_)) => {
                        return Err("pin one: `tag` or `rev`, not both".into());
                    }
                    (Some(t), None) => Some(Pin::Tag(t)),
                    (None, Some(r)) => {
                        if !r.chars().all(|c| c.is_ascii_hexdigit()) || r.len() < 7 {
                            return Err(format!(
                                "`rev = \"{r}\"` is no commit: seven or more hex digits"
                            ));
                        }
                        Some(Pin::Rev(r.to_ascii_lowercase()))
                    }
                    (None, None) => None,
                };
                if pin.is_none() && version.is_none() {
                    // Section 6: an untagged commit is never a release
                    return Err(
                        "a `git` source names a `version` range, or pins a `tag` or `rev`".into(),
                    );
                }
                From::Git { url, pin }
            }
            (None, Some(path)) => {
                if tag.is_some() || rev.is_some() {
                    return Err(
                        "`tag` and `rev` pin a `git` source; a `path` is the folder as it is"
                            .into(),
                    );
                }
                From::Path(PathBuf::from(path))
            }
        };
        Ok(Source {
            version: version.unwrap_or_else(|| "*".into()),
            from,
        })
    }

    /// The source as one line says it: the URL (with `@<tag>` or `@<rev>`),
    /// or `path <folder>`.
    pub fn spelled(&self) -> String {
        match &self.from {
            From::Git { url, pin: None } => url.clone(),
            From::Git {
                url,
                pin: Some(Pin::Tag(t)),
            } => format!("{url}@{t}"),
            From::Git {
                url,
                pin: Some(Pin::Rev(r)),
            } => format!("{url}@{r}"),
            From::Path(p) => format!("path {}", crate::project::shown(p)),
        }
    }
}

/// Whether `url` is one a `git` source takes (section 4): `https://`,
/// `ssh://`, `git@host:path`, or `file://` (a local repository, which the
/// tests' throwaway remotes are; a plain path ignores `--filter`). Never one
/// that starts with `-`, which git would read as an option.
pub fn check_url(url: &str) -> Result<(), String> {
    let bad = |why: &str| {
        Err(format!(
            "`{url}` is no repository URL ({why}): write https://, ssh://, git@host:path or \
             file://"
        ))
    };
    if url.starts_with('-') {
        return bad("it starts with `-`");
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return bad("it holds a space or a control character");
    }
    for scheme in ["https://", "ssh://", "file://"] {
        if let Some(rest) = url.strip_prefix(scheme) {
            return if rest.is_empty() || rest.starts_with('-') {
                bad("nothing after the scheme")
            } else {
                Ok(())
            };
        }
    }
    if let Some(rest) = url.strip_prefix("git@") {
        if let Some((host, path)) = rest.split_once(':') {
            if !host.is_empty() && !host.starts_with('-') && !path.is_empty() {
                return Ok(());
            }
        }
        return bad("`git@` wants `host:path`");
    }
    bad("another scheme")
}

/// The repository `flint.toml`'s `[sources] default` names, read and
/// checked: `Err` is the key and message.
pub fn read_sources(value: &toml::Value) -> Result<Option<String>, (String, String)> {
    let Some(table) = value.as_table() else {
        return Err((
            "sources".into(),
            format!("must be a table, found {}", super::a(value.type_str())),
        ));
    };
    if let Some(key) = table.keys().find(|k| k.as_str() != "default") {
        return Err((
            format!("sources.{key}"),
            "unknown key (the one key is `default`, the repository a bare requirement reads)"
                .into(),
        ));
    }
    match table.get("default") {
        None => Ok(None),
        Some(toml::Value::String(url)) => check_url(url)
            .map(|_| Some(url.clone()))
            .map_err(|m| ("sources.default".into(), m)),
        Some(other) => Err((
            "sources.default".into(),
            format!("is a URL, not {}", super::a(other.type_str())),
        )),
    }
}

/// One package `flint build` fetched (or copied from a `path`) and wrote
/// out for this game's engine: a row of `.flint/packages/sources.toml`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FetchedPackage {
    pub name: String,
    /// Its `[package] version`.
    pub version: String,
    /// Its folder under [`FETCHED_DIR`] (`toy-0.2.0`).
    pub folder: String,
    /// Where it came from: a URL, or `path <folder>`; `engine` for a
    /// carried package written out again because what it depends on was
    /// replaced (section 9); `game` for a game's own package whose crates
    /// were written out for the launcher alone (#2199,
    /// [`FetchedPackage::for_cargo_only`]).
    pub source: String,
    /// The tag it was read at, for a `git` source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// The commit, for a `git` source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The Cargo version its crates were written out at
    /// (`0.2.0+g1a2b3c4d5e6f`).
    pub cargo_version: String,
    /// `sha256:<hex>` of its folder as fetched, before its manifests were
    /// written out ([`super::lock::files_hash`]): what `flint.lock` records
    /// (#2172). None for a carried package written out again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<String>,
    /// The `[packages]` line it was fetched for, as written: a reader holds
    /// the line as it is now to it, and asks for `flint build` when they
    /// differ.
    pub wanted: String,
}

/// `.flint/packages/sources.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Fetched {
    #[serde(default, rename = "package")]
    pub packages: Vec<FetchedPackage>,
}

impl Fetched {
    /// The file's text: a header, then a `[[package]]` table each, by name.
    pub fn to_text(&self) -> String {
        let mut sorted = self.clone();
        sorted.packages.sort_by(|a, b| a.name.cmp(&b.name));
        let body = toml::to_string(&sorted).unwrap_or_default();
        format!(
            "# Written by `flint build` (ADR 0145, #2171): the packages it fetched or copied\n\
             # into this folder, each written out for this game's engine. Not committed.\n\n{body}"
        )
    }

    pub fn get(&self, name: &str) -> Option<&FetchedPackage> {
        self.packages.iter().find(|p| p.name == name)
    }
}

impl FetchedPackage {
    /// A game's own package whose crates `flint build` wrote out because
    /// one depends on a replaced package's crate (#2199): the copy is the
    /// launcher's dependency and nothing else's. Every other reader takes
    /// the package where it lies, in the game's `packages/`, so an edit to
    /// its schemas or manifest is seen without a build.
    pub fn for_cargo_only(&self) -> bool {
        self.source == super::lock::GAME
    }
}

/// The record in a game whose root is `root`, read through the vfs. Empty
/// when there is none (nothing fetched, or `.flint/packages/` deleted) or
/// it doesn't read; a row whose folder holds no manifest is dropped, so a
/// folder deleted by hand reads as not fetched.
pub fn fetched_in(root: &Path) -> Fetched {
    let dir = root.join(FETCHED_DIR);
    let Ok(text) = crate::vfs::read_to_string(dir.join(FETCHED_FILE)) else {
        return Fetched::default();
    };
    let mut fetched: Fetched = toml::from_str(&text).unwrap_or_default();
    fetched
        .packages
        .retain(|p| crate::vfs::is_file(dir.join(&p.folder).join(super::MANIFEST_FILE)));
    fetched
}

/// The manifest file of each fetched package in `root`'s record, by name;
/// a game package written out for cargo alone is left out
/// ([`FetchedPackage::for_cargo_only`]).
pub fn fetched_manifests(root: &Path) -> Vec<(FetchedPackage, PathBuf)> {
    let dir = root.join(FETCHED_DIR);
    fetched_in(root)
        .packages
        .into_iter()
        .filter(|p| !p.for_cargo_only())
        .map(|p| {
            let file = dir.join(&p.folder).join(super::MANIFEST_FILE);
            (p, file)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Source, String> {
        let t: toml::Table = toml::from_str(&format!("x = {text}")).unwrap();
        Source::read(t["x"].as_table().unwrap())
    }

    #[test]
    fn a_line_names_a_git_repository_or_a_folder() {
        let s =
            read(r#"{ version = "^0.3", git = "https://github.com/chrischaps/Flint" }"#).unwrap();
        assert_eq!(s.version, "^0.3");
        assert_eq!(
            s.from,
            From::Git {
                url: "https://github.com/chrischaps/Flint".into(),
                pin: None
            }
        );
        let s =
            read(r#"{ git = "git@github.com:chrischaps/flint-rhythm", tag = "rhythm-v0.1.0" }"#)
                .unwrap();
        assert_eq!(s.version, "*");
        assert!(matches!(
            s.from,
            From::Git {
                pin: Some(Pin::Tag(_)),
                ..
            }
        ));
        let s = read(r#"{ path = "../toy" }"#).unwrap();
        assert_eq!(
            (s.version.as_str(), s.from),
            ("*", From::Path("../toy".into()))
        );
        assert_eq!(
            read(r#"{ version = "*", git = "file:///c/remote", rev = "ABCDEF1" }"#)
                .unwrap()
                .spelled(),
            "file:///c/remote@abcdef1"
        );
    }

    #[test]
    fn each_mistake_says_what_a_line_takes() {
        for (text, says) in [
            (
                r#"{ version = "^0.1", registry = "x" }"#,
                "no registry: name a git repository",
            ),
            (r#"{ version = "^0.1" }"#, "`git = \"<url>\"` or `path"),
            (r#"{ git = "https://x/y", path = "../y" }"#, "not both"),
            (r#"{ git = "https://x/y" }"#, "names a `version` range"),
            (
                r#"{ git = "https://x/y", tag = "a", rev = "abcdef12" }"#,
                "pin one",
            ),
            (r#"{ git = "https://x/y", rev = "main" }"#, "is no commit"),
            (r#"{ path = "../y", tag = "a" }"#, "pin a `git` source"),
            (
                r#"{ version = "^^", path = "../y" }"#,
                "is no version requirement",
            ),
            (
                r#"{ verison = "^0.1", path = "../y" }"#,
                "`verison` is no key",
            ),
            (r#"{ version = 1, path = "../y" }"#, "is text"),
            (
                r#"{ version = "*", git = "-uhttps://x" }"#,
                "starts with `-`",
            ),
            (r#"{ version = "*", git = "http://x/y" }"#, "another scheme"),
            (r#"{ version = "*", git = "git@-x:y" }"#, "`git@` wants"),
            (r#"{ version = "*", git = "file://" }"#, "nothing after"),
            (r#"{ version = "*", git = "https://x/y z" }"#, "a space"),
        ] {
            let e = read(text).unwrap_err();
            assert!(e.contains(says), "{text}: {e}");
        }
    }

    #[test]
    fn the_record_round_trips_and_drops_a_folder_that_is_gone() {
        let dir = std::env::temp_dir().join(format!("flint-fetched-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let fetched_dir = dir.join(FETCHED_DIR);
        std::fs::create_dir_all(fetched_dir.join("toy-0.2.0")).unwrap();
        std::fs::write(fetched_dir.join("toy-0.2.0/package.toml"), "").unwrap();
        let row = |name: &str, folder: &str| FetchedPackage {
            name: name.into(),
            version: "0.2.0".into(),
            folder: folder.into(),
            source: "file:///remote".into(),
            tag: Some(format!("{name}-v0.2.0")),
            commit: Some("1a2b3c".into()),
            cargo_version: "0.2.0+g1a2b3c".into(),
            files: None,
            wanted: "{ version = \"^0.2\", git = \"file:///remote\" }".into(),
        };
        let all = Fetched {
            packages: vec![row("zed", "zed-0.2.0"), row("toy", "toy-0.2.0")],
        };
        std::fs::write(fetched_dir.join(FETCHED_FILE), all.to_text()).unwrap();
        let read = fetched_in(&dir);
        assert_eq!(
            read.packages,
            vec![row("toy", "toy-0.2.0")],
            "zed's folder is gone"
        );
        assert!(all.to_text().find("toy").unwrap() < all.to_text().find("zed").unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
