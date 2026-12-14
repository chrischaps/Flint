//! What a scene asks of a package this player was built without (#754).
//!
//! The music, procgen at run time and living props are packages, each a
//! Cargo feature of flint-player. A build without one links none of it,
//! and a scene that uses it is told so in one line at its entry, rather
//! than playing on with a part silently missing: a suite that doesn't
//! sound, a tree that isn't there, a grove that stands still.
//!
//! The line is the kernel's, written from the package's manifest (ADR 0137
//! decision 8, #1585): its `[provides]` components and scene tables,
//! counted in the scene, and its `[without] does` ([`unbuilt`], over
//! `packages::WITHOUT`), so this file names no package. Procgen's line
//! counts what its specs would make (`stage_scene`, [`procgen_line`]).
//! Each is made in every build, so it is tested in the default one, and
//! printed only by a run that lacks its package.

use std::collections::BTreeSet;
use std::path::Path;

use flint_core::package::InUse;
use flint_core::project::{AssetKind, Project};
use flint_ecs::FlintWorld;
use flint_package::SceneCtx;
use flint_render::style_mask::STYLE_MASK_COMPONENT;

use crate::packages::Without;

mod comp {
    pub(super) use flint_core::components::*;
}

/// What the kernel says the scene's parts of a package do in a build
/// without it, when its manifest's `[without]` doesn't say.
pub(crate) const DOES: &str = "do nothing in this build";

/// The kernel's line for each package the run lacks (one it has a part of,
/// which the launcher didn't register): a scene that uses one hears, once,
/// what it uses of it and what that does here. With the package registered
/// it says nothing; the package's own builder runs the scene. Said first by
/// `subsystem::build_for_scene`, where it was a builder that built nothing
/// until #2204.
pub(crate) fn unbuilt(ctx: &SceneCtx) {
    for without in crate::packages::WITHOUT {
        if ctx.registry.has(without.package) {
            continue;
        }
        let left_out = ctx.leaves_out(without.package);
        let files = style_files_read_by(without, ctx.project, ctx.scene_path);
        if let Some(line) = unbuilt_line_with(without, ctx.world, ctx.tables, left_out, files) {
            tracing::warn!(target: "load", "{line}");
        }
    }
}

/// The style files the scene's search lists that `without`'s package reads
/// (its `[provides] specs`, `*.shader.toml`: the user styles', #1929), as
/// one use, `3 style files (hologram, inkline, neon)`, or none. A style
/// file is used by being there: the registry a scene draws with loads
/// every one its search lists, named or not.
pub(crate) fn style_files_read_by(
    without: &Without,
    project: &Project,
    scene_path: &str,
) -> Option<String> {
    let endings: Vec<&str> = without
        .specs
        .iter()
        .filter_map(|s| flint_core::package::spec_ending(s))
        .collect();
    if endings.is_empty() {
        return None;
    }
    let scene_dir = Path::new(scene_path)
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let names: BTreeSet<String> = project
        .list(AssetKind::Styles, scene_dir)
        .into_iter()
        .filter(|listed| {
            let file = listed.path.to_string_lossy();
            endings.iter().any(|e| file.ends_with(e))
        })
        .filter_map(|listed| AssetKind::Styles.info().name_of(&listed.path))
        .collect();
    match names.len() {
        0 => None,
        1 => Some(format!("style files ({})", names.iter().next().unwrap())),
        n => Some(format!(
            "{n} style files ({})",
            names.into_iter().collect::<Vec<_>>().join(", ")
        )),
    }
}

/// What brings a package the run lacks: a `flint build` of the project,
/// whose list is then every package (no `[packages]`) or names it. A list
/// that leaves it out is told the line to add first, as the load's
/// `unlisted-package` says.
pub(crate) fn build_hint(package: &str, left_out: Option<&InUse>) -> String {
    match left_out {
        Some(in_use) => format!(
            "{}, then run `flint build` for a player with it",
            in_use.hint_for(package)
        ),
        None => "run `flint build` in the project for a player with it".to_string(),
    }
}

/// What of `without`'s package a scene uses, in the order the line names
/// them: each of its components some entity carries, then each of its
/// fields of another's component some entity writes (`terrain.grass.*`,
/// a family once, #1896), then each style of its own some entity's
/// `style_mask` names (`style_mask "ascii"`, #2016), then each of its
/// scene tables the scene writes (`[wooze]`).
pub(crate) fn uses(without: &Without, world: &FlintWorld, tables: &toml::Table) -> Vec<String> {
    let components = without
        .components
        .iter()
        .filter(|c| !world.entities_with_component(c).is_empty())
        .map(|c| c.to_string());
    // A component's (`terrain.grass.*`) or a scene table's
    // (`post_process.styles.invert`, a style package's table, #1915)
    let fields = without.fields.iter().filter_map(|entry| {
        if fields_written(entry, world) {
            Some(entry.to_string())
        } else if flint_core::package::table_writes_field(entry, tables) {
            Some(format!("[{entry}]"))
        } else {
            None
        }
    });
    // A style mask naming a style whose table the package gives
    // (`style_mask { style = "ascii" }`, #2016): a value, not a key, so the
    // manifest's field entry `post_process.styles.ascii` is how it's found
    let masks = without
        .fields
        .iter()
        .filter_map(|entry| flint_core::package::style_of_field(entry))
        .filter(|style| masks_name(style, world))
        .map(|style| format!("style_mask \"{style}\""));
    let scene_tables = without
        .scene_tables
        .iter()
        .filter(|t| tables.contains_key(**t))
        .map(|t| format!("[{t}]"));
    components
        .chain(fields)
        .chain(masks)
        .chain(scene_tables)
        .collect()
}

/// Whether some entity of `world` carries a `style_mask` naming `style`.
fn masks_name(style: &str, world: &FlintWorld) -> bool {
    world
        .entities_with_component(STYLE_MASK_COMPONENT)
        .iter()
        .any(|&id| world.view(id, STYLE_MASK_COMPONENT).opt_str("style") == Some(style))
}

/// Whether some entity of `world` writes a field the `[provides] fields`
/// entry names: only those carrying its component are asked.
fn fields_written(entry: &str, world: &FlintWorld) -> bool {
    let Some((component, _)) = flint_core::package::field_of(entry) else {
        return false;
    };
    world
        .entities_with_component(component)
        .iter()
        .any(|&id| flint_core::package::writes_field(entry, |c| world.get_component(id, c)))
}

/// The line for a scene that uses `without`'s package, in a run without it:
/// `[living] this player is built without the `living` package: the
/// scene's living_prop, [wooze] stand still; run `flint build` in the
/// project for a player with it`. It is the one thing said of those names:
/// the load's summary leaves their `unknown-component` and `unknown-table`
/// to it (`packages::mark_built_without`, #1601). `left_out` is the list
/// when the project's `[packages]` leaves the package out.
#[cfg(test)]
pub(crate) fn unbuilt_line(
    without: &Without,
    world: &FlintWorld,
    tables: &toml::Table,
    left_out: Option<&InUse>,
) -> Option<String> {
    unbuilt_line_with(without, world, tables, left_out, None)
}

/// [`unbuilt_line`] with the style files the package would read
/// ([`style_files_read_by`]) as a last use.
pub(crate) fn unbuilt_line_with(
    without: &Without,
    world: &FlintWorld,
    tables: &toml::Table,
    left_out: Option<&InUse>,
    files: Option<String>,
) -> Option<String> {
    let mut uses = uses(without, world, tables);
    uses.extend(files);
    (!uses.is_empty()).then(|| {
        let package = without.package;
        format!(
            "[{package}] this player is built without the `{package}` package: the scene's {} \
             {}; {}",
            uses.join(", "),
            without.does.unwrap_or(DOES),
            build_hint(package, left_out)
        )
    })
}

/// The names in `world` (`model.asset`, a material's or sprite's
/// `texture`) that a spec the scene can see would have made, in name order.
/// A spec is named by its `[meta] name`, as flint-procgen indexes it, and
/// found by the project's one search (`AssetKind::Specs`).
pub(crate) fn names_a_spec_would_make(
    world: &FlintWorld,
    project: &Project,
    scene_path: &str,
) -> Vec<String> {
    names_made_from(world, project, scene_path, |_| true)
}

/// [`names_a_spec_would_make`], of the spec files `made_from` takes (a
/// package's `[provides] specs`, #1578): the names one package's specs
/// would have made.
pub(crate) fn names_made_from(
    world: &FlintWorld,
    project: &Project,
    scene_path: &str,
    made_from: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut asked: BTreeSet<String> = BTreeSet::new();
    for entity in world.all_entities() {
        // Through the typed view (ADR 0115): a wrong type is reported once
        let model = world.view(entity.id, comp::MODEL).opt_str("asset");
        // Each texture a field its schemas type `asset` names (#1852)
        let textures = world.asset_names(entity.id, AssetKind::Textures);
        asked.extend(model.into_iter().chain(textures).map(String::from));
    }
    if asked.is_empty() {
        return Vec::new();
    }
    let scene_dir = Path::new(scene_path)
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut made: Vec<String> = project
        .list(AssetKind::Specs, scene_dir)
        .into_iter()
        .filter(|listed| made_from(&listed.path.to_string_lossy()))
        .filter_map(|listed| {
            let text = flint_core::vfs::read_to_string(&listed.path).ok()?;
            let spec = text.parse::<toml::Table>().ok()?;
            Some(spec.get("meta")?.get("name")?.as_str()?.to_string())
        })
        .filter(|name| asked.contains(name))
        .collect();
    made.sort();
    made.dedup();
    made
}

/// The line for a scene that names assets a spec would make, in a build
/// without `procgen`.
pub(crate) fn procgen_line(
    world: &FlintWorld,
    project: &Project,
    scene_path: &str,
) -> Option<String> {
    let names = names_a_spec_would_make(world, project, scene_path);
    (!names.is_empty()).then(|| {
        format!(
            "[procgen] this player is built without the `procgen` feature: {} {UNMADE}",
            made_by_a_spec(&names)
        )
    })
}

/// What a name a spec would have made does when nothing makes it.
const UNMADE: &str = "load from files, where there are any";

/// `2 assets named by a spec (oak, rock)`.
fn made_by_a_spec(names: &[String]) -> String {
    let count = match names.len() {
        1 => "1 asset".to_string(),
        n => format!("{n} assets"),
    };
    format!("{count} named by a spec ({})", names.join(", "))
}

/// The line for a scene that names assets a spec of `package` would make,
/// when the project's `[packages]` leaves `package` out and so its asset
/// maker makes nothing (#1578): `[procgen] [packages] in flint.toml leaves
/// out `procgen`: the scene's 1 asset named by a spec (rock) load from
/// files, where there are any (remove `procgen = false` ...)`. The spec
/// files are those the package's manifest says it makes from
/// (`[provides] specs`); `None` when the scene names none of them.
pub(crate) fn left_out_maker_line(
    in_use: &InUse,
    package: &str,
    world: &FlintWorld,
    project: &Project,
    scene_path: &str,
) -> Option<String> {
    let manifest = in_use.left_out.iter().find(|p| p.name == package)?;
    let names = names_made_from(world, project, scene_path, |file| {
        manifest.provides.makes_from(file)
    });
    if names.is_empty() {
        return None;
    }
    let uses = made_by_a_spec(&names);
    flint_package::left_out_line(in_use, package, &[uses.as_str()], UNMADE)
}

#[cfg(test)]
#[path = "left_out_tests.rs"]
pub(super) mod left_out_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use flint_core::vfs::{self, MemorySource};
    use std::sync::Arc;

    fn world_with(components: &[(&str, &str)]) -> FlintWorld {
        let mut world = FlintWorld::new();
        for (i, (component, table)) in components.iter().enumerate() {
            let id = world.spawn(format!("e{i}")).unwrap();
            let value: toml::Value = table.parse::<toml::Table>().unwrap().into();
            world.set_component(id, component, value).unwrap();
        }
        world
    }

    /// A package with components and scene tables, as a manifest's
    /// `[provides]` and `[without]` would give it.
    const GROVE: Without = Without {
        package: "grove",
        components: &["grove_tree", "grove_moss"],
        scene_tables: &["grove", "breeze"],
        archetypes: &[],
        fields: &["model.grove.*"],
        does: Some("stand still"),
        policies: &["grove"],
        looks: &[],
        specs: &[],
    };

    #[test]
    fn a_scene_without_the_parts_hears_nothing() {
        let world = world_with(&[("model", "asset = \"crate\"")]);
        assert_eq!(
            unbuilt_line(&GROVE, &world, &toml::Table::new(), None),
            None
        );
        for without in crate::packages::WITHOUT {
            assert_eq!(
                unbuilt_line(without, &world, &toml::Table::new(), None),
                None
            );
        }
    }

    /// Each component the scene's entities carry, then each table it
    /// writes, in the manifest's order, then what they do.
    #[test]
    fn the_line_names_each_part_the_scene_uses() {
        let world = world_with(&[("grove_moss", ""), ("grove_tree", "species = \"oak\"")]);
        let tables: toml::Table = "[breeze]\nstrength = 1.0\n".parse().unwrap();
        assert_eq!(
            uses(&GROVE, &world, &tables),
            ["grove_tree", "grove_moss", "[breeze]"]
        );
        assert_eq!(
            unbuilt_line(&GROVE, &world, &tables, None).unwrap(),
            "[grove] this player is built without the `grove` package: the scene's grove_tree, \
             grove_moss, [breeze] stand still; run `flint build` in the project for a player \
             with it"
        );
        let unsaid = Without {
            does: None,
            ..GROVE
        };
        assert!(unbuilt_line(&unsaid, &world, &tables, None)
            .unwrap()
            .contains(&format!("[breeze] {DOES}; ")));
    }

    /// A field of another's component the package reads is a use when an
    /// entity writes it (#1896: a terrain's `grass.*` in a build without
    /// grass), a family named once however many of its keys are written;
    /// the component alone, or a key outside the family, is none.
    #[test]
    fn a_field_the_package_reads_is_a_use_when_written() {
        let plain = world_with(&[("model", "asset = \"crate\"\n\"groves\" = 1")]);
        assert!(uses(&GROVE, &plain, &toml::Table::new()).is_empty());
        let grove = world_with(&[
            ("model", "asset = \"crate\""),
            (
                "model",
                "asset = \"oak\"\n\"grove.enabled\" = true\n\"grove.density\" = 4.0",
            ),
        ]);
        assert_eq!(uses(&GROVE, &grove, &toml::Table::new()), ["model.grove.*"]);
        assert!(unbuilt_line(&GROVE, &grove, &toml::Table::new(), None)
            .unwrap()
            .contains("the scene's model.grove.* stand still; "));
    }

    /// #1929: a package that reads a scene's style files (`[provides]
    /// specs`, the user styles' `*.shader.toml`) is used by their being
    /// there, named or not: the line names them; with none, nothing is said.
    #[test]
    fn the_style_files_a_package_reads_are_its_use() {
        let dir = std::env::temp_dir().join(format!("flint-style-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("styles")).unwrap();
        std::fs::write(dir.join("flint.toml"), "[project]\nid = \"t\"\n").unwrap();
        let scene = dir.join("main.scene.toml");
        std::fs::write(&scene, "[scene]\nname = \"t\"\n").unwrap();
        let scene = scene.to_string_lossy().replace('\\', "/");
        let project = Project::for_path(Path::new(&scene)).unwrap();
        const SHADERS: Without = Without {
            package: "shaders",
            components: &[],
            scene_tables: &[],
            archetypes: &[],
            fields: &[],
            does: Some("load nothing"),
            policies: &[],
            looks: &[],
            specs: &["*.shader.toml"],
        };
        assert_eq!(style_files_read_by(&SHADERS, &project, &scene), None);
        for name in ["neon", "hologram"] {
            std::fs::write(dir.join(format!("styles/{name}.shader.toml")), "").unwrap();
        }
        let files = style_files_read_by(&SHADERS, &project, &scene);
        assert_eq!(files.as_deref(), Some("2 style files (hologram, neon)"));
        let world = FlintWorld::new();
        let line = unbuilt_line_with(&SHADERS, &world, &toml::Table::new(), None, files).unwrap();
        assert!(
            line.starts_with(
                "[shaders] this player is built without the `shaders` package: the scene's \
                 2 style files (hologram, neon) load nothing; run `flint build`"
            ),
            "{line}"
        );
        // A package that reads none (GROVE) hears nothing of them
        assert_eq!(style_files_read_by(&GROVE, &project, &scene), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A style package: its style's table under the kernel's
    /// `[post_process.styles]`, as the style packages' manifests give it.
    const GLYPHS: Without = Without {
        package: "glyphs",
        components: &["glyphs_style"],
        scene_tables: &[],
        archetypes: &[],
        fields: &["post_process.styles.glyphs"],
        does: Some("draws as the plain scene"),
        policies: &[],
        looks: &[],
        specs: &[],
    };

    /// #2016: a `style_mask` naming the package's style is a use, found
    /// through its `post_process.styles.<name>` entry (the value, not a
    /// key, is what names it); a mask naming another style is none.
    #[test]
    fn a_style_mask_naming_the_packages_style_is_a_use() {
        let other = world_with(&[("style_mask", "style = \"pencil\"")]);
        assert!(uses(&GLYPHS, &other, &toml::Table::new()).is_empty());
        let masked = world_with(&[
            ("style_mask", "style = \"pencil\""),
            ("style_mask", "style = \"glyphs\""),
            ("style_mask", "style = \"glyphs\""),
        ]);
        assert_eq!(
            uses(&GLYPHS, &masked, &toml::Table::new()),
            ["style_mask \"glyphs\""]
        );
        let tables: toml::Table = "[post_process.styles.glyphs]\nscale = 2.0\n"
            .parse()
            .unwrap();
        assert_eq!(
            unbuilt_line(&GLYPHS, &masked, &tables, None).unwrap(),
            "[glyphs] this player is built without the `glyphs` package: the scene's \
             [post_process.styles.glyphs], style_mask \"glyphs\" draws as the plain scene; run \
             `flint build` in the project for a player with it"
        );
    }

    /// The real table: every style package this crate has a part of hears
    /// of a mask naming its style, from its manifest alone.
    #[test]
    fn every_style_package_hears_of_a_mask_naming_its_style() {
        let mut styles = 0;
        for without in crate::packages::WITHOUT {
            for style in without
                .fields
                .iter()
                .filter_map(|e| flint_core::package::style_of_field(e))
            {
                styles += 1;
                let world = world_with(&[("style_mask", &format!("style = \"{style}\""))]);
                let line =
                    unbuilt_line(without, &world, &toml::Table::new(), None).unwrap_or_else(|| {
                        panic!("{}: no line for style_mask {style}", without.package)
                    });
                assert!(line.contains(&format!("style_mask \"{style}\"")), "{line}");
            }
        }
        // nine style families, each with a style or more (ADR 0143)
        assert!(styles >= 9, "{styles} styles found in the manifests");
    }

    /// A list that leaves the package out is told the line to add before
    /// `flint build`, which alone would build without it again.
    #[test]
    fn a_list_that_leaves_it_out_hears_the_line_to_add_first() {
        let in_use = InUse {
            manifest: "game/flint.toml".into(),
            on: Default::default(),
            left_out: Vec::new(),
            off: Default::default(),
        };
        let world = world_with(&[("grove_tree", "")]);
        let line = unbuilt_line(&GROVE, &world, &toml::Table::new(), Some(&in_use)).unwrap();
        assert!(
            line.ends_with(
                "stand still; add `grove = \"*\"` under [packages] in game/flint.toml, then run \
                 `flint build` for a player with it"
            ),
            "{line}"
        );
    }

    /// The table is the manifests': every package this crate has a part
    /// of, each with its `[provides]` and `[without]`, read again here
    /// through flint-core's parser.
    #[test]
    #[allow(clippy::disallowed_methods)] // a test reads the tree's own folders off the disk
    fn the_table_is_the_manifests() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
        let manifests = flint_core::package::Packages::read(&folder);
        let names: Vec<&str> = crate::packages::WITHOUT.iter().map(|w| w.package).collect();
        assert_eq!(names, crate::packages::PLAYER_PACKAGES);
        for without in crate::packages::WITHOUT {
            let m = manifests.get(without.package).unwrap();
            assert_eq!(without.components, m.provides.components);
            assert_eq!(without.scene_tables, m.provides.scene_tables);
            assert_eq!(without.archetypes, m.provides.archetypes);
            assert_eq!(without.fields, m.provides.fields);
            assert_eq!(without.does, m.without.does.as_deref());
            assert_eq!(without.policies, m.without.policies);
            assert_eq!(without.specs, m.provides.specs);
            // Its looks are its folder's `styles/*.look.toml` (#2017)
            let styles = folder.join(without.package).join("styles");
            let mut looks: Vec<String> = std::fs::read_dir(&styles)
                .map(|rd| {
                    rd.flatten()
                        .filter_map(|e| {
                            let name = e.file_name().to_string_lossy().into_owned();
                            name.strip_suffix(".look.toml").map(String::from)
                        })
                        .collect()
                })
                .unwrap_or_default();
            looks.sort();
            assert_eq!(without.looks, looks, "{}", without.package);
        }
        let pencil = crate::packages::WITHOUT
            .iter()
            .find(|w| w.package == "pencil");
        assert!(pencil.is_some_and(|w| w.looks.contains(&"graphite")));
    }

    #[test]
    fn procgen_names_only_what_a_spec_would_make() {
        let mut files = MemorySource::new();
        files.insert(
            "game/specs/oak.procgen.toml",
            "[meta]\nname = \"oak_tree\"\ngenerator = \"tree_v1\"\n",
        );
        files.insert(
            "game/specs/rock.procgen.toml",
            "[meta]\nname = \"rock\"\ngenerator = \"rock_v1\"\n",
        );
        files.insert("game/flint.toml", "[project]\n");
        vfs::scoped(Arc::new(files), || {
            let project = Project::discover(Path::new("game/demo.scene.toml")).unwrap();
            let world = world_with(&[
                ("model", "asset = \"oak_tree\""),
                ("model", "asset = \"barrel\""),
                ("material", "texture = \"oak_tree\""),
            ]);
            let scene = "game/demo.scene.toml";
            assert_eq!(
                names_a_spec_would_make(&world, &project, scene),
                ["oak_tree"]
            );
            let line = procgen_line(&world, &project, scene).unwrap();
            assert!(
                line.contains("1 asset named by a spec (oak_tree)"),
                "{line}"
            );
            let plain = world_with(&[("model", "asset = \"barrel\"")]);
            assert_eq!(procgen_line(&plain, &project, scene), None);
        });
    }
}
