//! The `physics` and `physics_2d` modules: rays against colliders, the
//! sprite plane's rectangle query and 2D bodies' velocities (ADR 0116).
//! Rays and character moves take a layer mask (#729): a layer's name or a
//! list of names from the project's `[project.physics] layers`. A
//! collider's own layer and mask change with `set_collision_layer` and
//! `set_collision_mask`, heard at the next step (#1221).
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
use crate::{EntityRaycastHit, LayerMask, PhysicsSystem, Push, QueryOptions};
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

/// What a query's last argument asks (#2348): a mask (a layer's name or an
/// array of names) or an options map `#{mask, ignore, sensors}`. The
/// calling entity's own collider is always left out; `sensors` is what a
/// query does unsaid (a ray has always met them, the shape queries don't).
fn read_query(
    call: &Call,
    physics: &PhysicsSystem,
    last: Option<&Dynamic>,
    sensors: bool,
) -> CallResult<QueryOptions> {
    let mut options = QueryOptions::new()
        .with_sensors(sensors)
        .ignoring(call.ctx_ref().current_entity);
    let Some(last) = last else {
        return Ok(options);
    };
    let Some(map) = last.read_lock::<Map>() else {
        return Ok(options.with_mask(Some(read_mask(call, physics, last)?)));
    };
    for (key, value) in map.iter() {
        match key.as_str() {
            "mask" => options.mask = Some(read_mask(call, physics, value)?),
            "ignore" => read_ignore(call, value, &mut options.ignore)?,
            "sensors" => {
                options.sensors = value.as_bool().map_err(|_| {
                    call.error(format!(
                        "`sensors` is true or false, not a {}",
                        value.type_name()
                    ))
                })?
            }
            other => {
                return Err(call.error(format!(
                    "`{other}` is not a query option: they are mask, ignore and sensors"
                )))
            }
        }
    }
    Ok(options)
}

/// `ignore`: an entity or an array of entities.
fn read_ignore(
    call: &Call,
    value: &Dynamic,
    into: &mut Vec<flint_core::EntityId>,
) -> CallResult<()> {
    let one = |v: &Dynamic| match v.as_int() {
        Ok(id) if id >= 0 => Ok(flint_core::EntityId::from_raw(id as u64)),
        _ => Err(call.error(format!(
            "`ignore` is an entity or an array of entities; found {} ({})",
            v,
            v.type_name()
        ))),
    };
    if let Some(list) = value.read_lock::<rhai::Array>() {
        for v in list.iter() {
            into.push(one(v)?);
        }
    } else {
        into.push(one(value)?);
    }
    Ok(())
}

/// A ray in 3D from a script: the calling entity's own collider left out.
fn cast_3d(
    call: &Call,
    (ox, oy, oz): (f64, f64, f64),
    (dx, dy, dz): (f64, f64, f64),
    max_dist: f64,
    last: Option<&Dynamic>,
) -> CallResult<Dynamic> {
    let Some(physics) = physics(call) else {
        return Ok(Dynamic::UNIT);
    };
    let options = read_query(call, physics, last, true)?;
    Ok(physics
        .raycast_with(
            vec3(ox, oy, oz),
            vec3(dx, dy, dz),
            max_dist as f32,
            &options,
        )
        .map_or(Dynamic::UNIT, hit_3d))
}

/// A number a query's shape is measured by: finite and not negative.
fn size(call: &Call, name: &str, v: f64) -> CallResult<f32> {
    if v.is_finite() && v >= 0.0 {
        Ok(v as f32)
    } else {
        Err(call.error(format!("`{name}` is a size, a number 0 or more; found {v}")))
    }
}

/// A sphere swept from a script (#2348).
fn sweep_sphere(
    call: &Call,
    origin: [f32; 3],
    direction: [f32; 3],
    (max_dist, radius): (f64, f64),
    last: Option<&Dynamic>,
) -> CallResult<Dynamic> {
    let radius = size(call, "radius", radius)?;
    let max_dist = size(call, "max_dist", max_dist)?;
    let Some(physics) = physics(call) else {
        return Ok(Dynamic::UNIT);
    };
    let options = read_query(call, physics, last, false)?;
    Ok(physics
        .sphere_cast(origin, direction, max_dist, radius, &options)
        .map_or(Dynamic::UNIT, hit_3d))
}

/// The shape an overlap asks about.
enum Volume {
    Sphere(f32),
    Box([f32; 3]),
}

/// What a sphere or a box overlaps, from a script (#2348): the entities in
/// name order, as every entity list is.
fn overlap(
    call: &Call,
    centre: [f32; 3],
    volume: Volume,
    last: Option<&Dynamic>,
) -> CallResult<rhai::Array> {
    let Some(physics) = physics(call) else {
        return Ok(rhai::Array::new());
    };
    let options = read_query(call, physics, last, false)?;
    let found = match volume {
        Volume::Sphere(r) => physics.overlap_sphere(centre, r, &options),
        Volume::Box(h) => physics.overlap_box(centre, h, &options),
    };
    let found = call.world()?.in_name_order(found);
    Ok(found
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
        "The nearest collider a ray meets, the calling entity's own excluded, on a layer of `mask` (a layer's name or an array of names), or as an options map says: `#{mask, ignore, sensors}`, `ignore` an entity or an array of them to pass through, `sensors` false to pass through sensors (a ray meets them unsaid).",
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

    declare_shape_queries(m);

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

/// A sphere swept and what a sphere or a box overlaps (#2348), each with
/// the plain call and one whose last argument is a mask or an options map.
fn declare_shape_queries(m: &mut Module<'_>) {
    /// What the last argument of a masked call is, in its doc.
    macro_rules! options {
        () => {
            "`mask` (a layer's name or an array of names) or an options map `#{mask, ignore, sensors}`: `ignore` an entity or an array of them to pass through, `sensors` true to count sensors"
        };
    }
    const SPHERE_HIT: &str = "#{entity, distance, point_x, point_y, point_z, normal_x, normal_y, normal_z}: `distance` how far the centre went, in metres (0 when it starts touching), `point` where it touched, `normal` the surface there facing the sphere; () for no hit or no physics";
    const FOUND: &str = "their ids, in name order; empty with no physics";

    for masked in [false, true] {
        let f = m.func(
            "sphere_cast",
            if masked {
                concat!("The first collider a sphere of `radius` meets swept along a direction for `max_dist` metres, the calling entity's own passed through; the last argument is ", options!(), ".")
            } else {
                "The first collider a sphere of `radius` meets swept along a direction (any length) for `max_dist` metres, the calling entity's own and sensors passed through: a bolt with width, a wingtip's sweep. Run on the last physics step's colliders."
            },
        )
        .arg("ox", Num)
        .arg("oy", Num)
        .arg("oz", Num)
        .arg("dx", Num)
        .arg("dy", Num)
        .arg("dz", Num)
        .arg("max_dist", Num)
        .arg("radius", Num);
        if masked {
            f.arg("mask", Any).returns(MapKind, SPHERE_HIT).run(
                |call, (ox, oy, oz, dx, dy, dz, max_dist, radius, mask)| {
                    let (o, d) = (vec3(ox, oy, oz), vec3(dx, dy, dz));
                    sweep_sphere(call, o, d, (max_dist, radius), Some(&mask))
                },
            );
        } else {
            f.returns(MapKind, SPHERE_HIT).run(
                |call, (ox, oy, oz, dx, dy, dz, max_dist, radius)| {
                    let (o, d) = (vec3(ox, oy, oz), vec3(dx, dy, dz));
                    sweep_sphere(call, o, d, (max_dist, radius), None)
                },
            );
        }
    }

    m.func(
        "overlap_sphere",
        "Every entity whose collider touches a sphere, the calling entity's own and sensors left out: a blast radius, the enemies near me. As of the last physics step.",
    )
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .arg("radius", Num)
    .returns(Array, FOUND)
    .run(|call, (x, y, z, r)| {
        let r = size(call, "radius", r)?;
        overlap(call, vec3(x, y, z), Volume::Sphere(r), None)
    });

    m.func(
        "overlap_sphere",
        concat!("Every entity whose collider touches a sphere, the calling entity's own left out; the last argument is ", options!(), "."),
    )
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .arg("radius", Num)
    .arg("mask", Any)
    .returns(Array, FOUND)
    .run(|call, (x, y, z, r, mask)| {
        let r = size(call, "radius", r)?;
        overlap(call, vec3(x, y, z), Volume::Sphere(r), Some(&mask))
    });

    m.func(
        "overlap_box",
        "Every entity whose collider touches a box of half extents `hx`, `hy`, `hz` lined up with the world's axes, the calling entity's own and sensors left out: is there room here to spawn. The 3D `overlap_rect`.",
    )
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .arg("hx", Num)
    .arg("hy", Num)
    .arg("hz", Num)
    .returns(Array, FOUND)
    .run(|call, (x, y, z, hx, hy, hz)| {
        let h = [size(call, "hx", hx)?, size(call, "hy", hy)?, size(call, "hz", hz)?];
        overlap(call, vec3(x, y, z), Volume::Box(h), None)
    });

    m.func(
        "overlap_box",
        concat!("Every entity whose collider touches a box of half extents lined up with the world's axes, the calling entity's own left out; the last argument is ", options!(), "."),
    )
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .arg("hx", Num)
    .arg("hy", Num)
    .arg("hz", Num)
    .arg("mask", Any)
    .returns(Array, FOUND)
    .run(|call, (x, y, z, hx, hy, hz, mask)| {
        let h = [size(call, "hx", hx)?, size(call, "hy", hy)?, size(call, "hz", hz)?];
        overlap(call, vec3(x, y, z), Volume::Box(h), Some(&mask))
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
