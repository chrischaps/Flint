//! The engine from a tag (ADR 0145 section 11, #2176): `[engine] tag` in
//! `flint.toml` names an `engine-v<api>` release of the engine repository,
//! which `flint build` checks out once a machine into the user cache and
//! every game on that tag shares, in place of an `engine/` subtree.
//!
//! ```toml
//! [engine]
//! tag = "engine-v0.3.0"
//! git = "https://github.com/chrischaps/Flint"   # optional: section 5's default source
//! ```
//!
//! flint-core only reads: the table, and the record `flint build` writes
//! once the checkout is there (`.flint/engine.toml`, [`Checkout`]), which
//! names the folder on this machine. Every reader that would look in
//! `engine/` looks there instead ([`crate::project::Project::engine_dir`]):
//! `engine/schemas` in `[project] schemas` names the checkout's `schemas/`.
//! With no record, or one written for another tag or repository, a reader
//! says to run `flint build`, as it does for an unbuilt package.

use std::path::{Path, PathBuf};

/// The record of the checkout, in the game's `.flint/`.
pub const CHECKOUT_FILE: &str = ".flint/engine.toml";

/// The prefix of every engine release tag: `engine-v<api>`.
pub const TAG_PREFIX: &str = "engine-v";

/// The keys `[engine]` may hold.
pub const ENGINE_KEYS: [&str; 2] = ["tag", "git"];

/// `[engine]` as `flint.toml` writes it, and where this machine keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedEngine {
    /// `engine-v<api>`.
    pub tag: String,
    /// The repository, when the table names one; else section 5's default
    /// source ([`TaggedEngine::url`]).
    pub git: Option<String>,
    /// The checkout's folder, from the record, when the record is for this
    /// tag and repository and its folder is an engine checkout.
    pub checkout: Option<PathBuf>,
}

impl TaggedEngine {
    /// The repository the tag is read from: `git`, else
    /// `FLINT_PACKAGE_SOURCE`, else `[sources] default`, else the engine
    /// repository (the default source a bare `[packages]` requirement
    /// reads, section 5).
    pub fn url(&self, package_source: Option<&str>) -> String {
        self.git
            .clone()
            .unwrap_or_else(|| default_url(package_source))
    }

    /// The `api` the tag states: `0.3.0` for `engine-v0.3.0`.
    pub fn api(&self) -> Option<semver::Version> {
        api_of(&self.tag)
    }
}

/// Section 5's default source: `FLINT_PACKAGE_SOURCE`, else `[sources]
/// default` (`package_source`), else the engine repository.
pub fn default_url(package_source: Option<&str>) -> String {
    crate::env::PACKAGE_SOURCE
        .path()
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| package_source.map(str::to_string))
        .unwrap_or_else(|| super::source::DEFAULT_SOURCE.to_string())
}

/// The version an `engine-v<api>` tag names.
pub fn api_of(tag: &str) -> Option<semver::Version> {
    tag.strip_prefix(TAG_PREFIX)
        .and_then(|v| semver::Version::parse(v).ok())
}

/// `[engine]` read and checked: `Err` is the key and the message.
pub fn read_engine(value: &toml::Value) -> Result<(String, Option<String>), (String, String)> {
    let Some(table) = value.as_table() else {
        return Err((
            "engine".into(),
            format!("must be a table, found {}", super::a(value.type_str())),
        ));
    };
    if let Some(key) = table.keys().find(|k| !ENGINE_KEYS.contains(&k.as_str())) {
        let hint = match key.as_str() {
            "rev" | "branch" | "path" => {
                " (an engine from a folder is `flint build --engine-path`; from a commit, a subtree)"
            }
            _ => "",
        };
        return Err((
            format!("engine.{key}"),
            format!("unknown key: `[engine]` holds `tag` and, if wanted, `git`{hint}"),
        ));
    }
    let tag = match table.get("tag") {
        Some(toml::Value::String(t)) => t.clone(),
        Some(other) => {
            return Err((
                "engine.tag".into(),
                format!("is a tag name, not {}", super::a(other.type_str())),
            ))
        }
        None => {
            return Err((
                "engine.tag".into(),
                "is missing: `[engine]` names an engine release, `tag = \"engine-v0.3.0\"`".into(),
            ))
        }
    };
    if api_of(&tag).is_none() {
        return Err((
            "engine.tag".into(),
            format!(
                "`{tag}` is no engine release tag: write `{TAG_PREFIX}<api>`, such as \
                 `{TAG_PREFIX}0.3.0` (`flint package info engine` lists them)"
            ),
        ));
    }
    let git = match table.get("git") {
        None => None,
        Some(toml::Value::String(url)) => {
            super::source::check_url(url).map_err(|m| ("engine.git".to_string(), m))?;
            Some(url.clone())
        }
        Some(other) => {
            return Err((
                "engine.git".into(),
                format!("is a URL, not {}", super::a(other.type_str())),
            ))
        }
    };
    Ok((tag, git))
}

/// `.flint/engine.toml`: where `flint build` checked the tagged engine out
/// on this machine. Per machine, never committed (`.flint/` is ignored);
/// `flint.lock`'s `[engine]` is what the game commits.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkout {
    pub tag: String,
    /// The repository it was read from.
    pub source: String,
    /// The commit checked out.
    pub commit: String,
    /// The checkout's folder, absolute.
    pub dir: PathBuf,
}

impl Checkout {
    /// The file's text.
    pub fn to_text(&self) -> String {
        format!(
            "# Written by `flint build` (ADR 0145 section 11, #2176): where this machine keeps\n\
             # the engine flint.toml's [engine] names. Not committed.\n\n{}",
            toml::to_string(self).unwrap_or_default()
        )
    }

    /// The record in a game whose root is `root`, through the vfs: `None`
    /// when there is none or it doesn't read.
    pub fn read_in(root: &Path) -> Option<Checkout> {
        let text = crate::vfs::read_to_string(root.join(CHECKOUT_FILE)).ok()?;
        toml::from_str(&text).ok()
    }
}

/// The checkout `root`'s record names for `tag` from `url`, when it is
/// there: the record's tag and source are these, and its folder is an
/// engine checkout.
pub fn checkout_for(root: &Path, tag: &str, url: &str) -> Option<PathBuf> {
    Checkout::read_in(root)
        .filter(|c| c.tag == tag && c.source == url)
        .map(|c| c.dir)
        .filter(|d| crate::project::is_engine_checkout(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<(String, Option<String>), (String, String)> {
        let t: toml::Table = toml::from_str(text).unwrap();
        read_engine(&t["engine"])
    }

    #[test]
    fn a_tag_names_an_engine_release() {
        assert_eq!(
            read("[engine]\ntag = \"engine-v0.3.0\"\n"),
            Ok(("engine-v0.3.0".into(), None))
        );
        let (tag, git) =
            read("[engine]\ntag = \"engine-v0.3.0\"\ngit = \"file:///c/remote\"\n").unwrap();
        assert_eq!(tag, "engine-v0.3.0");
        assert_eq!(git.as_deref(), Some("file:///c/remote"));
        assert_eq!(api_of(&tag), Some(semver::Version::new(0, 3, 0)));
    }

    #[test]
    fn what_is_no_engine_release_is_refused_naming_the_key() {
        let (key, why) = read("[engine]\ntag = \"sprite-v0.3.0\"\n").unwrap_err();
        assert_eq!(key, "engine.tag");
        assert!(why.contains("engine-v<api>"), "{why}");
        let (key, _) = read("[engine]\ngit = \"file:///c/remote\"\n").unwrap_err();
        assert_eq!(key, "engine.tag");
        let (key, why) = read("[engine]\ntag = \"engine-v0.3.0\"\nrev = \"abc\"\n").unwrap_err();
        assert_eq!(key, "engine.rev");
        assert!(why.contains("subtree"), "{why}");
        let (key, _) = read("[engine]\ntag = \"engine-v0.3.0\"\ngit = \"-x\"\n").unwrap_err();
        assert_eq!(key, "engine.git");
        let (key, _) = read("engine = \"engine-v0.3.0\"\n").unwrap_err();
        assert_eq!(key, "engine");
    }

    #[test]
    fn the_record_reads_back_as_written() {
        let c = Checkout {
            tag: "engine-v0.3.0".into(),
            source: "file:///c/remote".into(),
            commit: "a".repeat(40),
            dir: PathBuf::from("/cache/flint/engines/file/c/remote/engine-v0.3.0"),
        };
        let text = c.to_text();
        assert!(text.starts_with("# Written by `flint build`"), "{text}");
        assert_eq!(toml::from_str::<Checkout>(&text).unwrap(), c);
    }
}
