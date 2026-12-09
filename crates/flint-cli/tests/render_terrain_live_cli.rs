//! A script's change to a terrain's grass, material and layer surfaces
//! reaches the frame (#1698, #1856). Until then the bind read them once: `set_field` on `grass.*`
//! was stored and drawn nowhere. Each test renders a small meadow with
//! `--scripts`, once with a script changing a field at run time and once
//! with the scene already saying what the script set, and holds the two to
//! the same bytes (or, for a colour, to the colour in the frame). Skips
//! without a GPU.

use std::path::{Path, PathBuf};
use std::process::Output;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");
const WIDTH: u32 = 96;
const HEIGHT: u32 = 64;

/// A meadow: a gentle 32 m slope, grass painted everywhere (the splat
/// map's R is layer 0, the grass layer), under a low sun.
fn scene(grass_enabled: bool, tile: f32, roughness: f32, script: Option<&str>) -> String {
    let director = match script {
        Some(s) => format!("[entities.director.script]\nsource = \"{s}.rhai\"\n"),
        None => String::new(),
    };
    format!(
        r#"
[scene]
name = "Live Meadow"

[camera]
position = [0.0, 3.0, 7.0]
target = [0.0, 0.0, 0.0]
fov = 55.0

[environment]
default_lights = false

[entities.sun.light]
type = "directional"
direction = [0.4, 0.8, 0.3]
color = [1.0, 0.95, 0.85]
intensity = 3.0

[entities.island.transform]
position = [-16.0, -1.0, -16.0]
[entities.island.terrain]
heightmap = "height.png"
splat_map = "splat.png"
layer0_texture = "ground.png"
layer1_texture = "ground.png"
layer2_texture = "ground.png"
layer3_texture = "ground.png"
width = 32.0
depth = 32.0
height_scale = 2.0
chunk_resolution = 16
texture_tile = {tile:?}
roughness = {roughness:?}
"grass.enabled" = {grass_enabled}
"grass.density" = 60.0
"grass.max_distance" = 30.0
"grass.fade_start" = 25.0
"grass.blade_height" = 0.6
"grass.wind_strength" = 0.1

{director}"#
    )
}

/// `scene` over the chute's splat map (#1856: layer 1 down the middle),
/// its terrain also saying `keys`.
fn chute(scene: String, keys: &str) -> String {
    scene
        .replace("splat_map = \"splat.png\"", "splat_map = \"chute.png\"")
        .replace("\"grass.enabled\"", &format!("{keys}\n\"grass.enabled\""))
}

/// The scripts: each sets a field on the terrain every frame (or, for the
/// ice, starts a tween once).
const SCRIPTS: &[(&str, &str)] = &[
    (
        "red",
        r#"fn on_update() {
    let island = get_entity("island");
    set_field(island, "terrain", "grass.color_tip", [1.0, 0.05, 0.05]);
    set_field(island, "terrain", "grass.color_base", [0.8, 0.02, 0.02]);
}"#,
    ),
    (
        "off",
        r#"fn on_update() { set_field(get_entity("island"), "terrain", "grass.enabled", false); }"#,
    ),
    (
        "on",
        r#"fn on_update() { set_field(get_entity("island"), "terrain", "grass.enabled", true); }"#,
    ),
    (
        "ice",
        r#"fn on_init() {
    tween(get_entity("island"), "terrain.layer1_roughness", 0.15, 2.0, "linear");
}"#,
    ),
    (
        "glaze",
        r#"fn on_update() { set_field(get_entity("island"), "terrain", "layer1_roughness", 0.15); }"#,
    ),
    (
        "flat",
        r#"fn on_update() { set_field(get_entity("island"), "terrain", "layer1_triplanar", false); }"#,
    ),
    (
        "material",
        r#"fn on_update() {
    let island = get_entity("island");
    set_field(island, "terrain", "texture_tile", 3.0);
    set_field(island, "terrain", "roughness", 0.3);
}"#,
    ),
];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A project of its own: the maps, a striped ground texture (so a tile
/// change shows) and the scripts.
fn project(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_terrain_live_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    image::GrayImage::from_fn(33, 33, |x, _| image::Luma([96 + x as u8 * 2]))
        .save(dir.join("height.png"))
        .unwrap();
    image::RgbaImage::from_pixel(33, 33, image::Rgba([255, 0, 0, 0]))
        .save(dir.join("splat.png"))
        .unwrap();
    // Layer 1 (G) down the middle, layer 0 either side: ice between powder
    image::RgbaImage::from_fn(33, 33, |x, _| match x {
        11..=21 => image::Rgba([0, 255, 0, 0]),
        _ => image::Rgba([255, 0, 0, 0]),
    })
    .save(dir.join("chute.png"))
    .unwrap();
    image::RgbaImage::from_fn(16, 16, |x, y| {
        let v = if (x / 4 + y / 4) % 2 == 0 { 200 } else { 60 };
        image::Rgba([v, v, v, 255])
    })
    .save(dir.join("ground.png"))
    .unwrap();
    for (name, text) in SCRIPTS {
        std::fs::write(dir.join(format!("scripts/{name}.rhai")), text).unwrap();
    }
    dir
}

/// Render `scene` at half a second of its scripts' time.
fn render(dir: &Path, name: &str, scene: &str) -> (Output, PathBuf) {
    render_at(dir, name, scene, 0.5)
}

/// Render `scene` at `time` seconds of its scripts' time.
fn render_at(dir: &Path, name: &str, scene: &str, time: f64) -> (Output, PathBuf) {
    render_with(dir, name, scene, time, &[])
}

/// [`render_at`] with `extra` flags.
fn render_with(
    dir: &Path,
    name: &str,
    scene: &str,
    time: f64,
    extra: &[&std::ffi::OsStr],
) -> (Output, PathBuf) {
    let path = dir.join(format!("{name}.scene.toml"));
    std::fs::write(&path, scene).unwrap();
    let out = dir.join(format!("{name}.png"));
    let run = std::process::Command::new(FLINT)
        .arg("render")
        .arg(&path)
        .arg("--schemas")
        .arg(repo().join("schemas"))
        .arg("--schemas")
        .arg(repo().join("packages/terrain/schemas"))
        .args(["--width", &WIDTH.to_string()])
        .args(["--height", &HEIGHT.to_string()])
        .args(["--scripts", "--time", &time.to_string(), "--no-grid"])
        .args(extra)
        .arg("-o")
        .arg(&out)
        .output()
        .expect("run flint");
    (run, out)
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn no_gpu(o: &Output) -> bool {
    let missing = !o.status.success() && stderr(o).contains("headless render context");
    if missing {
        eprintln!("no GPU adapter: skipped");
    }
    missing
}

/// Render, or `None` without a GPU; a failed render fails the test.
fn drawn(dir: &Path, name: &str, scene: &str) -> Option<image::RgbaImage> {
    drawn_at(dir, name, scene, 0.5)
}

/// [`drawn`] at `time` seconds.
fn drawn_at(dir: &Path, name: &str, scene: &str, time: f64) -> Option<image::RgbaImage> {
    let (run, out) = render_at(dir, name, scene, time);
    if no_gpu(&run) {
        return None;
    }
    assert!(run.status.success(), "{name}: {}", stderr(&run));
    assert!(
        !stderr(&run).contains("script error"),
        "{name}: {}",
        stderr(&run)
    );
    Some(image::open(out).unwrap().to_rgba8())
}

/// The pipelines the terrain's draws in the scene pass went through (its
/// frame dump's), with the frame; `None` without a GPU. `terrain` is
/// `fs_main`, `terrain layered` `fs_layered` (#1823).
fn drawn_through(dir: &Path, name: &str, scene: &str) -> Option<(Vec<String>, image::RgbaImage)> {
    let dump = dir.join(format!("{name}.frame.json"));
    let flags = [std::ffi::OsStr::new("--frame-dump"), dump.as_os_str()];
    let (run, out) = render_with(dir, name, scene, 0.5, &flags);
    if no_gpu(&run) {
        return None;
    }
    assert!(run.status.success(), "{name}: {}", stderr(&run));
    let frame: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dump).unwrap()).unwrap();
    let scene_pass = frame["passes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Scene")
        .expect("a scene pass");
    let mut pipelines: Vec<String> = scene_pass["draws"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"] == "Terrain")
        .map(|d| d["pipeline"].as_str().unwrap().to_string())
        .collect();
    pipelines.dedup();
    Some((pipelines, image::open(out).unwrap().to_rgba8()))
}

/// How many pixels are plainly red: red over both others by 40 levels.
fn red_pixels(image: &image::RgbaImage) -> usize {
    image
        .pixels()
        .filter(|p| {
            let [r, g, b, _] = p.0;
            i32::from(r) > i32::from(g) + 40 && i32::from(r) > i32::from(b) + 40
        })
        .count()
}

fn differing(a: &image::RgbaImage, b: &image::RgbaImage) -> usize {
    a.pixels().zip(b.pixels()).filter(|(x, y)| x != y).count()
}

#[test]
fn a_scripts_grass_colour_is_in_the_frame() {
    let dir = project("colour");
    let Some(plain) = drawn(&dir, "plain", &scene(true, 6.0, 0.85, None)) else {
        return;
    };
    let red = drawn(&dir, "red", &scene(true, 6.0, 0.85, Some("red"))).unwrap();
    let area = (WIDTH * HEIGHT) as usize;
    assert_eq!(red_pixels(&plain), 0, "the meadow starts green");
    let reds = red_pixels(&red);
    assert!(
        reds > area / 5,
        "the script's red grass covers {reds} of {area} pixels"
    );
}

#[test]
fn a_script_turns_the_grass_off_as_a_scene_without_it_draws() {
    let dir = project("off");
    let Some(without) = drawn(&dir, "without", &scene(false, 6.0, 0.85, None)) else {
        return;
    };
    let with = drawn(&dir, "with", &scene(true, 6.0, 0.85, None)).unwrap();
    let off = drawn(&dir, "off", &scene(true, 6.0, 0.85, Some("off"))).unwrap();
    assert!(
        differing(&with, &without) > (WIDTH * HEIGHT) as usize / 5,
        "the grass is in the frame"
    );
    assert_eq!(differing(&off, &without), 0, "the script's off is no grass");
}

#[test]
fn a_script_grows_grass_a_scene_loaded_without_as_a_scene_with_it_draws() {
    let dir = project("on");
    let Some(with) = drawn(&dir, "with", &scene(true, 6.0, 0.85, None)) else {
        return;
    };
    let on = drawn(&dir, "on", &scene(false, 6.0, 0.85, Some("on"))).unwrap();
    assert_eq!(
        differing(&on, &with),
        0,
        "grown at run time, drawn as bound"
    );
}

#[test]
fn a_scripts_material_is_drawn_as_the_scene_saying_it() {
    let dir = project("material");
    let Some(authored) = drawn(&dir, "authored", &scene(false, 3.0, 0.3, None)) else {
        return;
    };
    let before = drawn(&dir, "before", &scene(false, 6.0, 0.85, None)).unwrap();
    let scripted = drawn(&dir, "scripted", &scene(false, 6.0, 0.85, Some("material"))).unwrap();
    assert!(differing(&authored, &before) > 0, "the tile shows");
    assert_eq!(differing(&scripted, &authored), 0);
}

/// The ice glazes over: a tween of layer 1's roughness from 0.8 to 0.15
/// over 2 s draws, at each moment, the bytes a scene saying the value it
/// has eased to then draws (#1856). Until then a layer's roughness was read
/// at the load alone.
#[test]
fn a_tween_of_a_layers_roughness_draws_as_the_scene_saying_each_value() {
    let dir = project("ice");
    let at = |roughness: f64| {
        chute(
            scene(false, 6.0, 0.85, None),
            &format!("layer1_roughness = {roughness:?}"),
        )
    };
    let Some(matt) = drawn(&dir, "matt", &at(0.8)) else {
        return;
    };
    let glazed = drawn(&dir, "glazed", &at(0.15)).unwrap();
    assert!(differing(&matt, &glazed) > 0, "the ice's roughness shows");
    let tweened = chute(
        scene(false, 6.0, 0.85, Some("ice")),
        "layer1_roughness = 0.8",
    );
    for time in [0.5, 1.0, 1.5, 2.5] {
        let frame = drawn_at(&dir, &format!("tweened-{time}"), &tweened, time).unwrap();
        let eased = 0.8 + (0.15 - 0.8) * (time / 2.0_f64).min(1.0);
        let authored = drawn(&dir, &format!("authored-{time}"), &at(eased)).unwrap();
        assert_eq!(
            differing(&frame, &authored),
            0,
            "at {time} s the ice is the scene saying roughness {eased}"
        );
    }
}

/// A plain terrain made layered at run time (#1856): the first
/// `layerN_roughness` a script gives it switches it to the layered shader
/// that frame, drawn as the scene that said it at load.
#[test]
fn a_script_layering_a_plain_terrain_draws_as_the_scene_saying_it() {
    let dir = project("glaze");
    let Some(plain) = drawn(&dir, "plain", &chute(scene(false, 6.0, 0.85, None), "")) else {
        return;
    };
    let authored = drawn(
        &dir,
        "authored",
        &chute(scene(false, 6.0, 0.85, None), "layer1_roughness = 0.15"),
    )
    .unwrap();
    let (through, scripted) = drawn_through(
        &dir,
        "scripted",
        &chute(scene(false, 6.0, 0.85, Some("glaze")), ""),
    )
    .unwrap();
    assert!(differing(&plain, &authored) > 0, "the glaze shows");
    assert_eq!(through, ["terrain layered"], "switched to fs_layered");
    assert_eq!(differing(&scripted, &authored), 0);
}

/// And back: a script turning a terrain's one surface plain again draws it
/// through the plain shader, byte for byte the scene that never had one. A
/// triplanar layer on gentle ground draws the planar one's pixels (its top
/// plane is the planar one), so the frame dump says which shader drew.
#[test]
fn a_script_making_every_surface_plain_draws_as_a_plain_scene() {
    let dir = project("flat");
    let Some((plain_through, plain)) =
        drawn_through(&dir, "plain", &chute(scene(false, 6.0, 0.85, None), ""))
    else {
        return;
    };
    let triplanar = chute(scene(false, 6.0, 0.85, None), "layer1_triplanar = true");
    let (layered_through, _) = drawn_through(&dir, "triplanar", &triplanar).unwrap();
    let (scripted_through, scripted) = drawn_through(
        &dir,
        "scripted",
        &chute(
            scene(false, 6.0, 0.85, Some("flat")),
            "layer1_triplanar = true",
        ),
    )
    .unwrap();
    assert_eq!(plain_through, ["terrain"], "no surface: fs_main");
    assert_eq!(layered_through, ["terrain layered"]);
    assert_eq!(scripted_through, ["terrain"], "plain again: fs_main");
    assert_eq!(differing(&scripted, &plain), 0);
}
