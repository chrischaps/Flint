//! `flint render` draws a render feature the run's packages registered,
//! with no host code naming it (ADR 0141 section 11, #1736).
//!
//! This test is a launcher: `harness = false`, so its `main` is ours. Run
//! with `RENDER_FEATURE_GAME` set it is a game's `flint`, `flint_cli::run_with`
//! with one package that registers a render feature's maker (flint-render's
//! test swatch, a magenta square over the origin) on the command line's
//! points, as a package's CLI part does. Run plainly it renders one scene
//! with that `flint` and with the stock one, and the swatch is in the first
//! picture alone. (`RENDER_FEATURE_GAME` is a handshake with its own child,
//! not a user switch, so not `FLINT_`.)

use clap::{ArgMatches, Command};
use flint_cli::extension::CliExtension;
use std::path::{Path, PathBuf};
use std::process::Output;

const GAME: &str = "RENDER_FEATURE_GAME";
const FLINT: &str = env!("CARGO_BIN_EXE_flint");
const SIZE: u32 = 128;

/// A package with no command of its own: only its render half.
struct SwatchPackage;

impl CliExtension for SwatchPackage {
    fn commands(&self) -> Vec<Command> {
        Vec::new()
    }
    fn run(&mut self, _: &ArgMatches) -> anyhow::Result<()> {
        unreachable!("it has no command")
    }
    fn register(&self, points: &mut flint_package::cli::Points) {
        flint_package::render::RenderFeatures::add_to(
            points,
            "swatch",
            flint_render::feature_swatch::swatch,
        );
    }
}

fn main() {
    if std::env::var(GAME).is_ok() {
        let exit = flint_cli::run_with(vec![Box::new(SwatchPackage)]);
        std::process::exit(i32::from(exit != std::process::ExitCode::SUCCESS));
    }
    checks();
}

/// A dark floor under a sun, and nothing over the origin of its own.
const SCENE: &str = r#"
[scene]
name = "Swatch"

[entities.ground.transform]
position = [0, -0.1, 0]

[entities.ground.bounds]
min = [-6, 0, -6]
max = [6, 0.1, 6]

[entities.ground.material]
color = [0.3, 0.3, 0.3, 1.0]

[entities.sun.light]
type = "directional"
direction = [0.3, 1, 0.2]
intensity = 2.0
"#;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn render(flint: &Path, game: bool, scene: &Path, out: &Path, extra: &[&str]) -> Output {
    let mut command = std::process::Command::new(flint);
    if game {
        command.env(GAME, "1");
    }
    command
        .arg("render")
        .arg(scene)
        .arg("--schemas")
        .arg(repo().join("schemas"))
        .args(["--width", &SIZE.to_string()])
        .args(["--height", &SIZE.to_string()])
        .args(["--distance", "9", "--pitch", "35", "--yaw", "30"])
        .arg("--no-grid")
        .arg("-o")
        .arg(out)
        .args(extra)
        .env_remove("RUST_LOG")
        .output()
        .expect("run flint")
}

fn magenta(path: &Path) -> usize {
    let image = image::open(path).expect("the render").to_rgba8();
    flint_render::feature_swatch::magenta_pixels(image.as_raw())
}

fn checks() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("render_feature_cli");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let scene = dir.join("swatch.scene.toml");
    std::fs::write(&scene, SCENE).unwrap();

    let stock_out = dir.join("stock.png");
    let stock = render(Path::new(FLINT), false, &scene, &stock_out, &[]);
    let stderr = String::from_utf8_lossy(&stock.stderr);
    if !stock.status.success() && stderr.contains("headless render context") {
        eprintln!("no GPU adapter: skipped");
        return;
    }
    assert!(stock.status.success(), "stock flint render: {stderr}");

    let game_out = dir.join("game.png");
    let game = render(
        &std::env::current_exe().unwrap(),
        true,
        &scene,
        &game_out,
        &[],
    );
    assert!(
        game.status.success(),
        "the launcher's flint render: {}",
        String::from_utf8_lossy(&game.stderr)
    );

    let (with, without) = (magenta(&game_out), magenta(&stock_out));
    println!("magenta pixels: {with} with the swatch's package, {without} without");
    assert_eq!(without, 0, "the stock flint drew magenta");
    assert!(
        with > 200,
        "the registered feature drew {with} magenta pixels: flint render didn't make it"
    );

    // A feature's quality knob is a quality key (#1783): `swatch.shown`
    // reaches the swatch through --quality, which hides it
    let me = std::env::current_exe().unwrap();
    let off_out = dir.join("quality_off.png");
    let off = render(
        &me,
        true,
        &scene,
        &off_out,
        &["--quality", "swatch.shown=off"],
    );
    let off_err = String::from_utf8_lossy(&off.stderr);
    assert!(
        off.status.success(),
        "--quality swatch.shown=off: {off_err}"
    );
    let hidden = magenta(&off_out);
    println!("magenta pixels: {hidden} with --quality swatch.shown=off");
    assert_eq!(hidden, 0, "swatch.shown=off didn't reach the feature");
    assert!(
        String::from_utf8_lossy(&off.stdout).contains("swatch.shown=false"),
        "the quality line names the feature's key: {}",
        String::from_utf8_lossy(&off.stdout)
    );

    // An unknown feature key is refused, naming the ones this build has
    let nope = render(
        &me,
        true,
        &scene,
        &dir.join("nope.png"),
        &["--quality", "nope.x=1"],
    );
    let nope_err = String::from_utf8_lossy(&nope.stderr);
    println!("--quality nope.x=1: {}", nope_err.trim());
    assert!(!nope.status.success(), "nope.x=1 was taken");
    assert!(
        nope_err.contains("nope.x") && nope_err.contains("swatch.shown"),
        "the refusal names the key and the feature keys: {nope_err}"
    );
    // ...and the stock flint, with no feature, says there are none
    let bare = render(
        Path::new(FLINT),
        false,
        &scene,
        &dir.join("bare.png"),
        &["--quality", "swatch.shown=off"],
    );
    let bare_err = String::from_utf8_lossy(&bare.stderr);
    println!("stock --quality swatch.shown=off: {}", bare_err.trim());
    assert!(!bare.status.success() && bare_err.contains("no render feature here"));
    println!("render_feature_cli: ok");
}
