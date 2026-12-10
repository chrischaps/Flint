//! `flint.lock` (ADR 0145 section 10, #2172): what each package in a
//! game's build resolved to, beside `flint.toml`, committed with the game.
//!
//! ```toml
//! # Written by `flint build` (ADR 0145). Commit it: ...
//!
//! [engine]
//! api = "0.2.0"
//! source = "subtree"   # or a tagged engine's URL, with tag = "engine-v0.3.0" (#2176)
//! commit = "1a2b3c4d5e6f..."
//!
//! [packages.audio]
//! version = "0.1.0"
//! source = "engine"
//!
//! [packages.toy]
//! version = "0.2.0"
//! source = "https://github.com/chrischaps/flint-toy"
//! tag = "toy-v0.2.0"
//! commit = "9f8e7d6c5b4a..."
//! files = "sha256:..."
//! ```
//!
//! - **A carried package** (the engine's, or one written out again because
//!   what it depends on was replaced) is its version and `source =
//!   "engine"`; a game's own is `source = "game"`. An engine pull rewrites
//!   only the lines whose versions moved.
//! - **A git package** is its URL, the tag, the commit and a hash of its
//!   folder's files ([`files_hash`]); **a path package** is `source =
//!   "path"`, the folder as `flint.toml` writes it, and the hash.
//! - **The text** ([`Lock::to_text`]) is sorted, one table a package, LF on
//!   every platform: two machines that resolved the same write the same
//!   bytes, and a merge conflict is one package's lines.
//!
//! flint-core only reads and compares it ([`Lock::changes`]); `flint build`
//! writes it and `flint check` warns when it and the build disagree
//! (`codes::STALE_LOCK`).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

/// The lock's file name, beside `flint.toml`.
pub const LOCK_FILE: &str = "flint.lock";

/// `source` of a package the engine carries.
pub const ENGINE: &str = "engine";
/// `source` of a game's own package (`packages/` at its root).
pub const GAME: &str = "game";
/// `source` of a folder named by `path`.
pub const PATH: &str = "path";
/// `[engine] source` of an engine carried as the game's `engine/` subtree.
pub const SUBTREE: &str = "subtree";

/// The whole file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    pub engine: LockedEngine,
    /// Every package in the build but the kernel, by name.
    #[serde(default)]
    pub packages: BTreeMap<String, Locked>,
}

/// `[engine]`: the kernel's API version, how the engine is carried, and the
/// engine commit when git knows it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedEngine {
    pub api: String,
    /// [`SUBTREE`], `path` for an engine found another way (a sibling
    /// checkout, `--engine-path`), whose folder is per machine, or the
    /// repository's URL for an engine from a tag (`[engine] tag`, #2176).
    pub source: String,
    /// The `engine-v<api>` tag of an engine from a tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// The engine repository's commit: the one the subtree was last pulled
    /// at (its squash commit's `git-subtree-split`), or the one the tag
    /// named when the engine was checked out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// `[packages.<name>]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Locked {
    pub version: String,
    /// [`ENGINE`], [`GAME`], [`PATH`], or the git repository's URL.
    pub source: String,
    /// A path package's folder, as `flint.toml` writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The release tag a git package was read at (none for a `rev` pin).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// The commit a git package was read at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// `sha256:<hex>` of the package's folder as fetched ([`files_hash`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<String>,
}

impl Locked {
    /// A carried or game package: its version alone.
    pub fn carried(version: &str, source: &str) -> Locked {
        Locked {
            version: version.into(),
            source: source.into(),
            ..Locked::default()
        }
    }

    /// Whether it came from a source the engine doesn't carry.
    pub fn is_sourced(&self) -> bool {
        self.source != ENGINE && self.source != GAME
    }

    /// `0.2.0 (toy-v0.2.0, 9f8e7d6c5b4a, from <url>)`, as a message names it.
    pub fn said(&self) -> String {
        let mut parts = Vec::new();
        if let Some(t) = &self.tag {
            parts.push(t.clone());
        }
        if let Some(c) = &self.commit {
            parts.push(c.chars().take(12).collect());
        }
        parts.push(match (self.source.as_str(), &self.path) {
            (PATH, Some(p)) => format!("path {p}"),
            (ENGINE, _) => "carried by the engine".into(),
            (GAME, _) => "the game's own".into(),
            (url, _) => format!("from {url}"),
        });
        format!("{} ({})", self.version, parts.join(", "))
    }
}

impl LockedEngine {
    fn said(&self) -> String {
        let mut parts: Vec<String> = self.tag.iter().cloned().collect();
        parts.push(self.source.clone());
        parts.extend(self.commit.iter().cloned());
        format!("api {} ({})", self.api, parts.join(", "))
    }

    /// Whether the engine came from a tag (`[engine] tag`, #2176).
    pub fn is_tagged(&self) -> bool {
        self.tag.is_some()
    }
}

const HEADER: &str = "# Written by `flint build` (ADR 0145): the version, source and commit each\n\
# package in the build resolved to. Commit it. `flint build` builds what it\n\
# names while flint.toml still admits it; `flint build --locked` refuses any change.\n";

impl Lock {
    /// Read the lock's text. `Err` is why, in words.
    pub fn parse(text: &str) -> Result<Lock, String> {
        if text.lines().any(|l| l.starts_with("<<<<<<<")) {
            return Err("it holds a merge conflict's markers".into());
        }
        toml::from_str(text).map_err(|e| e.message().to_string())
    }

    /// The lock beside `flint.toml` in `root`, read through the vfs: `None`
    /// when there is none.
    pub fn read_in(root: &Path) -> Option<Result<Lock, String>> {
        let text = crate::vfs::read_to_string(root.join(LOCK_FILE)).ok()?;
        Some(Lock::parse(&text))
    }

    /// The file's text: the header, `[engine]`, then a table each package,
    /// by name, with LF line ends.
    pub fn to_text(&self) -> String {
        let mut out = String::from(HEADER);
        out.push_str("\n[engine]\n");
        line(&mut out, "api", &self.engine.api);
        line(&mut out, "source", &self.engine.source);
        if let Some(t) = &self.engine.tag {
            line(&mut out, "tag", t);
        }
        if let Some(c) = &self.engine.commit {
            line(&mut out, "commit", c);
        }
        for (name, p) in &self.packages {
            out.push_str(&format!("\n[packages.{}]\n", key(name)));
            line(&mut out, "version", &p.version);
            line(&mut out, "source", &p.source);
            for (k, v) in [
                ("path", &p.path),
                ("tag", &p.tag),
                ("commit", &p.commit),
                ("files", &p.files),
            ] {
                if let Some(v) = v {
                    line(&mut out, k, v);
                }
            }
        }
        out
    }

    /// What differs between this lock (the one on disk) and `now` (what the
    /// build resolves), a line each, naming the package and both values.
    /// Empty when they are the same.
    pub fn changes(&self, now: &Lock) -> Vec<String> {
        let mut out = Vec::new();
        if self.engine != now.engine {
            out.push(format!(
                "the engine: flint.lock names {}, this build's is {}",
                self.engine.said(),
                now.engine.said()
            ));
        }
        let names: std::collections::BTreeSet<&String> =
            self.packages.keys().chain(now.packages.keys()).collect();
        for name in names {
            match (self.packages.get(name), now.packages.get(name)) {
                (Some(was), None) => out.push(format!(
                    "{name}: flint.lock names {}, and it is no longer in the build",
                    was.said()
                )),
                (None, Some(is)) => out.push(format!(
                    "{name}: in the build ({}), and not in flint.lock",
                    is.said()
                )),
                (Some(was), Some(is)) if was != is => out.push(changed(name, was, is)),
                _ => {}
            }
        }
        out
    }
}

/// One package's change, worded by what moved.
fn changed(name: &str, was: &Locked, is: &Locked) -> String {
    let same_release = was.version == is.version
        && was.source == is.source
        && was.path == is.path
        && was.tag == is.tag;
    if same_release && was.commit != is.commit {
        return format!(
            "{name}: {} names another commit: flint.lock's {}, now {}",
            is.tag.as_deref().unwrap_or("its tag"),
            was.commit.as_deref().unwrap_or("(none)"),
            is.commit.as_deref().unwrap_or("(none)")
        );
    }
    if same_release && was.files != is.files {
        return format!(
            "{name}: its files differ at version {}: flint.lock's {}, now {}{}",
            is.version,
            was.files.as_deref().unwrap_or("(none)"),
            is.files.as_deref().unwrap_or("(none)"),
            if is.source == PATH {
                " (a folder edited without a version bump)"
            } else {
                ""
            }
        );
    }
    format!(
        "{name}: flint.lock names {}, this build takes {}",
        was.said(),
        is.said()
    )
}

fn line(out: &mut String, key: &str, value: &str) {
    out.push_str(key);
    out.push_str(" = ");
    out.push_str(&toml::Value::String(value.to_string()).to_string());
    out.push('\n');
}

/// A table key: bare when TOML allows it, quoted when not.
fn key(name: &str) -> String {
    let bare = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if bare {
        name.to_string()
    } else {
        toml::Value::String(name.to_string()).to_string()
    }
}

/// `sha256:<hex>` of a package folder's files, by `/`-separated path. A
/// text file's CRLF line ends are read as LF (a file with a NUL byte in its
/// first 8000 is binary and read as it is, git's rule), so a checkout with
/// `core.autocrlf` on hashes as one without: two machines agree.
pub fn files_hash<'a>(files: impl IntoIterator<Item = (&'a String, &'a Vec<u8>)>) -> String {
    let mut sorted: Vec<(&String, &Vec<u8>)> = files.into_iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let mut h = Sha256::new();
    for (path, bytes) in sorted {
        let text = !bytes.iter().take(8000).any(|&b| b == 0);
        let normal: std::borrow::Cow<[u8]> = if text && bytes.windows(2).any(|w| w == b"\r\n") {
            let mut v = Vec::with_capacity(bytes.len());
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                    continue;
                }
                v.push(bytes[i]);
                i += 1;
            }
            v.into()
        } else {
            bytes.as_slice().into()
        };
        h.update(path.as_bytes());
        h.update([0]);
        h.update((normal.len() as u64).to_le_bytes());
        h.update(&normal);
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Lock {
        let mut packages = BTreeMap::new();
        packages.insert("zed".into(), Locked::carried("0.1.0", ENGINE));
        packages.insert(
            "toy".into(),
            Locked {
                version: "0.2.0".into(),
                source: "file:///c/remote".into(),
                tag: Some("toy-v0.2.0".into()),
                commit: Some("a".repeat(40)),
                files: Some(format!("sha256:{}", "b".repeat(64))),
                ..Locked::default()
            },
        );
        packages.insert(
            "local".into(),
            Locked {
                version: "0.3.0".into(),
                source: PATH.into(),
                path: Some("../local".into()),
                files: Some(format!("sha256:{}", "c".repeat(64))),
                ..Locked::default()
            },
        );
        Lock {
            engine: LockedEngine {
                api: "0.2.0".into(),
                source: SUBTREE.into(),
                commit: Some("d".repeat(40)),
                ..LockedEngine::default()
            },
            packages,
        }
    }

    #[test]
    fn the_text_is_sorted_lf_and_reads_back() {
        let lock = sample();
        let text = lock.to_text();
        assert!(!text.contains('\r'));
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s}: {text}"));
        assert!(at("[engine]") < at("[packages.local]"));
        assert!(at("[packages.local]") < at("[packages.toy]"));
        assert!(at("[packages.toy]") < at("[packages.zed]"));
        assert_eq!(Lock::parse(&text).unwrap(), lock);
        // The same lock, built in another order, is the same bytes
        let mut again = Lock {
            engine: lock.engine.clone(),
            ..Lock::default()
        };
        for (k, v) in lock.packages.iter().rev() {
            again.packages.insert(k.clone(), v.clone());
        }
        assert_eq!(again.to_text(), text);
    }

    #[test]
    fn each_change_names_the_package_and_both_values() {
        let was = sample();
        let mut now = sample();
        assert!(was.changes(&now).is_empty());
        now.packages.get_mut("toy").unwrap().commit = Some("e".repeat(40));
        now.packages.get_mut("local").unwrap().files = Some("sha256:ffff".into());
        now.packages.remove("zed");
        now.packages
            .insert("new".into(), Locked::carried("1.0.0", ENGINE));
        now.engine.api = "0.3.0".into();
        let lines = was.changes(&now);
        let all = lines.join("\n");
        assert_eq!(lines.len(), 5, "{all}");
        assert!(
            all.contains(&"a".repeat(40)) && all.contains(&"e".repeat(40)),
            "{all}"
        );
        assert!(
            all.contains("toy: toy-v0.2.0 names another commit"),
            "{all}"
        );
        assert!(
            all.contains(&"c".repeat(64)) && all.contains("sha256:ffff"),
            "{all}"
        );
        assert!(all.contains("without a version bump"), "{all}");
        assert!(all.contains("zed: flint.lock names 0.1.0"), "{all}");
        assert!(all.contains("new: in the build"), "{all}");
        assert!(
            all.contains("api 0.2.0") && all.contains("api 0.3.0"),
            "{all}"
        );
    }

    #[test]
    fn a_conflict_or_an_unknown_key_does_not_read() {
        let text = sample().to_text();
        let conflicted = text.replace(
            "[packages.zed]",
            "<<<<<<< ours\n[packages.zed]\n=======\n>>>>>>> theirs\n[packages.zz]",
        );
        assert!(Lock::parse(&conflicted)
            .unwrap_err()
            .contains("merge conflict"));
        let extra = text.replace("[engine]\n", "[engine]\nwhat = \"x\"\n");
        assert!(Lock::parse(&extra).is_err());
    }

    #[test]
    fn the_files_hash_reads_crlf_as_lf_in_text_only() {
        let one = |path: &str, bytes: &[u8]| {
            let m: BTreeMap<String, Vec<u8>> = [(path.to_string(), bytes.to_vec())].into();
            files_hash(&m)
        };
        assert_eq!(one("a.rs", b"x\r\ny\r\n"), one("a.rs", b"x\ny\n"));
        assert_ne!(one("a.bin", b"\0\r\n"), one("a.bin", b"\0\n"));
        assert_ne!(one("a.rs", b"x\n"), one("b.rs", b"x\n"));
        assert!(one("a", b"").starts_with("sha256:"));
        assert_eq!(one("a", b"").len(), "sha256:".len() + 64);
    }
}
