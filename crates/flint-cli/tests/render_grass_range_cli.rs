//! Grass on a range's tiles (#1923), run on the real binary against the
//! meadow range fixture (`tests/fixtures/scenes/terrain/meadow_range.*`:
//! 128 m with `[grass]`, cut 2 x 2, the four tiles meeting at the origin
//! under the camera). The scene grows one grass field (ADR 0089), and over
//! a range's tiles it is the whole range's: so the four tiles draw the
//! frame the recipe drawn whole draws, with no line where they meet, and
//! each tile's grass is its own to turn off. Until #1923 the grass grew on
//! the first tile alone. The renders skip themselves on a machine without
//! a GPU.

use std::path::{Path, PathBuf};
use std::process::Output;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

const TILES: [&str; 4] = ["meadow_sw", "meadow_se", "meadow_nw", "meadow_ne"];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> PathBuf {
    repo().join(format!("tests/fixtures/scenes/terrain/{name}.scene.toml"))
}

fn out_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_grass_range_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `flint render <scene> <words> -o <out>`, with the fixtures' schemas,
/// saying what the grass grew.
fn render(scene: &Path, out: &Path, words: &[String]) -> Output {
    std::process::Command::new(FLINT)
        .env("RUST_LOG", "warn,flint_grass=info")
        .arg("render")
        .arg(scene)
        .args(["--schemas", "schemas", "--schemas", "schemas/examples"])
        .args(["--width", "480", "--height", "270", "--no-grid", "-o"])
        .arg(out)
        .args(words)
        .current_dir(repo())
        .output()
        .expect("run flint")
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// The render's log, or `None` (said) on a machine with no GPU adapter.
fn rendered(scene: &Path, out: &Path, words: &[String]) -> Option<String> {
    let o = render(scene, out, words);
    if !o.status.success() && stderr(&o).contains("headless render context") {
        eprintln!("no GPU adapter: skipped");
        return None;
    }
    assert!(o.status.success(), "flint failed: {}", stderr(&o));
    Some(stderr(&o))
}

/// `tile`'s grass turned off.
fn off(tile: &str) -> [String; 2] {
    [
        "--set".into(),
        format!("{tile}.terrain.grass.enabled=false"),
    ]
}

/// How many pixels of `a` and `b` differ by more than `levels` in a channel.
fn differing(a: &Path, b: &Path, levels: u8) -> usize {
    let (a, b) = (
        image::open(a).unwrap().into_rgb8(),
        image::open(b).unwrap().into_rgb8(),
    );
    a.pixels()
        .zip(b.pixels())
        .filter(|(p, q)| (0..3).any(|k| p[k].abs_diff(q[k]) > levels))
        .count()
}

/// The done-when: a 2 x 2 range with `[grass]` grows on all four tiles
/// with no seam. The tiles' frame is the whole range's within a level or
/// two (the terrain's own few pixels, #1922; measured 51 pixels, 1 level,
/// at 960 x 540), where the grass alone covers most of it; and each tile's
/// grass is in the frame: turning one tile's off changes it.
#[test]
fn a_ranges_four_tiles_grow_the_grass_the_range_drawn_whole_grows() {
    let dir = out_dir("four_tiles");
    let (tiles, whole, bare) = (
        dir.join("tiles.png"),
        dir.join("whole.png"),
        dir.join("bare.png"),
    );
    let tiled = fixture("meadow_range");
    let Some(log) = rendered(&tiled, &tiles, &[]) else {
        return;
    };
    assert!(log.contains("4 of its 4 tiles in and growing"), "{log}");
    rendered(&fixture("meadow_range_whole"), &whole, &[]).unwrap();
    let all_off: Vec<String> = TILES.iter().flat_map(|t| off(t)).collect();
    rendered(&tiled, &bare, &all_off).unwrap();

    let pixels = 480 * 270;
    let grass = differing(&tiles, &bare, 8);
    assert!(
        grass > pixels / 2,
        "the grass covers {grass} of {pixels} pixels: the fixture's camera should look across the field"
    );
    let seam = differing(&tiles, &whole, 2);
    assert!(
        seam <= pixels / 2000,
        "{seam} pixels of the tiles' frame are more than 2 levels from the whole range's"
    );

    for tile in TILES {
        let without = dir.join(format!("without_{tile}.png"));
        rendered(&tiled, &without, &off(tile)).unwrap();
        let its = differing(&tiles, &without, 8);
        assert!(
            its > pixels / 50,
            "{tile}'s grass is {its} pixels of the frame: it should grow there"
        );
        // And only its part goes: the others' grass is still drawn
        let rest = differing(&without, &bare, 8);
        assert!(
            rest > pixels / 10,
            "with {tile}'s grass off, the others' is {rest} pixels"
        );
    }
}

/// A streamed range (#1889): the bind lays only the tile the camera starts
/// in, and each tile that streams in after is written into the field as
/// it comes. `meadow_range_streamed`'s camera glides from deep in the
/// south-west tile to the corner by 2 s; at 3 s its frame is the whole
/// range's under the same camera at the same moment (measured 47 pixels,
/// 1 level, at 960 x 540).
#[test]
fn a_streamed_ranges_tiles_are_written_into_the_field_as_they_come_in() {
    let dir = out_dir("streamed");
    let (streamed, whole) = (dir.join("streamed.png"), dir.join("whole.png"));
    let at_three = ["--script-time".to_string(), "3".to_string()];
    let Some(log) = rendered(&fixture("meadow_range_streamed"), &streamed, &at_three) else {
        return;
    };
    assert!(
        log.contains("1 of its 4 tiles in and growing"),
        "the bind should lay the camera's tile alone: {log}"
    );
    let still = ["--time".to_string(), "3".to_string()];
    rendered(&fixture("meadow_range_whole"), &whole, &still).unwrap();
    let pixels = 480 * 270;
    let seam = differing(&streamed, &whole, 2);
    assert!(
        seam <= pixels / 2000,
        "{seam} pixels of the streamed frame are more than 2 levels from the whole range's"
    );
}
