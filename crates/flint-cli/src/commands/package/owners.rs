//! The completeness test (#1331, ADR 0136 decision 1): every schema file,
//! script module, `flint` command and workspace crate of the tree belongs
//! to exactly one package, and every item a manifest lists is there.
//!
//! What the tree holds is read from the tree itself: the engine's schema
//! files (`schemas/`, less the examples' layer, and each package's
//! `packages/<name>/schemas/`, #1332), the root `Cargo.toml`'s
//! members, the script API the player declares (`flint_player::
//! script_system()`, every module flint-cli's build has, which is all of
//! them: it turns every player feature on), and the `flint` command tree
//! (`stock_command()`: the engine's and every package extension's this
//! build has, #1553). A failure names the file, crate, module or command
//! and the manifest key to put it under.
//!
//! In a lib test because the command tree is the crate's private `Cli`.
//! CI's headless job runs it (`cargo test -p flint-cli --no-default-features
//! --lib package::`).

use flint_core::package::{Kind, Package, Packages, MANIFEST_FILE, PACKAGES_DIR};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The schema folder no engine package owns, and why.
const NOT_A_PACKAGE: &[(&str, &str)] = &[(
    "examples",
    "the examples' layer (ADR 0136 decision 7, tier game): the examples' project lists the engine's packages like a game, and its own manifest comes with Phase 2's game packages",
)];

/// Workspace members no package owns, and why. `tools/arch-analyzer`'s
/// `packages.rs` keeps the same list for its `package` field (#2187).
const NO_PACKAGE_CRATES: &[(&str, &str)] = &[(
    "flint-arch-analyzer",
    "repo tooling no game links (ADR 0136 decision 7)",
)];

/// A `[build] features` name that is neither flint-player's nor
/// flint-cli's yet, and the ticket that adds it. Once it is there the
/// entry must go.
const PENDING_FEATURES: &[(&str, &str)] = &[];

/// One schema file and what it declares.
#[derive(Debug, Clone)]
pub struct SchemaFile {
    /// Spelled from the repo root: `schemas/components/light.toml`.
    pub path: String,
    pub items: Vec<(Kind, String)>,
    /// Each component's fields it declares, as `<component>.<field>`: what
    /// a `[provides] fields` entry is held to (#1581).
    pub fields: Vec<String>,
    /// Each scene table's fields that are open tables (`type = "table"`
    /// with no `fields`), as `<table>.<field>`: a key under one is a field a
    /// package may give its meaning (#1915: invert's
    /// `post_process.styles.invert`).
    pub open_tables: Vec<String>,
    /// The items it extends (`extend = true`) rather than declares: in a
    /// package's own folder, the kernel's table or component the package
    /// adds fields to (#1955: contour's old flat keys in `[post_process]`).
    pub extends: Vec<(Kind, String)>,
}

/// A workspace member: its folder (from the root) and its name.
#[derive(Debug, Clone)]
pub struct Member {
    pub manifest: String,
    pub name: String,
}

/// A `flint` command: its words below `flint`, and its subcommands'.
#[derive(Debug, Clone)]
pub struct Command {
    pub path: String,
    pub children: Vec<Command>,
}

/// Everything the tree holds that a package must own.
#[derive(Debug, Clone)]
pub struct Inventory {
    pub schemas: Vec<SchemaFile>,
    pub crates: Vec<Member>,
    pub script_modules: Vec<String>,
    /// Each module's declared functions, by name (#1641).
    pub script_functions: BTreeMap<String, BTreeSet<String>>,
    pub commands: Vec<Command>,
}

fn repo() -> PathBuf {
    let cli = Path::new(env!("CARGO_MANIFEST_DIR"));
    cli.parent().and_then(Path::parent).unwrap().to_path_buf()
}

/// Every `.toml` under `schemas` (spelled `prefix/...`), each with the
/// components, archetypes and scene tables it declares. A folder of
/// [`NOT_A_PACKAGE`] at the top is skipped.
pub fn schema_files(schemas: &Path, prefix: &str) -> Vec<SchemaFile> {
    fn walk(dir: &Path, at: &str, top: bool, out: &mut Vec<SchemaFile>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|e| e.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let spelled = format!("{at}/{name}");
            if path.is_dir() {
                if top && NOT_A_PACKAGE.iter().any(|(n, _)| *n == name) {
                    continue;
                }
                walk(&path, &spelled, false, out);
            } else if name.ends_with(".toml") {
                let text = std::fs::read_to_string(&path).unwrap();
                let table: toml::Table = text
                    .parse()
                    .unwrap_or_else(|e| panic!("{spelled}: not TOML: {e}"));
                let mut items = Vec::new();
                let mut extends = Vec::new();
                for (key, kind) in [
                    ("component", Kind::Component),
                    ("archetype", Kind::Archetype),
                    ("table", Kind::SceneTable),
                ] {
                    if let Some(toml::Value::Table(t)) = table.get(key) {
                        items.extend(t.keys().map(|n| (kind, n.clone())));
                        extends.extend(
                            t.iter()
                                .filter(|(_, s)| {
                                    s.get("extend").and_then(|e| e.as_bool()) == Some(true)
                                })
                                .map(|(n, _)| (kind, n.clone())),
                        );
                    }
                }
                let mut fields = Vec::new();
                if let Some(toml::Value::Table(components)) = table.get("component") {
                    for (component, schema) in components {
                        if let Some(declared) = schema.get("fields").and_then(|f| f.as_table()) {
                            fields.extend(declared.keys().map(|f| format!("{component}.{f}")));
                        }
                    }
                }
                let mut open_tables = Vec::new();
                if let Some(toml::Value::Table(tables)) = table.get("table") {
                    for (name, schema) in tables {
                        let Some(declared) = schema.get("fields").and_then(|f| f.as_table()) else {
                            continue;
                        };
                        for (field, def) in declared {
                            let open = def.get("type").and_then(|t| t.as_str()) == Some("table")
                                && def.get("fields").is_none();
                            if open {
                                open_tables.push(format!("{name}.{field}"));
                            }
                            // A scene table's own field is one too (#1955:
                            // `post_process.contour_width`)
                            fields.push(format!("{name}.{field}"));
                        }
                    }
                }
                out.push(SchemaFile {
                    path: spelled,
                    items,
                    fields,
                    open_tables,
                    extends,
                });
            }
        }
    }
    let mut out = Vec::new();
    walk(schemas, prefix, true, &mut out);
    out
}

/// The root manifest's `[workspace] members`, each with its package name.
/// A `*` segment (`packages/*/crates/*`, a package's crates, #1554) is
/// every folder there that holds a `Cargo.toml`, as cargo reads it.
pub fn workspace_crates(root: &Path) -> Vec<Member> {
    let text = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let manifest: toml::Table = text.parse().unwrap();
    let members = manifest["workspace"]["members"].as_array().unwrap();
    members
        .iter()
        .flat_map(|m| member_folders(root, m.as_str().unwrap()))
        .map(|folder| {
            let file = format!("{folder}/Cargo.toml");
            let text =
                std::fs::read_to_string(root.join(&file)).unwrap_or_else(|e| panic!("{file}: {e}"));
            let crate_toml: toml::Table = text.parse().unwrap();
            Member {
                manifest: file,
                name: crate_toml["package"]["name"].as_str().unwrap().to_string(),
            }
        })
        .collect()
}

/// A `members` entry's folders, `/`-separated from `root`: itself, or for
/// a glob every folder its `*` segments match that holds a `Cargo.toml`.
fn member_folders(root: &Path, member: &str) -> Vec<String> {
    if !member.contains('*') {
        return vec![member.to_string()];
    }
    let mut found = vec![String::new()];
    for segment in member.split('/') {
        found = found
            .into_iter()
            .flat_map(|at| {
                let join = |s: &str| {
                    if at.is_empty() {
                        s.to_string()
                    } else {
                        format!("{at}/{s}")
                    }
                };
                if segment != "*" {
                    return vec![join(segment)];
                }
                let mut subs: Vec<String> = std::fs::read_dir(root.join(&at))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|e| e.path().is_dir())
                    .map(|e| join(&e.file_name().to_string_lossy()))
                    .collect();
                subs.sort();
                subs
            })
            .collect();
    }
    found.retain(|f| root.join(f).join("Cargo.toml").is_file());
    found
}

/// Every module the script API declares, in declaration order.
pub fn script_modules() -> Vec<String> {
    let listing = flint_player::script_system().api_listing();
    let mut out: Vec<String> = Vec::new();
    for entry in &listing.declared {
        if !out.iter().any(|m| m == entry.module) {
            out.push(entry.module.to_string());
        }
    }
    out
}

/// Every function the script API declares, by its module (#1641).
pub fn script_functions() -> BTreeMap<String, BTreeSet<String>> {
    let listing = flint_player::script_system().api_listing();
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for entry in &listing.declared {
        out.entry(entry.module.to_string())
            .or_default()
            .insert(entry.name.to_string());
    }
    out
}

/// The `flint` command tree, hidden commands included, clap's `help` not.
pub fn commands() -> Vec<Command> {
    fn of(cmd: &clap::Command, at: &str) -> Vec<Command> {
        cmd.get_subcommands()
            .filter(|c| c.get_name() != "help")
            .map(|c| {
                let path = if at.is_empty() {
                    c.get_name().to_string()
                } else {
                    format!("{at} {}", c.get_name())
                };
                Command {
                    children: of(c, &path),
                    path,
                }
            })
            .collect()
    }
    of(&crate::stock_command(), "")
}

impl Inventory {
    pub fn of_repo() -> Inventory {
        let root = repo();
        let mut schemas = schema_files(&root.join("schemas"), "schemas");
        for (package, dir) in flint_core::project::package_schema_dirs(&root.join("schemas")) {
            schemas.extend(schema_files(
                &dir,
                &format!("{PACKAGES_DIR}/{package}/schemas"),
            ));
        }
        Inventory {
            schemas,
            crates: workspace_crates(&root),
            script_modules: script_modules(),
            script_functions: script_functions(),
            commands: commands(),
        }
    }
}

/// The package whose folder a schema file is in: `packages/<name>/schemas/..`
/// is `<name>`'s, the engine's own `schemas/` the kernel's.
fn folder_of(path: &str) -> &str {
    path.strip_prefix(&format!("{PACKAGES_DIR}/"))
        .and_then(|rest| rest.split('/').next())
        .unwrap_or(KERNEL)
}

/// `(package, with)` for a file of a package's part with another
/// (#1863): `packages/<package>/schemas/with/<with>/..`.
fn with_part_of(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix(&format!("{PACKAGES_DIR}/"))?;
    let mut parts = rest.split('/');
    let package = parts.next()?;
    let schemas = parts.next()?;
    let with = parts.next()?;
    let other = parts.next()?;
    (schemas == flint_core::project::PACKAGE_SCHEMAS_DIR
        && with == flint_core::project::WITH_PARTS_DIR
        && parts.next().is_some())
    .then_some((package, other))
}

/// The schema folder of a package, as the tree spells it.
fn schemas_folder(package: &str) -> String {
    if package == KERNEL {
        "schemas/".to_string()
    } else {
        format!("{PACKAGES_DIR}/{package}/schemas/")
    }
}

/// The kernel's package, whose schemas are the engine's `schemas/`.
const KERNEL: &str = "engine";

/// Where an item goes: `[provides] components in one packages/*/package.toml`.
fn put_it(kind: Kind) -> String {
    format!(
        "list it under [provides] {} in one {PACKAGES_DIR}/<name>/{MANIFEST_FILE}",
        kind.key()
    )
}

/// Every way the tree and the manifests disagree, one line each.
pub fn problems(packages: &Packages, inv: &Inventory) -> Vec<String> {
    let mut out = Vec::new();
    let owners = |kind: Kind, item: &str| -> Vec<&str> {
        packages
            .packages
            .iter()
            .filter(|p| p.provides.of(kind).iter().any(|i| i == item))
            .map(|p| p.name.as_str())
            .collect()
    };
    let one_owner = |out: &mut Vec<String>, kind: Kind, item: &str, place: &str| {
        let found = owners(kind, item);
        match found.len() {
            0 => out.push(format!(
                "{place}: the {} `{item}` has no package: {}",
                kind.noun(),
                put_it(kind)
            )),
            1 => {}
            _ => out.push(format!(
                "{place}: the {} `{item}` is provided by {}: an item has one owner",
                kind.noun(),
                found.join(" and ")
            )),
        }
    };

    // Schema files: each declares something, each item one owner, and one
    // file is one package's
    let mut declared: BTreeMap<Kind, BTreeSet<&str>> = BTreeMap::new();
    for file in &inv.schemas {
        if file.items.is_empty() {
            out.push(format!(
                "{}: declares no [component.x], [archetype.x] or [table.x], so no package can own it",
                file.path
            ));
        }
        let mut file_owners: BTreeSet<&str> = BTreeSet::new();
        for (kind, item) in &file.items {
            declared.entry(*kind).or_default().insert(item);
            one_owner(&mut out, *kind, item, &file.path);
            file_owners.extend(owners(*kind, item));
        }
        if file_owners.len() > 1 {
            out.push(format!(
                "{}: its items belong to {}: a schema file is one package's",
                file.path,
                file_owners.into_iter().collect::<Vec<_>>().join(" and ")
            ));
        } else if let Some(owner) = file_owners.first() {
            // A package's part with another's (#1863): the other's items,
            // extended, in a folder the resolver brings only with both
            if let Some((package, with)) = with_part_of(&file.path) {
                let declared_with = packages
                    .packages
                    .iter()
                    .any(|p| p.name == package && p.with.contains_key(with));
                if with != *owner {
                    out.push(format!(
                        "{}: its items are {owner}'s, and the file is in {package}'s part with \
                         {with}: a part with {with} extends only {with}'s",
                        file.path
                    ));
                } else if !declared_with {
                    out.push(format!(
                        "{}: {package}'s manifest has no [with.{with}], so this part is \
                         nobody's: add the table, or move the file",
                        file.path
                    ));
                }
                continue;
            }
            // In its package's folder (#1332): what a game leaves out has
            // to be a folder it can leave out
            let folder = folder_of(&file.path);
            // A package's part of a kernel item (#1955): a file that only
            // extends the kernel's tables or components, in the package's
            // own folder, which a game leaving the package out leaves out
            // with it. Its fields are claimed in the manifest's `fields`
            let kernels_extended = *owner == KERNEL
                && folder != KERNEL
                && file.items.iter().all(|item| file.extends.contains(item));
            if folder != *owner && !kernels_extended {
                out.push(format!(
                    "{}: its items are {owner}'s, and the file is in {}: move it to {}",
                    file.path,
                    schemas_folder(folder),
                    schemas_folder(owner),
                ));
            }
        }
    }

    // Crates
    let mut crate_names: BTreeSet<&str> = BTreeSet::new();
    for member in &inv.crates {
        // A game's launcher `flint build` wrote (#1562): gitignored, a game's
        if member.manifest.starts_with("launch/") {
            continue;
        }
        crate_names.insert(&member.name);
        if NO_PACKAGE_CRATES.iter().any(|(n, _)| *n == member.name) {
            if !owners(Kind::Crate, &member.name).is_empty() {
                out.push(format!(
                    "{}: `{}` is listed as no package's crate, and a manifest provides it",
                    member.manifest, member.name
                ));
            }
            continue;
        }
        one_owner(&mut out, Kind::Crate, &member.name, &member.manifest);
    }

    // Script modules
    for module in &inv.script_modules {
        one_owner(&mut out, Kind::ScriptModule, module, "the script API");
    }

    // Commands: a listed path owns everything below it
    let mut paths: BTreeSet<&str> = BTreeSet::new();
    fn walk<'a>(
        cmd: &'a Command,
        claimed_by: Option<(&'a str, String)>,
        owners: &dyn Fn(Kind, &str) -> Vec<&'a str>,
        paths: &mut BTreeSet<&'a str>,
        out: &mut Vec<String>,
    ) {
        paths.insert(&cmd.path);
        let found = owners(Kind::Command, &cmd.path);
        let place = format!("`flint {}`", cmd.path);
        if found.len() > 1 {
            out.push(format!(
                "{place}: provided by {}: a command has one owner",
                found.join(" and ")
            ));
        }
        let claimed_by = match (&claimed_by, found.first()) {
            (Some((pkg, at)), Some(own)) => {
                out.push(format!(
                    "{place}: provided by `{own}`, and `flint {at}` above it by `{pkg}`: a command has one owner"
                ));
                claimed_by
            }
            (Some(_), None) => claimed_by,
            (None, Some(own)) => Some((*own, cmd.path.clone())),
            (None, None) => None,
        };
        if claimed_by.is_none() && cmd.children.is_empty() {
            out.push(format!(
                "{place}: has no package: {}",
                put_it(Kind::Command)
            ));
        }
        for child in &cmd.children {
            walk(child, claimed_by.clone(), owners, paths, out);
        }
    }
    for cmd in &inv.commands {
        walk(cmd, None, &owners, &mut paths, &mut out);
    }

    // What a manifest lists that the tree lacks
    let modules: BTreeSet<&str> = inv.script_modules.iter().map(String::as_str).collect();
    // A flag line's flag on its command, in the stock tree (#1572): one a
    // package adds there, or one the command declares for a package
    let tree = crate::stock_command();
    let has_flag = |line: &str| {
        let Some(line) = flint_core::package::FlagLine::parse(line) else {
            return false;
        };
        let Some(command) = line
            .command
            .iter()
            .try_fold(&tree, |at, word| at.find_subcommand(word))
        else {
            return false;
        };
        let long = line.flag.trim_start_matches("--");
        command.get_arguments().any(|a| a.get_long() == Some(long))
    };
    // A spec pattern names files the tree holds (#1595): the frozen scenes'
    // specs, the packages' own
    let has_spec = |pattern: &str| {
        let Some(ending) = flint_core::package::spec_ending(pattern) else {
            return false;
        };
        ["tests/fixtures", "packages"]
            .iter()
            .any(|dir| holds_file_ending(&repo().join(dir), ending))
    };
    // A field entry names a field its component's schema declares (#1581)
    let fields: BTreeSet<&str> = inv
        .schemas
        .iter()
        .flat_map(|s| s.fields.iter().map(String::as_str))
        .collect();
    // ... or, for a family (`terrain.grass.*`, #1896), at least one
    // ... or a key of a scene table's open table (`post_process.styles.x`,
    // a style package's table, #1915)
    let open_tables: BTreeSet<&str> = inv
        .schemas
        .iter()
        .flat_map(|s| s.open_tables.iter().map(String::as_str))
        .collect();
    let has_field = |entry: &str| {
        fields.contains(entry)
            || fields
                .iter()
                .any(|f| flint_core::package::field_names(entry, f))
            || open_tables.iter().any(|t| {
                entry
                    .strip_prefix(t)
                    .and_then(|rest| rest.strip_prefix('.'))
                    .is_some_and(|key| !key.is_empty() && !key.contains('.'))
            })
    };
    for p in &packages.packages {
        let file = flint_core::project::shown(&p.file);
        out.extend(script_function_problems(p, &file, inv));
        // ... of a component another package owns, the kernel, one it
        // requires or one it has a part with (`[with.terrain]`: the
        // grass's `terrain.grass.*`, #1896): its own component's fields
        // are its already, and a field of one it neither brings nor works
        // with could be written where nothing of it reads them
        for entry in &p.provides.fields {
            let Some((component, _)) = flint_core::package::field_of(entry) else {
                continue;
            };
            match packages.owner(Kind::Component, component) {
                Some(owner) if owner.name == p.name => out.push(format!(
                    "{file}: provides.fields lists `{entry}`, of its own component: \
                     its components' fields are its already"
                )),
                Some(owner)
                    if owner.tier != flint_core::package::Tier::Kernel
                        && !p.requires.contains_key(&owner.name)
                        && !p.with.contains_key(&owner.name) =>
                {
                    out.push(format!(
                        "{file}: provides.fields lists `{entry}`, and `{component}` is the \
                         `{}` package's, which it neither requires nor has a `[with]` part for",
                        owner.name
                    ))
                }
                _ => {}
            }
        }
        for kind in Kind::ALL {
            let there: &dyn Fn(&str) -> bool = match kind {
                Kind::Crate => &|i| crate_names.contains(i),
                Kind::ScriptModule => &|i| modules.contains(i),
                Kind::Command => &|i| paths.contains(i),
                Kind::Flag => &has_flag,
                Kind::Spec => &has_spec,
                Kind::Field => &has_field,
                Kind::ModelPart => &|i| flint_core::package::MODEL_PARTS.contains(&i),
                // Held to the package's own modules below, both ways
                Kind::ScriptFunction => &|_| true,
                _ => &|i| declared.get(&kind).is_some_and(|s| s.contains(i)),
            };
            for item in p.provides.of(kind) {
                // The script API is this build's: a package the binary was
                // built without has no modules in it to find (#1333), nor
                // commands, once it registers them itself (#1553)
                let unbuilt = matches!(kind, Kind::ScriptModule | Kind::Command | Kind::Flag)
                    && !p
                        .features
                        .iter()
                        .all(|f| crate::commands::absent::built_with(f));
                if !unbuilt && !there(item) {
                    out.push(format!(
                        "{file}: provides.{} lists `{item}`, and the tree has no {} of that name",
                        kind.key(),
                        kind.noun()
                    ));
                }
            }
        }
    }
    out
}

/// `[provides] script_functions` against the functions `p`'s own script
/// modules declare (#1641), both ways: a flint built without the package
/// knows a call of one as the package's by this list alone. The kernel's
/// lists none (it is in every build), and a package this build lacks has
/// no modules in the API to hold its list to.
fn script_function_problems(p: &Package, file: &str, inv: &Inventory) -> Vec<String> {
    let listed: BTreeSet<&str> = p
        .provides
        .script_functions
        .iter()
        .map(String::as_str)
        .collect();
    if p.tier == flint_core::package::Tier::Kernel {
        return listed
            .iter()
            .map(|f| {
                format!(
                    "{file}: provides.script_functions lists `{f}`: the kernel is in every \
                     build, so its functions need no list"
                )
            })
            .collect();
    }
    if !p
        .features
        .iter()
        .all(|f| crate::commands::absent::built_with(f))
    {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut declared: BTreeSet<&str> = BTreeSet::new();
    for module in &p.provides.script_modules {
        for f in inv.script_functions.get(module).into_iter().flatten() {
            declared.insert(f);
            if !listed.contains(f.as_str()) {
                out.push(format!(
                    "{file}: its script module `{module}` declares `{f}`, which \
                     provides.script_functions doesn't list: a flint without `{}` would call \
                     it an unknown function",
                    p.name
                ));
            }
        }
    }
    for f in listed.difference(&declared) {
        out.push(format!(
            "{file}: provides.script_functions lists `{f}`, which none of its script modules \
             ({}) declares",
            p.provides.script_modules.join(", ")
        ));
    }
    out
}

/// Whether a file under `dir`, at any depth, is named with `ending`.
fn holds_file_ending(dir: &Path, ending: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|e| {
        let path = e.path();
        if path.is_dir() {
            holds_file_ending(&path, ending)
        } else {
            e.file_name().to_string_lossy().ends_with(ending)
        }
    })
}

/// The `[features]` names of a crate's manifest, by its folder.
fn features_of(krate: &str) -> BTreeMap<String, Vec<String>> {
    let file = repo().join("crates").join(krate).join("Cargo.toml");
    let manifest: toml::Table = std::fs::read_to_string(file).unwrap().parse().unwrap();
    manifest
        .get("features")
        .and_then(|f| f.as_table())
        .map(|t| {
            t.iter()
                .map(|(k, v)| {
                    let on: Vec<String> = v
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|s| s.as_str().unwrap().to_string())
                        .collect();
                    (k.clone(), on)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A fresh folder of its own under the system temp folder (a test project
/// under the engine's `target/` would be "the engine's").
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("flint-owners-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn engine_packages() -> Packages {
    let read = Packages::read(&repo().join(PACKAGES_DIR));
    let lines: Vec<String> = read.problems.iter().map(|d| d.one_line()).collect();
    assert!(lines.is_empty(), "{lines:#?}");
    read
}

#[test]
fn every_item_of_the_tree_has_exactly_one_package() {
    let found = problems(&engine_packages(), &Inventory::of_repo());
    assert!(
        found.is_empty(),
        "{} problems:\n{}",
        found.len(),
        found.join("\n")
    );
}

/// The counts ADR 0136 decision 7 surveyed on 2026-11-24, so an inventory
/// that read nothing can't pass; the script modules against the manifests.
#[test]
fn the_inventory_sees_the_whole_tree() {
    let inv = Inventory::of_repo();
    let count = |kind: Kind| {
        inv.schemas
            .iter()
            .flat_map(|f| &f.items)
            .filter(|(k, _)| *k == kind)
            .count()
    };
    assert!(count(Kind::Component) >= 46, "{}", count(Kind::Component));
    assert!(count(Kind::Archetype) >= 5);
    assert!(count(Kind::SceneTable) >= 7);
    assert!(inv.crates.len() >= 34, "{}", inv.crates.len());
    assert!(inv.commands.len() >= 26);
    // The script API is this build's player's (#1333): each module a
    // manifest lists is there exactly when flint-cli was built with its
    // package, the kernel's always. Read from the manifests, so a module
    // that moves into a package moves here with it: a hand-kept count went
    // stale with every move (#1719, #1872, #1741: 30, 28, 27). With
    // `every_item_of_the_tree_has_exactly_one_package` (each module has an
    // owner) the inventory is exactly the built packages' modules.
    let packages = engine_packages();
    let kernel = packages.get(KERNEL).expect("the kernel's manifest");
    assert!(
        kernel.provides.script_modules.len() >= 20,
        "{:?}",
        kernel.provides.script_modules
    );
    let mut wrong = Vec::new();
    for package in &packages.packages {
        let built = super::is_built(package);
        for module in &package.provides.script_modules {
            if inv.script_modules.contains(module) != built {
                wrong.push(format!(
                    "`{module}` ({}'s, {}built) is {}in the script API",
                    package.name,
                    if built { "" } else { "not " },
                    if built { "not " } else { "" },
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}\n{:?}", inv.script_modules);
}

#[test]
fn a_schema_file_no_package_owns_fails_naming_the_file() {
    let tmp = scratch("schemas");
    let schemas = tmp.join("schemas");
    // The examples' layer, spelled by its parts (examples-check reads a
    // path that names the old examples folder)
    let layer = schemas.join("examples").join("components");
    std::fs::create_dir_all(schemas.join("components")).unwrap();
    std::fs::create_dir_all(&layer).unwrap();
    std::fs::write(
        schemas.join("components/zebra.toml"),
        "[component.zebra]\ndescription = \"stripes\"\n",
    )
    .unwrap();
    std::fs::write(
        schemas.join("components/notes.toml"),
        "# a file with nothing in it\n",
    )
    .unwrap();
    // The examples' layer is no engine package's: never reported
    std::fs::write(layer.join("door.toml"), "[component.door]\n").unwrap();
    let mut inv = Inventory::of_repo();
    inv.schemas
        .extend(schema_files(&schemas, "schemas").into_iter().filter(|f| {
            f.path.contains("zebra") || f.path.contains("notes") || f.path.contains("door")
        }));
    let found = problems(&engine_packages(), &inv);
    let _ = std::fs::remove_dir_all(&tmp);
    assert_eq!(
        found,
        [
            "schemas/components/notes.toml: declares no [component.x], [archetype.x] or [table.x], so no package can own it",
            "schemas/components/zebra.toml: the component `zebra` has no package: list it under [provides] components in one packages/<name>/package.toml",
        ]
    );
}

/// #1332: a package's schemas are its folder's, so leaving the package out
/// leaves them out. A feature's component back in the engine's `schemas/`,
/// or the engine's in a package's folder, fails naming where it goes.
#[test]
fn a_schema_file_outside_its_packages_folder_fails_naming_where_it_goes() {
    let mut inv = Inventory::of_repo();
    let living = inv
        .schemas
        .iter()
        .find(|f| f.path.ends_with("living_prop.toml"))
        .expect("living_prop's schema")
        .clone();
    assert_eq!(
        living.path,
        "packages/living/schemas/components/living_prop.toml"
    );
    inv.schemas.push(SchemaFile {
        path: "schemas/components/living_prop.toml".into(),
        items: living.items.clone(),
        fields: living.fields.clone(),
        open_tables: Vec::new(),
        extends: Vec::new(),
    });
    inv.schemas.push(SchemaFile {
        path: "packages/music/schemas/components/transform.toml".into(),
        items: vec![(Kind::Component, "transform".into())],
        fields: Vec::new(),
        open_tables: Vec::new(),
        extends: Vec::new(),
    });
    let found = problems(&engine_packages(), &inv);
    assert_eq!(
        found,
        [
            "schemas/components/living_prop.toml: its items are living's, and the file is in schemas/: move it to packages/living/schemas/",
            "packages/music/schemas/components/transform.toml: its items are engine's, and the file is in packages/music/schemas/: move it to schemas/",
        ]
    );
}

#[test]
fn a_crate_no_package_owns_fails_naming_its_manifest() {
    let mut inv = Inventory::of_repo();
    inv.crates.push(Member {
        manifest: "crates/flint-zebra/Cargo.toml".into(),
        name: "flint-zebra".into(),
    });
    let found = problems(&engine_packages(), &inv);
    assert_eq!(
        found,
        ["crates/flint-zebra/Cargo.toml: the crate `flint-zebra` has no package: list it under [provides] crates in one packages/<name>/package.toml"]
    );

    // And from a real workspace manifest: a member added to Cargo.toml
    let tmp = scratch("crates");
    std::fs::create_dir_all(tmp.join("crates/flint-zebra")).unwrap();
    std::fs::write(
        tmp.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/flint-zebra\"]\n",
    )
    .unwrap();
    std::fs::write(
        tmp.join("crates/flint-zebra/Cargo.toml"),
        "[package]\nname = \"flint-zebra\"\n",
    )
    .unwrap();
    let read = workspace_crates(&tmp);
    assert_eq!(read[0].manifest, "crates/flint-zebra/Cargo.toml");
    assert_eq!(read[0].name, "flint-zebra");
    let _ = std::fs::remove_dir_all(&tmp);

    // A package's crate joins through the glob (#1555), and a package
    // folder with no crates/ adds nothing
    let tmp = scratch("glob");
    std::fs::create_dir_all(tmp.join("packages/zebra/crates/flint-zebra")).unwrap();
    std::fs::create_dir_all(tmp.join("packages/quiet")).unwrap();
    std::fs::write(
        tmp.join("Cargo.toml"),
        "[workspace]\nmembers = [\"packages/*/crates/*\"]\n",
    )
    .unwrap();
    std::fs::write(
        tmp.join("packages/zebra/crates/flint-zebra/Cargo.toml"),
        "[package]\nname = \"flint-zebra\"\n",
    )
    .unwrap();
    let read = workspace_crates(&tmp);
    assert_eq!(read.len(), 1);
    assert_eq!(
        read[0].manifest,
        "packages/zebra/crates/flint-zebra/Cargo.toml"
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn a_packages_script_functions_are_its_modules_functions_exactly() {
    // The physics package, as any build with it sees it: one function its
    // module gained that the manifest doesn't list, one listed that no
    // module of it declares (#1641)
    let mut packages = engine_packages();
    if !super::is_built(packages.get("physics").unwrap()) {
        return;
    }
    let mut inv = Inventory::of_repo();
    inv.script_functions
        .get_mut("physics")
        .unwrap()
        .insert("zebra_force".into());
    let physics = packages
        .packages
        .iter_mut()
        .find(|p| p.name == "physics")
        .unwrap();
    physics
        .provides
        .script_functions
        .push("set_position".into());
    let found = problems(&packages, &inv);
    let wanted = [
        "packages/physics/package.toml: its script module `physics` declares `zebra_force`, \
             which provides.script_functions doesn't list: a flint without `physics` would call \
             it an unknown function",
        "packages/physics/package.toml: provides.script_functions lists `set_position`, \
             which none of its script modules (physics, physics_2d, nav) declares",
    ];
    assert_eq!(found.len(), wanted.len(), "{found:#?}");
    for (found, want) in found.iter().zip(wanted) {
        assert!(found.ends_with(want), "{found:?} is not {want:?}");
    }
}

#[test]
fn a_module_or_command_no_package_owns_fails_naming_it() {
    let mut inv = Inventory::of_repo();
    inv.script_modules.push("zebra".into());
    inv.commands.push(Command {
        path: "zebra".into(),
        children: vec![Command {
            path: "zebra stripe".into(),
            children: Vec::new(),
        }],
    });
    // A new leaf under a command whose leaves are owned one by one
    let asset = inv.commands.iter_mut().find(|c| c.path == "asset").unwrap();
    asset.children.push(Command {
        path: "asset paint".into(),
        children: Vec::new(),
    });
    let found = problems(&engine_packages(), &inv);
    assert_eq!(
        found,
        [
            "the script API: the script module `zebra` has no package: list it under [provides] script_modules in one packages/<name>/package.toml",
            "`flint asset paint`: has no package: list it under [provides] commands in one packages/<name>/package.toml",
            "`flint zebra stripe`: has no package: list it under [provides] commands in one packages/<name>/package.toml",
        ]
    );
}

#[test]
fn an_item_two_packages_claim_or_one_the_tree_lacks_fails() {
    let mut packages = engine_packages();
    let living = packages
        .packages
        .iter_mut()
        .find(|p| p.name == "living")
        .unwrap();
    living.provides.components.push("transform".into());
    living.provides.commands.push("music".into());
    living.provides.crates.push("flint-gone".into());
    let found = problems(&packages, &Inventory::of_repo());
    let mut wanted = vec![
        "schemas/components/transform.toml: the component `transform` is provided by engine and living: an item has one owner",
        "packages/living/package.toml: provides.crates lists `flint-gone`, and the tree has no crate of that name",
    ];
    // `flint music` is the music package's extension (#1555): a flint
    // built without it has no such command to claim
    if crate::commands::absent::built_with("music") {
        wanted.push(
            "`flint music validate`: provided by `music`, and `flint music` above it by `living`: a command has one owner",
        );
    }
    for want in wanted {
        assert!(
            found.iter().any(|f| f.ends_with(want) || f == want),
            "missing {want:?} in {found:#?}"
        );
    }
}

/// #1581: a `[provides] fields` entry names a field its component's
/// schema declares, of a component a package it requires owns.
#[test]
fn a_field_entry_is_a_declared_field_of_a_required_packages_component() {
    let inv = Inventory::of_repo();
    assert!(problems(&engine_packages(), &inv).is_empty());
    let mut packages = engine_packages();
    // Rhythm, whose fields these were, lives outside the engine since #2175
    let vehicle = packages
        .packages
        .iter_mut()
        .find(|p| p.name == "vehicle")
        .unwrap();
    vehicle.provides.fields.push("collider.frictoin".into());
    vehicle.provides.fields.push("living_prop.pose_ring".into());
    let music = packages
        .packages
        .iter_mut()
        .find(|p| p.name == "music")
        .unwrap();
    music.provides.fields.push("music_session.events".into());
    // A family names at least one field (#1896)
    let grass = packages
        .packages
        .iter_mut()
        .find(|p| p.name == "grass")
        .unwrap();
    grass.provides.fields.push("terrain.gras.*".into());
    let found = problems(&packages, &inv);
    for want in [
        "packages/vehicle/package.toml: provides.fields lists `collider.frictoin`, and the tree has no field of that name",
        "packages/vehicle/package.toml: provides.fields lists `living_prop.pose_ring`, and `living_prop` is the `living` package's, which it neither requires nor has a `[with]` part for",
        "packages/grass/package.toml: provides.fields lists `terrain.gras.*`, and the tree has no field of that name",
        "packages/music/package.toml: provides.fields lists `music_session.events`, of its own component: its components' fields are its already",
    ] {
        assert!(
            found.iter().any(|f| f.ends_with(want)),
            "missing {want:?} in {found:#?}"
        );
    }
}

/// `[build] features` are flint-player's or flint-cli's features, and a
/// package whose player feature turns another package's on requires it.
#[test]
fn the_build_features_are_the_players_and_bring_what_they_require() {
    let player = features_of("flint-player");
    let cli = features_of("flint-cli");
    let packages = engine_packages();
    let by_feature: BTreeMap<&str, &str> = packages
        .packages
        .iter()
        .flat_map(|p| {
            p.features
                .iter()
                .map(move |f| (f.as_str(), p.name.as_str()))
        })
        .collect();
    for p in &packages.packages {
        for feature in &p.features {
            let there = player.contains_key(feature) || cli.contains_key(feature);
            let pending = PENDING_FEATURES.iter().find(|(f, _)| f == feature);
            match (there, pending) {
                (true, Some(_)) => {
                    panic!("`{feature}` is a feature now: take it out of PENDING_FEATURES")
                }
                (false, None) => panic!(
                    "{}: `{feature}` is a feature of neither flint-player nor flint-cli",
                    flint_core::project::shown(&p.file)
                ),
                _ => {}
            }
            for on in player.get(feature).into_iter().flatten() {
                if let Some(needed) = by_feature.get(on.as_str()) {
                    assert!(
                        *needed == p.name || p.requires.contains_key(*needed),
                        "{}: flint-player's `{feature}` turns on `{on}`, so `{}` requires `{needed}`",
                        flint_core::project::shown(&p.file),
                        p.name
                    );
                }
            }
        }
    }
}

/// flint-cli builds each package the manifests name (#1333): its own
/// feature of that name turns flint-player's on, every crate the package
/// provides that flint-cli names is optional and turned on by it, and
/// `flint package list --built` knows the feature. No package is in every
/// build: `debug-hud` was, until its widgets moved to the kernel (#1583).
#[test]
fn flint_cli_has_each_packages_feature_and_forwards_it() {
    let player = features_of("flint-player");
    let cli = features_of("flint-cli");
    let manifest: toml::Table = std::fs::read_to_string(repo().join("crates/flint-cli/Cargo.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let deps = manifest["dependencies"].as_table().unwrap();
    for p in &engine_packages().packages {
        for feature in &p.features {
            assert!(
                crate::commands::absent::built_features().any(|(f, _)| f == feature),
                "absent::BUILT_FEATURES has no `{feature}`"
            );

            let on = cli
                .get(feature)
                .unwrap_or_else(|| panic!("flint-cli has no `{feature}` feature"));
            if player.contains_key(feature) {
                let forward = format!("flint-player/{feature}");
                assert!(
                    on.contains(&forward),
                    "flint-cli's `{feature}` lacks {forward}"
                );
            }
            for krate in p.provides.of(Kind::Crate) {
                let Some(dep) = deps.get(krate.as_str()) else {
                    continue;
                };
                let optional = dep.get("optional").and_then(|o| o.as_bool()) == Some(true);
                assert!(
                    optional,
                    "flint-cli links `{krate}` ({}'s) in every build",
                    p.name
                );
                let dep_on = format!("dep:{krate}");
                let reached = std::iter::once(feature.as_str())
                    .chain(on.iter().map(String::as_str))
                    .filter_map(|f| cli.get(f))
                    .flatten()
                    .any(|f| *f == dep_on);
                assert!(reached, "flint-cli's `{feature}` doesn't turn on {dep_on}");
            }
        }
    }
}
