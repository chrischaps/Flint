//! `flint bundle <scene>` (#382): one scene packed alone with what it
//! reaches, from its project, by the real binary over a fixture project.
//!
//! The scene names a model, a prefab (which names another model) and a
//! script; the script names a sound and a second scene, which names a third
//! model. A third scene, a model and a sound nobody reaches sit beside them
//! and must stay out. The schemas are the engine's own, named by an
//! absolute path as `flint init --engine path` writes them, so they go in
//! at `engine/schemas`.

use flint_core::bundle::Bundle;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

fn engine_schemas() -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    std::fs::canonicalize(dir)
        .unwrap()
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/")
}

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn project(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("flint-bundle-scene-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write(
        &dir,
        "flint.toml",
        &format!(
            "[project]\nid = \"meadows\"\nschemas = [\"{}\", \"schemas\"]\n",
            engine_schemas()
        ),
    );
    write(&dir, "schemas/components/.gitkeep", "");
    write(
        &dir,
        "levels/meadow.scene.toml",
        r#"[scene]
name = "Meadow"
[entities.walker]
archetype = "character"
[entities.walker.transform]
position = [0, 0, 0]
[entities.bench.model]
asset = "bench"
[entities.gate.script]
source = "gate.rhai"
[prefabs.lamp]
template = "lamp"
prefix = "lamp"
"#,
    );
    write(
        &dir,
        "scripts/gate.rhai",
        "import \"doors\" as doors;\nfn on_interact() {\n    play_sound(\"creak.ogg\");\n    \
         load_scene(\"levels/cellar.scene.toml\");\n}\n",
    );
    write(
        &dir,
        "levels/cellar.scene.toml",
        "[scene]\nname = \"Cellar\"\n[entities.barrel.model]\nasset = \"barrel\"\n\
         [entities.conductor.music_session]\nmanifest = \"music/cellar.suite.toml\"\n",
    );
    // A music suite names its stems from the project root
    write(
        &dir,
        "music/cellar.suite.toml",
        "[suite]\nid = \"cellar\"\n[buses.drone]\nfile = \"music/stems/drone.ogg\"\n",
    );
    write(&dir, "music/stems/drone.ogg", "ogg");
    // The prefab names its effect by a bare name the check doesn't follow,
    // so effects go in as the scene's search sees them, with what they name
    write(
        &dir,
        "prefabs/lamp.prefab.toml",
        "[prefab]\nname = \"lamp\"\n[entities.post.model]\nasset = \"lamp_post\"\n\
         [entities.post.particle_effect]\neffect = \"flame\"\n",
    );
    write(
        &dir,
        "particles/flame.particles.toml",
        "[effect]\nname = \"flame\"\n[emitters.core]\ntexture = \"spark.png\"\n",
    );
    write(&dir, "particles/spark.png", "png");
    write(
        &dir,
        "animations/bob.anim.toml",
        "[animation]\nname = \"bob\"\nduration = 1.0\n",
    );
    for model in ["bench", "lamp_post", "unused"] {
        write(&dir, &format!("models/{model}.glb"), "glb");
    }
    // A glTF keeps its texture outside it, as the tavern's models do
    write(
        &dir,
        "models/barrel.gltf",
        r#"{"asset": {"version": "2.0"}, "images": [{"uri": "../textures/oak%20staves.png"}]}"#,
    );
    write(&dir, "textures/oak staves.png", "png");
    write(&dir, "textures/unused.png", "png");
    // A module the script imports: scripts/lib/
    write(&dir, "scripts/lib/doors.rhai", "fn creak() { 1 }\n");
    write(&dir, "audio/creak.ogg", "ogg");
    write(&dir, "audio/unused.ogg", "ogg");
    write(
        &dir,
        "levels/other.scene.toml",
        "[scene]\nname = \"Other\"\n[entities.x.model]\nasset = \"unused\"\n",
    );
    dir
}

fn flint(dir: &Path, args: &[&str]) -> Output {
    Command::new(FLINT)
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run flint")
}

fn ok(o: &Output) -> String {
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        o.status.success(),
        "flint failed\nstdout:\n{out}\nstderr:\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    out
}

fn packed(path: &Path) -> (Bundle, BTreeSet<String>) {
    let bundle = Bundle::parse(std::fs::read(path).unwrap()).unwrap();
    let files = bundle.files().map(|(p, _)| p.to_string()).collect();
    (bundle, files)
}

#[test]
fn a_scene_packs_alone_with_what_it_reaches() {
    let dir = project("reach");
    ok(&flint(&dir, &["bundle", "levels/meadow.scene.toml"]));

    // Beside the scene, named for it
    let (main, files) = packed(&dir.join("levels/dist/meadow.flintpack"));
    assert_eq!(main.manifest.name, "meadow");
    assert_eq!(
        main.manifest.scene.as_deref(),
        Some("levels/meadow.scene.toml")
    );
    // The engine's, named by path, at `engine/schemas`, and the packages'
    // it brings beside it, where a subtree keeps them (#1332); a package's
    // part with another (#1863) inside its package's place, never
    // `external/N` (#1521)
    let listed = &main.manifest.schemas;
    assert_eq!(listed[0], "engine/schemas", "{listed:?}");
    assert!(
        listed[1..]
            .iter()
            .all(|s| s.starts_with("engine/packages/")),
        "{listed:?}"
    );
    for package in ["living", "music", "terrain"] {
        let dir = format!("engine/packages/{package}/schemas");
        assert!(listed.contains(&dir), "{dir} not listed: {listed:?}");
    }
    let terrain = listed
        .iter()
        .position(|s| s == "engine/packages/terrain/schemas")
        .unwrap();
    assert_eq!(
        listed[terrain + 1],
        "engine/packages/grass/schemas/with/terrain"
    );
    assert!(
        !files.iter().any(|f| f.starts_with("external/")),
        "{files:?}"
    );
    assert!(files.contains("engine/packages/living/schemas/components/living_prop.toml"));
    for reached in [
        "flint.toml",
        "levels/meadow.scene.toml",
        "models/bench.glb",
        "scripts/gate.rhai",
        "prefabs/lamp.prefab.toml",
        "models/lamp_post.glb",
        "levels/cellar.scene.toml",
        "models/barrel.gltf",
        "textures/oak staves.png",
        "particles/flame.particles.toml",
        "particles/spark.png",
        "scripts/lib/doors.rhai",
        "animations/bob.anim.toml",
        "engine/schemas/components/transform.toml",
        "engine/schemas/archetypes/character.toml",
    ] {
        assert!(files.contains(reached), "{reached} not packed: {files:?}");
    }
    for unreached in [
        "models/unused.glb",
        "textures/unused.png",
        "levels/other.scene.toml",
    ] {
        assert!(!files.contains(unreached), "{unreached} packed: {files:?}");
    }
    // An empty schema directory has nothing to list
    assert!(!main.manifest.schemas.contains(&"schemas".to_string()));

    // A music session checks its stems as the scene loads, before a late
    // part arrives: they stay in the main bundle
    assert!(files.contains("music/cellar.suite.toml"), "{files:?}");
    assert!(files.contains("music/stems/drone.ogg"), "{files:?}");

    // The sound the script names, in the late part, and only that one
    let (_, audio) = packed(&dir.join("levels/dist/meadow.audio.flintpack"));
    assert_eq!(audio, BTreeSet::from(["audio/creak.ogg".to_string()]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_scene_pack_takes_a_name_and_an_out_dir_and_refuses_scene() {
    let dir = project("flags");
    let said = ok(&flint(
        &dir,
        &[
            "bundle",
            "levels/cellar.scene.toml",
            "--out-dir",
            "web",
            "--name",
            "cellar_only",
            "--list",
        ],
    ));
    assert!(said.contains("models/barrel.gltf"), "{said}");
    assert!(!said.contains("models/bench.glb"), "{said}");
    let (main, _) = packed(&dir.join("web/cellar_only.flintpack"));
    assert_eq!(
        main.manifest.scene.as_deref(),
        Some("levels/cellar.scene.toml")
    );

    let o = flint(
        &dir,
        &[
            "bundle",
            "levels/cellar.scene.toml",
            "--scene",
            "x.scene.toml",
        ],
    );
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("is the scene already"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// #2194: a script's `load_ui` names a layout, and the layout names its
/// style file, both from the project root; the pack follows the chain to
/// the style file, and leaves out a style file nothing names.
#[test]
fn a_scene_packs_the_style_file_its_ui_document_names() {
    let dir = project("ui");
    write(
        &dir,
        "scripts/gate.rhai",
        "fn on_init() {\n    load_ui(\"ui/gate.ui.toml\");\n}\n",
    );
    write(
        &dir,
        "ui/gate.ui.toml",
        "[ui]\nstyle = \"ui/gate.style.toml\"\n\n[elements.sign]\ntype = \"text\"\n\
         class = \"sign\"\ntext = \"Open\"\n",
    );
    write(
        &dir,
        "ui/gate.style.toml",
        "[styles.sign]\nfont_size = 18\n",
    );
    write(
        &dir,
        "ui/unused.style.toml",
        "[styles.sign]\nfont_size = 9\n",
    );
    let said = ok(&flint(&dir, &["bundle", "levels/meadow.scene.toml"]));
    let (_, files) = packed(&dir.join("levels/dist/meadow.flintpack"));
    for reached in ["ui/gate.ui.toml", "ui/gate.style.toml"] {
        assert!(
            files.contains(reached),
            "{reached} not packed: {said}\n{files:?}"
        );
    }
    assert!(!files.contains("ui/unused.style.toml"), "{files:?}");

    // A style file that is nowhere is still refused, naming where it looked
    std::fs::remove_file(dir.join("ui/gate.style.toml")).unwrap();
    let _ = std::fs::remove_dir_all(dir.join("levels/dist"));
    let o = flint(&dir, &["bundle", "levels/meadow.scene.toml"]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("error[missing-file]"), "{err}");
    assert!(
        err.contains("`[ui] style` names `ui/gate.style.toml`, which isn't there"),
        "{err}"
    );
    assert!(!dir.join("levels/dist").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_scene_naming_a_missing_file_writes_nothing() {
    let dir = project("missing");
    // The texture a model reached two scenes away names
    std::fs::remove_file(dir.join("textures/oak staves.png")).unwrap();
    let o = flint(&dir, &["bundle", "levels/meadow.scene.toml"]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("the model names `../textures/oak staves.png`"),
        "{err}"
    );
    assert!(!dir.join("levels/dist").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A belfry whose sounds are all named bare (#2182): a script plays `bell`
/// and `whistle` with no extension, and a trigger plays `knock` and
/// `thud`. The player finds each in `audio/`; so must the pack.
fn belfry(tag: &str) -> PathBuf {
    let dir = project(tag);
    write(
        &dir,
        "levels/belfry.scene.toml",
        r#"[scene]
name = "Belfry"
[entities.ringer.script]
source = "ringer.rhai"
[entities.door.transform]
position = [0, 0, 0]
[entities.door.audio_trigger]
on_collision = "knock"
on_interact = "thud"
"#,
    );
    write(
        &dir,
        "scripts/ringer.rhai",
        "fn on_init() {\n    play_sound(\"bell\", #{ bus: \"sfx\" });\n    \
         play_sound_on(self_entity(), \"whistle\", 0.5);\n}\n",
    );
    for sound in [
        "audio/bell.ogg",
        "audio/whistle.wav",
        "audio/knock.ogg",
        "audio/thud.ogg",
    ] {
        write(&dir, sound, "ogg");
    }
    dir
}

#[test]
fn a_scene_pack_takes_the_sounds_a_script_and_a_trigger_name_bare() {
    let dir = belfry("bare");
    let said = ok(&flint(
        &dir,
        &["bundle", "levels/belfry.scene.toml", "--list", "--dry-run"],
    ));
    for sound in [
        "audio/bell.ogg",
        "audio/whistle.wav",
        "audio/knock.ogg",
        "audio/thud.ogg",
    ] {
        assert!(said.contains(sound), "{sound} not listed:\n{said}");
    }
    // A sound nobody names stays out, bare names or not
    for unreached in ["audio/creak.ogg", "audio/unused.ogg"] {
        assert!(!said.contains(unreached), "{unreached} listed:\n{said}");
    }
    assert!(
        !dir.join("levels/dist").exists(),
        "a dry run writes nothing"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_triggers_sound_that_isnt_there_is_a_check_error() {
    let dir = belfry("trigger-missing");
    // The meadow's effect is only a pack's fixture: `flint check` reads
    // every effect the scene's search sees, and that one is skeletal
    std::fs::remove_file(dir.join("particles/flame.particles.toml")).unwrap();
    ok(&flint(&dir, &["check", "levels/belfry.scene.toml"]));
    std::fs::remove_file(dir.join("audio/knock.ogg")).unwrap();
    std::fs::remove_file(dir.join("audio/bell.ogg")).unwrap();
    let o = flint(&dir, &["--json", "check", "levels/belfry.scene.toml"]);
    assert!(!o.status.success());
    let report: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let errors: Vec<&serde_json::Value> = report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["severity"] == "error")
        .collect();
    let knock = errors
        .iter()
        .find(|d| d["message"].as_str().unwrap().contains("knock"))
        .unwrap_or_else(|| panic!("no error for knock: {errors:?}"));
    assert_eq!(knock["component"], "audio_trigger");
    assert_eq!(knock["field"], "on_collision");
    let tried = knock["tried"].to_string();
    assert!(tried.contains("audio/knock.ogg"), "{tried}");
    // The script's bare `bell` too, as a `bell.ogg` would be
    assert!(
        errors
            .iter()
            .any(|d| d["message"].as_str().unwrap().contains("`bell`")),
        "{errors:?}"
    );
    assert_eq!(errors.len(), 2, "{errors:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
