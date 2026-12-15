//! End-to-end tests for `flint render --scripts` and `--expression-timeline`
//! (#8): a scene's Rhai scripts run headless on the fixed frame step, hearing a
//! timeline, and the capture shows what they did. Run the real binary on a lit
//! floor whose light a script tints by `expression().state`. Those that need a GPU
//! skip themselves on a machine without one.

use image::codecs::gif::GifDecoder;
use image::AnimationDecoder;
use std::path::{Path, PathBuf};
use std::process::Output;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

const SCENE: &str = r#"
[scene]
name = "Tinted Floor"

[camera]
position = [0.0, 3.0, 4.0]
target = [0.0, 0.0, 0.0]
fov = 50.0

[entities.key.transform]
position = [0.0, 2.0, 0.0]
[entities.key.light]
type = "point"
color = [1.0, 1.0, 1.0]
intensity = 30.0
range = 10.0

[entities.floor]
archetype = "floor"
[entities.floor.bounds]
min = [-5.0, -0.1, -5.0]
max = [5.0, 0.0, 5.0]
[entities.floor.material]
color = [0.8, 0.8, 0.8, 1.0]
roughness = 0.9

[entities.director.script]
source = "tint.rhai"
"#;

/// Each state its own colour of light, and a flicker from `random()` so the
/// seeded sequence is in the pixels too.
const TINT: &str = r#"
fn on_update() {
    let key = get_entity("key");
    let e = expression();
    let c = if e.len() == 0 { [1.0, 1.0, 1.0] }
        else if e.state == "listening" { [0.1, 0.2, 1.0] }
        else if e.state == "thinking" { [1.0, 0.1, 0.1] }
        else if e.state == "speaking" { [0.1, 1.0, 0.1] }
        else { [1.0, 1.0, 1.0] };
    set_field(key, "light", "color", c);
    set_field(key, "light", "intensity", 28.0 + 4.0 * random());
}
"#;

const TIMELINE: &str = r#"{"events": [
  {"state": "listening", "t": 0.0},
  {"state": "thinking", "t": 1.0},
  {"state": "speaking", "t": 2.0}
]}"#;

/// A project holding the scene, its script and a timeline, in a directory of its own.
fn project(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_scripts_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(dir.join("floor.scene.toml"), SCENE).unwrap();
    std::fs::write(dir.join("scripts/tint.rhai"), TINT).unwrap();
    std::fs::write(dir.join("one-turn.timeline.json"), TIMELINE).unwrap();
    dir
}

/// The engine's set. The scenes here are written in the examples'
/// room-builder archetypes (`floor`), so each render also names
/// `schemas/examples`: a `--schemas` flag is the whole list (#681).
fn schemas() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas")
}

fn render(dir: &Path, out: &str, args: &[&str]) -> Output {
    render_command(dir, out, args).output().expect("run flint")
}

fn render_command(dir: &Path, out: &str, args: &[&str]) -> std::process::Command {
    let mut command = std::process::Command::new(FLINT);
    command
        .arg("render")
        .arg(dir.join("floor.scene.toml"))
        .arg("--schemas")
        .arg(schemas())
        .arg("--schemas")
        .arg(schemas().join("examples"))
        .arg("--width")
        .arg("64")
        .arg("--height")
        .arg("48")
        .arg("-o")
        .arg(dir.join(out))
        .args(args);
    command
}

fn timeline(dir: &Path) -> String {
    dir.join("one-turn.timeline.json")
        .to_string_lossy()
        .into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Whether this run had no GPU to draw with, which isn't this test's business.
fn no_gpu(o: &Output) -> bool {
    let missing = !o.status.success() && stderr(o).contains("headless render context");
    if missing {
        eprintln!("no GPU adapter: skipped");
    }
    missing
}

fn ok(o: &Output) {
    assert!(o.status.success(), "flint failed: {}", stderr(o));
}

fn gif_frames(path: &Path) -> Vec<image::RgbaImage> {
    let file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
    GifDecoder::new(file)
        .unwrap()
        .into_frames()
        .collect_frames()
        .unwrap()
        .into_iter()
        .map(|frame| frame.into_buffer())
        .collect()
}

/// The image's summed red, green and blue.
fn sums(image: &image::RgbaImage) -> [u64; 3] {
    let mut sum = [0u64; 3];
    for pixel in image.pixels() {
        for (s, c) in sum.iter_mut().zip(pixel.0) {
            *s += u64::from(c);
        }
    }
    sum
}

/// Which of red, green and blue the image has most of.
fn strongest(image: &image::RgbaImage) -> usize {
    let sum = sums(image);
    (0..3).max_by_key(|&i| sum[i]).unwrap()
}

const RED: usize = 0;
const GREEN: usize = 1;
const BLUE: usize = 2;

#[test]
fn each_state_tints_the_light_at_its_time() {
    let dir = project("tints");
    let tl = timeline(&dir);
    // Frames at 0, 0.5, 1, ... 2.5 seconds.
    let o = render(
        &dir,
        "turn.gif",
        &["--expression-timeline", &tl, "--time", "0..3", "--fps", "2"],
    );
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let frames = gif_frames(&dir.join("turn.gif"));
    assert_eq!(frames.len(), 6);
    let colours: Vec<usize> = frames.iter().map(strongest).collect();
    // Listening from the first frame, held until thinking at 1 s, then speaking at 2.
    assert_eq!(colours, [BLUE, BLUE, RED, RED, GREEN, GREEN]);
}

#[test]
fn the_same_timeline_gives_the_same_bytes() {
    let dir = project("same_bytes");
    let tl = timeline(&dir);
    let args = [
        "--expression-timeline",
        &tl,
        "--time",
        "0..2.5",
        "--fps",
        "4",
    ];
    let first = render(&dir, "a.gif", &args);
    if no_gpu(&first) {
        return;
    }
    ok(&first);
    ok(&render(&dir, "b.gif", &args));
    let read = |name: &str| std::fs::read(dir.join(name)).unwrap();
    // Not assert_eq!, which would print both files.
    assert!(
        read("a.gif") == read("b.gif"),
        "two runs drew different pixels"
    );

    // And the scripts are what made the picture: without them the light is white.
    ok(&render(
        &dir,
        "plain.gif",
        &["--time", "0..2.5", "--fps", "4"],
    ));
    assert!(read("a.gif") != read("plain.gif"));
    let plain = gif_frames(&dir.join("plain.gif"));
    let [r, g, b] = sums(&plain[0]);
    assert!(r.abs_diff(b) * 20 < r, "white light, so grey: {r} {g} {b}");
}

#[test]
fn a_still_at_a_time_hears_everything_due_by_then() {
    let dir = project("still");
    let tl = timeline(&dir);
    let o = render(
        &dir,
        "t.png",
        &["--expression-timeline", &tl, "--time", "1.5"],
    );
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let image = image::open(dir.join("t.png")).unwrap().into_rgba8();
    assert_eq!(strongest(&image), RED);
}

#[test]
fn a_list_of_moments_is_one_run_with_a_still_each() {
    let dir = project("list");
    let tl = timeline(&dir);
    let o = render(
        &dir,
        "at.png",
        &["--expression-timeline", &tl, "--time", "0.5,1.5,2.5"],
    );
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let read = |name: &str| std::fs::read(dir.join(name)).unwrap();
    for (i, (moment, colour)) in [("0.5", BLUE), ("1.5", RED), ("2.5", GREEN)]
        .into_iter()
        .enumerate()
    {
        let still = format!("at_{i:04}.png");
        let image = image::open(dir.join(&still)).unwrap().into_rgba8();
        assert_eq!(strongest(&image), colour, "{still} at {moment} s");
        // The same bytes as the moment rendered alone, seeded flicker and all.
        let alone = format!("alone_{i}.png");
        ok(&render(
            &dir,
            &alone,
            &["--expression-timeline", &tl, "--time", moment],
        ));
        assert!(
            read(&still) == read(&alone),
            "{still} differs from --time {moment} alone"
        );
    }
    assert!(
        !dir.join("at.png").exists(),
        "a list writes only its numbered stills"
    );
}

#[test]
fn without_scripts_a_scene_with_one_says_so() {
    let dir = project("warns");
    let o = render(&dir, "t.png", &["--time", "0.5"]);
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    assert!(stderr(&o).contains("--scripts"), "{}", stderr(&o));
}

/// A still has no clock, so its scripts never run: it says so too (#371),
/// naming the flag that would run them.
#[test]
fn a_still_of_a_scene_with_scripts_says_so() {
    let dir = project("still-warns");
    let o = render(&dir, "s.png", &[]);
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let err = stderr(&o);
    assert!(
        err.contains("director") && err.contains("--script-time"),
        "{err}"
    );
}

/// `--script-time T` is `--scripts --time T` (#371): the same bytes, and a
/// run whose scripts ran doesn't also warn that they didn't.
#[test]
fn script_time_is_scripts_at_that_time() {
    let dir = project("script-time");
    let tl = timeline(&dir);
    let short = render(
        &dir,
        "short.png",
        &["--script-time", "1.5", "--expression-timeline", &tl],
    );
    if no_gpu(&short) {
        return;
    }
    ok(&short);
    let long = render(
        &dir,
        "long.png",
        &["--scripts", "--time", "1.5", "--expression-timeline", &tl],
    );
    ok(&long);
    let a = std::fs::read(dir.join("short.png")).unwrap();
    let b = std::fs::read(dir.join("long.png")).unwrap();
    assert!(a == b, "--script-time 1.5 and --scripts --time 1.5 differ");
    let err = stderr(&short);
    assert!(!err.contains("don't run"), "{err}");
    assert!(!err.contains("living props"), "{err}");
    // A span, --fps and --frame-step come with it, as with --time
    let span = ["0..1", "--fps", "4", "--frame-step", "0.05"];
    ok(&render(
        &dir,
        "short.gif",
        &[&["--script-time"][..], &span].concat(),
    ));
    ok(&render(
        &dir,
        "long.gif",
        &[&["--scripts", "--time"][..], &span].concat(),
    ));
    assert_eq!(gif_frames(&dir.join("short.gif")).len(), 4);
    let a = std::fs::read(dir.join("short.gif")).unwrap();
    let b = std::fs::read(dir.join("long.gif")).unwrap();
    assert!(a == b, "the spans differ");
}

#[test]
fn script_time_and_time_are_one_clock() {
    let dir = project("both");
    let o = render(&dir, "x.png", &["--script-time", "1", "--time", "2"]);
    assert!(!o.status.success());
    assert!(stderr(&o).contains("--time"), "{}", stderr(&o));
}

const SAPLING: &str = r#"
generator = "tree_v1"
[meta]
name = "sapling"
version = "1.0.0"
[seed]
mode = "fixed"
value = 1
[params]
branch_method = "lsystem"
lsystem_iterations = 2
leaf_density = 0.0
[living]
lineage_seed = 7
pose_ring = 4
"#;

const GROVE: &str = r#"
[scene]
name = "A Sapling"

[wooze]
step = 0.5
glide = 0.7

[camera]
position = [0.0, 4.5, 11.0]
target = [0.0, 4.0, 0.0]
fov = 50.0

[entities.sun.light]
type = "directional"
direction = [0.6, 0.5, 0.4]
color = [1.0, 0.9, 0.8]
intensity = 2.5

[entities.tree.transform]
position = [0.0, 0.0, 0.0]
[entities.tree.model]
asset = "sapling"
[entities.tree.living_prop]
lineage_seed = 3

[entities.director.script]
source = "director.rhai"
"#;

/// A living prop and a director script, as the Embodiment's behaviors drive one.
fn grove(name: &str, director: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_scripts_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::create_dir_all(dir.join("specs")).unwrap();
    std::fs::write(dir.join("specs/sapling.procgen.toml"), SAPLING).unwrap();
    std::fs::write(dir.join("grove.scene.toml"), GROVE).unwrap();
    std::fs::write(dir.join("scripts/director.rhai"), director).unwrap();
    dir
}

fn render_grove(dir: &Path, out: &str, args: &[&str]) -> Output {
    std::process::Command::new(FLINT)
        .arg("render")
        .arg(dir.join("grove.scene.toml"))
        .arg("--schemas")
        .arg(schemas())
        .arg("--schemas")
        .arg(schemas().join("examples"))
        .args([
            "--width", "96", "--height", "72", "--time", "0..2", "--fps", "4",
        ])
        .arg("-o")
        .arg(dir.join(out))
        .args(args)
        .output()
        .expect("run flint")
}

#[test]
fn a_script_tunes_living_props_and_freezes_them() {
    // Quick boil: a new pose every 0.1 s instead of the scene's 0.5.
    let quick = grove(
        "tune",
        "fn on_init() { tune_living(#{ wooze: #{ step: 0.1 } }); }",
    );
    let first = render_grove(&quick, "quick.gif", &["--scripts"]);
    if no_gpu(&first) {
        return;
    }
    ok(&first);
    assert!(
        !stderr(&first).contains("tune_living:"),
        "{}",
        stderr(&first)
    );
    ok(&render_grove(&quick, "again.gif", &["--scripts"]));
    ok(&render_grove(&quick, "plain.gif", &[]));
    let read = |dir: &Path, name: &str| std::fs::read(dir.join(name)).unwrap();
    // Not assert_eq!, which would print both files.
    assert!(
        read(&quick, "quick.gif") == read(&quick, "again.gif"),
        "two runs of a tune drew different pixels"
    );
    assert!(
        read(&quick, "quick.gif") != read(&quick, "plain.gif"),
        "the tune changed nothing"
    );

    // Frozen from the first frame: every frame is the first.
    let held = grove("freeze", "fn on_init() { freeze_living(true); }");
    ok(&render_grove(&held, "held.gif", &["--scripts"]));
    let frames = gif_frames(&held.join("held.gif"));
    assert!(frames.len() > 1);
    assert!(
        frames.iter().all(|frame| frame == &frames[0]),
        "a frozen grove moved"
    );
    ok(&render_grove(&held, "moving.gif", &[]));
    let moving = gif_frames(&held.join("moving.gif"));
    assert!(
        moving.iter().any(|frame| frame != &moving[0]),
        "the grove never moves"
    );
}

#[test]
fn the_report_says_what_each_capture_heard_and_what_didnt_run() {
    let dir = project("report");
    // A script that also asks for what a capture can't do.
    std::fs::write(
        dir.join("scripts/tint.rhai"),
        format!("{TINT}\nfn on_init() {{ load_scene(\"elsewhere.scene.toml\"); }}\n"),
    )
    .unwrap();
    let tl = timeline(&dir);
    let o = render(
        &dir,
        "r.gif",
        &[
            "--expression-timeline",
            &tl,
            "--time",
            "0..3",
            "--fps",
            "1",
            "--report",
            "json",
        ],
    );
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let report: serde_json::Value =
        serde_json::from_slice(&o.stdout).expect("stdout is only the report");
    let heard: Vec<&str> = report["captures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["expression"].as_str().unwrap())
        .collect();
    assert_eq!(heard, ["listening", "thinking", "speaking"]);
    let warnings = report["warnings"].to_string();
    assert!(warnings.contains("load_scene"), "{warnings}");
    assert!(warnings.contains("one scene"), "says why: {warnings}");
}

// #697: a capture is a script host like the player, so the style commands
// the old headless dispatcher dropped land in the picture.

/// `text` without its terminal colours (the log colours its fields).
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // ESC [ ... m
            for c in chars.by_ref() {
                if c == 'm' {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// #703: a script's `print` and `debug` are the log's, on stderr, so the
/// report on stdout stays a report.
#[test]
fn a_script_print_never_reaches_the_json_report() {
    let dir = project("print");
    std::fs::write(
        dir.join("scripts/tint.rhai"),
        format!(
            "{TINT}\nprint(\"top level says hi\");\n\
             fn on_init() {{ print(\"init says hi\"); }}\n\
             fn on_draw_ui() {{ debug(\"ui says hi\"); }}\n"
        ),
    )
    .unwrap();
    let tl = timeline(&dir);
    let o = render(
        &dir,
        "p.png",
        &[
            "--expression-timeline",
            &tl,
            "--time",
            "0.5",
            "--report",
            "json",
        ],
    );
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let stdout = String::from_utf8_lossy(&o.stdout);
    assert!(!stdout.contains("says hi"), "a print on stdout: {stdout}");
    serde_json::from_slice::<serde_json::Value>(&o.stdout).expect("stdout is only the report");
    let err = plain(&stderr(&o));
    for said in ["top level says hi", "init says hi"] {
        let line = err
            .lines()
            .find(|l| l.contains(said))
            .unwrap_or_else(|| panic!("{said:?} not in the log: {err}"));
        assert!(line.contains("script:"), "{line}");
        assert!(line.contains("entity=director"), "{line}");
    }
}

/// #1010: the per-script load line and the system's count are the log's,
/// so the default filter shows them and `RUST_LOG=warn` quiets them.
#[test]
fn rust_log_quiets_the_script_load_lines() {
    let dir = project("load_lines");
    let run = |rust_log: Option<&str>, out: &str| {
        let mut command = render_command(&dir, out, &["--scripts", "--time", "0.5"]);
        match rust_log {
            Some(filter) => command.env("RUST_LOG", filter),
            None => command.env_remove("RUST_LOG"),
        };
        command.output().expect("run flint")
    };
    let shown = run(None, "default.png");
    if no_gpu(&shown) {
        return;
    }
    ok(&shown);
    let err = plain(&stderr(&shown));
    let loaded = err
        .lines()
        .find(|l| l.contains("Loaded: director"))
        .unwrap_or_else(|| panic!("no load line under the default filter: {err}"));
    assert!(
        loaded.contains("DEBUG") && loaded.contains("load:"),
        "{loaded}"
    );
    assert!(
        err.contains("Script system initialized (1 scripts)"),
        "{err}"
    );

    let quiet = run(Some("warn"), "quiet.png");
    ok(&quiet);
    let err = plain(&stderr(&quiet));
    for line in ["Loaded: director", "Script system initialized"] {
        assert!(!err.contains(line), "{line:?} under RUST_LOG=warn: {err}");
    }
}

/// The floor drawn in ASCII from `on_init`, its cells easing from 4 to 16
/// points over two seconds.
const STYLER: &str = r#"
fn on_init() {
    let floor = get_entity("floor");
    set_entity_style(floor, "ascii");
    set_style_param(floor, "cell", 4);
    tween_style_param(floor, "cell", 16, 2.0, "linear");
}
"#;

#[test]
fn entity_styles_and_their_tweens_reach_the_capture() {
    let dir = project("styles");
    std::fs::write(dir.join("scripts/tint.rhai"), STYLER).unwrap();
    let o = render(&dir, "plain.png", &["--time", "0"]);
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let o = render(&dir, "styled0.png", &["--scripts", "--time", "0"]);
    ok(&o);
    let said = stderr(&o);
    assert!(!said.contains("doesn't do it"), "{said}");
    ok(&render(&dir, "styled2.png", &["--scripts", "--time", "2"]));
    ok(&render(&dir, "again2.png", &["--scripts", "--time", "2"]));
    let read = |name: &str| std::fs::read(dir.join(name)).unwrap();
    assert!(
        read("styled0.png") != read("plain.png"),
        "set_entity_style changed nothing"
    );
    assert!(
        read("styled2.png") != read("styled0.png"),
        "the tween didn't move the cells"
    );
    assert!(
        read("styled2.png") == read("again2.png"),
        "two runs differed"
    );
}

/// #496: `set_look(name, seconds)` in a capture fades from the moment it was
/// asked, each still at its own time: the start is the frame without the
/// look, the end the cut's bytes, and the middle neither.
#[test]
fn a_look_fade_is_captured_at_each_moment_of_it() {
    let dir = project("look_fade");
    let o = render(&dir, "plain.png", &["--time", "0"]);
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    std::fs::write(
        dir.join("scripts/tint.rhai"),
        "fn on_init() { set_look(\"graphite\", 2.0); }\n",
    )
    .unwrap();
    for t in ["0", "1", "2"] {
        let o = render(&dir, &format!("fade{t}.png"), &["--scripts", "--time", t]);
        ok(&o);
        assert!(!stderr(&o).contains("set_look"), "{}", stderr(&o));
    }
    std::fs::write(
        dir.join("scripts/tint.rhai"),
        "fn on_init() { set_look(\"graphite\"); }\n",
    )
    .unwrap();
    ok(&render(&dir, "cut.png", &["--scripts", "--time", "2"]));
    let read = |name: &str| std::fs::read(dir.join(name)).unwrap();
    assert!(
        read("fade0.png") == read("plain.png"),
        "the fade's start moved"
    );
    assert!(
        read("fade2.png") == read("cut.png"),
        "the fade didn't end on the cut"
    );
    assert!(
        read("fade1.png") != read("fade0.png"),
        "nothing faded by 1 s"
    );
    assert!(
        read("fade1.png") != read("fade2.png"),
        "the fade arrived at 1 s"
    );
}

/// Kindling's shape (#1157): the scene authors one look, a script cuts to a
/// second and later fades to a third. The cut and the fade are taken at the
/// same capture, so a capture that laid only the last request faded from the
/// authored look, not from the cut's.
const THREE_LOOKS: &str = r#"
let cut = false;
let faded = false;
fn on_update() {
    let t = total_time();
    if !cut && t >= 0.5 { set_look("graphite"); cut = true; }
    if !faded && t >= 1.0 { set_look("ink_wash", 2.0); faded = true; }
}
"#;

/// A scene that authors `look`, and a script set to `THREE_LOOKS`.
fn author_look(dir: &Path, look: &str) {
    std::fs::write(
        dir.join("floor.scene.toml"),
        format!("{SCENE}\n[post_process]\nlook = \"{look}\"\n"),
    )
    .unwrap();
    std::fs::write(dir.join("scripts/tint.rhai"), THREE_LOOKS).unwrap();
}

/// #1157: a fade's source is the look on screen when it was asked. At the
/// midpoint of a graphite to ink wash fade, a scene authoring blueprint
/// (cut to graphite first) draws what a scene authoring graphite does,
/// byte for byte; before the fix it drew blueprint's white lines on blue.
#[test]
fn a_fade_after_a_cut_starts_from_the_cut_not_the_authored_look() {
    let dir = project("three_looks");
    author_look(&dir, "blueprint");
    let args = |t: &'static str| ["--scripts", "--time", t];
    let o = render(&dir, "blueprint_mid.png", &args("2"));
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    ok(&render(&dir, "blueprint_at_start.png", &args("0")));
    ok(&render(&dir, "graphite_held.png", &args("0.9")));
    ok(&render(&dir, "ink_wash_arrived.png", &args("3")));
    author_look(&dir, "graphite");
    ok(&render(&dir, "graphite_mid.png", &args("2")));
    let read = |name: &str| std::fs::read(dir.join(name)).unwrap();
    assert!(
        read("blueprint_mid.png") == read("graphite_mid.png"),
        "the fade's middle depends on the look authored before the cut"
    );
    for other in [
        "blueprint_at_start.png",
        "graphite_held.png",
        "ink_wash_arrived.png",
    ] {
        assert!(
            read("blueprint_mid.png") != read(other),
            "the fade's middle is {other}"
        );
    }
}

/// #497: a capture's scripts read the look it draws with (`--look` here,
/// over the scene's none) from `on_init`, and the one they set from the
/// frame after the capture applied it; `list_looks()` has the built-ins.
#[test]
fn a_capture_tells_its_scripts_the_look_it_draws_with() {
    let dir = project("get_look");
    std::fs::write(
        dir.join("scripts/tint.rhai"),
        r#"
let n = 0;
fn on_init() {
    print(`init:${get_look()}`);
    print(`listed:${list_looks().contains("graphite")}`);
    set_look("watercolor");
    set_look("no_such_look");
}
fn on_update() {
    if n < 2 { print(`update${n}:${get_look()}`); }
    n += 1;
}
"#,
    )
    .unwrap();
    let o = render(
        &dir,
        "look.png",
        &["--look", "ink_wash", "--scripts", "--time", "0.1"],
    );
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let err = stderr(&o);
    for line in [
        "init:ink_wash",
        "listed:true",
        "update0:ink_wash",
        "update1:watercolor",
    ] {
        assert!(err.contains(line), "no {line} in\n{err}");
    }
}

// #579: the boil, step_living and particles from scripts.

/// A block on a floor under the shading boil, which nothing else moves: what
/// changes from frame to frame is the paint and ink re-deciding themselves on the
/// field's beat. `{boil}` is both passes' amount.
const BOILING: &str = r#"
[scene]
name = "A Boiling Block"

[wooze]
step = 0.25

[camera]
position = [2.5, 2.0, 4.0]
target = [0.0, 0.5, 0.0]
fov = 45.0

[post_process]
boil_on = 1

[post_process.styles.kuwahara]
radius = 4
boil = {boil}

[post_process.styles.contour]
width = 1.5
boil = {boil}

[entities.sun.light]
type = "directional"
direction = [0.5, 0.8, 0.3]
color = [1.0, 0.95, 0.9]
intensity = 3.0

[entities.floor]
archetype = "floor"
[entities.floor.bounds]
min = [-5.0, -0.1, -5.0]
max = [5.0, 0.0, 5.0]
[entities.floor.material]
color = [0.7, 0.7, 0.65, 1.0]
roughness = 0.9

[entities.block]
archetype = "floor"
[entities.block.bounds]
min = [-0.5, 0.0, -0.5]
max = [0.5, 1.0, 0.5]
[entities.block.material]
color = [0.8, 0.3, 0.2, 1.0]
roughness = 0.6

[entities.director.script]
source = "director.rhai"
"#;

fn boiling(name: &str, boil: f32, director: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_scripts_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    let scene = BOILING.replace("{boil}", &format!("{boil:.1}"));
    std::fs::write(dir.join("block.scene.toml"), scene).unwrap();
    std::fs::write(dir.join("scripts/director.rhai"), director).unwrap();
    dir
}

fn render_block(dir: &Path, out: &str, args: &[&str]) -> Output {
    std::process::Command::new(FLINT)
        .arg("render")
        .arg(dir.join("block.scene.toml"))
        .arg("--schemas")
        .arg(schemas())
        .arg("--schemas")
        .arg(schemas().join("examples"))
        .args([
            "--width", "96", "--height", "72", "--time", "0..2", "--fps", "4",
        ])
        .arg("-o")
        .arg(dir.join(out))
        .args(args)
        .output()
        .expect("run flint")
}

fn all_alike(frames: &[image::RgbaImage]) -> bool {
    frames.iter().all(|frame| frame == &frames[0])
}

#[test]
fn a_script_switches_the_boil_off_and_on() {
    // The scene boils, and a script switches it off from the first frame.
    let off = boiling(
        "boil_off",
        1.0,
        "fn on_init() { tune_living(#{ boil: #{ enabled: false } }); }",
    );
    let o = render_block(&off, "off.gif", &["--scripts"]);
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let said = stderr(&o);
    assert!(!said.contains("tune_living"), "{said}");
    let held = gif_frames(&off.join("off.gif"));
    assert!(held.len() > 1);
    assert!(
        all_alike(&held),
        "the boil was switched off and still moved"
    );
    ok(&render_block(&off, "boiling.gif", &[]));
    let boiling_frames = gif_frames(&off.join("boiling.gif"));
    assert!(
        !all_alike(&boiling_frames),
        "the scene's own boil never moves"
    );

    // A still scene, and a script gives it a boil.
    let on = boiling(
        "boil_on",
        0.0,
        "fn on_init() { tune_living(#{ boil: #{ kuwahara: 1.0, contour: 1.0, on: 2 } }); }",
    );
    ok(&render_block(&on, "plain.gif", &[]));
    assert!(all_alike(&gif_frames(&on.join("plain.gif"))));
    ok(&render_block(&on, "a.gif", &["--scripts"]));
    ok(&render_block(&on, "b.gif", &["--scripts"]));
    let read = |name: &str| std::fs::read(on.join(name)).unwrap();
    assert!(
        read("a.gif") == read("b.gif"),
        "two runs boiled differently"
    );
    assert!(
        !all_alike(&gif_frames(&on.join("a.gif"))),
        "the script's boil never moved"
    );
}

#[test]
fn step_living_moves_a_frozen_grove_a_beat_at_a_time() {
    // Frozen from the first frame, and stepped a beat each second.
    let stepped = grove(
        "step",
        r#"
let frames = 0;
fn on_init() { freeze_living(true); }
fn on_update() {
    frames += 1;
    if frames % 60 == 0 { step_living(); }
}
"#,
    );
    let o = render_grove(&stepped, "a.gif", &["--scripts"]);
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let said = stderr(&o);
    assert!(!said.contains("StepLiving"), "{said}");
    ok(&render_grove(&stepped, "b.gif", &["--scripts"]));
    let read = |name: &str| std::fs::read(stepped.join(name)).unwrap();
    assert!(
        read("a.gif") == read("b.gif"),
        "two runs stepped differently"
    );
    // 0, 0.25 ... 1.75 s: held for the first second, a beat on from then.
    let frames = gif_frames(&stepped.join("a.gif"));
    assert_eq!(frames.len(), 8);
    assert!(
        all_alike(&frames[..4]),
        "a frozen grove moved before its step"
    );
    assert!(frames[4] != frames[0], "step_living didn't move the grove");
    assert!(all_alike(&frames[4..]), "the grove moved on after one step");
}

const SPARKS: &str = r#"
name = "sparks"
seed = 3

[[emitters]]
name = "sparks"
emission_rate = 80.0
max_particles = 200
lifetime = [0.6, 1.0]
speed = [1.5, 2.5]
direction = [0, 1, 0]
spread = 30.0
gravity = [0, -1.0, 0]
blend_mode = "additive"
size = { start = [0.12, 0.12], end = [0.04, 0.04] }
color = { start = [1.0, 0.8, 0.2, 1.0], end = [1.0, 0.2, 0.0, 0.0] }
"#;

#[test]
fn a_script_plays_a_particle_effect() {
    let dir = project("sparks");
    std::fs::create_dir_all(dir.join("particles")).unwrap();
    std::fs::write(dir.join("particles/sparks.particles.toml"), SPARKS).unwrap();
    // Played half a second in, and stopped a second later.
    std::fs::write(
        dir.join("scripts/tint.rhai"),
        r#"
let fx = -1;
let frames = 0;
fn on_update() {
    frames += 1;
    if frames == 30 { fx = play_effect("sparks", 0.0, 0.5, 0.0); }
    if frames == 90 { stop_effect(fx); }
}
"#,
    )
    .unwrap();
    let at = |t: &str, out: &str, scripts: bool| {
        let mut args = vec!["--time", t];
        if scripts {
            args.push("--scripts");
        }
        render(&dir, out, &args)
    };
    let o = at("1", "a.png", true);
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let said = stderr(&o);
    assert!(!said.contains("PlayEffect"), "{said}");
    assert!(!said.contains("play_effect:"), "{said}");
    ok(&at("1", "b.png", true));
    ok(&at("1", "plain.png", false));
    let read = |name: &str| std::fs::read(dir.join(name)).unwrap();
    assert!(
        read("a.png") == read("b.png"),
        "two runs sparked differently"
    );
    assert!(
        read("a.png") != read("plain.png"),
        "the effect drew nothing"
    );
    // Before it's played the picture is the plain one, and well after it's
    // stopped, with every spark spent, it is again.
    ok(&at("0.25", "early.png", true));
    ok(&at("0.25", "early_plain.png", false));
    assert!(read("early.png") == read("early_plain.png"));
    ok(&at("3", "late.png", true));
    ok(&at("3", "late_plain.png", false));
    assert!(
        read("late.png") == read("late_plain.png"),
        "sparks outlived their stop"
    );

    // A still with no clock draws no particles, and says so.
    std::fs::write(
        dir.join("scripts/tint.rhai"),
        r#"fn on_init() { play_effect("sparks", 0.0, 0.5, 0.0); }"#,
    )
    .unwrap();
    let o = render(&dir, "still.png", &["--scripts"]);
    ok(&o);
    assert!(stderr(&o).contains("--particle-time"), "{}", stderr(&o));
}

/// #1726: a script reads what's alive after `--script-time`, a scene
/// emitter's count and a played effect's, and sees the effect's handle die
/// once it's stopped and its last spark is spent. The counts held to the F3
/// panel's are `flint-particles`' `player::module_tests`.
#[test]
fn a_script_reads_particle_counts() {
    let dir = project("particle-counts");
    std::fs::create_dir_all(dir.join("particles")).unwrap();
    std::fs::write(dir.join("particles/sparks.particles.toml"), SPARKS).unwrap();
    let scene = format!(
        "{SCENE}\n[entities.fountain.transform]\nposition = [1.0, 0.2, 0.0]\n\
         [entities.fountain.particle_emitter]\nemission_rate = 60.0\n\
         lifetime_min = 0.5\nlifetime_max = 0.8\n"
    );
    std::fs::write(dir.join("floor.scene.toml"), scene).unwrap();
    std::fs::write(
        dir.join("scripts/tint.rhai"),
        r#"
let fx = -1;
let frames = 0;
fn on_update() {
    frames += 1;
    if frames == 1 { fx = play_effect("sparks", 0.0, 0.5, 0.0); }
    if frames == 60 { stop_effect(fx); }
    if frames % 15 == 0 {
        let fountain = particle_count(get_entity("fountain"));
        print(`counts ${frames} ${fountain} ${effect_count(fx)} ${effect_alive(fx)}`);
    }
}
"#,
    )
    .unwrap();
    let o = render(&dir, "counts.png", &["--script-time", "3"]);
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let err = plain(&stderr(&o));
    let at = |frame: u32| -> (u32, u32, bool) {
        let key = format!("counts {frame} ");
        let line = err
            .lines()
            .find(|l| l.contains(&key))
            .unwrap_or_else(|| panic!("no {key:?} in the log: {err}"));
        let tail = &line[line.find(&key).unwrap() + key.len()..];
        let words: Vec<&str> = tail.split_whitespace().collect();
        assert!(words.len() >= 3, "{line}");
        (
            words[0].parse().unwrap(),
            words[1].parse().unwrap(),
            words[2].parse().unwrap(),
        )
    };
    let (fountain, sparks, alive) = at(45);
    assert!(fountain > 0, "the fountain emitted nothing: {err}");
    assert!(sparks > 0 && alive, "the effect at 45: {sparks} {alive}");
    let (_, sparks, alive) = at(75);
    assert!(
        sparks > 0 && alive,
        "stopped, its sparks still fly: {sparks} {alive}"
    );
    let (fountain, sparks, alive) = at(165);
    assert!(fountain > 0, "the fountain still emits");
    assert_eq!(
        (sparks, alive),
        (0, false),
        "the effect outlived its sparks"
    );
}

/// A comet a script flies across the floor, laying a trail a metre at a
/// time (`emission_per_meter`) and nothing standing still, whose sparks
/// sink as they age.
const COMET: &str = r#"
[entities.comet.transform]
position = [-1.5, 0.6, 0.0]
[entities.comet.particle_emitter]
emission_rate = 0.0
emission_per_meter = 24.0
max_particles = 400
lifetime = 5.0
speed = 0.0
gravity = [0, -0.4, 0]
blend_mode = "alpha"
size = { start = [0.3, 0.3], end = [0.3, 0.3] }
color = [0.1, 0.15, 0.8, 1.0]
"#;

#[test]
fn particle_time_keeps_the_scripts_clock() {
    // #1727: with --script-time, --particle-time used to take the particles
    // off the scripts' clock and simulate them afterwards from where the
    // scripts left the world, so a flown emitter drew no trail.
    let dir = project("comet");
    let scene = std::fs::read_to_string(dir.join("floor.scene.toml")).unwrap();
    std::fs::write(dir.join("floor.scene.toml"), scene + COMET).unwrap();
    std::fs::write(
        dir.join("scripts/tint.rhai"),
        r#"
let frames = 0;
fn on_update() {
    frames += 1;
    let x = -1.5 + 3.0 * (frames / 120.0);
    set_position(get_entity("comet"), x, 0.6, 0.0);
}
"#,
    )
    .unwrap();
    let at = |out: &str, args: &[&str]| {
        let o = render(&dir, out, args);
        if !no_gpu(&o) {
            ok(&o);
        }
        o
    };
    if no_gpu(&at("scripts.png", &["--script-time", "2"])) {
        return;
    }
    at("both.png", &["--script-time", "2", "--particle-time", "2"]);
    let read = |name: &str| std::fs::read(dir.join(name)).unwrap();
    assert!(
        read("both.png") == read("scripts.png"),
        "--particle-time took the particles off the scripts' clock"
    );
    // Stopped at --particle-time 1, the trail is half laid: the one the run
    // that ended at 1 s drew, as nothing else here is the scripts'.
    at("half.png", &["--script-time", "2", "--particle-time", "1"]);
    at("one.png", &["--script-time", "1"]);
    assert!(
        read("half.png") != read("scripts.png"),
        "the trail didn't stop"
    );
    assert!(
        read("half.png") == read("one.png"),
        "the trail stopped elsewhere"
    );
    // Past the scripts' clock they run on from the world the scripts left
    at("on.png", &["--script-time", "1", "--particle-time", "2"]);
    assert!(
        read("on.png") != read("one.png"),
        "the particles didn't run on"
    );
}

#[test]
fn a_script_loads_a_living_preset() {
    let dir = grove("preset", r#"fn on_init() { load_living_preset("quick"); }"#);
    std::fs::create_dir_all(dir.join("wooze")).unwrap();
    std::fs::write(dir.join("wooze/quick.wooze.toml"), "[wooze]\nstep = 0.1\n").unwrap();
    let o = render_grove(&dir, "a.gif", &["--scripts"]);
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let said = stderr(&o);
    assert!(!said.contains("LoadLivingPreset"), "{said}");
    assert!(!said.contains("load_living_preset:"), "{said}");
    ok(&render_grove(&dir, "b.gif", &["--scripts"]));
    ok(&render_grove(&dir, "plain.gif", &[]));
    let read = |name: &str| std::fs::read(dir.join(name)).unwrap();
    assert!(read("a.gif") == read("b.gif"), "two runs differed");
    assert!(
        read("a.gif") != read("plain.gif"),
        "the preset changed nothing"
    );

    // The same as the tune it holds.
    std::fs::write(
        dir.join("scripts/director.rhai"),
        "fn on_init() { tune_living(#{ wooze: #{ step: 0.1 } }); }",
    )
    .unwrap();
    ok(&render_grove(&dir, "tuned.gif", &["--scripts"]));
    assert!(
        read("a.gif") == read("tuned.gif"),
        "the preset isn't its tune"
    );
}

/// A marker drawn in ASCII at the scene's cell size, which a script grows
/// mid-span and reads back each frame (#725).
const READS_SCENE: &str = r#"
[scene]
name = "A Style Read Back"

[camera]
position = [0.0, 3.0, 4.0]
target = [0.0, 0.0, 0.0]

[post_process.styles.ascii]
enabled = false
cell = 8.0

[entities.marker]
archetype = "floor"
[entities.marker.bounds]
min = [-0.5, 0.0, -0.5]
max = [0.5, 1.0, 0.5]

[entities.director.script]
source = "reads.rhai"
"#;

const READS: &str = r#"
let frames = 0;
let said = false;
fn on_init() { set_entity_style(get_entity("marker"), "ascii"); }
fn on_update() {
    frames += 1;
    if frames == 30 { set_post_style_param("ascii", "cell", 20.0); }
    let cell = get_style_param(get_entity("marker"), "cell");
    if type_of(cell) != "()" && cell > 19.0 && !said {
        said = true;
        log_warn("the read caught up on frame " + frames);
    }
}
"#;

#[test]
fn a_style_read_sees_a_change_the_step_after_it_as_the_player_does() {
    // Before #725 a capture handed scripts the styles it drew with only at a
    // capture, so a read between two pictures was the last picture's.
    let dir = project("style_reads");
    std::fs::write(dir.join("floor.scene.toml"), READS_SCENE).unwrap();
    std::fs::write(dir.join("scripts/reads.rhai"), READS).unwrap();
    let o = render(&dir, "reads.png", &["--scripts", "--time", "1"]);
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let said = stderr(&o);
    assert!(said.contains("the read caught up on frame 31"), "{said}");
}

#[test]
fn a_state_that_pauses_living_stills_the_grove_as_in_the_player() {
    // #727's policies by name, read by the player's living subsystem, which
    // a capture runs too (#725): a state that pauses `living` holds the
    // grove's clock, and one that pauses only scripts doesn't.
    let held = grove(
        "policy_living",
        r#"fn on_init() { register_state("still", #{ living: "pause" }); push_state("still"); }"#,
    );
    let o = render_grove(&held, "held.gif", &["--scripts"]);
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let frames = gif_frames(&held.join("held.gif"));
    assert!(frames.len() > 1);
    assert!(
        all_alike(&frames),
        "a state pausing `living` let the grove move"
    );

    let moving = grove(
        "policy_scripts",
        r#"fn on_init() { register_state("quiet", #{ scripts: "pause" }); push_state("quiet"); }"#,
    );
    ok(&render_grove(&moving, "moving.gif", &["--scripts"]));
    assert!(
        !all_alike(&gif_frames(&moving.join("moving.gif"))),
        "pausing scripts stilled the grove"
    );
}

// #693: a script that fails every frame is one line on stderr, then a
// count, one entry in the report, and with --strict-scripts a failed run.
const TYPO: &str = r#"
fn on_update() {
    let key = get_entity("key");
    set_feild(key, "light", "intensity", 28.0);
}
"#;

#[test]
fn a_failing_script_is_counted_once_reported_and_fails_a_strict_run() {
    let dir = project("typo");
    std::fs::write(dir.join("scripts/tint.rhai"), TYPO).unwrap();
    let o = render(
        &dir,
        "typo.png",
        &["--script-time", "1", "--report", "json"],
    );
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let said = stderr(&o);
    // Logged the first time, then at 10: not once a frame
    let lines = said.matches("set_feild").count();
    assert!(lines <= 4, "{lines} lines name it:\n{said}");
    assert!(
        said.contains("tint.rhai:4:5: director, on_update: Function not found: set_feild"),
        "names the file, line, entity and callback:\n{said}"
    );
    assert!(said.contains("[script] 1 error ("), "{said}");

    let report: serde_json::Value =
        serde_json::from_slice(&o.stdout).expect("stdout is only the report");
    let errors = report["script_errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["entity"], "director");
    assert_eq!(errors[0]["callback"], "on_update");
    assert_eq!(errors[0]["line"], 4);
    assert!(errors[0]["count"].as_u64().unwrap() >= 60, "{errors:?}");

    let strict = render(
        &dir,
        "strict.png",
        &["--script-time", "1", "--strict-scripts"],
    );
    assert!(
        !strict.status.success(),
        "--strict-scripts passed a broken script"
    );
    assert!(
        stderr(&strict).contains("1 script error under --strict-scripts"),
        "{}",
        stderr(&strict)
    );
    assert!(
        dir.join("strict.png").exists(),
        "the picture is still written"
    );

    // A compile error counts too, and a clean scene passes strict
    std::fs::write(dir.join("scripts/tint.rhai"), "fn on_update( {\n}\n").unwrap();
    let broken = render(
        &dir,
        "broken.png",
        &["--script-time", "0.1", "--strict-scripts"],
    );
    assert!(!broken.status.success());
    assert!(
        stderr(&broken).contains("director, compile"),
        "{}",
        stderr(&broken)
    );
    std::fs::write(dir.join("scripts/tint.rhai"), TINT).unwrap();
    let clean = render(
        &dir,
        "clean.png",
        &["--script-time", "0.1", "--strict-scripts"],
    );
    ok(&clean);
    assert!(stderr(&clean).contains("[script] no errors"));
}

/// The HUD is drawn headless (#731): a UI document a script loads, shown and
/// focused by the flags as a player's input would, is painted over the
/// capture in the state the flags put it in, as the player paints it.
#[test]
fn a_ui_document_is_drawn_over_the_capture() {
    let dir = project("ui_document");
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    std::fs::write(dir.join("flint.toml"), "[project]\n").unwrap();
    std::fs::write(
        dir.join("scripts/tint.rhai"),
        "load_ui(\"ui/card.ui.toml\");\nfn on_update() {}\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("ui/card.ui.toml"),
        "[ui]\nstyle = \"ui/card.style.toml\"\n\n[elements.card]\nanchor = \"center\"\nclass = \"card\"\nvisible = false\n\n[elements.go]\ntype = \"button\"\nparent = \"card\"\nclass = \"go\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("ui/card.style.toml"),
        "[styles.card]\nwidth = 40\nheight = 30\n\n[styles.go]\nwidth = 40\nheight = 30\nbg_color = [0.0, 0.0, 1.0, 1.0]\n\n[styles.go.focus]\nbg_color = [0.0, 1.0, 0.0, 1.0]\n",
    )
    .unwrap();
    let centre = |name: &str| {
        let image = image::open(dir.join(name)).unwrap().to_rgba8();
        let p = image.get_pixel(32, 24);
        [p[0], p[1], p[2]]
    };

    let hidden = render(&dir, "hidden.png", &["--scripts"]);
    if no_gpu(&hidden) {
        return;
    }
    ok(&hidden);
    assert!(
        !stderr(&hidden).contains("HUD isn't drawn"),
        "{}",
        stderr(&hidden)
    );
    assert_ne!(
        centre("hidden.png"),
        [0, 0, 255],
        "a hidden card draws nothing"
    );

    ok(&render(&dir, "shown.png", &["--ui-show", "card"]));
    assert_eq!(centre("shown.png"), [0, 0, 255], "the button, unfocused");

    ok(&render(
        &dir,
        "focused.png",
        &["--ui-show", "card", "--ui-focus", "go"],
    ));
    assert_eq!(centre("focused.png"), [0, 255, 0], "its focus table");

    let wrong = render(&dir, "wrong.png", &["--ui-focus", "goo"]);
    assert!(!wrong.status.success());
    assert!(stderr(&wrong).contains("goo"), "{}", stderr(&wrong));
}

/// A text input's caret is drawn headless (#1229): `--ui-focus` gives the
/// name field focus as a click would, and its caret (pure red here) is drawn
/// at the start of its empty box; without focus there is none.
#[test]
fn ui_focus_shows_a_text_inputs_caret() {
    let dir = project("ui_text_input");
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    std::fs::write(dir.join("flint.toml"), "[project]\n").unwrap();
    std::fs::write(
        dir.join("scripts/tint.rhai"),
        "load_ui(\"ui/name.ui.toml\");\nfn on_update() {}\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("ui/name.ui.toml"),
        "[ui]\nstyle = \"ui/name.style.toml\"\n\n[elements.name]\ntype = \"text_input\"\nclass = \"field\"\n",
    )
    .unwrap();
    // A black box 4..60 x 4..44, its inside from 10; a 24-point font makes
    // a 2-point caret, 10..12 across
    std::fs::write(
        dir.join("ui/name.style.toml"),
        "[styles.field]\nx = 4\ny = 4\nwidth = 56\nheight = 40\npadding = [6, 6, 6, 6]\nfont_size = 24\nbg_color = [0.0, 0.0, 0.0, 1.0]\ncaret_color = [1.0, 0.0, 0.0, 1.0]\n",
    )
    .unwrap();
    let at = |name: &str, x: u32| {
        let image = image::open(dir.join(name)).unwrap().to_rgba8();
        let p = image.get_pixel(x, 24);
        [p[0], p[1], p[2]]
    };

    let unfocused = render(&dir, "unfocused.png", &["--scripts"]);
    if no_gpu(&unfocused) {
        return;
    }
    ok(&unfocused);
    assert_eq!(at("unfocused.png", 10), [0, 0, 0], "no focus, no caret");

    ok(&render(&dir, "focused.png", &["--ui-focus", "name"]));
    let caret = at("focused.png", 10);
    assert!(
        caret[0] > 200 && caret[1] < 40 && caret[2] < 40,
        "the caret at the box's start: {caret:?}"
    );
    assert_eq!(at("focused.png", 30), [0, 0, 0], "and only there");
}

/// #1731: `terrain_height` reads the ground in a capture, as in the player.
/// The `terrain_grass` fixture's terrain, placed at `[-32, 0, -32]`, with a
/// script that asks for the ground under (0, 0): `flint-player` reads 5.2
/// there (the issue's run), and so must `flint render --scripts` and
/// `flint playtest` (the player's own frames with no window, #1343). The
/// capture used to drop the ground its bind made, and its scripts read 0.
#[test]
fn terrain_height_in_a_capture_reads_the_ground_the_player_reads() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_scripts_cli")
        .join("terrain_height");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::create_dir_all(dir.join("terrain")).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/scenes");
    std::fs::copy(
        fixture.join("terrain/heightmap.png"),
        dir.join("terrain/heightmap.png"),
    )
    .unwrap();
    std::fs::write(
        dir.join("game.scene.toml"),
        "[scene]\nname = \"Probe\"\n\n\
         [camera]\nposition = [3.0, 12.0, 24.0]\ntarget = [0.0, 4.0, 0.0]\n\n\
         [entities.ground]\narchetype = \"terrain\"\n\
         [entities.ground.transform]\nposition = [-32.0, 0.0, -32.0]\n\
         [entities.ground.terrain]\nheightmap = \"./terrain/heightmap.png\"\n\
         width = 64.0\ndepth = 64.0\nheight_scale = 6.0\nchunk_resolution = 64\n\n\
         [entities.probe.script]\nsource = \"probe.rhai\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("scripts/probe.rhai"),
        "fn on_update() {\n\
         \x20   let g = terrain_height(0.0, 0.0);\n\
         \x20   print(`ground under the probe ${g}`);\n\
         \x20   test_log(\"ground\", g);\n\
         }\n",
    )
    .unwrap();
    std::fs::write(dir.join("idle.txt"), "").unwrap();
    let schemas = schemas();

    // The capture: the last value its scripts printed
    let o = std::process::Command::new(FLINT)
        .arg("render")
        .arg(dir.join("game.scene.toml"))
        .arg("--schemas")
        .arg(&schemas)
        .args([
            "--scripts",
            "--time",
            "1",
            "--width",
            "64",
            "--height",
            "48",
        ])
        .arg("-o")
        .arg(dir.join("probe.png"))
        .output()
        .expect("run flint");
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let err = plain(&stderr(&o));
    let rendered: f64 = err
        .lines()
        .filter_map(|l| l.split("ground under the probe ").nth(1))
        .filter_map(|v| v.split_whitespace().next()?.parse().ok())
        .last()
        .unwrap_or_else(|| panic!("the probe never printed: {err}"));

    // The playtest: the value it logged
    let o = std::process::Command::new(FLINT)
        .current_dir(&dir)
        .arg("--json")
        .arg("playtest")
        .arg("game.scene.toml")
        .args(["--input-script", "idle.txt", "--exit-after", "1"])
        .arg("--schemas")
        .arg(&schemas)
        .output()
        .expect("run flint");
    let report: serde_json::Value = serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("one JSON report ({e}): {}", stderr(&o)));
    assert!(o.status.success(), "{report:#}");
    let played = report["log"]["ground"]
        .as_f64()
        .unwrap_or_else(|| panic!("no ground logged: {report:#}"));

    assert!(
        (rendered - 5.2).abs() < 0.01,
        "flint render --scripts read {rendered} where flint-player reads 5.2"
    );
    assert!(
        (played - 5.2).abs() < 0.01,
        "flint playtest read {played} where flint-player reads 5.2"
    );
    assert_eq!(
        rendered, played,
        "one ground for the capture and the playtest"
    );
}

/// #1819: what the ground is at a point, the same in every host. A ramp
/// rising 1.999 m every 2 m along +x (a 16-bit step of 2047 a texel) with a
/// splat map painting layer 0 on its low half and layer 2 on its high half.
/// `flint render --scripts` (the capture keeps the bind's ground, #1731),
/// `flint playtest` (the ground reader, no GPU, #1343) and
/// `flint playtest --render` (the player's own bind) read one normal, one
/// slope and one surface.
#[test]
fn terrain_normal_slope_and_surface_are_one_answer_in_every_host() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_scripts_cli")
        .join("terrain_surface");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::create_dir_all(dir.join("terrain")).unwrap();
    image::ImageBuffer::<image::Luma<u16>, Vec<u16>>::from_fn(33, 33, |x, _| {
        image::Luma([x as u16 * 2047])
    })
    .save(dir.join("terrain/ramp.png"))
    .unwrap();
    image::RgbaImage::from_fn(4, 4, |x, _| {
        image::Rgba(if x < 2 {
            [255, 0, 0, 0]
        } else {
            [0, 0, 255, 0]
        })
    })
    .save(dir.join("terrain/splat.png"))
    .unwrap();
    std::fs::write(
        dir.join("game.scene.toml"),
        "[scene]\nname = \"Ramp\"\n\n\
         [camera]\nposition = [0.0, 60.0, 70.0]\ntarget = [0.0, 30.0, 0.0]\n\n\
         [entities.ground]\narchetype = \"terrain\"\n\
         [entities.ground.transform]\nposition = [-32.0, 0.0, -32.0]\n\
         [entities.ground.terrain]\nheightmap = \"./terrain/ramp.png\"\n\
         splat_map = \"./terrain/splat.png\"\n\
         width = 64.0\ndepth = 64.0\nheight_scale = 64.0\nchunk_resolution = 16\n\n\
         [entities.probe.script]\nsource = \"probe.rhai\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("scripts/probe.rhai"),
        "fn on_update() {\n\
         \x20   let n = terrain_normal(-20.0, 5.0);\n\
         \x20   let s = terrain_slope(-20.0, 5.0);\n\
         \x20   let a = terrain_surface(-20.0, 5.0);\n\
         \x20   let b = terrain_surface(2.0, -3.0);\n\
         \x20   print(`surface ${n.x} ${n.y} ${n.z} ${s} ${a.layer} ${a.weights[0]} ${b.layer} ${b.weights[0]} ${b.weights[2]}`);\n\
         \x20   test_log(\"nx\", n.x);\n\
         \x20   test_log(\"ny\", n.y);\n\
         \x20   test_log(\"nz\", n.z);\n\
         \x20   test_log(\"slope\", s);\n\
         \x20   test_log(\"a_layer\", a.layer);\n\
         \x20   test_log(\"a_w0\", a.weights[0]);\n\
         \x20   test_log(\"b_layer\", b.layer);\n\
         \x20   test_log(\"b_w0\", b.weights[0]);\n\
         \x20   test_log(\"b_w2\", b.weights[2]);\n\
         }\n",
    )
    .unwrap();
    std::fs::write(dir.join("idle.txt"), "").unwrap();
    let schemas = schemas();
    const KEYS: [&str; 9] = [
        "nx", "ny", "nz", "slope", "a_layer", "a_w0", "b_layer", "b_w0", "b_w2",
    ];

    // What the ramp is: a gradient of 2047 / 65535 * 64 m every 2 m
    let g = 2047.0 / 65535.0 * 64.0 / 2.0;
    let len = (1.0f64 + g * g).sqrt();
    let want = [
        -g / len,
        1.0 / len,
        0.0,
        g.atan().to_degrees(),
        0.0,
        1.0,
        2.0,
        0.375,
        0.625,
    ];

    // The playtests: what each logged
    let playtest = |extra: &[&str]| -> Option<Vec<f64>> {
        let o = std::process::Command::new(FLINT)
            .current_dir(&dir)
            .arg("--json")
            .arg("playtest")
            .arg("game.scene.toml")
            .args(["--input-script", "idle.txt", "--exit-after", "1"])
            .args(extra)
            .arg("--schemas")
            .arg(&schemas)
            .output()
            .expect("run flint");
        let report: serde_json::Value = serde_json::from_slice(&o.stdout)
            .unwrap_or_else(|e| panic!("one JSON report ({e}): {}", stderr(&o)));
        let no_gpu = report["failures"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|f| {
                f["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("no GPU to draw on")
            });
        if no_gpu {
            return None;
        }
        assert!(o.status.success(), "{report:#}");
        Some(
            KEYS.iter()
                .map(|k| {
                    report["log"][k]
                        .as_f64()
                        .unwrap_or_else(|| panic!("no {k} logged: {report:#}"))
                })
                .collect(),
        )
    };
    let played = playtest(&[]).expect("a playtest with no render needs no GPU");
    for (k, (got, want)) in KEYS.iter().zip(played.iter().zip(want)) {
        assert!(
            (got - want).abs() < 1e-4,
            "flint playtest read {k} = {got}, the ramp's is {want}"
        );
    }

    // The player's own bind, drawn
    if let Some(drawn) = playtest(&["--render", "--width", "64", "--height", "48"]) {
        assert_eq!(drawn, played, "the bind's ground and the reader's are one");
    }

    // The capture: the last line its scripts printed
    let o = std::process::Command::new(FLINT)
        .arg("render")
        .arg(dir.join("game.scene.toml"))
        .arg("--schemas")
        .arg(&schemas)
        .args([
            "--scripts",
            "--time",
            "1",
            "--width",
            "64",
            "--height",
            "48",
        ])
        .arg("-o")
        .arg(dir.join("ramp.png"))
        .output()
        .expect("run flint");
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    let err = plain(&stderr(&o));
    let rendered: Vec<f64> = err
        .lines()
        .filter_map(|l| l.split("surface ").nth(1))
        .last()
        .unwrap_or_else(|| panic!("the probe never printed: {err}"))
        .split_whitespace()
        .take(KEYS.len())
        .map(|v| v.parse().unwrap())
        .collect();
    assert_eq!(
        rendered, played,
        "one ground for the capture and the playtest"
    );
}

// --- a camera that rides a loop (#2343) -------------------------------------

/// The fixture scene and its script, copied into a project of their own;
/// `without_up` drops the script's `set_camera_up` line, so the camera keeps
/// world +Y up as every script did before there was one.
fn loop_project(name: &str, without_up: bool) -> PathBuf {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/scenes");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_scripts_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::copy(
        fixtures.join("camera_up_loop.scene.toml"),
        dir.join("loop.scene.toml"),
    )
    .unwrap();
    let script = std::fs::read_to_string(fixtures.join("scripts/loop_chase.rhai")).unwrap();
    let script = if without_up {
        let kept: Vec<&str> = script
            .lines()
            .filter(|l| !l.trim_start().starts_with("set_camera_up("))
            .collect();
        assert!(kept.len() < script.lines().count(), "no set_camera_up line");
        kept.join("\n")
    } else {
        script
    };
    std::fs::write(dir.join("scripts/loop_chase.rhai"), script).unwrap();
    dir
}

/// The loop at `time` seconds, 96 x 72: `None` without a GPU.
fn loop_at(dir: &Path, time: &str) -> Option<image::RgbaImage> {
    let out = dir.join(format!("t{time}.png"));
    let o = std::process::Command::new(FLINT)
        .arg("render")
        .arg(dir.join("loop.scene.toml"))
        .arg("--schemas")
        .arg(schemas())
        .args([
            "--no-grid",
            "--scripts",
            "--strict-scripts",
            "--time",
            time,
            "--width",
            "96",
            "--height",
            "72",
        ])
        .arg("-o")
        .arg(&out)
        .output()
        .expect("run flint");
    if no_gpu(&o) {
        return None;
    }
    ok(&o);
    Some(image::open(&out).unwrap().to_rgba8())
}

/// How green the top and the bottom half of the picture are: green less
/// blue, a mean a pixel. The meadow is well above 0, the sky below it; the
/// half that holds the meadow reads 45 to 57 over the other's.
fn meadow_halves(image: &image::RgbaImage) -> (f64, f64) {
    let half = image.height() / 2;
    let (mut top, mut bottom) = ((0.0, 0u32), (0.0, 0u32));
    for (_, y, p) in image.enumerate_pixels() {
        let green = f64::from(p.0[1]) - f64::from(p.0[2]);
        let side = if y < half { &mut top } else { &mut bottom };
        side.0 += green;
        side.1 += 1;
    }
    (top.0 / f64::from(top.1), bottom.0 / f64::from(bottom.1))
}

/// The mean row of the craft's coral hull, 0 at the top of the picture:
/// red over green and blue, lit (213, 173, 156) or in shade (71, 36, 29);
/// sky, meadow, wings and stones are none of them.
fn craft_row(image: &image::RgbaImage) -> f64 {
    let rows: Vec<f64> = image
        .enumerate_pixels()
        .filter(|(_, _, p)| i32::from(p.0[0]) - i32::from(p.0[1].max(p.0[2])) > 15)
        .map(|(_, y, _)| f64::from(y))
        .collect();
    assert!(
        !rows.is_empty(),
        "no coral in the picture: the craft is out of view"
    );
    rows.iter().sum::<f64>() / rows.len() as f64
}

/// The issue's done-when: a script flies a body through a loop with the
/// camera behind it, and at the top of the loop (2 s, upside down) the
/// picture is upright relative to the body: the meadow overhead, the craft
/// below the middle as it was at the start. Without `set_camera_up` the
/// same script's camera keeps world up and the picture is the other way
/// round, which is what a script that never names an up still draws.
#[test]
fn a_camera_with_the_crafts_up_stays_upright_through_a_loop() {
    let with_up = loop_project("loop_with_up", false);
    let Some(start) = loop_at(&with_up, "0.25") else {
        return;
    };
    let (top, bottom) = meadow_halves(&start);
    assert!(
        bottom > top + 20.0,
        "level flight: the meadow below, sky above; top {top:.1}, bottom {bottom:.1}"
    );
    let middle = f64::from(start.height()) / 2.0;
    assert!(craft_row(&start) > middle, "the craft below the middle");

    let top_of_loop = loop_at(&with_up, "2").unwrap();
    let (top, bottom) = meadow_halves(&top_of_loop);
    assert!(
        top > bottom + 20.0,
        "upside down with the camera's up the craft's: the meadow overhead; \
         top {top:.1}, bottom {bottom:.1}"
    );
    assert!(
        craft_row(&top_of_loop) > middle,
        "the craft still the right way up on screen, below the middle"
    );

    let around = loop_at(&with_up, "4").unwrap();
    let (top, bottom) = meadow_halves(&around);
    assert!(
        bottom > top + 20.0,
        "a whole loop: level again; top {top:.1}, bottom {bottom:.1}"
    );

    let without = loop_project("loop_without_up", true);
    let world_up = loop_at(&without, "2").unwrap();
    let (top, bottom) = meadow_halves(&world_up);
    assert!(
        bottom > top + 20.0,
        "world up at the top of the loop: the picture turned over; \
         top {top:.1}, bottom {bottom:.1}"
    );
    assert!(
        craft_row(&world_up) < middle,
        "and the craft upside down above the middle"
    );
}
