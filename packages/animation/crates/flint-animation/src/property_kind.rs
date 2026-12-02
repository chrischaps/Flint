//! Property clips as the core's own clip kind: any TOML component field, on
//! any entity.

use crate::kind::{ClipKind, ClipNews};
use crate::playbacks::Playing;
use crate::property::{advance, AnimationPlayer};
use flint_core::components as comp;
use flint_core::EntityId;
use flint_ecs::FlintWorld;

/// The kind's name.
pub const PROPERTY: &str = "property";

/// The property clips, sampled onto their entity's fields.
///
/// Not one of [`crate::AnimationSystem::kinds`]: it runs before the
/// sequences, and plays a clip on an entity no registered kind plays it on.
#[derive(Default)]
pub struct PropertyKind {
    pub(crate) clips: AnimationPlayer,
}

impl ClipKind for PropertyKind {
    fn name(&self) -> &'static str {
        PROPERTY
    }

    /// Before every registered kind (and before the sequences).
    fn slot(&self) -> u32 {
        0
    }

    fn clip_count(&self) -> usize {
        self.clips.clip_count()
    }

    fn has_clip(&self, clip: &str) -> bool {
        self.clips.has_clip(clip)
    }

    /// Any entity's, by its `animator` (the retired `sprite_animator` plays
    /// flipbooks alone).
    fn duration_of(&self, world: &FlintWorld, entity: EntityId, clip: &str) -> Option<f64> {
        let clip = self.clips.get_clip(clip)?;
        world
            .get_components(entity)?
            .has(comp::ANIMATOR)
            .then_some(clip.duration)
    }

    /// Write each track's sample, and report each event the clip passed
    /// (#1656: they were found and dropped here before), then a one-shot's
    /// end.
    fn advance(
        &mut self,
        world: &mut FlintWorld,
        mut playing: Playing<'_>,
        dt: f64,
        news: &mut ClipNews,
    ) {
        for (entity, state) in playing.iter_mut() {
            let Some(clip) = self.clips.get_clip(&state.clip_name) else {
                continue;
            };
            let Some(result) = advance(state, clip, dt) else {
                continue;
            };
            for event in &result.events {
                news.passed(entity, &clip.name, &event.event_name);
            }
            if result.finished {
                news.ended(entity, &clip.name);
            }
            let Some(mut components) = world.get_components_mut(entity) else {
                continue;
            };
            // Each track writes its field in the field's own type (#1664)
            for (track, value) in clip.tracks.iter().zip(&result.samples) {
                let (component, field) = track.target.field();
                components.set_field(component, field, value.to_toml());
            }
        }
    }

    fn forget(&mut self, _entity: EntityId) {}

    fn clear(&mut self) {}

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}
