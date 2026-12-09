//! Everything wrong with a scene, in one pass (ADR 0115).
//!
//! [`diagnose`] reads a scene file and returns a [`Diagnostic`] for each
//! problem it has, never stopping at the first: a file that is not TOML, a
//! prefab that doesn't expand, an archetype or a component no loaded schema
//! declares, what [`flint_schema::validate_component`] finds in each
//! component table, and each reference that leads nowhere: an `entity` field
//! (or an entity's `parent`) naming no entity of the scene, an `asset` field
//! naming no file the project's asset search finds (#684). Every one names
//! its file, entity, component and field.
//!
//! The scene-level tables are part of the same pass (#686): a top-level
//! table no loaded `[table.<name>]` schema declares is `unknown-table`, with
//! the nearest declared name (`[enviroment]`: did you mean `environment`?),
//! and a declared one is checked like a component, field by field
//! ([`flint_schema::validate_table`]), its references included. Those name
//! the table in place of an entity and a component.
//!
//! The loaders run the same pass ([`diagnose_scene_in`]) over what they
//! parsed and log a summary, so a scene that plays has still said what is
//! wrong with it; `flint validate` prints the whole list and fails on an
//! error. [`diagnose_scene`] is the pass without the references, for entities
//! that are not a whole scene (a chunk names entities of the scene it joins).

use crate::format::{EntityDef, SceneFile};
use crate::prefab;
use flint_asset::held::CATALOG_DIR;
use flint_asset::HeldAssets;
use flint_core::diagnostic::{self, codes, Diagnostic};
use flint_core::project::{self, AssetKind, Project};
use flint_core::vfs;
use flint_schema::scene_rules::SceneRules;
use flint_schema::{references, validate_component, validate_table, ReferenceKind, SchemaRegistry};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The component that declares an asset to be made (`flint asset resolve`
/// reads it): its `name` is an asset the scene may name before any file is
/// there.
const ASSET_DEF: &str = "asset_def";

/// The kinds the player asks the asset catalog for before the files: a
/// model's `asset`, a material's or sprite's `texture` (#804).
const CATALOGUED: &[AssetKind] = &[AssetKind::Models, AssetKind::Textures];

/// Every problem in the scene at `scene_file`, prefab instances expanded as
/// the loader expands them (their entities are named `<prefix>_<name>`).
/// `registry` is the schemas of every loaded directory: a component or
/// archetype declared in any of them is known. `project` finds the prefabs
/// and the assets, and its `[project] strict = true` makes an unknown field
/// an error, as [`diagnostic::promote_strict`] does for
/// `flint validate --strict`. What its `[project.diagnostics] allow` names
/// is left out ([`diagnose_all`] keeps it, for a host that counts it).
///
/// Entities are reported in name order, so two runs print the same list.
pub fn diagnose(
    scene_file: &Path,
    registry: &SchemaRegistry,
    project: &Project,
) -> Vec<Diagnostic> {
    let mut found = diagnose_all(scene_file, registry, project);
    diagnostic::drop_allowed(&mut found, &project.allow);
    found
}

/// [`diagnose`] with nothing left out for the project's allow list: what
/// `flint validate` and `flint check` run, applying the list (and counting
/// what it took) once every check of theirs has spoken.
pub fn diagnose_all(
    scene_file: &Path,
    registry: &SchemaRegistry,
    project: &Project,
) -> Vec<Diagnostic> {
    let content = match vfs::read_to_string(scene_file) {
        Ok(content) => content,
        Err(e) => {
            return vec![Diagnostic::error(codes::FILE_UNREADABLE, e.to_string()).file(scene_file)]
        }
    };
    // A typed table that doesn't fit its type refuses the parse; the rest
    // of the scene is still checked, and so is the table, by its schema
    // (#1061)
    let (mut scene, refused) = match SceneFile::parse(&content) {
        Ok(scene) => (scene, Vec::new()),
        Err(e) => match SceneFile::parse_refusing(&content) {
            Some(parsed) => parsed,
            None => return vec![parse_diagnostic(scene_file, &e)],
        },
    };
    let mut found = Vec::new();
    if let Err(e) = prefab::expand_prefabs_in(&mut scene, scene_file, project) {
        found.push(
            Diagnostic::error(codes::BAD_PREFAB, e.to_string())
                .file(scene_file)
                .hint("the entities of the prefabs that did expand are checked below"),
        );
    }
    let expanded = found.is_empty();
    found.extend(diagnose_scene_in(&scene, scene_file, registry, project));
    // With a prefab missing, an entity that names one of its entities
    // would be called unknown: the prefab is the one thing wrong there
    if !expanded {
        found.retain(|d| d.code != codes::UNKNOWN_ENTITY);
    }
    for (table, said) in refused {
        refuse_table(&mut found, scene_file, table, &said);
    }
    if project.strict {
        diagnostic::promote_strict(&mut found);
    }
    crate::place_table_diagnostics(&content, &mut found);
    found
}

/// What the hint of a table that refuses the load ends with.
pub const REFUSES_THE_LOAD: &str = "the scene does not load until the table fits";

/// A typed table that doesn't fit its type (#1061): the scene pass has held
/// it to its `[table.<name>]` schema, and its errors there (`bad-type`
/// naming the field) are why the load is refused, so they say so in their
/// hint; serde's message stands, as `toml-parse` on the table, only when the
/// pass found no error in it. One mistake is one diagnostic, by its field,
/// as #807 made it for `[living]`.
fn refuse_table(found: &mut Vec<Diagnostic>, file: &Path, table: &str, said: &str) {
    let mut named = false;
    for d in found
        .iter_mut()
        .filter(|d| d.is_error() && d.entity.is_none() && d.table.as_deref() == Some(table))
    {
        named = true;
        d.hint = Some(match d.hint.take() {
            Some(hint) => format!("{hint}; {REFUSES_THE_LOAD}"),
            None => REFUSES_THE_LOAD.to_string(),
        });
    }
    if !named {
        found.push(
            Diagnostic::error(codes::TOML_PARSE, said)
                .file(file)
                .table(table)
                .hint(REFUSES_THE_LOAD),
        );
    }
}

/// A file that is not TOML, or not a scene, as a diagnostic naming it.
pub(crate) fn parse_diagnostic(file: &Path, error: &toml::de::Error) -> Diagnostic {
    Diagnostic::error(codes::TOML_PARSE, error.to_string().trim_end()).file(file)
}

/// [`diagnose`] for a whole scene already parsed (and prefab-expanded): the
/// entities' archetypes and components against `registry`, and their
/// references: every `entity` field and `parent` against the scene's own
/// entities, every `asset` field through `project`'s search from the
/// directory of `file`. What the loaders run on every load.
pub fn diagnose_scene_in(
    scene: &SceneFile,
    file: &Path,
    registry: &SchemaRegistry,
    project: &Project,
) -> Vec<Diagnostic> {
    let scene_dir = file
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut lookup = Lookup {
        scene,
        project,
        scene_dir,
        to_be_made: declared_assets(scene),
        assets: HashMap::new(),
        held: None,
    };
    diagnose_entities(scene, Some(file), registry, Some(&mut lookup))
}

/// The `name` of every `asset_def` in `scene`: assets it declares, which
/// `flint asset resolve` makes, so a reference to one is not missing before
/// its file is there. `flint check` passes them by this too (#804).
pub fn declared_assets(scene: &SceneFile) -> HashSet<&str> {
    scene
        .entities
        .values()
        .filter_map(|entity| entity.components.get(ASSET_DEF)?.get("name")?.as_str())
        .collect()
}

/// Where a scene's asset reference leads ([`asset_references`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Located {
    /// The file the engine loads for it.
    File(PathBuf),
    /// No file, but the project's asset catalog holds a model or texture
    /// of that name, which the player loads from there.
    Catalog,
    /// Nothing yet, but an `asset_def` of the scene declares it: an asset
    /// `flint asset resolve` is to make.
    Declared,
    /// Nothing: every path tried, as `flint check`'s hint says them.
    Missing { tried: String },
}

/// One `asset` field's value, written in a scene.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetReference {
    /// The entity it is written on (a prefab's as `<prefix>_<name>`), or
    /// `None` for a scene-level table.
    pub entity: Option<String>,
    /// The component it is a field of, or the scene table (`environment`).
    pub table: String,
    /// The field's dotted path inside it: `texture`, `layers[1].mask`.
    pub field: String,
    /// The name written.
    pub name: String,
    /// The kinds the field's schema says it may name.
    pub kinds: Vec<AssetKind>,
    pub located: Located,
}

/// Every asset a scene names (#968): each value of a field the loaded
/// schemas type `asset`, through arrays and tables with fields, in every
/// component of every entity (prefab instances expanded, as the loader
/// expands them) and in every scene-level table, each looked up as
/// [`diagnose`] looks it up. The list comes from `registry`, so a new
/// `asset` field is in it with no change here; a component or table no
/// schema declares, an empty name and an asset turned off by its `unless`
/// sibling are not. Entities in name order, then the tables in name order.
///
/// Only what the scene writes is read: an archetype's defaults are not.
/// What `flint asset resolve` reports.
pub fn asset_references(
    scene_file: &Path,
    registry: &SchemaRegistry,
    project: &Project,
) -> flint_core::Result<Vec<AssetReference>> {
    let content = vfs::read_to_string(scene_file)?;
    let mut scene = SceneFile::parse(&content).map_err(|e| {
        flint_core::FlintError::ParseError(format!("{}: {e}", scene_file.display()))
    })?;
    prefab::expand_prefabs_in(&mut scene, scene_file, project)?;
    let scene_dir = scene_file
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut lookup = Lookup {
        scene: &scene,
        project,
        scene_dir,
        to_be_made: declared_assets(&scene),
        assets: HashMap::new(),
        held: None,
    };

    let tables = scene.scene_tables();
    let mut written: Vec<(
        Option<&str>,
        &str,
        &flint_schema::ComponentSchema,
        &toml::Value,
    )> = Vec::new();
    for (name, entity) in &scene.entities {
        let mut components: Vec<(&String, &toml::Value)> = entity.components.iter().collect();
        components.sort_unstable_by_key(|(component, _)| *component);
        for (component, data) in components {
            if let Some(schema) = registry.get_component(component) {
                written.push((Some(name), component, schema, data));
            }
        }
    }
    for (name, data) in &tables {
        if let Some(schema) = registry.get_table(name) {
            written.push((None, name, schema, data));
        }
    }

    let mut found = Vec::new();
    for (entity, table, schema, data) in written {
        for reference in references(schema, data) {
            let ReferenceKind::Asset(kinds) = reference.kind else {
                continue;
            };
            let located = lookup.locate(&kinds, &reference.name);
            found.push(AssetReference {
                entity: entity.map(str::to_string),
                table: table.to_string(),
                field: reference.field,
                name: reference.name,
                kinds,
                located,
            });
        }
    }
    Ok(found)
}

/// [`diagnose_scene_in`] without the references: the entities' archetypes
/// and components against `registry`, and nothing about whether an `entity`
/// or `asset` field leads anywhere. For entities that are not a whole scene
/// (the player's chunk, whose entities name the main scene's) and for text
/// with no file to search from. `file` is what each diagnostic names.
pub fn diagnose_scene(
    scene: &SceneFile,
    file: Option<&Path>,
    registry: &SchemaRegistry,
) -> Vec<Diagnostic> {
    diagnose_entities(scene, file, registry, None)
}

fn diagnose_entities(
    scene: &SceneFile,
    file: Option<&Path>,
    registry: &SchemaRegistry,
    mut lookup: Option<&mut Lookup>,
) -> Vec<Diagnostic> {
    let mut found = Vec::new();
    diagnose_tables(scene, registry, lookup.as_deref_mut(), &mut found);
    let no_schemas = registry.component_names().is_empty() && registry.archetype_names().is_empty();
    // With no schema at all every table would be "unknown": say the one
    // thing that is wrong instead
    if !scene.entities.is_empty() && no_schemas {
        found.push(
            Diagnostic::warning(
                codes::NO_SCHEMAS,
                "no schema is loaded, so no archetype or component was checked",
            )
            .hint(
                "pass --schemas <dir>, or list the directories under [project] schemas in \
                 flint.toml",
            ),
        );
    } else if !scene.entities.is_empty() {
        let mut names: Vec<&String> = scene.entities.keys().collect();
        names.sort_unstable();
        let rules = scene_rules(registry);
        for name in names {
            diagnose_entity(
                name,
                &scene.entities[name],
                registry,
                &rules,
                lookup.as_deref_mut(),
                &mut found,
            );
        }
    }
    // A field another package gives its meaning, which `[packages]` leaves
    // out (#1581): the component loads, and nothing reads the field
    if let Some(in_use) = registry.packages() {
        found.extend(unlisted_fields(scene, in_use));
        // A field the left-out package declares too (a terrain's
        // `grass.*`, the grass package's schema part since #1863) is in no
        // schema here: its `unlisted-package` names the fix, so it isn't
        // also an `unknown-field` hinting at a schema layer
        found.retain(|d| {
            d.code != codes::UNKNOWN_FIELD
                || !matches!((&d.component, &d.field), (Some(c), Some(f))
                    if in_use
                        .left_out_owner(flint_core::package::Kind::Field, &format!("{c}.{f}"))
                        .is_some())
        });
    }
    // A field a package the engine doesn't carry gives its meaning (#2175:
    // music's `chart`, which rhythm judges from its own repository)
    found.extend(outside_fields(scene, registry));
    // A loop of parents needs the whole scene to see, and no schema
    if lookup.is_some() {
        found.extend(parent_cycles(scene));
        // So does which entity a component read on one is read on (a
        // package's `one` rule: first-person's player)
        found.extend(second_readers(scene, registry));
    }
    if let Some(file) = file {
        for d in &mut found {
            d.file = Some(file.to_path_buf());
        }
    }
    found
}

/// Each field an entity writes whose schema names a package the engine
/// doesn't carry (`package = "rhythm"` on music's `music_session.chart`,
/// #2175), when the build doesn't bring that package in from its source:
/// an `unlisted-package` error a field, on the first entity by name that
/// writes it, naming the package, where it lives (the kernel's `[outside]`)
/// and the `[packages]` line to write. A package the registry's list has
/// on (fetched and listed) says nothing; one the kernel doesn't name is no
/// outside package, and its field is held to the schema alone.
pub fn outside_fields(scene: &SceneFile, registry: &SchemaRegistry) -> Vec<Diagnostic> {
    let mut found = Vec::new();
    if registry.outside().is_empty() {
        return found;
    }
    // (component, field) -> (package, entities writing it), in name order
    let mut uses: std::collections::BTreeMap<(String, String), (String, Vec<&str>)> =
        Default::default();
    let mut names: Vec<&String> = scene.entities.keys().collect();
    names.sort_unstable();
    for name in names {
        for (component, data) in &scene.entities[name].components {
            let (Some(table), Some(schema)) = (data.as_table(), registry.get_component(component))
            else {
                continue;
            };
            for field in table.keys() {
                let Some(package) = schema.get_field(field).and_then(|f| f.package.as_deref())
                else {
                    continue;
                };
                if !registry.outside().contains_key(package)
                    || registry
                        .packages()
                        .is_some_and(|in_use| in_use.on.contains(package))
                {
                    continue;
                }
                uses.entry((component.clone(), field.clone()))
                    .or_insert_with(|| (package.to_string(), Vec::new()))
                    .1
                    .push(name.as_str());
            }
        }
    }
    for ((component, field), (package, entities)) in uses {
        let at = &registry.outside()[&package];
        let others = match entities.len() {
            1 => String::new(),
            2 => " (1 other entity too)".to_string(),
            n => format!(" ({} other entities too)", n - 1),
        };
        let manifest = registry
            .packages()
            .map(|in_use| project::shown(&in_use.manifest))
            .unwrap_or_else(|| "flint.toml".to_string());
        found.push(
            Diagnostic::error(
                codes::UNLISTED_PACKAGE,
                format!(
                    "the field `{component}.{field}` is read by the `{package}` package, which \
                     this engine doesn't carry: it lives at {}{others}",
                    at.git
                ),
            )
            .hint(format!(
                "add `{}` under [packages] in {manifest}, then run `flint build`",
                at.line(&package)
            ))
            .entity(entities[0])
            .component(component.as_str())
            .field(field.as_str()),
        );
    }
    found
}

/// Each field an entity writes that a package `in_use` leaves out provides
/// (`[provides] fields`, #1581): `music_session.chart` is rhythm's, though
/// `music_session` is music's, so a scene judged against a chart in a game
/// that lists music alone is told the line to add. An `unlisted-package`
/// error a written field, entities and components in name order;
/// [`InUse::name_unlisted`](flint_core::package::InUse::name_unlisted)
/// makes it one a file and field. Only what the scene writes counts: a
/// schema's default is no use of the field.
pub fn unlisted_fields(scene: &SceneFile, in_use: &flint_core::package::InUse) -> Vec<Diagnostic> {
    use flint_core::package::Kind;
    let mut found = Vec::new();
    if !in_use
        .left_out
        .iter()
        .any(|p| !p.provides.of(Kind::Field).is_empty())
    {
        return found;
    }
    let mut names: Vec<&String> = scene.entities.keys().collect();
    names.sort_unstable();
    for name in names {
        let mut components: Vec<(&String, &toml::Value)> =
            scene.entities[name].components.iter().collect();
        components.sort_unstable_by_key(|(component, _)| *component);
        for (component, data) in components {
            let Some(table) = data.as_table() else {
                continue;
            };
            let mut fields: Vec<&String> = table.keys().collect();
            fields.sort_unstable();
            // A family of keys (`terrain.grass.*`, #1896) is one use an
            // entity: said once, at the first key written
            let mut said: Vec<&str> = Vec::new();
            for field in fields {
                let item = format!("{component}.{field}");
                let Some(package) = in_use.left_out_owner(Kind::Field, &item) else {
                    continue;
                };
                let Some(entry) = package.provides.entry_for(Kind::Field, &item) else {
                    continue;
                };
                if said.contains(&entry) {
                    continue;
                }
                said.push(entry);
                found.push(
                    in_use
                        .unlisted(Kind::Field, entry, &package.name)
                        .entity(name.as_str())
                        .component(component.as_str())
                        .field(field.as_str()),
                );
            }
        }
    }
    // A field of a scene table a left-out package gives its meaning (#1915:
    // invert's `[post_process.styles.invert]`), once an entry
    let tables = scene.scene_tables();
    for package in &in_use.left_out {
        for entry in package.provides.of(Kind::Field) {
            let Some((table, field)) = flint_core::package::field_of(entry) else {
                continue;
            };
            if flint_core::package::table_writes_field(entry, &tables) {
                found.push(
                    in_use
                        .unlisted(Kind::Field, entry, &package.name)
                        .table(table)
                        .field(field.trim_end_matches(".*")),
                );
            }
        }
    }
    found
}

/// Every loop the scene's `parent`s close (#680), once each: `parent =
/// "lamp"` on `lamp`, or `cart` under `wheel` under `cart`. The loader
/// refuses the first link that closes one (`FlintWorld::set_parent`), which
/// link that is depends on the order the entities load in, so the
/// diagnostic is put on the loop's first entity by name and its chain
/// starts there: the same words every run.
fn parent_cycles(scene: &SceneFile) -> Vec<Diagnostic> {
    let mut names: Vec<&str> = scene.entities.keys().map(String::as_str).collect();
    names.sort_unstable();
    let parent_of = |name: &str| {
        scene
            .entities
            .get(name)
            .and_then(|e| e.parent.as_deref())
            .filter(|p| scene.entities.contains_key(*p))
    };
    let mut done: HashSet<&str> = HashSet::new();
    let mut found = Vec::new();
    for &start in &names {
        // Up from `start` until a name walked before: in this walk, a loop;
        // in an earlier one, nothing new
        let mut path: Vec<&str> = Vec::new();
        let mut at = Some(start);
        while let Some(name) = at {
            if done.contains(name) {
                break;
            }
            if let Some(i) = path.iter().position(|n| *n == name) {
                let ring = &path[i..];
                let first = (0..ring.len()).min_by_key(|&k| ring[k]).unwrap_or(0);
                let mut chain: Vec<&str> = ring[first..]
                    .iter()
                    .chain(&ring[..first])
                    .copied()
                    .collect();
                let entity = chain[0];
                let message = if chain.len() == 1 {
                    format!("`{entity}` is its own parent, so the scene does not load")
                } else {
                    chain.push(entity);
                    format!(
                        "the parents loop: {}, each the child of the next, so the scene does \
                         not load",
                        chain.join(" -> ")
                    )
                };
                found.push(
                    Diagnostic::error(codes::PARENT_CYCLE, message)
                        .entity(entity)
                        .field("parent")
                        .hint(if ring.len() == 1 {
                            format!("remove `parent = \"{entity}\"` from `{entity}`")
                        } else {
                            "remove or change the `parent` of one of them".to_string()
                        }),
                );
                break;
            }
            path.push(name);
            at = parent_of(name);
        }
        done.extend(path);
    }
    found
}

/// The components whose own schemas give the scene pass rules
/// (`[component.<name>.scene]`, #1688), in name order: a package says what
/// is wrong with a scene's use of its components, and the pass knows the
/// kinds of rule and no component. A left-out package brings no schemas,
/// so no rules; a component of a package the host was built without is
/// that package's one line ([`SchemaRegistry::built_without`]).
fn scene_rules(registry: &SchemaRegistry) -> Vec<(&str, &SceneRules)> {
    let mut rules = registry.scene_rules();
    rules.retain(|(component, _)| {
        !registry
            .built_without()
            .iter()
            .any(|without| without.components.iter().any(|c| c == component))
    });
    rules
}

/// Whether `entity` carries `component`: written, or listed by its
/// archetype.
fn carries(
    entity: &EntityDef,
    archetype: Option<&flint_schema::ArchetypeSchema>,
    component: &str,
) -> bool {
    entity.components.contains_key(component)
        || archetype.is_some_and(|a| a.components.iter().any(|c| c == component))
}

/// A `one` rule's said (#1212's `second-player`, first-person's since
/// #1688): one entity a scene reads the component, the first by name that
/// carries it, written or from its archetype, and every other one's is never
/// read. Said on each of those, naming the one read, at its code's listed
/// severity.
fn second_readers(scene: &SceneFile, registry: &SchemaRegistry) -> Vec<Diagnostic> {
    let mut names: Vec<&str> = scene.entities.keys().map(String::as_str).collect();
    names.sort_unstable();
    let mut found = Vec::new();
    for (component, rules) in scene_rules(registry) {
        let Some(one) = &rules.one else {
            continue;
        };
        let Some((code, severity)) = one.listed() else {
            continue;
        };
        let carrying: Vec<&str> = names
            .iter()
            .copied()
            .filter(|name| {
                let entity = &scene.entities[*name];
                let archetype = entity
                    .archetype
                    .as_deref()
                    .and_then(|a| registry.get_archetype(a));
                carries(entity, archetype, component)
            })
            .collect();
        let Some((first, others)) = carrying.split_first() else {
            continue;
        };
        let words =
            |text: &str, other: &str| text.replace("{first}", first).replace("{entity}", other);
        found.extend(others.iter().map(|&other| {
            Diagnostic::new(severity, code, words(&one.message, other))
                .entity(other)
                .component(component)
                .hint_opt(one.hint.as_deref().map(|hint| words(hint, other)))
        }));
    }
    found
}

/// What to do about a table named after a kind of light: nothing reads it,
/// and until #681 nothing said so.
fn light_table_hint(component: &str) -> Option<String> {
    let kind = component.strip_suffix("_light")?;
    ["directional", "point", "spot"].contains(&kind).then(|| {
        format!(
            "no system reads a `{component}` table: a light is a `light` component with \
             type = \"{kind}\" (`flint schema light` lists its fields)"
        )
    })
}

/// The scene-level tables against the `[table.<name>]` schemas (#686), in
/// name order: one no schema declares is `unknown-table` (a warning: nothing
/// reads it, and the scene plays as if it were not written), a declared one
/// is checked field by field, and its `entity` and `asset` fields are looked
/// up as a component's are.
///
/// With **no** table schema loaded nothing is said: a schema directory from
/// before the kind existed declares none, and every `[camera]` would be
/// unknown. One of flint-scene's own tables ([`SceneFile::TYPED_TABLES`])
/// with no schema is passed over for the same reason: the engine reads it
/// whatever the schemas say.
fn diagnose_tables(
    scene: &SceneFile,
    registry: &SchemaRegistry,
    mut lookup: Option<&mut Lookup>,
    found: &mut Vec<Diagnostic>,
) {
    if registry.table_names().is_empty() {
        return;
    }
    for (name, data) in &scene.scene_tables() {
        let Some(schema) = registry.get_table(name) else {
            if SceneFile::TYPED_TABLES.contains(&name.as_str()) {
                continue;
            }
            found.push(
                Diagnostic::warning(
                    codes::UNKNOWN_TABLE,
                    format!("no scene table named `{name}`, so nothing reads it"),
                )
                .table(name.clone())
                .hint(
                    diagnostic::did_you_mean(name, registry.table_names()).unwrap_or_else(|| {
                        format!(
                            "a table a game adds is declared in its schema layer, as \
                             `[table.{name}]` in scene/{name}.toml; `flint schema --list` \
                             names the ones loaded"
                        )
                    }),
                ),
            );
            continue;
        };
        found.extend(validate_table(schema, data));
        if name == "post_process" {
            found.extend(post_range_warnings(data));
        }
        let Some(lookup) = lookup.as_deref_mut() else {
            continue;
        };
        for reference in references(schema, data) {
            if let Some(d) = lookup.unresolved(&reference) {
                found.push(d.table(name.clone()).field(reference.field));
            }
        }
    }
}

/// `post-range` (#741): each built-in effect key of a `[post_process]` whose
/// value lies outside what its effect is tuned for
/// ([`flint_schema::post_effects`]). A warning, as a style value past its
/// range is (#355): the value still draws.
fn post_range_warnings(data: &toml::Value) -> Vec<Diagnostic> {
    let Some(table) = data.as_table() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for (key, value) in table {
        let Some(param) = flint_schema::post_effects::param(key) else {
            continue;
        };
        if let Some(message) = param.range_error(value) {
            found.push(
                Diagnostic::warning(codes::POST_RANGE, message)
                    .table("post_process")
                    .field(key.clone())
                    .hint(format!(
                        "{}: {}; `flint render --list-effects` lists every key and its range",
                        param.label, param.help
                    )),
            );
        }
    }
    found
}

/// What a reference is looked up in: the scene's entities, and the project's
/// asset search from the scene's directory. One search a (kinds, name), so
/// a thousand trees are one look for `oak`.
struct Lookup<'a> {
    scene: &'a SceneFile,
    project: &'a Project,
    scene_dir: &'a Path,
    /// The `name` of every `asset_def` in the scene: assets it declares
    /// and `flint asset resolve` makes, so no file need be there yet.
    to_be_made: HashSet<&'a str>,
    /// Each (kinds, name) searched for: the file found, or every path tried.
    assets: HashMap<(Vec<AssetKind>, String), Result<PathBuf, String>>,
    /// The project's asset catalog and store, read the first time a model
    /// or texture is not found as a file (`None` inside: there is none).
    held: Option<Option<HeldAssets>>,
}

impl Lookup<'_> {
    /// The hint for an entity name that is no entity of the scene.
    fn unknown_entity_hint(&self, name: &str) -> String {
        // A prefab's entity under the name its template gave it
        let suffix = format!("_{name}");
        let mut expanded: Vec<&String> = self
            .scene
            .entities
            .keys()
            .filter(|entity| entity.ends_with(&suffix))
            .collect();
        expanded.sort_unstable();
        diagnostic::did_you_mean(name, self.scene.entities.keys().map(String::as_str))
            .or_else(|| {
                expanded.first().map(|entity| {
                    format!(
                        "did you mean `{entity}`? A prefab's entities are named \
                         `<prefix>_<name>`: `${{PREFIX}}_{name}` inside the prefab"
                    )
                })
            })
            .unwrap_or_else(|| {
                "it names an entity of this scene (a prefab's are `<prefix>_<name>`); leave it \
                 \"\" when a script fills it at run time"
                    .to_string()
            })
    }

    /// The diagnostic for `reference` when it leads nowhere, without its
    /// place (the caller names the entity and component, or the table).
    fn unresolved(&mut self, reference: &flint_schema::Reference) -> Option<Diagnostic> {
        match &reference.kind {
            ReferenceKind::Entity => {
                if self.scene.entities.contains_key(&reference.name) {
                    return None;
                }
                Some(
                    Diagnostic::error(
                        codes::UNKNOWN_ENTITY,
                        format!("no entity named `{}`", reference.name),
                    )
                    .hint(self.unknown_entity_hint(&reference.name)),
                )
            }
            ReferenceKind::Asset(kinds) => {
                let tried = self.missing_asset(kinds, &reference.name)?;
                Some(
                    Diagnostic::error(
                        codes::MISSING_ASSET,
                        format!("{} '{}' not found", asset_noun(kinds), reference.name),
                    )
                    .hint(with_builtins(
                        &reference.name,
                        &reference.builtins,
                        tried,
                    )),
                )
            }
        }
    }

    /// `None` when a file of one of `kinds` is found for `name`, an
    /// `asset_def` of the scene declares it, or (for a model or a texture,
    /// as the player asks) the project's asset catalog holds it; otherwise
    /// every path tried, as the hint.
    fn missing_asset(&mut self, kinds: &[AssetKind], name: &str) -> Option<String> {
        match self.locate(kinds, name) {
            Located::Missing { tried } => Some(tried),
            _ => None,
        }
    }

    /// Where `name` is found for a field of `kinds`, asked as the loader
    /// asks: a file the project's search finds for one of the kinds (a
    /// particle effect or a sequence by the name its file states), then,
    /// for a model or a texture, the project's asset catalog, then an
    /// `asset_def` of the scene that declares it.
    fn locate(&mut self, kinds: &[AssetKind], name: &str) -> Located {
        let (project, scene_dir) = (self.project, self.scene_dir);
        let searched = self
            .assets
            .entry((kinds.to_vec(), name.to_string()))
            .or_insert_with(|| {
                let mut tried = Vec::new();
                for kind in kinds {
                    let resolution = project.explain_registered(*kind, name, scene_dir);
                    if let Some(found) = resolution.found {
                        return Ok(found);
                    }
                    tried.extend(resolution.tried.iter().map(|path| project::shown(path)));
                }
                Err(format!("tried {}", tried.join(", ")))
            })
            .clone();
        let tried = match searched {
            Ok(path) => return Located::File(path),
            Err(tried) => tried,
        };
        let catalogued = kinds.iter().any(|kind| CATALOGUED.contains(kind));
        if catalogued && self.catalog().is_some_and(|held| held.holds(name)) {
            return Located::Catalog;
        }
        if self.to_be_made.contains(name) {
            return Located::Declared;
        }
        Located::Missing {
            tried: if catalogued {
                format!("{tried}; the asset catalog ({CATALOG_DIR}/) holds no such name either")
            } else {
                tried
            },
        }
    }

    /// The project's catalog and store, read once.
    fn catalog(&mut self) -> Option<&HeldAssets> {
        let project = self.project;
        self.held
            .get_or_insert_with(|| HeldAssets::of(project))
            .as_ref()
    }
}

/// A miss's hint for a field that also takes names with no file (#1063):
/// the nearest of them, then all of them, then the paths tried.
fn with_builtins(name: &str, builtins: &[String], tried: String) -> String {
    if builtins.is_empty() {
        return tried;
    }
    let listed = format!("built in: {}; {tried}", builtins.join(", "));
    match diagnostic::did_you_mean(name, builtins.iter().map(String::as_str)) {
        Some(nearest) => format!("{nearest} {listed}"),
        None => listed,
    }
}

/// `model 'barrel'`, or `texture or procgen spec 'wall'` for a field that
/// takes either.
fn asset_noun(kinds: &[AssetKind]) -> String {
    let nouns: Vec<&str> = kinds.iter().map(|kind| kind.info().noun).collect();
    nouns.join(" or ")
}

/// A `needs` rule's `needs-component` (#804; physics' `collider` with no
/// `rigidbody` since #1688): the entity carries the rule's component,
/// written or from its archetype, and neither the one it needs nor any that
/// stands in for it (`unless`: a terrain or a spline mesh makes its own
/// trimesh). The package that reads it says the same once the game runs
/// (`flint_physics`' `report_lone_colliders`, #685); this says it before. A
/// warning, as the player's is: a script may add the other later.
fn unmet_needs(
    entity: &EntityDef,
    archetype: Option<&flint_schema::ArchetypeSchema>,
    rules: &[(&str, &SceneRules)],
) -> Vec<Diagnostic> {
    let has = |component: &str| carries(entity, archetype, component);
    let mut found = Vec::new();
    for &(component, rules) in rules {
        if !has(component) {
            continue;
        }
        for need in &rules.needs {
            if has(&need.component) || need.unless.iter().any(|c| has(c)) {
                continue;
            }
            found.push(
                Diagnostic::warning(codes::NEEDS_COMPONENT, need.message.clone())
                    .component(component)
                    .hint_opt(need.hint.clone()),
            );
        }
    }
    found
}

/// `bad-enum-value` (#1220): a value of a field a component's rules say
/// names a collision layer (`layers`: physics' `collider.layer`, and each
/// entry of its `mask`) that is neither `default` nor one of the project's
/// `[project.physics] layers`, written or from the archetype. The package
/// says the same once the game runs (`flint_physics`' `groups_of`, #729), in
/// the same words (`flint_core::collision_layers::unknown_layer`); this says
/// it before. A value that is no string is the schema's `bad-type`, not
/// this.
fn unknown_layers(
    entity: &EntityDef,
    archetype: Option<&flint_schema::ArchetypeSchema>,
    rules: &[(&str, &SceneRules)],
    project: &Project,
) -> Vec<Diagnostic> {
    use flint_core::collision_layers::{layer_names, unknown_layer, LayerUse};
    let names = layer_names(&project.physics_layers);
    let known = |name: &str| names.contains(&name);
    let mut found = Vec::new();
    for &(component, rules) in rules {
        if rules.layers.is_empty() || !carries(entity, archetype, component) {
            continue;
        }
        for key in &rules.layers {
            let value = entity
                .components
                .get(component)
                .and_then(|data| data.get(key.as_str()))
                .or_else(|| archetype.and_then(|a| a.get_default(component, key)));
            match value {
                Some(toml::Value::String(layer)) if !known(layer) => found.push(
                    unknown_layer(layer, &names, LayerUse::Layer)
                        .component(component)
                        .field(key.as_str()),
                ),
                Some(toml::Value::Array(entries)) => {
                    for (i, entry) in entries.iter().enumerate() {
                        if let Some(layer) = entry.as_str().filter(|layer| !known(layer)) {
                            found.push(
                                unknown_layer(layer, &names, LayerUse::Mask)
                                    .component(component)
                                    .field(format!("{key}[{i}]")),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }
    found
}

fn diagnose_entity(
    name: &str,
    entity: &EntityDef,
    registry: &SchemaRegistry,
    rules: &[(&str, &SceneRules)],
    mut lookup: Option<&mut Lookup>,
    found: &mut Vec<Diagnostic>,
) {
    let archetype = entity.archetype.as_deref().and_then(|archetype| {
        let schema = registry.get_archetype(archetype);
        if schema.is_none() {
            found.push(
                Diagnostic::error(
                    codes::UNKNOWN_ARCHETYPE,
                    format!("no archetype named `{archetype}`, so the entity gets no defaults"),
                )
                .entity(name)
                .field("archetype")
                .hint(
                    diagnostic::did_you_mean(archetype, registry.archetype_names()).unwrap_or_else(
                        || {
                            "an archetype is declared in a schema directory's archetypes/*.toml; \
                             `flint schema --list` names the ones loaded"
                                .to_string()
                        },
                    ),
                ),
            );
        }
        schema
    });

    if let (Some(lookup), Some(parent)) = (lookup.as_deref(), entity.parent.as_deref()) {
        if !lookup.scene.entities.contains_key(parent) {
            found.push(
                Diagnostic::error(
                    codes::UNKNOWN_ENTITY,
                    format!("no entity named `{parent}`, so the scene does not load"),
                )
                .entity(name)
                .field("parent")
                .hint(lookup.unknown_entity_hint(parent)),
            );
        }
    }

    // What the entity's components' own schemas say of their use (#1688)
    let needs = unmet_needs(entity, archetype, rules);
    found.extend(needs.into_iter().map(|d| d.entity(name)));
    // The layers are the project's, so a pass with no project (a chunk's)
    // leaves them to the game
    if let Some(lookup) = lookup.as_deref() {
        let layers = unknown_layers(entity, archetype, rules, lookup.project);
        found.extend(layers.into_iter().map(|d| d.entity(name)));
    }

    let mut components: Vec<(&String, &toml::Value)> = entity.components.iter().collect();
    components.sort_unstable_by_key(|(component, _)| *component);
    for (component, data) in components {
        let Some(schema) = registry.get_component(component) else {
            found.push(
                Diagnostic::error(
                    codes::UNKNOWN_COMPONENT,
                    format!("no component named `{component}`, so nothing checks it"),
                )
                .entity(name)
                .component(component.clone())
                .hint(
                    light_table_hint(component)
                        .or_else(|| diagnostic::did_you_mean(component, registry.component_names()))
                        .unwrap_or_else(|| {
                            format!(
                                "a component a game adds is declared in its schema layer, \
                                 as components/{component}.toml"
                            )
                        }),
                ),
            );
            continue;
        };
        for d in validate_component(schema, data) {
            // A required field that the archetype's defaults or the schema's
            // own default supplies is there once the scene is loaded
            let supplied = d.code == codes::MISSING_FIELD
                && d.field.as_deref().is_some_and(|field| {
                    archetype.is_some_and(|a| a.get_default(component, field).is_some())
                        || schema.get_field(field).is_some_and(|f| f.default.is_some())
                });
            if !supplied {
                found.push(d.entity(name));
            }
        }
        let Some(lookup) = lookup.as_deref_mut() else {
            continue;
        };
        for reference in references(schema, data) {
            if let Some(d) = lookup.unresolved(&reference) {
                found.push(
                    d.entity(name)
                        .component(component.clone())
                        .field(reference.field),
                );
            }
        }
        // The tip is found among this entity's children: one that is
        // somewhere else in the scene is never reached
        if component == flint_core::components::IK_TWO_BONE {
            let tip = data.get("tip").and_then(|v| v.as_str()).unwrap_or("");
            let elsewhere = lookup
                .scene
                .entities
                .get(tip)
                .is_some_and(|t| t.parent.as_deref() != Some(name));
            if elsewhere {
                found.push(
                    Diagnostic::error(
                        codes::NOT_A_CHILD,
                        format!(
                            "`{tip}` is not a child of this entity, so the chain is never solved"
                        ),
                    )
                    .entity(name)
                    .component(component.clone())
                    .field("tip")
                    .hint(format!("give `{tip}` parent = \"{name}\"")),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_core::vfs::MemorySource;
    use flint_core::Severity;
    use std::sync::Arc;

    const SCHEMAS: &[(&str, &str)] = &[
        (
            "schemas/components/light.toml",
            r#"
[component.light]
description = "A light"

[component.light.fields]
type = { type = "enum", values = ["point", "spot", "directional"], default = "point" }
intensity = { type = "f32", default = 1.0, min = 0.0 }
"#,
        ),
        (
            "schemas/components/door.toml",
            r#"
[component.door]
[component.door.fields]
style = { type = "enum", values = ["hinged", "sliding"], required = true }
locked = { type = "bool", default = false }
"#,
        ),
        (
            "schemas/components/transform.toml",
            r#"
[component.transform]
[component.transform.fields]
position = { type = "vec3", default = [0, 0, 0] }
"#,
        ),
        (
            "schemas/archetypes/door.toml",
            r#"
[archetype.door]
components = ["transform", "door"]

[archetype.door.defaults.door]
style = "hinged"
"#,
        ),
        // The scene-level tables (#686): one of the engine's, with a nested
        // table and an asset field, and one of a game's
        (
            "schemas/scene/environment.toml",
            r#"
[table.environment]
description = "The sky and the ambient light"

[table.environment.fields]
skybox = { type = "asset", kind = "files" }
shadows = "bool"
fog = { type = "table", fields = { density = { type = "f32", min = 0.0 } } }
"#,
        ),
        (
            "game/schemas/scene/weather.toml",
            r#"
[table.weather]
description = "What the sky is doing"

[table.weather.fields]
rain = { type = "f32", min = 0.0, max = 1.0, default = 0.0 }
wind = "vec3"
kind = { type = "enum", values = ["clear", "storm"], required = true }
watcher = "entity"
"#,
        ),
        // A game's own layer: a component the engine has never heard of
        (
            "game/schemas/components/loot.toml",
            r#"
[component.loot]
[component.loot.fields]
gold = { type = "i32", default = 0 }
"#,
        ),
    ];

    /// Physics' and first-person's own schema files, whose
    /// `[component.<name>.scene]` rules the pass runs (#1688): what these
    /// tests hold is the packages' words, which their runtime halves say
    /// too.
    const COLLIDER: (&str, &str) = (
        "schemas/components/collider.toml",
        include_str!("../../../packages/physics/schemas/components/collider.toml"),
    );
    const CHARACTER_CONTROLLER: (&str, &str) = (
        "schemas/components/character_controller.toml",
        include_str!("../../../packages/first-person/schemas/components/character_controller.toml"),
    );

    /// Run `body` over the test schemas plus `files`, with the registry of
    /// both schema directories and the project found from the scenes folder.
    fn with_scene<T>(
        files: &[(&str, &str)],
        body: impl FnOnce(&SchemaRegistry, &Project) -> T,
    ) -> T {
        let mut source = MemorySource::new();
        for (path, text) in SCHEMAS.iter().chain(files) {
            source.insert(*path, *text);
        }
        vfs::scoped(Arc::new(source), || {
            let registry =
                SchemaRegistry::load_from_directories(&["schemas", "game/schemas"]).unwrap();
            let project = Project::for_scene(Path::new("scenes/a.scene.toml"));
            body(&registry, &project)
        })
    }

    fn found_in(scene: &str) -> Vec<Diagnostic> {
        with_scene(&[("scenes/a.scene.toml", scene)], |registry, project| {
            diagnose(Path::new("scenes/a.scene.toml"), registry, project)
        })
    }

    /// The ticket's first two boxes at once: a misspelled field, component,
    /// archetype and enum value in one scene are all reported, each naming
    /// its entity, component and field, with a suggestion.
    #[test]
    fn every_mistake_in_a_scene_is_reported_in_one_pass() {
        let found = found_in(
            r#"
[scene]
name = "Broken"

[entities.lamp.lihgt]
intensity = 2.0

[entities.sun.light]
type = "directonal"
intensty = 3.0

[entities.gate]
archetype = "dooor"
[entities.gate.door]
style = "hinged"
locked = "no"
"#,
        );
        let said: Vec<String> = found.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            said,
            [
                "error[unknown-archetype] entity 'gate' field 'archetype': no archetype named \
                 `dooor`, so the entity gets no defaults",
                "error[bad-type] entity 'gate' door.locked: expected bool, got string",
                "error[unknown-component] entity 'lamp' component 'lihgt': no component named \
                 `lihgt`, so nothing checks it",
                "warning[unknown-field] entity 'sun' light.intensty: `light` has no field \
                 `intensty`",
                "error[bad-enum-value] entity 'sun' light.type: \"directonal\" is not a value \
                 of `type`",
            ]
        );
        let hints: Vec<&str> = found
            .iter()
            .map(|d| d.hint.as_deref().unwrap_or(""))
            .collect();
        assert_eq!(
            hints,
            [
                "did you mean `door`?",
                "",
                "did you mean `light`?",
                "did you mean `intensity`?",
                "did you mean `directional`? allowed values: directional, point, spot",
            ]
        );
        assert!(found
            .iter()
            .all(|d| d.file.as_deref() == Some(Path::new("scenes/a.scene.toml"))));
    }

    /// #686, the first Done-when box: a misspelled top-level table is said,
    /// with the table it most likely is, and a table nothing declares says
    /// where a game declares one. Warnings: the scene plays without them.
    #[test]
    fn an_unknown_top_level_table_warns_with_a_suggestion() {
        let found = found_in(
            r#"
[scene]
name = "Typo"

[enviroment]
shadows = false

[inventory]
slots = 4
"#,
        );
        let said: Vec<String> = found.iter().map(|d| d.one_line()).collect();
        assert_eq!(
            said,
            [
                "scenes/a.scene.toml: warning[unknown-table] 5:2 [enviroment]: no scene table \
                 named `enviroment`, so nothing reads it (did you mean `environment`?)",
                "scenes/a.scene.toml: warning[unknown-table] 8:2 [inventory]: no scene table named \
                 `inventory`, so nothing reads it (a table a game adds is declared in its \
                 schema layer, as `[table.inventory]` in scene/inventory.toml; `flint schema \
                 --list` names the ones loaded)",
            ]
        );
        assert!(found.iter().all(|d| d.severity == Severity::Warning));
        assert_eq!(found[0].table.as_deref(), Some("enviroment"));
        assert_eq!(found[0].entity, None);

        // --strict, and `[project] strict = true`, make it an error, as
        // they do an unknown field
        let mut strict = found.clone();
        diagnostic::promote_strict(&mut strict);
        assert!(strict.iter().all(Diagnostic::is_error));
    }

    /// A declared table is checked like a component: every field, nested
    /// ones and references included, in one pass, naming the table.
    #[test]
    fn a_declared_table_is_checked_field_by_field() {
        let found = found_in(
            r#"
[scene]
name = "Storm"

[environment]
shadws = false
skybox = "skies/none.hdr"
fog = { density = -1.0, colour = [1, 1, 1] }

[weather]
rain = "lots"
wind = [1.0, 0.0]
watcher = "nobody"

[entities.rock.transform]
position = [0, 0, 0]
"#,
        );
        let said: Vec<String> = found.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            said,
            [
                // Each at its key (#1061): inside an inline table too, and a
                // missing field at its table's header
                "warning[unknown-field] 8:25 [environment] fog.colour: `environment.fog` has no \
                 field `colour`",
                "error[out-of-range] 8:9 [environment] fog.density: -1 is below the minimum 0",
                "warning[unknown-field] 6:1 [environment] shadws: `environment` has no field \
                 `shadws`",
                "error[missing-asset] 7:1 [environment] skybox: file 'skies/none.hdr' not found",
                "error[missing-field] 10:2 [weather] kind: required field `kind` is missing",
                "error[bad-type] 11:1 [weather] rain: expected f32, got string",
                "error[bad-type] 12:1 [weather] wind: a vec3 is 3 numbers, got 2",
                "error[unknown-entity] 13:1 [weather] watcher: no entity named `nobody`",
            ]
        );
        assert_eq!(found[2].hint.as_deref(), Some("did you mean `shadows`?"));
        assert!(found.iter().all(|d| d.component.is_none()
            && d.file.as_deref() == Some(Path::new("scenes/a.scene.toml"))));
    }

    /// #1061: a typed table that doesn't fit its type refuses the parse,
    /// and the pass still runs. A table with a schema is named by field
    /// (`bad-type`, with why the load is refused); one with none to name it
    /// keeps serde's message, as `toml-parse` on the table, placed at its
    /// header. The entities are checked as ever.
    #[test]
    fn a_wrong_type_in_a_typed_table_is_named_and_the_rest_checked() {
        let found = found_in(
            "[scene]\nname = \"s\"\n\n[environment]\nshadows = \"no\"\n\n\
             [camera]\nfov = \"wide\"\n\n[entities.rock.lihgt]\n",
        );
        let said: Vec<String> = found.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            said,
            [
                "error[bad-type] 5:1 [environment] shadows: expected bool, got string",
                "error[unknown-component] entity 'rock' component 'lihgt': no component named \
                 `lihgt`, so nothing checks it",
                "error[toml-parse] 7:2 [camera]: invalid type: string \"wide\", expected f32",
            ],
            "{found:#?}"
        );
        assert_eq!(found[0].hint.as_deref(), Some(REFUSES_THE_LOAD));
        assert_eq!(found[2].hint.as_deref(), Some(REFUSES_THE_LOAD));
    }

    /// #741: a built-in effect key past the range its effect is tuned for
    /// warns, naming the key and the range, as a style value does; a key
    /// inside it, and the table's own keys, say nothing. The effect keys
    /// are declared by their descriptors, not the schema file.
    #[test]
    fn a_post_value_past_its_range_warns() {
        let schema = "[table.post_process]\n[table.post_process.fields]\n\
                      look = { type = \"string\" }\n";
        let scene = "[scene]\nname = \"s\"\n[post_process]\nlook = \"none\"\n\
                     exposure = 1.2\nbloom_intensity = 3\nfog_color = [0.5, 0.5, 2.0]\n";
        let found = with_scene(
            &[
                ("schemas/scene/post_process.toml", schema),
                ("scenes/a.scene.toml", scene),
            ],
            |registry, project| diagnose(Path::new("scenes/a.scene.toml"), registry, project),
        );
        let said: Vec<String> = found.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            said,
            [
                "warning[post-range] 6:1 [post_process] bloom_intensity: bloom_intensity=3 is \
                 outside its range 0..1",
                "warning[post-range] 7:1 [post_process] fog_color: fog_color=[0.5, 0.5, 2.0] \
                 is outside its range 0..1",
            ]
        );
        assert!(found.iter().all(|d| !d.is_error()));
    }

    /// A table of the game's layer is known with that layer and unknown
    /// without it; a scene with tables and no entities is still checked; a
    /// registry from before the kind existed says nothing about tables.
    #[test]
    fn tables_are_known_by_the_layer_that_declares_them() {
        let scene = "[scene]\nname = \"s\"\n[weather]\nkind = \"storm\"\nrain = 0.5\n";
        assert_eq!(found_in(scene), []);
        let found = with_scene(&[("scenes/a.scene.toml", scene)], |_, project| {
            let engine_only = SchemaRegistry::load_from_directories(&["schemas"]).unwrap();
            diagnose(Path::new("scenes/a.scene.toml"), &engine_only, project)
        });
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].code, codes::UNKNOWN_TABLE);

        let mut components_only = SchemaRegistry::new();
        components_only
            .load_component_string("[component.loot]\n")
            .unwrap();
        let parsed = SceneFile::parse(scene).unwrap();
        assert_eq!(diagnose_scene(&parsed, None, &components_only), []);
    }

    /// One of flint-scene's own tables is checked from what the file wrote,
    /// a key serde dropped included; without that record (a scene built in
    /// code) it is passed over.
    #[test]
    fn a_typed_table_is_checked_from_what_was_written() {
        let scene = "[scene]\nname = \"s\"\n[environment]\nshadws = false\n";
        with_scene(&[], |registry, _| {
            let parsed = SceneFile::parse(scene).unwrap();
            let found = diagnose_scene(&parsed, None, registry);
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(found[0].code, codes::UNKNOWN_FIELD);
            let unrecorded: SceneFile = toml::from_str(scene).unwrap();
            assert_eq!(diagnose_scene(&unrecorded, None, registry), []);
            // [camera] has no schema here: the engine reads it all the same
            let camera = SceneFile::parse("[scene]\nname = \"s\"\n[camera]\nfov = 50.0\n").unwrap();
            assert_eq!(diagnose_scene(&camera, None, registry), []);
        });
    }

    #[test]
    fn a_clean_scene_says_nothing() {
        let found = found_in(
            r#"
[scene]
name = "Clean"

[entities.gate]
archetype = "door"
[entities.gate.door]
locked = true
[entities.gate.transform]
position = [1, 0, 2]
"#,
        );
        assert_eq!(found, [], "the archetype supplies door.style");
    }

    /// A component declared in any loaded schema directory is known: the
    /// game's layer counts as the engine's does.
    #[test]
    fn a_component_of_the_games_layer_is_known() {
        let scene = "[scene]\nname = \"s\"\n[entities.chest.loot]\ngold = 5\n";
        assert_eq!(found_in(scene), []);
        // ...and with only the engine's directory it is unknown, and the
        // hint says where to declare it
        let found = with_scene(&[("scenes/a.scene.toml", scene)], |_, project| {
            let engine_only = SchemaRegistry::load_from_directories(&["schemas"]).unwrap();
            diagnose(Path::new("scenes/a.scene.toml"), &engine_only, project)
        });
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].code, codes::UNKNOWN_COMPONENT);
        assert_eq!(found[0].severity, Severity::Error);
        assert_eq!(
            found[0].hint.as_deref(),
            Some(
                "a component a game adds is declared in its schema layer, as \
                 components/loot.toml"
            )
        );
    }

    #[test]
    fn a_missing_required_field_is_an_error_unless_the_archetype_supplies_it() {
        let found = found_in("[scene]\nname = \"s\"\n[entities.gate.door]\nlocked = true\n");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].code, codes::MISSING_FIELD);
        assert_eq!(found[0].entity.as_deref(), Some("gate"));
        assert_eq!(found[0].component.as_deref(), Some("door"));
        assert_eq!(found[0].field.as_deref(), Some("style"));
    }

    #[test]
    fn a_number_out_of_range_is_an_error() {
        let found = found_in("[scene]\nname = \"s\"\n[entities.sun.light]\nintensity = -1.0\n");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].code, codes::OUT_OF_RANGE);
        assert_eq!(found[0].message, "-1 is below the minimum 0");
    }

    #[test]
    fn a_file_that_is_not_toml_names_the_file() {
        let found = found_in("[scene]\nname = \"s\"\n[entities.lamp\n");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].code, codes::TOML_PARSE);
        assert_eq!(
            found[0].file.as_deref(),
            Some(Path::new("scenes/a.scene.toml"))
        );
        assert!(found[0].message.contains("line 3"), "{}", found[0].message);
        assert!(
            found[0]
                .one_line()
                .starts_with("scenes/a.scene.toml: error[toml-parse]: "),
            "{}",
            found[0].one_line()
        );
    }

    #[test]
    fn a_file_that_is_not_there_is_a_diagnostic() {
        let found = with_scene(&[], |registry, project| {
            diagnose(Path::new("scenes/gone.scene.toml"), registry, project)
        });
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].code, codes::FILE_UNREADABLE);
        assert_eq!(
            found[0].file.as_deref(),
            Some(Path::new("scenes/gone.scene.toml"))
        );
    }

    /// The loader's own error names the file as well (the ticket's fourth
    /// box): the TOML parser's message has only a line and a column.
    #[test]
    fn the_loaders_parse_error_names_the_file() {
        let scene = "[scene]\nname = \"s\"\n[entities.lamp\n";
        with_scene(&[("scenes/a.scene.toml", scene)], |registry, _| {
            let err = crate::load_scene("scenes/a.scene.toml", registry)
                .err()
                .expect("not TOML")
                .to_string();
            assert!(
                err.starts_with(
                    "TOML parse error: scenes/a.scene.toml: TOML parse error at line 3"
                ),
                "{err}"
            );
            // From a string there is no file to name
            let err = crate::load_scene_string(scene, registry)
                .err()
                .expect("not TOML")
                .to_string();
            assert!(
                err.starts_with("TOML parse error: TOML parse error at line 3"),
                "{err}"
            );
        });
    }

    /// A load never fails on what `diagnose_scene` finds, and hands the
    /// list back to a host that asks for it.
    #[test]
    fn a_scene_with_mistakes_still_loads_and_returns_them() {
        let scene = "[scene]\nname = \"s\"\n[entities.gate]\narchetype = \"dooor\"\n\
                     [entities.gate.lihgt]\nintensity = 1.0\n";
        with_scene(&[("scenes/a.scene.toml", scene)], |registry, _| {
            let (world, _, found) =
                crate::load_scene_diagnosed("scenes/a.scene.toml", registry).expect("loads");
            assert!(world.contains_name("gate"));
            let codes_found: Vec<&str> = found.iter().map(|d| d.code).collect();
            assert_eq!(
                codes_found,
                [codes::UNKNOWN_ARCHETYPE, codes::UNKNOWN_COMPONENT]
            );
        });
    }

    /// A prefab's entities are checked as the scene's own, under the names
    /// the loader gives them; one that can't be found doesn't stop the pass.
    #[test]
    fn prefab_entities_are_diagnosed_and_a_missing_prefab_does_not_stop_the_pass() {
        let found = with_scene(
            &[
                (
                    "scenes/a.scene.toml",
                    r#"
[scene]
name = "s"

[prefabs.one]
template = "gate"
prefix = "north"

[entities.lamp.lihgt]
intensity = 1.0
"#,
                ),
                (
                    "prefabs/gate.prefab.toml",
                    "[prefab]\nname = \"gate\"\n\n[entities.leaf.door]\nstyle = \"swinging\"\n",
                ),
            ],
            |registry, project| diagnose(Path::new("scenes/a.scene.toml"), registry, project),
        );
        let said: Vec<(&str, Option<&str>)> = found
            .iter()
            .map(|d| (d.code, d.entity.as_deref()))
            .collect();
        assert_eq!(
            said,
            [
                (codes::UNKNOWN_COMPONENT, Some("lamp")),
                (codes::BAD_ENUM_VALUE, Some("north_leaf")),
            ]
        );

        let missing = found_in(
            "[scene]\nname = \"s\"\n[prefabs.one]\ntemplate = \"nope\"\nprefix = \"n\"\n\
             [entities.lamp.lihgt]\nintensity = 1.0\n",
        );
        let codes_found: Vec<&str> = missing.iter().map(|d| d.code).collect();
        assert_eq!(codes_found, [codes::BAD_PREFAB, codes::UNKNOWN_COMPONENT]);
    }

    /// #687: an `ik_two_bone.tip` must be a child of the entity naming it,
    /// or the chain is never solved.
    #[test]
    fn an_ik_tip_that_is_not_a_child_is_an_error() {
        let ik = (
            "schemas/components/ik_two_bone.toml",
            "[component.ik_two_bone]\n[component.ik_two_bone.fields]\n\
             target = { type = \"entity\", default = \"\" }\n\
             tip = { type = \"entity\", default = \"\" }\n",
        );
        let scene = "[scene]\nname = \"s\"\n[entities.goal]\n[entities.hand]\n\
                     [entities.foot]\nparent = \"knee\"\n\
                     [entities.elbow.ik_two_bone]\ntarget = \"goal\"\ntip = \"hand\"\n\
                     [entities.knee.ik_two_bone]\ntarget = \"goal\"\ntip = \"foot\"\n";
        let found = with_scene(
            &[ik, ("scenes/a.scene.toml", scene)],
            |registry, project| diagnose(Path::new("scenes/a.scene.toml"), registry, project),
        );
        let said: Vec<String> = found.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            said,
            [
                "error[not-a-child] entity 'elbow' ik_two_bone.tip: `hand` is not a child of this \
              entity, so the chain is never solved"
            ]
        );
        assert_eq!(
            found[0].hint.as_deref(),
            Some("give `hand` parent = \"elbow\"")
        );
    }

    /// With a prefab that doesn't expand, a reference to one of its
    /// entities is not called unknown: the prefab is what is wrong.
    #[test]
    fn a_missing_prefab_is_the_one_thing_said_about_its_entities() {
        let scene = "[scene]\nname = \"s\"\n[prefabs.one]\ntemplate = \"nope\"\nprefix = \"n\"\n\
                     [entities.lid]\nparent = \"n_box\"\n";
        let found = with_scene(&[("scenes/a.scene.toml", scene)], |registry, project| {
            diagnose(Path::new("scenes/a.scene.toml"), registry, project)
        });
        let codes_found: Vec<&str> = found.iter().map(|d| d.code).collect();
        assert_eq!(codes_found, [codes::BAD_PREFAB]);
    }

    /// A table named after a kind of light is an unknown component whose
    /// hint says what a light is.
    #[test]
    fn a_stale_light_table_says_what_a_light_is() {
        for kind in ["directional", "point", "spot"] {
            let found = found_in(&format!(
                "[scene]\nname = \"s\"\n[entities.sun.{kind}_light]\nintensity = 2.0\n"
            ));
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].code, codes::UNKNOWN_COMPONENT);
            let hint = found[0].hint.as_deref().unwrap();
            assert!(hint.contains("a `light` component"), "{hint}");
            assert!(hint.contains(&format!("type = \"{kind}\"")), "{hint}");
        }
    }

    /// `[project.diagnostics] allow` (#795): what it names is left out of
    /// `diagnose` and of a load's list, kept by `diagnose_all`, and nothing
    /// else is touched.
    #[test]
    fn the_manifest_allows_a_code_at_a_field() {
        let scene = "[scene]\nname = \"s\"\n[entities.sun.light]\nintensty = 3.0\nwetness = 1.0\n";
        let manifest = "[project.diagnostics]\nallow = [\"unknown-field:light.wetness\"]\n";
        let files = [("scenes/a.scene.toml", scene), ("flint.toml", manifest)];
        let (all, allowed, loaded) = with_scene(&files, |registry, project| {
            let path = Path::new("scenes/a.scene.toml");
            let loaded = crate::load_scene_diagnosed(path, registry).unwrap().2;
            (
                diagnose_all(path, registry, project),
                diagnose(path, registry, project),
                loaded,
            )
        });
        let fields = |list: &[Diagnostic]| -> Vec<String> {
            list.iter().filter_map(|d| d.field.clone()).collect()
        };
        assert_eq!(fields(&all), ["intensty", "wetness"]);
        assert_eq!(fields(&allowed), ["intensty"]);
        assert_eq!(fields(&loaded), ["intensty"]);
    }

    #[test]
    fn strict_in_the_manifest_makes_an_unknown_field_an_error() {
        let scene = "[scene]\nname = \"s\"\n[entities.sun.light]\nintensty = 3.0\n";
        let lenient = found_in(scene);
        assert_eq!(lenient[0].severity, Severity::Warning);
        let strict = with_scene(
            &[
                ("scenes/a.scene.toml", scene),
                ("flint.toml", "[project]\nstrict = true\n"),
            ],
            |registry, project| {
                assert!(project.strict);
                diagnose(Path::new("scenes/a.scene.toml"), registry, project)
            },
        );
        assert_eq!(strict.len(), 1);
        assert_eq!(strict[0].code, codes::UNKNOWN_FIELD);
        assert_eq!(strict[0].severity, Severity::Error);
    }

    const RIG: (&str, &str) = (
        "schemas/components/rig.toml",
        r#"
[component.rig.fields]
target = { type = "entity", default = "" }
mesh = { type = "asset", kind = ["models", "specs"], unless = "runtime" }
runtime = "bool"
sound = { type = "asset", kind = "audio" }
"#,
    );

    /// The ticket's first box: an entity reference to nothing fails
    /// validation, naming the field; so does a `parent`.
    #[test]
    fn an_entity_reference_to_nothing_is_an_error_naming_the_field() {
        let scene = r#"
[scene]
name = "s"

[entities.hand]

[entities.elbow]
parent = "sholder"
[entities.elbow.rig]
target = "hnad"

[entities.wrist.rig]
target = "hand"

[entities.knee.rig]
target = ""

[entities.ankle.rig]
target = "nope"
"#;
        let found = with_scene(
            &[RIG, ("scenes/a.scene.toml", scene)],
            |registry, project| diagnose(Path::new("scenes/a.scene.toml"), registry, project),
        );
        let said: Vec<String> = found.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            said,
            [
                "error[unknown-entity] entity 'ankle' rig.target: no entity named `nope`",
                "error[unknown-entity] entity 'elbow' field 'parent': no entity named \
                 `sholder`, so the scene does not load",
                "error[unknown-entity] entity 'elbow' rig.target: no entity named `hnad`",
            ],
            "an empty reference is one a script fills, and passes"
        );
        assert!(
            found[0].hint.as_deref().unwrap().contains("leave it \"\""),
            "{:?}",
            found[0].hint
        );
        assert_eq!(found[2].hint.as_deref(), Some("did you mean `hand`?"));
        assert!(found.iter().all(Diagnostic::is_error));
    }

    /// #680: every loop of parents, once, on its first entity by name, with
    /// the chain from there; a chain hanging off a loop is not one more.
    #[test]
    fn a_loop_of_parents_is_one_error_on_its_first_entity() {
        let scene = r#"
[scene]
name = "s"

[entities.lamp]
parent = "lamp"

[entities.wheel]
parent = "cart"

[entities.cart]
parent = "hub"

[entities.hub]
parent = "wheel"

[entities.spoke]
parent = "hub"

[entities.ground]

[entities.tree]
parent = "ground"
"#;
        let found = with_scene(
            &[RIG, ("scenes/a.scene.toml", scene)],
            |registry, project| diagnose(Path::new("scenes/a.scene.toml"), registry, project),
        );
        let said: Vec<String> = found.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            said,
            [
                "error[parent-cycle] entity 'cart' field 'parent': the parents loop: \
                 cart -> hub -> wheel -> cart, each the child of the next, so the scene \
                 does not load",
                "error[parent-cycle] entity 'lamp' field 'parent': `lamp` is its own parent, \
                 so the scene does not load",
            ]
        );
        assert_eq!(
            found[1].hint.as_deref(),
            Some("remove `parent = \"lamp\"` from `lamp`")
        );
        assert!(found
            .iter()
            .all(|d| d.file.as_deref() == Some(Path::new("scenes/a.scene.toml"))));
    }

    /// A prefab's references are written `${PREFIX}_<name>` and checked
    /// after expansion, against the names the loader gives its entities.
    #[test]
    fn a_reference_inside_a_prefab_is_checked_by_its_expanded_name() {
        let found = with_scene(
            &[
                RIG,
                (
                    "scenes/a.scene.toml",
                    "[scene]\nname = \"s\"\n[prefabs.one]\ntemplate = \"arm\"\nprefix = \"left\"\n",
                ),
                (
                    "prefabs/arm.prefab.toml",
                    "[prefab]\nname = \"arm\"\n\n[entities.hand]\n\n\
                     [entities.elbow.rig]\ntarget = \"${PREFIX}_hand\"\n\n\
                     [entities.wrist.rig]\ntarget = \"hand\"\n",
                ),
            ],
            |registry, project| diagnose(Path::new("scenes/a.scene.toml"), registry, project),
        );
        let said: Vec<String> = found.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            said,
            ["error[unknown-entity] entity 'left_wrist' rig.target: no entity named `hand`"]
        );
        assert_eq!(
            found[0].hint.as_deref(),
            Some(
                "did you mean `left_hand`? A prefab's entities are named `<prefix>_<name>`: \
                 `${PREFIX}_hand` inside the prefab"
            )
        );
    }

    /// A missing asset is an error that lists every path the project's one
    /// search tried; a file anywhere on that walk, a procgen spec of the
    /// name, or `runtime = true` passes.
    #[test]
    fn a_missing_asset_is_an_error_listing_the_paths_tried() {
        let scene = r#"
[scene]
name = "s"

[entities.a.rig]
mesh = "barrel"
sound = "hit.ogg"

[entities.b.rig]
mesh = "oak"

[entities.c.rig]
mesh = "blob"
runtime = true

[entities.d.rig]
mesh = "nope"
sound = "gone.ogg"

[entities.e.rig]
mesh = "nope"
"#;
        let found = with_scene(
            &[
                RIG,
                ("flint.toml", "[project]\n"),
                ("scenes/a.scene.toml", scene),
                ("models/barrel.glb", ""),
                ("scenes/audio/hit.ogg", ""),
                (
                    "specs/tree.procgen.toml",
                    "[meta]\nname = \"oak\"\ngenerator = \"tree\"\n",
                ),
            ],
            |registry, project| diagnose(Path::new("scenes/a.scene.toml"), registry, project),
        );
        let said: Vec<String> = found.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            said,
            [
                "error[missing-asset] entity 'd' rig.mesh: model or procgen spec 'nope' not found",
                "error[missing-asset] entity 'd' rig.sound: sound 'gone.ogg' not found",
                "error[missing-asset] entity 'e' rig.mesh: model or procgen spec 'nope' not found",
            ]
        );
        assert_eq!(
            found[0].hint.as_deref(),
            Some(
                "tried scenes/models/nope.glb, scenes/models/nope.gltf, models/nope.glb, \
                 models/nope.gltf, scenes/specs, scenes/models, specs, models; the asset \
                 catalog (assets/) holds no such name either"
            )
        );
        assert_eq!(
            found[1].hint.as_deref(),
            Some("tried scenes/gone.ogg, scenes/audio/gone.ogg, gone.ogg, audio/gone.ogg")
        );
    }

    /// An asset an `asset_def` declares is one `flint asset resolve` makes:
    /// naming it before its file exists is the point, not a mistake.
    #[test]
    fn an_asset_the_scene_declares_with_asset_def_is_not_missing() {
        let scene = "[scene]\nname = \"s\"\n\
                     [entities.a.rig]\nmesh = \"oak_table\"\n\
                     [entities.a.asset_def]\nname = \"oak_table\"\n\
                     [entities.b.rig]\nmesh = \"oak_chair\"\n";
        let found = with_scene(
            &[
                RIG,
                (
                    "schemas/components/asset_def.toml",
                    "[component.asset_def]\n",
                ),
                ("scenes/a.scene.toml", scene),
            ],
            |registry, project| diagnose(Path::new("scenes/a.scene.toml"), registry, project),
        );
        let said: Vec<String> = found.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            said,
            ["error[missing-asset] entity 'b' rig.mesh: model or procgen spec 'oak_chair' not found"]
        );
    }

    /// The ticket's second box, first half (#804): a model registered only
    /// in the asset catalog, with its content in the store, is there, as the
    /// player finds it. A sidecar whose content is not stored is not, and a
    /// sound is never asked of the catalog (the player asks it for models
    /// and textures alone).
    #[test]
    fn a_catalog_only_asset_is_not_missing() {
        const HASH: &str = "ab12000000000000000000000000000000000000000000000000000000000000";
        let sidecar = |name: &str| {
            format!("[asset]\nname = \"{name}\"\ntype = \"mesh\"\nhash = \"sha256:{HASH}\"\n")
        };
        let (table, chair, bell) = (
            sidecar("oak_table"),
            sidecar("oak_chair"),
            sidecar("bell.ogg"),
        );
        let stored = format!(".flint/assets/ab/{HASH}.glb");
        let scene = "[scene]\nname = \"s\"\n\
                     [entities.a.rig]\nmesh = \"oak_table\"\n\
                     [entities.b.rig]\nmesh = \"oak_chair\"\nsound = \"bell.ogg\"\n";
        let found = with_scene(
            &[
                RIG,
                ("flint.toml", "[project]\n"),
                ("scenes/a.scene.toml", scene),
                ("assets/oak_table.asset.toml", &table),
                ("assets/oak_chair.asset.toml", &chair),
                ("assets/bell.asset.toml", &bell),
                (&stored, "glTF"),
            ],
            |registry, project| diagnose(Path::new("scenes/a.scene.toml"), registry, project),
        );
        let said: Vec<String> = found.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            said,
            ["error[missing-asset] entity 'b' rig.sound: sound 'bell.ogg' not found"],
            "oak_table and oak_chair share the stored content, so both are there"
        );

        // With the store emptied, the catalog names them and holds nothing
        let found = with_scene(
            &[
                RIG,
                ("flint.toml", "[project]\n"),
                (
                    "scenes/a.scene.toml",
                    "[scene]\nname = \"s\"\n[entities.a.rig]\nmesh = \"oak_table\"\n",
                ),
                ("assets/oak_table.asset.toml", &table),
            ],
            |registry, project| diagnose(Path::new("scenes/a.scene.toml"), registry, project),
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].code, codes::MISSING_ASSET);
    }

    /// The ticket's second box, second half (#804): a particle effect and an
    /// animation sequence are named by the `name` in their file, not its
    /// stem. One the file states passes, a stem whose file states another
    /// name fails, and a misspelling fails with the paths read.
    #[test]
    fn effects_and_sequences_are_found_by_the_name_inside_their_file() {
        let schemas: &[(&str, &str)] = &[
            (
                "schemas/components/particle_effect.toml",
                "[component.particle_effect.fields]\n\
                 effect = { type = \"asset\", kind = \"particles\", default = \"\" }\n",
            ),
            (
                "schemas/components/animator.toml",
                "[component.animator.fields]\n\
                 sequence = { type = \"asset\", kind = \"sequences\", default = \"\" }\n",
            ),
        ];
        let scene = r#"
[scene]
name = "s"

[entities.hearth.particle_effect]
effect = "campfire"

[entities.stem.particle_effect]
effect = "fx_fire"

[entities.plain.particle_effect]
effect = "smoke"

[entities.typo.particle_effect]
effect = "campfyre"

[entities.idle.animator]
sequence = "wave_hello"

[entities.lost.animator]
sequence = "wave_helo"

[entities.unset.animator]
sequence = ""
"#;
        let mut files: Vec<(&str, &str)> = schemas.to_vec();
        files.extend([
            ("flint.toml", "[project]\n"),
            ("scenes/a.scene.toml", scene),
            // Named inside: known as `campfire`, not `fx_fire`
            ("particles/fx_fire.particles.toml", "name = \"campfire\"\n"),
            // No name inside: its stem, as the loader takes it
            ("particles/smoke.particles.toml", "[[emitters]]\n"),
            (
                "scenes/animations/greet.sequence.toml",
                "name = \"wave_hello\"\n",
            ),
        ]);
        let found = with_scene(&files, |registry, project| {
            diagnose(Path::new("scenes/a.scene.toml"), registry, project)
        });
        let said: Vec<String> = found.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            said,
            [
                "error[missing-asset] entity 'lost' animator.sequence: animation sequence \
                 'wave_helo' not found",
                "error[missing-asset] entity 'stem' particle_effect.effect: particle effect \
                 'fx_fire' not found",
                "error[missing-asset] entity 'typo' particle_effect.effect: particle effect \
                 'campfyre' not found",
            ]
        );
        assert_eq!(
            found[2].hint.as_deref(),
            Some("tried scenes/particles, particles")
        );
    }

    /// The ticket's fourth box (#804): a collider with no rigidbody, written
    /// or given by an archetype, is the warning the player gives once it
    /// runs; a terrain makes its own trimesh and is not one. Physics' own
    /// schema says it (#1688).
    #[test]
    fn a_collider_with_no_rigidbody_is_reported_before_the_game_runs() {
        let schemas: &[(&str, &str)] = &[
            COLLIDER,
            (
                "schemas/components/rigidbody.toml",
                "[component.rigidbody]\n",
            ),
            ("schemas/components/terrain.toml", "[component.terrain]\n"),
            (
                "schemas/archetypes/crate.toml",
                "[archetype.crate]\ncomponents = [\"transform\", \"collider\"]\n",
            ),
        ];
        let scene = r#"
[scene]
name = "s"

[entities.wall.collider]
[entities.wall.rigidbody]

[entities.ghost.collider]

[entities.box]
archetype = "crate"

[entities.ground.collider]
[entities.ground.terrain]
"#;
        let mut files: Vec<(&str, &str)> = schemas.to_vec();
        files.push(("scenes/a.scene.toml", scene));
        let found = with_scene(&files, |registry, project| {
            diagnose(Path::new("scenes/a.scene.toml"), registry, project)
        });
        let said: Vec<String> = found.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            said,
            [
                "warning[needs-component] entity 'box' component 'collider': a collider with \
                 no rigidbody collides with nothing",
                "warning[needs-component] entity 'ghost' component 'collider': a collider \
                 with no rigidbody collides with nothing",
            ]
        );
        assert!(found[0]
            .hint
            .as_deref()
            .unwrap()
            .contains("body_type = \"static\""));
    }

    /// #1220's first box: a layer and a mask entry the project doesn't
    /// declare are both told before the game runs, each naming the nearest
    /// layer, in the words physics uses once it does (the core helper both
    /// call); a declared one, `default`, and an archetype's are passed or
    /// checked alike.
    #[test]
    fn an_undeclared_collider_layer_or_mask_names_the_nearest() {
        let scene = r#"
[scene]
name = "s"

[entities.hero.collider]
layer = "playr"
mask = ["default", "pikcup"]

[entities.coin.collider]
layer = "pickup"
mask = ["default", "player"]

[entities.crate]
archetype = "crate"
"#;
        let files: &[(&str, &str)] = &[
            (
                "flint.toml",
                "[project.physics]\nlayers = [\"player\", \"pickup\"]\n",
            ),
            COLLIDER,
            (
                "schemas/archetypes/crate.toml",
                "[archetype.crate]\ncomponents = [\"collider\"]\n\n\
                 [archetype.crate.defaults.collider]\nlayer = \"wrld\"\n",
            ),
            ("scenes/a.scene.toml", scene),
        ];
        let found = with_scene(files, |registry, project| {
            diagnose(Path::new("scenes/a.scene.toml"), registry, project)
        });
        let layers: Vec<&Diagnostic> = found
            .iter()
            .filter(|d| d.code == codes::BAD_ENUM_VALUE)
            .collect();
        let said: Vec<String> = layers.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            said,
            [
                "error[bad-enum-value] entity 'crate' collider.layer: \"wrld\" is not a \
                 collision layer",
                "error[bad-enum-value] entity 'hero' collider.layer: \"playr\" is not a \
                 collision layer",
                "error[bad-enum-value] entity 'hero' collider.mask[1]: \"pikcup\" is not a \
                 collision layer",
            ],
            "{found:#?}"
        );
        let hint = |i: usize| layers[i].hint.clone().unwrap();
        assert!(
            hint(0).contains("the layers are default, player, pickup"),
            "{}",
            hint(0)
        );
        assert_eq!(hint(1), "did you mean `player`?; it is read as `default`");
        assert_eq!(hint(2), "did you mean `pickup`?; it is left out");
        // The same diagnostic the physics view reports at run time
        let names = flint_core::collision_layers::layer_names(&["player", "pickup"]);
        let runtime = flint_core::collision_layers::unknown_layer(
            "playr",
            &names,
            flint_core::collision_layers::LayerUse::Layer,
        );
        assert_eq!(
            (layers[1].message.as_str(), &layers[1].hint),
            (runtime.message.as_str(), &runtime.hint)
        );
    }

    /// #1220's second box: a project with no `[project.physics]` has only
    /// `default`, so a scene naming a layer is told to declare it.
    #[test]
    fn a_layer_in_a_project_with_none_is_told_to_declare_it() {
        let scene = r#"
[scene]
name = "s"

[entities.hero.collider]
layer = "player"
mask = ["default"]
"#;
        let found = with_scene(
            &[COLLIDER, ("scenes/a.scene.toml", scene)],
            |registry, project| diagnose(Path::new("scenes/a.scene.toml"), registry, project),
        );
        let layer: Vec<&Diagnostic> = found
            .iter()
            .filter(|d| d.code == codes::BAD_ENUM_VALUE)
            .collect();
        assert_eq!(layer.len(), 1, "{found:#?}");
        assert_eq!(layer[0].field.as_deref(), Some("layer"));
        assert_eq!(
            layer[0].hint.as_deref(),
            Some(
                "this project declares no collision layers: add `[project.physics] layers = \
                 [\"player\"]` to flint.toml; it is read as `default`"
            )
        );
    }

    /// #1212: two entities with a `character_controller` (one from its
    /// archetype) are one player, the first by name, as physics picks it;
    /// the other is told so, naming the player. One alone is no warning,
    /// and neither is a chunk's pass, which has no whole scene to count.
    /// First-person's own schema says it (#1688).
    #[test]
    fn a_second_character_controller_names_the_player() {
        let schemas: &[(&str, &str)] = &[
            CHARACTER_CONTROLLER,
            (
                "schemas/archetypes/player.toml",
                "[archetype.player]\ncomponents = [\"transform\", \"character_controller\"]\n",
            ),
        ];
        let two = r#"
[scene]
name = "s"

[entities.zed.character_controller]
move_speed = 3.0

[entities.hero]
archetype = "player"

[entities.lamp.transform]
"#;
        let one = "[scene]\nname = \"s\"\n[entities.hero]\narchetype = \"player\"\n";
        let mut files: Vec<(&str, &str)> = schemas.to_vec();
        files.push(("scenes/two.scene.toml", two));
        files.push(("scenes/one.scene.toml", one));
        let (found, alone, chunk) = with_scene(&files, |registry, project| {
            let chunk = SceneFile::parse(two).unwrap();
            (
                diagnose(Path::new("scenes/two.scene.toml"), registry, project),
                diagnose(Path::new("scenes/one.scene.toml"), registry, project),
                diagnose_scene(&chunk, None, registry),
            )
        });
        let said: Vec<String> = found.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            said,
            [
                "warning[second-player] entity 'zed' component 'character_controller': `hero` \
              is the player (the first entity by name with a `character_controller`), so \
              this one's controller is never read"
            ]
        );
        assert!(found[0]
            .hint
            .as_deref()
            .unwrap()
            .contains("take it off `hero`"));
        assert!(alone.is_empty(), "{alone:?}");
        assert!(
            chunk.iter().all(|d| d.code != codes::SECOND_PLAYER),
            "{chunk:?}"
        );
    }

    /// #1688: the pass knows the kinds of rule and no component. A game's
    /// own component says its needs and its one-a-scene in its schema, in
    /// its words; the same component with no `scene` table (its package
    /// left out, or a layer that declares it bare) says nothing; and a
    /// component of a package the host was built without is that
    /// package's one line, not its rules.
    #[test]
    fn a_components_own_schema_says_its_rules_and_the_pass_names_none() {
        let lantern = r#"
[component.lantern]
[component.lantern.fields]
glow = { type = "f32", default = 1.0 }

[[component.lantern.scene.needs]]
component = "fuel"
unless = ["sunlight"]
message = "a lantern with no fuel stays dark"
hint = "give it some fuel"

[component.lantern.scene.one]
code = "second-player"
message = "`{first}` carries the lantern; `{entity}`'s is never lit"
hint = "take it off `{entity}` or off `{first}`"
"#;
        let bare = "[component.lantern]\n[component.lantern.fields]\nglow = \"f32\"\n";
        let scene = r#"
[scene]
name = "s"

[entities.bram.lantern]
[entities.bram.fuel]

[entities.ash.lantern]

[entities.cora.lantern]
[entities.cora.sunlight]
"#;
        let fuel = ("game/schemas/components/fuel.toml", "[component.fuel]\n");
        let sunlight = (
            "game/schemas/components/sunlight.toml",
            "[component.sunlight]\n",
        );
        let said = |schema: &str, built_without: bool| {
            let files = [
                ("game/schemas/components/lantern.toml", schema),
                fuel,
                sunlight,
                ("scenes/a.scene.toml", scene),
            ];
            with_scene(&files, |registry, project| {
                let mut registry = registry.clone();
                if built_without {
                    registry.set_built_without(vec![flint_core::package::BuiltWithout {
                        package: "lamps".into(),
                        components: vec!["lantern".into()],
                        scene_tables: Vec::new(),
                        archetypes: Vec::new(),
                    }]);
                }
                diagnose(Path::new("scenes/a.scene.toml"), &registry, project)
                    .iter()
                    .map(|d| format!("{d} ({})", d.hint.as_deref().unwrap_or("")))
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(
            said(lantern, false),
            [
                "warning[needs-component] entity 'ash' component 'lantern': a lantern with no \
                 fuel stays dark (give it some fuel)",
                "warning[second-player] entity 'bram' component 'lantern': `ash` carries the \
                 lantern; `bram`'s is never lit (take it off `bram` or off `ash`)",
                "warning[second-player] entity 'cora' component 'lantern': `ash` carries the \
                 lantern; `cora`'s is never lit (take it off `cora` or off `ash`)",
            ]
        );
        assert_eq!(said(bare, false), Vec::<String>::new());
        assert_eq!(said(lantern, true), Vec::<String>::new());
    }

    /// A rule naming a code no list holds refuses its file, naming the
    /// nearest code (#1688): a warning nobody could allow is a typo.
    #[test]
    fn a_rule_with_an_unknown_code_refuses_its_schema_file() {
        let typo = "[component.lantern]\n[component.lantern.scene.one]\n\
                    code = \"second-playr\"\nmessage = \"m\"\n";
        let mut source = MemorySource::new();
        source.insert("schemas/components/lantern.toml", typo);
        let refused = vfs::scoped(Arc::new(source), || {
            SchemaRegistry::load_from_directories(&["schemas"]).unwrap_err()
        });
        let said = refused.to_string();
        assert!(said.contains("lantern.toml"), "{said}");
        assert!(said.contains("did you mean `second-player`?"), "{said}");
    }

    /// The loaders say the same things: a reference to nothing doesn't stop
    /// a load, and the list a host asks for holds it.
    #[test]
    fn a_load_reports_references_and_a_chunk_pass_does_not() {
        let scene = "[scene]\nname = \"s\"\n[entities.a.rig]\ntarget = \"nope\"\nmesh = \"nope\"\n";
        with_scene(&[RIG, ("scenes/a.scene.toml", scene)], |registry, _| {
            let (world, parsed, found) =
                crate::load_scene_diagnosed("scenes/a.scene.toml", registry).expect("loads");
            assert!(world.contains_name("a"));
            let codes_found: Vec<&str> = found.iter().map(|d| d.code).collect();
            assert_eq!(codes_found, [codes::MISSING_ASSET, codes::UNKNOWN_ENTITY]);
            // Entities that are not a whole scene: nothing about references
            assert_eq!(diagnose_scene(&parsed, None, registry), []);
        });
    }

    /// With no schema loaded, one warning says so; every table is not
    /// called unknown.
    #[test]
    fn an_empty_registry_is_one_warning() {
        let scene: SceneFile =
            toml::from_str("[scene]\nname = \"s\"\n[entities.a.light]\n[entities.b.door]\n")
                .unwrap();
        let found = diagnose_scene(&scene, None, &SchemaRegistry::new());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].code, codes::NO_SCHEMAS);
        assert_eq!(found[0].severity, Severity::Warning);
        assert_eq!(found[0].file, None);
    }

    /// #1320: a `<name>_style` that a user style the scene can see owns
    /// (`styles/dusk.shader.toml`, with no schema file) is no
    /// `unknown-component` when a host loads the scene. Its schema is made
    /// when the style loads, after the scene, and binding judges it then.
    /// One no style owns is still unknown, and `diagnose` (what
    /// `flint check` runs, with the styles' schemas already registered) is
    /// unchanged.
    #[test]
    fn a_user_styles_component_is_left_to_the_style_when_a_host_loads() {
        let scene = r#"
[scene]
name = "Dusk"

[entities.box.dusk_style]
amount = 1.0

[entities.crate.dawn_style]
amount = 1.0
"#;
        let files = [
            ("scenes/a.scene.toml", scene),
            (
                "scenes/styles/dusk.shader.toml",
                "version = 1\nname = \"dusk\"\n",
            ),
        ];
        let unknown = |found: &[Diagnostic]| -> Vec<String> {
            found
                .iter()
                .filter(|d| d.code == codes::UNKNOWN_COMPONENT)
                .map(|d| d.component.clone().unwrap_or_default())
                .collect()
        };
        let (loaded, diagnosed) = with_scene(&files, |registry, project| {
            let path = Path::new("scenes/a.scene.toml");
            let (_, _, loaded) = crate::load_scene_diagnosed(path, registry).unwrap();
            (loaded, diagnose(path, registry, project))
        });
        assert_eq!(unknown(&loaded), ["dawn_style"]);
        assert_eq!(unknown(&diagnosed), ["dusk_style", "dawn_style"]);
    }

    /// #2175: a field a package outside the engine reads (its schema's
    /// `package`), written by a scene whose list doesn't bring that package
    /// in, is one `unlisted-package` a field, naming where the package
    /// lives and the line to write; a registry with no `[outside]` says
    /// nothing.
    #[test]
    fn a_field_an_outside_package_reads_names_where_it_lives() {
        let mut registry = SchemaRegistry::new();
        registry
            .load_component_string(
                "[component.session]\n[component.session.fields]\n\
                 manifest = { type = \"string\" }\n\
                 chart = { type = \"string\", package = \"rhythm\" }\n",
            )
            .unwrap();
        let scene = SceneFile::parse(
            "[scene]\nname = \"s\"\n\n[entities.a.session]\nmanifest = \"m\"\nchart = \"c\"\n\n\
             [entities.b.session]\nchart = \"c\"\n\n[entities.c.session]\nmanifest = \"m\"\n",
        )
        .unwrap();
        assert!(outside_fields(&scene, &registry).is_empty());

        registry.set_outside(
            [(
                "rhythm".to_string(),
                flint_core::package::Outside {
                    git: "https://example.com/flint-rhythm".to_string(),
                    version: "^0.1".to_string(),
                    commands: Vec::new(),
                },
            )]
            .into(),
        );
        let found = outside_fields(&scene, &registry);
        assert_eq!(found.len(), 1, "{found:#?}");
        let d = &found[0];
        assert_eq!(d.code, codes::UNLISTED_PACKAGE);
        assert_eq!(
            (d.entity.as_deref(), d.field.as_deref()),
            (Some("a"), Some("chart"))
        );
        assert_eq!(
            d.message,
            "the field `session.chart` is read by the `rhythm` package, which this engine \
             doesn't carry: it lives at https://example.com/flint-rhythm (1 other entity too)"
        );
        assert_eq!(
            d.hint.as_deref(),
            Some(
                "add `rhythm = { version = \"^0.1\", git = \"https://example.com/flint-rhythm\" }` \
                 under [packages] in flint.toml, then run `flint build`"
            )
        );
    }
}
