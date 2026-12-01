//! The wooze field's word on living's tables, moved with it from
//! flint-procgen's `scene_tables` (#1659): the same scenes, the same words.

use super::*;
use flint_procgen::{
    write_preset, BoilDef, LivingDef, LivingEchoesDef, LivingSpeciesDef, LivingTables,
    LivingVarianceDef, WoozePreset,
};
use flint_schema::{FieldSchema, FieldType, TableSchema};
use flint_wooze::{preset, AMPLITUDE_MAX, JITTER_MAX, STEP_MIN};
use std::collections::HashMap;
use std::path::PathBuf;

/// The living tables of a scene holding `table`.
fn scene(table: &str) -> LivingTables {
    let file: SceneFile = toml::from_str(&format!("[scene]\nname = \"grove\"\n{table}")).unwrap();
    LivingTables::of(&file).unwrap()
}

fn schemas() -> SchemaRegistry {
    // The engine's set as a game gets it, the living package's with it (#1332)
    let dirs = flint_core::project::host_schema_dirs(&["../../../../schemas"], None).dirs;
    SchemaRegistry::load_from_directories(&dirs).unwrap()
}

const GROVE: &str = r#"
[wooze]
preset = "linklater"
glide = 0.4
step = 0.25

[[wooze.zone]]
name = "pocket"
shape = "sphere"
center = [0, 0, 12]
radius = 6
falloff = 4
glide = 0.8

[[wooze.zone]]
name = "hush"
shape = "box"
center = [20, 0, 0]
size = [10, 10, 10]
amplitude = 0.2
step = 2
jitter = 0
"#;

#[test]
fn the_table_becomes_a_field() {
    let def = scene(GROVE).wooze.unwrap();
    let (field, issues) = def.field();
    assert!(issues.is_empty(), "{issues:?}");
    assert_eq!(field.zones().len(), 2);

    let linklater = preset("linklater").unwrap();
    let far = field.sample([100.0, 0.0, 0.0], 0.0);
    assert_eq!(far.amplitude, linklater.amplitude, "from the preset");
    assert_eq!(far.glide, 0.4, "a global key beats its preset");
    assert_eq!(field.sample([0.0, 0.0, 12.0], 0.0).glide, 0.8);
    let hush = field.sample([20.0, 0.0, 0.0], 0.0);
    assert_eq!((hush.amplitude, hush.step, hush.jitter), (0.2, 2.0, 0.0));
}

#[test]
fn a_bare_table_opts_in_at_neutral() {
    let (field, issues) = scene("[wooze]\n").wooze.unwrap().field();
    assert!(issues.is_empty());
    assert_eq!(field.sample([0.0; 3], 0.0), WoozeSample::NEUTRAL);
    assert!(scene("").wooze.is_none());
}

#[test]
fn a_grove_passes_its_schema() {
    let issues = scene(GROVE).wooze.unwrap().check(&schemas());
    assert!(issues.is_empty(), "{issues:?}");
}

#[test]
fn a_malformed_zone_is_named_and_the_good_ones_still_stand() {
    let def = scene(
        r#"
[wooze]
[[wooze.zone]]
name = "good"
shape = "sphere"
center = [0, 0, 0]
radius = 1
glide = 0.5

[[wooze.zone]]
name = "broken"
shape = "sphere"
center = [0, 0, 0]
radius = -1
glide = 0.5

[[wooze.zone]]
shape = "sphere"
center = [0, 0, 0]
glide = 0.5
"#,
    )
    .wooze
    .unwrap();
    let (field, issues) = def.field();
    assert_eq!(field.zones().len(), 1);
    assert_eq!(issues.len(), 2, "{issues:?}");
    assert!(issues[0].to_string().contains("'broken'"), "{}", issues[0]);
    assert!(issues[0].to_string().contains("radius"), "{}", issues[0]);
    assert!(issues[1].to_string().contains("'zone 3'"), "{}", issues[1]);

    let checked = def.check(&schemas());
    assert_eq!(checked.len(), 2, "one each: {checked:?}");
    assert!(checked.iter().any(|i| i.zone.as_deref() == Some("broken")));
}

#[test]
fn a_wrong_type_is_named_with_its_key() {
    let def = scene(
        r#"
[wooze]
[[wooze.zone]]
name = "wrong"
shape = "sphere"
center = [0, 0, 0]
radius = "six"
glide = 0.5
"#,
    )
    .wooze
    .unwrap();
    let issues = def.check(&schemas());
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].zone.as_deref(), Some("wrong"));
    assert!(issues[0].message.contains("radius"), "{issues:?}");
}

/// A game's schemas load after the engine's, so a game can keep its own world
/// within narrower limits, and `flint validate` holds a scene to them.
#[test]
fn a_games_schema_can_tighten_what_a_zone_may_be() {
    let mut schemas = schemas();
    schemas
        .load_table_string(
            r#"
[table.wooze.fields]
step = { type = "f32", min = 1.0 }
zone = { type = "array", element = { type = "table", fields = { glide = { type = "f32", min = 0.0, max = 0.5 } } } }
"#,
        )
        .unwrap();
    let def = scene(GROVE).wooze.unwrap();
    let issues = def.check(&schemas);
    assert_eq!(issues.len(), 2, "{issues:?}");
    assert_eq!(issues[0].zone, None);
    assert!(issues[0].message.contains("step"), "{issues:?}");
    assert_eq!(issues[1].zone.as_deref(), Some("pocket"));
    assert!(issues[1].message.contains("glide"), "{issues:?}");
}

#[test]
fn a_bad_global_knob_or_preset_is_an_issue_with_no_zone() {
    for bad in ["glide = 2.0", "step = 0.0", "preset = \"nope\""] {
        let def = scene(&format!("[wooze]\n{bad}\n")).wooze.unwrap();
        let issues = def.check(&schemas());
        assert_eq!(issues.len(), 1, "{bad}: {issues:?}");
        assert_eq!(issues[0].zone, None);
        assert_eq!(def.field().0.sample([0.0; 3], 0.0), WoozeSample::NEUTRAL);
    }
}

#[test]
fn a_misspelt_global_knob_fails_the_table() {
    let file: SceneFile = toml::from_str("[scene]\nname = \"g\"\n[wooze]\ngilde = 0.3\n").unwrap();
    let bad = LivingTables::of(&file);
    assert!(bad.unwrap_err().contains("[wooze]: unknown field `gilde`"));
}

/// The schema is what agents read and games override, the code is what runs,
/// so they have to say the same thing.
#[test]
fn the_schema_and_the_field_agree_on_every_knob() {
    let schemas = schemas();
    let wooze = schemas
        .get_table("wooze")
        .expect("packages/living/schemas/scene/wooze.toml");
    let zone = zone_fields(wooze);
    let ranges = [
        ("amplitude", Some(0.0), Some(f64::from(AMPLITUDE_MAX))),
        ("step", Some(f64::from(STEP_MIN)), None),
        ("glide", Some(0.0), Some(1.0)),
        ("jitter", Some(0.0), Some(f64::from(JITTER_MAX))),
    ];
    for (table, fields) in [("wooze", &wooze.fields), ("wooze.zone", zone)] {
        for (name, min, max) in ranges {
            let field = fields.get(name).unwrap_or_else(|| panic!("{table}.{name}"));
            let close = |a: Option<f64>, b: Option<f64>| match (a, b) {
                (Some(a), Some(b)) => (a - b).abs() < 1e-6,
                (None, None) => true,
                _ => false,
            };
            assert!(close(field.min, min), "{name} min {:?}", field.min);
            assert!(close(field.max, max), "{name} max {:?}", field.max);
        }
    }
    let mut names: Vec<&str> = zone.keys().map(String::as_str).collect();
    names.sort_unstable();
    let mut keys = flint_wooze::ZONE_KEYS.to_vec();
    keys.sort_unstable();
    assert_eq!(names, keys);
}

/// What `[table.wooze]` says one `[[wooze.zone]]` entry holds.
fn zone_fields(wooze: &TableSchema) -> &HashMap<String, FieldSchema> {
    let FieldType::Array { element } = &wooze.get_field("zone").expect("zone").field_type else {
        panic!("wooze.zone is an array");
    };
    let FieldType::Fields { fields } = &**element else {
        panic!("a zone is a table with fields");
    };
    fields
}

fn wooze_of(scene: &SceneFile) -> Option<WoozeDef> {
    LivingTables::of(scene).unwrap().wooze
}

fn living_of(scene: &SceneFile) -> Option<LivingDef> {
    LivingTables::of(scene).unwrap().living
}

fn tuned() -> WoozePreset {
    WoozePreset {
        wooze: WoozeKnobs {
            amplitude: Some(0.7),
            // Neither reads back from a rounded decimal.
            step: Some(1.0 / 3.0),
            glide: Some(0.1 + 0.2),
            jitter: Some(2.0),
        },
        living: LivingDef {
            shadows: None,
            stagger: Some("per_branch".into()),
            echoes: Some(LivingEchoesDef {
                count: Some(3),
                spread: Some(1.8),
                alpha: Some(0.15),
            }),
            variance: Some(LivingVarianceDef {
                amount: Some(1.0),
                steady: Some(0.0),
                keep_size: Some(false),
            }),
            softness: Some(0.35),
            jitter_rate: Some(1.0 / 3.0 + 1.0),
            row_rate: Some(0.1 + 0.6),
            species: [(
                "grove_thorn".to_string(),
                LivingSpeciesDef {
                    step: Some(0.1 + 0.15),
                    stagger: Some("none".into()),
                    softness: Some(0.7),
                    jitter_rate: Some(0.5),
                    row_rate: Some(3.0),
                    echoes: Some(LivingEchoesDef {
                        count: Some(1),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )]
            .into(),
        },
        boil: Some(BoilDef {
            enabled: Some(true),
            kuwahara: Some(0.5),
            contour: Some(1.25),
            on: Some(3),
        }),
    }
}

/// A folder of its own, whoever else is running, gone when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("flint_living_preset_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn scene(&self) -> PathBuf {
        self.0.join("grove.scene.toml")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scene_naming(extra: &str) -> SceneFile {
    toml::from_str(&format!(
        "[scene]\nname = \"g\"\n[wooze]\npreset = \"misty\"\n{extra}"
    ))
    .unwrap()
}

#[test]
fn a_file_fills_in_what_the_scene_left_unsaid() {
    let folder = Folder::new("fill");
    write_preset(&folder.scene(), "misty", &tuned()).unwrap();
    let mut scene = scene_naming(
        "glide = 0.9\n[living]\nechoes = { count = 1 }\n[post_process]\nbloom_enabled = true\n",
    );
    assert!(apply_preset_file(&mut scene, &folder.scene()).is_empty());

    let wooze = &wooze_of(&scene).unwrap();
    assert_eq!(wooze.preset, None);
    assert_eq!(wooze.glide, Some(0.9), "the scene's own word stands");
    assert_eq!(wooze.step, Some(1.0 / 3.0));
    let (field, issues) = wooze.field();
    assert!(issues.is_empty(), "{issues:?}");
    assert_eq!(field.sample([0.0; 3], 0.0).jitter, 2.0);

    let living = &living_of(&scene).unwrap();
    let echoes = living.echoes.unwrap();
    assert_eq!(echoes.count, Some(1), "a field at a time");
    assert_eq!(echoes.spread, Some(1.8));
    assert_eq!(living.stagger.as_deref(), Some("per_branch"));
    assert_eq!(living.variance.unwrap().amount, Some(1.0));

    let post = scene.post_process.as_ref().unwrap();
    assert_eq!(post.boil("kuwahara"), Some(0.5));
    assert_eq!(post.boil("contour"), Some(1.25));
    assert_eq!(post.boil_on, 3);
    // Made no table, so switched neither style on
    assert!(post.styles.is_empty());
}

#[test]
fn a_file_beats_a_built_in_of_its_name() {
    let folder = Folder::new("shadow");
    write_preset(&folder.scene(), "calm", &tuned()).unwrap();
    let mut scene: SceneFile =
        toml::from_str("[scene]\nname = \"g\"\n[wooze]\npreset = \"calm\"\n").unwrap();
    assert!(apply_preset_file(&mut scene, &folder.scene()).is_empty());
    let (field, _) = wooze_of(&scene).unwrap().field();
    assert_eq!(field.sample([0.0; 3], 0.0).amplitude, 0.7);
}

#[test]
fn a_built_in_name_and_no_file_is_left_alone() {
    let folder = Folder::new("builtin");
    let mut scene: SceneFile =
        toml::from_str("[scene]\nname = \"g\"\n[wooze]\npreset = \"boil\"\n").unwrap();
    assert!(apply_preset_file(&mut scene, &folder.scene()).is_empty());
    assert_eq!(wooze_of(&scene).unwrap().preset.as_deref(), Some("boil"));
}

#[test]
fn a_bad_file_is_named_and_the_scene_still_loads() {
    let folder = Folder::new("bad");
    let dir = folder.0.join("wooze");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("misty.wooze.toml"), "[wooze]\nstepp = 1\n").unwrap();
    let mut scene = scene_naming("");
    let issues = apply_preset_file(&mut scene, &folder.scene());
    assert_eq!(issues.len(), 1, "{issues:?}");
    let said = issues[0].to_string();
    assert!(said.contains("misty") && said.contains("stepp"), "{said}");
    // And nothing goes on to say it isn't a built-in, too.
    assert!(wooze_of(&scene).unwrap().field().1.is_empty());
}

/// A name that is neither a file nor a built-in is named once, by the
/// fill, and taken out, so the field says nothing more of it (#807).
#[test]
fn a_preset_that_is_nothing_is_named_once() {
    let folder = Folder::new("nothing");
    let mut scene = scene_naming("");
    let issues = apply_preset_file(&mut scene, &folder.scene());
    assert_eq!(issues.len(), 1, "{issues:?}");
    let said = issues[0].to_string();
    assert!(
        said.contains("preset 'misty' isn't a file in wooze/ or one of linklater"),
        "{said}"
    );
    let wooze = wooze_of(&scene).unwrap();
    assert_eq!(wooze.preset, None);
    assert!(wooze.field().1.is_empty());
}

/// The fill is an explicit call (#686): a host that loads a scene naming
/// a preset file and never calls `settle_scene` loses the file's knobs.
/// It is told, by the field every host builds, in words that name the
/// call it skipped; the same scene settled says nothing (#807).
#[test]
fn a_host_that_never_settles_is_told() {
    let folder = Folder::new("unsettled");
    write_preset(&folder.scene(), "misty", &tuned()).unwrap();

    let unsettled = scene_naming("");
    let (field, issues) = wooze_of(&unsettled).unwrap().field();
    assert_eq!(issues.len(), 1, "{issues:?}");
    let said = issues[0].to_string();
    for words in ["preset 'misty' was never filled in", "settle_scene"] {
        assert!(said.contains(words), "{words} in {said}");
    }
    assert_eq!(field.sample([0.0; 3], 0.0).jitter, 1.0, "neutral");

    let mut settled = scene_naming("");
    crate::settle_scene(&mut settled, &folder.scene()).unwrap();
    let (field, issues) = wooze_of(&settled).unwrap().field();
    assert!(issues.is_empty(), "{issues:?}");
    assert_eq!(field.sample([0.0; 3], 0.0).jitter, 2.0, "the file's");
}

/// `glide = 2.0` is the field's to judge.
#[test]
fn a_bad_species_value_is_named_with_its_species() {
    let preset =
        WoozePreset::parse("[living.species.thorn]\nglide = 2.0\nstagger = \"sideways\"\n")
            .unwrap();
    let problems = preset.problems(&WoozeRules);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems.iter().all(|p| p.starts_with("species 'thorn': ")));
}

#[test]
fn a_sample_is_its_four_clock_knobs() {
    let knobs = wooze_knobs_of(&WoozeSample::NEUTRAL);
    assert_eq!(knobs.step, Some(WoozeSample::NEUTRAL.step));
    assert_eq!(knobs.amplitude, Some(WoozeSample::NEUTRAL.amplitude));
    assert_eq!(knobs.glide, Some(WoozeSample::NEUTRAL.glide));
    assert_eq!(knobs.jitter, Some(WoozeSample::NEUTRAL.jitter));
}

/// A knob reads a sample only if it is one of the clock's four, the value the
/// sample holds for it: what procgen's `in_sample` read before #1659.
#[test]
fn only_the_clocks_knobs_read_a_sample() {
    let sample = WoozeSample {
        amplitude: 0.25,
        step: 0.5,
        glide: 0.75,
        jitter: 1.5,
    };
    for knob in LivingKnob::ALL {
        let expected = match knob.key() {
            "amplitude" => Some(0.25),
            "step" => Some(0.5),
            "glide" => Some(0.75),
            "jitter" => Some(1.5),
            _ => None,
        };
        assert_eq!(knob.in_sample(&sample), expected, "{knob:?}");
        assert_eq!(expected.is_some(), knob.is_clock(), "{knob:?}");
    }
}

/// Procgen with no field leaves a name no file has as written; the living
/// package's rules name it and list the built-ins (#1659: the same words as
/// before the move).
#[test]
fn the_rules_are_the_fields_and_no_field_is_procgens() {
    use flint_procgen::NoField;
    assert!(WoozeRules.is_built_in("linklater") && !WoozeRules.is_built_in("misty"));
    assert!(NoField.is_built_in("misty"));
    assert!(WoozeRules.built_in_names().starts_with("linklater"));
    assert!(WoozeRules.check_knob("glide", 2.0).is_err());
    assert!(NoField.check_knob("glide", 2.0).is_ok());
}
