//! The `environment` module (#2317): what `set_water` and `set_ambient`
//! ask of the game, and what `get_water` and `get_ambient` read back.

use crate::context::{SceneEnvironment, ScriptCommand};
use crate::engine::ScriptEngine;
use flint_scene::Water;

/// `src`'s value, and the commands it queued, or the script error.
fn run(env: SceneEnvironment, src: &str) -> Result<(rhai::Dynamic, Vec<ScriptCommand>), String> {
    let engine = ScriptEngine::new();
    crate::lock_or_recover(&engine.ctx).environment = env;
    let value = engine
        .rhai_engine()
        .eval::<rhai::Dynamic>(src)
        .map_err(|e| e.to_string())?;
    let commands = std::mem::take(&mut crate::lock_or_recover(&engine.ctx).commands);
    Ok((value, commands))
}

fn eval(env: SceneEnvironment, src: &str) -> rhai::Dynamic {
    run(env, src).unwrap_or_else(|e| panic!("{src}: {e}")).0
}

fn floats(v: &rhai::Dynamic) -> Vec<f64> {
    v.clone()
        .into_array()
        .unwrap()
        .iter()
        .map(|x| x.as_float().unwrap())
        .collect()
}

/// The diving scene's: what its `[environment]` says, two caustics keys
/// left to their defaults.
fn under_water() -> SceneEnvironment {
    let env: flint_scene::EnvironmentDef = toml::from_str(
        "water_absorption = [0.25, 0.0625, 0.03125]\n\
         water_surface = 10.0\n\
         caustics = 0.75\n\
         caustics_speed = 0.5\n\
         ambient_sky = [0.125, 0.25, 0.5]\n",
    )
    .unwrap();
    SceneEnvironment::of(Some(&env))
}

#[test]
fn get_water_reads_the_scenes_water_with_every_key_filled_in() {
    let w = eval(under_water(), "get_water()").cast::<rhai::Map>();
    assert_eq!(floats(&w["water_absorption"]), [0.25, 0.0625, 0.03125]);
    assert_eq!(w["water_surface"].as_float(), Ok(10.0));
    assert_eq!(w["caustics"].as_float(), Ok(0.75));
    assert_eq!(w["caustics_speed"].as_float(), Ok(0.5));
    // Left out of the scene: the defaults the renderer draws with
    assert_eq!(w["caustics_scale"].as_float(), Ok(2.5));
    assert_eq!(w["caustics_depth"].as_float(), Ok(12.0));
    assert_eq!(w.len(), 6);

    // A scene with no water reads none, and so does one with no
    // [environment] at all
    assert!(eval(SceneEnvironment::default(), "get_water()").is_unit());
    assert!(eval(SceneEnvironment::of(None), "get_water()").is_unit());
}

#[test]
fn set_water_is_read_back_at_once_and_asks_the_game_for_it() {
    let (v, commands) = run(
        SceneEnvironment::default(),
        "set_water(#{ water_absorption: [0.5, 0.25, 1], caustics: 1 }); get_water()",
    )
    .unwrap();
    let w = v.cast::<rhai::Map>();
    // Ints are numbers; no surface is left out of the map
    assert_eq!(floats(&w["water_absorption"]), [0.5, 0.25, 1.0]);
    assert!(!w.contains_key("water_surface"));
    assert_eq!(w["caustics"].as_float(), Ok(1.0));
    let asked = Water {
        absorption: [0.5, 0.25, 1.0],
        caustics: 1.0,
        ..Water::default()
    };
    assert!(
        matches!(commands.as_slice(), [ScriptCommand::SetWater { water }] if *water == asked),
        "{commands:?}"
    );

    // A map takes the scene file's keys alone, each left out its default:
    // what get_water gave, changed and handed back, is the same water
    let round = eval(
        under_water(),
        "let w = get_water(); w.caustics = 0.25; set_water(w); get_water()",
    )
    .cast::<rhai::Map>();
    assert_eq!(round["caustics"].as_float(), Ok(0.25));
    assert_eq!(round["water_surface"].as_float(), Ok(10.0));
    assert_eq!(round["caustics_speed"].as_float(), Ok(0.5));

    // A surface of () is water with none
    let w = eval(
        under_water(),
        "let w = get_water(); w.water_surface = (); set_water(w); get_water()",
    )
    .cast::<rhai::Map>();
    assert!(!w.contains_key("water_surface"));
}

#[test]
fn clear_water_takes_it_away() {
    let (v, commands) = run(under_water(), "clear_water(); get_water()").unwrap();
    assert!(v.is_unit());
    assert!(
        matches!(commands.as_slice(), [ScriptCommand::SetWater { water }] if water.is_none()),
        "{commands:?}"
    );
}

#[test]
fn a_key_set_water_doesnt_take_or_a_wrong_shape_is_a_script_error() {
    let e = run(SceneEnvironment::default(), "set_water(#{ surface: 3.0 })").unwrap_err();
    assert!(e.contains("set_water: `surface` is no water key"), "{e}");
    assert!(e.contains("water_surface, caustics"), "lists the keys: {e}");

    let e = run(
        SceneEnvironment::default(),
        "set_water(#{ water_absorption: [0.3, 0.1] })",
    )
    .unwrap_err();
    assert!(e.contains("`water_absorption` is three numbers"), "{e}");

    let e = run(
        SceneEnvironment::default(),
        "set_water(#{ caustics: \"lots\" })",
    )
    .unwrap_err();
    assert!(e.contains("`caustics` is a number"), "{e}");

    // Refused, it asks nothing and reads back what was there
    let (v, commands) = run(
        under_water(),
        "try { set_water(#{ bogus: 1 }) } catch {} get_water()",
    )
    .unwrap();
    assert!(commands.is_empty(), "{commands:?}");
    assert_eq!(v.cast::<rhai::Map>()["water_surface"].as_float(), Ok(10.0));
}

#[test]
fn get_ambient_reads_the_scenes_or_the_default_and_set_ambient_is_read_back() {
    // The scene names its sky's colour alone: the ground is the default
    let a = eval(under_water(), "get_ambient()").cast::<rhai::Map>();
    assert_eq!(floats(&a["sky"]), [0.125, 0.25, 0.5]);
    // Read back as the decimals the defaults are written in, not their
    // widened f32s, so a script's `== 0.06` holds
    assert_eq!(flint_scene::DEFAULT_AMBIENT_GROUND, [0.06, 0.05, 0.04]);
    assert_eq!(floats(&a["ground"]), [0.06, 0.05, 0.04]);

    let a = eval(SceneEnvironment::default(), "get_ambient()").cast::<rhai::Map>();
    assert_eq!(flint_scene::DEFAULT_AMBIENT_SKY, [0.12, 0.13, 0.18]);
    assert_eq!(floats(&a["sky"]), [0.12, 0.13, 0.18]);

    let (v, commands) = run(
        SceneEnvironment::default(),
        "set_ambient([0.5, 0.25, 0.125], [0, 0.0625, 0]); get_ambient()",
    )
    .unwrap();
    let a = v.cast::<rhai::Map>();
    assert_eq!(floats(&a["sky"]), [0.5, 0.25, 0.125]);
    assert_eq!(floats(&a["ground"]), [0.0, 0.0625, 0.0]);
    assert!(
        matches!(
            commands.as_slice(),
            [ScriptCommand::SetAmbient {
                sky: [0.5, 0.25, 0.125],
                ground: [0.0, 0.0625, 0.0]
            }]
        ),
        "{commands:?}"
    );
}
