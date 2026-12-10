//! `flint package add`, `remove` and `update` (#2173, ADR 0145 sections 5,
//! 7, 8, 10 and 11): the commands that edit a game's `[packages]`.
//!
//! ```bash
//! flint package add living            # living = "^0.1.0": a range on what resolved
//! flint package add particles         # deletes `particles = false`, every other byte kept
//! flint package add toy --git <url>   # toy = { version = "^0.2.0", git = "<url>" }
//! flint package remove physics        # physics = false (a feature package's line goes)
//! flint package update                # every git package picked again inside its line
//! flint package update sprite         # the newest sprite this kernel admits
//! flint package update sprite@^0.4    # ... or the newest that range admits
//! ```
//!
//! Each edits `flint.toml` with `toml_edit`, so every comment and line
//! stays as it was, then makes the plan `flint build --dry-run` makes,
//! which writes `.flint/packages/` and `flint.lock`; a plan that fails puts
//! `flint.toml` back. What a package requires comes with it: a standard
//! one set `false` loses that line, and one whose version the new range
//! doesn't admit moves to the newest release that does. What it recommends
//! is printed, never added. Each ends by saying `flint build` is needed;
//! `--build` runs it. A release that needs a newer kernel is refused,
//! naming the engine pull (Flint never runs git on a game's repository).

use super::game::{
    engine_move, needs_older, newest, newest_any, range_on, split_spec, Game, Release, Releases,
};
use super::{project_packages, shown};
use crate::commands::build::{self, sources};
use crate::output::{self, Answer};
use anyhow::{bail, Context, Result};
use flint_core::package::lock::Locked;
use flint_core::package::source::{self, From as SourceFrom, Pin};
use flint_core::package::{self as pkg, admits, Tier, Wanted, MANIFEST_FILE};
use flint_core::project::Project;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(clap::Args)]
pub struct AddArgs {
    /// The package, and a requirement if one is wanted: `living`,
    /// `sprite@^0.4`
    #[arg(value_name = "NAME[@REQ]")]
    pub package: String,

    /// Take it from this git repository's release tags (`<name>-v<version>`)
    #[arg(long, value_name = "URL", conflicts_with = "path")]
    pub git: Option<String>,

    /// With --git: this release tag exactly
    #[arg(long, value_name = "TAG", requires = "git", conflicts_with = "rev")]
    pub tag: Option<String>,

    /// With --git: this commit exactly
    #[arg(long, value_name = "REV", requires = "git")]
    pub rev: Option<String>,

    /// Take it from this folder (its package.toml), as flint.toml's folder
    /// sees it
    #[arg(long, value_name = "DIR")]
    pub path: Option<PathBuf>,

    #[command(flatten)]
    pub then: Then,
}

#[derive(clap::Args)]
pub struct RemoveArgs {
    /// The package: a standard one is set to `false`, a feature package's
    /// line is deleted
    #[arg(value_name = "NAME")]
    pub package: String,

    #[command(flatten)]
    pub then: Then,
}

#[derive(clap::Args)]
pub struct UpdateArgs {
    /// The package, and a new requirement if one is wanted (`sprite@^0.4`,
    /// which rewrites its range). Without it, every package from a git
    /// source is picked again inside the range its line writes
    #[arg(value_name = "NAME[@REQ]")]
    pub package: Option<String>,

    #[command(flatten)]
    pub then: Then,
}

/// What every edit takes after the package.
#[derive(clap::Args)]
pub struct Then {
    /// Fetch nothing: a source the cache's mirror can't meet is an error
    /// naming it
    #[arg(long)]
    pub offline: bool,

    /// Run `flint build` after the edit
    #[arg(long)]
    pub build: bool,
}

// ── flint.toml as a document ─────────────────────────────────────────

/// `flint.toml` read as a `toml_edit` document, so an edit keeps every
/// other byte, and the text it was, to put back.
struct Doc {
    file: PathBuf,
    before: String,
    doc: toml_edit::DocumentMut,
}

impl Doc {
    fn read(file: &Path) -> Result<Doc> {
        let before =
            std::fs::read_to_string(file).with_context(|| format!("reading {}", shown(file)))?;
        let doc = before
            .parse()
            .with_context(|| format!("{} is not TOML", shown(file)))?;
        Ok(Doc {
            file: file.to_path_buf(),
            before,
            doc,
        })
    }

    fn table(&mut self) -> Result<&mut toml_edit::Table> {
        if !self.doc.contains_key("packages") {
            self.doc["packages"] = toml_edit::Item::Table(toml_edit::Table::new());
        }
        let file = shown(&self.file);
        self.doc["packages"]
            .as_table_mut()
            .with_context(|| format!("{file}: `packages` is not a table"))
    }

    /// `name = <value>` as the list writes it now, its comment left off;
    /// for `engine`, `[engine] tag = ".."` when the game has one (#2176).
    fn line(&self, name: &str) -> Option<String> {
        if name == "engine" {
            let tag = self.doc.get("engine")?.get("tag")?.as_str()?;
            return Some(format!("[engine] tag = {tag:?}"));
        }
        let item = self.doc.get("packages")?.as_table()?.get(name)?;
        let mut value = item.as_value()?.clone();
        value.decor_mut().clear();
        Some(format!("{name} = {value}"))
    }

    /// Write `name = value`, in place of a line there (its comment and
    /// spacing kept), else at the table's end.
    fn set(&mut self, name: &str, value: toml_edit::Value) -> Result<()> {
        let table = self.table()?;
        match table.get_mut(name) {
            Some(toml_edit::Item::Value(v)) => {
                let decor = v.decor().clone();
                *v = value;
                *v.decor_mut() = decor;
            }
            Some(other) => *other = toml_edit::Item::Value(value),
            None => {
                table.insert(name, toml_edit::Item::Value(value));
            }
        }
        Ok(())
    }

    /// Set `key` of a source's table (`toy = { version, git }`).
    fn set_in(&mut self, name: &str, key: &str, value: &str) -> Result<()> {
        let file = shown(&self.file);
        let table = self.table()?;
        let line = table
            .get_mut(name)
            .and_then(|i| i.as_table_like_mut())
            .with_context(|| format!("{file}: `{name}` is not a source's table"))?;
        match line.get_mut(key) {
            Some(toml_edit::Item::Value(v)) => {
                let decor = v.decor().clone();
                *v = toml_edit::Value::from(value);
                *v.decor_mut() = decor;
            }
            _ => {
                line.insert(key, toml_edit::value(value));
            }
        }
        Ok(())
    }

    /// `[engine] tag`, its comment and spacing kept (#2176).
    fn set_engine_tag(&mut self, tag: &str) -> Result<()> {
        let file = shown(&self.file);
        let table = self.doc["engine"]
            .as_table_like_mut()
            .with_context(|| format!("{file}: `engine` is not a table"))?;
        match table.get_mut("tag") {
            Some(toml_edit::Item::Value(v)) => {
                let decor = v.decor().clone();
                *v = toml_edit::Value::from(tag);
                *v.decor_mut() = decor;
            }
            _ => {
                table.insert("tag", toml_edit::value(tag));
            }
        }
        Ok(())
    }

    /// Delete `name`'s line. A comment above it stays, above the next line.
    fn delete(&mut self, name: &str) -> Result<bool> {
        let table = self.table()?;
        let keys: Vec<String> = table.iter().map(|(k, _)| k.to_string()).collect();
        let Some(at) = keys.iter().position(|k| k == name) else {
            return Ok(false);
        };
        let above = table
            .key(name)
            .and_then(|k| k.leaf_decor().prefix())
            .and_then(|p| p.as_str())
            .unwrap_or("")
            .to_string();
        table.remove(name);
        if !above.contains('#') {
            return Ok(true);
        }
        if let Some(next) = keys.get(at + 1) {
            if let Some(mut k) = table.key_mut(next) {
                let old = k
                    .leaf_decor()
                    .prefix()
                    .and_then(|p| p.as_str())
                    .unwrap_or("")
                    .to_string();
                k.leaf_decor_mut().set_prefix(format!("{above}{old}"));
            }
        } else {
            let trailing = self.doc.trailing().as_str().unwrap_or("").to_string();
            self.doc.set_trailing(format!("{above}{trailing}"));
        }
        Ok(true)
    }

    /// The document's text, each line it kept ending as it did.
    fn text(&self) -> String {
        keep_endings(&self.before, &self.doc.to_string())
    }

    fn changed(&self) -> bool {
        self.text() != self.before
    }

    fn write(&self) -> Result<bool> {
        if !self.changed() {
            return Ok(false);
        }
        std::fs::write(&self.file, self.text())
            .with_context(|| format!("writing {}", shown(&self.file)))?;
        Ok(true)
    }

    fn restore(&self) -> Result<()> {
        std::fs::write(&self.file, &self.before)
            .with_context(|| format!("putting {} back", shown(&self.file)))
    }
}

/// `after` (toml_edit's text, every line ending `\n`) with each line it
/// shares with `before` ending as it did there, and each new line as the
/// line before it: so an edit of a CRLF `flint.toml` (a Windows checkout,
/// or `flint init`'s templates) changes only the lines it edits. The lines
/// are matched in order, by their longest common run.
fn keep_endings(before: &str, after: &str) -> String {
    if !before.contains('\r') {
        return after.to_string();
    }
    let old: Vec<&str> = before.split_inclusive('\n').collect();
    let key = |l: &str| l.trim_end_matches('\n').trim_end_matches('\r').to_string();
    let old_keys: Vec<String> = old.iter().map(|l| key(l)).collect();
    let new: Vec<&str> = after.split_inclusive('\n').collect();
    let new_keys: Vec<String> = new.iter().map(|l| key(l)).collect();
    // The longest common subsequence's table, from the ends
    let (n, m) = (old.len(), new.len());
    let mut run = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            run[i][j] = if old_keys[i] == new_keys[j] {
                run[i + 1][j + 1] + 1
            } else {
                run[i + 1][j].max(run[i][j + 1])
            };
        }
    }
    let ending = |l: &str| -> &'static str {
        if l.ends_with("\r\n") {
            "\r\n"
        } else if l.ends_with('\n') {
            "\n"
        } else {
            ""
        }
    };
    let mut out = String::with_capacity(after.len() + n);
    let mut last = if before.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let (mut i, mut j) = (0, 0);
    while j < m {
        if i < n && old_keys[i] == new_keys[j] {
            out.push_str(old[i]);
            let e = ending(old[i]);
            if !e.is_empty() {
                last = e;
            }
            // A last line that had no ending and now has lines after it
            if e.is_empty() && j + 1 < m {
                out.push_str(last);
            }
            i += 1;
            j += 1;
        } else if i < n && run[i + 1][j] >= run[i][j + 1] {
            i += 1;
        } else {
            out.push_str(&new_keys[j]);
            if new[j].ends_with('\n') {
                out.push_str(last);
            }
            j += 1;
        }
    }
    out
}

/// A source's table as one inline value: `{ version = "^0.2.0", git = ".." }`.
fn source_value(version: &str, pairs: &[(&str, &str)]) -> toml_edit::Value {
    let mut t = toml_edit::InlineTable::new();
    t.insert("version", version.into());
    for (k, v) in pairs {
        t.insert(*k, (*v).into());
    }
    toml_edit::Value::InlineTable(t)
}

// ── What an edit did ─────────────────────────────────────────────────

/// What one command changed and said, before the plan.
struct Edit {
    command: &'static str,
    package: Option<String>,
    doc: Doc,
    /// A line a change: `brings physics: toy 0.2.0 requires it`.
    said: Vec<String>,
    /// The packages the pick takes again, not kept at the lock's release.
    retake: Vec<String>,
    offline: bool,
    build: bool,
}

impl Edit {
    fn new(
        command: &'static str,
        package: Option<String>,
        game: &Game,
        then: &Then,
    ) -> Result<Edit> {
        Ok(Edit {
            command,
            package,
            doc: Doc::read(&game.file)?,
            said: Vec::new(),
            retake: Vec::new(),
            offline: then.offline,
            build: then.build,
        })
    }
}

/// A release's requirements and recommendations, and its version.
struct Target {
    version: String,
    requires: BTreeMap<String, String>,
}

impl From<&Release> for Target {
    fn from(r: &Release) -> Target {
        Target {
            version: r.version.to_string(),
            requires: r.requires.clone(),
        }
    }
}

impl Target {
    fn of(p: &pkg::Package) -> Target {
        Target {
            version: p.version.clone(),
            requires: p.requires.clone(),
        }
    }
}

// ── add ──────────────────────────────────────────────────────────────

pub(super) fn add(args: AddArgs) -> Result<()> {
    let (name, req) = split_spec(&args.package)?;
    let game = Game::open()?;
    let mut releases = Releases::new(args.then.offline);
    let mut edit = Edit::new("add", Some(name.clone()), &game, &args.then)?;
    let carried = game.packages.get(&name).cloned();
    if carried.as_ref().is_some_and(|p| p.tier == Tier::Kernel) {
        bail!("`{name}` is the kernel: every game has it, and it moves with the engine");
    }
    let off = match game.line(&name).map(|l| &l.wanted) {
        Some(Wanted::Off) => true,
        Some(_) => bail!(
            "{} lists `{}` already: `flint package update {name}` moves it",
            shown(&game.file),
            edit.doc.line(&name).unwrap_or_else(|| name.clone())
        ),
        None => false,
    };
    let was = edit.doc.line(&name);
    let target: Target = if let Some(path) = &args.path {
        let folder = game.project.root.join(path);
        let p = pkg::read(&folder.join(MANIFEST_FILE)).map_err(|problems| {
            let lines: Vec<String> = problems.iter().map(|d| d.one_line()).collect();
            anyhow::anyhow!(
                "{} holds no package that reads:\n  {}",
                shown(&folder),
                lines.join("\n  ")
            )
        })?;
        if p.name != name {
            bail!(
                "{} is the package `{}`, not `{name}`",
                shown(&folder),
                p.name
            );
        }
        if let Some(r) = req.as_deref().filter(|r| !admits(r, &p.version)) {
            bail!(
                "{} is {name} {}, which `{r}` doesn't admit",
                shown(&folder),
                p.version
            );
        }
        let spelled = path.to_string_lossy().replace('\\', "/");
        edit.doc.set(
            &name,
            source_value(&range_on(&p.version), &[("path", &spelled)]),
        )?;
        Target::of(&p)
    } else if let Some(url) = &args.git {
        source::check_url(url).map_err(|why| anyhow::anyhow!("--git {why}"))?;
        let all = releases.named(url, &name)?;
        let picked = match (&args.tag, &args.rev) {
            (Some(tag), _) => Some(
                all.iter()
                    .find(|r| &r.tag == tag)
                    .cloned()
                    .with_context(|| format!("{url} has no release tag `{tag}` of {name}"))?,
            ),
            (None, Some(_)) => None,
            (None, None) => Some(pick_or_refuse(
                &game,
                &mut releases,
                &name,
                url,
                &all,
                req.as_deref().unwrap_or("*"),
            )?),
        };
        match (&picked, &args.tag, &args.rev) {
            (Some(r), Some(tag), _) => edit.doc.set(
                &name,
                source_value(
                    &range_on(&r.version.to_string()),
                    &[("git", url), ("tag", tag)],
                ),
            )?,
            (Some(r), None, _) => edit.doc.set(
                &name,
                source_value(&range_on(&r.version.to_string()), &[("git", url)]),
            )?,
            // A commit: its version is read when the plan reads its manifest
            (None, _, Some(rev)) => edit.doc.set(
                &name,
                source_value(req.as_deref().unwrap_or("*"), &[("git", url), ("rev", rev)]),
            )?,
            (None, _, None) => unreachable!("a tag, a rev or the pick"),
        }
        match &picked {
            Some(r) => r.into(),
            None => Target {
                version: String::new(),
                requires: BTreeMap::new(),
            },
        }
    } else {
        match &carried {
            // The carried package, when it meets what was asked: a `false`
            // line deleted (story 3), else a range on its version
            Some(p) if req.as_deref().is_none_or(|r| admits(r, &p.version)) => {
                if off && req.is_none() {
                    edit.doc.delete(&name)?;
                } else if p.tier == Tier::Standard && !off && req.is_none() {
                    edit.said.push(format!(
                        "{name} is in already: a standard package is, unless `{name} = false`"
                    ));
                } else {
                    edit.doc.set(&name, range_on(&p.version).into())?;
                }
                Target::of(p)
            }
            // Else the newest release the default source has (section 5)
            _ => {
                let url = sources::default_source_of(&game.project)?;
                let all = releases.named(&url, &name)?;
                if all.is_empty() && carried.is_none() {
                    let names = game.packages.packages.iter().map(|p| p.name.as_str());
                    let hint = flint_core::diagnostic::did_you_mean(&name, names)
                        .map(|h| format!(" ({h})"))
                        .unwrap_or_default();
                    bail!(
                        "no package `{name}`: the engine carries none, and {url} has no release \
                         of it{hint}. Name its repository with --git, or its folder with --path"
                    );
                }
                let r = pick_or_refuse(
                    &game,
                    &mut releases,
                    &name,
                    &url,
                    &all,
                    req.as_deref().unwrap_or("*"),
                )?;
                edit.doc
                    .set(&name, range_on(&r.version.to_string()).into())?;
                (&r).into()
            }
        }
    };
    edit.retake.push(name.clone());
    let by = format!("{name} {}", target.version);
    bring(&game, &mut edit, &mut releases, &target.requires, by.trim())?;
    finish(&game, edit, was)
}

/// The newest release of `name` in `url` that meets `req` and this
/// kernel; else refused, naming the engine move a newer one needs.
fn pick_or_refuse(
    game: &Game,
    releases: &mut Releases,
    name: &str,
    url: &str,
    all: &[Release],
    req: &str,
) -> Result<Release> {
    if let Some(r) = newest(all, req, &game.api) {
        return Ok(r.clone());
    }
    if let Some(r) = newest_any(all, req) {
        // A release for an older kernel: never an engine move, a downgrade
        // nobody wants, but the newest release this engine takes (#2246)
        if needs_older(&r.engine, &game.api) {
            let fits = match newest(all, "*", &game.api) {
                Some(n) => format!("the newest release for this engine is {}", n.version),
                None => format!("{url} has no release of {name} for this engine yet"),
            };
            bail!(
                "refused: {name} {} needs engine {} (older than this game's {}); {fits}",
                r.version,
                r.engine,
                game.api
            );
        }
        let engine_source = game.engine_source()?;
        let (tag, words) = engine_move(game, releases, &engine_source, r);
        bail!(
            "refused: {name} {} needs engine {}, and this game's engine is {}{}. {}",
            r.version,
            r.engine,
            game.api,
            if game.subtree {
                " (engine/, a subtree)"
            } else {
                ""
            },
            match (&tag, game.subtree) {
                // No engine release admits it yet: the reason, said alone
                (None, _) => words,
                (Some(_), true) => format!("Pull it: {words}"),
                (Some(_), false) => format!("To take it: {words}"),
            }
        );
    }
    if all.is_empty() {
        bail!("{url} has no release of {name} (no annotated `{name}-v<version>` tag)");
    }
    let each: Vec<String> = all
        .iter()
        .map(|r| format!("{} (engine {})", r.version, r.engine))
        .collect();
    bail!(
        "no release of {name} in {url} meets {req:?}: its releases are {}",
        each.join(", ")
    )
}

/// Bring what `requires` names (section 7): a standard package set
/// `false` loses that line, and one whose version the range doesn't admit
/// moves to the newest release that does, its line rewritten; then what
/// those require, in turn.
fn bring(
    game: &Game,
    edit: &mut Edit,
    releases: &mut Releases,
    requires: &BTreeMap<String, String>,
    by: &str,
) -> Result<()> {
    let on = game.in_build();
    let mut queue: Vec<(String, String, String)> = requires
        .iter()
        .map(|(n, r)| (n.clone(), r.clone(), by.to_string()))
        .collect();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    while let Some((name, range, by)) = queue.pop() {
        if !seen.insert(format!("{name} {range}")) {
            continue;
        }
        let carried = game.packages.get(&name);
        let line = game.line(&name).map(|l| l.wanted.clone());
        if line == Some(Wanted::Off) {
            match carried {
                Some(p) if p.tier == Tier::Standard => {
                    edit.doc.delete(&name)?;
                    edit.said.push(format!(
                        "brings {name}: {by} requires it (`{name} = false` deleted)"
                    ));
                    if admits(&range, &p.version) {
                        queue.extend(
                            p.requires.iter().map(|(n, r)| {
                                (n.clone(), r.clone(), format!("{name} {}", p.version))
                            }),
                        );
                        continue;
                    }
                }
                _ => bail!("{by} requires {name}, which `{name} = false` leaves out"),
            }
        }
        let now = game.version_now(&name);
        if let Some(v) = now.as_deref().filter(|v| admits(&range, v)) {
            if !on.contains(&name) && line != Some(Wanted::Off) {
                edit.said
                    .push(format!("brings {name} {v}: {by} requires it"));
            }
            continue;
        }
        // Its version must move to one the range admits
        if matches!(&line, Some(Wanted::Source(s)) if matches!(s.from, SourceFrom::Path(_))) {
            bail!(
                "{by} requires {name} {range:?}, and {name} is the folder its line names, at {}: \
                 change it there",
                now.unwrap_or_default()
            );
        }
        let url = game
            .source_of(&name)?
            .context("a line with a source names one")?;
        let all = releases.named(&url, &name)?;
        let Some(r) = newest(&all, &range, &game.api).cloned() else {
            bail!(
                "{by} requires {name} {range:?}, and this game has {name} {}: no release in {url} \
                 meets it for engine {}",
                now.unwrap_or_else(|| "nowhere".into()),
                game.api
            );
        };
        let v = r.version.to_string();
        match &line {
            Some(Wanted::Source(_)) => edit.doc.set_in(&name, "version", &range_on(&v))?,
            _ => edit.doc.set(&name, range_on(&v).into())?,
        }
        edit.said.push(format!(
            "moves {name} to {v}: {by} requires {name} {range:?}"
        ));
        edit.retake.push(name.clone());
        queue.extend(
            r.requires
                .iter()
                .map(|(n, rr)| (n.clone(), rr.clone(), format!("{name} {v}"))),
        );
    }
    Ok(())
}

// ── remove ───────────────────────────────────────────────────────────

pub(super) fn remove(args: RemoveArgs) -> Result<()> {
    let (name, req) = split_spec(&args.package)?;
    if req.is_some() {
        bail!(
            "`flint package remove` takes a name alone, not `{}`",
            args.package
        );
    }
    let game = Game::open()?;
    let mut edit = Edit::new("remove", Some(name.clone()), &game, &args.then)?;
    let was = edit.doc.line(&name);
    let Some(p) = game.packages.get(&name) else {
        let names = game.packages.packages.iter().map(|p| p.name.as_str());
        let hint = flint_core::diagnostic::did_you_mean(&name, names)
            .map(|h| format!(" ({h})"))
            .unwrap_or_default();
        bail!("no package `{name}` in this game's engine{hint}");
    };
    if p.tier == Tier::Kernel {
        bail!("`{name}` is the kernel: every game has it");
    }
    // What requires it in the build: a line the game wrote refuses it,
    // naming that package; a standard package the list doesn't name (in
    // only because standard ones are) goes out with it, `= false`, as the
    // 2d template's `first-person = false` goes with physics
    let on = game.in_build();
    let mut out: Vec<String> = vec![name.clone()];
    let mut with: Vec<String> = Vec::new();
    let mut at = 0;
    while at < out.len() {
        let gone = out[at].clone();
        at += 1;
        for dep in game.required_by(&gone, &on) {
            if out.contains(&dep.name) {
                continue;
            }
            let listed = game.line(&dep.name).is_some();
            if listed || dep.tier != Tier::Standard {
                bail!(
                    "refused: {} requires `{gone}` ({}){}, so `{name}` can't be left out. \
                     Remove {} first",
                    dep.name,
                    shown(&dep.file),
                    if listed {
                        format!(", and {} lists it", shown(&game.file))
                    } else {
                        String::new()
                    },
                    dep.name
                );
            }
            out.push(dep.name.clone());
            with.push(format!("{} (it requires {gone})", dep.name));
        }
    }
    let line = game.line(&name).map(|l| l.wanted.clone());
    match (p.tier, line) {
        (Tier::Standard, Some(Wanted::Off)) => {
            edit.said.push(format!("{name} is left out already"));
        }
        // A standard package is in unless set false
        (Tier::Standard, _) => edit.doc.set(&name, false.into())?,
        (_, Some(_)) => {
            edit.doc.delete(&name)?;
        }
        (_, None) => edit.said.push(format!(
            "{name} isn't listed: a {} package is out unless it is",
            p.tier.as_str()
        )),
    }
    for (dep, why) in out.iter().skip(1).zip(&with) {
        edit.doc.set(dep, false.into())?;
        edit.said.push(format!("leaves out {why}: `{dep} = false`"));
    }
    finish(&game, edit, was)
}

// ── update ───────────────────────────────────────────────────────────

pub(super) fn update(args: UpdateArgs) -> Result<()> {
    let game = Game::open()?;
    let mut releases = Releases::new(args.then.offline);
    let Some(spec) = &args.package else {
        let mut edit = Edit::new("update", None, &game, &args.then)?;
        // Every package from a git source, picked again inside its line;
        // each mirror fetched first, so a new tag is seen
        let mut names: BTreeSet<String> = game
            .lock
            .iter()
            .flat_map(|l| l.packages.iter())
            .filter(|(_, l)| Locked::is_sourced(l) && l.tag.is_some())
            .map(|(n, _)| n.clone())
            .collect();
        if let Some(list) = &game.project.packages {
            for e in &list.entries {
                if let Wanted::Source(s) = &e.wanted {
                    if matches!(s.from, SourceFrom::Git { .. }) {
                        names.insert(e.name.clone());
                    }
                }
            }
        }
        for name in &names {
            if let Ok(Some(url)) = game.source_of(name) {
                let _ = releases.of(&url);
            }
        }
        if names.is_empty() {
            edit.said.push(
                "no package comes from a git source, so none is picked again: a bare line the \
                 engine meets stays the engine's (`flint package outdated` says what is newer)"
                    .into(),
            );
        }
        edit.retake = names.into_iter().collect();
        return finish(&game, edit, None);
    };
    let (name, req) = split_spec(spec)?;
    let mut edit = Edit::new("update", Some(name.clone()), &game, &args.then)?;
    let was = edit.doc.line(&name);
    let p = game.packages.get(&name);
    let line = game.line(&name).map(|l| l.wanted.clone());
    if game.project.engine.is_some()
        && (p.is_some_and(|p| p.tier == Tier::Kernel) || name == "engine")
    {
        return update_engine(&game, edit, &mut releases, req, was);
    }
    if p.is_some_and(|p| p.tier == Tier::Kernel) || name == "engine" {
        let url = game.engine_source()?;
        let engines = releases.named(&url, "engine").unwrap_or_default();
        let newest = super::game::newest_stable(&engines);
        bail!(
            "the kernel moves with the engine, not on its own{}",
            match newest {
                Some(e) if game.subtree => format!(
                    ": pull {}: git subtree pull --prefix engine {url} {} --squash",
                    e.version, e.tag
                ),
                Some(e) => format!(": the newest is {} ({})", e.version, e.tag),
                None => String::new(),
            }
        );
    }
    match &line {
        Some(Wanted::Off) => {
            bail!("`{name} = false` leaves it out: `flint package add {name}` brings it back")
        }
        Some(Wanted::Source(s)) if matches!(s.from, SourceFrom::Path(_)) => bail!(
            "{name} is the folder its line names: change its version there, then `flint build`"
        ),
        _ => {}
    }
    if p.is_none() && line.is_none() {
        bail!("no package `{name}` in this game: `flint package add {name}` lists it");
    }
    if let Some(Pin::Rev(rev)) = game.pin_of(&name) {
        bail!("{name} is pinned to commit {rev}: edit its `rev` in flint.toml to move it");
    }
    let url = game.source_of(&name)?.context("a line with a source")?;
    let all = releases.named(&url, &name)?;
    let written = line
        .as_ref()
        .and_then(|w| w.requirement().map(str::to_string));
    let want = req.clone().or(written).unwrap_or_else(|| "*".into());
    let t = pick_or_refuse(&game, &mut releases, &name, &url, &all, &want)?;
    let now = game.version_now(&name);
    let at_newest = now
        .as_deref()
        .and_then(|v| semver::Version::parse(v).ok())
        .is_some_and(|v| v >= t.version);
    if at_newest && req.is_none() {
        edit.said.push(format!(
            "{name} {} is the newest release its line admits for engine {}",
            now.unwrap_or_default(),
            game.api
        ));
    } else {
        let v = t.version.to_string();
        match &line {
            Some(Wanted::Source(_)) => {
                if let Some(Pin::Tag(_)) = game.pin_of(&name) {
                    edit.doc.set_in(&name, "tag", &t.tag)?;
                    edit.doc.set_in(&name, "version", &range_on(&v))?;
                } else if req.is_some() {
                    edit.doc.set_in(&name, "version", &range_on(&v))?;
                }
            }
            // A bare line the carried package would still meet is
            // rewritten, or the engine's would win (section 5)
            _ => edit.doc.set(&name, range_on(&v).into())?,
        }
        edit.retake.push(name.clone());
        let by = format!("{name} {v}");
        bring(&game, &mut edit, &mut releases, &t.requires, &by)?;
    }
    // A newer one that needs another kernel, said apart
    if let Some(n) = super::game::newest_stable(&all).filter(|n| {
        n.version > t.version && !admits(&n.engine, &game.api) && !needs_older(&n.engine, &game.api)
    }) {
        let engine_source = game.engine_source()?;
        let (_, words) = engine_move(&game, &mut releases, &engine_source, n);
        edit.said.push(format!(
            "{} is newer and needs engine {} (this game's is {}): {words}",
            n.version, n.engine, game.api
        ));
    }
    finish(&game, edit, was)
}

/// `flint package update engine[@req]` on a game whose `[engine] tag` names
/// a release (#2176, ADR 0145 section 11): the newest `engine-v*` tag in its
/// repository that `req` admits (without one, the caret on the tag now, so
/// a plain update never crosses a breaking kernel), written into `[engine]
/// tag`, the engine checked out again and the lock rewritten by the plan.
/// Each release's notes from the old tag to the new are said: what the
/// game's scenes and scripts may need, which stays by hand.
fn update_engine(
    game: &Game,
    mut edit: Edit,
    releases: &mut Releases,
    req: Option<String>,
    was: Option<String>,
) -> Result<()> {
    let tagged = game.project.engine.as_ref().context("an [engine] tag")?;
    let url = tagged.url(game.project.package_source.as_deref());
    let now = tagged
        .api()
        .with_context(|| format!("[engine] tag = {:?} is no engine release", tagged.tag))?;
    let want = req.clone().unwrap_or_else(|| range_on(&now.to_string()));
    let all = releases.named(&url, "engine")?;
    let Some(t) = newest_any(&all, &want) else {
        let newest = super::game::newest_stable(&all)
            .map(|r| format!(" (the newest is {}, {})", r.version, r.tag))
            .unwrap_or_else(|| " (it has no `engine-v*` release tag)".into());
        bail!("no engine release in {url} meets {want:?}{newest}");
    };
    if t.tag == tagged.tag {
        edit.said.push(format!(
            "engine {} ({}) is the newest release {want:?} admits",
            t.version, t.tag
        ));
        if let Some(n) = super::game::newest_stable(&all).filter(|n| n.version > t.version) {
            edit.said.push(format!(
                "{} is newer, past {want:?}: `flint package update engine@^{}` takes it, and \
                 its notes say what the game's scenes and scripts need",
                n.version,
                caret_of(&n.version)
            ));
        }
    } else {
        edit.doc.set_engine_tag(&t.tag)?;
        edit.said.push(format!(
            "the engine moves from {} to {} ({})",
            now, t.version, t.tag
        ));
        // The notes between, oldest first: what migrating the game takes
        let (lo, hi) = if t.version > now {
            (&now, &t.version)
        } else {
            (&t.version, &now)
        };
        let mut between: Vec<&Release> = all
            .iter()
            .filter(|r| &r.version > lo && &r.version <= hi && r.version.pre.is_empty())
            .collect();
        between.sort_by(|a, b| a.version.cmp(&b.version));
        for r in between {
            let notes = r.notes.trim();
            edit.said.push(if notes.is_empty() {
                format!("{}: no notes", r.tag)
            } else {
                format!("{}: {}", r.tag, notes.replace('\n', "\n    "))
            });
        }
        edit.said.push(
            "migrating the game's scenes and scripts across those notes is by hand \
             (`flint package info engine` lists every release)"
                .into(),
        );
    }
    // The tag's commit is taken again, not the lock's
    edit.retake.push("engine".into());
    finish(game, edit, was)
}

/// `0.3` for 0.3.x, `1` for 1.x: the caret a range is written with.
fn caret_of(v: &semver::Version) -> String {
    if v.major > 0 {
        v.major.to_string()
    } else {
        format!("0.{}", v.minor)
    }
}

// ── The plan, the lock and the answer ────────────────────────────────

/// Write the edit, make the plan (`.flint/packages/` and `flint.lock`
/// written), and answer; a plan that fails puts `flint.toml` back.
fn finish(game: &Game, edit: Edit, was: Option<String>) -> Result<()> {
    let written = edit.doc.write()?;
    let project = Project::current()?;
    let settled = match build::settle_packages(&project, edit.offline, &edit.retake) {
        Ok(s) => s,
        Err(e) => {
            if written {
                edit.doc.restore()?;
                // What the failed plan wrote under .flint/packages goes back
                // with the list
                if let Ok(p) = Project::current() {
                    let _ = build::settle_packages(&p, true, &[]);
                }
                return Err(e.context(format!("{} was put back as it was", shown(&game.file))));
            }
            return Err(e);
        }
    };
    let name = edit.package.clone();
    let line = name.as_deref().and_then(|n| edit.doc.line(n));
    let resolved = name
        .as_deref()
        .and_then(|n| settled.included.iter().find(|(i, _, _)| i == n).cloned());
    let on: BTreeSet<&str> = settled
        .included
        .iter()
        .map(|(n, _, _)| n.as_str())
        .collect();

    // What the package recommends that the build leaves out (section 8)
    let mut recommends = Vec::new();
    if let (Some(n), Some(_)) = (&name, &resolved) {
        let packages = project_packages(&project)?;
        if let Some(p) = packages.get(n) {
            for (r, why) in &p.recommends {
                if !on.contains(r.as_str()) {
                    recommends.push(json!({
                        "name": r,
                        "why": why,
                        "command": format!("flint package add {r}"),
                    }));
                }
            }
        }
    }

    let mut text = String::new();
    let file = shown(&game.file);
    match (&name, written) {
        (Some(n), true) => text.push_str(&match (&was, &line) {
            (Some(w), Some(l)) if w == l => format!("{file}: written ({n}'s line as it was)\n"),
            (Some(w), Some(l)) => format!("{file}: `{w}` is now `{l}`\n"),
            (None, Some(l)) => format!("{file}: `{l}` added\n"),
            (Some(w), None) => format!("{file}: `{w}` deleted\n"),
            (None, None) => format!("{file}: {n}'s line written\n"),
        }),
        (None, true) => text.push_str(&format!("{file}: written\n")),
        (_, false) => text.push_str(&format!("{file}: unchanged\n")),
    }
    for s in &edit.said {
        text.push_str(&format!("  {s}\n"));
    }
    for l in &settled.lines {
        text.push_str(&format!("  {l}\n"));
    }
    if let Some(lock) = &settled.lock {
        let lockfile = shown(&lock.file);
        if lock.changes.is_empty() {
            text.push_str(&format!("{lockfile}: unchanged\n"));
        } else {
            text.push_str(&format!("{lockfile}:\n"));
            for c in &lock.changes {
                text.push_str(&format!("  {c}\n"));
            }
        }
    }
    let tagged = game
        .project
        .engine
        .is_some()
        .then(|| flint_core::package::Lock::read_in(&project.root))
        .flatten()
        .and_then(Result::ok)
        .map(|l| l.engine)
        .filter(|e| e.tag.is_some());
    match (&name, &resolved) {
        (Some(n), Some(_)) if n == "engine" && tagged.is_some() => {
            let e = tagged.as_ref().expect("checked");
            text.push_str(&format!(
                "the engine is {} (api {}), checked out from {}\n",
                e.tag.as_deref().unwrap_or_default(),
                e.api,
                e.source
            ));
        }
        (Some(n), Some((_, v, from))) => text.push_str(&format!(
            "{n} {v} is in the build{}\n",
            from.as_deref()
                .map(|f| format!(", from {f}"))
                .unwrap_or_else(|| ", carried by the engine".into())
        )),
        (Some(n), None) => text.push_str(&format!("{n} is out of the build\n")),
        (None, _) => {}
    }
    if !recommends.is_empty() {
        let n = name.as_deref().unwrap_or_default();
        text.push_str(&format!("{n} recommends, and this game doesn't list:\n"));
        let width = recommends
            .iter()
            .filter_map(|r| r["name"].as_str())
            .map(str::len)
            .max()
            .unwrap_or(0);
        for r in &recommends {
            text.push_str(&format!(
                "  {:width$}  {}: {}\n",
                r["name"].as_str().unwrap_or_default(),
                r["why"].as_str().unwrap_or_default(),
                r["command"].as_str().unwrap_or_default()
            ));
        }
    }
    let changed = written || settled.lock.as_ref().is_some_and(|l| l.written);
    let mut doc = json!({
        "command": edit.command,
        "package": name,
        "file": file,
        "was": was,
        "line": line,
        "written": written,
        "said": edit.said,
        "version": resolved.as_ref().map(|r| r.1.clone()),
        "source": resolved.as_ref().and_then(|r| r.2.clone()),
        "source_lines": settled.lines,
        "lock": settled.lock.as_ref().map(|l| json!({
            "file": shown(&l.file),
            "written": l.written,
            "changes": l.changes,
        })),
        "recommends": recommends,
        "build": Value::Null,
        "next": changed.then_some("flint build"),
    });
    let mut failed = false;
    if edit.build {
        let (built, build_failed) = build::run_answer(build::plain_args(false, edit.offline))?;
        text.push_str(&built.text);
        doc["build"] = built.json;
        doc["next"] = Value::Null;
        failed = build_failed;
    } else if changed {
        text.push_str(
            "Run `flint build` to build it (or pass --build): the flint and player you run \
             now are built from the old list\n",
        );
    }
    output::emit(&Answer::new(text, doc).failed_if(failed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Doc {
        Doc {
            file: PathBuf::from("flint.toml"),
            before: text.to_string(),
            doc: text.parse().unwrap(),
        }
    }

    /// A CRLF file keeps its endings: only the edited lines differ.
    #[test]
    fn an_edit_of_a_crlf_file_changes_only_its_line() {
        let before = "[project]\r\nid = \"g\"\r\n\r\n[packages]\r\n# comment\r\nphysics = false  # why\r\nsprite = \"*\"\r\n";
        let mut d = doc(before);
        d.set("sprite", "^0.1.0".into()).unwrap();
        d.set("living", "^0.1.0".into()).unwrap();
        assert_eq!(
            d.text(),
            "[project]\r\nid = \"g\"\r\n\r\n[packages]\r\n# comment\r\nphysics = false  # why\r\nsprite = \"^0.1.0\"\r\nliving = \"^0.1.0\"\r\n"
        );
        // An LF file stays LF
        let mut d = doc("[packages]\nsprite = \"*\"\n");
        d.set("sprite", false.into()).unwrap();
        assert_eq!(d.text(), "[packages]\nsprite = false\n");
    }

    /// Deleting a line keeps the comment above it, above the next line or
    /// at the end of the file; a value set over a line keeps its comment.
    #[test]
    fn a_deleted_line_keeps_the_comment_above_it() {
        let mut d = doc("[packages]\n# the 2d set\nphysics = false\nrig = false\n");
        assert!(d.delete("physics").unwrap());
        assert_eq!(d.text(), "[packages]\n# the 2d set\nrig = false\n");
        let mut d = doc("[packages]\nrig = false\n# last\nphysics = false\n");
        d.delete("physics").unwrap();
        assert_eq!(d.text(), "[packages]\nrig = false\n# last\n");
        assert!(!d.delete("nothing").unwrap());
        let mut d = doc("[packages]\nphysics = \"*\"   # bodies\n");
        d.set("physics", false.into()).unwrap();
        assert_eq!(d.text(), "[packages]\nphysics = false   # bodies\n");
    }
}
