//! A line about each name a package provides (#2236): `components[]`,
//! `scene_tables[]`, `archetypes[]` and `commands[]`, so a reader who meets
//! a bare name in `packages[]` has its first explanation beside it.
//!
//! **Schemas** are read twice. The project's registry (`flint schema
//! --list`'s, the schemas the project loads) answers first, so a game that
//! overrides or extends an engine component reads its own line here, as
//! `flint schema` prints it: `from: "project"`. A name it lacks, the
//! component of a package `[packages]` leaves out, is read from the
//! package's own `schemas/` folder (the kernel's is the engine's
//! `schemas/`), loaded beside every other package's as a build with every
//! package would: `from: "package"`. A name neither has is `from: null`
//! with no `doc`: a manifest naming something its schemas don't declare,
//! which `flint package`'s completeness test refuses in the engine.
//!
//! Each schema entry is `name`, `package`, `doc` (the schema's
//! `description`), `from`, and its `fields` (an archetype: its
//! `components`), names only: `flint schema <name>` is where types,
//! defaults and ranges are.
//!
//! **Commands** are each path a manifest's `[provides] commands` names
//! (`render`, `music chart`), with `about`, the line `flint --help` (or the
//! parent command's help) prints for it, from the run's own parser, a
//! game's extensions included. A command of a package this binary lacks
//! has no parser to ask, so its `about` is `null`.

use flint_core::package::{Kind, Package, Packages, Tier};
use flint_schema::SchemaRegistry;
use serde_json::{json, Value};
use std::path::PathBuf;

/// The two registries a name is looked up in, in order.
pub(crate) struct Schemas {
    /// What the project loads: `flint schema --list`'s registry.
    pub project: SchemaRegistry,
    /// Every package's schemas, kernel first: what a left-out package's
    /// names are read from.
    pub whole: SchemaRegistry,
}

impl Schemas {
    /// The project's registry `project`, and every package of `read`'s.
    pub(crate) fn of(project: SchemaRegistry, read: &Packages) -> Self {
        Self {
            project,
            whole: whole(read),
        }
    }
}

/// Each package's schema folder, kernel first, then the engine's packages
/// by name and the game's own after them (the order the resolver brings
/// them in, so an `extend = true` finds what it extends), loaded into one
/// registry. A folder that won't load is passed over: its names read as
/// none, and `flint check` is where its mistake is said.
fn whole(read: &Packages) -> SchemaRegistry {
    let kernel = read.dir.parent().map(|engine| engine.join("schemas"));
    let mut others: Vec<&Package> = read
        .packages
        .iter()
        .filter(|p| p.tier != Tier::Kernel)
        .collect();
    others.sort_by_key(|p| (p.tier == Tier::Game, p.name.as_str()));
    let dirs: Vec<PathBuf> = kernel
        .into_iter()
        .chain(others.iter().map(|p| p.dir().join("schemas")))
        .filter(|d| flint_core::vfs::is_dir(d))
        .collect();
    let mut registry = SchemaRegistry::new();
    for dir in dirs {
        let _ = registry.load_directory(&dir);
    }
    registry
}

/// Whose schema a name's line came from: the project's, or the package's.
fn from(found_in_project: bool, found: bool) -> Value {
    match (found_in_project, found) {
        (true, _) => json!("project"),
        (false, true) => json!("package"),
        _ => Value::Null,
    }
}

/// One entry a name of `kind` that a package of `read` provides, in
/// package order, then the order the manifest lists them.
fn each<'a>(
    read: &'a Packages,
    kind: Kind,
) -> impl Iterator<Item = (&'a Package, &'a String)> + 'a {
    read.packages
        .iter()
        .flat_map(move |p| p.provides.of(kind).iter().map(move |name| (p, name)))
}

/// A component or scene table: its schema's `description` and field names.
fn described(
    name: &str,
    package: &str,
    schema: Option<&flint_schema::ComponentSchema>,
    in_project: bool,
) -> Value {
    let mut fields: Vec<&str> = schema.map(|s| s.field_names()).unwrap_or_default();
    fields.sort_unstable();
    json!({
        "name": name,
        "package": package,
        "doc": schema.and_then(|s| s.description.clone()),
        "from": from(in_project, schema.is_some()),
        "fields": fields,
    })
}

/// Every component a package provides, with its line.
pub(crate) fn components(read: &Packages, schemas: &Schemas) -> Vec<Value> {
    each(read, Kind::Component)
        .map(|(p, name)| {
            let mine = schemas.project.get_component(name);
            let schema = mine.or_else(|| schemas.whole.get_component(name));
            described(name, &p.name, schema, mine.is_some())
        })
        .collect()
}

/// Every scene table a package provides, with its line.
pub(crate) fn scene_tables(read: &Packages, schemas: &Schemas) -> Vec<Value> {
    each(read, Kind::SceneTable)
        .map(|(p, name)| {
            let mine = schemas.project.get_table(name);
            let schema = mine.or_else(|| schemas.whole.get_table(name));
            described(name, &p.name, schema, mine.is_some())
        })
        .collect()
}

/// Every archetype a package provides, with its line and its components.
pub(crate) fn archetypes(read: &Packages, schemas: &Schemas) -> Vec<Value> {
    each(read, Kind::Archetype)
        .map(|(p, name)| {
            let mine = schemas.project.get_archetype(name);
            let schema = mine.or_else(|| schemas.whole.get_archetype(name));
            json!({
                "name": name,
                "package": p.name,
                "doc": schema.and_then(|a| a.description.clone()),
                "from": from(mine.is_some(), schema.is_some()),
                "components": schema.map(|a| a.components.clone()).unwrap_or_default(),
            })
        })
        .collect()
}

/// Every command a package provides, with the line `--help` prints for it
/// from `tree`, the run's whole parser.
pub(crate) fn commands(read: &Packages, tree: &clap::Command) -> Vec<Value> {
    each(read, Kind::Command)
        .map(|(p, path)| {
            json!({
                "name": path,
                "package": p.name,
                "about": about(tree, path),
            })
        })
        .collect()
}

/// The line clap's help lists the command at `path` (its words, spaced)
/// with: its `about`, else its `long_about`. `None`: no such command in
/// this parser.
pub(crate) fn about(tree: &clap::Command, path: &str) -> Option<String> {
    let mut at = tree;
    for word in path.split_whitespace() {
        at = at.find_subcommand(word)?;
    }
    at.get_about()
        .or_else(|| at.get_long_about())
        .map(|s| s.to_string())
}
