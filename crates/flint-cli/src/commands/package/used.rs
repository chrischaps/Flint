//! `flint package used [dir] [--write]` (#1334, ADR 0136 decision 9): the
//! packages a project's scenes, prefabs and scripts reach, read from the
//! files, and with `--write` the `[packages]` table that lists them.
//!
//! What counts as a use, each mapped to its owner by the manifests:
//!
//! - an entity's component and archetype, in a scene, a chunk or a prefab;
//! - a field it writes that a package other than the component's gives
//!   its meaning (`[provides] fields`: a fetched rhythm's
//!   `music_session.chart`, #1581), a family of keys named once by its
//!   entry (a terrain's `grass.*` is grass's `terrain.grass.*`, #1896); and
//!   one no manifest here claims whose schema marks it a package's the
//!   engine doesn't carry (`package = "rhythm"`, #2223), which is named with
//!   where it lives (the kernel's `[outside]`) and written as its source line;
//! - a scene's top-level table (`[living]`, `[wooze]`);
//! - a script's call of a function in a package's script module (the
//!   script checker's walk, so a comment or a string is no call);
//! - a style or look a script names by a string literal to the kernel's
//!   style functions (#2018): `set_entity_style(e, "ascii")` is ascii's
//!   (the package whose `[provides] fields` gives `post_process.styles.ascii`),
//!   `set_look("graphite")` pencil's (the package keeping
//!   `styles/graphite.look.toml`), unless the game keeps a look of that name;
//! - a game's own look file's `[post_process.styles.<style>]` table, as a
//!   scene's;
//! - a model or texture named by a spec (a string that names one of the
//!   project's spec files, or a path one of them is spelled by): the
//!   package whose `[provides] specs` names the file (`*.procgen.toml`,
//!   #1595).
//! - a part of a glTF model only a package draws, read off the `.glb` or
//!   `.gltf` itself: one with skins is the package's whose `[provides]
//!   model_parts` lists `skin` (the rig's, #1811).
//!
//! Then what those packages require comes along, said as `required by`. The
//! kernel is every game's and is never listed.
//!
//! A standard package is in unless a game writes `name = false`, so a list
//! of what was found still gives the game every standard package. One that
//! the scan could have seen used and didn't is named with the line that
//! leaves it out (#1536): `procgen = false   # nothing scanned uses it`.
//! It is printed, never written: writing it changes what `flint build`
//! gives a game whose table is empty today. `debug-hud` is never named:
//! its use is the F3/F4 panels, which no file says.

use super::{project_packages, Packages};
use crate::output::{self, Answer};
use anyhow::{Context, Result};
use flint_core::package::{spec_ending, Kind, Outside, Package, PackageList, Tier, Wanted};
use flint_core::project::{shown, Project};
use flint_script::check::NameKind;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(clap::Args)]
pub struct UsedArgs {
    /// The project to scan; the one the working directory is in by default
    #[arg(value_name = "DIR")]
    pub dir: Option<PathBuf>,

    /// Write what is found to `[packages]` in the project's flint.toml:
    /// each package found as `name = "*"` (a version already written is
    /// kept), one the engine doesn't carry as the line that brings it from
    /// its repository, every other line kept as it is
    #[arg(long)]
    pub write: bool,
}

/// One place a package is used.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Use {
    /// The file, from the project root.
    pub(crate) file: String,
    /// `component`, `archetype`, `scene table`, `script module`, `spec`.
    pub(crate) kind: &'static str,
    pub(crate) item: String,
}

/// What the scan found for one package.
#[derive(Debug, Default)]
pub(crate) struct Found {
    pub(crate) uses: BTreeSet<Use>,
    /// The found packages that require it.
    pub(crate) required_by: BTreeSet<String>,
}

pub fn run(args: UsedArgs) -> Result<()> {
    let project = match &args.dir {
        Some(dir) => Project::at(dir)?,
        None => Project::current()?,
    };
    let root = project.root.clone();
    let packages = project_packages(&project)?;
    let files = crate::commands::bundle::project_files(&root)?;
    let found = scan(&root, &files, &packages);
    let written = if args.write {
        Some(write(&project, &found, &packages)?)
    } else {
        None
    };
    output::emit(&answer(&project, &packages, &found, written.as_ref()))
}

/// Every package the files reach, by name, the kernel left out. The
/// goldens' placement check reads it for the files one case reaches
/// (`golden_lists`, #1745).
pub(crate) fn scan(root: &Path, files: &[String], packages: &Packages) -> BTreeMap<String, Found> {
    let mut found: BTreeMap<String, Found> = BTreeMap::new();
    let add = |kind: Kind, item: &str, file: &str, found: &mut BTreeMap<String, Found>| {
        let Some(p) = packages.owner(kind, item) else {
            return;
        };
        if p.tier == Tier::Kernel {
            return;
        }
        found.entry(p.name.clone()).or_default().uses.insert(Use {
            file: file.to_string(),
            kind: kind.noun(),
            item: item.to_string(),
        });
    };

    // The package a spec file's assets are made by: the one whose
    // `[provides] specs` names the file (#1595)
    let spec_owner = |file: &str| packages.spec_owner(file).filter(|p| p.tier != Tier::Kernel);
    // The project's spec files, by the name each states, else its stem,
    // each with its package
    let specs: BTreeMap<String, String> = files
        .iter()
        .filter_map(|f| {
            let owner = spec_owner(f)?;
            let ending = owner
                .provides
                .specs
                .iter()
                .filter_map(|s| spec_ending(s))
                .find(|e| f.ends_with(e))?;
            let text = std::fs::read_to_string(root.join(f)).ok()?;
            let stated = text
                .parse::<toml::Table>()
                .ok()
                .and_then(|t| t.get("meta")?.get("name")?.as_str().map(str::to_string));
            let name = Path::new(f).file_name()?.to_string_lossy().to_string();
            let stem = name.strip_suffix(ending)?.to_string();
            Some((stated.unwrap_or(stem), owner.name.clone()))
        })
        .collect();

    let mut outside = OutsideFields::new(packages);
    for file in files {
        let is_scene = file.ends_with(".scene.toml") || file.ends_with(".chunk.toml");
        let is_look = file.ends_with(LOOK_ENDING);
        if !(is_scene || is_look || file.ends_with(".prefab.toml")) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(root.join(file)) else {
            continue;
        };
        let Ok(doc) = text.parse::<toml::Table>() else {
            continue;
        };
        // A game's own look is a `[post_process]` block as a scene's is
        // (#2018): its `[post_process.styles.pencil]` is pencil's
        if is_look {
            for p in &packages.packages {
                for entry in p.provides.of(Kind::Field) {
                    if flint_core::package::table_writes_field(entry, &doc) {
                        add(Kind::Field, entry, file, &mut found);
                    }
                }
            }
            continue;
        }
        if is_scene {
            for key in doc.keys() {
                if !matches!(key.as_str(), "scene" | "prefabs" | "entities") {
                    add(Kind::SceneTable, key, file, &mut found);
                }
            }
            // A field of a scene table another package gives its meaning:
            // a style package's `[post_process.styles.<style>]` (#1915)
            for p in &packages.packages {
                for entry in p.provides.of(Kind::Field) {
                    if flint_core::package::table_writes_field(entry, &doc) {
                        add(Kind::Field, entry, file, &mut found);
                    }
                }
            }
        }
        // Each entity, and each prefab instance's override of one
        // (`[prefabs.<instance>.overrides.<entity>.<component>]`, #1980: the
        // stylize props bench gives its props their styles there), which
        // writes components as an entity does
        let entities = doc
            .get("entities")
            .and_then(|e| e.as_table())
            .into_iter()
            .flat_map(|e| e.values());
        let overrides = doc
            .get("prefabs")
            .and_then(|p| p.as_table())
            .into_iter()
            .flat_map(|p| p.values())
            .filter_map(|instance| instance.get("overrides")?.as_table())
            .flat_map(|o| o.values());
        let tables: Vec<&toml::Table> = entities
            .chain(overrides)
            .filter_map(|e| e.as_table())
            .collect();
        {
            for entity in tables {
                for (key, value) in entity {
                    match (key.as_str(), value) {
                        ("archetype", toml::Value::String(a)) => {
                            add(Kind::Archetype, a, file, &mut found)
                        }
                        (_, toml::Value::Table(fields)) => {
                            add(Kind::Component, key, file, &mut found);
                            // A field another package gives its meaning:
                            // `music_session.chart` is rhythm's (#1581),
                            // and a terrain's `grass.*` keys the grass's
                            // (#1896), a family named once by its entry
                            for field in fields.keys() {
                                let item = format!("{key}.{field}");
                                let entry = packages
                                    .packages
                                    .iter()
                                    .find_map(|p| p.provides.entry_for(Kind::Field, &item));
                                let owned =
                                    entry.is_some() || packages.owner(Kind::Field, &item).is_some();
                                add(Kind::Field, entry.unwrap_or(&item), file, &mut found);
                                // One no manifest here claims, whose schema
                                // marks it a package's the engine doesn't
                                // carry (#2223): `music_session.chart` is
                                // rhythm's, which the kernel's `[outside]`
                                // says where to find
                                if !owned {
                                    if let Some(name) = outside.package_of(key, field) {
                                        found.entry(name).or_default().uses.insert(Use {
                                            file: file.to_string(),
                                            kind: Kind::Field.noun(),
                                            item,
                                        });
                                    }
                                }
                            }
                            // A style the kernel's style mask names by its
                            // name (`style_mask { style = "pencil" }`, #1980):
                            // the package whose `[provides] fields` gives
                            // the style's table, `post_process.styles.<name>`
                            if key == "style_mask" {
                                if let Some(style) = fields.get("style").and_then(|s| s.as_str()) {
                                    let table = format!("post_process.styles.{style}");
                                    if let Some(p) = packages
                                        .owner(Kind::Field, &table)
                                        .filter(|p| p.tier != Tier::Kernel)
                                    {
                                        found.entry(p.name.clone()).or_default().uses.insert(Use {
                                            file: file.to_string(),
                                            kind: Kind::Field.noun(),
                                            item: format!("style_mask.style = \"{style}\""),
                                        });
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        // A string naming a spec: a path of one, or a name one states
        let mut named = BTreeMap::new();
        strings(&toml::Value::Table(doc), &mut |s| {
            let owner = spec_owner(s)
                .map(|p| p.name.clone())
                .or_else(|| specs.get(s).cloned());
            if let Some(owner) = owner {
                named.insert(s.to_string(), owner);
            }
        });
        for (spec, owner) in named {
            found.entry(owner).or_default().uses.insert(Use {
                file: file.clone(),
                kind: Kind::Spec.noun(),
                item: spec,
            });
        }
    }

    // Style files (#1929): a scene loads every one its search lists, named
    // or not, so a style file is a use of the package whose `[provides]
    // specs` reads it (the user styles' `*.shader.toml`) by being there
    for file in files {
        if !flint_render::stylize::source::is_style_file(Path::new(file)) {
            continue;
        }
        if let Some(owner) = spec_owner(file) {
            found
                .entry(owner.name.clone())
                .or_default()
                .uses
                .insert(Use {
                    file: file.clone(),
                    kind: Kind::Spec.noun(),
                    item: file.clone(),
                });
        }
    }

    // Models: the parts of each a package draws (`skin`, #1811)
    for file in files {
        for part in model_parts(&root.join(file)) {
            add(Kind::ModelPart, part, file, &mut found);
        }
    }

    // Scripts: the modules their calls reach
    let scripts: Vec<flint_script::check::ScriptFile> = files
        .iter()
        .filter(|f| f.ends_with(".rhai"))
        .map(|f| flint_script::check::ScriptFile::found(root.join(f)))
        .collect();
    if !scripts.is_empty() {
        let api = crate::check::scripts::engine_api().clone();
        let checked = flint_script::check::Checker::new(api).check(scripts);
        for (file, modules) in checked.modules {
            let file = from_root(root, &file);
            for module in modules {
                add(Kind::ScriptModule, &module, &file, &mut found);
            }
        }
        // A style or look a script asks for by name (#2018): the kernel's
        // `set_entity_style(e, "ascii")` draws with the ascii package, and
        // `set_look("graphite")` lays pencil's look, unless the game keeps a
        // look of that name itself (its tables are read above)
        let own_looks: BTreeSet<&str> = files
            .iter()
            .filter_map(|f| {
                Path::new(f)
                    .file_name()?
                    .to_str()?
                    .strip_suffix(LOOK_ENDING)
            })
            .collect();
        for (file, names) in checked.names {
            let file = from_root(root, &file);
            for named in names {
                let (owner, kind) = match named.kind {
                    NameKind::Style => (packages.style_owner(&named.name), "style"),
                    NameKind::Look if own_looks.contains(named.name.as_str()) => continue,
                    NameKind::Look => (packages.look_owner(&named.name), "look"),
                };
                let Some(p) = owner.filter(|p| p.tier != Tier::Kernel) else {
                    continue;
                };
                found.entry(p.name.clone()).or_default().uses.insert(Use {
                    file: file.clone(),
                    kind,
                    item: format!("{}(\"{}\")", named.function, named.name),
                });
            }
        }
    }

    // What the found packages need comes with them
    let mut queue: Vec<String> = found.keys().cloned().collect();
    while let Some(name) = queue.pop() {
        let Some(p) = packages.get(&name) else {
            continue;
        };
        for needed in p.requires.keys() {
            if packages.get(needed).is_some_and(|n| n.tier == Tier::Kernel) {
                continue;
            }
            let entry = found.entry(needed.clone()).or_default();
            let fresh = entry.uses.is_empty() && entry.required_by.is_empty();
            entry.required_by.insert(name.clone());
            if fresh {
                queue.push(needed.clone());
            }
        }
    }
    found
}

/// The fields whose schema names a package the engine doesn't carry
/// (`package = "rhythm"` on music's `music_session.chart`, #2223), read as
/// `flint check`'s `flint_scene::outside_fields` reads them: a package the
/// kernel's `[outside]` names and these manifests don't hold. Each package's
/// `schemas/` is loaded the first time one of its components is asked
/// about, and only when the kernel names an outside package at all.
struct OutsideFields<'a> {
    packages: &'a Packages,
    /// The outside packages not here (fetched, or the game's own, they are
    /// read from their own manifests).
    names: BTreeSet<&'a str>,
    /// Each package's schemas, by package name.
    loaded: BTreeMap<String, flint_schema::SchemaRegistry>,
}

impl<'a> OutsideFields<'a> {
    fn new(packages: &'a Packages) -> Self {
        let names = packages
            .packages
            .iter()
            .filter(|p| p.tier == Tier::Kernel)
            .flat_map(|k| k.outside.keys())
            .map(String::as_str)
            .filter(|name| packages.outside(name).is_some())
            .collect();
        Self {
            packages,
            names,
            loaded: BTreeMap::new(),
        }
    }

    /// The outside package whose meaning `component.field` has, when the
    /// schema of the package owning `component` marks the field so.
    fn package_of(&mut self, component: &str, field: &str) -> Option<String> {
        if self.names.is_empty() {
            return None;
        }
        let owner = self
            .packages
            .owner(Kind::Component, component)
            .filter(|p| p.tier != Tier::Kernel)?;
        let schemas = self.loaded.entry(owner.name.clone()).or_insert_with(|| {
            let mut registry = flint_schema::SchemaRegistry::new();
            let dir = owner.dir().join("schemas");
            if flint_core::vfs::is_dir(&dir) {
                // A folder that won't load names nothing: `flint check`
                // is where its mistake is said
                let _ = registry.load_directory(&dir);
            }
            registry
        });
        let package = schemas
            .get_component(component)?
            .get_field(field)?
            .package
            .as_deref()?;
        self.names.contains(package).then(|| package.to_string())
    }
}

/// The parts of [`flint_core::package::MODEL_PARTS`] the glTF model at
/// `path` has, read from its JSON (a `.glb`'s first chunk, or the whole
/// `.gltf`): `skin` when it has skins. Nothing for any other file, or one
/// that isn't a model.
///
/// Read through the vfs, so `flint check` asks it of a bundle's model as of
/// one on the disk (#1885: a skinned model in a game that leaves the rig
/// out is `unlisted-package`).
pub(crate) fn model_parts(path: &Path) -> Vec<&'static str> {
    let name = path.to_string_lossy().to_ascii_lowercase();
    let json: Option<Value> = if name.ends_with(".glb") {
        flint_core::vfs::read(path).ok().and_then(|bytes| {
            // The header (magic, version, length), then the JSON chunk's
            // length and type
            let word = |at: usize| -> Option<u32> {
                Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
            };
            (bytes.get(..4)? == b"glTF" && word(16)? == 0x4E4F_534A).then_some(())?;
            let len = word(12)? as usize;
            serde_json::from_slice(bytes.get(20..20 + len)?).ok()
        })
    } else if name.ends_with(".gltf") {
        flint_core::vfs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
    } else {
        None
    };
    let Some(json) = json else {
        return Vec::new();
    };
    let skinned = json
        .get("skins")
        .and_then(Value::as_array)
        .is_some_and(|s| !s.is_empty());
    flint_core::package::MODEL_PARTS
        .iter()
        .copied()
        .filter(|part| *part == "skin" && skinned)
        .collect()
}

/// A look file's ending (`styles/<name>.look.toml`).
const LOOK_ENDING: &str = ".look.toml";

/// The comment a line that leaves a package out ends with.
const NOTHING_USES_IT: &str = "# nothing scanned uses it";

/// Whether the scan can see `p` used: it provides a component, archetype,
/// scene table, script module, spec file (procgen's, used by the specs
/// a file names) or a field of another's component. A package of crates and commands alone (`debug-hud`,
/// the F3/F4 panels) is used where no file says so.
fn seen_by_scan(p: &Package) -> bool {
    [
        Kind::Component,
        Kind::Archetype,
        Kind::SceneTable,
        Kind::ScriptModule,
        Kind::Spec,
        Kind::Field,
        Kind::ModelPart,
    ]
    .into_iter()
    .any(|k| !p.provides.of(k).is_empty())
}

/// The standard packages nothing scanned uses that the scan could have
/// seen used, in package order: each can be left out with `name = false`.
/// Passed over: one with no build switch (it can't be dropped yet), one
/// `[packages]` already names (set to `false`, or listed with a version,
/// which `unused` reports), and one a listed package requires, since
/// `false` there is a `bad-manifest`.
fn left_out_lines(
    packages: &Packages,
    found: &BTreeMap<String, Found>,
    listed: Option<&PackageList>,
) -> Vec<String> {
    // What the packages listed with a version bring, as the resolver does
    let mut brought: BTreeSet<String> = BTreeSet::new();
    let mut queue: Vec<String> = listed
        .map(|l| {
            l.entries
                .iter()
                .filter(|e| matches!(e.wanted, Wanted::Version(_)))
                .map(|e| e.name.clone())
                .collect()
        })
        .unwrap_or_default();
    while let Some(name) = queue.pop() {
        if let Some(p) = packages.get(&name) {
            for needed in p.requires.keys() {
                if brought.insert(needed.clone()) {
                    queue.push(needed.clone());
                }
            }
        }
    }
    packages
        .packages
        .iter()
        .filter(|p| p.tier == Tier::Standard && !p.features.is_empty() && seen_by_scan(p))
        .filter(|p| !found.contains_key(&p.name) && !brought.contains(&p.name))
        .filter(|p| listed.and_then(|l| l.get(&p.name)).is_none())
        .map(|p| p.name.clone())
        .collect()
}

/// `procgen = false   # nothing scanned uses it`
fn left_out_line(name: &str) -> String {
    format!("{name} = false   {NOTHING_USES_IT}")
}

/// Every string in `value`, at any depth.
fn strings(value: &toml::Value, f: &mut impl FnMut(&str)) {
    match value {
        toml::Value::String(s) => f(s),
        toml::Value::Array(items) => items.iter().for_each(|v| strings(v, f)),
        toml::Value::Table(t) => t.values().for_each(|v| strings(v, f)),
        _ => {}
    }
}

/// `path` from the working directory where it lies under it, with `/`.
fn here(path: &Path) -> String {
    std::env::current_dir()
        .ok()
        .and_then(|cwd| path.strip_prefix(cwd).ok().map(shown))
        .unwrap_or_else(|| shown(path))
}

/// `path` from `root`, with `/`.
fn from_root(root: &Path, path: &Path) -> String {
    shown(path.strip_prefix(root).unwrap_or(path))
}

/// The found packages the engine doesn't carry, by name, each with where it
/// lives (the kernel's `[outside]`, #2223): after the carried ones wherever
/// they are listed.
fn outside_found<'a>(
    packages: &'a Packages,
    found: &'a BTreeMap<String, Found>,
) -> impl Iterator<Item = (&'a str, &'a Outside)> + 'a {
    found
        .keys()
        .filter_map(|name| Some((name.as_str(), packages.outside(name)?)))
}

/// The `[packages]` lines for what was found, in package order: `"*"` for
/// a package the engine carries, and the source line for one it doesn't
/// (`rhythm = { version = "^0.1", git = "..." }`, #2223), since `"*"`
/// there is a `bad-manifest`.
fn lines(packages: &Packages, found: &BTreeMap<String, Found>) -> Vec<String> {
    packages
        .packages
        .iter()
        .filter(|p| found.contains_key(&p.name))
        .map(|p| format!("{} = \"*\"", p.name))
        .chain(outside_found(packages, found).map(|(name, at)| at.line(name)))
        .collect()
}

/// What `--write` did.
struct Written {
    file: PathBuf,
    /// The outside packages whose bare line (`rhythm = "*"`) was replaced
    /// by the source line.
    replaced: Vec<String>,
}

/// The source line's value, `{ version = "^0.1", git = "..." }`, as
/// [`Outside::line`] spells it.
fn source_value(at: &Outside) -> toml_edit::Item {
    let mut table = toml_edit::InlineTable::new();
    table.insert("version", at.version.as_str().into());
    table.insert("git", at.git.as_str().into());
    toml_edit::value(table)
}

/// Write the found packages into `[packages]` of the project's flint.toml,
/// keeping every line already there but an outside package's bare one,
/// which is never right (`InUse::resolve` refuses it naming the source line).
fn write(
    project: &Project,
    found: &BTreeMap<String, Found>,
    packages: &Packages,
) -> Result<Written> {
    let file = project.manifest_path();
    let text = if file.is_file() {
        std::fs::read_to_string(&file).with_context(|| format!("reading {}", shown(&file)))?
    } else {
        String::new()
    };
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .with_context(|| format!("{} is not TOML", shown(&file)))?;
    if !doc.contains_key("packages") {
        doc["packages"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let table = doc["packages"]
        .as_table_mut()
        .with_context(|| format!("{}: `packages` is not a table", shown(&file)))?;
    for p in &packages.packages {
        if found.contains_key(&p.name) && !table.contains_key(&p.name) {
            table.insert(&p.name, toml_edit::value("*"));
        }
    }
    let mut replaced = Vec::new();
    for (name, at) in outside_found(packages, found) {
        match table.get_mut(name) {
            None => {
                table.insert(name, source_value(at));
            }
            // `rhythm = "*"` (any version alone): the key, and its comment,
            // kept
            Some(item) if item.is_str() => {
                let decor = item.as_value().map(|v| v.decor().clone());
                let mut line = source_value(at);
                if let (Some(decor), Some(value)) = (decor, line.as_value_mut()) {
                    *value.decor_mut() = decor;
                }
                *item = line;
                replaced.push(name.to_string());
            }
            // A source line of its own, or `false`: the game's
            Some(_) => {}
        }
    }
    std::fs::write(&file, doc.to_string()).with_context(|| format!("writing {}", shown(&file)))?;
    Ok(Written { file, replaced })
}

fn answer(
    project: &Project,
    packages: &Packages,
    found: &BTreeMap<String, Found>,
    written: Option<&Written>,
) -> Answer {
    let listed = project.packages.as_ref();
    let mut text = String::new();
    let mut json_packages = Vec::new();
    let width = found.keys().map(String::len).max().unwrap_or(0);
    // The carried packages in package order, then the outside ones (#2223),
    // whose tier no manifest here says
    let shown_packages = packages
        .packages
        .iter()
        .filter(|p| found.contains_key(&p.name))
        .map(|p| (p.name.as_str(), Some(p.tier), None))
        .chain(outside_found(packages, found).map(|(name, at)| (name, None, Some(at))));
    for (name, tier, outside) in shown_packages {
        let f = &found[name];
        // One row a kind: its items, then the files they are in
        let mut by_kind: BTreeMap<&str, (BTreeSet<&str>, BTreeSet<&str>)> = BTreeMap::new();
        for u in &f.uses {
            let (items, files) = by_kind.entry(u.kind).or_default();
            items.insert(u.item.as_str());
            files.insert(u.file.as_str());
        }
        let mut rows: Vec<String> = Vec::new();
        if !f.required_by.is_empty() {
            let by: Vec<&str> = f.required_by.iter().map(String::as_str).collect();
            rows.push(format!("required by {}", by.join(", ")));
        }
        for (kind, (items, files)) in &by_kind {
            let items: Vec<&str> = items.iter().copied().collect();
            let first = files.iter().next().copied().unwrap_or_default();
            let more = match files.len() {
                1 => String::new(),
                n => format!(" and {} more", n - 1),
            };
            let kinds = if items.len() == 1 {
                kind.to_string()
            } else {
                format!("{kind}s")
            };
            rows.push(format!("{kinds} {} in {first}{more}", items.join(", ")));
        }
        let off = listed.is_some_and(|l| l.is_off(name));
        if off {
            rows.push("flint.toml sets it to false".into());
        }
        if let Some(at) = outside {
            rows.push(format!("not in this engine: it lives at {}", at.git));
        }
        let indent = " ".repeat(width + 12);
        text.push_str(&format!(
            "{:width$}  {:<8}  {}\n",
            name,
            tier.map_or("outside", |t| t.as_str()),
            rows.join(&format!("\n{indent}"))
        ));
        json_packages.push(json!({
            "name": name,
            "tier": tier.map(|t| t.as_str()),
            "uses": f.uses.iter().map(|u| json!({
                "file": u.file, "kind": u.kind, "item": u.item,
            })).collect::<Vec<_>>(),
            "required_by": f.required_by,
            "set_to_false": off,
            "outside": outside.map(|at| json!({ "git": at.git, "version": at.version })),
        }));
    }
    let lines = lines(packages, found);
    if found.is_empty() {
        text.push_str("no package but the kernel is used\n");
    }
    // Listed with a version and found nowhere
    let unused: Vec<String> = listed
        .map(|l| {
            l.entries
                .iter()
                .filter(|e| {
                    matches!(e.wanted, flint_core::package::Wanted::Version(_))
                        && !found.contains_key(&e.name)
                })
                .map(|e| e.name.clone())
                .collect()
        })
        .unwrap_or_default();
    if !unused.is_empty() {
        text.push_str(&format!(
            "listed in [packages] and used by nothing scanned: {}\n",
            unused.join(", ")
        ));
    }
    let leave_out = left_out_lines(packages, found, listed);
    // `--write` never writes one: it would change what `flint build` gives
    // a game whose table is empty today
    const YOURS: &str = "(a `= false` line is yours to add: `--write` never writes one, since \
                         it changes what `flint build` gives the game)\n";
    match written {
        Some(Written { file, replaced }) => {
            text.push_str(&format!("wrote [packages] in {}\n", here(file)));
            for name in replaced {
                text.push_str(&format!(
                    "replaced `{name}`'s line with the one that brings it from its repository: \
                     this engine doesn't carry it\n"
                ));
            }
            if !leave_out.is_empty() {
                text.push_str("\nnot written, under [packages]:\n");
                for name in &leave_out {
                    text.push_str(&left_out_line(name));
                    text.push('\n');
                }
                text.push('\n');
                text.push_str(YOURS);
            }
        }
        None => {
            text.push_str("\n[packages]\n");
            for line in &lines {
                text.push_str(line);
                text.push('\n');
            }
            for name in &leave_out {
                text.push_str(&left_out_line(name));
                text.push('\n');
            }
            text.push('\n');
            match (lines.is_empty(), leave_out.is_empty()) {
                (_, true) => text.push_str("(`--write` adds these to flint.toml)\n"),
                (false, false) => {
                    text.push_str(
                        "(`--write` adds the lines above the `= false` ones to flint.toml)\n",
                    );
                    text.push_str(YOURS);
                }
                (true, false) => text.push_str(YOURS),
            }
        }
    }
    let json: Value = json!({
        "root": here(&project.root),
        "packages": json_packages,
        "lines": lines,
        "leave_out": leave_out.iter().map(|name| json!({
            "name": name,
            "line": format!("{name} = false"),
        })).collect::<Vec<_>>(),
        "unused": unused,
        "written": written.map(|w| here(&w.file)),
        "replaced": written.map(|w| w.replaced.clone()).unwrap_or_default(),
    });
    Answer::new(text, json)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine_packages() -> Packages {
        Packages::read(&super::super::built_from().join("packages"))
    }

    #[test]
    fn the_woozy_grove_uses_living_and_procgen() {
        let root = super::super::built_from().join("tests/fixtures/scenes");
        let files = vec![
            "woozy_grove/woozy_grove.scene.toml".to_string(),
            "woozy_grove/specs/grove_oak.procgen.toml".to_string(),
        ];
        let found = scan(&root, &files, &engine_packages());
        assert_eq!(
            found.keys().map(String::as_str).collect::<Vec<_>>(),
            // Its walker is the first-person package's (#1618)
            // and it inks with contour and paints with Kuwahara (#1955, #1957)
            [
                "contour",
                "first-person",
                "kuwahara",
                "living",
                "physics",
                "procgen"
            ]
        );
        let living = &found["living"];
        assert!(living
            .uses
            .iter()
            .any(|u| u.kind == "component" && u.item == "living_prop"));
        assert!(living
            .uses
            .iter()
            .any(|u| u.kind == "scene table" && u.item == "wooze"));
        assert!(found["procgen"].required_by.contains("living"));
        assert_eq!(
            lines(&engine_packages(), &found),
            [
                "contour = \"*\"",
                "first-person = \"*\"",
                "kuwahara = \"*\"",
                "physics = \"*\"",
                "procgen = \"*\"",
                "living = \"*\""
            ]
        );
        // Procgen is used, so it isn't named to leave out; nothing scanned
        // animates (#1620), emits (#1622) or poses (#1621), so animation,
        // flipbook, particles and rig are, the grove has no terrain (#1623),
        // makes no sound (#1619), has no comic page (#1739) and no sprite
        // (#1665); it inks with contour and paints with Kuwahara, so those
        // stay (#1955, #1957)
        assert_eq!(
            left_out_lines(&engine_packages(), &found, None),
            [
                "animation",
                "ascii",
                "audio",
                "display-bloom",
                "flipbook",
                "grass",
                "invert",
                "ocean",
                "palette-style",
                "panels",
                "particles",
                "pencil",
                "reality",
                "rig",
                "sprite",
                "terrain",
                "user-styles",
                "watercolor"
            ]
        );
    }

    /// #2018: a script that asks for a style or a look by name uses the
    /// package that brings it, so neither is named to leave out; a look the
    /// game keeps itself is its own, and its `[post_process.styles]` tables
    /// are read as a scene's.
    #[test]
    fn a_style_or_look_a_script_names_uses_its_package() {
        let packages = engine_packages();
        let root = std::env::temp_dir().join(format!("flint-used-2018-{}", std::process::id()));
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::create_dir_all(root.join("styles")).unwrap();
        std::fs::write(
            root.join("scripts/styled.rhai"),
            "fn on_init() {\n    set_entity_style(self_entity(), \"ascii\");\n    \
             set_look(\"graphite\");\n    set_look(\"blueprint\");\n}\n",
        )
        .unwrap();
        // The game's own blueprint, drawn with watercolor, not pencil's
        std::fs::write(
            root.join("styles/blueprint.look.toml"),
            "[look]\nname = \"blueprint\"\n\n[post_process.styles.watercolor]\nwet = 0.5\n",
        )
        .unwrap();
        let files = vec![
            "scripts/styled.rhai".to_string(),
            "styles/blueprint.look.toml".to_string(),
        ];
        let found = scan(&root, &files, &packages);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            found.keys().map(String::as_str).collect::<Vec<_>>(),
            ["ascii", "pencil", "watercolor"]
        );
        let uses = |p: &str| -> Vec<(&str, &str, &str)> {
            found[p]
                .uses
                .iter()
                .map(|u| (u.file.as_str(), u.kind, u.item.as_str()))
                .collect()
        };
        assert_eq!(
            uses("ascii"),
            [(
                "scripts/styled.rhai",
                "style",
                "set_entity_style(\"ascii\")"
            )]
        );
        assert_eq!(
            uses("pencil"),
            [("scripts/styled.rhai", "look", "set_look(\"graphite\")")]
        );
        assert_eq!(
            uses("watercolor"),
            [(
                "styles/blueprint.look.toml",
                "field",
                "post_process.styles.watercolor"
            )]
        );
        let left_out = left_out_lines(&packages, &found, None);
        for p in ["ascii", "pencil", "watercolor"] {
            assert!(!left_out.iter().any(|l| l == p), "{left_out:?}");
        }
    }

    /// #2223: a field music's schema marks `package = "rhythm"` is a use of
    /// rhythm, which the engine doesn't carry, and its line is the kernel's
    /// source line; a field of music's own names music alone.
    #[test]
    fn a_field_an_outside_package_reads_names_it_with_its_source_line() {
        let packages = engine_packages();
        let at = packages
            .outside("rhythm")
            .expect("the kernel says where rhythm lives");
        let root = std::env::temp_dir().join(format!("flint-used-2223-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("charted.scene.toml"),
            "[entities.band.music_session]\nmanifest = \"m.suite.toml\"\n\
             chart = \"m.chart.toml\"\nbars = 4\n",
        )
        .unwrap();
        std::fs::write(
            root.join("plain.scene.toml"),
            "[entities.band.music_session]\nmanifest = \"m.suite.toml\"\n",
        )
        .unwrap();
        let charted = scan(&root, &["charted.scene.toml".to_string()], &packages);
        let plain = scan(&root, &["plain.scene.toml".to_string()], &packages);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            charted["rhythm"]
                .uses
                .iter()
                .map(|u| (u.kind, u.item.as_str()))
                .collect::<Vec<_>>(),
            [
                ("field", "music_session.bars"),
                ("field", "music_session.chart")
            ]
        );
        assert_eq!(
            lines(&packages, &charted).last().unwrap(),
            &at.line("rhythm")
        );
        assert!(!plain.contains_key("rhythm"), "{plain:?}");
        assert!(plain.contains_key("music"), "{plain:?}");
    }

    /// #1536: a scene that names no procgen spec gives `procgen = false`
    /// as a line to add, and never `debug-hud`, which no file can show used.
    #[test]
    fn a_scene_naming_no_spec_names_procgen_to_leave_out_and_never_debug_hud() {
        let packages = engine_packages();
        let root = super::super::built_from().join("tests/fixtures/scenes");
        let files = vec!["pbr_test.scene.toml".to_string()];
        let found = scan(&root, &files, &packages);
        assert!(found.is_empty(), "{found:?}");
        assert_eq!(
            left_out_lines(&packages, &found, None),
            [
                "animation",
                "ascii",
                "audio",
                "contour",
                "display-bloom",
                "first-person",
                "flipbook",
                "grass",
                "invert",
                "kuwahara",
                "ocean",
                "palette-style",
                "panels",
                "particles",
                "pencil",
                "physics",
                "procgen",
                "reality",
                "rig",
                "sprite",
                "terrain",
                "user-styles",
                "watercolor"
            ]
        );
        assert_eq!(
            left_out_line("procgen"),
            "procgen = false   # nothing scanned uses it"
        );
        let debug_hud = packages.get("debug-hud").expect("the engine has debug-hud");
        assert_eq!(debug_hud.tier, Tier::Standard);
        assert!(!seen_by_scan(debug_hud));

        // A line [packages] already has, or a listed package that needs
        // procgen, keeps it from being named; particles, which nothing
        // there needs, is named still (#1622)
        let list = |lines: &[(&str, Wanted)]| PackageList {
            file: PathBuf::from("flint.toml"),
            entries: lines
                .iter()
                .map(|(name, wanted)| flint_core::package::Listed {
                    name: name.to_string(),
                    wanted: wanted.clone(),
                })
                .collect(),
        };
        let any = || Wanted::Version("*".into());
        for listed in [
            list(&[("procgen", Wanted::Off)]),
            list(&[("procgen", any())]),
            list(&[("ai", any())]),
            list(&[("living", any())]),
        ] {
            // Procgen isn't named once listed, or needed by what is
            assert!(
                !left_out_lines(&packages, &found, Some(&listed))
                    .iter()
                    .any(|p| p == "procgen"),
                "{listed:?}"
            );
        }
        // A listed package that needs nothing standard leaves it named
        assert_eq!(
            left_out_lines(&packages, &found, Some(&list(&[("music", any())]))),
            [
                "animation",
                "ascii",
                "contour",
                "display-bloom",
                "first-person",
                "flipbook",
                "grass",
                "invert",
                "kuwahara",
                "ocean",
                "palette-style",
                "panels",
                "particles",
                "pencil",
                "physics",
                "procgen",
                "reality",
                "rig",
                "sprite",
                "terrain",
                "user-styles",
                "watercolor"
            ]
        );
    }
}
