//! Node clips and the entities they move: a model's child nodes, found by
//! name. Analogous to `SkeletalSync`, writing child entities' transforms in
//! place of bone matrices for GPU skinning. The playback is the core's.

use crate::node_clip::NodeClip;
use crate::skeletal_clip::JointSample;
use flint_animation::playback_state::Advanced;
use flint_animation::{ClipNews, Playing};
use flint_core::components as comp;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use std::collections::HashMap;

/// Registry of node clips and of the entities with nodes to move
#[derive(Default)]
pub struct NodeSync {
    clips: HashMap<String, NodeClip>,
    /// Per root entity: node_name → child EntityId
    node_maps: HashMap<EntityId, HashMap<String, EntityId>>,
}

impl NodeSync {
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear all node animation state for a scene transition.
    pub fn clear(&mut self) {
        self.clips.clear();
        self.node_maps.clear();
    }

    /// Register a node clip by name
    pub fn add_clip(&mut self, clip: NodeClip) {
        self.clips.insert(clip.name.clone(), clip);
    }

    /// Register a root entity's child node map
    pub fn register_entity(&mut self, entity_id: EntityId, node_map: HashMap<String, EntityId>) {
        self.node_maps.insert(entity_id, node_map);
    }

    /// Number of registered node clips
    pub fn clip_count(&self) -> usize {
        self.clips.len()
    }

    /// Return the names of all registered node clips
    pub fn clip_names(&self) -> Vec<String> {
        self.clips.keys().cloned().collect()
    }

    /// The length of `clip` on `entity`, if it moves its nodes: the entity
    /// has a node map and an `animator`, and no `skeleton` (the skeletal
    /// kind's).
    pub fn duration_on(&self, world: &FlintWorld, entity: EntityId, clip: &str) -> Option<f64> {
        if !self.node_maps.contains_key(&entity) {
            return None;
        }
        let components = world.get_components(entity)?;
        if !components.has(comp::ANIMATOR) || components.has(comp::SKELETON) {
            return None;
        }
        self.get_clip_duration(clip)
    }

    /// Get the duration of a clip by name
    pub fn get_clip_duration(&self, clip_name: &str) -> Option<f64> {
        self.clips.get(clip_name).map(|c| c.duration)
    }

    /// Advance each playback and write transforms to its child entities,
    /// telling `news` each one-shot that reached its end (#1685).
    pub fn advance(
        &self,
        world: &mut FlintWorld,
        mut playing: Playing<'_>,
        dt: f64,
        news: &mut ClipNews,
    ) {
        for (entity_id, state) in playing.iter_mut() {
            let Some(clip) = self.clips.get(&state.clip_name) else {
                continue;
            };
            let Some(node_map) = self.node_maps.get(&entity_id) else {
                continue;
            };

            if state.advance_time(clip.duration, dt) == Advanced::Finished {
                news.ended(entity_id, &clip.name);
            }

            // Sample and apply each node track
            for track in &clip.node_tracks {
                let Some(&child_entity_id) = node_map.get(&track.node_name) else {
                    continue;
                };

                // Write to child entity's transform
                apply_sampled_value(world, child_entity_id, track.curve.sample(state.time));
            }
        }
    }
}

/// Write a sampled animation value to an entity's transform component.
///
/// Uses `world.set_field()` which creates the component if needed and
/// maintains the component index.
fn apply_sampled_value(world: &mut FlintWorld, entity_id: EntityId, value: JointSample) {
    let floats =
        |v: &[f32]| toml::Value::Array(v.iter().map(|c| toml::Value::Float(*c as f64)).collect());
    let (field, value) = match value {
        JointSample::Translation(t) => ("position", floats(&t)),
        JointSample::Rotation(r) => ("rotation_quat", floats(&r)),
        JointSample::Scale(s) => ("scale", floats(&s)),
    };
    let _ = world.set_field(entity_id, comp::TRANSFORM, field, value);
}
