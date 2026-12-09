//! The grass's look from the command line (#1788), run on the real binary
//! against the frozen `terrain_grass` fixture: a preset is its bundle of
//! keys and nothing more, each preset draws a field of its own, the style
//! keys reach the frame, and grass that casts no shadow is drawn into no
//! shadow cascade. The renders skip themselves on a machine without a GPU.

use flint_grass::config::{GrassPreset, GrassValue};
use std::path::{Path, PathBuf};
use std::process::Output;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");
const GRASS: &str = "ground.terrain.grass";

/// The grass keys the fixture's terrain writes itself, which win over a
/// preset's: a preset is where a field starts, never a lock.
const THE_SCENE_WRITES: &[&str] = &[
    "density",
    "max_distance",
    "fade_start",
    "blade_height",
    "density_threshold",
];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture() -> PathBuf {
    repo().join("tests/fixtures/scenes/terrain_grass.scene.toml")
}

fn out_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_grass_style_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `flint render <fixture> <words> -o <out>`, small, with the fixtures' schemas.
fn render(out: &Path, words: &[String]) -> Output {
    std::process::Command::new(FLINT)
        .arg("render")
        .arg(fixture())
        .args(["--schemas", "schemas", "--schemas", "schemas/examples"])
        .args(["--width", "320", "--height", "180", "--no-grid", "-o"])
        .arg(out)
        .args(words)
        .current_dir(repo())
        .output()
        .expect("run flint")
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

fn ok(o: &Output) {
    assert!(o.status.success(), "flint failed: {}", stderr(o));
}

fn set(key: &str, value: &str) -> [String; 2] {
    ["--set".to_string(), format!("{GRASS}.{key}={value}")]
}

fn written(value: &GrassValue) -> String {
    match value {
        GrassValue::F32(v) => v.to_string(),
        GrassValue::U32(v) => v.to_string(),
        GrassValue::Bool(v) => v.to_string(),
        GrassValue::Vec3([x, y, z]) => format!("{x},{y},{z}"),
    }
}

/// Pixels of `a` and `b` (one size) that differ at all.
fn differing(a: &Path, b: &Path) -> usize {
    let (a, b) = (
        image::open(a).unwrap().into_rgb8(),
        image::open(b).unwrap().into_rgb8(),
    );
    a.pixels().zip(b.pixels()).filter(|(p, q)| p != q).count()
}

/// `grass.preset = "toon"` draws, byte for byte, what writing each of
/// toon's keys draws; and every preset draws a field unlike the others',
/// so the one key runs the grass from natural to toon.
#[test]
fn a_preset_draws_what_its_keys_written_out_draw() {
    let dir = out_dir("presets");
    let mut drawn = Vec::new();
    for preset in GrassPreset::ALL {
        let by_name = dir.join(format!("{}.png", preset.name()));
        let o = render(&by_name, &set("preset", preset.name()));
        if no_gpu(&o) {
            return;
        }
        ok(&o);

        let keys: Vec<String> = preset
            .keys()
            .iter()
            .filter(|(key, _)| !THE_SCENE_WRITES.contains(key))
            .flat_map(|(key, value)| set(key, &written(value)))
            .collect();
        let by_keys = dir.join(format!("{}-keys.png", preset.name()));
        ok(&render(&by_keys, &keys));
        assert_eq!(
            std::fs::read(&by_name).unwrap(),
            std::fs::read(&by_keys).unwrap(),
            "{}: the preset and its keys draw different fields",
            preset.name()
        );
        drawn.push((preset.name(), by_name));
    }
    for (i, (name, picture)) in drawn.iter().enumerate() {
        for (other, theirs) in &drawn[i + 1..] {
            let moved = differing(picture, theirs);
            assert!(
                moved > 320 * 180 / 20,
                "{name} and {other} differ in only {moved} pixels"
            );
        }
    }
}

/// A key written beside a preset wins over it, whichever comes first on
/// the line: the preset is laid, then the keys.
#[test]
fn a_key_beside_a_preset_wins_whatever_the_order() {
    let dir = out_dir("order");
    let (first, last) = (dir.join("first.png"), dir.join("last.png"));
    let preset = set("preset", "toon");
    let bands = set("color_bands", "0");
    let o = render(&first, &[preset.clone(), bands.clone()].concat());
    if no_gpu(&o) {
        return;
    }
    ok(&o);
    ok(&render(&last, &[bands, preset.clone()].concat()));
    assert_eq!(
        std::fs::read(&first).unwrap(),
        std::fs::read(&last).unwrap()
    );
    // ...and it is not the toon field with its bands
    let toon = dir.join("toon.png");
    ok(&render(&toon, &preset));
    assert!(differing(&first, &toon) > 500);
}

/// The names of the shadow layers the frame's description says the grass
/// was drawn into.
fn shadow_layers_with_grass(dump: &Path) -> Vec<String> {
    let frame: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dump).unwrap()).unwrap();
    let mut layers = Vec::new();
    fn walk(pass: &serde_json::Value, layers: &mut Vec<String>) {
        let name = pass["name"].as_str().unwrap_or_default();
        let also = pass["also"].as_array().cloned().unwrap_or_default();
        if name.starts_with("Shadow") && also.iter().any(|a| a == "Grass") {
            layers.push(name.to_string());
        }
        for inner in pass["passes"].as_array().into_iter().flatten() {
            walk(inner, layers);
        }
    }
    for pass in frame["passes"].as_array().unwrap() {
        walk(pass, &mut layers);
    }
    layers
}

/// Grass casts shadows out to `shadow_distance` from the camera: into the
/// nearest cascade, and the next only when its shadows reach past the
/// first. At 0 it is drawn into none, and its shadows leave the picture.
#[test]
fn grass_casts_into_only_the_cascades_its_shadows_reach() {
    let dir = out_dir("shadows");
    let layers = |name: &str, distance: &str| -> Option<(Vec<String>, PathBuf)> {
        let (picture, dump) = (
            dir.join(format!("{name}.png")),
            dir.join(format!("{name}.json")),
        );
        let mut words = set("shadow_distance", distance).to_vec();
        words.extend(["--frame-dump".to_string(), dump.display().to_string()]);
        let o = render(&picture, &words);
        if no_gpu(&o) {
            return None;
        }
        ok(&o);
        Some((shadow_layers_with_grass(&dump), picture))
    };
    let Some((far, casting)) = layers("far", "200") else {
        return;
    };
    assert_eq!(far.len(), 2, "{far:?}");
    let (near, _) = layers("near", "1").unwrap();
    assert_eq!(near.len(), 1, "{near:?}");
    assert_eq!(near[0], far[0]);
    let (none, plain) = layers("none", "0").unwrap();
    assert!(none.is_empty(), "{none:?}");
    assert!(
        differing(&casting, &plain) > 200,
        "the grass's shadows change nothing"
    );
}

/// Rec. 709 luma of each pixel of `picture`, 0..255.
fn lumas(picture: &Path) -> Vec<f64> {
    image::open(picture)
        .unwrap()
        .into_rgb8()
        .pixels()
        .map(|p| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64)
        .collect()
}

/// `--set sun.light.direction=<x,y,z>`: the way to the sun.
fn sun(toward: &str) -> [String; 2] {
    ["--set".to_string(), format!("sun.light.direction={toward}")]
}

/// The sun lights the side of a blade that faces it (#1387): `direction`
/// points toward the light, and the grass reads it so. Lit as its ground
/// (`soft_shading` 1, no glow, no sheen), the field is bright under a sun
/// overhead and only ambient under one below the ground; with the old
/// `-direction` it was the other way round.
#[test]
fn the_sun_lights_the_side_of_a_blade_that_faces_it() {
    let dir = out_dir("sun_side");
    let only_its_face = [
        set("soft_shading", "1"),
        set("translucency", "0"),
        set("gloss", "0"),
    ]
    .concat();
    let field = |name: &str, toward: &str, grass: bool| -> Option<PathBuf> {
        let picture = dir.join(format!("{name}.png"));
        let mut words = only_its_face.clone();
        words.extend(sun(toward));
        words.extend(set("enabled", if grass { "true" } else { "false" }));
        let o = render(&picture, &words);
        if no_gpu(&o) {
            return None;
        }
        ok(&o);
        Some(picture)
    };
    let Some(above) = field("above", "0,1,0", true) else {
        return;
    };
    let below = field("below", "0,-1,0", true).unwrap();
    let bare = field("bare", "0,1,0", false).unwrap();

    // The grass is where the field with it and the ground without it differ
    let (above, below, bare) = (lumas(&above), lumas(&below), lumas(&bare));
    let blades: Vec<usize> = (0..above.len()).filter(|&i| above[i] != bare[i]).collect();
    assert!(
        blades.len() > above.len() / 10,
        "{} grass pixels",
        blades.len()
    );
    let mean = |l: &[f64]| blades.iter().map(|&i| l[i]).sum::<f64>() / blades.len() as f64;
    let (lit, unlit) = (mean(&above), mean(&below));
    assert!(
        lit > unlit * 2.0 + 10.0,
        "grass under a sun overhead reads {lit:.1}, under one below the ground {unlit:.1}"
    );
}

/// Backlit tips glow with the sun in front of the camera, not behind it
/// (#1387): `translucency` brightens a field the camera sees against a low
/// sun, and does nothing to one the sun lights from over the camera's
/// shoulder. The fixture's camera looks down -z.
#[test]
fn blades_glow_with_the_sun_in_front_of_the_camera() {
    let dir = out_dir("backlight");
    // How much brighter, in mean luma, `translucency` 1 draws the frame
    // than 0 with the sun toward `toward`
    let glow = |name: &str, toward: &str| -> Option<f64> {
        let mut mean = [0.0; 2];
        for (i, amount) in ["0", "1"].iter().enumerate() {
            let picture = dir.join(format!("{name}-{amount}.png"));
            let mut words = [set("gloss", "0"), set("translucency", amount)].concat();
            words.extend(sun(toward));
            let o = render(&picture, &words);
            if no_gpu(&o) {
                return None;
            }
            ok(&o);
            let l = lumas(&picture);
            mean[i] = l.iter().sum::<f64>() / l.len() as f64;
        }
        Some(mean[1] - mean[0])
    };
    let Some(in_front) = glow("in_front", "-0.35,0.3,-0.89") else {
        return;
    };
    let behind = glow("behind", "0.35,0.3,0.89").unwrap();
    assert!(
        in_front > 1.0 && in_front > behind * 5.0,
        "translucency brightens the frame by {in_front:.2} with the sun in front of the camera, \
         {behind:.2} with it behind"
    );
}
