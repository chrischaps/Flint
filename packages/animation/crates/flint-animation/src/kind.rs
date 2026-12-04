//! The clip-kind seam (ADR 0139 section 5): what a package that animates
//! something the core doesn't name plugs into [`crate::AnimationSystem`].
//!
//! The core plays property clips itself. A registered kind is the part that
//! knows what its clips drive: the `rig` package's skeletal kind writes a
//! skeleton's joints and its node kind a model's child nodes (#1621), the
//! `flipbook` package's writes `sprite.source_rect` (#1620). A kind holds no
//! playback: the core keeps one [`ClipPlaybackState`] an animator entity and
//! runs the one `animator` rule set on it ([`crate::playbacks`], #1671), on
//! the one clock ([`ClipPlaybackState::advance_time`]), so a sprite pauses,
//! resumes, loops and replays as a skinned character does. The kind says
//! which clips it plays on an entity ([`ClipKind::duration_of`]), then
//! samples its entities' states and writes ([`ClipKind::advance`]).
//!
//! Kinds run after the core's property clips and sequences at fixed slots
//! ([`ClipKind::slot`]), whatever order their packages registered in, so a
//! game with every package on steps exactly as before the split: property,
//! sequences, skeletal ([`SLOT_SKELETAL`]), node ([`SLOT_NODE`]), flipbook
//! ([`SLOT_FLIPBOOK`]).

use crate::playback_state::ClipPlaybackState;
use crate::playbacks::Playing;
use flint_core::EntityId;
use flint_ecs::FlintWorld;

/// The skeletal kind's place in the frame: first after the sequences, which
/// write the animator fields it reads that frame.
pub const SLOT_SKELETAL: u32 = 10;
/// The node kind's: after the skeletal kind, as the node tier always ran.
pub const SLOT_NODE: u32 = 20;
/// The flipbook kind's: last.
pub const SLOT_FLIPBOOK: u32 = 30;

/// A skinned entity's bone matrices, one a joint.
pub type BoneMatrices = [[[f32; 4]; 4]];

/// What [`ClipKind::skins`] hands each skinned entity to: its id, its
/// model's asset and its bones once computed.
pub type EachSkin<'a> = dyn FnMut(EntityId, &str, Option<&BoneMatrices>) + 'a;

/// A one-shot that reached its end this frame, of any kind: scripts hear it
/// as `on_animation_end(clip)` on the entity's script (ADR 0139 section 8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipEnd {
    pub entity_id: EntityId,
    pub clip_name: String,
}

/// A clip passed one of its events this frame, of any kind (a property
/// clip's `events`, a flipbook frame's `event`): scripts hear it as
/// `on_animation_event(clip, event)` on the entity's script (ADR 0139
/// section 8, #1656).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipEvent {
    pub entity_id: EntityId,
    pub clip_name: String,
    pub event: String,
}

/// What playback says while it moves the clock: the one stream every kind
/// reports into (ADR 0139 section 8), drained by the host once a frame.
/// Events come before ends: a one-shot passes its last event, then ends.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClipNews {
    /// One-shots that reached their end
    pub ends: Vec<ClipEnd>,
    /// Clip events passed, in the order they were passed
    pub events: Vec<ClipEvent>,
}

impl ClipNews {
    /// A one-shot of `clip` on `entity` ended.
    pub fn ended(&mut self, entity_id: EntityId, clip: &str) {
        self.ends.push(ClipEnd {
            entity_id,
            clip_name: clip.to_string(),
        });
    }

    /// `clip` on `entity` passed its event `event`.
    pub fn passed(&mut self, entity_id: EntityId, clip: &str, event: &str) {
        self.events.push(ClipEvent {
            entity_id,
            clip_name: clip.to_string(),
            event: event.to_string(),
        });
    }

    /// Forget everything (a seek's replay says nothing).
    pub fn clear(&mut self) {
        self.ends.clear();
        self.events.clear();
    }
}

/// A kind of clip a package plays on the core's clock.
pub trait ClipKind: Send + std::any::Any {
    /// For logs and the load line: `"flipbook"`.
    fn name(&self) -> &'static str;

    /// Where it runs in the frame, lowest first ([`SLOT_SKELETAL`],
    /// [`SLOT_NODE`], [`SLOT_FLIPBOOK`]); kinds of one slot run in the
    /// order they were added.
    fn slot(&self) -> u32;

    /// Clips it has registered.
    fn clip_count(&self) -> usize;

    /// Whether it knows a clip of this name.
    fn has_clip(&self, clip: &str) -> bool;

    /// Take in entities it hasn't met, before the rules run: a cutout root's
    /// bones and clip file. Nothing, by default.
    fn meet(&mut self, _world: &FlintWorld) {}

    /// The length of `clip`, in seconds, if this kind plays it on `entity`:
    /// the clip is one of its own, and the entity has what the kind writes
    /// (a skeleton, a node map, a sprite). What decides which kind plays an
    /// entity's clip, so it answers by the entity, not the name alone.
    fn duration_of(&self, world: &FlintWorld, entity: EntityId, clip: &str) -> Option<f64>;

    /// Whether `clip` may loop (a flipbook's `loop_mode = "once"` may not),
    /// asked together with the animator's `loop`. It may, by default.
    fn loops(&self, _clip: &str) -> bool {
        true
    }

    /// Whether it composes an animator's layers over the base clip. A kind
    /// that doesn't plays the base alone, and a layer written on an entity
    /// it plays is reported once.
    fn composes(&self) -> bool {
        false
    }

    /// The rules have just run on an entity this kind plays: what the kind
    /// itself reads from the animator, put on the state (the rig's layers; a
    /// flipbook's cut for a crossfade). `started` is true when the kind
    /// takes the entity up. Nothing, by default.
    fn follow(
        &mut self,
        _world: &FlintWorld,
        _entity: EntityId,
        _state: &mut ClipPlaybackState,
        _started: bool,
    ) {
    }

    /// Move every playback of its own `dt` seconds on, write what the kind
    /// drives, and report to `news` each clip event passed
    /// ([`ClipNews::passed`]) and each one-shot that ended
    /// ([`ClipNews::ended`]). The core then tells each animator what the
    /// runtime changed.
    fn advance(
        &mut self,
        world: &mut FlintWorld,
        playing: Playing<'_>,
        dt: f64,
        news: &mut ClipNews,
    );

    /// After every kind has advanced (the player's `Stage::Pose`, a
    /// capture's step): what reads the finished pose and writes the world.
    /// The rig's skeletal kind publishes bone probes and solves two-bone IK
    /// here. Nothing, by default.
    fn pose(&mut self, _world: &mut FlintWorld) {}

    /// Each skinned entity it poses, with its model's asset and its bone
    /// matrices once computed: what the host hands the renderer. None, by
    /// default.
    fn skins(&self, _each: &mut EachSkin) {}

    /// Every texture its clips draw an entity from, once each: what the
    /// host loads with the scene's own (a flipbook clip's sheet, which it
    /// puts on the sprite when the clip starts, #1657), so a clip's first
    /// frame draws from the sheet it names. None, by default.
    fn textures(&self) -> Vec<String> {
        Vec::new()
    }

    /// Let go of what it keeps beside an entity's playback (a weight fading,
    /// a flipbook's place in its frames): another kind plays it now, a seek
    /// replays it from the start, or it is gone.
    fn forget(&mut self, entity: EntityId);

    /// Let go of it for every entity (a scene transition).
    fn clear(&mut self);

    /// The kind itself, for its package's own calls
    /// ([`crate::AnimationSystem::kind_of`]).
    fn as_any(&self) -> &dyn std::any::Any;

    /// [`Self::as_any`], to change it.
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any;
}
