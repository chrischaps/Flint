use super::*;
use crate::vfs::{self, MemorySource};
use std::sync::Arc;

const LIVING: &str = "[package]\nname = \"living\"\nversion = \"0.1.0\"\ntier = \"feature\"\n\
summary = \"Props that hold and glide\"\nengine = \"^0.1\"\n\
[requires]\nprocgen = \"*\"\n[build]\nfeatures = [\"living\"]\n\
[provides]\ncrates = [\"flint-living\"]\ncomponents = [\"living_prop\"]\n";

const KERNEL: &str = "[package]\nname = \"engine\"\nversion = \"0.1.0\"\ntier = \"kernel\"\n\
summary = \"The kernel\"\napi = \"0.1.0\"\n[provides]\ncrates = [\"flint-core\"]\n";

const PROCGEN: &str = "[package]\nname = \"procgen\"\nversion = \"0.1.0\"\ntier = \"standard\"\n\
summary = \"Specs\"\nengine = \"^0.1\"\n[provides]\ncrates = [\"flint-procgen\"]\n";

fn file() -> &'static Path {
    Path::new("packages/living/package.toml")
}

/// Every mistake of `text`, each as `field: message`.
fn mistakes(text: &str) -> Vec<String> {
    parse(text, file())
        .unwrap_err()
        .into_iter()
        .map(|d| {
            assert_eq!(d.code, codes::BAD_PACKAGE);
            assert_eq!(d.file.as_deref(), Some(file()));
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
fn a_manifest_reads_whole() {
    let p = parse(LIVING, file()).unwrap();
    assert_eq!(p.name, "living");
    assert_eq!(p.version, "0.1.0");
    assert_eq!(p.tier, Tier::Feature);
    assert_eq!(p.engine.as_deref(), Some("^0.1"));
    assert_eq!(p.api, None);
    assert_eq!(p.requires.get("procgen").map(String::as_str), Some("*"));
    assert_eq!(p.features, ["living"]);
    assert_eq!(p.provides.of(Kind::Crate), ["flint-living"]);
    assert_eq!(p.provides.of(Kind::Component), ["living_prop"]);
    assert!(p.provides.of(Kind::Command).is_empty());
    assert_eq!(p.dir(), Path::new("packages/living"));
    assert_eq!(p.cli, None);
}

/// `[rust] cli` names the crate the CLI launcher lists (#1554): one of the
/// package's own crates, and nothing else is a key there.
#[test]
fn rust_cli_is_one_of_the_packages_crates() {
    let with = |rust: &str| format!("{LIVING}[rust]\n{rust}\n");
    let p = parse(&with("cli = \"flint-living\""), file()).unwrap();
    assert_eq!(p.cli.as_deref(), Some("flint-living"));
    assert_eq!(
        mistakes(&with("cli = \"flint-core\"")),
        ["rust.cli: `flint-core` is no crate of this package: name one of [provides] crates"]
    );
    let found = mistakes(&with("cly = \"flint-living\""));
    assert!(
        found[0].starts_with(
            "rust.cly: unknown key `cly` in [rust] (the keys are player, cli, devices, public)"
        ),
        "{found:#?}"
    );
}

/// `[rust] player` names the crate the player launcher lists (#1555), held
/// to the package's crates as `cli` is.
#[test]
fn rust_player_is_one_of_the_packages_crates() {
    let with = |rust: &str| format!("{LIVING}[rust]\n{rust}\n");
    let p = parse(&with("player = \"flint-living\""), file()).unwrap();
    assert_eq!(
        (p.player.as_deref(), p.cli.as_deref()),
        (Some("flint-living"), None)
    );
    assert_eq!(
        mistakes(&with("player = \"flint-core\"")),
        ["rust.player: `flint-core` is no crate of this package: name one of [provides] crates"]
    );
}

/// `[rust.devices]` (#1568): for a launcher's device feature, the package's
/// crates' features it turns on, each `crate/feature` of a crate of its own.
#[test]
fn rust_devices_name_features_of_the_packages_crates() {
    let with = |devices: &str| format!("{LIVING}[rust.devices]\n{devices}\n");
    let p = parse(&with("audio = [\"flint-living/device\"]"), file()).unwrap();
    assert_eq!(
        p.devices.get("audio").map(Vec::as_slice),
        Some(&["flint-living/device".to_string()][..])
    );
    assert!(parse(LIVING, file()).unwrap().devices.is_empty());
    assert_eq!(
        mistakes(&with("audio = [\"flint-core/device\", \"flint-living\"]")),
        [
            "rust.devices.audio[0]: `flint-core` is no crate of this package: name one of [provides] crates",
            "rust.devices.audio[1]: `flint-living` is no crate's feature: write `crate/feature`",
        ]
    );
    assert_eq!(
        mistakes(&format!("{LIVING}[rust]\ndevices = \"audio\"\n")),
        ["rust.devices: a table, not a string"]
    );
}

/// `[with.<package>] features` (ADR 0137 decision 9, #1558): a part that
/// needs another package listed too. Each names features, and nothing else
/// is a key there; a part with the package itself is a mistake.
#[test]
fn a_part_with_another_package_names_its_features() {
    let with = |part: &str| format!("{LIVING}{part}\n");
    let p = parse(
        &with("[with.debug-hud]\nfeatures = [\"flint-living/debug-hud\"]"),
        file(),
    )
    .unwrap();
    assert_eq!(
        p.with.get("debug-hud").map(Vec::as_slice),
        Some(&["flint-living/debug-hud".to_string()][..])
    );
    assert!(parse(LIVING, file()).unwrap().with.is_empty());
    let found = mistakes(&with("[with.debug-hud]\nfeature = [\"x\"]"));
    assert!(
        found[0].starts_with("with.debug-hud.feature: unknown key `feature`"),
        "{found:#?}"
    );
    assert_eq!(
        mistakes(&with("[with.living]\nfeatures = []")),
        ["with.living: a package's part with itself is the package: put it in [build]"]
    );
}

/// A part with a package no manifest names is the cross-file check's.
#[test]
fn a_part_with_no_package_is_named() {
    let mut src = MemorySource::new();
    src.insert("p/engine/package.toml", KERNEL);
    src.insert("p/procgen/package.toml", PROCGEN);
    src.insert(
        "p/living/package.toml",
        format!("{LIVING}[with.debug-hd]\nfeatures = []\n"),
    );
    vfs::scoped(Arc::new(src), || {
        let read = Packages::read(Path::new("p"));
        let said: Vec<String> = read.problems.iter().map(|d| d.message.clone()).collect();
        assert!(
            said.contains(&"has a part with `debug-hd`, and no package is named that".to_string()),
            "{said:#?}"
        );
    });
}

#[test]
fn a_misspelled_key_or_table_is_named_with_the_nearest() {
    let text = LIVING
        .replace("summary", "sumary")
        .replace("[build]", "[biuld]")
        .replace("components =", "componets =");
    let found = mistakes(&text);
    assert!(
        found.contains(&"package.sumary: unknown key `sumary` in [package] (the keys are name, version, tier, summary, engine, api) (did you mean `summary`?)".to_string()),
        "{found:#?}"
    );
    assert!(found.contains(&"package.summary: missing: one line on what it is".to_string()));
    assert!(
        found
            .iter()
            .any(|f| f.starts_with("biuld: unknown table `[biuld]`")
                && f.ends_with("(did you mean `build`?)")),
        "{found:#?}"
    );
    assert!(
        found
            .iter()
            .any(|f| f.starts_with("provides.componets: unknown key")
                && f.ends_with("(did you mean `components`?)")),
        "{found:#?}"
    );
}

#[test]
fn every_mistake_is_reported_at_once() {
    let text =
        "[package]\nname = \"Living\"\nversion = \"1\"\ntier = \"feture\"\nsummary = \"a\\nb\"\n\
        engine = \"not a range\"\n[requires]\nmusic = 3\n[provides]\ncrates = [\"a\", \"a\", 4]\n\
        commands = [\"music --chart\"]\nflags = [\"--ai-refine\", \"render --ai-refine a b\"]\n\
        fields = [\"chart\", \"music_session.*\", \"music_session.chart\"]\n";
    let found = mistakes(text);
    for want in [
        "package.name: `Living` is no package name",
        "package.version: `1` is no semver version",
        "package.tier: `feture` is no tier (the tiers are kernel, standard, feature, game) (did you mean `feature`?)",
        "package.summary: one line, not empty",
        "package.engine: `not a range` is no version requirement",
        "requires.music: a version requirement string",
        "provides.crates[1]: `a` is listed twice",
        "provides.crates[2]: a string, not an integer",
        "provides.commands[0]: `music --chart` is no command path",
        "provides.flags[0]: `--ai-refine` is no flag line",
        "provides.flags[1]: `render --ai-refine a b` is no flag line",
        "provides.fields[0]: `chart` is no field",
        "provides.fields[1]: `music_session.*` is no field",
    ] {
        assert!(
            found.iter().any(|f| f.starts_with(want)),
            "missing {want:?} in {found:#?}"
        );
    }
    assert!(
        !found.iter().any(|f| f.starts_with("provides.fields[2]")),
        "{found:#?}"
    );
}

/// #1915: a scene table's field entry (`post_process.styles.invert`) is
/// followed through the nested tables a scene writes, and a family's `*`
/// is any key there.
#[test]
fn a_scene_tables_field_is_followed_through_its_nested_tables() {
    let tables: toml::Table = toml::from_str(
        "[post_process]\nbloom = true\n[post_process.styles.invert]\nstrength = 1\n",
    )
    .unwrap();
    assert!(table_writes_field("post_process.styles.invert", &tables));
    assert!(table_writes_field("post_process.styles.*", &tables));
    assert!(!table_writes_field("post_process.styles.ascii", &tables));
    assert!(!table_writes_field("environment.styles.invert", &tables));
    let dotted: toml::Table = toml::from_str("[post_process]\n\"styles.invert\" = 1\n").unwrap();
    assert!(table_writes_field("post_process.styles.invert", &dotted));
    assert!(!table_writes_field(
        "post_process.styles.invert",
        &toml::Table::new()
    ));
}

/// #2016: an entry naming a style's table gives that style's name, the one
/// a `style_mask` writes; a family, a deeper key or another table none.
#[test]
fn a_style_tables_entry_names_its_style() {
    assert_eq!(style_of_field("post_process.styles.ascii"), Some("ascii"));
    assert_eq!(
        style_of_field("post_process.styles.display_bloom"),
        Some("display_bloom")
    );
    assert_eq!(style_of_field("post_process.styles.*"), None);
    assert_eq!(style_of_field("post_process.styles.ascii.scale"), None);
    assert_eq!(style_of_field("post_process.styles."), None);
    assert_eq!(style_of_field("post_process.bloom"), None);
    assert_eq!(style_of_field("terrain.grass.*"), None);
}

/// #1581: a `[provides] fields` entry is a component and one field.
#[test]
fn a_field_entry_is_a_component_and_one_of_its_fields() {
    assert_eq!(
        field_of("music_session.chart"),
        Some(("music_session", "chart"))
    );
    // A dotted key, as a schema declares `"grass.enabled"`, and a family
    // of them (#1896)
    assert_eq!(
        field_of("terrain.grass.enabled"),
        Some(("terrain", "grass.enabled"))
    );
    assert_eq!(field_of("terrain.grass.*"), Some(("terrain", "grass.*")));
    for bad in [
        "chart",
        ".chart",
        "music_session.",
        "music session.chart",
        "terrain.*",
        "terrain.grass..x",
        "terrain.grass*",
        "terrain.*.density",
        "terrain.grass.",
    ] {
        assert_eq!(field_of(bad), None, "{bad}");
    }
}

/// #1896: an entry names its own field, and a family each field under it,
/// never the family's own name or a longer word that starts the same.
#[test]
fn a_field_family_names_each_field_under_it() {
    assert!(field_names("music_session.chart", "music_session.chart"));
    assert!(!field_names("music_session.chart", "music_session.charts"));
    assert!(field_names("terrain.grass.*", "terrain.grass.enabled"));
    assert!(field_names("terrain.grass.*", "terrain.grass.color_tip"));
    assert!(!field_names("terrain.grass.*", "terrain.grass"));
    assert!(!field_names("terrain.grass.*", "terrain.grassy"));
    assert!(!field_names("terrain.grass.*", "terrain.height_scale"));

    let terrain: toml::Value = toml::toml! {
        heightmap = "h.png"
        "grass.density" = 8.0
    }
    .into();
    let bare: toml::Value = toml::toml! { heightmap = "h.png" }.into();
    assert!(writes_field("terrain.grass.*", |c| (c == "terrain").then_some(&terrain)));
    assert!(!writes_field("terrain.grass.*", |c| (c == "terrain").then_some(&bare)));
    assert!(!writes_field("terrain.grass.*", |_| None));

    let provides = Provides {
        fields: vec!["terrain.grass.*".into()],
        ..Provides::default()
    };
    assert!(provides.lists(Kind::Field, "terrain.grass.enabled"));
    assert_eq!(
        provides.entry_for(Kind::Field, "terrain.grass.blades"),
        Some("terrain.grass.*")
    );
    assert!(!provides.lists(Kind::Component, "terrain.grass.enabled"));
}

#[test]
fn the_kernel_states_the_api_and_the_others_a_range_of_it() {
    assert!(parse(KERNEL, Path::new("packages/engine/package.toml")).is_ok());
    let found = mistakes(&KERNEL.replace("api = \"0.1.0\"", "engine = \"^0.1\""));
    assert!(
        found
            .iter()
            .any(|f| f.starts_with("package.engine: the kernel is the engine API")),
        "{found:#?}"
    );
    assert!(
        found.iter().any(|f| f.starts_with("package.api: missing")),
        "{found:#?}"
    );

    let found = mistakes(&LIVING.replace("engine = \"^0.1\"", "api = \"0.1.0\""));
    assert!(
        found
            .iter()
            .any(|f| f.starts_with("package.engine: missing")),
        "{found:#?}"
    );
    assert!(
        found
            .iter()
            .any(|f| f.starts_with("package.api: only the kernel")),
        "{found:#?}"
    );
}

#[test]
fn a_package_does_not_require_itself() {
    let found = mistakes(&LIVING.replace("procgen = \"*\"", "living = \"*\""));
    assert_eq!(
        found,
        ["requires.living: a package does not require itself"]
    );
}

#[test]
fn not_toml_and_no_package_table_are_one_mistake_each() {
    assert!(mistakes("[package")[0].starts_with(": not TOML"));
    assert_eq!(
        mistakes("[provides]\ncrates = []\n"),
        ["package: no [package] table: a manifest names its package, version, tier and summary"]
    );
}

fn folder(files: &[(&str, &str)]) -> Packages {
    let mut source = MemorySource::new();
    for (path, text) in files {
        source.insert(*path, *text);
    }
    vfs::scoped(Arc::new(source), || Packages::read(Path::new("packages")))
}

#[test]
fn a_folder_reads_through_the_vfs_by_tier_then_name() {
    let read = folder(&[
        ("packages/living/package.toml", LIVING),
        ("packages/engine/package.toml", KERNEL),
        ("packages/procgen/package.toml", PROCGEN),
        ("packages/notes/README.md", "no manifest here"),
    ]);
    assert!(read.problems.is_empty(), "{:#?}", read.problems);
    let names: Vec<&str> = read.packages.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["engine", "procgen", "living"]);
    assert_eq!(
        read.owner(Kind::Crate, "flint-procgen").unwrap().name,
        "procgen"
    );
    assert!(read.owner(Kind::Crate, "flint-nothing").is_none());
    assert_eq!(read.get("living").unwrap().tier, Tier::Feature);
}

#[test]
fn an_item_two_packages_provide_names_both() {
    let read = folder(&[
        ("packages/living/package.toml", LIVING),
        ("packages/engine/package.toml", KERNEL),
        (
            "packages/procgen/package.toml",
            &PROCGEN.replace("\"flint-procgen\"", "\"flint-procgen\", \"flint-living\""),
        ),
    ]);
    let lines: Vec<String> = read.problems.iter().map(Diagnostic::one_line).collect();
    assert_eq!(
        lines,
        ["packages/living/package.toml: error[bad-package] field 'provides.crates': the crate `flint-living` is also provided by `procgen` (packages/procgen/package.toml): an item has one owner"]
    );
    assert!(read.failed());
}

#[test]
fn the_checks_across_manifests() {
    let read = folder(&[
        (
            "packages/living/package.toml",
            &LIVING.replace("procgen = \"*\"", "procgn = \"*\""),
        ),
        ("packages/engine/package.toml", KERNEL),
        (
            "packages/core/package.toml",
            &KERNEL.replace("flint-core", "flint-ecs"),
        ),
        ("packages/gen/package.toml", PROCGEN),
    ]);
    let lines: Vec<String> = read.problems.iter().map(Diagnostic::one_line).collect();
    for want in [
        "packages/living/package.toml: error[bad-package] field 'requires.procgn': requires `procgn`, and no package is named that (did you mean `procgen`?)",
        "packages/core/package.toml: error[bad-package] field 'package.name': the package `engine` is in the folder `core`: a package's folder is its name",
        "packages/engine/package.toml: error[bad-package] field 'package.name': the package `engine` is also named in packages/core/package.toml: a name is one package",
        "packages/gen/package.toml: error[bad-package] field 'package.name': the package `procgen` is in the folder `gen`: a package's folder is its name",
        "error[bad-package] field 'package.tier': a second kernel (the first is `engine`): there is one kernel",
    ] {
        assert!(lines.iter().any(|l| l.ends_with(want) || l == want), "missing {want:?} in {lines:#?}");
    }
}

#[test]
fn a_folder_that_isnt_there_is_one_mistake() {
    let read = folder(&[]);
    assert!(read.packages.is_empty());
    assert_eq!(read.problems.len(), 1);
    assert!(read.problems[0]
        .message
        .starts_with("no package folder here"));
}

#[test]
fn the_engines_packages_are_the_subtrees_then_the_checkouts() {
    let mut game = MemorySource::new();
    game.insert("game/engine/packages/living/package.toml", LIVING);
    game.insert("game/engine/crates/flint-core/Cargo.toml", "");
    vfs::scoped(Arc::new(game), || {
        assert_eq!(
            engine_packages_dir(Path::new("game")),
            Some(PathBuf::from("game/engine/packages"))
        );
        assert_eq!(
            engine_packages_dir(Path::new("game/engine")),
            Some(PathBuf::from("game/engine/packages"))
        );
    });
    let mut stray = MemorySource::new();
    stray.insert("notes/packages/x/package.toml", LIVING);
    vfs::scoped(Arc::new(stray), || {
        // A `packages/` folder is the engine's only in an engine checkout
        assert_eq!(engine_packages_dir(Path::new("notes")), None);
    });
}

/// The repo's own manifests read with no mistake, every folder's. flint-cli's
/// completeness test holds what they list to the tree. The folders are
/// counted off the disk: a pinned 21 went stale as the style families became
/// packages and nobody saw, as CI ran no unit test (#1404).
#[test]
fn the_engines_manifests_read() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
    let read = Packages::read(&dir);
    let lines: Vec<String> = read.problems.iter().map(Diagnostic::one_line).collect();
    assert!(lines.is_empty(), "{lines:#?}");
    let folders = std::fs::read_dir(&dir)
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .path()
                .join("package.toml")
                .is_file()
        })
        .count();
    assert!(folders > 1, "{} holds {folders} manifests", dir.display());
    assert_eq!(read.packages.len(), folders);
    assert_eq!(read.packages[0].name, "engine");
    assert_eq!(read.packages[0].tier, Tier::Kernel);
}

/// `[without]` (#1585): what a build without the package still says of it
/// and the policy names a game state may give in every build. Its keys are
/// named, and an empty `does` is a mistake.
#[test]
fn without_says_what_a_build_without_the_package_knows() {
    let p = parse(LIVING, file()).unwrap();
    assert_eq!(p.without, Without::default());
    let with = |without: &str| format!("{LIVING}[without]\n{without}\n");
    let p = parse(
        &with("does = \"stand still\"\npolicies = [\"living\"]"),
        file(),
    )
    .unwrap();
    assert_eq!(p.without.does.as_deref(), Some("stand still"));
    assert_eq!(p.without.policies, ["living"]);
    let found = mistakes(&with("does = \" \"\npolicy = \"living\""));
    assert!(
        found.iter().any(|f| f.starts_with("without.does: empty")),
        "{found:#?}"
    );
    assert!(
        found.iter().any(|f| f.starts_with(
            "without.policy: unknown key `policy` in [without] (the keys are does, policies)"
        )),
        "{found:#?}"
    );
}

/// `[provides] specs` (#1595): a pattern of the spec files a package makes
/// assets from, `*` and then their ending, which names a file by its path
/// or its name and nothing shorter; anything else is a mistake.
#[test]
fn specs_name_the_spec_files_a_package_makes_assets_from() {
    let text = format!("{PROCGEN}specs = [\"*.procgen.toml\"]\n");
    let p = parse(&text, Path::new("packages/procgen/package.toml")).unwrap();
    assert_eq!(p.provides.of(Kind::Spec), ["*.procgen.toml"]);
    assert!(p.provides.makes_from("specs/oak.procgen.toml"));
    assert!(p.provides.makes_from("oak.procgen.toml"));
    assert!(!p.provides.makes_from(".procgen.toml"));
    assert!(!p.provides.makes_from("oak.procgen.toml.bak"));
    assert!(!p.provides.makes_from("oak.scene.toml"));
    let packages = Packages {
        dir: Path::new("packages").to_path_buf(),
        packages: vec![p],
        problems: Vec::new(),
    };
    assert_eq!(
        packages
            .spec_owner("woozy/grove_oak.procgen.toml")
            .map(|p| p.name.as_str()),
        Some("procgen")
    );
    assert!(packages.spec_owner("grove.scene.toml").is_none());

    let found = mistakes(&format!(
        "{LIVING}specs = [\"procgen.toml\", \"*\", \"*.a*b\", \"*specs/x.toml\"]\n"
    ));
    for i in 0..4 {
        let want = format!("provides.specs[{i}]: `");
        assert!(
            found
                .iter()
                .any(|f| f.starts_with(&want) && f.contains("is no spec pattern")),
            "{found:#?}"
        );
    }
}

/// A flag line's value (#1595): one word, or `<prefix>.*` for every word
/// past the prefix (`render --sweep wooze.*`).
#[test]
fn a_flag_lines_value_names_its_word_or_every_word_past_its_prefix() {
    let sweep = FlagLine::parse("render --sweep wooze.*").unwrap();
    assert_eq!(sweep.value, Some("wooze.*"));
    assert!(sweep.names_value("wooze.glide"));
    assert!(sweep.names_value("wooze.preset"));
    assert!(!sweep.names_value("wooze."));
    assert!(!sweep.names_value("woozey.glide"));
    assert!(!sweep.names_value("ascii.cell"));
    let strategy = FlagLine::parse("asset resolve --strategy ai_generate").unwrap();
    assert!(strategy.names_value("ai_generate"));
    assert!(!strategy.names_value("ai_generate_more"));
    assert!(!FlagLine::parse("render --ai-refine")
        .unwrap()
        .names_value("x"));
}

/// #2018: a style is the package's whose `[provides] fields` gives its
/// table, a look the package's that keeps its file; a name that is a path,
/// a variant or nobody's is no package's.
#[test]
fn a_style_and_a_look_are_named_by_the_packages_that_bring_them() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
    let read = Packages::read(&dir);
    let style = |n: &str| read.style_owner(n).map(|p| p.name.as_str());
    let look = |n: &str| read.look_owner(n).map(|p| p.name.as_str());
    assert_eq!(style("ascii"), Some("ascii"));
    assert_eq!(style("pencil"), Some("pencil"));
    assert_eq!(style("invert"), Some("invert"));
    assert_eq!(look("graphite"), Some("pencil"));
    assert_eq!(look("coloured_pencil"), Some("pencil"));
    assert_eq!(look("matrix"), Some("ascii"));
    assert_eq!(style("graphite"), None, "a look is no style");
    assert_eq!(look("pencil"), None, "a style is no look");
    assert_eq!(style("mask_view"), None, "the frame's own view");
    assert_eq!(style("ascii{ramp=blocks}"), None);
    assert_eq!(look("../pencil/styles/graphite"), None);
    assert_eq!(look(""), None);
}

/// An `engine` range is held to the kernel's `api`, and a `[requires]`
/// range to the required package's version, each naming both numbers and
/// both files (#2116).
#[test]
fn a_range_the_versions_on_disk_miss_names_both_numbers() {
    let read = folder(&[
        (
            "packages/living/package.toml",
            &LIVING
                .replace("engine = \"^0.1\"", "engine = \"^0.2\"")
                .replace("procgen = \"*\"", "procgen = \"^0.3\""),
        ),
        ("packages/engine/package.toml", KERNEL),
        ("packages/procgen/package.toml", PROCGEN),
    ]);
    let lines: Vec<String> = read.problems.iter().map(Diagnostic::one_line).collect();
    assert_eq!(
        lines,
        [
            "packages/living/package.toml: error[bad-package] field 'package.engine': \
             `engine = \"^0.2\"` doesn't admit the engine API on disk: the kernel's `api` is \
             0.1.0 (packages/engine/package.toml) (a range that admits 0.1.0 \
             (`engine = \"^0.1\"`), or a kernel whose `api` this range admits)",
            "packages/living/package.toml: error[bad-package] field 'requires.procgen': \
             requires `procgen = \"^0.3\"`, and `procgen` is 0.1.0 \
             (packages/procgen/package.toml) (a range that admits 0.1.0 \
             (`procgen = \"^0.1\"`))",
        ]
    );
    assert!(read.failed());

    // Ranges the versions meet say nothing: `*`, a caret, a bound
    let read = folder(&[
        (
            "packages/living/package.toml",
            &LIVING
                .replace("engine = \"^0.1\"", "engine = \">=0.1, <0.3\"")
                .replace("procgen = \"*\"", "procgen = \"^0.1.0\""),
        ),
        ("packages/engine/package.toml", KERNEL),
        ("packages/procgen/package.toml", PROCGEN),
    ]);
    assert!(read.problems.is_empty(), "{:#?}", read.problems);
}

/// `"*"` is any version, a pre-release too, though Cargo's `*` passes one
/// over; a caret keeps Cargo's rule (ADR 0145 section 6).
#[test]
fn star_admits_every_version_and_a_caret_keeps_cargos_rule() {
    assert!(admits("*", "0.3.0-rc.1"));
    assert!(admits("*", "7.0.0"));
    assert!(admits("^0.1", "0.1.9"));
    assert!(!admits("^0.1", "0.2.0"));
    assert!(!admits("^0.3", "0.3.0-rc.1"));
    assert!(admits("^0.3.0-rc", "0.3.0-rc.1"));
    assert!(
        admits("not a range", "0.1.0"),
        "its file's own check names it"
    );
    assert_eq!(caret("0.1.0"), "^0.1");
    assert_eq!(caret("1.4.2"), "^1.4");
}

/// #2175: the kernel says where each package the engine doesn't carry
/// lives, a repository and the requirement a line names; no other tier
/// may, and each entry is held to both.
#[test]
fn the_kernel_says_where_an_outside_package_lives() {
    let kernel = Path::new("packages/engine/package.toml");
    let with = |outside: &str| format!("{KERNEL}[outside]\n{outside}\n");
    let p = parse(
        &with("rhythm = { git = \"https://example.com/flint-rhythm\", version = \"^0.1\" }"),
        kernel,
    )
    .unwrap();
    let at = &p.outside["rhythm"];
    assert!(at.commands.is_empty());
    assert_eq!(
        at.line("rhythm"),
        "rhythm = { version = \"^0.1\", git = \"https://example.com/flint-rhythm\" }"
    );

    let refused = |text: &str| -> Vec<String> {
        parse(text, kernel)
            .unwrap_err()
            .into_iter()
            .map(|d| format!("{}: {}", d.field.unwrap_or_default(), d.message))
            .collect()
    };
    let found = refused(&with("rhythm = { git = \"-oops\", version = \"one\" }"));
    assert!(
        found
            .iter()
            .any(|f| f.starts_with("outside.rhythm.git: the URL")),
        "{found:#?}"
    );
    assert!(
        found
            .iter()
            .any(|f| f.starts_with("outside.rhythm.version: no version requirement")),
        "{found:#?}"
    );
    let found = refused(&with("rhythm = { git = \"https://example.com/r\" }"));
    assert!(
        found
            .iter()
            .any(|f| f.starts_with("outside.rhythm.version")),
        "{found:#?}"
    );
    let p = parse(
        &with(
            "rhythm = { git = \"https://example.com/r\", version = \"^0.1\", \
             commands = [\"music chart\"] }",
        ),
        kernel,
    )
    .unwrap();
    assert_eq!(p.outside["rhythm"].commands, ["music chart"]);
    let found = refused(&with("rhythm = \"https://example.com/r\""));
    assert_eq!(found, ["outside.rhythm: a table, not a string"]);

    let found = mistakes(&format!(
        "{LIVING}[outside]\nrhythm = {{ git = \"https://example.com/r\", version = \"^0.1\" }}\n"
    ));
    assert_eq!(
        found,
        ["outside: only the kernel's manifest says where the packages the engine doesn't carry live"]
    );
}

/// #2173, #2175: `[recommends]` names packages that go well with this one,
/// each with its reason on one line (music recommends rhythm).
#[test]
fn recommends_names_a_package_and_why() {
    let p = parse(
        &format!("{LIVING}[recommends]\nmusic = \"props that sway on the beat\"\n"),
        file(),
    )
    .unwrap();
    assert_eq!(
        p.recommends.get("music").map(String::as_str),
        Some("props that sway on the beat")
    );
    assert_eq!(
        mistakes(&format!("{LIVING}[recommends]\nliving = \"itself\"\n")),
        ["recommends.living: a package does not recommend itself"]
    );
    assert_eq!(
        mistakes(&format!("{LIVING}[recommends]\nmusic = true\n")),
        ["recommends.music: a one-line reason (`flipbook = \"sprite sheets played as clips\"`), not a boolean"]
    );
    assert_eq!(
        mistakes(&format!("{LIVING}[recommends]\nmusic = \"\"\n")),
        ["recommends.music: the reason is one line of text, not empty"]
    );
}

/// #2175: `[rust] public` names the package's own crates that a package
/// outside the repository builds against, which the bump check holds.
#[test]
fn rust_public_is_one_of_the_packages_crates() {
    let p = parse(
        &format!("{LIVING}[rust]\npublic = [\"flint-living\"]\n"),
        file(),
    )
    .unwrap();
    assert_eq!(p.public, ["flint-living"]);
    assert_eq!(
        mistakes(&format!("{LIVING}[rust]\npublic = [\"flint-music\"]\n")),
        ["rust.public[0]: `flint-music` is no crate of this package: name one of [provides] crates"]
    );
}
