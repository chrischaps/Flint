//! #2080, end to end through `flint playtest`: a playtest has no mixer, so
//! the audio package keeps account of the sounds scripts start as a mixer
//! would (a loop until it is stopped, a one-shot for its sound's length,
//! on the game clock), and a test script reads it with `playing_sounds`.
//! The scene is Soundings' fault in miniature: leaving a station stops the
//! loops in the director's list and drops the one it kept in a variable.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

/// A mono 16-bit WAV of a quiet tone, `seconds` long at 8 kHz.
fn wav(seconds: f32) -> Vec<u8> {
    let rate = 8_000u32;
    let samples: Vec<i16> = (0..(rate as f32 * seconds) as usize)
        .map(|i| ((i as f32 * 0.2).sin() * 3_000.0) as i16)
        .collect();
    let data = (samples.len() * 2) as u32;
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

/// The director: at the start a station's two loops, the wind's handle in
/// a variable of its own, a half-second bell; at 0.5 s it leaves, stopping
/// the station as `leave` says.
fn director(leave: &str) -> String {
    format!(
        r#"
let station = [];
let wind = 0;
let left = false;
fn on_update() {{
    if station.len() == 0 && !left {{
        station.push(play_sound("rain", #{{ looping: true, group: "dock" }}));
        wind = play_sound("wind", #{{ looping: true, group: "dock" }});
        play_sound("bell");
    }}
    if total_time() >= 0.5 && !left {{
        left = true;
        {leave}
    }}
}}
"#
    )
}

/// What Soundings did: the list stopped, the variable dropped.
const LEAVE_LOSING_THE_WIND: &str = "for h in station { stop_sound(h); }\n\
     \x20       station = [];\n\
     \x20       wind = ();";

/// The fix: the station's group, whatever holds the handles.
const LEAVE_BY_GROUP: &str = "stop_sound_group(\"dock\", 0.5);\n\
     \x20       station = [];\n\
     \x20       wind = ();";

/// The test: what plays early and once the bell has rung out, then, at 1 s,
/// that no loop is left playing.
const NO_LOOP_LEFT: &str = r#"
let early = false;
let rung = false;
fn on_update() {
    let t = total_time();
    if t >= 0.1 && !early {
        early = true;
        test_log("early", playing_sounds().map(|s| s.name));
        test_log("bell_playing", is_sound_playing(playing_sounds(#{ name: "bell" })[0].handle));
    }
    if t >= 0.75 && !rung {
        rung = true;
        test_log("rung_out", playing_sounds(#{ name: "bell" }).len());
    }
    if t >= 1.0 {
        let left = playing_sounds(#{ looping: true });
        test_log("left_playing", left.map(|s| `${s.name} (${s.group}, ${s.seconds} s)`));
        test_assert(left.is_empty(), `loops left playing after the station: ${left.map(|s| s.name)}`);
        test_pass();
    }
}
"#;

fn project(name: &str, leave: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_sounds")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["scripts", "audio", "playtests"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    std::fs::write(
        dir.join("game.scene.toml"),
        "[scene]\nname = \"Station\"\n\n\
         [entities.director]\n[entities.director.script]\nsource = \"director.rhai\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("scripts/director.rhai"), director(leave)).unwrap();
    std::fs::write(dir.join("playtests/no_loop_left.rhai"), NO_LOOP_LEFT).unwrap();
    for (sound, seconds) in [("rain", 2.0), ("wind", 2.0), ("bell", 0.5)] {
        std::fs::write(dir.join(format!("audio/{sound}.wav")), wav(seconds)).unwrap();
    }
    dir
}

fn playtest(dir: &Path) -> (Output, Value) {
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas")
        .to_string_lossy()
        .into_owned();
    let out = Command::new(FLINT)
        .current_dir(dir)
        .args([
            "--json",
            "playtest",
            "game.scene.toml",
            "--test-script",
            "playtests/no_loop_left.rhai",
            "--timeout",
            "3",
            "--schemas",
            &schemas,
        ])
        .output()
        .expect("run flint");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let d = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "one JSON document ({e}):\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out, d)
}

/// The issue's first box: a playtest fails when a script leaves a loop
/// playing that a test says should have stopped, and names it; stopped by
/// its group, the same test passes.
#[test]
fn a_playtest_fails_on_a_loop_left_playing_and_passes_once_its_group_is_stopped() {
    let (out, d) = playtest(&project("lost-wind", LEAVE_LOSING_THE_WIND));
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(
        d["log"]["early"],
        serde_json::json!(["rain", "wind", "bell"]),
        "{d:#}"
    );
    assert_eq!(
        d["log"]["bell_playing"], true,
        "is_sound_playing reads the account too"
    );
    assert_eq!(
        d["log"]["rung_out"], 0,
        "the half-second bell has rung out by 0.75 s"
    );
    let left = d["log"]["left_playing"].as_array().expect("logged");
    assert_eq!(left.len(), 1, "{d:#}");
    let wind = left[0].as_str().unwrap();
    assert!(
        wind.starts_with("wind (dock, 1.0"),
        "named with its group and age: {wind}"
    );
    let failures = d["failures"].as_array().unwrap();
    assert!(
        failures
            .iter()
            .any(|f| f["kind"] == "assertion"
                && f["message"].as_str().unwrap_or("").contains("wind")),
        "{d:#}"
    );

    let (out, d) = playtest(&project("by-group", LEAVE_BY_GROUP));
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["ended"], "test_pass", "{d:#}");
    assert_eq!(d["log"]["left_playing"], serde_json::json!([]));
}
