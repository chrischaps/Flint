//! `flint describe --files` and `--file <path>` (#2185): what each of a
//! game's files holds, where each piece of it is written, and what it
//! reaches for, every name joined to the engine part of the document.
//!
//! `project.files[]` is every file of the project (`flint bundle`'s walk:
//! no `target/`, `dist/` or engine subtree), each with a `kind`: manifest,
//! scene, prefab, schema, script, ui, data, asset or other. Then by kind:
//!
//! - **A scene or prefab** lists its top-level `tables[]` with their owners
//!   and its `entities[]`: each with its archetype, the prefab instance and
//!   template entity it came from (read from the file as written: the
//!   loader drains the instances as it expands them), and its components,
//!   each with its owner and `written[]`, every place a value of it is
//!   written (the archetype's list, the template, the scene's override),
//!   with file and line.
//! - **A script** lists the engine functions it `calls[]`, each with its
//!   module and that module's package (the script checker's walk), and the
//!   files it loads by a literal (`load_ui`, `load_data`, `load_scene`,
//!   `load_chunk`) and modules it imports, in `reaches[]`.
//! - **A schema file** lists what it `declares[]`.
//! - Every file that names others has `reaches[]`: a scene's prefabs, the
//!   entities and assets a component's schema says it names (`entity` and
//!   `asset` fields, so a `script.source` is a script), and any other
//!   string that names a file, each with the file found or `null`.
//!
//! **Owners** are a `package` that is a `packages[]` entry's `name`, as
//! `flint package used` maps them, or `null` with `own: true`: the game's
//! own (its schema says where, in `schema`). A scene's `[scene]`,
//! `[entities]` and `[prefabs]` are the file format's (`format: true`).
//!
//! **Flags** are `flint check`'s findings, in its words, on what they are
//! about: a component of a package `[packages]` leaves out, a schema's
//! `[component.<name>.scene]` rule ("a collider with no rigidbody collides
//! with nothing"), on the component, entity or file they name.
//!
//! `--files` gives every file in detail without component values; `--file
//! <path>` gives that one with each component's values as the loaded scene
//! holds them, and the rest as path, kind and counts. A big scene (a stand
//! placed by prefab 2,000 times) is a big document, so the values wait to
//! be asked for.
//!
//! **`--files=map`** (#2214) is the project from far out: every file with
//! its kind and `counts` (the lengths of the lists `--files` gives it), and
//! `reaches[]` as the map's edges, each file it names once (`kind`, `name`,
//! `path`, an asset's `asset`) with how many `times`; a reference to an
//! entity stays in its scene. SkiMountain's stands prefab writes 1,781
//! entities, so `--files` is 11.5 MB there and the map 0.5 MB, most of it
//! the engine part. Collapsing prefab-made entities under their instance
//! was measured too and left 6 MB: the prefab file itself is the size.
//! `project.form` says which form a document is: `detail`, `map` or `one`.

use crate::check::{self, references, Checks, Subject};
use anyhow::Result;
use flint_core::diagnostic::Diagnostic;
use flint_core::package::{InUse, Kind, Packages, Tier};
use flint_core::project::{AssetKind, Project};
use flint_schema::{ReferenceKind, SchemaRegistry};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use toml_edit::{ImDocument, Item, Key, TableLike};

/// What to describe: every file, every file as the map, or one in full.
pub(crate) enum Wanted<'a> {
    All,
    Map,
    One(&'a str),
}

impl Wanted<'_> {
    /// `project.form`.
    fn form(&self) -> &'static str {
        match self {
            Wanted::All => "detail",
            Wanted::Map => "map",
            Wanted::One(_) => "one",
        }
    }
}

/// The file kinds, in the order the text counts them.
pub(crate) const KINDS: &[&str] = &[
    "manifest", "scene", "prefab", "schema", "script", "ui", "data", "asset", "other",
];

/// The top-level tables of a scene or prefab file that are the format's
/// own, not a package's.
const FORMAT_TABLES: &[&str] = &["scene", "entities", "prefabs", "prefab"];

/// What a file of `path` is, by its name.
pub(crate) fn kind_of(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or(path);
    let lower = name.to_ascii_lowercase();
    if matches!(
        name,
        "flint.toml" | "bundle.toml" | "android.toml" | "package.toml" | "Cargo.toml"
    ) {
        "manifest"
    } else if lower.ends_with(".scene.toml") || lower.ends_with(".chunk.toml") {
        "scene"
    } else if lower.ends_with(".prefab.toml") {
        "prefab"
    } else if lower.ends_with(".rhai") {
        "script"
    } else if lower.ends_with(".ui.toml") || lower.ends_with(".style.toml") {
        "ui"
    } else if lower.ends_with(".toml")
        && (path.starts_with("schemas/") || path.contains("/schemas/"))
    {
        "schema"
    } else if AssetKind::ALL.iter().any(|k| {
        k.info()
            .extensions
            .iter()
            .any(|e| lower.ends_with(&format!(".{}", e.trim_start_matches('.'))))
    }) {
        // A model, a sound, a texture, and the TOML kinds an asset is
        // (`.particles.toml`, `.sprite.toml`)
        "asset"
    } else if lower.ends_with(".toml") || lower.ends_with(".json") {
        "data"
    } else {
        "other"
    }
}

/// Everything the files are joined against.
struct Cx<'a> {
    root: PathBuf,
    project: &'a Project,
    read: &'a Packages,
    kernel: String,
    registry: Option<SchemaRegistry>,
    /// `flint check`'s findings, by the file they are in.
    flags: BTreeMap<String, Vec<Diagnostic>>,
    /// Each prefab template read, by its path.
    templates: HashMap<PathBuf, Option<Parsed>>,
}

/// A TOML file read twice: with spans, and as values.
struct Parsed {
    text: String,
    spans: ImDocument<String>,
    values: toml::Table,
}

impl Parsed {
    fn read(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let spans = ImDocument::parse(text.clone()).ok()?;
        let values = text.parse::<toml::Table>().ok()?;
        Some(Self {
            text,
            spans,
            values,
        })
    }

    /// The line a key (else its item) starts at.
    fn line(&self, key: &Key, item: &Item) -> Option<usize> {
        let span = key.span().or_else(|| item.span())?;
        Some(flint_core::toml_util::line_column(&self.text, span.start).0)
    }
}

/// The `project` part's additions: the manifest's id and start scene, the
/// packages on, left out and the game's own, and `files[]`.
pub(crate) fn describe(
    project: &Project,
    read: &Packages,
    in_use: Option<&InUse>,
    wanted: Wanted,
) -> Result<Value> {
    let root = project.root.clone();
    // The game's files: an engine subtree's schemas are the engine's,
    // which the rest of the document describes
    let files: Vec<String> = crate::commands::bundle::project_files(&root)?
        .into_iter()
        .filter(|f| !f.starts_with("engine/"))
        .collect();
    if let Wanted::One(one) = wanted {
        if !files.iter().any(|f| f == one) {
            anyhow::bail!(
                "--file {one}: not a file of the project at {} (give its path from the project root)",
                shown(&root)
            );
        }
    }
    let kernel = read
        .packages
        .iter()
        .find(|p| p.tier == Tier::Kernel)
        .map_or("engine".to_string(), |p| p.name.clone());
    // The schemas the project's scenes load with: the first scene's, else
    // the manifest's from the root
    let first_scene = files.iter().find(|f| kind_of(f) == "scene");
    let anchor = first_scene.map_or(project.manifest_path(), |s| root.join(s));
    let registry = SchemaRegistry::resolve(Some(&anchor), &[] as &[String])
        .ok()
        .map(|(r, _)| r);
    let mut cx = Cx {
        root: root.clone(),
        project,
        read,
        kernel,
        registry,
        flags: flags_by_file(&root, &files),
        templates: HashMap::new(),
    };

    let scripts = scripts(&root, &files);
    let mut out = Vec::new();
    for file in &files {
        let kind = kind_of(file);
        let full = match wanted {
            Wanted::All => true,
            Wanted::Map => false,
            Wanted::One(one) => one == file,
        };
        let mut v = json!({ "path": file, "kind": kind });
        let detail = match kind {
            "scene" | "prefab" => cx.scene(
                file,
                kind == "prefab",
                matches!(wanted, Wanted::One(_)) && full,
            ),
            "script" => cx.script(file, &scripts),
            "schema" => cx.schema(file),
            "manifest" | "ui" | "data" => cx.named_files(file),
            _ => Value::Null,
        };
        if let Value::Object(detail) = detail {
            v["counts"] = counts(&detail);
            if full {
                for (k, d) in detail {
                    v[k] = d;
                }
            } else if matches!(wanted, Wanted::Map) {
                if let Some(reaches) = detail.get("reaches").and_then(Value::as_array) {
                    v["reaches"] = json!(edges(reaches));
                }
            }
        }
        out.push(v);
    }

    let names = |pred: &dyn Fn(&flint_core::package::Package) -> bool| -> Vec<String> {
        read.packages
            .iter()
            .filter(|p| pred(p))
            .map(|p| p.name.clone())
            .collect()
    };
    let on = |p: &flint_core::package::Package| in_use.is_none_or(|u| u.is_on(&p.name));
    let mut by_kind = Map::new();
    for kind in KINDS {
        let n = out.iter().filter(|f| f["kind"] == *kind).count();
        by_kind.insert(kind.to_string(), json!(n));
    }
    Ok(json!({
        "id": project.id,
        "root": shown(&root),
        "scene": project.scene.as_deref().map(shown),
        "packages": {
            "on": names(&|p| on(p)),
            "left_out": names(&|p| !on(p)),
            "own": names(&|p| p.tier == Tier::Game),
        },
        "form": wanted.form(),
        "file": match wanted { Wanted::One(one) => json!(one), _ => Value::Null },
        "counts": by_kind,
        "files": out,
    }))
}

/// A file's `reaches[]` as the map's edges: each file it names once, in
/// the order first named, with how many `times`. References to entities
/// are left out: they stay inside their scene.
fn edges(reaches: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for r in reaches.iter().filter(|r| r["kind"] != "entity") {
        let key = format!("{}\u{0}{}\u{0}{}", r["kind"], r["name"], r["path"]);
        match at.get(&key) {
            Some(&i) => {
                let times = out[i]["times"].as_u64().unwrap_or(0) + 1;
                out[i]["times"] = json!(times);
            }
            None => {
                let mut edge = json!({
                    "kind": r["kind"],
                    "name": r["name"],
                    "path": r["path"],
                    "times": 1,
                });
                if let Some(asset) = r.get("asset") {
                    edge["asset"] = asset.clone();
                }
                at.insert(key, out.len());
                out.push(edge);
            }
        }
    }
    out
}

/// How many of each list a file's detail has.
fn counts(detail: &Map<String, Value>) -> Value {
    let mut c = Map::new();
    for (k, v) in detail {
        if let Some(a) = v.as_array() {
            c.insert(k.clone(), json!(a.len()));
        }
    }
    if let Some(entities) = detail.get("entities").and_then(Value::as_array) {
        let components: usize = entities
            .iter()
            .filter_map(|e| e["components"].as_array())
            .map(Vec::len)
            .sum();
        let flags: usize = entities
            .iter()
            .map(|e| {
                e["flags"].as_array().map_or(0, Vec::len)
                    + e["components"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|c| c["flags"].as_array().map_or(0, Vec::len))
                        .sum::<usize>()
            })
            .sum();
        c.insert("components".into(), json!(components));
        let file_flags = detail
            .get("flags")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        c.insert("flags".into(), json!(flags + file_flags));
    }
    Value::Object(c)
}

/// `flint check`'s schema pass over the project's scenes, its findings by
/// the file they are in (from the root): the words a flag carries.
fn flags_by_file(root: &Path, files: &[String]) -> BTreeMap<String, Vec<Diagnostic>> {
    let subject = Subject::project(root, files.to_vec(), &[]);
    let checks = Checks {
        schema: true,
        files: false,
        styles: false,
        tables: false,
        constraints: false,
        scripts: false,
    };
    let report = check::run(&subject, checks);
    let mut out: BTreeMap<String, Vec<Diagnostic>> = BTreeMap::new();
    for d in report.diagnostics {
        let Some(file) = d.file.as_deref().map(|f| key_of(root, f)) else {
            continue;
        };
        out.entry(file).or_default().push(d);
    }
    out
}

/// A path from the project root, `/`-separated; a path outside it as it is.
fn key_of(root: &Path, path: &Path) -> String {
    let abs = |p: &Path| {
        std::path::absolute(p)
            .ok()
            .map(|p| flint_core::vfs::normalize(&p))
    };
    match (abs(path), abs(root)) {
        (Some(p), Some(r)) => p
            .strip_prefix(r.trim_end_matches('/'))
            .and_then(|rest| rest.strip_prefix('/'))
            .map(str::to_string)
            .unwrap_or_else(|| shown(path)),
        _ => shown(path),
    }
}

fn shown(path: &Path) -> String {
    flint_core::project::shown(path)
}

/// A flag: a finding of `flint check`, in its words.
fn flag(d: &Diagnostic) -> Value {
    json!({
        "code": d.code,
        "severity": d.severity,
        "message": d.message,
        "hint": d.hint,
        "field": d.field,
        "line": d.line,
    })
}

/// Every script checked once: its calls and loads.
fn scripts(root: &Path, files: &[String]) -> flint_script::check::Checked {
    let scripts: Vec<flint_script::check::ScriptFile> = files
        .iter()
        .filter(|f| kind_of(f) == "script")
        .map(|f| flint_script::check::ScriptFile::found(root.join(f)))
        .collect();
    if scripts.is_empty() {
        return Default::default();
    }
    flint_script::check::Checker::new(check::scripts::engine_api().clone()).check(scripts)
}

/// One component of one entity, as the files make it.
struct Component {
    name: String,
    written: Vec<Value>,
}

/// One entity of a scene or prefab file.
struct Entity {
    name: String,
    archetype: Option<String>,
    parent: Option<String>,
    line: Option<usize>,
    prefab: Option<Value>,
    components: Vec<Component>,
}

impl Entity {
    fn write(&mut self, component: &str, at: Value) {
        match self.components.iter_mut().find(|c| c.name == component) {
            Some(c) => c.written.push(at),
            None => self.components.push(Component {
                name: component.to_string(),
                written: vec![at],
            }),
        }
    }
}

impl Cx<'_> {
    /// The owner of `item` as a `kind`: `package` and whether it is the
    /// game's own.
    fn owner(&self, kind: Kind, item: &str) -> (Value, bool) {
        match self.read.owner(kind, item) {
            Some(p) => (json!(p.name), false),
            None => (Value::Null, true),
        }
    }

    /// Where the file at `path` is, from the root, when it is a file.
    fn found(&self, path: &Path) -> Value {
        if path.is_file() {
            json!(key_of(&self.root, path))
        } else {
            Value::Null
        }
    }

    /// The template a `[prefabs.<instance>]` names, read once.
    fn template(&mut self, path: &Path) -> Option<&Parsed> {
        self.templates
            .entry(path.to_path_buf())
            .or_insert_with(|| Parsed::read(path))
            .as_ref()
    }

    /// A scene or prefab file: its tables, entities and reaches.
    fn scene(&mut self, file: &str, is_prefab: bool, values: bool) -> Value {
        let path = self.root.join(file);
        let Some(doc) = Parsed::read(&path) else {
            return json!({ "problem": "the file doesn't read as TOML" });
        };
        let scene_dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let root_table = doc.spans.as_table();

        let tables: Vec<Value> = root_table
            .iter()
            .map(|(key, _)| {
                let line = root_table
                    .get_key_value(key)
                    .and_then(|(k, i)| doc.line(k, i));
                if FORMAT_TABLES.contains(&key) {
                    json!({ "name": key, "package": self.kernel, "own": false, "format": true, "line": line })
                } else {
                    let (package, own) = self.owner(Kind::SceneTable, key);
                    json!({ "name": key, "package": package, "own": own, "line": line })
                }
            })
            .collect();

        let mut entities: Vec<Entity> = Vec::new();
        let mut reaches: Vec<Value> = Vec::new();
        // What a schema reference covered, so the string walk skips it
        let mut covered: BTreeSet<String> = BTreeSet::new();

        // The entities the file writes
        if let Some((_, item)) = root_table.get_key_value("entities") {
            for (name, e_item) in item.as_table_like().into_iter().flat_map(TableLike::iter) {
                let e_line = item
                    .as_table_like()
                    .and_then(|t| t.get_key_value(name))
                    .and_then(|(k, i)| doc.line(k, i));
                let mut entity = Entity {
                    name: name.to_string(),
                    archetype: None,
                    parent: None,
                    line: e_line,
                    prefab: None,
                    components: Vec::new(),
                };
                read_entity_in(&doc, file, e_item, &mut entity, "entity", None);
                let at = format!("entities.{name}");
                self.component_reaches(&doc.values, &at, &scene_dir, &mut reaches, &mut covered);
                entities.push(entity);
            }
        }

        // The entities its prefab instances make (a scene's)
        if let Some((_, prefabs)) = root_table.get_key_value("prefabs") {
            for (instance, p_item) in prefabs
                .as_table_like()
                .into_iter()
                .flat_map(TableLike::iter)
            {
                let Some(p) = p_item.as_table_like() else {
                    continue;
                };
                let p_line = prefabs
                    .as_table_like()
                    .and_then(|t| t.get_key_value(instance))
                    .and_then(|(k, i)| doc.line(k, i));
                let template = p.get("template").and_then(Item::as_str).unwrap_or("");
                let prefix = p.get("prefix").and_then(Item::as_str).unwrap_or("");
                let found = self
                    .project
                    .resolve(AssetKind::Prefabs, template, &scene_dir)
                    .ok();
                reaches.push(json!({
                    "kind": "prefab",
                    "name": template,
                    "path": found.as_deref().map(|f| self.found(f)),
                    "by": format!("prefabs.{instance}"),
                    "line": p_line,
                }));
                let at = format!("prefabs.{instance}.overrides");
                self.component_reaches(&doc.values, &at, &scene_dir, &mut reaches, &mut covered);
                let Some(found) = found else {
                    continue;
                };
                let template_file = key_of(&self.root, &found);
                let overrides = p.get("overrides").and_then(Item::as_table_like);
                // Each template entity, its components from the template,
                // then the instance's overrides
                let made: Vec<Entity> = {
                    let Some(t) = self.template(&found) else {
                        continue;
                    };
                    let mut made = Vec::new();
                    let t_root = t.spans.as_table();
                    if let Some(t_entities) = t_root.get("entities").and_then(Item::as_table_like) {
                        for (t_name, t_item) in t_entities.iter() {
                            let mut entity = Entity {
                                name: format!("{prefix}_{t_name}"),
                                archetype: None,
                                parent: None,
                                line: p_line,
                                prefab: Some(json!({
                                    "instance": instance,
                                    "template": template,
                                    "file": template_file,
                                    "entity": t_name,
                                    "line": t_entities.get_key_value(t_name).and_then(|(k, i)| t.line(k, i)),
                                })),
                                components: Vec::new(),
                            };
                            read_entity_in(
                                t,
                                &template_file,
                                t_item,
                                &mut entity,
                                "template",
                                Some(prefix),
                            );
                            if let Some(o) = overrides.and_then(|o| o.get(t_name)) {
                                read_entity_in(
                                    &doc,
                                    file,
                                    o,
                                    &mut entity,
                                    "override",
                                    Some(prefix),
                                );
                            }
                            made.push(entity);
                        }
                    }
                    made
                };
                entities.extend(made);
            }
        }

        // Each archetype's components the files don't write
        if let Some(registry) = &self.registry {
            for entity in &mut entities {
                let Some(a) = entity.archetype.as_deref() else {
                    continue;
                };
                let Some(schema) = registry.get_archetype(a) else {
                    continue;
                };
                let origin = registry.archetype_origin(a);
                for c in &schema.components {
                    let from = origin
                        .and_then(|o| o.components.get(c))
                        .map(|f| key_of(&self.root, f));
                    let at = json!({ "by": "archetype", "archetype": a, "file": from });
                    match entity.components.iter_mut().find(|x| &x.name == c) {
                        Some(x) => x.written.insert(0, at),
                        None => entity.components.push(Component {
                            name: c.clone(),
                            written: vec![at],
                        }),
                    }
                }
            }
        }

        // Any other string naming a file: a table's skybox, an unschema'd
        // component's path
        for r in references::toml_refs(&toml::Value::Table(doc.values.clone()), None) {
            let at = r.at.join(".");
            if covered.contains(&at) {
                continue;
            }
            reaches.push(self.file_reach(&r.name, &at, &scene_dir));
        }

        // The loaded scene's values, when one file is asked for
        let world = if values && !is_prefab {
            self.registry.as_ref().and_then(|registry| {
                flint_scene::load_scene(path.to_string_lossy().as_ref(), registry)
                    .ok()
                    .map(|(w, _)| w)
            })
        } else {
            None
        };

        let flags = self.flags.get(file).cloned().unwrap_or_default();
        let entity_json: Vec<Value> = entities
            .iter()
            .map(|e| self.entity_json(e, &flags, world.as_ref(), values))
            .collect();
        let file_flags: Vec<Value> = flags
            .iter()
            .filter(|d| d.entity.is_none())
            .map(flag)
            .collect();
        json!({
            "tables": tables,
            "entities": entity_json,
            "reaches": reaches,
            "flags": file_flags,
        })
    }

    /// The entities and assets the components under `at` (`entities.x`, or
    /// an instance's overrides) name, by their schemas.
    fn component_reaches(
        &self,
        values: &toml::Table,
        at: &str,
        scene_dir: &Path,
        reaches: &mut Vec<Value>,
        covered: &mut BTreeSet<String>,
    ) {
        let Some(registry) = &self.registry else {
            return;
        };
        let mut node = Some(values);
        for key in at.split('.') {
            node = node
                .and_then(|t| t.get(key))
                .and_then(toml::Value::as_table);
        }
        let Some(table) = node else {
            return;
        };
        // `entities.x` holds components; an instance's overrides hold
        // entities that hold components
        let entities: Vec<(String, &toml::Table)> = if at.starts_with("entities.") {
            vec![(at.to_string(), table)]
        } else {
            table
                .iter()
                .filter_map(|(e, v)| Some((format!("{at}.{e}"), v.as_table()?)))
                .collect()
        };
        for (entity_at, components) in entities {
            for (c, value) in components {
                let Some(schema) = registry.get_component(c) else {
                    continue;
                };
                for r in flint_schema::references(schema, value) {
                    let by = format!("{entity_at}.{c}.{}", r.field);
                    covered.insert(strip_indices(&by));
                    reaches.push(match &r.kind {
                        ReferenceKind::Entity => json!({
                            "kind": "entity",
                            "name": r.name,
                            "by": by,
                        }),
                        ReferenceKind::Asset(kinds) => {
                            let found = kinds.iter().find_map(|k| {
                                self.project.resolve(*k, &r.name, scene_dir).ok().map(|p| (*k, p))
                            });
                            let asset = found.as_ref().map_or(kinds[0], |(k, _)| *k);
                            json!({
                                "kind": if asset == AssetKind::Scripts { "script" } else { "asset" },
                                "asset": asset.label(),
                                "name": r.name,
                                "path": found.map(|(_, p)| self.found(&p)),
                                "by": by,
                            })
                        }
                    });
                }
            }
        }
    }

    /// A string that names a file, found beside the naming file or from
    /// the root.
    fn file_reach(&self, name: &str, by: &str, dir: &Path) -> Value {
        let candidates = [dir.join(name), self.root.join(name)];
        let path = candidates
            .iter()
            .find(|p| p.is_file())
            .map(|p| self.found(p))
            .unwrap_or(Value::Null);
        json!({ "kind": "file", "name": name, "path": path, "by": by })
    }

    fn entity_json(
        &self,
        e: &Entity,
        flags: &[Diagnostic],
        world: Option<&flint_ecs::FlintWorld>,
        values: bool,
    ) -> Value {
        // A folded diagnostic is each of its entities' (#2228)
        let mine: Vec<&Diagnostic> = flags.iter().filter(|d| d.concerns(&e.name)).collect();
        let loaded = world.and_then(|w| w.get_id(&e.name).and_then(|id| w.get_components(id)));
        let components: Vec<Value> = e
            .components
            .iter()
            .map(|c| {
                let (package, own) = self.owner(Kind::Component, &c.name);
                let schema = self
                    .registry
                    .as_ref()
                    .and_then(|r| r.component_origin(&c.name))
                    .and_then(|o| o.declared_in.as_deref())
                    .map(|f| key_of(&self.root, f));
                let mut v = json!({
                    "name": c.name,
                    "package": package,
                    "own": own,
                    "schema": schema,
                    "written": c.written,
                    "flags": mine
                        .iter()
                        .filter(|d| d.component.as_deref() == Some(c.name.as_str()))
                        .map(|d| flag(d))
                        .collect::<Vec<_>>(),
                });
                if values {
                    v["values"] = loaded
                        .and_then(|l| l.get(&c.name))
                        .and_then(|t| serde_json::to_value(t).ok())
                        .unwrap_or(Value::Null);
                }
                v
            })
            .collect();
        let archetype = e.archetype.as_deref().map(|a| {
            let (package, own) = self.owner(Kind::Archetype, a);
            json!({ "name": a, "package": package, "own": own })
        });
        json!({
            "name": e.name,
            "archetype": archetype,
            "parent": e.parent,
            "line": e.line,
            "prefab": e.prefab,
            "components": components,
            "flags": mine
                .iter()
                .filter(|d| d.component.is_none())
                .map(|d| flag(d))
                .collect::<Vec<_>>(),
        })
    }

    /// A script: the engine functions it calls, and what it loads.
    fn script(&self, file: &str, checked: &flint_script::check::Checked) -> Value {
        let path = self.root.join(file);
        let mine = |m: &PathBuf| key_of(&self.root, m) == file;
        let calls: Vec<Value> = checked
            .calls
            .iter()
            .filter(|(p, _)| mine(p))
            .flat_map(|(_, calls)| calls.iter())
            .map(|(name, module)| {
                let (package, _) = self.owner(Kind::ScriptModule, module);
                json!({ "name": name, "module": module, "package": package })
            })
            .collect();
        let mut reaches: Vec<Value> = Vec::new();
        let mut named: BTreeSet<String> = BTreeSet::new();
        for l in checked
            .loads
            .iter()
            .filter(|(p, _)| mine(p))
            .flat_map(|(_, l)| l.iter())
        {
            named.insert(l.path.clone());
            let kind = match l.function.as_str() {
                "import" => "module",
                "load_ui" => "ui",
                "load_data" => "data",
                "load_scene" => "scene",
                "load_chunk" => "chunk",
                "spawn_prefab" | "preload_prefab" => "prefab",
                _ => "file",
            };
            let found = match &l.found {
                Some(p) => self.found(p),
                None if kind == "module" => Value::Null,
                // A prefab by name, as the player's spawn finds it (#2347)
                None if kind == "prefab" => {
                    let dir = path.parent().unwrap_or(Path::new("."));
                    match self.project.resolve(AssetKind::Prefabs, &l.path, dir) {
                        Ok(found) => self.found(&found),
                        Err(_) => Value::Null,
                    }
                }
                None => self.found(&self.root.join(&l.path)),
            };
            reaches.push(json!({
                "kind": kind,
                "name": l.path,
                "path": found,
                "by": l.function,
                "line": l.line,
            }));
        }
        // Any other literal naming a file: a sound, a texture
        if let Ok(source) = std::fs::read_to_string(&path) {
            let dir = path.parent().unwrap_or(Path::new("."));
            for name in references::rhai_refs(&source) {
                if named.insert(name.clone()) {
                    reaches.push(self.file_reach(&name, "a string literal", dir));
                }
            }
        }
        json!({ "calls": calls, "reaches": reaches })
    }

    /// A schema file: what it declares, each the game's own unless a
    /// package's manifest provides it.
    fn schema(&self, file: &str) -> Value {
        let Some(doc) = Parsed::read(&self.root.join(file)) else {
            return Value::Null;
        };
        let mut declares = Vec::new();
        for (section, kind) in [
            ("component", Kind::Component),
            ("archetype", Kind::Archetype),
            ("table", Kind::SceneTable),
        ] {
            for name in doc
                .values
                .get(section)
                .and_then(toml::Value::as_table)
                .into_iter()
                .flat_map(|t| t.keys())
            {
                let (package, own) = self.owner(kind, name);
                declares
                    .push(json!({ "kind": section, "name": name, "package": package, "own": own }));
            }
        }
        json!({ "declares": declares })
    }

    /// Any other TOML or JSON file: the strings in it that name a file.
    fn named_files(&self, file: &str) -> Value {
        let path = self.root.join(file);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Value::Null;
        };
        let value = if file.ends_with(".json") {
            serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|j| toml::Value::try_from(j).ok())
        } else {
            text.parse::<toml::Table>().ok().map(toml::Value::Table)
        };
        let Some(value) = value else {
            return Value::Null;
        };
        let dir = path.parent().unwrap_or(Path::new("."));
        let reaches: Vec<Value> = references::toml_refs(&value, None)
            .into_iter()
            .map(|r| self.file_reach(&r.name, &r.at.join("."), dir))
            .collect();
        json!({ "reaches": reaches })
    }
}

/// `a.b[1].c` -> `a.b.c`: the string walk's keys carry no indices.
fn strip_indices(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut depth = 0;
    for ch in path.chars() {
        match ch {
            '[' => depth += 1,
            ']' => depth -= 1,
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

/// One entity's table, of `doc` (`file`): its archetype, parent and each
/// component written, `by` the template, an override or the entity itself.
fn read_entity_in(
    doc: &Parsed,
    file: &str,
    item: &Item,
    entity: &mut Entity,
    by: &str,
    prefix: Option<&str>,
) {
    let Some(table) = item.as_table_like() else {
        return;
    };
    for (key, value) in table.iter() {
        match key {
            "archetype" => {
                if let Some(a) = value.as_str() {
                    entity.archetype = Some(a.to_string());
                }
            }
            "parent" => {
                if let Some(p) = value.as_str() {
                    // A template's parent is another template entity
                    entity.parent = match (by, prefix) {
                        (_, _) if p.is_empty() => None,
                        ("template", Some(prefix)) => Some(format!("{prefix}_{p}")),
                        _ => Some(p.to_string()),
                    };
                }
            }
            _ if value.is_table_like() => {
                let line = table.get_key_value(key).and_then(|(k, i)| doc.line(k, i));
                entity.write(key, json!({ "by": by, "file": file, "line": line }));
            }
            _ => {}
        }
    }
}
