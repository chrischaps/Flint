//! `flint init`: start a game project (#707).
//!
//! The project is the game-repo pattern, written from the files under
//! `crates/flint-cli/templates/`, which are compiled into the binary:
//! a `flint.toml` manifest (ADR 0114) naming the schemas, the start scene
//! and the input config; a lit scene with a `[camera]`; a script-drawn HUD;
//! an input layer; packing rules; an empty game `schemas/` (the engine's
//! are named, never copied); and an agent guide that names only what the
//! project and this binary hold (`tests/init_cli.rs` checks that it does).
//!
//! `--engine` says where the engine's schemas come from:
//!
//! - `path` (the default): the Flint checkout this binary was built from, or
//!   `--engine-path`, named by absolute path. The printed commands work at
//!   once, with no git and no network.
//! - `subtree`: `engine/schemas`, the pattern the games use. This command
//!   runs no git, so it prints the `git subtree add` to run, and says that
//!   nothing loads until it has been.
//! - `none`: only the game's own `schemas/`. Scenes validate and render
//!   (a component is a table with or without a schema), but an engine
//!   archetype resolves to nothing, so the output doesn't offer `play`.
//!
//! `--package <name>` (#1562) adds a package of the game's own to an
//! existing project instead: `packages/<name>/` with its manifest
//! (`tier = "game"`), a component's schema and a crate whose player part
//! turns each entity with the component and declares a script module, and
//! whose command lists them. It adds the `[packages]` line when flint.toml
//! has the table. `flint build` then builds it into the game's binaries.
//!
//! Nothing is ever deleted or overwritten: a directory with files in it is
//! refused unless `--force`, and with `--force` a file already there is kept.

use crate::output::say;
use anyhow::{bail, Context, Result};
use flint_core::package::{self, Package, Packages, Tier};
use std::fs;
use std::path::{Path, PathBuf};

mod scene_cut;

#[derive(clap::Args)]
pub struct InitArgs {
    /// The directory to create. Its last part is the project's name. With
    /// `--package`, the project to add the package to (default `.`)
    #[arg(required_unless_present = "package")]
    pub name: Option<String>,

    /// Add a package of the game's own to the project instead:
    /// `packages/<NAME>/` with a manifest, a component, a script module, a
    /// command and the crate that holds them, which `flint build` builds in
    #[arg(long, value_name = "NAME", conflicts_with_all = ["template", "engine", "engine_path"])]
    pub package: Option<String>,

    /// What the first scene is: `walk` (a first-person player in a lit
    /// 3D scene), `blank` (a lit ground, one box, no player) or `2d`
    /// (sprites under an orthographic camera, one of them steered)
    #[arg(long, value_enum, default_value_t = Template::Walk)]
    pub template: Template,

    /// Where the engine's schemas come from: `path` (a Flint checkout on
    /// this machine, named by path; works at once), `subtree` (`engine/`
    /// inside the game; prints the `git subtree add` to run first) or
    /// `none` (no engine named)
    #[arg(long, value_enum, default_value_t = EngineMode::Path)]
    pub engine: EngineMode,

    /// With `--engine path`: the Flint checkout to name. Without it, the
    /// one this binary was built from
    #[arg(long, value_name = "DIR")]
    pub engine_path: Option<PathBuf>,

    /// Write into a directory that already holds files. A file already
    /// there is kept as it is; nothing is overwritten or deleted
    #[arg(long)]
    pub force: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Template {
    Walk,
    Blank,
    #[value(name = "2d")]
    TwoD,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum EngineMode {
    Subtree,
    Path,
    None,
}

/// A template file: where it goes in the project, and its text.
type File = (&'static str, &'static str);

macro_rules! template {
    ($path:literal) => {
        include_str!(concat!("../../templates/", $path))
    };
}

/// Where each template's first scene goes.
const SCENE: &str = "scenes/main.scene.toml";

/// In every project, whatever the template.
const SHARED: &[File] = &[
    ("flint.toml", template!("shared/flint.toml")),
    ("CLAUDE.md", template!("shared/guide.md")),
    ("AGENTS.md", template!("shared/agents.md")),
    ("bundle.toml", template!("shared/bundle.toml")),
    ("config/input.toml", template!("shared/config/input.toml")),
    ("ui/pause.ui.toml", template!("shared/ui/pause.ui.toml")),
    (
        "ui/pause.style.toml",
        template!("shared/ui/pause.style.toml"),
    ),
    (".gitignore", template!("shared/gitignore")),
    // Folders git would not keep empty. The game's schemas start empty:
    // the engine's are named by flint.toml, not copied.
    ("schemas/components/.gitkeep", ""),
    ("schemas/archetypes/.gitkeep", ""),
    ("renders/.gitignore", "*\n!.gitignore\n"),
];

/// The engine's menu helpers (#731), which every template's HUD imports
/// (`import "menu"`). The search finds `scripts/lib/` in the project, then
/// in `engine/`, never in a checkout named by path, so a project with no
/// `engine/` carries this copy of the engine's own file (#1228). With
/// `--engine subtree` the engine's is found and nothing is copied.
const MENU_LIB: File = (
    "scripts/lib/menu.rhai",
    concat!(
        "// A copy of the engine's scripts/lib/menu.rhai, written by `flint init`.\n",
        "// Once the engine is a subtree at engine/, delete it: the same import\n",
        "// then finds the engine's own, which follows engine updates.\n",
        "//\n",
        include_str!("../../../../scripts/lib/menu.rhai")
    ),
);

impl Template {
    fn name(self) -> &'static str {
        match self {
            Template::Walk => "walk",
            Template::Blank => "blank",
            Template::TwoD => "2d",
        }
    }

    fn files(self) -> &'static [File] {
        match self {
            Template::Walk => &[
                (
                    "scenes/main.scene.toml",
                    template!("walk/scenes/main.scene.toml"),
                ),
                ("scripts/hud.rhai", template!("walk/scripts/hud.rhai")),
            ],
            Template::Blank => &[
                (
                    "scenes/main.scene.toml",
                    template!("blank/scenes/main.scene.toml"),
                ),
                ("scripts/hud.rhai", template!("blank/scripts/hud.rhai")),
            ],
            Template::TwoD => &[
                (
                    "scenes/main.scene.toml",
                    template!("2d/scenes/main.scene.toml"),
                ),
                ("scripts/hud.rhai", template!("2d/scripts/hud.rhai")),
                ("scripts/player.rhai", template!("2d/scripts/player.rhai")),
            ],
        }
    }

    /// The text of the template's first scene, [`SCENE`].
    fn scene(self) -> &'static str {
        self.files()
            .iter()
            .find(|(path, _)| *path == SCENE)
            .map_or("", |(_, text)| text)
    }

    /// One sentence for the agent guide's opening.
    fn blurb(self) -> &'static str {
        match self {
            Template::Walk => {
                "The first scene is a ring of standing stones round a lit plinth, with a first-person player who starts outside the ring, facing it."
            }
            Template::Blank => {
                "The first scene is a lit ground and one box, with a camera and no player: a clean start."
            }
            Template::TwoD => {
                "The first scene is 2D: flat sprites under an orthographic camera, one of them steered with WASD."
            }
        }
    }

    /// The lines under flint.toml's `[packages]` (ADR 0138 decision 7,
    /// #1624). A 2D game leaves out the standard packages a flat game has
    /// no use for, each line saying what it takes; it keeps sound, procgen,
    /// the F3 panels, animation and flipbooks, and lists `sprite`, which
    /// draws its scene (#1665), as a range on the version the engine
    /// carries (`sprite = "^0.1.0"`, #2173): what `flint package add`
    /// writes, so `flint package update sprite` has a line to move. The
    /// others write none: every standard package is in.
    fn packages(self, version_of: &dyn Fn(&str) -> String) -> String {
        match self {
            Template::TwoD => concat!(
                "physics = false        # bodies, colliders, joints, raycasts, 2D velocity, nav: delete to get physics back\n",
                "first-person = false   # the walker and its eye (needs physics): delete with physics' line\n",
                "rig = false            # skeletons, node clips, IK: delete for a skinned model\n",
                "particles = false      # emitters and effects: delete to get particles back\n",
                "terrain = false        # heightmap ground: delete to get terrain back\n",
                "grass = false          # compute grass on a ground: delete to get grass back\n",
                "panels = false         # comic panels, the frame as a page of views: delete to get panels back\n",
                "ocean = false          # the sea, lakes and rivers: delete to get water back\n",
                "invert = false         # the invert style, a picture's negative: delete to get it back\n",
                "palette-style = false  # the palette style, the frame in a palette's colours: delete to get it back\n",
                "contour = false        # the contour style, ink lines round the scene's shapes: delete to get it back\n",
                "kuwahara = false       # the Kuwahara style and its ink_wash look, the frame in brush pools: delete to get it back\n",
                "display-bloom = false  # the display bloom style, a glow across glyph cells: delete to get it back\n",
                "reality = false        # the reality styles (matrix, blood, drunk, tron, underwater): delete to get them back\n",
                "watercolor = false     # the watercolor style, its watercolor_style component and its look: delete to get them back\n",
                "pencil = false         # the pencil style, its pencil_style component and its five looks: delete to get them back\n",
                "ascii = false          # the ASCII style, its ascii_style component, its edges debug view and its two looks: delete to get them back\n",
                "user-styles = false    # a scene's own styles, styles/*.shader.toml: delete to get them back\n",
            )
            .to_string()
                + ranged(TWO_D_RANGED, version_of).as_str(),
            _ => String::new(),
        }
    }
}

/// The 2d template's line that lists a package by a range on the version
/// the engine carries: `{version}` is filled in, the comment kept aligned.
const TWO_D_RANGED: &str =
    "sprite = \"^{version}\"   # sprites, their 2D text and fills: the scene draws with it\n";

/// `line` (a template line naming a package and `{version}`) with the
/// version `version_of` gives for that package, its comment at column 24.
fn ranged(line: &str, version_of: &dyn Fn(&str) -> String) -> String {
    let name = line.split(" = ").next().unwrap_or_default();
    let (key, comment) = line.split_once('#').unwrap_or((line, ""));
    let key = key.trim_end().replace("{version}", &version_of(name));
    format!("{key:<23}#{comment}")
}

impl Template {
    /// What the guide's file table adds about `scripts/`.
    fn scripts_note(self) -> &'static str {
        match self {
            Template::TwoD => "`scripts/player.rhai` steers the player sprite.",
            _ => "",
        }
    }

    /// The web page's controls line.
    fn controls(self) -> &'static str {
        match self {
            Template::Walk => {
                "WASD to walk, mouse to look, Space to jump, H for help, Esc to pause"
            }
            Template::Blank => "H for help, Esc to pause",
            Template::TwoD => "WASD to move, H for help, Esc to pause",
        }
    }

    /// What the scene shows, for the printed summary.
    fn scene_line(self) -> &'static str {
        match self {
            Template::Walk => "a lit ring of stones, a [camera], and a player facing it",
            Template::Blank => "a lit ground, one box and a [camera]",
            Template::TwoD => "sprites under an orthographic [camera], one steered with WASD",
        }
    }
}

/// A path as a manifest and a shell both take it: forward slashes.
fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// The Flint tree this binary was built from, as `flint bundle` finds it.
fn built_from() -> PathBuf {
    let cli = Path::new(env!("CARGO_MANIFEST_DIR"));
    cli.parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| cli.join("../.."))
}

/// The engine checkout `--engine path` names, checked to be one.
fn engine_checkout(given: Option<&Path>) -> Result<PathBuf> {
    let (dir, whose) = match given {
        Some(dir) => (
            std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf()),
            "--engine-path",
        ),
        None => (built_from(), "the checkout this flint was built from"),
    };
    if !dir.join("schemas/components/transform.toml").is_file() {
        bail!(
            "no Flint checkout at {} ({whose}): it has no schemas/components/transform.toml.\n\
             Name one with --engine-path <dir>, or use --engine subtree to carry the engine \
             inside the game.",
            slashed(&dir)
        );
    }
    Ok(dir)
}

/// The project's name from the directory asked for, and an id made of it.
fn names(dir: &Path) -> Result<(String, String)> {
    let named = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .or_else(|| {
            // `.` or a path ending in `..`: the directory's real name
            let full = std::path::absolute(dir).ok()?;
            let full = fs::canonicalize(&full).unwrap_or(full);
            full.file_name().map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    if named.is_empty() {
        bail!("{}: not a name for a project directory", dir.display());
    }
    // The name is written into TOML strings, a script string and Markdown
    if let Some(bad) = named
        .chars()
        .find(|c| !(c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.')))
    {
        bail!(
            "project name `{named}`: `{bad}` can't be part of one (letters, digits, spaces, `-`, `_` and `.` can)"
        );
    }
    let mut id = String::new();
    for c in named.chars() {
        if c.is_ascii_alphanumeric() {
            id.push(c.to_ascii_lowercase());
        } else if !id.ends_with('_') && !id.is_empty() {
            id.push('_');
        }
    }
    let id = id.trim_end_matches('_').to_string();
    Ok((named, if id.is_empty() { "game".into() } else { id }))
}

/// Whether `dir` holds anything.
fn has_files(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some())
}

/// `text` with each `{{key}}` replaced. Values are filled in the order
/// given, so a value may itself hold a later key.
fn fill(text: &str, values: &[(&str, &str)]) -> String {
    let mut out = text.to_string();
    for (key, value) in values {
        out = out.replace(&format!("{{{{{key}}}}}"), value);
    }
    out
}

impl InitArgs {
    /// The project's directory, as given.
    fn dir(&self) -> &str {
        self.name.as_deref().unwrap_or(".")
    }
}

/// The version of the package `name` the project's engine carries: an
/// `--engine path` checkout's manifest, else the one compiled into this
/// binary (a subtree isn't there yet when init runs; it is pulled from the
/// tree this binary was built from).
fn carried_version(mode: EngineMode, engine_path: Option<&Path>, name: &str) -> String {
    let on_disk = match mode {
        EngineMode::Path => engine_checkout(engine_path).ok().and_then(|root| {
            let file = root.join("packages").join(name).join("package.toml");
            flint_core::package::read(&file).ok().map(|p| p.version)
        }),
        _ => None,
    };
    on_disk
        .or_else(|| super::absent::carried_version(name))
        .unwrap_or_else(|| "0.1.0".into())
}

pub fn run(args: InitArgs) -> Result<()> {
    if let Some(package) = &args.package {
        return add_package(Path::new(args.dir()), package, args.force);
    }
    let dir = Path::new(args.dir());
    if args.engine_path.is_some() && args.engine != EngineMode::Path {
        bail!("--engine-path goes with --engine path");
    }
    if dir.is_file() {
        bail!("{} is a file", dir.display());
    }
    if has_files(dir) && !args.force {
        bail!(
            "{} already holds files. Name a new directory, or pass --force to write \
             the project into it (a file already there is kept, never overwritten).",
            dir.display()
        );
    }
    let (name, id) = names(dir)?;

    // Where the engine's schemas are, as flint.toml names them
    let engine_dir = match args.engine {
        EngineMode::Path => Some(slashed(&engine_checkout(args.engine_path.as_deref())?)),
        EngineMode::Subtree => Some("engine".to_string()),
        EngineMode::None => None,
    };
    // The standard packages this flint lacks, which it would refuse the
    // project for listing (#2189): of the engine named by path, else of the
    // tree this flint was built from
    let lacking = standard_lacking(
        match args.engine {
            EngineMode::Path => engine_dir.as_deref().map(Path::new),
            _ => None,
        },
        crate::commands::package::lacks_package,
    );
    write_project(
        &args,
        engine_dir.as_deref(),
        &lacking,
        &this_flint(),
        (&name, &id),
    )
}

/// The project, written for a flint that lacks the standard packages
/// `lacking` (the running one's, from [`run`]; any set, in a test).
fn write_project(
    args: &InitArgs,
    engine_dir: Option<&str>,
    lacking: &[Package],
    flint: &str,
    (name, id): (&str, &str),
) -> Result<()> {
    let dir = Path::new(args.dir());
    let schemas = match engine_dir {
        Some(engine) => format!("[\"{engine}/schemas\", \"schemas\"]"),
        None => "[\"schemas\"]".to_string(),
    };
    // A bundle holds the engine's schemas at engine/schemas wherever they
    // came from, so a path outside the game is mounted there
    let bundle_engine = match (args.engine, engine_dir) {
        (EngineMode::Path, Some(engine)) => format!(
            "\n# The engine's schemas live outside this project (flint.toml names them by\n\
             # path), so they are packed from there to engine/schemas in the bundle.\n\
             schemas = [\"engine/schemas\", \"schemas\"]\n\n\
             [mount]\n\"engine/schemas\" = \"{engine}/schemas\"\n"
        ),
        _ => String::new(),
    };
    let (engine_section, schemas_section, script_docs) = match args.engine {
        EngineMode::Path => (
            template!("shared/engine-path.md"),
            template!("shared/schemas-engine.md"),
            template!("shared/scripts-engine.md"),
        ),
        EngineMode::Subtree => (
            template!("shared/engine-subtree.md"),
            template!("shared/schemas-engine.md"),
            template!("shared/scripts-engine.md"),
        ),
        EngineMode::None => (
            template!("shared/engine-none.md"),
            template!("shared/schemas-none.md"),
            template!("shared/scripts-none.md"),
        ),
    };
    let template = args.template;
    let names: Vec<String> = lacking.iter().map(|p| p.name.clone()).collect();
    // The sprite the engine carries, which the 2d template lists by range
    let template_lines =
        template.packages(&|name| carried_version(args.engine, args.engine_path.as_deref(), name));
    let packages = PackageLines::of(&template_lines, &names, flint);
    // The scene without what the packages set false for this flint provide,
    // which `flint check` would refuse it for using (#2227)
    let off: Vec<&Package> = lacking
        .iter()
        .filter(|p| packages.left_out.contains(&p.name))
        .collect();
    let (scene_text, scene_cut) = scene_cut::cut(template.scene(), &off);
    let blurb = match scene_cut::packages(&scene_cut).as_slice() {
        [] => template.blurb().to_string(),
        cut => format!(
            "{} The flint that wrote it was built without {}, so the scene was written \
             without what needs {}; a note at its top says what.",
            template.blurb(),
            scene_cut::list(cut),
            if cut.len() == 1 { "it" } else { "them" },
        ),
    };
    // Where `import "menu"` finds the menu helpers
    let menu_lib = match args.engine {
        EngineMode::Subtree => "engine/scripts/lib/menu.rhai",
        _ => MENU_LIB.0,
    };
    let values: &[(&str, &str)] = &[
        // Sections first: they hold the keys below
        ("engine_section", engine_section.trim_end()),
        ("schemas_section", schemas_section.trim_end()),
        ("script_docs", script_docs.trim_end()),
        ("bundle_engine", &bundle_engine),
        ("template_blurb", &blurb),
        ("scripts_note", template.scripts_note()),
        ("controls", template.controls()),
        ("menu_lib", menu_lib),
        ("template", template.name()),
        ("packages", &packages.lines),
        ("engine", engine_dir.unwrap_or("")),
        ("schemas", &schemas),
        ("name", name),
        ("id", id),
    ];

    let mut written = Vec::new();
    let mut kept = Vec::new();
    let menu_copy: &[File] = match args.engine {
        EngineMode::Subtree => &[],
        _ => &[MENU_LIB],
    };
    for (path, text) in SHARED.iter().chain(template.files()).chain(menu_copy) {
        let text = match *path {
            SCENE => scene_text.as_str(),
            _ => text,
        };
        let to = dir.join(path);
        if to.exists() {
            kept.push(*path);
            continue;
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        fs::write(&to, fill(text, values)).with_context(|| format!("writing {}", to.display()))?;
        written.push(*path);
    }

    report(
        args, name, engine_dir, &packages, &scene_cut, &written, &kept,
    );
    Ok(())
}

/// The running flint's path, as the comment over the lines it leaves out
/// names it.
fn this_flint() -> String {
    std::env::current_exe()
        .map(|exe| slashed(&exe))
        .unwrap_or_else(|_| "flint".to_string())
}

/// The standard packages `lacks` says this flint lacks (#2189), by name,
/// each once, their manifests read from `engine`'s `packages/` (an `--engine path` checkout, which
/// `flint check` reads them from too), else from the manifests compiled
/// into this flint. A project that lists one (an empty `[packages]` lists
/// every standard package) is refused by this same flint as
/// `unbuilt-package`.
fn standard_lacking(engine: Option<&Path>, lacks: impl Fn(&Package) -> bool) -> Vec<Package> {
    let manifests = engine
        .map(|e| Packages::read(&e.join(package::PACKAGES_DIR)).packages)
        .filter(|read| !read.is_empty())
        .unwrap_or_else(crate::commands::absent::manifests);
    let mut lacking: Vec<Package> = manifests
        .into_iter()
        .filter(|m| m.tier == Tier::Standard && lacks(m))
        .collect();
    lacking.sort_by(|a, b| a.name.cmp(&b.name));
    lacking.dedup_by(|a, b| a.name == b.name);
    lacking
}

/// What init writes under flint.toml's `[packages]`: the template's lines,
/// then `= false` for each standard package this flint lacks that they
/// don't name, under a comment naming the flint (#2189). With a flint that
/// has every standard package, the template's lines alone.
struct PackageLines {
    lines: String,
    /// What init set false for this flint, beyond the template's lines.
    left_out: Vec<String>,
    /// What the template lists in (the 2d's `sprite`) that this flint
    /// lacks: no line makes that project pass, so the summary warns.
    listed_lacking: Vec<String>,
}

impl PackageLines {
    /// `template` is the template's lines as filled (`Template::packages`).
    fn of(template: &str, lacking: &[String], flint: &str) -> PackageLines {
        let mut named = Vec::new();
        let mut listed_in = Vec::new();
        for line in template.lines() {
            if let Some((name, value)) = line.split_once('=') {
                let name = name.trim().to_string();
                if !value.trim_start().starts_with("false") {
                    listed_in.push(name.clone());
                }
                named.push(name);
            }
        }
        let left_out: Vec<String> = lacking
            .iter()
            .filter(|n| !named.contains(n))
            .cloned()
            .collect();
        let listed_lacking = lacking
            .iter()
            .filter(|n| listed_in.contains(n))
            .cloned()
            .collect();
        let mut lines = template.to_string();
        if !left_out.is_empty() {
            let (these, them, back) = match left_out.len() {
                1 => (
                    "the standard package below",
                    "it",
                    "it back, delete the line",
                ),
                _ => (
                    "the standard packages below",
                    "them",
                    "one back, delete its line",
                ),
            };
            lines.push_str(&format!(
                "# The flint that wrote this project was built without {these},\n\
                 # and refuses a project that lists {them}, so `flint init` left {them} out:\n\
                 #   {flint}\n\
                 # To have {back} and run `flint build`.\n"
            ));
            for name in &left_out {
                lines.push_str(&format!(
                    "{:<23}# not in the flint above\n",
                    format!("{name} = false")
                ));
            }
        }
        PackageLines {
            lines,
            left_out,
            listed_lacking,
        }
    }
}

/// What a file is, for the printed list.
fn describes(path: &str, template: Template) -> String {
    match path {
        "flint.toml" => "the manifest: id, schemas, start scene, input, packages".into(),
        "CLAUDE.md" => "the guide to this project, for you and for agents".into(),
        "AGENTS.md" => "points other agents at CLAUDE.md".into(),
        "bundle.toml" => "packing rules for the web build".into(),
        "config/input.toml" => "the game's input actions".into(),
        ".gitignore" => "what the engine writes while you work".into(),
        "schemas/components/.gitkeep" | "schemas/archetypes/.gitkeep" => {
            "the game's own schemas: empty, the engine's are not copied".into()
        }
        "renders/.gitignore" => "where renders go".into(),
        "scenes/main.scene.toml" => template.scene_line().into(),
        "scripts/hud.rhai" => "the HUD, drawn by the scene's hud_controller".into(),
        "scripts/player.rhai" => "steers the player sprite".into(),
        "scripts/lib/menu.rhai" => "the engine's menu helpers, copied".into(),
        "ui/pause.ui.toml" => "the pause menu (Esc or Start), a UI document".into(),
        "ui/pause.style.toml" => "the pause menu's look".into(),
        _ => String::new(),
    }
}

fn report(
    args: &InitArgs,
    name: &str,
    engine: Option<&str>,
    packages: &PackageLines,
    scene_cut: &[scene_cut::Dropped],
    written: &[&str],
    kept: &[&str],
) {
    let template = args.template;
    say!(
        "Created Flint project `{name}` ({} template) in {}",
        template.name(),
        slashed(Path::new(args.dir()))
    );
    say!();
    let mut paths: Vec<&str> = written.to_vec();
    paths.sort_by_key(|p| (p.matches('/').count() > 0, *p));
    for path in paths {
        // A folder kept by a placeholder file is listed as the folder
        let shown = match path.rsplit_once('/') {
            Some((folder, ".gitkeep" | ".gitignore")) => format!("{folder}/"),
            _ => path.to_string(),
        };
        say!("  {shown:<26} {}", describes(path, template));
    }
    for path in kept {
        say!("  {path:<26} kept: it was already there");
    }
    say!();

    let scene = "scenes/main.scene.toml";
    match (args.engine, engine) {
        (EngineMode::Path, Some(engine)) => {
            say!("Engine: {engine}");
            say!("  flint.toml names its schemas by that path, so the commands below work");
            say!("  now, on this machine. CLAUDE.md says how to carry the engine inside the");
            say!("  game instead (a git subtree at engine/), as Flint's games do.");
        }
        (EngineMode::Subtree, _) => {
            say!("Engine: engine/ (a git subtree; not added yet)");
            say!("  flint.toml names engine/schemas. flint init runs no git, so until the");
            say!("  subtree is added every flint command here stops with `schema directory");
            say!("  not found`.");
        }
        _ => {
            say!("Engine: none named");
            say!("  flint.toml lists only the game's own, empty schemas/. The scene validates");
            say!("  and renders, but an engine archetype resolves to nothing and `flint schema`");
            say!("  finds no engine component. CLAUDE.md says how to name an engine.");
        }
    }
    say!();
    if !packages.left_out.is_empty() {
        let (it, is, back) = match packages.left_out.len() {
            1 => ("it", "it is", "it back, delete the line"),
            _ => ("them", "they are", "one back, delete its line"),
        };
        say!("Left out: {}", packages.left_out.join(", "));
        say!("  This flint was built without {it}, and refuses the project while {is}");
        say!("  listed, so flint.toml sets {it} false. To have {back} and");
        say!("  run `flint build`, which builds a flint with what flint.toml lists.");
        say!();
    }
    // What the scene was written without, so `flint check` takes it (#2227)
    let cut = scene_cut::packages(scene_cut);
    if !cut.is_empty() {
        say!(
            "So {SCENE} is written without what needs {}",
            if cut.len() == 1 { "it:" } else { "them:" }
        );
        let pad = cut.iter().map(|n| n.len()).max().unwrap_or(0) + 2;
        for name in &cut {
            let first = format!("  {name:<pad$}");
            let rest = format!("  {:pad$}", "");
            for line in scene_cut::wrapped(&first, &rest, &scene_cut::said(scene_cut, name), 78) {
                say!("{line}");
            }
        }
        say!("  A note at the scene's top says the same.");
        say!();
    }
    for missing in &packages.listed_lacking {
        say!(
            "Warning: this flint was built without `{missing}`, which the {} template lists,",
            template.name()
        );
        say!("  so `flint check` refuses the project until `flint build` makes a flint with it.");
        say!();
    }
    let mut next = Vec::new();
    if Path::new(args.dir()) != Path::new(".") {
        let dir = slashed(Path::new(args.dir()));
        if dir.contains(' ') {
            next.push(format!("cd \"{dir}\""));
        } else {
            next.push(format!("cd {dir}"));
        }
    }
    if args.engine == EngineMode::Subtree {
        next.push("git init".to_string());
        next.push("git add .".to_string());
        next.push(format!("git commit -m \"Start {name}\""));
        next.push(
            "git remote add flint-engine https://github.com/chrischaps/Flint.git".to_string(),
        );
        next.push("git subtree add --prefix=engine flint-engine main --squash".to_string());
    }
    next.push("flint check".to_string());
    next.push(format!("flint render {scene} --output renders/main.png"));
    if args.engine != EngineMode::None {
        next.push("flint play".to_string());
    }
    say!("Next steps:");
    for line in &next {
        say!("  {line}");
    }
    say!();
    say!("CLAUDE.md in the project is the map: the loop, where each file lives, how to");
    say!("find components and script functions, and what trips people up.");
    crate::output::when_json(|| {
        let mut doc = serde_json::json!({
            "name": name,
            "dir": slashed(Path::new(args.dir())),
            "template": template.name(),
            "engine": {
                "mode": match args.engine {
                    EngineMode::Path => "path",
                    EngineMode::Subtree => "subtree",
                    EngineMode::None => "none",
                },
                "path": engine,
            },
            "written": written,
            "kept": kept,
            "next_steps": next,
            "guide": "CLAUDE.md",
        });
        // Only when there is something to say, so a flint with every
        // standard package answers as before (#2189)
        if !packages.left_out.is_empty() {
            doc["left_out"] = serde_json::json!(packages.left_out);
        }
        if !packages.listed_lacking.is_empty() {
            doc["listed_lacking"] = serde_json::json!(packages.listed_lacking);
        }
        if !scene_cut.is_empty() {
            doc["scene_left_out"] = scene_cut.iter().map(|d| d.json()).collect();
        }
        doc
    });
}

/// A game package's files (#1562): where each goes under `packages/<name>/`
/// (`{snake}` and `{crate}` filled in), and its text.
const PACKAGE: &[File] = &[
    ("package.toml", template!("package/package.toml")),
    (
        "schemas/components/{snake}_spin.toml",
        template!("package/component.toml"),
    ),
    (
        "crates/{crate}/Cargo.toml",
        template!("package/Cargo.toml.in"),
    ),
    ("crates/{crate}/src/lib.rs", template!("package/lib.rs.in")),
    (
        "crates/{crate}/src/player.rs",
        template!("package/player.rs.in"),
    ),
    ("crates/{crate}/src/cli.rs", template!("package/cli.rs.in")),
];

/// `flint init --package <name>`: the package's folder in the project at
/// `dir`, and its line under an existing `[packages]`.
fn add_package(dir: &Path, package: &str, force: bool) -> Result<()> {
    if !flint_core::package::is_name(package) {
        bail!(
            "`{package}` is no package name: a lowercase letter, then lowercase letters, \
             digits and `-`"
        );
    }
    let manifest = dir.join(flint_core::project::MANIFEST_FILE);
    if !manifest.is_file() {
        bail!(
            "{}: no flint.toml there. `flint init --package` adds a package to a project; \
             `flint init <name>` makes one",
            slashed(dir)
        );
    }
    let project = flint_core::project::Project::at(dir)?;
    if flint_core::project::is_engine_checkout(&project.root) {
        bail!(
            "{}: an engine checkout, whose packages are the engine's",
            slashed(dir)
        );
    }
    let (engine, _) = super::build::find_engine(&project, None)?;
    let root = super::build::normal(&project.root);
    // The engine's crates, from the package's crate: by a path inside the
    // project (a subtree) when it is one, else by the engine's own
    let engine_crates = match engine.strip_prefix(&root) {
        Ok(inside) => format!("../../../../{}/crates", slashed(inside)),
        Err(_) => format!("{}/crates", slashed(&engine)),
    };
    let snake = package.replace('-', "_");
    let krate = format!("{package}-package");
    let folder = dir.join(flint_core::package::PACKAGES_DIR).join(package);
    // As typed from the project: `packages/toy`, not `./packages/toy`
    let shown = slashed(&folder).trim_start_matches("./").to_string();
    if has_files(&folder) && !force {
        bail!(
            "{} already holds files. Pick another name, or pass --force (a file already \
             there is kept, never overwritten).",
            shown
        );
    }
    let values: &[(&str, &str)] = &[
        ("engine_crates", &engine_crates),
        ("package", package),
        ("snake", &snake),
        ("crate", &krate),
    ];
    let (mut written, mut kept) = (Vec::new(), Vec::new());
    for (path, text) in PACKAGE {
        let path = format!(
            "packages/{package}/{}",
            path.replace("{snake}", &snake).replace("{crate}", &krate)
        );
        let to = dir.join(&path);
        if to.exists() {
            kept.push(path);
            continue;
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        fs::write(&to, fill(text, values)).with_context(|| format!("writing {}", to.display()))?;
        written.push(path);
    }
    let listed = list_package(&manifest, package)?;
    let game_binary = depend_on_package(dir, package, &krate)?;

    say!(
        "Added the `{package}` package, the game's own, in {}:",
        shown
    );
    for path in &written {
        say!("  {path}");
    }
    for path in &kept {
        say!("  {path}  (kept: it was already there)");
    }
    say!();
    say!(
        "{}",
        match listed {
            Some(true) => format!("flint.toml: added `{package} = \"*\"` under [packages]."),
            Some(false) => "flint.toml: [packages] lists it already.".to_string(),
            None => "flint.toml has no [packages] table, so every package is in, this one too."
                .to_string(),
        }
    );
    say!();
    say!("A scene uses it with:");
    say!("  [entities.<name>.{snake}_spin]");
    say!("  speed = 90.0");
    say!();
    say!("`flint build` builds it into the game's flint-player and flint (the launcher");
    say!(
        "crate it writes is in {}),",
        slashed(&engine.join("launch"))
    );
    say!(
        "and that flint has `flint {package} spins <scene>`. Delete {} and its",
        shown
    );
    say!("[packages] line to take it out again.");
    if let Some(added) = &game_binary {
        say!();
        say!(
            "Cargo.toml: {} `{krate}` under the game binary `{}`'s [dependencies]. Its `main`",
            if added.added { "added" } else { "already has" },
            added.game
        );
        say!("hands the kernel the package first, as the launcher's does:");
        say!("  flint_player::packages::launch_with(&[&{snake}_package::player::PACKAGE]);");
    }
    crate::output::when_json(|| {
        serde_json::json!({
            "package": package,
            "dir": shown,
            "crate": krate,
            "component": format!("{snake}_spin"),
            "script_module": snake,
            "command": format!("{package} spins"),
            "written": written,
            "kept": kept,
            "listed": listed,
            "game_binary": game_binary.as_ref().map(|g| serde_json::json!({
                "package": g.game,
                "dependency_added": g.added,
                "launch": format!(
                    "flint_player::packages::launch_with(&[&{snake}_package::player::PACKAGE]);"
                ),
            })),
        })
    });
    Ok(())
}

/// The game's own binary at the project root that `flint init --package`
/// gave the package's crate to (#1607).
struct GameBinary {
    /// Its `[package] name`.
    game: String,
    /// Whether the dependency was added (else it was there).
    added: bool,
}

/// When the project root's Cargo.toml is a crate on flint-player or
/// flint-cli (a game's own binary, #1532), add the package's crate to its
/// `[dependencies]`, keeping every other line: `flint build` holds the
/// binary to the packages flint.toml lists (#1607). `None` with no such
/// crate (a workspace's member elsewhere is the game's to edit).
fn depend_on_package(dir: &Path, package: &str, krate: &str) -> Result<Option<GameBinary>> {
    let file = dir.join("Cargo.toml");
    let Ok(text) = fs::read_to_string(&file) else {
        return Ok(None);
    };
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .with_context(|| format!("reading {}", file.display()))?;
    let Some(game) = doc
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .map(str::to_string)
    else {
        return Ok(None);
    };
    let Some(deps) = doc
        .get_mut("dependencies")
        .and_then(|d| d.as_table_like_mut())
    else {
        return Ok(None);
    };
    let names = |launcher: &str| {
        deps.iter().any(|(key, dep)| {
            key == launcher || dep.get("package").and_then(|p| p.as_str()) == Some(launcher)
        })
    };
    let (player, cli) = (names("flint-player"), names("flint-cli"));
    if !player && !cli {
        return Ok(None);
    }
    if deps.contains_key(krate) {
        return Ok(Some(GameBinary { game, added: false }));
    }
    let mut entry = toml_edit::InlineTable::new();
    entry.insert("path", format!("packages/{package}/crates/{krate}").into());
    let parts: toml_edit::Array = [player.then_some("player"), cli.then_some("cli")]
        .into_iter()
        .flatten()
        .collect();
    entry.insert("features", parts.into());
    deps.insert(krate, toml_edit::value(entry));
    fs::write(&file, doc.to_string()).with_context(|| format!("writing {}", file.display()))?;
    Ok(Some(GameBinary { game, added: true }))
}

/// Add `package = "*"` under flint.toml's `[packages]`, keeping every
/// other line: `Some(true)` when added, `Some(false)` when it was there,
/// `None` with no table (which would change what an empty one builds).
fn list_package(manifest: &Path, package: &str) -> Result<Option<bool>> {
    let text = fs::read_to_string(manifest)?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .with_context(|| format!("reading {}", manifest.display()))?;
    let Some(table) = doc.get_mut("packages").and_then(|t| t.as_table_like_mut()) else {
        return Ok(None);
    };
    if table.contains_key(package) {
        return Ok(Some(false));
    }
    table.insert(package, toml_edit::value("*"));
    fs::write(manifest, doc.to_string())?;
    Ok(Some(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    /// A sprite version to fill the 2d template with.
    const SPRITE: &str = "0.1.0";

    #[test]
    fn an_id_is_made_of_the_name() {
        let id = |n: &str| names(Path::new(n)).unwrap().1;
        assert_eq!(id("x"), "x");
        assert_eq!(id("games/My Tavern"), "my_tavern");
        assert_eq!(id("lantern-quest.2"), "lantern_quest_2");
        assert_eq!(id("___"), "game");
        assert_eq!(names(Path::new("a/b/Float")).unwrap().0, "Float");
    }

    /// The `[packages]` table of a flint.toml made from `lines`.
    fn packages_table(lines: &str) -> toml::Table {
        let text = fill(
            SHARED[0].1,
            &[("packages", lines), ("id", "x"), ("schemas", "[]")],
        );
        let doc: toml::Table = text.parse().unwrap();
        doc["packages"].as_table().unwrap().clone()
    }

    /// #2189's second done-when: with a flint that has every standard
    /// package, init writes what it always wrote.
    #[test]
    fn a_flint_with_every_standard_package_writes_the_templates_lines_alone() {
        let lacking = standard_lacking(Some(&built_from()), |_| false);
        assert!(lacking.is_empty(), "{lacking:?}");
        for t in [Template::Walk, Template::Blank, Template::TwoD] {
            let lines = t.packages(&|_| SPRITE.to_string());
            let p = PackageLines::of(&lines, &[], "flint");
            assert_eq!(p.lines, lines, "{}", t.name());
            assert!(p.left_out.is_empty() && p.listed_lacking.is_empty());
        }
    }

    /// #2189: a flint built without `procgen` (FlintKart's) made a project
    /// whose empty `[packages]` listed procgen, which that same flint then
    /// refused (`unbuilt-package`). Init now writes `procgen = false` for
    /// it, and the check `flint check` and `flint render` make passes on
    /// the project; the template's lines alone fail it, as they did. The
    /// flint is this one less procgen, so the test holds in any build.
    #[test]
    fn a_flint_without_procgen_makes_a_project_it_takes() {
        let lacks = |m: &Package| m.name == "procgen" || crate::commands::package::lacks_package(m);
        let engine = built_from();
        let lacking: Vec<String> = standard_lacking(Some(&engine), lacks)
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert!(lacking.contains(&"procgen".to_string()), "{lacking:?}");

        let dir = std::env::temp_dir().join(format!("flint-2189-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("schemas")).unwrap();
        let schemas = format!("[\"{}/schemas\", \"schemas\"]", slashed(&engine));
        let refused = |lines: &str| {
            let text = fill(
                SHARED[0].1,
                &[("packages", lines), ("id", "x"), ("schemas", &schemas)],
            );
            fs::write(dir.join("flint.toml"), text).unwrap();
            let dirs =
                flint_core::project::schema_dirs(Some(&dir.join("flint.toml")), &[] as &[&Path])
                    .unwrap();
            flint_player::packages::unbuilt(&dirs, "flint", lacks).map(|u| u.packages)
        };
        for t in [Template::Walk, Template::Blank] {
            let lines = t.packages(&|_| SPRITE.to_string());
            let before = refused(&lines).unwrap_or_default();
            assert!(before.contains(&"procgen".to_string()), "{before:?}");
            let p = PackageLines::of(&lines, &lacking, "C:/games/kart/flint.exe");
            assert_eq!(refused(&p.lines), None, "{}:\n{}", t.name(), p.lines);
            assert!(p
                .lines
                .contains("procgen = false        # not in the flint above\n"));
            assert!(
                p.lines.contains("#   C:/games/kart/flint.exe\n"),
                "{}",
                p.lines
            );
            assert_eq!(packages_table(&p.lines)["procgen"].as_bool(), Some(false));
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// #2227: a flint lacking physics (and first-person) wrote blank and walk
    /// projects whose scenes used them, so the first `flint check` the
    /// summary names failed. A flint with no standard package at all, the
    /// CI bootstraps' start, now makes each template a project `flint check`
    /// takes: the scene is written without what the left-out packages
    /// provide. The template's own scene in that project is still refused,
    /// so the check sees the packages left out. (2d's `sprite`, which it
    /// lists, is a warning in the summary: this flint has it, so this check
    /// can't see that.)
    #[test]
    fn a_flint_without_any_standard_package_makes_projects_flint_check_takes() {
        let engine = built_from();
        let lacking = standard_lacking(Some(&engine), |_| true);
        assert!(lacking.iter().any(|p| p.name == "physics"), "{lacking:?}");
        let root = std::env::temp_dir().join(format!("flint-2227-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let checked = |dir: &Path| {
            let files = crate::commands::bundle::project_files(dir).unwrap();
            let subject = crate::check::Subject::project(dir, files, &[]);
            let report = crate::check::run(&subject, crate::check::Checks::ALL);
            report
                .diagnostics
                .into_iter()
                .filter(|d| d.severity == flint_core::Severity::Error)
                .map(|d| format!("{}: {}", d.code, d.message))
                .collect::<Vec<_>>()
        };
        for t in [Template::Walk, Template::Blank, Template::TwoD] {
            let dir = root.join(t.name());
            let args = InitArgs {
                name: Some(slashed(&dir)),
                package: None,
                template: t,
                engine: EngineMode::Path,
                engine_path: Some(engine.clone()),
                force: false,
            };
            let engine_dir = slashed(&engine_checkout(Some(&engine)).unwrap());
            write_project(&args, Some(&engine_dir), &lacking, "flint", ("x", "x")).unwrap();
            assert_eq!(checked(&dir), Vec::<String>::new(), "{}", t.name());

            let scene = dir.join(SCENE);
            let written = fs::read_to_string(&scene).unwrap();
            let whole = fill(t.scene(), &[("name", "x")]);
            if t == Template::TwoD {
                // It uses nothing the flint lacks that it doesn't list
                assert_eq!(written, whole);
                continue;
            }
            assert!(written.contains("was built without"), "{written}");
            fs::write(&scene, whole).unwrap();
            let refused = checked(&dir);
            assert!(
                refused.iter().any(|e| e.starts_with("unlisted-package")),
                "{}: {refused:?}",
                t.name()
            );
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// The 2d template sets physics false itself and lists sprite: a flint
    /// lacking all three adds procgen's line alone (a second `physics` key
    /// would not parse) and warns of sprite, which no line fixes.
    #[test]
    fn the_2d_template_adds_only_the_lines_it_lacks() {
        let lacking: Vec<String> = ["physics", "procgen", "sprite"].map(String::from).into();
        let lines = Template::TwoD.packages(&|_| SPRITE.to_string());
        let p = PackageLines::of(&lines, &lacking, "flint");
        assert_eq!(p.left_out, ["procgen"]);
        assert_eq!(p.listed_lacking, ["sprite"]);
        let table = packages_table(&p.lines);
        assert_eq!(table["physics"].as_bool(), Some(false));
        assert_eq!(table["procgen"].as_bool(), Some(false));
        assert_eq!(
            table["sprite"].as_str(),
            Some(format!("^{SPRITE}").as_str())
        );
        assert!(
            p.lines.contains("the standard package below,"),
            "{}",
            p.lines
        );
    }

    #[test]
    fn a_name_that_would_break_a_string_is_refused() {
        for bad in ["say \"hi\"", "a{b", "tab\there", "back`tick"] {
            assert!(names(Path::new(bad)).is_err(), "{bad}");
        }
    }

    /// ADR 0138 decision 7 (#1624): the 2d template leaves out physics,
    /// first-person, rig, particles, terrain, grass (#1742), panels, ocean,
    /// invert (#1915, the first style package), palette-style, contour,
    /// kuwahara, display-bloom, reality, watercolor, pencil and ascii (#1916), user-styles (#1929), each a standard package of the engine's manifests, and lists sprite
    /// (#1665); walk and blank list nothing, so every standard package is
    /// in. CI's `kernel 2d` job builds and plays the 2d project with the
    /// rest of the tier set false too.
    #[test]
    fn the_2d_template_leaves_out_eighteen_standard_packages() {
        let flint_toml = SHARED[0].1;
        let listed = |t: Template| -> toml::Table {
            let text = fill(
                flint_toml,
                &[
                    ("packages", &t.packages(&|_| SPRITE.to_string())),
                    ("id", "x"),
                    ("schemas", "[]"),
                ],
            );
            let doc: toml::Table = text.parse().unwrap();
            doc["packages"].as_table().unwrap().clone()
        };
        let two_d = listed(Template::TwoD);
        let mut off: Vec<&str> = two_d
            .iter()
            .filter(|(_, v)| v.as_bool() == Some(false))
            .map(|(k, _)| k.as_str())
            .collect();
        off.sort();
        assert_eq!(
            off,
            [
                "ascii",
                "contour",
                "display-bloom",
                "first-person",
                "grass",
                "invert",
                "kuwahara",
                "ocean",
                "palette-style",
                "panels",
                "particles",
                "pencil",
                "physics",
                "reality",
                "rig",
                "terrain",
                "user-styles",
                "watercolor"
            ]
        );
        assert_eq!(two_d.len(), 19, "{two_d:?}");
        assert_eq!(
            two_d["sprite"].as_str(),
            Some(format!("^{SPRITE}").as_str()),
            "{two_d:?}"
        );
        let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
        for name in off {
            let manifest = std::fs::read_to_string(packages.join(name).join("package.toml"))
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(
                manifest.contains("tier = \"standard\""),
                "{name} is no standard package"
            );
        }
        for t in [Template::Walk, Template::Blank] {
            assert!(listed(t).is_empty(), "{}", t.name());
        }
    }

    /// #1897: a new game's `flint.toml`, `CLAUDE.md` and `AGENTS.md` each
    /// name the standard and the feature packages by hand. Each list must
    /// be exactly its tier's manifests under `packages/`, so the next
    /// standard package can't be left out of them, as grass (#1742) and
    /// ocean (#1741) were; and the prose about the 2d template counts and
    /// names the lines it writes.
    #[test]
    fn each_templates_package_lists_are_the_manifests_tiers() {
        let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
        let mut tier: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for entry in std::fs::read_dir(&packages).unwrap() {
            let manifest = entry.unwrap().path().join("package.toml");
            let Ok(text) = std::fs::read_to_string(&manifest) else {
                continue;
            };
            let doc: toml::Table = text.parse().unwrap();
            let p = doc["package"].as_table().unwrap();
            tier.entry(p["tier"].as_str().unwrap().to_owned())
                .or_default()
                .insert(p["name"].as_str().unwrap().to_owned());
        }
        let standard = &tier["standard"];
        let feature = &tier["feature"];
        assert!(standard.contains("grass") && standard.contains("ocean"));

        let file = |name: &str| SHARED.iter().find(|f| f.0 == name).unwrap().1;
        let between = |text: &'static str, from: &str, to: &str| -> &'static str {
            let start = text
                .find(from)
                .unwrap_or_else(|| panic!("no {from:?} in the template"))
                + from.len();
            let len = text[start..]
                .find(to)
                .unwrap_or_else(|| panic!("no {to:?} after {from:?}"));
            &text[start..start + len]
        };
        // `name` spans, a span's first word (`living = "*"` is living).
        let quoted = |span: &str| -> BTreeSet<String> {
            span.split('`')
                .skip(1)
                .step_by(2)
                .filter_map(|q| q.split_whitespace().next())
                .map(str::to_owned)
                .collect()
        };
        let words = |span: &str| -> BTreeSet<String> {
            span.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                .filter(|w| !w.is_empty())
                .map(str::to_owned)
                .collect()
        };

        let toml = file("flint.toml");
        let lists = [
            (
                "flint.toml, standard",
                words(between(toml, "standard packages (", ")")),
                standard,
            ),
            (
                "flint.toml, feature",
                quoted(between(
                    toml,
                    "feature package is in only",
                    "Leaving one out",
                )),
                feature,
            ),
            (
                "CLAUDE.md, standard",
                quoted(between(
                    file("CLAUDE.md"),
                    "standard packages are in unless set to `false`:",
                    "A feature package",
                )),
                standard,
            ),
            (
                "CLAUDE.md, feature",
                quoted(between(
                    file("CLAUDE.md"),
                    "A feature package is in only when listed:",
                    "The 2d template",
                )),
                feature,
            ),
            (
                "AGENTS.md, standard",
                quoted(between(file("AGENTS.md"), "the standard packages (", ")")),
                standard,
            ),
            (
                "AGENTS.md, feature",
                quoted(between(
                    file("AGENTS.md"),
                    "The feature packages",
                    "are in only when listed",
                )),
                feature,
            ),
        ];
        for (list, named, manifests) in lists {
            assert_eq!(
                &named, manifests,
                "{list}: its list isn't the tier's manifests"
            );
        }

        let off: BTreeSet<String> = Template::TwoD
            .packages(&|_| SPRITE.to_string())
            .lines()
            .filter(|l| l.contains("= false"))
            .filter_map(|l| l.split_whitespace().next())
            .map(str::to_owned)
            .collect();
        let count = [
            "",
            "one",
            "two",
            "three",
            "four",
            "five",
            "six",
            "seven",
            "eight",
            "nine",
            "ten",
            "eleven",
            "twelve",
            "thirteen",
            "fourteen",
            "fifteen",
            "sixteen",
            "seventeen",
            "eighteen",
        ][off.len()];
        assert!(
            file("AGENTS.md").contains(&format!("{count} `= false` lines")),
            "AGENTS.md doesn't say {count} `= false` lines"
        );
        let mut said = quoted(between(
            file("CLAUDE.md"),
            &format!("The 2d template sets {count} to `false`:"),
            ", each with a comment",
        ));
        said.remove("false");
        assert_eq!(said, off, "CLAUDE.md's 2d sentence");
    }

    #[test]
    fn no_template_file_leaves_a_key_unfilled() {
        // Every `{{key}}` a template file uses is one `run` fills
        let known = [
            "engine_section",
            "schemas_section",
            "script_docs",
            "bundle_engine",
            "template_blurb",
            "scripts_note",
            "controls",
            "menu_lib",
            "template",
            "packages",
            "engine",
            "schemas",
            "name",
            "id",
            "engine_crates",
            "package",
            "snake",
            "crate",
        ];
        let sections = [
            template!("shared/engine-path.md"),
            template!("shared/engine-subtree.md"),
            template!("shared/engine-none.md"),
            template!("shared/schemas-engine.md"),
            template!("shared/schemas-none.md"),
            template!("shared/scripts-engine.md"),
            template!("shared/scripts-none.md"),
        ];
        let files = SHARED
            .iter()
            .chain(PACKAGE)
            .chain(Template::Walk.files())
            .chain(Template::Blank.files())
            .chain(Template::TwoD.files())
            .chain(std::iter::once(&MENU_LIB))
            .map(|(_, text)| *text)
            .chain(sections);
        for text in files {
            let mut rest = text;
            while let Some(at) = rest.find("{{") {
                let after = &rest[at + 2..];
                let end = after.find("}}").expect("an unclosed {{");
                assert!(
                    known.contains(&&after[..end]),
                    "unknown key {{{{{}}}}}",
                    &after[..end]
                );
                rest = &after[end + 2..];
            }
        }
    }
}
