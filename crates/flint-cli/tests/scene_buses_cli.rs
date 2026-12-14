//! #2078's check half, with the real binary on a small project: a scene's
//! `[audio.buses]` are known where that scene names a bus, and only there.
//!
//! - An `audio_source.bus` and a script's literal (an argument called `bus`,
//!   or `bus` in a sound's options) naming a bus the scene declares pass.
//! - The same names in a scene without the table are `unknown-bus`.
//! - A script two scenes run passes with a bus either has.
//! - A table the mixer can't make is `bad-buses`, with its key.

use std::path::{Path, PathBuf};
use std::process::Command;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

const BELLS: &str = "[audio.buses.world]\n\n[audio.buses.bells]\nparent = \"world\"\n\n";

fn scene(name: &str, tables: &str, script: &str) -> String {
    format!(
        "[scene]\nname = \"{name}\"\n\n{tables}[entities.tower.audio_source]\nfile = \"a.ogg\"\n\
         bus = \"bells\"\n\n[entities.desk.script]\nsource = \"{script}\"\n"
    )
}

const DESK: &str = "fn on_init() {\n    set_bus_volume(\"bells\", 0.5);\n    \
     play_sound(\"a\", #{ volume: 0.5, bus: \"wrold\" });\n    \
     let chosen = \"nowhere\";\n    set_bus_volume(chosen, 1.0);\n}\n";

fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("scene_buses_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    let manifest = "[project]\nid = \"harbour\"\n\n[audio.buses.voice]\n";
    for (path, text) in [("flint.toml", manifest), ("audio/a.ogg", "")]
        .iter()
        .chain(files)
    {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    dir
}

/// The check's bus lines: `file:line code message`, sorted.
fn bus_lines(dir: &Path, target: &str) -> Vec<String> {
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let o = Command::new(FLINT)
        .current_dir(dir)
        .args(["check", target, "--json", "--schemas"])
        .arg(schemas)
        .output()
        .expect("run flint");
    let out = String::from_utf8_lossy(&o.stdout);
    let doc: serde_json::Value = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("{e}: {out}\n{}", String::from_utf8_lossy(&o.stderr)));
    let all = doc["diagnostics"].as_array().unwrap();
    let mut lines: Vec<String> = all
        .iter()
        .filter(|d| {
            let code = d["code"].as_str().unwrap();
            code == "unknown-bus" || code == "bad-buses" || code == "left-out-package"
        })
        .map(|d| {
            let line = d["line"]
                .as_u64()
                .map_or(String::new(), |l| format!(":{l}"));
            let text = |key: &str| d[key].as_str().unwrap_or_default().to_string();
            format!(
                "{}{line} {} {} {}",
                text("file"),
                text("severity"),
                text("code"),
                text("message")
            )
        })
        .collect();
    lines.sort();
    lines
}

#[test]
fn a_bus_is_known_in_the_scene_that_declares_it() {
    let dir = project(
        "known",
        &[
            ("scenes/a.scene.toml", &scene("A", BELLS, "desk.rhai")),
            ("scenes/b.scene.toml", &scene("B", "", "plain.rhai")),
            ("scripts/desk.rhai", DESK),
            ("scripts/plain.rhai", "fn on_init() { log(\"b\"); }\n"),
        ],
    );
    // A's source and its script's "bells" pass; the typo is told
    let a = bus_lines(&dir, "scenes/a.scene.toml");
    assert_eq!(
        a,
        [
            "scripts/desk.rhai:3 warning unknown-bus `play_sound` names the bus `wrold`, which no \
          scene that runs this has (the buses are bells, music, sfx, voice, world)"
        ]
    );
    // B has only the project's
    let b = bus_lines(&dir, "scenes/b.scene.toml");
    assert_eq!(
        b,
        [
            "scenes/b.scene.toml warning unknown-bus no bus `bells` (the buses are sfx, music, \
          voice), so it plays on sfx"
        ]
    );
    // The project: each held to its own scene, not to the other's
    assert_eq!(bus_lines(&dir, "."), [b, a].concat());
}

#[test]
fn a_script_two_scenes_run_may_name_either_ones_bus() {
    let desk = "fn on_init() { set_bus_volume(\"bells\", 0.5); }\n";
    let dir = project(
        "shared",
        &[
            ("scenes/a.scene.toml", &scene("A", BELLS, "desk.rhai")),
            (
                "scenes/b.scene.toml",
                &scene("B", "", "desk.rhai").replace("bus = \"bells\"", "bus = \"voice\""),
            ),
            ("scripts/desk.rhai", desk),
        ],
    );
    assert_eq!(bus_lines(&dir, "."), Vec::<String>::new());
    let b = bus_lines(&dir, "scenes/b.scene.toml");
    assert_eq!(b.len(), 1, "{b:?}");
    assert!(b[0].starts_with("scripts/desk.rhai:1 warning unknown-bus `set_bus_volume`"));
}

#[test]
fn a_table_the_mixer_cant_make_is_told_with_its_key() {
    let table = "[audio.buses.bells]\nparent = \"wrold\"\n\n";
    let dir = project(
        "bad",
        &[
            ("scenes/a.scene.toml", &scene("A", table, "plain.rhai")),
            ("scripts/plain.rhai", "fn on_init() { log(\"a\"); }\n"),
        ],
    );
    let a = bus_lines(&dir, "scenes/a.scene.toml");
    assert_eq!(a.len(), 1, "{a:?}");
    assert!(
        a[0].starts_with("scenes/a.scene.toml:5 error bad-buses") && a[0].contains("wrold"),
        "{a:?}"
    );
}

/// #2102: a `send` is held to the buses as a `bus` is, on a source and on a
/// trigger, and so is a trigger's `bus`. A send that names one passes.
#[test]
fn a_send_or_a_triggers_bus_that_is_no_bus_is_told() {
    let entities = "[entities.horn.audio_source]\nfile = \"a.ogg\"\nsend = \"shroe\"\n\n\
         [entities.plate.audio_trigger]\non_collision = \"a\"\nbus = \"glas\"\nsend = \"shore\"\n\n\
         [entities.bell.audio_trigger]\non_interact = \"a\"\nsend = \"shore\"\n";
    let text = format!("[scene]\nname = \"S\"\n\n[audio.buses.shore]\n\n{entities}");
    let dir = project("sends", &[("scenes/s.scene.toml", &text)]);
    let s = bus_lines(&dir, "scenes/s.scene.toml");
    assert_eq!(
        s,
        [
            "scenes/s.scene.toml warning unknown-bus no bus `glas` (the buses are sfx, music, \
          voice, shore), so it plays on sfx",
            "scenes/s.scene.toml warning unknown-bus no bus `shroe` (the buses are sfx, music, \
          voice, shore), so it plays unsent"
        ]
    );
}

/// #2157: `master` is the main track, which no table declares. The four
/// functions that take it (the game's and the player's volume, set and
/// read back) pass with it; any other bus function is told, with a hint
/// that names those four rather than asking for an `[audio.buses.master]`
/// that would be refused.
#[test]
fn master_passes_where_the_main_track_is_taken_and_is_told_elsewhere() {
    let desk = "fn on_init() {\n    set_bus_volume(\"master\", 0.5);\n    \
         set_bus_volume(\"master\", 0.0, 2.0);\n    let v = bus_volume(\"master\");\n    \
         set_user_bus_volume(\"master\", 0.8);\n    let u = user_bus_volume(\"master\");\n    \
         set_bus_lowpass(\"master\", 500.0);\n}\n";
    let dir = project(
        "master",
        &[
            ("scenes/a.scene.toml", &scene("A", "", "desk.rhai")),
            ("scripts/desk.rhai", desk),
        ],
    );
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let o = Command::new(FLINT)
        .current_dir(&dir)
        .args(["check", "scenes/a.scene.toml", "--json", "--schemas"])
        .arg(schemas)
        .output()
        .expect("run flint");
    let doc: serde_json::Value = serde_json::from_slice(&o.stdout).expect("one JSON document");
    let told: Vec<&serde_json::Value> = doc["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == "unknown-bus" && d["file"] == "scripts/desk.rhai")
        .collect();
    assert_eq!(told.len(), 1, "{told:#?}");
    let d = told[0];
    assert_eq!(d["line"], 7, "{d:#}");
    let message = d["message"].as_str().unwrap();
    assert!(
        message.starts_with("`set_bus_lowpass` names the bus `master`"),
        "{message}"
    );
    assert_eq!(
        d["hint"],
        "`master` is the main track, which only set_bus_volume, bus_volume, \
         set_user_bus_volume, user_bus_volume take",
        "{d:#}"
    );
}
