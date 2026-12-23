//! `flint render`, every editor's `flint edit --render` still and living's
//! `flint gen --strip` draw a render feature the run's packages registered,
//! with no host code naming it (ADR 0141 section 11, #1736, #1785).
//!
//! This test is a launcher: `harness = false`, so its `main` is ours. Run
//! with `RENDER_FEATURE_GAME` set it is a game's `flint`, `flint_cli::run_with`
//! with one package that registers a render feature's maker (flint-render's
//! test swatch, a magenta square over the origin) on the command line's
//! points, as a package's CLI part does. Run plainly it draws each picture
//! with that `flint` and with the stock one, and the swatch is in the first
//! of each pair alone. (`RENDER_FEATURE_GAME` is a handshake with its own child,
//! not a user switch, so not `FLINT_`.)

use clap::{ArgMatches, Command};
use flint_cli::extension::CliExtension;
use std::ffi::{OsStr, OsString};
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

/// `flint <args> <out>`, the launcher's (`game`) or the stock one.
fn run(game: bool, args: &[OsString], out: &Path) -> Output {
    let flint = if game {
        std::env::current_exe().unwrap()
    } else {
        PathBuf::from(FLINT)
    };
    let mut command = std::process::Command::new(flint);
    if game {
        command.env(GAME, "1");
    }
    command
        .current_dir(repo())
        .args(args)
        .arg(out)
        .env_remove("RUST_LOG")
        .output()
        .expect("run flint")
}

fn words(head: &[&OsStr], tail: &[&str]) -> Vec<OsString> {
    head.iter()
        .map(|w| w.to_os_string())
        .chain(tail.iter().map(OsString::from))
        .collect()
}

/// The camera every picture is drawn from, above the origin.
const ABOVE: [&str; 7] = [
    "--distance",
    "9",
    "--pitch",
    "35",
    "--yaw",
    "30",
    "--no-grid",
];

/// `flint render <scene>`, with `extra` flags before its `-o`.
fn render_args(scene: &Path, extra: &[&str]) -> Vec<OsString> {
    let size = SIZE.to_string();
    let schemas = repo().join("schemas");
    let mut tail = vec!["--width", &size, "--height", &size];
    tail.extend(ABOVE);
    tail.extend(extra);
    tail.push("-o");
    words(
        &[
            "render".as_ref(),
            scene.as_os_str(),
            "--schemas".as_ref(),
            schemas.as_os_str(),
        ],
        &tail,
    )
}

/// `flint edit <file> --render`: an editor's still (#1785), through the
/// editors' host, with `extra` camera words.
fn edit_args(file: &Path, extra: &[&'static str]) -> Vec<OsString> {
    let size = SIZE.to_string();
    let mut tail = vec!["--width", &size, "--height", &size];
    tail.extend(ABOVE);
    tail.extend(extra);
    tail.push("--render");
    words(&["edit".as_ref(), file.as_os_str()], &tail)
}

/// `flint gen <spec> --strip`: living's strip, one cell at the still's
/// size, which builds its own renderer.
fn strip_args(spec: &Path) -> Vec<OsString> {
    let size = SIZE.to_string();
    let tail = [
        "--strip",
        "--frames",
        "1",
        "--columns",
        "1",
        "--cell-size",
        &size,
        "-o",
    ];
    words(&["gen".as_ref(), spec.as_os_str()], &tail)
}

/// The magenta of the launcher's picture of `args` and of the stock
/// `flint`'s; `None` when this machine has no GPU.
fn pair(name: &str, dir: &Path, args: &[OsString]) -> Option<(usize, usize)> {
    let file = name.replace(' ', "-");
    let stock_out = dir.join(format!("{file}-stock.png"));
    let stock = run(false, args, &stock_out);
    let stderr = String::from_utf8_lossy(&stock.stderr);
    if !stock.status.success() && stderr.contains("headless render context") {
        return None;
    }
    assert!(stock.status.success(), "stock flint, {name}: {stderr}");
    let game_out = dir.join(format!("{file}-game.png"));
    let game = run(true, args, &game_out);
    assert!(
        game.status.success(),
        "the launcher's flint, {name}: {}",
        String::from_utf8_lossy(&game.stderr)
    );
    Some((magenta(&game_out), magenta(&stock_out)))
}

/// Enough of the swatch to be it, round whatever an editor draws over the
/// origin.
const MIN_MAGENTA: usize = 100;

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

    let fixtures = repo().join("tests/fixtures/scenes");
    let pictures: Vec<(&str, Vec<OsString>)> = vec![
        ("render", render_args(&scene, &[])),
        // Every editor (#1785): the scene viewer, the model previewer and
        // the packages' own, none of which names the swatch
        ("edit scene", edit_args(&scene, &[])),
        (
            "edit model",
            edit_args(&fixtures.join("models/barrel.glb"), &[]),
        ),
        (
            "edit particles",
            edit_args(
                &repo().join("packages/particles/goldens/scenes/particles/campfire.particles.toml"),
                &[],
            ),
        ),
        (
            "edit procgen",
            edit_args(
                &fixtures.join("woozy_grove/specs/grove_oak.procgen.toml"),
                &[],
            ),
        ),
        (
            // The editor frames the terrain's middle: look at the origin
            "edit terrain",
            edit_args(&dir.join("new.terrain.toml"), &["--target", "0,0,0"]),
        ),
        (
            "gen strip",
            strip_args(&fixtures.join("woozy_grove/specs/grove_oak.procgen.toml")),
        ),
    ];
    let mut failed = Vec::new();
    for (name, args) in &pictures {
        let Some((with, without)) = pair(name, &dir, args) else {
            eprintln!("no GPU adapter: skipped");
            return;
        };
        println!("{name}: {with} magenta pixels with the swatch's package, {without} without");
        if without != 0 {
            failed.push(format!(
                "{name}: the stock flint drew {without} magenta pixels"
            ));
        }
        if with < MIN_MAGENTA {
            failed.push(format!(
                "{name}: the registered feature drew {with} magenta pixels: its renderer didn't make it"
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));

    // A feature's quality knob is a quality key (#1783): `swatch.shown`
    // reaches the swatch through --quality, which hides it
    let off_out = dir.join("quality_off.png");
    let off = run(
        true,
        &render_args(&scene, &["--quality", "swatch.shown=off"]),
        &off_out,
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
    let nope = run(
        true,
        &render_args(&scene, &["--quality", "nope.x=1"]),
        &dir.join("nope.png"),
    );
    let nope_err = String::from_utf8_lossy(&nope.stderr);
    println!("--quality nope.x=1: {}", nope_err.trim());
    assert!(!nope.status.success(), "nope.x=1 was taken");
    assert!(
        nope_err.contains("nope.x") && nope_err.contains("swatch.shown"),
        "the refusal names the key and the feature keys: {nope_err}"
    );
    // ...and the stock flint, without the swatch, refuses its key. Its own
    // features' keys may be listed (the terrain's impostors since #2218's
    // time), or none said to be there; the swatch's is never among them
    let bare = run(
        false,
        &render_args(&scene, &["--quality", "swatch.shown=off"]),
        &dir.join("bare.png"),
    );
    let bare_err = String::from_utf8_lossy(&bare.stderr);
    println!("stock --quality swatch.shown=off: {}", bare_err.trim());
    assert!(!bare.status.success(), "the stock flint took swatch.shown");
    let listed = bare_err
        .split_once("(feature keys:")
        .map_or("", |(_, keys)| keys);
    assert!(
        bare_err.contains("no render feature here")
            || (bare_err.contains("unknown feature quality key `swatch.shown`")
                && !listed.contains("swatch")),
        "{bare_err}"
    );
    println!("render_feature_cli: ok");
}
