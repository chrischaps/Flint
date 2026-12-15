//! The `environment` module (#2317): the scene's water and ambient, its
//! `[environment]` keys, changed while it plays: a dive that surfaces, a
//! flooded room that drains, a light that changes with the hour.
//!
//! A setter writes what scripts read back at once
//! (`ScriptCallContext::environment`, so the rest of the batch sees it) and
//! queues a command the game applies to the renderer, the player's and a
//! capture's alike. The scene's own values are the host's to hand over at
//! each entry (`ScriptSystem::set_scene_environment`).

use rhai::{Dynamic, Map};

use super::builder::kind::{Any, Color, Map as MapKind};
use super::builder::{CallResult, ScriptApi};
use crate::context::ScriptCommand;
use flint_scene::Water;

/// The keys `set_water` takes and `get_water` gives: the scene file's own.
const WATER_KEYS: &[&str] = &[
    "water_absorption",
    "water_surface",
    "caustics",
    "caustics_scale",
    "caustics_speed",
    "caustics_depth",
];

pub(crate) fn register(api: &mut ScriptApi) {
    let mut m = api.module("environment");

    m.func(
        "set_water",
        "The water the scene is under from now on: a map of its [environment] keys (water_absorption [r, g, b], water_surface, caustics, caustics_scale, caustics_speed, caustics_depth), each left out its default, as in the scene file; water_surface () is water with no surface.",
    )
    .arg("water", MapKind)
    .run(|call, (map,)| -> CallResult<()> {
        let water = water_of(&map).map_err(|why| call.error(why))?;
        set_water(call.ctx(), water);
        Ok(())
    });

    m.func(
        "get_water",
        "The water the scene is under, as the scene or the last set_water left it: the map set_water takes, every key filled in.",
    )
    .returns(
        Any,
        "a map of the six keys (water_surface left out when the water has none), or () when there is no water",
    )
    .run(|call, ()| {
        let water = call.ctx_ref().environment.water;
        if water.is_none() {
            Dynamic::UNIT
        } else {
            Dynamic::from_map(map_of(&water))
        }
    });

    m.func(
        "clear_water",
        "Take the scene's water away: light goes through the air again and the caustics stop, as in a scene with none.",
    )
    .run(|call, ()| {
        set_water(call.ctx(), Water::default());
    });

    m.func(
        "set_ambient",
        "The hemisphere ambient from now on (the scene's [environment] ambient_sky and ambient_ground): the colour light comes from above and from below, linear [r, g, b].",
    )
    .arg("sky", Color)
    .arg("ground", Color)
    .run(|call, (sky, ground)| {
        let [sr, sg, sb, _] = sky;
        let [gr, gg, gb, _] = ground;
        let (sky, ground) = ([sr, sg, sb], [gr, gg, gb]);
        let c = call.ctx();
        c.environment.ambient = Some((sky, ground));
        c.commands.push(ScriptCommand::SetAmbient { sky, ground });
    });

    m.func(
        "get_ambient",
        "The hemisphere ambient, as the scene or the last set_ambient left it (the renderer's default where neither said; a sky component's own ambient, laid over it each frame, isn't read).",
    )
    .returns(MapKind, "#{ sky: [r, g, b], ground: [r, g, b] }")
    .run(|call, ()| {
        let (sky, ground) = call.ctx_ref().environment.ambient_lit();
        let mut map = Map::new();
        map.insert("sky".into(), rgb(sky));
        map.insert("ground".into(), rgb(ground));
        map
    });
}

/// Read back at once, applied by the game after the batch.
fn set_water(c: &mut crate::context::ScriptCallContext, water: Water) {
    c.environment.water = water;
    c.commands.push(ScriptCommand::SetWater { water });
}

/// The water a `set_water` map says: each key left out its default, an
/// unknown key or a value of the wrong shape refused with why.
fn water_of(map: &Map) -> Result<Water, String> {
    let mut water = Water::default();
    for (key, value) in map {
        match key.as_str() {
            "water_absorption" => {
                water.absorption =
                    three(value).ok_or_else(|| wants(key, "three numbers, [r, g, b]", value))?
            }
            "water_surface" => {
                water.surface = if value.is_unit() {
                    None
                } else {
                    Some(
                        number(value)
                            .ok_or_else(|| wants(key, "a height, or () for none", value))?,
                    )
                }
            }
            "caustics" => {
                water.caustics =
                    number(value).ok_or_else(|| wants(key, "a number, 0 to 1", value))?
            }
            "caustics_scale" => {
                water.caustics_scale =
                    number(value).ok_or_else(|| wants(key, "a number of metres", value))?
            }
            "caustics_speed" => {
                water.caustics_speed = number(value).ok_or_else(|| wants(key, "a number", value))?
            }
            "caustics_depth" => {
                water.caustics_depth =
                    number(value).ok_or_else(|| wants(key, "a number of metres", value))?
            }
            other => {
                return Err(format!(
                    "`{other}` is no water key; it takes {}",
                    WATER_KEYS.join(", ")
                ))
            }
        }
    }
    Ok(water)
}

/// `get_water`'s map: every key, `water_surface` only when there is one.
fn map_of(water: &Water) -> Map {
    let mut map = Map::new();
    map.insert("water_absorption".into(), rgb(water.absorption));
    if let Some(surface) = water.surface {
        map.insert("water_surface".into(), read_back(surface));
    }
    map.insert("caustics".into(), read_back(water.caustics));
    map.insert("caustics_scale".into(), read_back(water.caustics_scale));
    map.insert("caustics_speed".into(), read_back(water.caustics_speed));
    map.insert("caustics_depth".into(), read_back(water.caustics_depth));
    map
}

/// An `f32` as the number a script or scene wrote: its shortest decimal,
/// so `0.9` reads back `0.9` and not `0.899999976`, and a script's
/// `w.caustics == 0.9` holds.
fn read_back(x: f32) -> Dynamic {
    Dynamic::from(x.to_string().parse::<f64>().unwrap_or(f64::from(x)))
}

fn wants(key: &str, shape: &str, value: &Dynamic) -> String {
    format!("`{key}` is {shape}, not {}", value.type_name())
}

/// A finite number, int or float.
fn number(v: &Dynamic) -> Option<f32> {
    let n = v
        .as_float()
        .ok()
        .or_else(|| v.as_int().ok().map(|i| i as f64))?;
    n.is_finite().then_some(n as f32)
}

fn three(v: &Dynamic) -> Option<[f32; 3]> {
    let a = v.read_lock::<rhai::Array>()?;
    match a.as_slice() {
        [r, g, b] => Some([number(r)?, number(g)?, number(b)?]),
        _ => None,
    }
}

fn rgb([r, g, b]: [f32; 3]) -> Dynamic {
    Dynamic::from_array(vec![read_back(r), read_back(g), read_back(b)])
}
