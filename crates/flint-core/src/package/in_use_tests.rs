use super::*;
use crate::project::{schema_dirs, Project, SchemaDirsError};
use crate::vfs::{self, MemorySource};
use std::sync::Arc;

/// A package a binary was built without names its own components and
/// tables as unknown, and nothing else (#1601).
#[test]
fn built_without_names_only_its_own_unknowns() {
    let living = BuiltWithout {
        package: "living".into(),
        components: vec!["living_prop".into()],
        scene_tables: vec!["wooze".into()],
        archetypes: Vec::new(),
    };
    let unknown = |name: &str| Diagnostic::error(codes::UNKNOWN_COMPONENT, "").component(name);
    let table = |name: &str| Diagnostic::warning(codes::UNKNOWN_TABLE, "").table(name);
    assert!(living.names(&unknown("living_prop")));
    assert!(living.names(&table("wooze")));
    assert!(!living.names(&unknown("moss")));
    assert!(
        !living.names(&table("living_prop")),
        "a table is no component"
    );
    let bad_field = Diagnostic::error(codes::BAD_TYPE, "").component("living_prop");
    assert!(!living.names(&bad_field), "only a name it doesn't know");

    // An archetype is named by its message (#1618: first-person's `player`)
    let walker = BuiltWithout {
        package: "first-person".into(),
        components: vec!["character_controller".into()],
        scene_tables: Vec::new(),
        archetypes: vec!["player".into()],
    };
    let archetype = |name: &str| {
        Diagnostic::error(
            codes::UNKNOWN_ARCHETYPE,
            format!("no archetype named `{name}`, so the entity gets no defaults"),
        )
        .field("archetype")
    };
    assert!(walker.names(&archetype("player")));
    assert!(!walker.names(&archetype("crate")));
    assert!(!living.names(&archetype("player")));
}

fn manifest(name: &str, tier: &str, extra: &str) -> String {
    let range = if tier == "kernel" {
        "api = \"0.1.0\""
    } else {
        "engine = \"^0.1\""
    };
    format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\ntier = \"{tier}\"\n\
         summary = \"{name}\"\n{range}\n{extra}"
    )
}

/// An engine checkout's packages, as this tree has them in Phase 1.
fn engine() -> MemorySource {
    let mut files = MemorySource::new();
    add_engine(&mut files, "");
    files
}

/// [`engine`]'s files under `prefix`.
fn add_engine(files: &mut MemorySource, prefix: &str) {
    let mut add = |name: &str, tier: &str, extra: &str| {
        files.insert(
            format!("{prefix}packages/{name}/package.toml"),
            manifest(name, tier, extra),
        );
    };
    add(
        "engine",
        "kernel",
        "[provides]\ncomponents = [\"transform\"]\n",
    );
    add(
        "procgen",
        "standard",
        "[build]\nfeatures = [\"procgen\"]\n[provides]\ncrates = [\"flint-procgen\"]\n",
    );
    add(
        "living",
        "feature",
        "[requires]\nprocgen = \"*\"\n[build]\nfeatures = [\"living\"]\n\
         [provides]\ncomponents = [\"living_prop\"]\nscene_tables = [\"living\"]\n\
         script_modules = [\"living\"]\n",
    );
    add(
        "music",
        "feature",
        "[build]\nfeatures = [\"music\"]\n[provides]\ncomponents = [\"music_session\"]\n",
    );
    files.insert(format!("{prefix}schemas/components/transform.toml"), "");
    files.insert(
        format!("{prefix}packages/living/schemas/components/living_prop.toml"),
        "",
    );
    files.insert(
        format!("{prefix}packages/music/schemas/components/music_session.toml"),
        "",
    );
}

fn list(text: &str) -> Result<PackageList, ListError> {
    let doc: toml::Table = text.parse().unwrap();
    PackageList::read(&doc["packages"], Path::new("flint.toml"))
}

fn in_use(text: &str) -> Result<InUse, Vec<Diagnostic>> {
    vfs::scoped(Arc::new(engine()), || {
        InUse::resolve(&list(text).unwrap(), &Packages::read(Path::new("packages")))
    })
}

fn problems(text: &str) -> Vec<String> {
    in_use(text)
        .unwrap_err()
        .into_iter()
        .map(|d| {
            assert_eq!(d.code, codes::BAD_MANIFEST);
            format!(
                "{}: {}{}",
                d.field.unwrap_or_default(),
                d.message,
                d.hint.map(|h| format!(" ({h})")).unwrap_or_default()
            )
        })
        .collect()
}

#[test]
fn an_empty_list_is_the_kernel_and_the_standard_packages() {
    let u = in_use("[packages]\n").unwrap();
    assert_eq!(
        u.on.iter().map(String::as_str).collect::<Vec<_>>(),
        ["engine", "procgen"]
    );
    let out: Vec<&str> = u.left_out.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(out, ["living", "music"]);
}

#[test]
fn a_listed_feature_brings_what_it_requires() {
    let u = in_use("[packages]\nliving = \"*\"\n").unwrap();
    assert!(u.is_on("living") && u.is_on("procgen") && u.is_on("engine"));
    assert!(!u.is_on("music"));
}

#[test]
fn a_standard_package_set_to_false_is_left_out() {
    let u = in_use("[packages]\nprocgen = false\nmusic = \"^0.1\"\n").unwrap();
    assert!(!u.is_on("procgen"));
    assert!(u.is_on("music"));
    assert_eq!(
        u.hint_for("procgen"),
        "remove `procgen = false` from [packages] in flint.toml"
    );
    assert_eq!(
        u.hint_for("living"),
        "add `living = \"*\"` under [packages] in flint.toml"
    );
}

/// A package the manifests predate (#1678) is one the list can't leave
/// out; those they know are in or out as it says.
#[test]
fn a_package_the_manifests_do_not_know_is_not_left_out() {
    let u = in_use("[packages]\nprocgen = false\n").unwrap();
    assert!(u.is_on("physics"), "no manifest of this engine names it");
    assert!(!u.is_on("procgen"), "known, and set to false");
    assert!(!u.is_on("living"), "known, and a feature nobody listed");
    // Naming it is still an error, so `false` can't leave it out either
    assert!(problems("[packages]\nphysics = false\n")[0].contains("no package `physics`"));
}

#[test]
fn each_mistake_of_the_list_is_named_by_its_line() {
    let found = problems(
        "[packages]\nlivng = \"*\"\nengine = false\nmusic = false\nprocgen = false\nliving = \"*\"\n",
    );
    assert_eq!(
        found,
        [
            "packages.engine: `engine` is the kernel: every game has it",
            "packages.livng: no package `livng` (the packages are engine, procgen, living, music) \
             (did you mean `living`?)",
            "packages.music: `music` is a feature package: it is out unless listed, so `false` \
             says nothing (remove the line `music = false`)",
            "packages.procgen: `living` requires `procgen`, which `procgen = false` leaves out \
             (remove `procgen = false`, or leave `living` out as well)",
        ]
    );
}

#[test]
fn a_line_that_cannot_be_one_is_refused_when_read() {
    let error = |text: &str| {
        let e = list(text).unwrap_err();
        format!("{}: {}", e.key, e.message)
    };
    assert_eq!(
        error("[packages]\nliving = \"one\"\n"),
        "packages.living: `one` is no version requirement (unexpected character 'o' while \
         parsing major version number); write `\"*\"` for any"
    );
    assert!(error("[packages]\nliving = true\n").contains("`living = \"*\"`, not `true`"));
    // A table is a source since #2171: one that names none, or a registry, is refused
    assert!(error("[packages]\nliving = { version = \"*\" }\n").contains("`git = \"<url>\"`"));
    assert!(
        error("[packages]\nliving = { version = \"*\", registry = \"x\" }\n")
            .contains("no registry: name a git repository")
    );
    assert!(error("[packages]\nLiving = \"*\"\n").contains("no package name"));
    assert!(error("packages = 3\n").starts_with("packages: must be a table"));
}

#[test]
fn an_unknown_component_of_a_left_out_package_names_the_line_to_add() {
    let u = in_use("[packages]\n").unwrap();
    let mut found = vec![
        Diagnostic::error(codes::UNKNOWN_COMPONENT, "no schema")
            .file("scenes/grove.scene.toml")
            .entity("oak")
            .component("living_prop"),
        Diagnostic::error(codes::UNKNOWN_COMPONENT, "no schema")
            .file("scenes/grove.scene.toml")
            .entity("birch")
            .component("living_prop"),
        Diagnostic::warning(codes::UNKNOWN_TABLE, "no schema").table("living"),
        Diagnostic::error(codes::UNKNOWN_COMPONENT, "no schema").component("nope"),
    ];
    u.name_unlisted(&mut found);
    // The second prop is counted on the first's line
    assert_eq!(found.len(), 3);
    assert_eq!(found[0].code, codes::UNLISTED_PACKAGE);
    assert_eq!(found[0].entity.as_deref(), Some("oak"));
    assert_eq!(
        found[0].message,
        "the component `living_prop` is the `living` package's, and [packages] doesn't list it \
         (1 other entity too)"
    );
    // ...and named, so a reader filing by entity flags it too (#2228)
    assert_eq!(found[0].others, vec!["birch".to_string()]);
    assert!(found[0].concerns("oak") && found[0].concerns("birch"));
    assert!(!found[0].concerns("ash"));
    assert!(found[1].others.is_empty());
    assert_eq!(
        found[0].hint.as_deref(),
        Some("add `living = \"*\"` under [packages] in flint.toml")
    );
    assert_eq!(found[1].code, codes::UNLISTED_PACKAGE);
    assert_eq!(found[1].severity, crate::diagnostic::Severity::Error);
    assert_eq!(found[2].code, codes::UNKNOWN_COMPONENT);
}

/// A game with the engine at `engine/` and the given `flint.toml`.
fn game(manifest: &str) -> MemorySource {
    let mut files = MemorySource::new();
    add_engine(&mut files, "engine/");
    files.insert("engine/crates/flint-core/Cargo.toml", "");
    files.insert("flint.toml", manifest);
    files.insert("schemas/components/.gitkeep", "");
    files.insert("scenes/a.scene.toml", "");
    files
}

fn dirs_of(manifest: &str) -> Result<Vec<String>, SchemaDirsError> {
    vfs::scoped(Arc::new(game(manifest)), || {
        let found = schema_dirs(Some(Path::new("scenes/a.scene.toml")), &[] as &[&Path])?;
        Ok(found.dirs.iter().map(|d| vfs::normalize(d)).collect())
    })
}

const SCHEMAS: &str = "[project]\nschemas = [\"engine/schemas\", \"schemas\"]\n";

#[test]
fn with_no_packages_key_every_package_schema_loads() {
    assert_eq!(
        dirs_of(SCHEMAS).unwrap(),
        [
            "engine/schemas",
            "engine/packages/living/schemas",
            "engine/packages/music/schemas",
            "schemas"
        ]
    );
}

#[test]
fn a_list_loads_only_the_schemas_of_the_packages_it_lets_in() {
    assert_eq!(
        dirs_of(&format!("{SCHEMAS}[packages]\nmusic = \"*\"\n")).unwrap(),
        ["engine/schemas", "engine/packages/music/schemas", "schemas"]
    );
    assert_eq!(
        dirs_of(&format!("{SCHEMAS}[packages]\n")).unwrap(),
        ["engine/schemas", "schemas"]
    );
    // A package directory the manifest spells out goes with its package
    let spelled = "[project]\nschemas = [\"engine/schemas\", \"engine/packages/living/schemas\", \
                   \"schemas\"]\n[packages]\n";
    assert_eq!(dirs_of(spelled).unwrap(), ["engine/schemas", "schemas"]);
}

#[test]
fn a_mistake_in_the_list_stops_the_schemas_with_its_line() {
    let e = dirs_of(&format!("{SCHEMAS}[packages]\nlivng = \"*\"\n")).unwrap_err();
    let SchemaDirsError::Packages { problems, .. } = &e else {
        panic!("{e}")
    };
    assert_eq!(problems[0].field.as_deref(), Some("packages.livng"));
    assert!(e.to_string().contains("did you mean `living`?"), "{e}");
}

#[test]
fn the_project_keeps_the_list_as_written() {
    vfs::scoped(Arc::new(game("[packages]\nliving = \"^0.1\"\n")), || {
        let project = Project::discover(Path::new("scenes/a.scene.toml")).unwrap();
        let list = project.packages.unwrap();
        assert_eq!(
            list.entries,
            [Listed {
                name: "living".into(),
                wanted: Wanted::Version("^0.1".into())
            }]
        );
    });
    vfs::scoped(Arc::new(game("[project]\nid = \"x\"\n")), || {
        let project = Project::discover(Path::new("scenes/a.scene.toml")).unwrap();
        assert_eq!(project.packages, None);
    });
}

/// A game's own package (#1562): listed, its schemas follow the game's;
/// unlisted, it is left out and its component named; any tier but `game`
/// in the game's folder is refused.
#[test]
fn a_games_own_package_is_listed_like_a_feature_package() {
    let run = |list: &str, tier: &str| {
        let mut files = game(&format!(
            "{SCHEMAS}[packages]
{list}"
        ));
        files.insert(
            "packages/toy/package.toml",
            manifest(
                "toy",
                tier,
                "[provides]
components = [\"toy_spin\"]
",
            ),
        );
        files.insert("packages/toy/schemas/components/toy_spin.toml", "");
        vfs::scoped(Arc::new(files), || {
            schema_dirs(Some(Path::new("scenes/a.scene.toml")), &[] as &[&Path])
        })
    };
    let listed = run(
        "toy = \"*\"
",
        "game",
    )
    .unwrap();
    let dirs: Vec<String> = listed.dirs.iter().map(|d| vfs::normalize(d)).collect();
    assert_eq!(dirs, ["engine/schemas", "schemas", "packages/toy/schemas"]);
    let left = run("", "game").unwrap().packages.unwrap();
    let mut found = vec![Diagnostic::error(codes::UNKNOWN_COMPONENT, "").component("toy_spin")];
    left.name_unlisted(&mut found);
    let hint = found[0].hint.clone().unwrap_or_default();
    assert!(
        hint.starts_with("add `toy = \"*\"` under [packages]"),
        "{hint}"
    );
    assert!(
        run(
            "toy = \"*\"
",
            "feature"
        )
        .is_err(),
        "a game's package is tier game"
    );
}

/// A `[packages]` requirement is held to the package's version on disk
/// (#2116), naming the line, both numbers and the package's manifest.
#[test]
fn a_requirement_the_version_on_disk_misses_is_named_by_its_line() {
    assert_eq!(
        problems("[packages]\nmusic = \"^0.9\"\nliving = \"*\"\n"),
        [
            "packages.music: `music = \"^0.9\"` asks for a version the engine doesn't have: \
          `music` is 0.1.0 (packages/music/package.toml) (write `music = \"^0.1\"` (the \
          version on disk) or `music = \"*\"`; or run `flint build`, which fetches one the \
          line admits from the engine repository's release tags (ADR 0145 section 5))"
        ]
    );
    // One a line, and a met one says nothing
    assert_eq!(
        problems("[packages]\nmusic = \">=0.2\"\nliving = \"=0.0.9\"\nprocgen = \"~0.1\"\n").len(),
        2
    );
    assert!(in_use("[packages]\nmusic = \"^0.1\"\nliving = \"0.1.0\"\n").is_ok());
}

/// #2175: a line naming a package the engine doesn't carry, which the
/// kernel's `[outside]` says where to find, is one mistake whose hint is
/// the line to write in its place.
#[test]
fn a_package_the_engine_does_not_carry_is_named_with_the_line_to_write() {
    let mut files = engine();
    files.insert(
        "packages/engine/package.toml",
        manifest(
            "engine",
            "kernel",
            "[provides]\ncomponents = [\"transform\"]\n\
             [outside]\nrhythm = { git = \"https://example.com/flint-rhythm\", version = \"^0.1\" }\n",
        ),
    );
    let found: Vec<String> = vfs::scoped(Arc::new(files), || {
        InUse::resolve(
            &list("[packages]\nmusic = \"*\"\nrhythm = \"*\"\n").unwrap(),
            &Packages::read(Path::new("packages")),
        )
    })
    .unwrap_err()
    .into_iter()
    .map(|d| {
        format!(
            "{}: {} ({})",
            d.field.unwrap_or_default(),
            d.message,
            d.hint.unwrap_or_default()
        )
    })
    .collect();
    assert_eq!(
        found,
        [
            "packages.rhythm: the engine doesn't carry `rhythm`: it lives in its own repository, \
          https://example.com/flint-rhythm (write `rhythm = { version = \"^0.1\", git = \
          \"https://example.com/flint-rhythm\" }` in its place, then run `flint build`)"
        ]
    );
}
