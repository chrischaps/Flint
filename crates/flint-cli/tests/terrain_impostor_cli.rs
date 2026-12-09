//! A scatter rule's impostors in `flint render` (#1892): the terrain
//! package's golden `terrain-forest` (its recipe copied into a game, the
//! pine beside it) drawn three ways. Its trees as cards alone (`impostor =
//! { mesh = false }`) look like its trees as meshes; the frame lists one
//! impostor draw of every tree and no tree entity; and a rule that hands
//! over at a distance keeps the near trees as meshes and the far ones as
//! cards. No GPU: skipped.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Output;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A game holding the golden's scene and recipe, its rule given
/// `impostor` (none when empty).
fn game(name: &str, impostor: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("terrain_impostor_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::copy(
        repo().join("tests/fixtures/scenes/models/pine.glb"),
        dir.join("models/pine.glb"),
    )
    .unwrap();
    let goldens = repo().join("packages/terrain/goldens/scenes");
    let mut recipe = std::fs::read_to_string(goldens.join("forest.terrain.toml"))
        .unwrap()
        .replace("../../../../tests/fixtures/scenes/models/pine.glb", "pine");
    if !impostor.is_empty() {
        // (the checkout's line endings, CRLF on Windows, are kept)
        recipe = recipe.replacen(
            "sink = 0.15",
            &format!("impostor = {impostor}\nsink = 0.15"),
            1,
        );
        assert!(recipe.contains("impostor ="), "the rule took the key");
    }
    std::fs::write(dir.join("forest.terrain.toml"), recipe).unwrap();
    std::fs::copy(
        goldens.join("forest.scene.toml"),
        dir.join("forest.scene.toml"),
    )
    .unwrap();
    dir
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// The game's frame at 320x180, and its description; `None` without a GPU.
fn render(dir: &Path, extra: &[&str]) -> Option<(image::RgbImage, Value)> {
    let png = dir.join("frame.png");
    let dump = dir.join("frame.json");
    let run = std::process::Command::new(FLINT)
        .current_dir(dir)
        .env("FLINT_PROCGEN_CACHE", "off")
        .arg("render")
        .arg("forest.scene.toml")
        .args(["--schemas", &repo().join("schemas").to_string_lossy()])
        .args(["--width", "320", "--height", "180", "--no-grid"])
        .args(extra)
        .arg("-o")
        .arg(&png)
        .arg("--frame-dump")
        .arg(&dump)
        .output()
        .expect("run flint");
    if !run.status.success() && stderr(&run).contains("headless render context") {
        eprintln!("no GPU adapter: skipped");
        return None;
    }
    assert!(run.status.success(), "{}", stderr(&run));
    let image = image::open(&png).unwrap().to_rgb8();
    let frame = serde_json::from_str(&std::fs::read_to_string(dump).unwrap()).unwrap();
    Some((image, frame))
}

fn scene_pass(frame: &Value) -> &Value {
    frame["passes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Scene")
        .expect("a scene pass")
}

/// The scene pass's draws of `kind`, as (instances, the draw).
fn draws_of<'a>(frame: &'a Value, kind: &str) -> Vec<&'a Value> {
    scene_pass(frame)["draws"]
        .as_array()
        .map(|d| d.iter().filter(|d| d["kind"] == kind).collect())
        .unwrap_or_default()
}

/// The mean of each pixel's largest channel difference, and the share of
/// pixels more than 48 levels apart.
fn difference(a: &image::RgbImage, b: &image::RgbImage) -> (f64, f64) {
    let mut sum = 0u64;
    let mut far = 0u64;
    for (p, q) in a.pixels().zip(b.pixels()) {
        let d = (0..3).map(|i| p[i].abs_diff(q[i])).max().unwrap() as u64;
        sum += d;
        far += (d > 48) as u64;
    }
    let n = (a.width() * a.height()) as f64;
    (sum as f64 / n, far as f64 / n)
}

/// The golden's 391 pines as cards alone draw the forest their meshes do:
/// within a few levels on average and a few pixels in a hundred past 48
/// (silhouettes a pixel apart; from 20 m a card's own shadow darkens it a
/// little, where a mesh lights each facet), where the bare slope differs
/// from it many times over. One impostor draw holds them all, and no tree is an entity.
#[test]
fn a_forest_of_cards_looks_like_its_meshes_and_is_one_draw() {
    let Some((meshes, meshed)) = render(&game("meshes", ""), &[]) else {
        return;
    };
    let (cards, carded) = render(&game("cards", "{ mesh = false }"), &[]).unwrap();
    let (bare, _) = render(
        &game("bare", ""),
        &["--set", "mountain.terrain.spec=missing.terrain.toml"],
    )
    .unwrap_or_else(|| unreachable!());
    let (mean, far) = difference(&meshes, &cards);
    let (bare_mean, bare_far) = difference(&meshes, &bare);
    assert!(
        mean < 6.0 && far < 0.04,
        "cards against meshes: mean {mean:.2}, {far:.4} past 48"
    );
    assert!(
        bare_mean > mean * 3.0 && bare_far > far * 3.0,
        "the trees are what the frame shows: bare {bare_mean:.2} / {bare_far:.4}, cards {mean:.2} / {far:.4}"
    );
    let drawn = draws_of(&carded, "Impostors");
    assert_eq!(drawn.len(), 1, "one draw a kind: {drawn:?}");
    assert_eq!(drawn[0]["instances"], 391);
    // Every tree a mesh in the other: drawn as the core's instanced copies
    assert!(draws_of(&meshed, "Impostors").is_empty());
    let models = |f: &Value| {
        scene_pass(f)["draws"].as_array().map_or(0, |d| {
            d.iter()
                .filter(|d| d["entity"].as_str().is_some_and(|e| e.contains("__pines_")))
                .count()
        })
    };
    assert!(models(&meshed) > 300, "{}", models(&meshed));
    assert_eq!(models(&carded), 0, "cards alone spawn no tree");
}

/// A rule that hands over at 80 m: the trees nearer than that are the
/// core's meshes, the frame lists the cards' draw of all of them, and the
/// picture is still the meshes' picture within the dither.
#[test]
fn a_handover_keeps_the_near_trees_meshes_and_draws_the_far_ones_as_cards() {
    let Some((meshes, _)) = render(&game("handover-meshes", ""), &[]) else {
        return;
    };
    let (mixed, frame) =
        render(&game("handover", "{ distance = 80.0, fade = 20.0 }"), &[]).unwrap();
    let drawn = draws_of(&frame, "Impostors");
    assert_eq!(drawn.len(), 1);
    assert_eq!(drawn[0]["instances"], 391);
    let near = scene_pass(&frame)["draws"].as_array().map_or(0, |d| {
        d.iter()
            .filter(|d| d["entity"].as_str().is_some_and(|e| e.contains("__pines_")))
            .count()
    });
    assert!(
        near > 0 && near < 391,
        "some trees are meshes from here: {near}"
    );
    let (mean, far) = difference(&meshes, &mixed);
    assert!(
        mean < 4.0 && far < 0.05,
        "handover against meshes: mean {mean:.2}, {far:.4} past 48"
    );
}

/// The cards drawn depth first and then lit at `Equal`, each tree culled on
/// the GPU (#1935), are the cards drawn and lit in one draw with no cull,
/// to the byte: the pre-pass changes no pixel's owner. With it a kind lists
/// its depth draw before its lit one.
#[test]
fn the_depth_prepass_and_the_gpu_cull_draw_the_one_draws_frame() {
    let dir = game("prepass", "{ mesh = false }");
    let Some((plain, one)) = render(
        &dir,
        &["--quality", "impostors.prepass=off,impostors.occlusion=off"],
    ) else {
        return;
    };
    let (culled, two) = render(&dir, &[]).unwrap();
    assert!(
        plain == culled,
        "the pre-pass moved pixels: {:?}",
        difference(&plain, &culled)
    );
    assert_eq!(draws_of(&one, "Impostor depth").len(), 0);
    assert_eq!(draws_of(&two, "Impostor depth").len(), 1);
    assert_eq!(draws_of(&two, "Impostors").len(), 1);
    assert_eq!(draws_of(&two, "Impostors")[0]["instances"], 391);
}
