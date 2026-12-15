//! `flint describe` (#2184): the engine as one document, every name in it
//! a join key.
//!
//! ```bash
//! flint describe            # a line a section: how many of each, and what's left out
//! flint describe --json     # the document
//! flint describe --files    # and the project's files: what each holds (#2185)
//! flint describe --files=map   # only their kinds, counts and the files each reaches (#2214)
//! flint describe --file scenes/track.scene.toml   # one of them in full, with values
//! flint describe --book      # the book's frame page: stages against perf phases (#2260)
//! ```
//!
//! With `--files` or `--file`, `project` gains the project's id, the
//! packages on, left out and its own, and `files[]` ([`files`]): each file
//! with its kind, a scene's or prefab's entities and components with their
//! owners and the file and line each is written at, a script's calls and
//! loads, and what each file reaches for, all joined to the sections
//! below by name. (Not `--project`: that is the global flag naming the
//! project's folder.) `--files=map` is the same `project` with each file
//! as its kind, counts and the files it reaches: the map a viewer draws
//! first, from which it asks `--file` for the one it zooms into.
//!
//! Someone learning the engine, or a tool drawing it, would otherwise run
//! six commands and join their output by guesswork. Here each part names
//! its owner by the name its owner's own entry carries: a crate, a script
//! module, a subsystem, a render feature, a debug key, an environment
//! switch and a callback each say `package`, which is a `packages[]`
//! entry's `name`; a script function says `module`, a `script_modules[]`
//! entry's `name`; a step stage says `within`, a `stages[]` entry's
//! `label`; a stage says `phase` (and `phases`), a `phases[]` entry's
//! `label`. Modules and public items of a crate stay
//! `tools/arch-analyzer`'s, joined by crate name.
//!
//! **The frame, two ways** (#2260): a package author thinks in the 17
//! `stages[]`, and the perf readout (F2, `--perf`, the perf report, a
//! hitch's line, a trace's `phases` track) in the 10 `phases[]`. Each stage
//! has its `doc` (its variant's doc comment, `Stage::doc`, so one text) and
//! the phase its subsystem calls are counted in, `flint_player::STAGE_PHASES`,
//! which a test holds to the player's frame. A stage is named for the work
//! it follows and a phase for the work it holds, so a subsystem at
//! `scripts` is timed under `physics`. `pre_render` is two calls in two
//! phases: `phases` lists both, `phase` is the last (`render`). Each phase
//! has its `doc` and `wait` (the swapchain's time, not the player's).
//!
//! **The older commands are views of this one.** Each section is built by
//! the function its command calls, so the two can't drift:
//!
//! | Section | Also printed by |
//! |---|---|
//! | `packages[]` | `flint package list --json` (each entry is its entry, and more) |
//! | `script_modules[]`, `script_api[]`, `callbacks[]` | `flint script api --json` |
//! | `env[]` | `flint env --json`, less the shell's values |
//! | `debug_keys[]` | `flint play --list-keys --json`, before any scene or input config |
//! | `components[]`, `scene_tables[]`, `archetypes[]` | `flint schema --list --json`, for what the project loads |
//!
//! **A line about each name** (#2236, [`glossary`]): `components[]`,
//! `scene_tables[]` and `archetypes[]` give each name a package provides
//! its schema's `description` (`doc`) and its fields' names (an
//! archetype's components): the project's schema where it loads one, else
//! the package's own (`from` says which), so a package the project leaves
//! out is explained too. `commands[]` gives each command path a manifest
//! names the line `flint --help` prints for it (`about`). `packages[]`'
//! name lists stay as they were; these are added beside them.
//!
//! **`packages[].script_functions` is the manifest's list**, not the
//! script API's: `[provides] script_functions` names a package module's
//! functions so a flint built without the package still knows them, and
//! the kernel's manifest has none (the completeness test, `owners.rs`,
//! refuses one). A function's package is its module's: join
//! `script_api[].module` to `script_modules[].package`.
//!
//! **`engine.commit`** is the commit this binary was built from, and
//! `engine.subdir` the folder of that checkout the engine is in: a game
//! carrying the engine as a subtree builds from its own repository, so the
//! commit is the game's and `subdir` is `engine` (null in the engine's own
//! checkout).
//!
//! **The packages are the project's** (the engine's manifests its schemas
//! come from, then the game's own `packages/`), as `[packages]` is held
//! to, so a package from outside the engine is listed like any other.
//! Each says whether this binary was built with it (`built`), whether the
//! project lets it in (`in_project`, and `left_out`: `off` for a standard
//! package set to `false`, `unlisted` for a feature it doesn't list), and
//! what a build without it still knows (`without`, its manifest's
//! `[without]`). The sections after it are this binary's: what was built
//! in, whatever the project lists.
//!
//! **`version`** is the document's shape: a section or field taken away
//! or changed in meaning moves it; one added doesn't.
//!
//! **`subsystems[]`** is each registered builder by package and order,
//! with `name`, the name its subsystem gives once built (#2204: a builder
//! registers it, `Registry::named_subsystem`, and the player holds the two
//! to each other), so a debug key's `owner` joins it (`player` for the
//! player's own). What it can't say yet: which stages a subsystem hears
//! (#2183).

use crate::output::{self, Answer};
use anyhow::Result;
use flint_core::package::{InUse, Kind, Package, Packages, Tier};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The document's shape: see the module docs.
pub const VERSION: u32 = 1;

mod book;
mod files;
mod glossary;

#[derive(clap::Args)]
pub struct DescribeArgs {
    /// The project's files too, under `project.files[]`: what each holds,
    /// where each part is written and what it reaches for (#2185). Every
    /// scene's entities and components, without their values.
    /// `--files=map`: each file's kind, counts and the files it reaches,
    /// no entities (#2214)
    #[arg(long, value_enum, value_name = "FORM", num_args = 0..=1,
          require_equals = true, default_missing_value = "detail")]
    pub files: Option<FilesForm>,

    /// One of the project's files in full, its path from the project root:
    /// `--files` with each component's values as the loaded scene holds
    /// them, the other files as path, kind and counts
    #[arg(long, value_name = "PATH")]
    pub file: Option<String>,

    /// Write the book's table of the stages against the perf phases, the
    /// stage-phases region of src/architecture/frame.md (#2260). DIR is the
    /// book (the folder holding `src/`); default `docs/book`
    #[arg(long, value_name = "DIR", num_args = 0..=1, default_missing_value = "docs/book",
          conflicts_with_all = ["files", "file", "check_book"])]
    pub book: Option<std::path::PathBuf>,

    /// As --book, but write nothing: exit 1 when the region is stale (CI)
    #[arg(long, value_name = "DIR", num_args = 0..=1, default_missing_value = "docs/book",
          conflicts_with_all = ["files", "file"])]
    pub check_book: Option<std::path::PathBuf>,
}

/// How much of each file `--files` gives.
#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
pub enum FilesForm {
    /// Every file in detail: entities, components, calls, reaches
    Detail,
    /// Each file's kind, counts and the files it reaches: the project's
    /// map, a fraction of the size
    Map,
}

pub fn run(args: DescribeArgs) -> Result<()> {
    if let Some(dir) = args.check_book.as_deref() {
        return book::run(dir, true);
    }
    if let Some(dir) = args.book.as_deref() {
        return book::run(dir, false);
    }
    let project = flint_core::project::Project::current()?;
    let read = super::package::project_packages(&project)?;
    let in_use = super::package::project_in_use()?;
    let schemas = glossary::Schemas::of(project_schemas(&project), &read);
    let mut doc = document(&read, in_use.as_ref(), &schemas, &crate::command_tree());
    let wanted = match args.file.as_deref() {
        Some(one) => Some(files::Wanted::One(one.trim_start_matches("./"))),
        None => args.files.map(|form| match form {
            FilesForm::Detail => files::Wanted::All,
            FilesForm::Map => files::Wanted::Map,
        }),
    };
    if let Some(wanted) = wanted {
        let described = files::describe(&project, &read, in_use.as_ref(), wanted)?;
        merge_project(&mut doc, described);
    }
    let text = text(&doc);
    output::emit(&Answer::new(text, doc).failed_if(read.failed()))
}

/// The schemas the project loads, as `flint schema --list` reads them (its
/// `flint.toml`'s list, `[packages]` applied); none when they don't
/// resolve, so every name is read from its package.
fn project_schemas(project: &flint_core::project::Project) -> flint_schema::SchemaRegistry {
    let at = project.root.join(flint_core::project::MANIFEST_FILE);
    flint_schema::SchemaRegistry::resolve(Some(&at), &[] as &[&std::path::Path])
        .map(|(registry, _)| registry)
        .unwrap_or_default()
}

/// The files' part laid into the document's `project`.
fn merge_project(doc: &mut Value, described: Value) {
    if let (Some(project), Value::Object(more)) = (doc["project"].as_object_mut(), described) {
        project.extend(more);
    }
}

/// The whole document, of the project's packages `read` and its
/// `[packages]` (`in_use`; `None`: every package is in), its names read
/// in `schemas` and its commands in `tree`, the run's whole parser.
pub(crate) fn document(
    read: &Packages,
    in_use: Option<&InUse>,
    schemas: &glossary::Schemas,
    tree: &clap::Command,
) -> Value {
    let kernel = read
        .packages
        .iter()
        .find(|p| p.tier == Tier::Kernel)
        .map(|p| p.name.as_str())
        .unwrap_or("engine");
    let listing = flint_player::script_system().api_listing();
    json!({
        "version": VERSION,
        "engine": engine(read, kernel),
        "project": project(read, in_use),
        "valid": !read.failed(),
        "problems": read.problems.iter().map(super::package::problem_json).collect::<Vec<_>>(),
        "packages": read.packages.iter().map(|p| package_entry(p, in_use)).collect::<Vec<_>>(),
        "crates": crates(read),
        "stages": stages(),
        "step_stages": step_stages(),
        "phases": phases(),
        "render_passes": render_passes(),
        "subsystems": subsystems(),
        "render_features": render_features(),
        "script_modules": script_modules(&listing, read),
        "script_api": script_api(&listing),
        "callbacks": callbacks(&listing, kernel),
        "env": env(kernel),
        "debug_keys": debug_keys(),
        "components": glossary::components(read, schemas),
        "scene_tables": glossary::scene_tables(read, schemas),
        "archetypes": glossary::archetypes(read, schemas),
        "commands": glossary::commands(read, tree),
    })
}

/// The engine this is: the commit its sources were built from (and the
/// folder of that checkout the engine is in: `engine` in a game carrying
/// it as a subtree, whose commit is the game's), and the kernel's API
/// version as the project's engine states it.
fn engine(read: &Packages, kernel: &str) -> Value {
    let manifest = read.get(kernel);
    json!({
        "package": kernel,
        "commit": flint_player::provenance::BUILD_COMMIT,
        "subdir": flint_player::provenance::BUILD_SUBDIR,
        "api": manifest.and_then(|p| p.api.clone()),
        "version": manifest.map(|p| p.version.clone()),
        "cli": env!("CARGO_PKG_VERSION"),
    })
}

/// Where the packages were read, and the `[packages]` that holds them.
fn project(read: &Packages, in_use: Option<&InUse>) -> Value {
    json!({
        "packages_dir": super::package::shown(&read.dir),
        "manifest": in_use.map(|u| super::package::shown(&u.manifest)),
        "lists_packages": in_use.is_some(),
    })
}

/// One package: `flint package list --json`'s entry, then whether this
/// binary has it, whether the project lets it in, and its `[without]`.
fn package_entry(p: &Package, in_use: Option<&InUse>) -> Value {
    let mut v = super::package::package_json(p);
    let left_out = in_use.and_then(|u| {
        if u.off.contains(&p.name) {
            Some("off")
        } else if !u.is_on(&p.name) {
            Some("unlisted")
        } else {
            None
        }
    });
    v["built"] = json!(super::package::is_built(p));
    v["in_project"] = json!(left_out.is_none());
    v["left_out"] = json!(left_out);
    v["without"] = json!({
        "does": p.without.does,
        "policies": p.without.policies,
    });
    v
}

/// Every crate a manifest's `[provides] crates` names, with its package.
fn crates(read: &Packages) -> Vec<Value> {
    read.packages
        .iter()
        .flat_map(|p| {
            p.provides
                .of(Kind::Crate)
                .iter()
                .map(move |c| json!({ "name": c, "package": p.name }))
        })
        .collect()
}

/// The frame's stages in order, each with how a subsystem hears it.
fn stages() -> Vec<Value> {
    use flint_package::Stage;
    Stage::ALL
        .iter()
        .enumerate()
        .map(|(order, stage)| {
            let (kind, heard_by) = match stage {
                Stage::FixedStep => ("fixed_step", "Subsystem::step, each step stage in turn"),
                Stage::PreRender => ("render", "Subsystem::frame_inputs and post_encode"),
                _ => ("update", "Subsystem::update"),
            };
            // The perf phases its subsystem calls are counted in (#2260):
            // `phase` the last of them (`pre_render`'s `post_encode`), all
            // of them in `phases`
            let phases: Vec<&str> = flint_player::Phase::of_stage(*stage)
                .iter()
                .map(|p| p.label())
                .collect();
            json!({
                "label": stage.label(),
                "order": order,
                "kind": kind,
                "heard_by": heard_by,
                // The host runs it, not the core's step (a capture skips it)
                "host": *stage == Stage::Clock,
                "doc": stage.doc(),
                "phase": phases.last(),
                "phases": phases,
            })
        })
        .collect()
}

/// The perf readout's phases in frame order (#2260): what F2, `--perf`,
/// the perf report, a hitch's line and a trace's `phases` track time,
/// each with what the player does in it and whether it is a wait on the
/// swapchain rather than the player's work.
fn phases() -> Vec<Value> {
    flint_player::Phase::ALL
        .iter()
        .enumerate()
        .map(|(order, phase)| {
            json!({
                "label": phase.label(),
                "order": order,
                "doc": phase.doc(),
                "wait": phase.is_wait(),
            })
        })
        .collect()
}

/// The stages of each fixed step, in order, all within `fixed_step`.
fn step_stages() -> Vec<Value> {
    flint_package::StepStage::ALL
        .iter()
        .enumerate()
        .map(|(order, stage)| {
            json!({
                "label": stage.label(),
                "order": order,
                "kind": "step",
                "within": flint_package::Stage::FixedStep.label(),
                "doc": stage.doc(),
            })
        })
        .collect()
}

/// The kernel's passes a frame capture names and a replay can step, in
/// frame order. Each effect's and style's pass is named by its effect or
/// style (`flint render --list-effects`, `--list-styles`).
fn render_passes() -> Vec<Value> {
    use flint_render::SteppedPass;
    SteppedPass::all()
        .enumerate()
        .map(|(order, pass)| {
            let kind = match pass {
                SteppedPass::Scene => "scene",
                SteppedPass::Shadow(_) => "shadow",
                _ => "style",
            };
            json!({ "label": pass.name(), "order": order, "kind": kind })
        })
        .collect()
}

/// Each scene subsystem builder the run's packages registered, by package
/// and the order the player asks them at a scene's entry, with the name of
/// the subsystem it builds (#2204): what `Subsystem::name` gives once a
/// scene builds it, so a profiler scope's or a debug-key group's `owner`
/// joins it. `null` for a builder registered without one.
fn subsystems() -> Vec<Value> {
    flint_player::packages::registry()
        .subsystem_builders()
        .enumerate()
        .map(|(order, b)| json!({ "name": b.name, "package": b.package, "order": order }))
        .collect()
}

/// Each render feature the run's packages registered, made (no device:
/// a maker makes no GPU object) to be named, then the view composer.
fn render_features() -> Vec<Value> {
    let features = flint_player::packages::registry().render_features();
    let made = features.make("describe", None);
    let mut out: Vec<Value> = features
        .packages()
        .zip(made.iter())
        .map(|(package, f)| json!({ "name": f.name(), "package": package, "kind": "feature" }))
        .collect();
    if let (Some(package), Some(composer)) = (
        features.composer_package(),
        features.composer("describe", None),
    ) {
        out.push(json!({ "name": composer.name(), "package": package, "kind": "view_composer" }));
    }
    out
}

/// Each script module the listing declares functions in, with the package
/// whose manifest provides it and when it is enabled.
fn script_modules(
    listing: &flint_script::api::registry::ApiListing,
    read: &Packages,
) -> Vec<Value> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut order: Vec<&str> = Vec::new();
    for e in &listing.declared {
        let n = counts.entry(e.module).or_insert(0);
        if *n == 0 {
            order.push(e.module);
        }
        *n += 1;
    }
    order
        .into_iter()
        .map(|module| {
            json!({
                "name": module,
                "package": read.owner(Kind::ScriptModule, module).map(|p| p.name.as_str()),
                "enabled_when": listing.enabled_when(module),
                "functions": counts[module],
            })
        })
        .collect()
}

/// Every function a script can call: `flint script api --json`'s entries.
fn script_api(listing: &flint_script::api::registry::ApiListing) -> Vec<Value> {
    listing
        .declared
        .iter()
        .map(|e| super::script::declared_json(e, listing))
        .chain(
            listing
                .undeclared
                .iter()
                .map(super::script::undeclared_json),
        )
        .collect()
}

/// The callbacks the engine calls on a script: the kernel's.
fn callbacks(listing: &flint_script::api::registry::ApiListing, kernel: &str) -> Vec<Value> {
    listing
        .callbacks
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "params": c.params,
                "required": c.required,
                "doc": c.doc,
                "package": kernel,
            })
        })
        .collect()
}

/// Every `FLINT_*` switch and the wgpu variables `flint env` shows, without
/// their values in this shell (the document is what the engine is, the
/// same in every shell): the kernel's table (`flint_core::env`).
fn env(kernel: &str) -> Vec<Value> {
    let entry = |mut v: Value, source: &str| {
        if let Some(m) = v.as_object_mut() {
            m.remove("value");
            m.remove("problem");
            m.insert("source".into(), json!(source));
            m.insert("package".into(), json!(kernel));
        }
        v
    };
    let flint = flint_core::env::statuses()
        .into_iter()
        .map(|s| entry(serde_json::to_value(s).unwrap_or(Value::Null), "flint"));
    let wgpu = flint_core::env::wgpu_statuses()
        .into_iter()
        .map(|s| entry(serde_json::to_value(s).unwrap_or(Value::Null), "wgpu"));
    flint.chain(wgpu).collect()
}

/// The debug keys before any scene, on their defaults: `--list-keys`'
/// table with no input config, each row with its package.
fn debug_keys() -> Vec<Value> {
    let groups = flint_player::packages::debug_key_groups();
    // The player's own are live in every scene; a package's only where its
    // subsystem is, and no scene is up
    let player = |_: &str| true;
    let scene = |_: &str| false;
    let table = flint_runtime::DebugKeyTable::build(
        groups.iter().enumerate().map(|(i, (_, g))| {
            let live: &dyn Fn(&str) -> bool = if i == 0 { &player } else { &scene };
            (*g, live)
        }),
        &flint_runtime::InputConfig::default(),
    );
    // Each row's package: its group's, the groups' rows in order
    let packages = groups
        .iter()
        .flat_map(|(package, g)| std::iter::repeat_n(*package, g.keys.len()));
    table
        .entries
        .iter()
        .zip(packages)
        .map(|(e, package)| {
            let mut v = serde_json::to_value(e).unwrap_or(Value::Null);
            v["key"] = json!(e.key_label());
            v["package"] = json!(package);
            v
        })
        .collect()
}

/// The sections that list things, in the document's order.
const SECTIONS: &[&str] = &[
    "packages",
    "crates",
    "stages",
    "step_stages",
    "phases",
    "render_passes",
    "subsystems",
    "render_features",
    "script_modules",
    "script_api",
    "callbacks",
    "env",
    "debug_keys",
    "components",
    "scene_tables",
    "archetypes",
    "commands",
];

/// The document in a few lines: a section a line, then the packages this
/// binary or the project leaves out.
fn text(doc: &Value) -> String {
    let mut out = String::new();
    let engine = &doc["engine"];
    out.push_str(&format!(
        "engine api {} at {}\n",
        engine["api"].as_str().unwrap_or("?"),
        engine["commit"]
            .as_str()
            .map(|c| &c[..c.len().min(12)])
            .unwrap_or("an unknown commit")
    ));
    for section in SECTIONS {
        let n = doc[*section].as_array().map_or(0, Vec::len);
        out.push_str(&format!("{section:16} {n}\n"));
    }
    let named = |pred: &dyn Fn(&Value) -> bool| -> Vec<String> {
        doc["packages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| pred(p))
            .map(|p| p["name"].as_str().unwrap_or("").to_string())
            .collect()
    };
    let unbuilt = named(&|p| p["built"] == false);
    if !unbuilt.is_empty() {
        out.push_str(&format!(
            "not built into this flint: {}\n",
            unbuilt.join(", ")
        ));
    }
    let off = named(&|p| p["in_project"] == false);
    if !off.is_empty() {
        out.push_str(&format!("left out by the project: {}\n", off.join(", ")));
    }
    if let Some(files) = doc["project"]["files"].as_array() {
        out.push_str(&files_text(&doc["project"], files));
    }
    out.push_str("(--json for the document)\n");
    out
}

/// The project's files: how many of each kind, then a line a file that
/// holds anything, and the one `--file` names in full.
fn files_text(project: &Value, files: &[Value]) -> String {
    let mut out = String::new();
    let by_kind: Vec<String> = files::KINDS
        .iter()
        .filter_map(|k| {
            let n = project["counts"][*k].as_u64().unwrap_or(0);
            (n > 0).then(|| format!("{n} {k}"))
        })
        .collect();
    out.push_str(&format!(
        "\nproject {} at {}: {} files ({})\n",
        project["id"].as_str().unwrap_or("(no id)"),
        project["root"].as_str().unwrap_or("?"),
        files.len(),
        by_kind.join(", ")
    ));
    for f in files {
        let counts = f["counts"].as_object();
        let Some(counts) = counts.filter(|c| c.values().any(|n| n.as_u64() > Some(0))) else {
            continue;
        };
        // Each list a file has, in one order, named in the singular for one
        const SAID: &[(&str, &str, &str)] = &[
            ("entities", "entity", "entities"),
            ("components", "component", "components"),
            ("tables", "table", "tables"),
            ("calls", "call", "calls"),
            ("declares", "declaration", "declarations"),
            ("reaches", "reach", "reaches"),
            ("flags", "flag", "flags"),
        ];
        let said: Vec<String> = SAID
            .iter()
            .filter_map(|(key, one, many)| {
                let n = counts.get(*key)?.as_u64().filter(|n| *n > 0)?;
                Some(format!("{n} {}", if n == 1 { one } else { many }))
            })
            .collect();
        out.push_str(&format!(
            "  {:8} {}  {}\n",
            f["kind"].as_str().unwrap_or(""),
            f["path"].as_str().unwrap_or(""),
            said.join(", ")
        ));
    }
    let one = project["file"].as_str();
    for f in files
        .iter()
        .filter(|f| one.is_some() && f["path"].as_str() == one)
    {
        out.push_str(&format!("\n{}\n", f["path"].as_str().unwrap_or("")));
        for e in f["entities"].as_array().into_iter().flatten() {
            let from = e["prefab"]["instance"]
                .as_str()
                .map(|i| format!(" (from [prefabs.{i}])"))
                .unwrap_or_default();
            out.push_str(&format!("  {}{from}\n", e["name"].as_str().unwrap_or("")));
            for c in e["components"].as_array().into_iter().flatten() {
                let owner = c["package"].as_str().unwrap_or("the game's own");
                let at: Vec<String> = c["written"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|w| match (w["file"].as_str(), w["line"].as_u64()) {
                        (Some(f), Some(l)) => format!("{f}:{l}"),
                        (Some(f), None) => f.to_string(),
                        _ => w["by"].as_str().unwrap_or("").to_string(),
                    })
                    .collect();
                out.push_str(&format!(
                    "    {:24} {:14} {}\n",
                    c["name"].as_str().unwrap_or(""),
                    owner,
                    at.join(" then ")
                ));
                for flag in c["flags"].as_array().into_iter().flatten() {
                    out.push_str(&format!(
                        "      {}[{}]: {}\n",
                        flag["severity"].as_str().unwrap_or(""),
                        flag["code"].as_str().unwrap_or(""),
                        flag["message"].as_str().unwrap_or("")
                    ));
                }
            }
        }
        for r in f["reaches"].as_array().into_iter().flatten() {
            out.push_str(&format!(
                "  reaches {} {} -> {}\n",
                r["kind"].as_str().unwrap_or(""),
                r["name"].as_str().unwrap_or(""),
                r["path"].as_str().unwrap_or("(not found)")
            ));
        }
    }
    out
}

/// The `owner` of the player's own debug keys: no subsystem's.
#[cfg(test)]
const DEBUG_KEYS_OF_THE_PLAYER: &str = "player";

/// Each reference in `doc` whose target has no entry: `crates[3].package:
/// no package `x``. What the join test holds to empty (#2184), and holds
/// to catch a planted break.
#[cfg(test)]
pub(crate) fn unresolved(doc: &Value) -> Vec<String> {
    let names = |section: &str, key: &str| -> std::collections::BTreeSet<String> {
        doc[section]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e[key].as_str().map(str::to_string))
            .collect()
    };
    let packages = names("packages", "name");
    let modules = names("script_modules", "name");
    let functions = names("script_api", "name");
    let crates = names("crates", "name");
    let stages = names("stages", "label");
    let phases = names("phases", "label");
    // A debug key's owner is a subsystem, or the player's own (#2204)
    let mut owners = names("subsystems", "name");
    owners.insert(DEBUG_KEYS_OF_THE_PLAYER.to_string());
    let mut out = Vec::new();
    let mut each =
        |section: &str, key: &str, targets: &std::collections::BTreeSet<String>, what| {
            for (i, e) in doc[section].as_array().into_iter().flatten().enumerate() {
                match &e[key] {
                    Value::String(s) if !targets.contains(s) => {
                        out.push(format!("{section}[{i}].{key}: no {what} `{s}`"))
                    }
                    Value::Null if section != "script_api" => {
                        out.push(format!("{section}[{i}].{key}: none"))
                    }
                    _ => {}
                }
            }
        };
    each("crates", "package", &packages, "package");
    each("subsystems", "package", &packages, "package");
    each("render_features", "package", &packages, "package");
    each("script_modules", "package", &packages, "package");
    each("callbacks", "package", &packages, "package");
    each("env", "package", &packages, "package");
    each("debug_keys", "package", &packages, "package");
    each("debug_keys", "owner", &owners, "subsystem");
    each("script_api", "module", &modules, "script module");
    each("step_stages", "within", &stages, "stage");
    each("stages", "phase", &phases, "phase");
    each("components", "package", &packages, "package");
    each("scene_tables", "package", &packages, "package");
    each("archetypes", "package", &packages, "package");
    each("commands", "package", &packages, "package");
    // Every subsystem is named (#2204)
    for (i, e) in doc["subsystems"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        if !e["name"].is_string() {
            out.push(format!("subsystems[{i}].name: none"));
        }
    }
    // Every phase a stage's calls are counted in (#2260)
    for (i, s) in doc["stages"].as_array().into_iter().flatten().enumerate() {
        let listed = s["phases"].as_array();
        if listed.is_none_or(|l| l.is_empty()) {
            out.push(format!("stages[{i}].phases: none"));
        }
        for p in listed.into_iter().flatten() {
            let p = p.as_str().unwrap_or("");
            if !phases.contains(p) {
                out.push(format!("stages[{i}].phases: no phase `{p}`"));
            }
        }
    }
    // Each name a package's list gives has its entry, of its package (#2236)
    let described: Vec<(Kind, std::collections::BTreeSet<(String, String)>)> = [
        Kind::Component,
        Kind::SceneTable,
        Kind::Archetype,
        Kind::Command,
    ]
    .into_iter()
    .map(|kind| {
        let entries = doc[kind.key()]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| Some((e["package"].as_str()?.into(), e["name"].as_str()?.into())))
            .collect();
        (kind, entries)
    })
    .collect();
    // A package's own lists: what it requires, and of a package this flint
    // has, the crates, modules and functions it says it provides
    for (i, p) in doc["packages"].as_array().into_iter().flatten().enumerate() {
        let name = p["name"].as_str().unwrap_or("");
        for req in p["requires"]
            .as_object()
            .into_iter()
            .flat_map(serde_json::Map::keys)
        {
            if !packages.contains(req) {
                out.push(format!(
                    "packages[{i}] ({name}).requires: no package `{req}`"
                ));
            }
        }
        let list = |key: &str| -> Vec<String> {
            p[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        };
        for (kind, entries) in &described {
            for n in list(kind.key()) {
                if !entries.contains(&(name.to_string(), n.clone())) {
                    out.push(format!(
                        "packages[{i}] ({name}).{0}: no {1} `{n}` in {0}[]",
                        kind.key(),
                        kind.noun()
                    ));
                }
            }
        }
        for c in list(Kind::Crate.key()) {
            if !crates.contains(&c) {
                out.push(format!("packages[{i}] ({name}).crates: no crate `{c}`"));
            }
        }
        if p["built"] != true {
            continue;
        }
        for m in list(Kind::ScriptModule.key()) {
            if !modules.contains(&m) {
                out.push(format!(
                    "packages[{i}] ({name}).script_modules: no script module `{m}`"
                ));
            }
        }
        for f in list(Kind::ScriptFunction.key()) {
            if !functions.contains(&f) {
                out.push(format!(
                    "packages[{i}] ({name}).script_functions: no function `{f}`"
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_core::package;

    fn root() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn repo() -> Packages {
        Packages::read(&root().join(package::PACKAGES_DIR))
    }

    /// The repository's schemas as its `flint.toml` lists them, and every
    /// package's.
    fn schemas(read: &Packages) -> glossary::Schemas {
        let at = root().join(flint_core::project::MANIFEST_FILE);
        let (project, _) =
            flint_schema::SchemaRegistry::resolve(Some(&at), &[] as &[&std::path::Path]).unwrap();
        glossary::Schemas::of(project, read)
    }

    fn doc() -> Value {
        let read = repo();
        document(&read, None, &schemas(&read), &crate::stock_command())
    }

    fn entry<'a>(doc: &'a Value, section: &str, name: &str) -> &'a Value {
        doc[section]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == name)
            .unwrap_or_else(|| panic!("no {name} in {section}[]"))
    }

    /// #2236's done-when: every name a package provides has a line, read
    /// from the project where it loads the schema; a command of a package
    /// this binary has, the line its help prints.
    #[test]
    fn every_name_a_package_provides_has_its_line() {
        let doc = doc();
        for section in ["components", "scene_tables", "archetypes"] {
            for e in doc[section].as_array().unwrap() {
                assert!(
                    e["doc"].as_str().is_some_and(|d| !d.trim().is_empty()),
                    "{section}: {} ({}) has no doc",
                    e["name"],
                    e["package"]
                );
                assert_eq!(e["from"], "project", "{section}: {}", e["name"]);
            }
        }
        let built: std::collections::BTreeSet<&str> = doc["packages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["built"] == true)
            .filter_map(|p| p["name"].as_str())
            .collect();
        for e in doc["commands"].as_array().unwrap() {
            if built.contains(e["package"].as_str().unwrap()) {
                assert!(e["about"].is_string(), "command {} has no about", e["name"]);
            }
        }
        assert_eq!(
            entry(&doc, "components", "transform")["fields"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|f| *f == "position")
                .count(),
            1
        );
        assert!(entry(&doc, "archetypes", "player")["components"]
            .as_array()
            .unwrap()
            .contains(&json!("transform")));
        assert!(doc["engine"].as_object().unwrap().contains_key("subdir"));
    }

    /// A package the project leaves out has no schema in the project's
    /// registry: its names are read from its own folder, and say so.
    #[test]
    fn a_left_out_packages_names_are_read_from_its_own_folder() {
        let read = repo();
        // The kernel's schemas alone: what a project leaving every
        // package out loads
        let kernel =
            flint_schema::SchemaRegistry::load_from_directories(&[root().join("schemas")]).unwrap();
        let schemas = glossary::Schemas::of(kernel, &read);
        let doc = document(&read, None, &schemas, &crate::stock_command());
        let mine = entry(&doc, "components", "transform");
        assert_eq!(mine["from"], "project");
        for (section, name, package) in [
            ("components", "living_prop", "living"),
            ("components", "music_session", "music"),
            ("scene_tables", "wooze", "living"),
        ] {
            let e = entry(&doc, section, name);
            assert_eq!(e["package"], package, "{name}");
            assert_eq!(e["from"], "package", "{name}");
            assert!(e["doc"].is_string(), "{name} has no doc");
            assert!(!e["fields"].as_array().unwrap().is_empty(), "{name}");
        }
        assert_eq!(unresolved(&doc), Vec::<String>::new());
    }

    /// `flint schema --list --json` and the sections say the same of what
    /// both list: one registry, read by both.
    #[test]
    fn the_schema_list_and_the_sections_agree() {
        let read = repo();
        let schemas = schemas(&read);
        let doc = document(&read, None, &schemas, &crate::stock_command());
        let list = super::super::schema_export::list_json(&schemas.project, &[]);
        let mut compared = 0;
        for (listed, section, of) in [
            ("components", "components", "fields"),
            ("tables", "scene_tables", "fields"),
            ("archetypes", "archetypes", "components"),
        ] {
            for l in list[listed].as_array().unwrap() {
                let Some(e) = doc[section]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|e| e["name"] == l["name"])
                else {
                    // The examples' room-builder layer: no package's
                    continue;
                };
                assert_eq!(e["doc"], l["description"], "{}", l["name"]);
                assert_eq!(e[of], l[of], "{}", l["name"]);
                compared += 1;
            }
        }
        // Every package's that the repository loads (67 on 2026-12-09)
        assert!(compared > 50, "compared only {compared}");
    }

    /// A command's `about` is the line `--help` prints for it, in its
    /// parent's list.
    #[test]
    fn each_commands_about_is_the_line_its_parents_help_prints() {
        let doc = doc();
        let tree = crate::stock_command();
        let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        for e in doc["commands"].as_array().unwrap() {
            let Some(about) = e["about"].as_str() else {
                continue;
            };
            let name = e["name"].as_str().unwrap();
            let mut words: Vec<&str> = name.split_whitespace().collect();
            let last = words.pop().unwrap();
            let mut parent = tree.clone();
            for w in &words {
                parent = parent.find_subcommand(w).unwrap().clone();
            }
            if parent.find_subcommand(last).unwrap().is_hide_set() {
                continue;
            }
            let help = flat(&parent.render_help().to_string());
            let line = flat(&format!("{last} {about}"));
            assert!(
                help.contains(&line),
                "`{name}`: `{line}` not in its parent's help"
            );
        }
        assert_eq!(
            glossary::about(&tree, "render").as_deref(),
            tree.find_subcommand("render")
                .and_then(|c| c.get_about())
                .map(|s| s.to_string())
                .as_deref()
        );
        assert_eq!(glossary::about(&tree, "no such command"), None);
    }

    #[test]
    fn every_name_a_section_points_at_has_an_entry() {
        let doc = doc();
        assert_eq!(unresolved(&doc), Vec::<String>::new());
        for section in SECTIONS {
            assert!(
                doc[*section].as_array().is_some_and(|a| !a.is_empty())
                    || (*section == "subsystems" || *section == "render_features"),
                "{section} is empty"
            );
        }
        assert_eq!(doc["version"], VERSION);
        assert_eq!(doc["stages"].as_array().unwrap().len(), 17);
        assert_eq!(doc["phases"].as_array().unwrap().len(), 10);
    }

    /// The join test fails on a name with no entry: one planted in each
    /// kind of reference.
    #[test]
    fn a_name_with_no_entry_is_unresolved() {
        let clean = doc();
        let planted = |edit: &dyn Fn(&mut Value), says: &str| {
            let mut doc = clean.clone();
            edit(&mut doc);
            let found = unresolved(&doc);
            assert!(found.iter().any(|f| f.contains(says)), "{says}: {found:?}");
        };
        planted(
            &|d| d["crates"][0]["package"] = json!("nowhere"),
            "no package `nowhere`",
        );
        planted(
            &|d| d["debug_keys"][0]["owner"] = json!("noone"),
            "no subsystem `noone`",
        );
        planted(
            &|d| d["subsystems"][0]["name"] = Value::Null,
            "subsystems[0].name: none",
        );
        planted(
            &|d| d["script_api"][0]["module"] = json!("nomodule"),
            "no script module `nomodule`",
        );
        planted(
            &|d| d["step_stages"][0]["within"] = json!("nostage"),
            "no stage `nostage`",
        );
        planted(
            &|d| d["stages"][3]["phase"] = json!("nophase"),
            "no phase `nophase`",
        );
        planted(
            &|d| d["stages"][16]["phases"][0] = json!("elsewhere"),
            "stages[16].phases: no phase `elsewhere`",
        );
        planted(
            &|d| d["env"][0]["package"] = Value::Null,
            "env[0].package: none",
        );
        planted(
            &|d| {
                let name = d["script_modules"][0]["name"].clone();
                d["script_modules"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|m| m["name"] != name);
            },
            "no script module",
        );
        planted(
            &|d| {
                d["packages"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|p| p["name"] != "procgen");
            },
            "no package `procgen`",
        );
        planted(
            &|d| {
                d["components"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|c| c["name"] != "transform");
            },
            "(engine).components: no component `transform` in components[]",
        );
        planted(
            &|d| d["commands"][0]["package"] = json!("nowhere"),
            "commands[0].package: no package `nowhere`",
        );
    }

    /// Each section is the command's own: the script functions are `flint
    /// script api --json`'s entries, the packages `flint package list
    /// --json`'s with fields added.
    #[test]
    fn sections_are_the_older_commands_entries() {
        let doc = doc();
        let listing = flint_player::script_system().api_listing();
        let api = super::super::script::to_json(&listing);
        assert_eq!(doc["script_api"], api["functions"]);
        let read = repo();
        let living = read.get("living").unwrap();
        let listed = super::super::package::package_json(living);
        let entry = doc["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "living")
            .unwrap();
        for (k, v) in listed.as_object().unwrap() {
            assert_eq!(&entry[k], v, "{k}");
        }
        assert_eq!(entry["without"]["does"], "stand still");
    }

    /// #2184's done-when: a game whose flint.toml sets a standard package
    /// to `false` gets that package marked left out, with its `[without]`.
    #[test]
    fn a_standard_package_set_to_false_is_left_out_with_its_without_line() {
        let read = repo();
        // The ocean: standard, with a `does` line, and no package requires
        // it (the 2d template sets it to false)
        let with_does = read.get("ocean").expect("the ocean's manifest");
        assert_eq!(with_does.tier, Tier::Standard);
        assert!(with_does.without.does.is_some());
        let dir = std::env::temp_dir().join(format!("flint-describe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("flint.toml");
        let toml: toml::Value = toml::from_str(&format!("{} = false", with_does.name)).unwrap();
        let list = package::PackageList::read(&toml, &file).unwrap();
        let in_use = InUse::resolve(&list, &read).unwrap();
        let doc = document(
            &read,
            Some(&in_use),
            &schemas(&read),
            &crate::stock_command(),
        );
        let entry = doc["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == with_does.name.as_str())
            .unwrap();
        assert_eq!(entry["in_project"], false);
        assert_eq!(entry["left_out"], "off");
        assert_eq!(entry["without"]["does"], json!(with_does.without.does));
        assert_eq!(doc["project"]["lists_packages"], true);
        // A feature package it doesn't list is left out too, as unlisted
        let living = doc["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "living")
            .unwrap();
        assert_eq!(living["left_out"], "unlisted");
        let engine = doc["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "engine")
            .unwrap();
        assert_eq!(engine["in_project"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_stages_are_the_frames_in_order_with_the_step_inside_fixed_step() {
        let doc = doc();
        let labels: Vec<&str> = doc["stages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["label"].as_str().unwrap())
            .collect();
        assert_eq!(labels.first(), Some(&"clock"));
        assert_eq!(labels.last(), Some(&"pre_render"));
        let fixed = labels.iter().position(|l| *l == "fixed_step").unwrap();
        assert_eq!(labels[fixed - 1], "scripts");
        let steps: Vec<&str> = doc["step_stages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["label"].as_str().unwrap())
            .collect();
        assert_eq!(steps, ["control", "sync_in", "forces", "integrate"]);
        assert_eq!(doc["render_passes"][0]["label"], "Scene");
    }

    /// Each stage says what has happened by then (its doc comment) and
    /// which perf phase its time is in; the phases say what they hold and
    /// which are waits (#2260).
    #[test]
    fn each_stage_says_its_doc_and_the_phase_its_time_is_counted_in() {
        let doc = doc();
        let stage = |label: &str| -> Value {
            doc["stages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["label"] == label)
                .unwrap()
                .clone()
        };
        for s in doc["stages"].as_array().unwrap() {
            assert!(s["doc"].as_str().is_some_and(|d| d.len() > 20), "{s}");
            assert!(s["phase"].is_string(), "{s}");
        }
        for s in doc["step_stages"].as_array().unwrap() {
            assert!(s["doc"].as_str().is_some_and(|d| d.len() > 20), "{s}");
        }
        assert_eq!(
            stage("scripts")["doc"],
            "After `on_update`, before the fixed physics steps."
        );
        // The names that mislead: each stage's time is in the next phase
        assert_eq!(stage("scripts")["phase"], "physics");
        assert_eq!(stage("physics")["phase"], "script ui");
        assert_eq!(stage("script_ui")["phase"], "anim/fx");
        assert_eq!(stage("pre_render")["phases"], json!(["sync", "render"]));
        assert_eq!(stage("pre_render")["phase"], "render");

        let phases: Vec<&str> = doc["phases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["label"].as_str().unwrap())
            .collect();
        assert_eq!(
            phases,
            [
                "input",
                "scripts",
                "physics",
                "script ui",
                "anim/fx",
                "sync",
                "acquire",
                "render",
                "hud",
                "present"
            ]
        );
        let waits: Vec<&str> = doc["phases"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["wait"] == true)
            .map(|p| p["label"].as_str().unwrap())
            .collect();
        assert_eq!(waits, ["acquire", "present"]);
        assert!(doc["phases"][2]["doc"]
            .as_str()
            .unwrap()
            .contains("fixed physics steps"));
    }
}
