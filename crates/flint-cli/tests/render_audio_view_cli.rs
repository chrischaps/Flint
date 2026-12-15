//! The audio view (#2076), end to end: `flint render --debug-mode audio`
//! draws each placed source's two spheres in its bus's colour over the
//! picture, with no script drawing them; and a playtest, which has no mixer,
//! still reports the plays asked of it and the names that are no sound or
//! bus. The renders skip themselves on a machine without a GPU.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

/// A dark floor, a beacon on a bus of the game's in front of the camera,
/// silent as authored, and a source too far to hear.
const STAGE: &str = r#"
[scene]
name = "Audio view"

[environment]
ambient_sky = [0.03, 0.03, 0.03]
ambient_ground = [0.02, 0.02, 0.02]
default_lights = false
shadows = false

[camera]
position = [0, 3, 12]
target = [0, 1, 0]

[entities.floor.transform]
position = [0, -0.25, 0]
[entities.floor.bounds]
min = [-3, -0.25, -2]
max = [3, 0.25, 2]
[entities.floor.material]
color = [0.05, 0.05, 0.05, 1.0]

[entities.beacon.transform]
position = [0, 1, 0]
[entities.beacon.audio_source]
file = "hum.wav"
volume = 0.0
min_distance = 1.0
max_distance = 14.0
bus = "world"

[entities.far.transform]
position = [80, 0, 0]
[entities.far.audio_source]
file = "hum.wav"

[entities.bed.audio_source]
file = "bed.wav"
spatial = false
"#;

/// `world` is numbered after `sfx` and `music`: the view's third colour.
const MANIFEST: &str = "[project]\n\n[audio.buses.world]\nvolume = 0.6\n";

const PLAY: &str =
    "[scene]\nname = \"Play\"\n[entities.director.script]\nsource = \"director.rhai\"\n";

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

fn schemas() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas")
}

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_audio_view_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    for folder in ["scripts", "audio"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    std::fs::write(dir.join("flint.toml"), MANIFEST).unwrap();
    std::fs::write(dir.join("view.scene.toml"), STAGE).unwrap();
    dir
}

fn render(dir: &Path, name: &str, extra: &[&str]) -> (Output, PathBuf) {
    let out = dir.join(format!("{name}.png"));
    let run = Command::new(FLINT)
        .arg("render")
        .arg(dir.join("view.scene.toml"))
        .arg("--schemas")
        .arg(schemas())
        .args(["--width", &WIDTH.to_string()])
        .args(["--height", &HEIGHT.to_string()])
        .arg("--no-grid")
        .args(extra)
        .arg("-o")
        .arg(&out)
        .output()
        .expect("run flint");
    (run, out)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn no_gpu(o: &Output) -> bool {
    let missing = !o.status.success() && text(&o.stderr).contains("headless render context");
    if missing {
        eprintln!("no GPU adapter: skipped");
    }
    missing
}

fn ok(o: &Output) {
    assert!(o.status.success(), "flint failed: {}", text(&o.stderr));
}

/// Whether `[r, g, b]` is near `want` (each channel within 40 levels).
fn near(p: [u8; 3], want: [u8; 3]) -> bool {
    p.iter()
        .zip(want)
        .all(|(a, b)| (*a as i32 - b as i32).abs() < 40)
}

#[test]
fn each_source_is_drawn_in_its_buss_colour_over_the_picture() {
    let dir = dir("colours");
    let (run, plain) = render(&dir, "plain", &[]);
    if no_gpu(&run) {
        return;
    }
    ok(&run);
    let (run, viewed) = render(&dir, "viewed", &["--debug-mode", "audio"]);
    ok(&run);
    let said = text(&run.stdout);
    assert!(
        said.contains("audio view: 2 placed sounds, 1 within earshot"),
        "{said}"
    );

    let plain = image::open(&plain).unwrap().to_rgb8();
    let viewed = image::open(&viewed).unwrap().to_rgb8();
    let (mut changed, mut orange, mut sky) = (0u32, 0u32, 0u32);
    for (a, b) in plain.pixels().zip(viewed.pixels()) {
        if a == b {
            continue;
        }
        changed += 1;
        // The view's colours (display sRGB): `world`, then `sfx`
        orange += u32::from(near(b.0, [230, 159, 0]));
        sky += u32::from(near(b.0, [86, 180, 233]));
    }
    let frame = WIDTH * HEIGHT;
    assert!(
        changed > 0 && changed < frame / 4,
        "lines, not a new picture: {changed}"
    );
    assert!(orange > 60, "the beacon's spheres in orange: {orange}");
    assert!(sky < orange / 4, "the far one is out of the frame: {sky}");
}

#[test]
fn debug_mode_names_the_audio_view_with_its_package() {
    let dir = dir("unknown");
    let (run, _) = render(&dir, "unknown", &["--debug-mode", "sparkles"]);
    assert!(!run.status.success());
    let err = text(&run.stderr);
    assert!(err.contains("audio (the audio package"), "{err}");
}

/// A script's plays in a playtest, which mixes stepped with no device: each
/// is in the report, the one whose name is a typo and the one on a bus that
/// isn't there by name. A
/// run that asks for nothing has no `sound` in its report.
#[test]
fn a_playtest_reports_the_plays_it_was_asked_for() {
    let dir = dir("playtest");
    std::fs::write(dir.join("audio/bell.wav"), wav()).unwrap();
    std::fs::write(dir.join("play.scene.toml"), PLAY).unwrap();
    let report = |script: &str| -> serde_json::Value {
        std::fs::write(dir.join("scripts/director.rhai"), script).unwrap();
        let run = Command::new(FLINT)
            .args(["--json", "playtest"])
            .arg(dir.join("play.scene.toml"))
            .arg("--schemas")
            .arg(schemas())
            .args(["--exit-after", "0.5"])
            .output()
            .expect("run flint");
        ok(&run);
        serde_json::from_str(&text(&run.stdout)).unwrap()
    };
    let asked = report(
        r#"fn on_init() {
            play_sound("bell");
            play_sound_at("bell", 0.0, 0.0, 0.0, #{ bus: "wrld" });
            play_sound("bel");
        }"#,
    );
    // A playtest steps, so it mixes on the game clock with no device
    // (#2067): both bells are started, none goes unheard (#2218)
    let sound = &asked["sound"];
    assert_eq!(sound["started"], 2, "{sound:#}");
    assert_eq!(sound["unheard"], 0, "{sound:#}");
    assert_eq!(sound["sounds"]["audio/bell.wav"]["started"], 2, "{sound:#}");
    assert_eq!(sound["by_bus"]["sfx"], 2, "{sound:#}");
    assert_eq!(sound["unknown_sounds"]["bel"], 1, "{sound:#}");
    assert_eq!(sound["unknown_buses"]["wrld"], 1, "{sound:#}");
    let silent = report("fn on_update() {}");
    assert!(silent.get("sound").is_none(), "{silent:#}");
}

/// A tenth of a second of 16-bit mono silence.
fn wav() -> Vec<u8> {
    let data = vec![0u8; 8820];
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + data.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1, 0, 1, 0]);
    wav.extend(44_100u32.to_le_bytes());
    wav.extend(88_200u32.to_le_bytes());
    wav.extend([2, 0, 16, 0]);
    wav.extend(b"data");
    wav.extend((data.len() as u32).to_le_bytes());
    wav.extend(data);
    wav
}
