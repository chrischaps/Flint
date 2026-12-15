//! The `physics` and `physics_2d` modules: rays against colliders, the
//! sprite plane's rectangle query and 2D bodies' velocities (ADR 0116).
//! Rays and character moves take a layer mask (#729): a layer's name or a
//! list of names from the project's `[project.physics] layers`. A
//! collider's own layer and mask change with `set_collision_layer` and
//! `set_collision_mask`, heard at the next step (#1221). A swept sphere and
//! the overlaps of a sphere or a box (#2348: `sphere_cast`,
//! `overlap_sphere`, `overlap_box`) take the same mask, or a map of it and
//! what else a query may be told (`#{mask, ignore, sensors}`), as `raycast`
//! does since.
//!
//! The physics package's since #1617 (they were flint-script's): each reads
//! the run's `PhysicsSystem` through [`Call::resource`]. A body's push
//! (`apply_impulse`, `set_velocity`, `set_velocity_2d` and the rest, #1761)
//! is a module command marked `before_steps` (#1648), which the package's
//! subsystem takes before the frame's fixed steps and physics applies at
//! the next step's sync-in. `set_gravity` (#1774) is one too, and
//! `get_gravity` reads the world's as the last step pulled. Enabled in
//! every scene of a run with the package.

use crate::components;
use crate::{EntityRaycastHit, LayerMask, PhysicsSystem, Push, ShapeQuery};
use flint_script::api::builder::kind::{Any, Array, Entity, Map as MapKind, Num, Str};
use flint_script::api::{Call, CallResult, Module};
use flint_script::context::ScriptCommand;
use flint_script::{ModuleCommand, ScriptModule};
use rhai::{Dynamic, Map};

/// The modules' names.
pub const PHYSICS: &str = "physics";
pub const PHYSICS_2D: &str = "physics_2d";

/// When they are enabled, as `flint script api` says it.
const ENABLED_WHEN: &str = "the run has the physics package";

/// A body's push from a script (#1761: `apply_impulse`, `set_velocity`,
/// `set_velocity_2d` ...), in world space and SI units: what the subsystem
/// takes before the frame's steps and hands to [`PhysicsSystem::push`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyPush {
    pub entity: flint_core::EntityId,
    pub push: Push,
}

/// A script's `set_gravity` (#1774): the world's new gravity, metres a
/// second a second, which the subsystem takes before the frame's steps and
/// hands to [`PhysicsSystem::set_gravity`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SetGravity(pub [f32; 3]);

/// Queue `push` for this frame's steps, named for the function that asked.
fn queue_push(call: &mut Call, function: &'static str, entity: flint_core::EntityId, push: Push) {
    call.ctx().commands.push(ScriptCommand::Module(
        ModuleCommand::new(function, BodyPush { entity, push }).before_steps(),
    ));
}

fn vec3(x: f64, y: f64, z: f64) -> [f32; 3] {
    [x as f32, y as f32, z as f32]
}

/// `#{x, y, z}` of a vector times `scale`, or `()` for none.
fn xyz(v: Option<[f32; 3]>, scale: f32) -> Dynamic {
    let Some([x, y, z]) = v else {
        return Dynamic::UNIT;
    };
    let mut map = Map::new();
    map.insert("x".into(), Dynamic::from((x * scale) as f64));
    map.insert("y".into(), Dynamic::from((y * scale) as f64));
    map.insert("z".into(), Dynamic::from((z * scale) as f64));
    Dynamic::from(map)
}

/// The `physics` module.
pub struct PhysicsModule;
pub static PHYSICS_MODULE: PhysicsModule = PhysicsModule;

/// The `physics_2d` module.
pub struct Physics2dModule;
pub static PHYSICS_2D_MODULE: Physics2dModule = Physics2dModule;

impl ScriptModule for PhysicsModule {
    fn name(&self) -> &'static str {
        PHYSICS
    }
    fn enabled_when(&self) -> &'static str {
        ENABLED_WHEN
    }
    fn declare(&self, m: &mut Module<'_>) {
        declare_physics(m);
    }
}

impl ScriptModule for Physics2dModule {
    fn name(&self) -> &'static str {
        PHYSICS_2D
    }
    fn enabled_when(&self) -> &'static str {
        ENABLED_WHEN
    }
    fn declare(&self, m: &mut Module<'_>) {
        declare_physics_2d(m);
    }
}

/// The run's physics, when this call was lent the resources.
fn physics<'c>(call: &'c Call) -> Option<&'c PhysicsSystem> {
    call.resource::<PhysicsSystem>()
}

/// A mask argument: one layer's name or an array of names. An unknown
/// name, or anything else, is a script error at the call.
fn read_mask(call: &Call, physics: &PhysicsSystem, mask: &Dynamic) -> CallResult<LayerMask> {
    let names = mask_names(call, mask)?;
    physics.layer_mask(&names).map_err(|e| call.error(e))
}

/// A mask argument's names, unchecked against the layers.
fn mask_names(call: &Call, mask: &Dynamic) -> CallResult<Vec<String>> {
    let names: Vec<String> = if let Some(name) = mask.read_lock::<rhai::ImmutableString>() {
        vec![name.to_string()]
    } else if let Some(list) = mask.read_lock::<rhai::Array>() {
        let mut names = Vec::with_capacity(list.len());
        for item in list.iter() {
            match item.read_lock::<rhai::ImmutableString>() {
                Some(name) => names.push(name.to_string()),
                None => {
                    return Err(call.error(format!(
                        "a mask is layer names; found a {} in it",
                        item.type_name()
                    )))
                }
            }
        }
        names
    } else {
        return Err(call.error(format!(
            "the mask is a layer's name or an array of names, not a {}",
            mask.type_name()
        )));
    };
    Ok(names)
}

/// The keys a query's options map may hold.
const QUERY_KEYS: &str = "`mask`, `ignore` and `sensors`";

/// What a query's last argument says (#2348), laid over `query`: a mask (a
/// layer's name or an array of names), or a map of `mask`, `ignore` (an
/// entity or an array of them, left out beside the ones `query` already
/// leaves out) and `sensors` (whether a sensor is met). A key it doesn't
/// know is a script error naming the three, so a typo isn't a filter that
/// silently did nothing.
fn read_query(
    call: &Call,
    physics: &PhysicsSystem,
    arg: &Dynamic,
    mut query: ShapeQuery,
) -> CallResult<ShapeQuery> {
    let Some(map) = arg.read_lock::<Map>() else {
        query.mask = Some(read_mask(call, physics, arg)?);
        return Ok(query);
    };
    for (key, value) in map.iter() {
        match key.as_str() {
            "mask" => query.mask = Some(read_mask(call, physics, value)?),
            "ignore" => {
                let wrong = |v: &Dynamic| {
                    call.error(format!(
                        "`ignore` is an entity or an array of entities, not a {}",
                        v.type_name()
                    ))
                };
                // An id that names nothing (-1, a ship since despawned)
                // leaves nothing out, quietly: `ignore: owner` needs no test
                let mut put = |v: &Dynamic| match v.as_int() {
                    Ok(id) => {
                        query.ignore.extend(u64::try_from(id).ok().map(flint_core::EntityId::from_raw));
                        Ok(())
                    }
                    Err(_) => Err(wrong(v)),
                };
                match value.read_lock::<rhai::Array>() {
                    Some(list) => list.iter().try_for_each(&mut put)?,
                    None => put(value)?,
                }
            }
            "sensors" => {
                query.sensors = value.as_bool().map_err(|kind| {
                    call.error(format!("`sensors` is true or false, not a {kind}"))
                })?;
            }
            other => {
                return Err(call.error(format!(
                    "`{other}` is not a query option: they are {QUERY_KEYS}"
                )))
            }
        }
    }
    Ok(query)
}

/// What a script's query meets before its last argument is read: the
/// calling entity's own collider left out, sensors met or not.
fn query_of(call: &Call, sensors: bool) -> ShapeQuery {
    ShapeQuery {
        mask: None,
        ignore: vec![call.ctx_ref().current_entity],
        sensors,
    }
}

/// Write one field of an entity's collider, refused when it has none (a
/// `collider` made here would have no body: physics never sees one alone).
fn set_collider_field(
    call: &mut Call,
    id: flint_core::EntityId,
    field: &str,
    value: toml::Value,
) -> CallResult<()> {
    let world = call.world_mut()?;
    if world.get_component(id, components::COLLIDER).is_none() {
        let name = world.get_name(id).unwrap_or("?").to_string();
        return Err(call.error(format!("`{name}` has no collider")));
    }
    let _ = world.set_field(id, components::COLLIDER, field, value);
    Ok(())
}

fn hit_3d(hit: EntityRaycastHit) -> Dynamic {
    let mut map = Map::new();
    map.insert("entity".into(), Dynamic::from(hit.entity_id.raw() as i64));
    map.insert("distance".into(), Dynamic::from(hit.distance as f64));
    map.insert("point_x".into(), Dynamic::from(hit.point[0] as f64));
    map.insert("point_y".into(), Dynamic::from(hit.point[1] as f64));
    map.insert("point_z".into(), Dynamic::from(hit.point[2] as f64));
    map.insert("normal_x".into(), Dynamic::from(hit.normal[0] as f64));
    map.insert("normal_y".into(), Dynamic::from(hit.normal[1] as f64));
    map.insert("normal_z".into(), Dynamic::from(hit.normal[2] as f64));
    Dynamic::from(map)
}

fn hit_2d(hit: EntityRaycastHit) -> Dynamic {
    let mut map = Map::new();
    map.insert("entity".into(), Dynamic::from(hit.entity_id.raw() as i64));
    map.insert("distance".into(), Dynamic::from(hit.distance as f64));
    map.insert("point_x".into(), Dynamic::from(hit.point[0] as f64));
    map.insert("point_y".into(), Dynamic::from(hit.point[1] as f64));
    map.insert("normal_x".into(), Dynamic::from(hit.normal[0] as f64));
    map.insert("normal_y".into(), Dynamic::from(hit.normal[1] as f64));
    Dynamic::from(map)
}

const HIT_3D: &str =
    "#{entity, distance, point_x, point_y, point_z, normal_x, normal_y, normal_z}, or () for no hit or no physics";
const HIT_2D: &str =
    "#{entity, distance, point_x, point_y, normal_x, normal_y}, or () for no hit or no physics";

/// A ray in 3D from a script: the calling entity's own collider left out.
#[allow(clippy::too_many_arguments)]
fn cast_3d(
    call: &Call,
    (ox, oy, oz): (f64, f64, f64),
    (dx, dy, dz): (f64, f64, f64),
    max_dist: f64,
    mask: Option<&Dynamic>,
) -> CallResult<Dynamic> {
    let Some(physics) = physics(call) else {
        return Ok(Dynamic::UNIT);
    };
    let mut query = query_of(call, true);
    if let Some(arg) = mask {
        query = read_query(call, physics, arg, query)?;
    }
    Ok(physics
        .raycast_with(
            [ox as f32, oy as f32, oz as f32],
            [dx as f32, dy as f32, dz as f32],
            max_dist as f32,
            &query,
        )
        .map_or(Dynamic::UNIT, hit_3d))
}

/// A sphere swept in 3D from a script (#2348): the calling entity's own
/// collider left out, sensors met as a ray meets them.
fn sweep_3d(
    call: &Call,
    origin: (f64, f64, f64),
    direction: (f64, f64, f64),
    (max_dist, radius): (f64, f64),
    mask: Option<&Dynamic>,
) -> CallResult<Dynamic> {
    let Some(physics) = physics(call) else {
        return Ok(Dynamic::UNIT);
    };
    let mut query = query_of(call, true);
    if let Some(arg) = mask {
        query = read_query(call, physics, arg, query)?;
    }
    Ok(physics
        .sphere_cast(
            vec3(origin.0, origin.1, origin.2),
            vec3(direction.0, direction.1, direction.2),
            max_dist as f32,
            radius as f32,
            &query,
        )
        .map_or(Dynamic::UNIT, hit_3d))
}

/// What a sphere (`half` `None`) or a box overlaps, from a script (#2348):
/// the calling entity's own collider left out, sensors too unless asked,
/// in name order.
fn overlap_3d(
    call: &Call,
    centre: (f64, f64, f64),
    radius: f64,
    half: Option<(f64, f64, f64)>,
    mask: Option<&Dynamic>,
) -> CallResult<rhai::Array> {
    let Some(physics) = physics(call) else {
        return Ok(rhai::Array::new());
    };
    let mut query = query_of(call, false);
    if let Some(arg) = mask {
        query = read_query(call, physics, arg, query)?;
    }
    let centre = vec3(centre.0, centre.1, centre.2);
    let hits = match half {
        Some((hx, hy, hz)) => physics.overlap_box(centre, vec3(hx, hy, hz), &query),
        None => physics.overlap_sphere(centre, radius as f32, &query),
    };
    // The same contract as every entity list a script gets (#688)
    let hits = match call.world() {
        Ok(world) => world.in_name_order(hits),
        Err(_) => hits,
    };
    Ok(hits
        .into_iter()
        .map(|eid| Dynamic::from(eid.raw() as i64))
        .collect())
}

fn cast_2d(
    call: &Call,
    (ox, oy): (f64, f64),
    (dx, dy): (f64, f64),
    max_dist: f64,
    mask: Option<&Dynamic>,
) -> CallResult<Dynamic> {
    let exclude = Some(call.ctx_ref().current_entity);
    let Some(physics) = physics(call) else {
        return Ok(Dynamic::UNIT);
    };
    let mask = mask.map(|m| read_mask(call, physics, m)).transpose()?;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-8 {
        return Ok(Dynamic::UNIT);
    }
    Ok(physics
        .raycast_masked(
            [ox as f32, oy as f32, 0.0],
            [(dx / len) as f32, (dy / len) as f32, 0.0],
            max_dist as f32,
            exclude,
            mask,
        )
        .map_or(Dynamic::UNIT, hit_2d))
}

/// A character's move from a script, from where the entity stands now.
fn move_by(
    call: &Call,
    id: flint_core::EntityId,
    (dx, dy, dz): (f64, f64, f64),
    mask: Option<&Dynamic>,
) -> CallResult<Dynamic> {
    let dt = call.ctx_ref().delta_time as f32;
    let Some(physics) = physics(call) else {
        return Ok(Dynamic::UNIT);
    };
    let mask = mask.map(|m| read_mask(call, physics, m)).transpose()?;
    // The entity's position in the world, which sees a set_position made
    // earlier this frame
    let Some(t) = call.world()?.get_transform(id) else {
        return Ok(Dynamic::UNIT);
    };
    let current = [t.position.x, t.position.y, t.position.z];
    Ok(
        match physics.move_character_masked(
            id,
            current,
            [dx as f32, dy as f32, dz as f32],
            dt,
            mask,
        ) {
            Some(result) => {
                let mut map = Map::new();
                map.insert("x".into(), Dynamic::from(result.position[0] as f64));
                map.insert("y".into(), Dynamic::from(result.position[1] as f64));
                map.insert("z".into(), Dynamic::from(result.position[2] as f64));
                map.insert("grounded".into(), Dynamic::from(result.grounded));
                Dynamic::from(map)
            }
            None => Dynamic::UNIT,
        },
    )
}

fn declare_physics(m: &mut Module<'_>) {
    m.func(
        "raycast",
        "The nearest collider a ray meets, the calling entity's own excluded.",
    )
    .arg("ox", Num)
    .arg("oy", Num)
    .arg("oz", Num)
    .arg("dx", Num)
    .arg("dy", Num)
    .arg("dz", Num)
    .arg("max_dist", Num)
    .returns(MapKind, HIT_3D)
    .run(|call, (ox, oy, oz, dx, dy, dz, max_dist)| {
        cast_3d(call, (ox, oy, oz), (dx, dy, dz), max_dist, None)
    });

    m.func(
        "raycast",
        "The nearest collider on a layer of `mask` (a layer's name or an array of names) a ray meets, the calling entity's own excluded. `mask` may be a map instead: `#{mask: \"ship\", ignore: shooter, sensors: false}`, every key optional (`ignore` an entity or an array of them, `sensors` whether a sensor is met: true unsaid).",
    )
    .arg("ox", Num)
    .arg("oy", Num)
    .arg("oz", Num)
    .arg("dx", Num)
    .arg("dy", Num)
    .arg("dz", Num)
    .arg("max_dist", Num)
    .arg("mask", Any)
    .returns(MapKind, HIT_3D)
    .run(|call, (ox, oy, oz, dx, dy, dz, max_dist, mask)| {
        cast_3d(call, (ox, oy, oz), (dx, dy, dz), max_dist, Some(&mask))
    });

    declare_shapes(m);

    m.func(
        "collision_layers",
        "The collision layers colliders and masks may name: `default`, then the project's.",
    )
    .returns(Array, "their names, `default` first; empty with no physics")
    .run(|call, ()| match physics(call) {
        Some(p) => p
            .layers()
            .names()
            .map(|n| Dynamic::from(n.to_string()))
            .collect(),
        None => rhai::Array::new(),
    });

    m.func(
        "set_collision_layer",
        "Put an entity's collider on another collision layer, from the next physics step: a power-up that walks through walls, a corpse that stops blocking bullets. It writes `collider.layer`, as `set_field` would, but an unknown layer is a script error here.",
    )
    .arg("id", Entity)
    .arg("layer", Str)
    .run(|call, (id, layer)| {
        if let Some(p) = physics(call) {
            if p.layers().bit(&layer).is_none() {
                return Err(call.error(p.layers().unknown(&layer)));
            }
        }
        set_collider_field(call, id, "layer", toml::Value::String(layer.to_string()))
    });

    m.func(
        "set_collision_mask",
        "Change the layers an entity's collider meets (a layer's name or an array of names), from the next physics step. It writes `collider.mask`; an unknown layer is a script error here.",
    )
    .arg("id", Entity)
    .arg("mask", Any)
    .run(|call, (id, mask)| {
        let names = mask_names(call, &mask)?;
        if let Some(p) = physics(call) {
            p.layer_mask(&names).map_err(|e| call.error(e))?;
        }
        let list = names.into_iter().map(toml::Value::String).collect();
        set_collider_field(call, id, "mask", toml::Value::Array(list))
    });

    declare_moves(m);
    declare_joints(m);
    declare_pushes(m);
    declare_gravity(m);
}

/// A swept sphere and what a sphere or a box overlaps (#2348): a bolt with
/// some width, a fuse, a blast, "is there room here".
fn declare_shapes(m: &mut Module<'_>) {
    const SWEPT: &str =
        "#{entity, distance, point_x, point_y, point_z, normal_x, normal_y, normal_z}: how far the sphere's centre went, where the two touch and the surface's normal there; () for no hit or no physics";
    const OVERLAPPED: &str = "their ids, in name order; empty with no physics";

    m.func(
        "sphere_cast",
        "The first collider a sphere of `radius` meets, swept from a point along a direction (any length) for up to `max_dist` metres, the calling entity's own excluded: a ray with some width. One that starts touching something meets it at distance 0.",
    )
    .arg("ox", Num)
    .arg("oy", Num)
    .arg("oz", Num)
    .arg("dx", Num)
    .arg("dy", Num)
    .arg("dz", Num)
    .arg("max_dist", Num)
    .arg("radius", Num)
    .returns(MapKind, SWEPT)
    .run(|call, (ox, oy, oz, dx, dy, dz, max_dist, radius)| {
        sweep_3d(call, (ox, oy, oz), (dx, dy, dz), (max_dist, radius), None)
    });

    m.func(
        "sphere_cast",
        "The first collider on a layer of `mask` (a layer's name or an array of names) a swept sphere meets, the calling entity's own excluded. `mask` may be a map instead: `#{mask: \"ship\", ignore: shooter, sensors: false}`, every key optional (`ignore` an entity or an array of them, `sensors` whether a sensor is met: true unsaid, as for a ray).",
    )
    .arg("ox", Num)
    .arg("oy", Num)
    .arg("oz", Num)
    .arg("dx", Num)
    .arg("dy", Num)
    .arg("dz", Num)
    .arg("max_dist", Num)
    .arg("radius", Num)
    .arg("mask", Any)
    .returns(MapKind, SWEPT)
    .run(|call, (ox, oy, oz, dx, dy, dz, max_dist, radius, mask)| {
        sweep_3d(
            call,
            (ox, oy, oz),
            (dx, dy, dz),
            (max_dist, radius),
            Some(&mask),
        )
    });

    m.func(
        "overlap_sphere",
        "Every entity whose collider touches a sphere, as of the last physics step, the calling entity's own and sensors left out: a blast's reach, what is near.",
    )
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .arg("radius", Num)
    .returns(Array, OVERLAPPED)
    .run(|call, (x, y, z, radius)| overlap_3d(call, (x, y, z), radius, None, None));

    m.func(
        "overlap_sphere",
        "Every entity on a layer of `mask` (a layer's name or an array of names) whose collider touches a sphere, the calling entity's own left out. `mask` may be a map instead: `#{mask: \"ship\", ignore: me, sensors: true}`, every key optional (`sensors`: false unsaid, so a trigger volume is found only when asked).",
    )
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .arg("radius", Num)
    .arg("mask", Any)
    .returns(Array, OVERLAPPED)
    .run(|call, (x, y, z, radius, mask)| overlap_3d(call, (x, y, z), radius, None, Some(&mask)));

    m.func(
        "overlap_box",
        "Every entity whose collider touches a box along the world's axes, `hx`, `hy`, `hz` its half extents, the calling entity's own and sensors left out: is there room here.",
    )
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .arg("hx", Num)
    .arg("hy", Num)
    .arg("hz", Num)
    .returns(Array, OVERLAPPED)
    .run(|call, (x, y, z, hx, hy, hz)| overlap_3d(call, (x, y, z), 0.0, Some((hx, hy, hz)), None));

    m.func(
        "overlap_box",
        "Every entity on a layer of `mask` (a layer's name or an array of names) whose collider touches a box along the world's axes, the calling entity's own left out. `mask` may be a map instead, as `overlap_sphere`'s: `#{mask, ignore, sensors}`.",
    )
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .arg("hx", Num)
    .arg("hy", Num)
    .arg("hz", Num)
    .arg("mask", Any)
    .returns(Array, OVERLAPPED)
    .run(|call, (x, y, z, hx, hy, hz, mask)| {
        overlap_3d(call, (x, y, z), 0.0, Some((hx, hy, hz)), Some(&mask))
    });
}

/// The world's gravity (#1774): the scene's `[physics] gravity` over the
/// project's over Earth's, which a script changes for the rest of the scene.
fn declare_gravity(m: &mut Module<'_>) {
    m.func(
        "set_gravity",
        "Set the world's gravity (metres a second a second, world space) from the next physics step, for the rest of the scene: `set_gravity(0.0, -1.62, 0.0)` is the Moon, a sideways pull tips a hall. Every body is woken to feel it, and a character controller falls by its y. The next scene starts from its own `[physics] gravity` again.",
    )
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .run(|call, (x, y, z)| {
        let g = vec3(x, y, z);
        if g.iter().any(|v| !v.is_finite()) {
            return Err(call.error(format!("set_gravity: {g:?} is not three finite numbers")));
        }
        call.ctx().commands.push(ScriptCommand::Module(
            ModuleCommand::new("set_gravity", SetGravity(g)).before_steps(),
        ));
        Ok(())
    });

    m.func(
        "get_gravity",
        "The world's gravity in metres a second a second, as the last physics step pulled (a `set_gravity` this frame reads back from the next frame).",
    )
    .returns(
        MapKind,
        "#{x, y, z}: the scene's `[physics] gravity`, else the project's, else #{x: 0, y: -9.81, z: 0}, until a script sets it; () with no physics",
    )
    .run(|call, ()| {
        let g = physics(call).map(|p| {
            let g = p.gravity();
            [g.x, g.y, g.z]
        });
        xyz(g, 1.0)
    });
}

/// A body's motion from a script (#1761): pushes queued for this frame's
/// steps, and its velocities as of the last step.
fn declare_pushes(m: &mut Module<'_>) {
    m.func(
        "apply_impulse",
        "Push a body with an impulse (newton-seconds, world space) through its centre of mass at the next physics step: a kick, a throw, a hit. Its velocity changes by the impulse over its mass; a body spawned this frame takes it too.",
    )
    .arg("id", Entity)
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .run(|call, (id, x, y, z)| {
        queue_push(call, "apply_impulse", id, Push::Impulse(vec3(x, y, z)));
    });

    m.func(
        "apply_torque_impulse",
        "Spin a body with a turning impulse (newton-metre-seconds about a world axis) at the next physics step.",
    )
    .arg("id", Entity)
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .run(|call, (id, x, y, z)| {
        let push = Push::TorqueImpulse(vec3(x, y, z));
        queue_push(call, "apply_torque_impulse", id, push);
    });

    m.func(
        "apply_force",
        "Push a body with a force (newtons, world space) for this frame: an impulse of the force times `delta_time()` at the next step, so a call every frame pushes steadily at any frame rate. Nothing carries over to the next frame.",
    )
    .arg("id", Entity)
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .run(|call, (id, x, y, z)| {
        let dt = call.ctx_ref().delta_time;
        let push = Push::Impulse(vec3(x * dt, y * dt, z * dt));
        queue_push(call, "apply_force", id, push);
    });

    m.func(
        "apply_torque",
        "Turn a body with a torque (newton-metres about a world axis) for this frame: a turning impulse of the torque times `delta_time()` at the next step.",
    )
    .arg("id", Entity)
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .run(|call, (id, x, y, z)| {
        let dt = call.ctx_ref().delta_time;
        let push = Push::TorqueImpulse(vec3(x * dt, y * dt, z * dt));
        queue_push(call, "apply_torque", id, push);
    });

    m.func(
        "set_velocity",
        "Set a body's velocity (metres a second, world space) from the next physics step: launch a ball, stop a crate dead. A body spawned this frame takes it too.",
    )
    .arg("id", Entity)
    .arg("vx", Num)
    .arg("vy", Num)
    .arg("vz", Num)
    .run(|call, (id, vx, vy, vz)| {
        let push = Push::Velocity(vec3(vx, vy, vz));
        queue_push(call, "set_velocity", id, push);
    });

    m.func(
        "get_velocity",
        "A body's velocity in metres a second, world space, as of the last physics step (a `set_velocity` this frame reads back after the next step).",
    )
    .arg("id", Entity)
    .returns(
        MapKind,
        "#{x, y, z}: the solver's for a dynamic body, its move's for a kinematic one, zero for a static one; () with no body or no physics",
    )
    .run(|call, (id,)| xyz(physics(call).and_then(|p| p.velocity(id)), 1.0));

    m.func(
        "set_angular_velocity",
        "Set a body's spin (degrees a second about each world axis) from the next physics step.",
    )
    .arg("id", Entity)
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .run(|call, (id, x, y, z)| {
        let w = vec3(x.to_radians(), y.to_radians(), z.to_radians());
        queue_push(call, "set_angular_velocity", id, Push::AngularVelocity(w));
    });

    m.func(
        "get_angular_velocity",
        "A body's spin in degrees a second about each world axis, as of the last physics step.",
    )
    .arg("id", Entity)
    .returns(MapKind, "#{x, y, z}; () with no body or no physics")
    .run(|call, (id,)| {
        let w = physics(call).and_then(|p| p.angular_velocity(id));
        xyz(w, 180.0 / std::f32::consts::PI)
    });
}

fn declare_physics_2d(m: &mut Module<'_>) {
    m.func(
        "overlap_rect",
        "Every entity whose 2D collider overlaps a rectangle on the sprite plane.",
    )
    .arg("x", Num)
    .arg("y", Num)
    .arg("w", Num)
    .arg("h", Num)
    .returns(Array, "their ids, in name order; empty with no physics")
    .run(|call, (x, y, w, h)| match physics(call) {
        Some(p) => {
            let hits = p.overlap_rect(x as f32, y as f32, w as f32, h as f32);
            // Rapier answers in its own order, which follows body insertion
            // (hash order, #688): the same contract as every entity list.
            let hits = match call.world() {
                Ok(world) => world.in_name_order(hits),
                Err(_) => hits,
            };
            hits.into_iter()
                .map(|eid| Dynamic::from(eid.raw() as i64))
                .collect()
        }
        None => rhai::Array::new(),
    });

    m.func(
        "raycast_2d",
        "The nearest 2D collider a ray on the sprite plane meets, the calling entity's own excluded.",
    )
    .arg("ox", Num)
    .arg("oy", Num)
    .arg("dx", Num)
    .arg("dy", Num)
    .arg("max_dist", Num)
    .returns(MapKind, HIT_2D)
    .run(|call, (ox, oy, dx, dy, max_dist)| cast_2d(call, (ox, oy), (dx, dy), max_dist, None));

    m.func(
        "raycast_2d",
        "The nearest 2D collider on a layer of `mask` (a layer's name or an array of names) a ray on the sprite plane meets, the calling entity's own excluded.",
    )
    .arg("ox", Num)
    .arg("oy", Num)
    .arg("dx", Num)
    .arg("dy", Num)
    .arg("max_dist", Num)
    .arg("mask", Any)
    .returns(MapKind, HIT_2D)
    .run(|call, (ox, oy, dx, dy, max_dist, mask)| {
        cast_2d(call, (ox, oy), (dx, dy), max_dist, Some(&mask))
    });

    m.func(
        "set_velocity_2d",
        "Set a 2D body's velocity on the sprite plane from the next physics step (its z velocity 0).",
    )
    .arg("id", Entity)
    .arg("vx", Num)
    .arg("vy", Num)
    .run(|call, (entity, vx, vy)| {
        let push = Push::Velocity(vec3(vx, vy, 0.0));
        queue_push(call, "set_velocity_2d", entity, push);
    });

    m.func("get_velocity_2d", "A 2D body's velocity.")
        .arg("id", Entity)
        .returns(
            MapKind,
            "#{vx, vy}, or () when it has no 2D body or there is no physics",
        )
        .run(
            |call, (id,)| match physics(call).and_then(|p| p.get_velocity_2d(id)) {
                Some(vel) => {
                    let mut map = Map::new();
                    map.insert("vx".into(), Dynamic::from(vel[0] as f64));
                    map.insert("vy".into(), Dynamic::from(vel[1] as f64));
                    Dynamic::from(map)
                }
                None => Dynamic::UNIT,
            },
        );
}

/// The character controller's move and collider shapes, in `physics`
/// after its rays (they were declared after the 2D functions, in the draw
/// group, before ADR 0116).
fn declare_moves(m: &mut Module<'_>) {
    const MOVED: &str =
        "#{x, y, z, grounded}: where it ended up; () with no physics, transform or character collider";

    m.func(
        "move_character",
        "Move a character's collider by a step, sliding along what its collider's mask meets, from where the entity stands now.",
    )
    .arg("id", Entity)
    .arg("dx", Num)
    .arg("dy", Num)
    .arg("dz", Num)
    .returns(MapKind, MOVED)
    .run(|call, (id, dx, dy, dz)| move_by(call, id, (dx, dy, dz), None));

    m.func(
        "move_character",
        "Move a character's collider by a step, sliding along what is on a layer of `mask` (a layer's name or an array of names) in place of its collider's mask.",
    )
    .arg("id", Entity)
    .arg("dx", Num)
    .arg("dy", Num)
    .arg("dz", Num)
    .arg("mask", Any)
    .returns(MapKind, MOVED)
    .run(|call, (id, dx, dy, dz, mask)| move_by(call, id, (dx, dy, dz), Some(&mask)));

    m.func("get_collider_extents", "The shape and size of an entity's collider.")
        .arg("id", Entity)
        .returns(
            MapKind,
            "#{shape: \"box\", half_x, half_y, half_z}, #{shape: \"sphere\", radius}, #{shape: \"capsule\"|\"cylinder\", radius, half_height} or #{shape: \"mesh\"|\"convex\"|\"heightfield\", half_x, half_y, half_z, centre_x, centre_y, centre_z} (its box); () with no collider or no physics",
        )
        .run(|call, (id,)| {
            use crate::ColliderExtents as E;
            let Some(extents) = physics(call).and_then(|p| p.get_entity_collider_extents(id)) else {
                return Dynamic::UNIT;
            };
            let mut map = Map::new();
            let mut put = |k: &str, v: f32| {
                map.insert(k.into(), Dynamic::from(v as f64));
            };
            let shape = match extents {
                E::Box { half_extents } => {
                    put("half_x", half_extents[0]);
                    put("half_y", half_extents[1]);
                    put("half_z", half_extents[2]);
                    "box"
                }
                E::Sphere { radius } => {
                    put("radius", radius);
                    "sphere"
                }
                E::Capsule {
                    radius,
                    half_height,
                } => {
                    put("radius", radius);
                    put("half_height", half_height);
                    "capsule"
                }
                E::Cylinder {
                    radius,
                    half_height,
                } => {
                    put("radius", radius);
                    put("half_height", half_height);
                    "cylinder"
                }
                E::Mesh {
                    half_extents,
                    centre,
                }
                | E::Convex {
                    half_extents,
                    centre,
                }
                | E::Heightfield {
                    half_extents,
                    centre,
                } => {
                    put("half_x", half_extents[0]);
                    put("half_y", half_extents[1]);
                    put("half_z", half_extents[2]);
                    put("centre_x", centre[0]);
                    put("centre_y", centre[1]);
                    put("centre_z", centre[2]);
                    match extents {
                        E::Mesh { .. } => "mesh",
                        E::Convex { .. } => "convex",
                        _ => "heightfield",
                    }
                }
            };
            map.insert("shape".into(), Dynamic::from(shape.to_string()));
            Dynamic::from(map)
        });
}

/// The simulated joints, in `physics` (it was the `entity` module's until
/// #1617: it asks the simulation, which a run without physics hasn't).
fn declare_joints(m: &mut Module<'_>) {
    m.func(
        "get_joint_position",
        "The simulated joint coordinate from its rest pose: hinge degrees or prismatic metres.",
    )
    .arg("id", Entity)
    .returns(
        Num,
        "the coordinate, or () when there is no physics or no such joint",
    )
    .run(
        |call, (id,)| match physics(call).and_then(|p| p.joint_position(id)) {
            Some(v) => Dynamic::from(v as f64),
            None => Dynamic::UNIT,
        },
    );
}
