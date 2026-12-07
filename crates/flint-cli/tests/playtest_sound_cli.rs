//! A playtest's sound (#2070), through the binary: the run mixes on the
//! game clock with no device, so `is_sound_playing` and `audio_position`
//! answer as they do in the game, the report counts what started, and a
//! test script reads `sounds_started` and `sounds_playing`. No GPU and no
//! sound card.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

fn schemas() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas")
        .to_string_lossy()
        .into_owned()
}

/// A mono 16-bit WAV of `secs` of a quiet tone at 44.1 kHz.
fn wav(secs: f64, hz: f64) -> Vec<u8> {
    let rate = 44_100u32;
    let n = (secs * rate as f64).round() as u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + n * 2).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(n * 2).to_le_bytes());
    for i in 0..n {
        let t = i as f64 / rate as f64;
        let s = (t * hz * std::f64::consts::TAU).sin() * 0.2 * i16::MAX as f64;
        out.extend_from_slice(&(s as i16).to_le_bytes());
    }
    out
}

/// A project: `scene` as its scene, `game` its director's script, the
/// sounds in `audio/`, `checks` the test script.
fn project(name: &str, scene: &str, game: &str, checks: &str, sounds: &[(&str, f64)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_sound_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["scripts", "audio", "playtests"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    std::fs::write(dir.join("game.scene.toml"), scene).unwrap();
    std::fs::write(dir.join("scripts/game.rhai"), game).unwrap();
    std::fs::write(dir.join("playtests/checks.rhai"), checks).unwrap();
    for (n, &(sound, secs)) in sounds.iter().enumerate() {
        let file = dir.join("audio").join(format!("{sound}.wav"));
        std::fs::write(file, wav(secs, 440.0 + 110.0 * n as f64)).unwrap();
    }
    dir
}

fn playtest(dir: &Path, extra: &[&str]) -> (Output, Value) {
    let schemas = schemas();
    let mut args = vec![
        "--json",
        "playtest",
        "game.scene.toml",
        "--test-script",
        "playtests/checks.rhai",
        "--schemas",
        &schemas,
    ];
    args.extend(extra);
    let out = Command::new(FLINT)
        .current_dir(dir)
        .args(&args)
        .output()
        .expect("run flint");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let d: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "one JSON document ({e}):\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out, d)
}

const DIRECTOR: &str = "[scene]\nname = \"Calls\"\n\n\
    [entities.director]\n[entities.director.script]\nsource = \"game.rhai\"\n";

/// The queue station's way (Soundings): each call starts when the last
/// one has stopped playing, and says when it started.
const QUEUE: &str = "let last = 0;\n\
    let calls = 0;\n\
    fn on_update() {\n\
    \x20   if calls < 3 && !is_sound_playing(last) {\n\
    \x20       last = play_sound(\"call\");\n\
    \x20       calls += 1;\n\
    \x20       test_log(\"call_\" + calls, total_time());\n\
    \x20   }\n\
    }\n";

/// The checks: what the mix says, as the frame began.
const QUEUE_CHECKS: &str = "let most = 0;\n\
    fn on_update() {\n\
    \x20   if sounds_playing() > most { most = sounds_playing(); }\n\
    \x20   test_log(\"most\", most);\n\
    \x20   test_assert(sounds_playing() <= 1, \"one call at a time\");\n\
    \x20   if total_time() > 1.8 {\n\
    \x20       test_assert(sounds_started(\"call\") == 3, \"three calls\");\n\
    \x20       test_assert(sounds_started(\"audio/call.wav\") == 3, \"by the name it is kept under\");\n\
    \x20       test_assert(sounds_started() == 3, \"and nothing else\");\n\
    \x20       test_assert(sounds_started(\"bell\") == 0, \"never played\");\n\
    \x20       test_pass();\n\
    \x20   }\n\
    }\n";

/// #2070's first done-when: three one-shots queued on `is_sound_playing`
/// start one after another, each at the game time the last one ends: half
/// a second apart exactly, on the frame the half second runs out (kira's
/// own word comes a frame later, past its resampler). Before, all three
/// started on consecutive frames.
#[test]
fn three_calls_queued_on_is_sound_playing_start_as_each_one_ends() {
    let dir = project("queue", DIRECTOR, QUEUE, QUEUE_CHECKS, &[("call", 0.5)]);
    let (out, d) = playtest(&dir, &["--timeout", "4"]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["ended"], "test_pass", "{d:#}");
    let start = |n: u32| d["log"][format!("call_{n}")].as_f64().unwrap();
    let (a, b, c) = (start(1), start(2), start(3));
    for (gap, between) in [(b - a, "1 and 2"), (c - b, "2 and 3")] {
        assert!(
            (gap - 0.5).abs() < 1e-9,
            "calls {between} {gap} s apart, not the call's half second: {:#}",
            d["log"]
        );
    }
    assert_eq!(d["log"]["most"], 1, "one at a time");
    let sound = &d["sound"];
    assert_eq!(sound["started"], 3, "{sound:#}");
    assert_eq!(sound["sounds"]["audio/call.wav"]["started"], 3, "{sound:#}");
    assert_eq!(sound["by_bus"]["sfx"], 3, "{sound:#}");
    // The account's peak is kira's own count of live voices (#2076), and
    // kira lets go of a voice a frame after its length: on the frame one
    // call hands over to the next it holds both. The script's count above
    // goes by length, as `is_sound_playing` does.
    assert_eq!(sound["peak_voices"], 2, "{sound:#}");
    assert_eq!(sound["playing"], 0, "{sound:#}");

    // Two runs, the same bytes: the mix is on game time
    let (_, again) = playtest(&dir, &["--timeout", "4"]);
    assert_eq!(again, d);
}

/// The carillon's way: eight bells a row, one every quarter second, on a
/// bus of their own; a loop on an `audio_source` hums under them, its
/// position on game time round its loop.
const CARILLON_SCENE: &str = "[scene]\nname = \"Carillon\"\n\n\
    [entities.director]\n[entities.director.script]\nsource = \"game.rhai\"\n\n\
    [entities.hum]\n[entities.hum.audio_source]\nfile = \"audio/hum.wav\"\n\
    spatial = false\nloop = true\nbus = \"music\"\n";

const CARILLON: &str = "let rung = 0;\n\
    let next = 0.25;\n\
    fn on_update() {\n\
    \x20   if rung < 8 && total_time() >= next {\n\
    \x20       play_sound(\"bell\", #{ volume: 0.5 });\n\
    \x20       rung += 1;\n\
    \x20       next += 0.25;\n\
    \x20   }\n\
    }\n";

const CARILLON_CHECKS: &str = "fn on_update() {\n\
    \x20   let t = total_time();\n\
    \x20   let at = audio_position(get_entity(\"hum\"));\n\
    \x20   if t > 0.1 {\n\
    \x20       test_assert(at >= 0.0, \"the hum plays\");\n\
    \x20       let lap = t - 0.4 * floor(t / 0.4);\n\
    \x20       let off = abs(at - lap);\n\
    \x20       test_assert(off < 0.02 || off > 0.38, \"the hum's position is game time round its loop\");\n\
    \x20   }\n\
    \x20   if t > 2.8 {\n\
    \x20       test_assert(sounds_started(\"bell\") == 8, \"the carillon rang eight bells a row\");\n\
    \x20       test_log(\"bells\", sounds_started(\"bell\"));\n\
    \x20       test_pass();\n\
    \x20   }\n\
    }\n";

/// The second done-when, in a scene of its own: the report counts what
/// each sound started, by sound and bus, and a test asserts the bells.
#[test]
fn the_report_counts_the_carillons_eight_bells_and_its_hum() {
    let dir = project(
        "carillon",
        CARILLON_SCENE,
        CARILLON,
        CARILLON_CHECKS,
        &[("bell", 0.6), ("hum", 0.4)],
    );
    let (out, d) = playtest(&dir, &["--timeout", "4"]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["ended"], "test_pass", "{d:#}");
    assert_eq!(d["log"]["bells"], 8);
    let sound = &d["sound"];
    assert_eq!(sound["sounds"]["audio/bell.wav"]["started"], 8, "{sound:#}");
    assert_eq!(sound["sounds"]["audio/hum.wav"]["started"], 1, "{sound:#}");
    assert_eq!(sound["by_bus"]["music"], 1, "{sound:#}");
    assert_eq!(sound["by_bus"]["sfx"], 8, "{sound:#}");
    // Each 0.6 s bell outlasts the 0.25 s between them: three ring at once,
    // over the hum
    assert_eq!(sound["peak_voices"], 4, "{sound:#}");

    // The text says it on a line of its own
    let schemas = schemas();
    let out = Command::new(FLINT)
        .current_dir(&dir)
        .args([
            "playtest",
            "game.scene.toml",
            "--test-script",
            "playtests/checks.rhai",
            "--timeout",
            "4",
            "--schemas",
            &schemas,
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("[sound] 9 sounds started, 4 at once at most")
            && text.contains("[sound] by bus: music 1, sfx 8"),
        "{text}"
    );
}

/// A sound that is nowhere is in the report, and fails the run under
/// `--strict`.
#[test]
fn a_sound_named_that_is_nowhere_is_reported_and_strict_fails_it() {
    let game = "let tried = false;\n\
        fn on_update() {\n\
        \x20   if !tried { play_sound(\"no_such_bell\"); tried = true; }\n\
        }\n";
    let checks = "fn on_update() { if total_time() > 0.2 { test_pass(); } }\n";
    let dir = project("missing", DIRECTOR, game, checks, &[]);
    let (out, d) = playtest(&dir, &["--timeout", "2"]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["sound"]["unknown_sounds"]["no_such_bell"], 1, "{d:#}");
    assert_eq!(d["sound"]["started"], 0);

    let (out, d) = playtest(&dir, &["--timeout", "2", "--strict"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    let failures = d["failures"].as_array().unwrap();
    assert!(
        failures.iter().any(
            |f| f["kind"] == "sound" && f["message"].as_str().unwrap().contains("no_such_bell")
        ),
        "{d:#}"
    );
}

/// #2099's measurement, Soundings' hand bell: a child of its exhibit's root,
/// the root 12.5 m out on Z and turned to face the middle, the bell at local
/// (2.55, 1.16, 0.85) with a 2.6 m reach, a sound on `on_interact` and a
/// script's own. Drawn at (-2.55, 1.16, 11.65); the player stands 1.6 m from
/// it and presses `interact` twice. Before, its reach was measured from
/// (2.55, 1.16, 0.85), 10.5 m off: no call, no bell.
#[test]
fn a_child_bell_is_rung_from_where_it_is_drawn() {
    let scene = "[scene]\nname = \"Hand bell\"\n\n\
        [entities.director]\n[entities.director.transform]\nposition = [-2.55, 1.16, 10.05]\n\
        [entities.director.script]\nsource = \"game.rhai\"\n\n\
        [entities.exhibit]\n[entities.exhibit.transform]\nposition = [0.0, 0.0, 12.5]\n\
        rotation = [0.0, 180.0, 0.0]\n\n\
        [entities.handbell]\nparent = \"exhibit\"\n\
        [entities.handbell.transform]\nposition = [2.55, 1.16, 0.85]\n\
        [entities.handbell.interactable]\nrange = 2.6\nprompt_text = \"Ring\"\n\
        [entities.handbell.audio_trigger]\non_interact = \"bell\"\n\
        [entities.handbell.script]\nsource = \"bell.rhai\"\n";
    // The player is the director, who stands 1.6 m from the bell as drawn
    let game = "fn on_init() { set_player(self_entity()); }\n\
        fn on_update() {\n\
        \x20   let near = find_nearest_interactable();\n\
        \x20   test_log(\"near\", if near == () { -1.0 } else { near.distance });\n\
        }\n";
    let checks = "fn on_update() {\n\
        \x20   if total_time() > 1.5 {\n\
        \x20       test_log(\"bells\", sounds_started(\"bell\"));\n\
        \x20       test_pass();\n\
        \x20   }\n\
        }\n";
    let dir = project("handbell", scene, game, checks, &[("bell", 0.3)]);
    std::fs::write(
        dir.join("scripts/bell.rhai"),
        "let rung = 0;\nfn on_interact() { rung += 1; test_log(\"rung\", rung); }\n",
    )
    .unwrap();
    std::fs::write(dir.join("game.input.txt"), "0.3 tap KeyE\n0.8 tap KeyE\n").unwrap();
    let (out, d) = playtest(
        &dir,
        &["--timeout", "4", "--input-script", "game.input.txt"],
    );
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["ended"], "test_pass", "{d:#}");
    assert_eq!(d["log"]["rung"], 2, "on_interact twice: {:#}", d["log"]);
    assert_eq!(d["log"]["bells"], 2, "two bells: {:#}", d["log"]);
    let near = d["log"]["near"].as_f64().unwrap();
    assert!((near - 1.6).abs() < 1e-3, "the bell 1.6 m away, not {near}");
}
