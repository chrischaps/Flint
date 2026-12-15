//! The `prefab` module: a prefab file spawned into the running world, its
//! entities and children all, so a scene needn't declare a pool of
//! everything it may need (#2347). The template is found as a scene's
//! `[prefabs]` instance finds it (`prefabs/<name>.prefab.toml`, the one
//! asset search) and read once a scene; each entity is what a scene load
//! makes of it, so the subsystems that look for new entities each frame
//! (scripts, physics, particles, audio, models) take it up as they would a
//! chunk's. ADR 0116.

use super::builder::kind::{Entity, Map as MapKind, Num, Str};
use super::builder::{Call, CallResult, ScriptApi};
use crate::context::ScriptCommand;
use flint_scene::Placement;
use rhai::{Dynamic, Map};

/// The keys `spawn_prefab`'s map takes.
const KEYS: &[&str] = &[
    "position",
    "rotation",
    "rotation_quat",
    "scale",
    "parent",
    "name",
];

pub(crate) fn register(api: &mut ScriptApi) {
    let mut m = api.module("prefab");

    m.func(
        "spawn_prefab",
        "Spawn the prefab file prefabs/<name>.prefab.toml, its children and all, where the template places it.",
    )
    .arg("prefab", Str)
    .returns(Entity, "the root's id; its name is the prefab's and a number (bolt#17)")
    .run(|call, (prefab,)| spawn(call, &prefab, Placement::default(), None));

    m.func(
        "spawn_prefab",
        "Spawn the prefab file prefabs/<name>.prefab.toml, its children and all, with its root at x, y, z.",
    )
    .arg("prefab", Str)
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .returns(Entity, "the root's id; its name is the prefab's and a number (bolt#17)")
    .run(|call, (prefab, x, y, z)| {
        let placement = Placement {
            position: Some([x, y, z]),
            ..Placement::default()
        };
        spawn(call, &prefab, placement, None)
    });

    m.func(
        "spawn_prefab",
        "Spawn the prefab file prefabs/<name>.prefab.toml with opts: position, rotation (degrees) or rotation_quat, scale, parent, name.",
    )
    .arg("prefab", Str)
    .arg("opts", MapKind)
    .returns(
        Entity,
        "the root's id; -1 when the name asked for (or one of its entities') is taken",
    )
    .run(|call, (prefab, opts)| {
        let (placement, name) = read_opts(call, &opts);
        spawn(call, &prefab, placement, name)
    });

    m.func(
        "preload_prefab",
        "Read the prefab file now and load the models it draws, so its first spawn_prefab doesn't wait on the disk.",
    )
    .arg("prefab", Str)
    .run(|call, (prefab,)| -> CallResult<()> {
        let file = crate::prefabs::prefab(call.ctx(), &prefab).map_err(|e| call.error(e))?;
        call.ctx().commands.push(ScriptCommand::PreloadPrefab {
            name: prefab.to_string(),
            prefab: file,
        });
        Ok(())
    });
}

/// Spawn `prefab` placed and named as asked: the root's id, or -1 when a
/// name the script gave is taken. A template that isn't there or doesn't
/// read is a script error.
fn spawn(
    call: &mut Call<'_>,
    prefab: &str,
    placement: Placement,
    name: Option<String>,
) -> CallResult<i64> {
    let file = crate::prefabs::prefab(call.ctx(), prefab).map_err(|e| call.error(e))?;
    call.world()?;
    let cx = call.ctx();
    // The names are the scene's, read beside the world the context lends
    let mut prefabs = std::mem::take(&mut cx.prefabs);
    let world = cx.try_world().expect("checked above");
    let name = match name {
        Some(name) => {
            let taken = flint_scene::instance_entities(&file, &name)
                .map(|defs| defs.iter().any(|(n, _)| world.contains_name(n)))
                .unwrap_or(false);
            (!taken).then_some(name)
        }
        None => Some(prefabs.next_name(world, prefab, &file)),
    };
    cx.prefabs = prefabs;
    let Some(name) = name else {
        return Ok(-1);
    };
    let schemas = call.ctx_ref().schemas.clone();
    let empty;
    let registry = match &schemas {
        Some(registry) => registry.as_ref(),
        None => {
            empty = flint_schema::SchemaRegistry::new();
            &empty
        }
    };
    let world = call.world_mut()?;
    match flint_scene::spawn_prefab(world, &file, &name, &placement, registry) {
        Ok(spawned) => Ok(spawned.root.raw() as i64),
        Err(e) => Err(call.error(e)),
    }
}

/// The placement and name a map asks for. A key it doesn't take, or a value
/// of the wrong shape, warns once for the function and key and is passed
/// over, as every opts map's is.
fn read_opts(call: &mut Call<'_>, opts: &Map) -> (Placement, Option<String>) {
    let mut placement = Placement::default();
    let mut name = None;
    for (key, value) in opts {
        let ok = match key.as_str() {
            "position" => numbers::<3>(value).map(|v| placement.position = Some(v)),
            "rotation" => numbers::<3>(value).map(|v| placement.rotation = Some(v)),
            "rotation_quat" => numbers::<4>(value).map(|v| placement.rotation_quat = Some(v)),
            "scale" => number(value)
                .map(|s| [s, s, s])
                .or_else(|| numbers::<3>(value))
                .map(|v| placement.scale = Some(v)),
            "parent" => value.as_int().ok().map(|id| {
                placement.parent = call.entity(id);
            }),
            "name" => value
                .clone()
                .into_immutable_string()
                .ok()
                .filter(|s| !s.is_empty())
                .map(|s| name = Some(s.to_string())),
            _ => {
                warn_key(call, key, None);
                continue;
            }
        };
        if ok.is_none() {
            warn_key(call, key, Some(wants(key)));
        }
    }
    (placement, name)
}

fn wants(key: &str) -> &'static str {
    match key {
        "position" | "rotation" => "[x, y, z]",
        "rotation_quat" => "[x, y, z, w]",
        "scale" => "a number or [x, y, z]",
        "parent" => "an entity id",
        _ => "a name",
    }
}

fn warn_key(call: &mut Call<'_>, key: &str, wants: Option<&str>) {
    if !call
        .ctx()
        .opts_warned
        .insert(("spawn_prefab", key.to_string()))
    {
        return;
    }
    match wants {
        Some(wants) => tracing::warn!(
            "spawn_prefab: opts key \"{key}\" should be {wants}; ignored. Warned once for this key"
        ),
        None => tracing::warn!(
            "spawn_prefab: opts key \"{key}\" is not one it takes ({}); ignored. Warned once \
             for this key",
            KEYS.join(", ")
        ),
    }
}

fn number(v: &Dynamic) -> Option<f64> {
    v.as_float()
        .ok()
        .or_else(|| v.as_int().ok().map(|i| i as f64))
}

fn numbers<const N: usize>(v: &Dynamic) -> Option<[f64; N]> {
    let array = v.clone().into_array().ok()?;
    if array.len() != N {
        return None;
    }
    let mut out = [0.0; N];
    for (slot, item) in out.iter_mut().zip(&array) {
        *slot = number(item)?;
    }
    Some(out)
}
