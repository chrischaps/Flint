//! A prefab spawned into a live world at run time (#2347): a script's
//! `spawn_prefab`. The scene's own `[prefabs]` instances are expanded before
//! the load (`prefab::expand_prefabs`); this lays one template's entities
//! into a world that is already running, as the load lays a scene's.

use crate::format::{EntityDef, PrefabFile};
use crate::loader::apply_entity;
use crate::prefab::substitute_in_value;
use flint_core::{EntityId, FlintError, Result};
use flint_ecs::FlintWorld;
use flint_schema::SchemaRegistry;
use std::collections::HashMap;

/// Where a spawned prefab's root stands and what it hangs under. A field
/// left `None` keeps the template's.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Placement {
    pub position: Option<[f64; 3]>,
    /// Euler degrees, as `transform.rotation`: given, it replaces the
    /// template's `rotation_quat` too, which would otherwise win
    pub rotation: Option<[f64; 3]>,
    /// `[x, y, z, w]`, as `transform.rotation_quat`
    pub rotation_quat: Option<[f64; 4]>,
    pub scale: Option<[f64; 3]>,
    pub parent: Option<EntityId>,
}

/// What a spawn made: the root, and every entity in the order spawned
/// (the root first), so their ids are consecutive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spawned {
    pub root: EntityId,
    pub entities: Vec<EntityId>,
}

/// The entities one instance of `prefab` named `name` makes, root first,
/// then the template's in name order. A template with one entity at the
/// top (no `parent`) makes that entity the root and calls it `name`; one
/// with several gets a root of its own, `name` with a transform, and they
/// hang under it. Every other entity is `<name>_<its key>`, its parent
/// named the same way, and `${PREFIX}` in a string is `name`.
pub fn instance_entities(prefab: &PrefabFile, name: &str) -> Result<Vec<(String, EntityDef)>> {
    if prefab.entities.is_empty() {
        return Err(FlintError::ParseError(format!(
            "prefab '{}' has no entities",
            prefab.prefab.name
        )));
    }
    for (key, def) in &prefab.entities {
        if let Some(parent) = &def.parent {
            if !prefab.entities.contains_key(parent) {
                return Err(FlintError::ParseError(format!(
                    "prefab '{}': entity '{key}' names the parent '{parent}', which the prefab \
                     doesn't have",
                    prefab.prefab.name
                )));
            }
        }
    }
    let tops: Vec<&String> = prefab
        .entities
        .iter()
        .filter(|(_, def)| def.parent.is_none())
        .map(|(key, _)| key)
        .collect();
    let lone_top = match tops.as_slice() {
        [one] => Some(*one),
        _ => None,
    };
    let named = |key: &str| match lone_top {
        Some(top) if top == key => name.to_string(),
        _ => format!("{name}_{key}"),
    };
    let vars = HashMap::from([("PREFIX".to_string(), name.to_string())]);

    let mut out = Vec::with_capacity(prefab.entities.len() + 1);
    if lone_top.is_none() {
        let mut root = EntityDef::new();
        root.components.insert(
            "transform".to_string(),
            toml::Value::Table(toml::Table::new()),
        );
        out.push((name.to_string(), root));
    }
    let mut rest = Vec::with_capacity(prefab.entities.len());
    for (key, template) in &prefab.entities {
        let mut def = template.clone();
        def.parent = match &def.parent {
            Some(parent) => Some(named(parent)),
            None if lone_top.is_none() => Some(name.to_string()),
            None => None,
        };
        for value in def.components.values_mut() {
            substitute_in_value(value, &vars);
        }
        if lone_top == Some(key) {
            out.insert(0, (named(key), def));
        } else {
            rest.push((named(key), def));
        }
    }
    out.extend(rest);
    Ok(out)
}

/// Spawn an instance of `prefab` named `name` into `world`: every entity
/// as a scene load makes it (archetype defaults, the template's components
/// merged over them, schema defaults), parents linked, then `placement`
/// laid on the root. Ids follow the world's last, root first. Nothing is
/// spawned when a name it would make is taken.
pub fn spawn_prefab(
    world: &mut FlintWorld,
    prefab: &PrefabFile,
    name: &str,
    placement: &Placement,
    registry: &SchemaRegistry,
) -> Result<Spawned> {
    let defs = instance_entities(prefab, name)?;
    if let Some((taken, _)) = defs.iter().find(|(n, _)| world.contains_name(n)) {
        return Err(FlintError::ParseError(format!(
            "spawning prefab '{}' as '{name}': an entity named '{taken}' already exists",
            prefab.prefab.name
        )));
    }
    if let Some(parent) = placement.parent {
        if !world.contains(parent) {
            return Err(FlintError::ParseError(format!(
                "spawning prefab '{}' as '{name}': the parent entity {} doesn't exist",
                prefab.prefab.name,
                parent.raw()
            )));
        }
    }

    let mut entities = Vec::with_capacity(defs.len());
    for (entity_name, _) in &defs {
        entities.push(world.spawn(entity_name.clone())?);
    }
    for ((entity_name, def), id) in defs.iter().zip(&entities) {
        apply_entity(world, *id, entity_name, def, registry)?;
    }
    for (entity_name, def) in &defs {
        if let Some(parent) = &def.parent {
            world.set_parent_by_name(entity_name, parent)?;
        }
    }

    let root = entities[0];
    place(world, root, placement)?;
    Ok(Spawned { root, entities })
}

fn place(world: &mut FlintWorld, root: EntityId, placement: &Placement) -> Result<()> {
    let floats = |v: &[f64]| toml::Value::Array(v.iter().map(|x| toml::Value::Float(*x)).collect());
    if let Some(position) = placement.position {
        world.set_field(root, "transform", "position", floats(&position))?;
    }
    if let Some(rotation) = placement.rotation {
        world.set_field(root, "transform", "rotation", floats(&rotation))?;
        if placement.rotation_quat.is_none() {
            if let Some(toml::Value::Table(transform)) = world.get_component_mut(root, "transform")
            {
                transform.remove("rotation_quat");
            }
        }
    }
    if let Some(quat) = placement.rotation_quat {
        world.set_field(root, "transform", "rotation_quat", floats(&quat))?;
    }
    if let Some(scale) = placement.scale {
        world.set_field(root, "transform", "scale", floats(&scale))?;
    }
    if let Some(parent) = placement.parent {
        world.set_parent(root, parent)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "spawn_tests.rs"]
mod tests;
