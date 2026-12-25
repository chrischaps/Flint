//! Skeletal clips and the skeletons they pose: sampling, crossfades, layers
//! and bone matrices. The playback is the core's ([`flint_animation::playbacks`],
//! #1671), handed in an entity at a time.

use crate::blend::{
    blend_joint, blend_poses, quat_conjugate, quat_mul, quat_normalize, quat_slerp,
};
use crate::fit::{ClipShelf, Misfit};
use crate::skeletal_clip::{JointSample, SkeletalClip};
use crate::skeleton::{JointPose, Skeleton};
use flint_animation::animator;
use flint_animation::playback_state::{Advanced, AnimLayer, ClipPlaybackState, LayerMode};
use flint_animation::ClipNews;
use flint_core::components as comp;
use flint_core::tween::{Easing, Tween};
use flint_core::EntityId;
use flint_ecs::ComponentView;
use flint_ecs::FlintWorld;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// `last_writer` value for a joint nothing animated this frame (rest pose).
pub const WRITER_REST: u8 = u8::MAX;
/// `last_writer` value for a joint written by the base clip / crossfade.
pub const WRITER_BASE: u8 = 0;

/// Per-joint bookkeeping of how the last pose was composed — the data the
/// previewer colours its skeleton overlay with.
#[derive(Debug, Clone, Default)]
pub struct LayerContribution {
    /// Per joint: [`WRITER_BASE`], `n` = layer `n-1` wrote it last, or
    /// [`WRITER_REST`] if nothing keyed it.
    pub last_writer: Vec<u8>,
    /// `[layer][joint]` effective weight applied (0 when masked, un-keyed,
    /// muted or inactive).
    pub weights: Vec<Vec<f32>>,
    /// `[layer][joint]` whether the layer's clip keys the joint at all.
    pub keyed: Vec<Vec<bool>>,
    /// `[layer][joint]` resolved mask (all `true` when no mask is set).
    pub mask_bits: Vec<Vec<bool>>,
    /// Mask strings the `mask_bits` were resolved from (cache key).
    mask_keys: Vec<String>,
}

impl LayerContribution {
    fn reset(&mut self, layer_count: usize, joint_count: usize) {
        self.last_writer.clear();
        self.last_writer.resize(joint_count, WRITER_REST);
        self.weights.resize_with(layer_count, Vec::new);
        self.keyed.resize_with(layer_count, Vec::new);
        self.mask_bits.resize_with(layer_count, Vec::new);
        self.mask_keys.resize_with(layer_count, String::new);
        self.weights.truncate(layer_count);
        self.keyed.truncate(layer_count);
        self.mask_bits.truncate(layer_count);
        self.mask_keys.truncate(layer_count);
        for li in 0..layer_count {
            self.weights[li].clear();
            self.weights[li].resize(joint_count, 0.0);
            self.keyed[li].clear();
            self.keyed[li].resize(joint_count, false);
        }
    }

    /// Weight layer `li` applied to `joint`, 0 if out of range.
    pub fn weight(&self, li: usize, joint: usize) -> f32 {
        self.weights
            .get(li)
            .and_then(|w| w.get(joint))
            .copied()
            .unwrap_or(0.0)
    }

    pub fn is_keyed(&self, li: usize, joint: usize) -> bool {
        self.keyed
            .get(li)
            .and_then(|k| k.get(joint))
            .copied()
            .unwrap_or(false)
    }

    pub fn in_mask(&self, li: usize, joint: usize) -> bool {
        self.mask_bits
            .get(li)
            .and_then(|m| m.get(joint))
            .copied()
            .unwrap_or(false)
    }
}

/// Registry of skeletal clips and of each entity's skeleton and pose
#[derive(Default)]
pub struct SkeletalSync {
    /// The clips by name, each fitted to the bodies that play it (#2440)
    clips: ClipShelf,
    skeletons: HashMap<EntityId, Skeleton>,
    /// Entities whose crossfade finished this frame. The ECS `blend_target`
    /// field must be cleared for them (see [`Self::write_back`]) — otherwise
    /// the next `Animator::apply_to` sees a target that no longer matches the
    /// (now-cleared) runtime target and re-arms the same crossfade forever.
    completed_blends: HashSet<EntityId>,
    /// Per-joint composition bookkeeping from the last `advance_and_compute`.
    contributions: HashMap<EntityId, LayerContribution>,
    /// Runtime-only per-layer mute flags (previewer solo/mute). Kept out of
    /// `ClipPlaybackState` so following the animator never clobbers them.
    mutes: HashMap<EntityId, Vec<bool>>,
    /// Rotations put on joints by hand (the previewer's bone posing), `[entity]
    /// [joint]`, on top of whatever the clips and layers say.
    joint_offsets: HashMap<EntityId, BTreeMap<usize, [f32; 4]>>,
    /// Which of those offsets the world's `skeleton.joint_rotations` put
    /// there (#2362, [`Self::follow_joint_turns`]), so a turn the world
    /// drops is given back while the previewer's own stay.
    turned: HashMap<EntityId, BTreeSet<usize>>,
    /// In-flight layer weight ramps, `[entity][layer]`. Like `mutes`, kept
    /// outside the playback state: [`Self::follow`] copies every layer's
    /// weight from the ECS each frame, so the ramp is *driven* by the ECS
    /// (`fade_target` + `fade_duration`) and the ramped weight is written
    /// back each frame (see [`Self::write_back`]) — the same contract as
    /// `blend_target`.
    fades: HashMap<EntityId, Vec<Option<LayerFade>>>,
    /// `(entity, layer)` fades that finished this frame; `write_back`
    /// zeroes their ECS `fade_duration` so the next sync doesn't re-arm.
    completed_fades: Vec<(EntityId, usize)>,
}

/// One layer weight ramp: the engine's one tween (#734), eased as the
/// layer's `fade_easing` says.
type LayerFade = Tween<f32>;

/// A ramp for `layer`'s fade, from `weight`.
fn fade_for(weight: f32, layer: &AnimLayer) -> LayerFade {
    let seconds = f64::from(layer.fade_duration);
    Tween::new(weight, layer.fade_target, seconds, layer.fade_easing)
}

/// Whether `fade` is the ramp `layer` asks for, so a sync that sees it again
/// leaves it running.
fn is_layer_fade(fade: &LayerFade, layer: &AnimLayer) -> bool {
    *fade.target() == layer.fade_target
        && fade.seconds() == f64::from(layer.fade_duration)
        && fade.easing() == layer.fade_easing
}

/// Turn `skeleton`'s local poses by `offsets`. Callers restore the poses after
/// computing matrices, as they do for layers, so turns never accumulate.
fn apply_joint_offsets(skeleton: &mut Skeleton, offsets: &BTreeMap<usize, [f32; 4]>) {
    for (&joint, offset) in offsets {
        if let Some(pose) = skeleton.local_poses.get_mut(joint) {
            pose.rotation = quat_normalize(&quat_mul(&pose.rotation, offset));
        }
    }
}

impl SkeletalSync {
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear all skeletal animation state for a scene transition.
    pub fn clear(&mut self) {
        self.clips.clear();
        self.skeletons.clear();
        self.completed_blends.clear();
        self.contributions.clear();
        self.mutes.clear();
        self.joint_offsets.clear();
        self.turned.clear();
        self.fades.clear();
        self.completed_fades.clear();
    }

    /// Parse the `animator.layers` array, falling back to the legacy
    /// `layer_clip` / `layer_weight` pair as a single additive layer.
    pub fn read_layers(animator: &ComponentView<'_>) -> Vec<AnimLayer> {
        animator::layers(animator)
    }

    /// Copy the ECS layer list onto the runtime state. Weight/mode/mask/
    /// speed are live dials; a clip change restarts that layer's clock.
    ///
    /// A layer with `fade_duration > 0` starts (or continues) a weight
    /// ramp in `fades` instead of copying its weight: the ramp owns the
    /// weight until it completes. Any other weight write cancels the ramp.
    fn apply_ecs_layers(
        state: &mut ClipPlaybackState,
        animator: &ComponentView<'_>,
        fades: &mut Vec<Option<LayerFade>>,
    ) {
        let ecs = Self::read_layers(animator);
        state.layers.truncate(ecs.len());
        fades.resize(ecs.len(), None);
        for (i, incoming) in ecs.into_iter().enumerate() {
            let fading = incoming.fade_duration > 0.0;
            if let Some(cur) = state.layers.get_mut(i) {
                let fade = fading.then(|| match &fades[i] {
                    Some(running) if is_layer_fade(running, &incoming) => *running,
                    _ => fade_for(cur.weight, &incoming),
                });
                if cur.clip != incoming.clip {
                    cur.clip = incoming.clip;
                    cur.time = 0.0;
                }
                cur.mode = incoming.mode;
                cur.mask = incoming.mask;
                cur.speed = incoming.speed;
                cur.fade_target = incoming.fade_target;
                cur.fade_duration = incoming.fade_duration;
                cur.fade_easing = incoming.fade_easing;
                if fade.is_none() {
                    cur.weight = incoming.weight;
                }
                fades[i] = fade;
            } else {
                if fading {
                    fades[i] = Some(fade_for(incoming.weight, &incoming));
                }
                state.layers.push(incoming);
            }
        }
    }

    /// Turn a joint by `rotation` in its own frame, on top of what the clips
    /// say, or give it back with `None`. Bone matrices are recomputed here, so
    /// this works on a skeleton with no clip to advance it.
    pub fn set_joint_offset(
        &mut self,
        entity_id: EntityId,
        joint: usize,
        rotation: Option<[f32; 4]>,
    ) {
        let offsets = self.joint_offsets.entry(entity_id).or_default();
        match rotation {
            Some(q) => offsets.insert(joint, q),
            None => offsets.remove(&joint),
        };
        self.pose_offsets_now(entity_id);
    }

    /// The bone matrices of the pose as it stands with its joint offsets
    /// on: what a skeleton no clip advances shows once a turn changes. It
    /// is the composed pose from then on, so two-bone IK on the skin
    /// (#2363) starts from the turn instead of undoing it.
    pub fn pose_offsets_now(&mut self, entity_id: EntityId) {
        let Some(skeleton) = self.skeletons.get_mut(&entity_id) else {
            return;
        };
        let held = skeleton.local_poses.clone();
        if let Some(offsets) = self.joint_offsets.get(&entity_id) {
            apply_joint_offsets(skeleton, offsets);
        }
        skeleton.compute_bone_matrices();
        skeleton.posed = std::mem::replace(&mut skeleton.local_poses, held);
    }

    /// Make the joints the world turns (`skeleton.joint_rotations`, #2362)
    /// the entity's turned joints: each of `turns` (a joint and its
    /// rotation in its own frame) set, and a joint the world turned before
    /// and no longer does given back. Offsets set by hand
    /// ([`Self::set_joint_offset`]) on other joints stay. Returns whether
    /// any offset changed; the matrices are the caller's to recompute
    /// ([`Self::advance_and_compute`], or [`Self::pose_offsets_now`] for a
    /// skeleton no clip advances).
    pub fn follow_joint_turns(&mut self, entity_id: EntityId, turns: &[(usize, [f32; 4])]) -> bool {
        if turns.is_empty() && !self.turned.contains_key(&entity_id) {
            return false;
        }
        let had = self.turned.remove(&entity_id).unwrap_or_default();
        let offsets = self.joint_offsets.entry(entity_id).or_default();
        let mut changed = false;
        let mut now = BTreeSet::new();
        for &(joint, rotation) in turns {
            now.insert(joint);
            if offsets.get(&joint) != Some(&rotation) {
                offsets.insert(joint, rotation);
                changed = true;
            }
        }
        for joint in had.difference(&now) {
            changed |= offsets.remove(joint).is_some();
        }
        if !now.is_empty() {
            self.turned.insert(entity_id, now);
        }
        changed
    }

    /// The joints turned by [`Self::set_joint_offset`].
    pub fn joint_offsets(&self, entity_id: &EntityId) -> Option<&BTreeMap<usize, [f32; 4]>> {
        self.joint_offsets.get(entity_id)
    }

    /// Register a skeletal clip by name, to play as it is written on whatever
    /// skeleton asks for it
    pub fn add_clip(&mut self, clip: SkeletalClip) {
        self.clips.add(clip, None);
    }

    /// Register a skeletal clip by name with the skeleton it was made for: on
    /// that one it plays as it is written, on another fitted to it (#2440)
    pub fn add_clip_made_for(&mut self, clip: SkeletalClip, skeleton: &Skeleton) {
        self.clips.add(clip, Some(skeleton));
    }

    /// How much taller the entity stands than the body the clip was made for,
    /// 1 on its own
    pub fn clip_size(&self, entity_id: &EntityId, clip: &str) -> f32 {
        self.clips.size(entity_id, clip)
    }

    /// The clips' joints that bodies they were put on hadn't got, since the
    /// last call
    pub fn take_misfits(&mut self) -> Vec<Misfit> {
        self.clips.take_misfits()
    }

    /// Register a skeleton for an entity
    pub fn add_skeleton(&mut self, entity_id: EntityId, skeleton: Skeleton) {
        self.clips.embody(entity_id, &skeleton);
        self.skeletons.insert(entity_id, skeleton);
    }

    /// Number of registered skeletal clips
    pub fn clip_count(&self) -> usize {
        self.clips.len()
    }

    /// Return the names of all registered skeletal clips
    pub fn clip_names(&self) -> Vec<String> {
        self.clips.names().cloned().collect()
    }

    /// Let go of an entity's layer ramps (its playback starts again, or is
    /// another kind's)
    pub fn forget(&mut self, entity_id: &EntityId) {
        self.fades.remove(entity_id);
        self.completed_fades.retain(|(e, _)| e != entity_id);
        self.completed_blends.remove(entity_id);
    }

    /// Check if an entity has a skeleton registered
    pub fn has_skeleton(&self, entity_id: &EntityId) -> bool {
        self.skeletons.contains_key(entity_id)
    }

    /// The `animator` rules have run on `state`: put its layers on it, and
    /// when the playback just `started` say if it stands still.
    pub fn follow(
        &mut self,
        world: &FlintWorld,
        entity_id: EntityId,
        state: &mut ClipPlaybackState,
        started: bool,
    ) {
        // A resolved clip that is not playing holds its first frame
        // forever. Both flags default to false, and TOML makes it
        // easy to strand them on a neighbouring component table (a
        // key after the next [table] header belongs to THAT table)
        // — which reads as "the animation is stuck on one frame"
        // with nothing else to explain it. Say so rather than render
        // a statue in silence.
        if started && !state.playing {
            log::warn!(
                "entity {:?} has animator clip '{}' but playing=false and \
                 autoplay=false — it will hold its first frame. Check that \
                 `playing`/`autoplay` are under [entities.<name>.animator].",
                entity_id,
                state.clip_name
            );
        }
        // Layers follow the ECS every frame (weights are live dials;
        // changing a clip restarts that layer's clock).
        let view = world.view(entity_id, comp::ANIMATOR);
        if view.exists() {
            let fades = self.fades.entry(entity_id).or_default();
            Self::apply_ecs_layers(state, &view, fades);
        }
    }

    /// Advance one entity's playback and compute its bone matrices.
    /// Handles crossfade blending when `blend_target` is set.
    ///
    /// A one-shot that reaches its end is told to `news` (#1685), unless a
    /// crossfade away from it is under way: the script already chose what
    /// plays next. A crossfade that settles and a loop that wraps say
    /// nothing.
    pub fn advance_and_compute(
        &mut self,
        entity_id: EntityId,
        state: &mut ClipPlaybackState,
        dt: f64,
        news: &mut ClipNews,
    ) {
        // A clip made for another body is fitted to this one the first time
        // it is asked for; from there on it is a lookup
        for name in [&state.clip_name, &state.blend_target]
            .into_iter()
            .chain(state.layers.iter().map(|l| &l.clip))
        {
            self.clips.fit(entity_id, name);
        }
        let Some(clip) = self.clips.worn(&entity_id, &state.clip_name) else {
            return;
        };
        let Some(skeleton) = self.skeletons.get_mut(&entity_id) else {
            return;
        };

        if state.advance_time(clip.duration, dt) == Advanced::Finished
            && state.blend_target.is_empty()
        {
            news.ended(entity_id, &clip.name);
        }

        // Start from the rest pose every frame. Clips are sparse (an
        // exporter drops tracks that hold the rest value), so a joint
        // the current clip doesn't key must read as "rest" — not as
        // whatever the *previous* clip left in the persistent buffer.
        // Otherwise walk → idle leaves the legs frozen mid-stride.
        if skeleton.rest_poses.len() == skeleton.local_poses.len() {
            skeleton.local_poses.clone_from(&skeleton.rest_poses);
        }

        // Sample current clip into local_poses
        Self::sample_clip_into_poses(clip, state.time, &mut skeleton.local_poses);

        // Handle crossfade blending
        let is_blending = !state.blend_target.is_empty() && state.blend_duration > 0.0;

        if is_blending {
            let target_clip_name = state.blend_target.clone();
            if let Some(target_clip) = self.clips.worn(&entity_id, &target_clip_name) {
                state.blend_elapsed += dt as f32;
                // The time is linear; the weight eases (#1248). The
                // fade lands when the time is up, not when an easing
                // that rounds to 1 early says so.
                let through = Easing::Linear.over(state.blend_elapsed, state.blend_duration);
                let blend_weight = state.blend_easing.apply_f32(through);

                // Sample the target clip over the REST pose (same sparse-
                // clip rule as above) so joints the target doesn't key
                // blend toward rest instead of sticking at the old clip.
                let joint_count = skeleton.joint_count();
                let mut target_poses: Vec<JointPose> = if skeleton.rest_poses.len() == joint_count {
                    skeleton.rest_poses.clone()
                } else {
                    skeleton.local_poses.clone()
                };
                // Compute target clip's time (starts from 0 for the blend-in clip)
                let target_time = state.blend_elapsed as f64 * state.speed;
                Self::sample_clip_into_poses(target_clip, target_time, &mut target_poses);

                // Blend current poses (already in skeleton.local_poses) with target
                let current_poses: Vec<JointPose> = skeleton.local_poses.clone();
                blend_poses(
                    &current_poses,
                    &target_poses,
                    blend_weight,
                    &mut skeleton.local_poses,
                );

                // Check if blend is complete
                if through >= 1.0 {
                    // Transition to target clip
                    state.settle_crossfade(target_clip_name, target_time);
                    self.completed_blends.insert(entity_id);
                }
            } else {
                // Target clip not found, clear blend
                state.blend_target.clear();
                state.blend_elapsed = 0.0;
                self.completed_blends.insert(entity_id);
            }
        }

        // ── Animation layers ────────────────────────────────────
        // Each loops on its own clock and is composed AFTER base +
        // blend (so layers survive crossfades), in array order.
        //   Additive: keyed joints contribute delta-from-REST × weight.
        //   Override: keyed joints blend toward the sampled pose by
        //             weight.
        // Both honour an optional subtree mask. Un-keyed joints are
        // untouched (composing identity would corrupt joints whose
        // rest rotation is non-identity). The pre-layer pose is
        // RESTORED after matrix computation: local_poses persists
        // across frames and base clips only overwrite the joints they
        // key, so leaving the deltas in would compound them every
        // frame (feet were windmilling at 120°+).
        let joint_count = skeleton.joint_count();
        let pre_layer: Vec<JointPose> = skeleton.local_poses.clone();

        let contrib = self.contributions.entry(entity_id).or_default();
        contrib.reset(state.layers.len(), joint_count);
        for track in &clip.joint_tracks {
            if let Some(w) = contrib.last_writer.get_mut(track.joint_index) {
                *w = WRITER_BASE;
            }
        }
        if let Some(target) = self.clips.worn(&entity_id, &state.blend_target) {
            for track in &target.joint_tracks {
                if let Some(w) = contrib.last_writer.get_mut(track.joint_index) {
                    *w = WRITER_BASE;
                }
            }
        }
        let mutes = self.mutes.get(&entity_id);
        let mut fades = self.fades.get_mut(&entity_id);

        for (li, layer) in state.layers.iter_mut().enumerate() {
            // Advance an in-flight weight ramp. Done before the mute /
            // zero-weight early-outs so a fade-in from 0 actually starts.
            if let Some(fade) = fades.as_deref_mut().and_then(|f| f.get_mut(li)) {
                if let Some(f) = fade {
                    // Its target exactly once it's done
                    layer.weight = f.step(dt);
                    if f.done() {
                        layer.fade_duration = 0.0;
                        *fade = None;
                        self.completed_fades.push((entity_id, li));
                    }
                }
            }
            // Resolve mask (cached by mask string) and keyed set even
            // for inactive layers so the previewer can show them.
            if contrib.mask_keys[li] != layer.mask || contrib.mask_bits[li].len() != joint_count {
                contrib.mask_bits[li] = match layer.mask.as_str() {
                    "" => vec![true; joint_count],
                    root => skeleton
                        .subtree_mask(root)
                        .unwrap_or_else(|| vec![false; joint_count]),
                };
                contrib.mask_keys[li] = layer.mask.clone();
            }
            let Some(layer_clip) = self.clips.worn(&entity_id, &layer.clip) else {
                continue;
            };
            for track in &layer_clip.joint_tracks {
                if let Some(k) = contrib.keyed[li].get_mut(track.joint_index) {
                    *k = true;
                }
            }
            let muted = mutes.and_then(|m| m.get(li)).copied().unwrap_or(false);
            if muted || layer.weight <= 0.001 {
                continue;
            }

            layer.time += dt * state.speed * layer.speed;
            if layer_clip.duration > 0.0 {
                layer.time %= layer_clip.duration;
                if layer.time < 0.0 {
                    layer.time += layer_clip.duration;
                }
            }
            let w = layer.weight.clamp(0.0, 1.0);
            let mask = &contrib.mask_bits[li];

            match layer.mode {
                LayerMode::Additive => {
                    for track in &layer_clip.joint_tracks {
                        let idx = track.joint_index;
                        if idx >= joint_count || !mask[idx] {
                            continue;
                        }
                        let pose = &mut skeleton.local_poses[idx];
                        let rest = &skeleton.rest_poses[idx];
                        match track.sample(layer.time) {
                            JointSample::Rotation(sampled) => {
                                // delta = rest⁻¹ * sampled, faded toward
                                // identity by weight, applied on the base.
                                let delta = quat_mul(&quat_conjugate(&rest.rotation), &sampled);
                                let faded = quat_slerp(&[0.0, 0.0, 0.0, 1.0], &delta, w);
                                pose.rotation = quat_normalize(&quat_mul(&pose.rotation, &faded));
                            }
                            JointSample::Translation(value) => {
                                for (c, v) in value.iter().enumerate() {
                                    pose.translation[c] += (v - rest.translation[c]) * w;
                                }
                            }
                            JointSample::Scale(value) => {
                                for (c, v) in value.iter().enumerate() {
                                    let denom =
                                        rest.scale[c].abs().max(1e-6).copysign(rest.scale[c]);
                                    let ratio = v / denom;
                                    pose.scale[c] *= 1.0 + (ratio - 1.0) * w;
                                }
                            }
                        }
                        contrib.weights[li][idx] = w;
                        contrib.last_writer[idx] = (li + 1) as u8;
                    }
                }
                LayerMode::Override => {
                    // Sample onto a copy of the current pose so
                    // un-keyed properties of a keyed joint stay put.
                    let mut sampled = skeleton.local_poses.clone();
                    Self::sample_clip_into_poses(layer_clip, layer.time, &mut sampled);
                    for idx in 0..joint_count {
                        if !mask[idx] || !contrib.keyed[li][idx] {
                            continue;
                        }
                        skeleton.local_poses[idx] =
                            blend_joint(&skeleton.local_poses[idx], &sampled[idx], w);
                        contrib.weights[li][idx] = w;
                        contrib.last_writer[idx] = (li + 1) as u8;
                    }
                }
            }
        }

        // Compute final bone matrices
        if let Some(offsets) = self.joint_offsets.get(&entity_id) {
            apply_joint_offsets(skeleton, offsets);
        }
        skeleton.compute_bone_matrices();
        // What a bone rig writes onto its bones (#1625): the pose with
        // its layers, before they're un-applied
        skeleton.posed.clone_from(&skeleton.local_poses);

        // Un-apply the layers from the persistent pose buffer (see
        // the accumulation note above).
        skeleton.local_poses = pre_layer;
    }

    // ── Layer queries / runtime-only controls ───────────────────────

    /// Per-joint composition bookkeeping from the last pose computation
    pub fn layer_contribution(&self, entity_id: &EntityId) -> Option<&LayerContribution> {
        self.contributions.get(entity_id)
    }

    /// Mute/unmute a layer at runtime without touching its ECS weight
    /// (previewer solo/mute). Survives following the animator.
    pub fn set_layer_mute(&mut self, entity_id: EntityId, index: usize, muted: bool) {
        let m = self.mutes.entry(entity_id).or_default();
        if m.len() <= index {
            m.resize(index + 1, false);
        }
        m[index] = muted;
    }

    /// Clear all runtime mute flags for an entity
    pub fn clear_layer_mutes(&mut self, entity_id: &EntityId) {
        self.mutes.remove(entity_id);
    }

    /// Which joints (by index) a clip keys, as a per-joint bitset
    pub fn clip_keyed_joints(&self, clip_name: &str, joint_count: usize) -> Option<Vec<bool>> {
        let clip = self.clips.get(clip_name)?;
        let mut keyed = vec![false; joint_count];
        for t in &clip.joint_tracks {
            if let Some(k) = keyed.get_mut(t.joint_index) {
                *k = true;
            }
        }
        Some(keyed)
    }

    /// Retire what finished on an entity, in the ECS: its crossfade, its
    /// layer fades.
    ///
    /// `blend_to` sets the `blend_target` field and nothing else ever cleared
    /// it, while `advance_and_compute` cleared only the runtime mirror. The
    /// next `Animator::apply_to` therefore saw a non-empty ECS target that no
    /// longer matched the empty runtime one and started the SAME crossfade
    /// again — a self-sustaining loop with a period of `blend_duration`, so
    /// every clip permanently replayed only its first `blend_duration`
    /// seconds (0.3 s default ≈ 3-4 restarts/second). Clearing the field
    /// here closes the loop and keeps `blend_to(e, same_clip, t)` meaningful
    /// as an explicit restart.
    pub fn write_back(
        &mut self,
        world: &mut FlintWorld,
        entity_id: EntityId,
        state: &ClipPlaybackState,
    ) {
        if self.completed_blends.remove(&entity_id) {
            if let Some(mut components) = world.get_components_mut(entity_id) {
                animator::write(&mut components).no_blend();
            }
        }

        // Layer fades: publish the ramped weight every frame (so the next
        // follow copies the same value and UI sliders visibly move), and
        // retire finished ramps by zeroing `fade_duration`.
        let Some(fades) = self.fades.get(&entity_id) else {
            return;
        };
        let active: Vec<usize> = fades
            .iter()
            .enumerate()
            .filter_map(|(i, f)| f.is_some().then_some(i))
            .collect();
        let mut done = Vec::new();
        self.completed_fades.retain(|&(e, i)| {
            let mine = e == entity_id;
            if mine {
                done.push(i);
            }
            !mine
        });
        if active.is_empty() && done.is_empty() {
            return;
        }
        let Some(mut components) = world.get_components_mut(entity_id) else {
            return;
        };
        let weights = active.iter().chain(done.iter()).filter_map(|&li| {
            let layer = state.layers.get(li)?;
            Some((li, layer.weight, done.contains(&li)))
        });
        animator::write(&mut components).layer_weights(weights);
    }

    /// Whether a layer weight ramp is in flight, as `(target, seconds left)`
    pub fn layer_fade(&self, entity_id: &EntityId, index: usize) -> Option<(f32, f32)> {
        self.fades
            .get(entity_id)?
            .get(index)?
            .map(|f| (*f.target(), (f.seconds() - f.elapsed()).max(0.0) as f32))
    }

    /// Sample a clip's joint tracks into a pose array
    fn sample_clip_into_poses(clip: &SkeletalClip, time: f64, poses: &mut [JointPose]) {
        for track in &clip.joint_tracks {
            if let Some(pose) = poses.get_mut(track.joint_index) {
                track.sample(time).write_to(pose);
            }
        }
    }

    /// Get the duration of a clip by name
    pub fn get_clip_duration(&self, clip_name: &str) -> Option<f64> {
        self.clips.get(clip_name).map(|c| c.duration)
    }

    /// Model-space position of a named joint for an entity (bone_probe)
    pub fn joint_position(&self, entity_id: &EntityId, joint: &str) -> Option<[f32; 3]> {
        self.skeletons.get(entity_id)?.joint_position(joint)
    }

    /// The skeleton driving an entity (joint hierarchy + last computed globals)
    pub fn skeleton(&self, entity_id: &EntityId) -> Option<&Skeleton> {
        self.skeletons.get(entity_id)
    }

    /// [`Self::skeleton`], to change it: two-bone IK on the skin (#2363)
    /// recomputes its matrices from a solved pose.
    pub fn skeleton_mut(&mut self, entity_id: &EntityId) -> Option<&mut Skeleton> {
        self.skeletons.get_mut(entity_id)
    }

    /// The pose the last computation composed (clips, crossfade, layers and
    /// joint offsets: [`Skeleton::posed`]), or, for a skeleton no clip has
    /// advanced, its local poses with the joint offsets on. What IK on the
    /// skin starts from every frame, so it never starts from its own answer.
    pub fn composed_pose(&self, entity_id: &EntityId) -> Option<Vec<JointPose>> {
        let skeleton = self.skeletons.get(entity_id)?;
        if skeleton.posed.len() == skeleton.joint_count() {
            return Some(skeleton.posed.clone());
        }
        let mut pose = skeleton.local_poses.clone();
        if let Some(offsets) = self.joint_offsets.get(entity_id) {
            for (&joint, offset) in offsets {
                if let Some(p) = pose.get_mut(joint) {
                    p.rotation = quat_normalize(&quat_mul(&p.rotation, offset));
                }
            }
        }
        Some(pose)
    }

    /// Get bone matrices for a given entity (for GPU upload)
    pub fn bone_matrices(&self, entity_id: &EntityId) -> Option<&[[[f32; 4]; 4]]> {
        self.skeletons
            .get(entity_id)
            .map(|s| s.bone_matrices.as_slice())
    }

    /// Get the skin index for a given entity's skeleton
    pub fn skin_index(&self, _entity_id: &EntityId) -> usize {
        // Currently we only support one skin per entity; always 0
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kind::{Rig, SkeletalKind};
    use crate::skeletal_clip::{JointCurve, JointTrack};
    use flint_animation::clip::Interpolation;
    use flint_animation::AnimationSystem;
    use flint_core::toml_util::toml_f32;
    use flint_runtime::RuntimeSystem;
    use std::ops::{Deref, DerefMut};

    /// A skeletal kind on the core's clock: the registry and poses under
    /// test, and the playbacks the core holds.
    struct Clocked(AnimationSystem);

    impl Clocked {
        fn new() -> Self {
            let mut system = AnimationSystem::new();
            system.add_kind(Box::new(SkeletalKind::new()));
            Self(system)
        }

        /// One frame as the player steps it.
        fn frame(&mut self, world: &mut FlintWorld, dt: f64) {
            self.0.update(world, dt).unwrap();
        }

        fn state(&self, eid: EntityId) -> &ClipPlaybackState {
            self.0.state(&eid).unwrap()
        }

        fn layers(&self, eid: &EntityId) -> Option<&[AnimLayer]> {
            self.0.skeletal_layers(eid)
        }
    }

    impl Deref for Clocked {
        type Target = SkeletalSync;
        fn deref(&self) -> &SkeletalSync {
            self.0.skeletal().unwrap().sync()
        }
    }

    impl DerefMut for Clocked {
        fn deref_mut(&mut self) -> &mut SkeletalSync {
            self.0.skeletal_mut().sync_mut()
        }
    }

    const IDENT: [[f32; 4]; 4] = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];

    fn one_joint_skeleton() -> Skeleton {
        Skeleton {
            joint_names: vec!["root".into()],
            parents: vec![None],
            inverse_bind_matrices: vec![IDENT],
            parent_offsets: vec![None],
            local_poses: vec![JointPose::default()],
            rest_poses: vec![JointPose::default()],
            bone_matrices: vec![IDENT],
            global_matrices: vec![IDENT],
            posed: Vec::new(),
        }
    }

    /// A clip that slides the single joint along +X over `duration`.
    fn slide_clip(name: &str, duration: f64) -> SkeletalClip {
        SkeletalClip {
            name: name.to_string(),
            duration,
            joint_tracks: vec![JointTrack::translation(
                0,
                Interpolation::Linear,
                &[(0.0, [0.0; 3]), (duration, [duration as f32, 0.0, 0.0])],
            )],
        }
    }

    fn world_with_animator(
        clip: &str,
        blend_target: &str,
        blend_duration: f64,
    ) -> (FlintWorld, EntityId) {
        let mut world = FlintWorld::new();
        let eid = world.spawn("rig").unwrap();
        world
            .set_field(
                eid,
                comp::ANIMATOR,
                "clip",
                toml::Value::String(clip.into()),
            )
            .unwrap();
        world
            .set_field(eid, comp::ANIMATOR, "playing", toml::Value::Boolean(true))
            .unwrap();
        world
            .set_field(eid, comp::ANIMATOR, "loop", toml::Value::Boolean(true))
            .unwrap();
        world
            .set_field(
                eid,
                comp::ANIMATOR,
                "blend_target",
                toml::Value::String(blend_target.into()),
            )
            .unwrap();
        world
            .set_field(
                eid,
                comp::ANIMATOR,
                "blend_duration",
                toml::Value::Float(blend_duration),
            )
            .unwrap();
        world
            .set_field(
                eid,
                comp::SKELETON,
                "skin",
                toml::Value::String("rig".into()),
            )
            .unwrap();
        (world, eid)
    }

    fn ecs_blend_target(world: &FlintWorld, eid: EntityId) -> String {
        world
            .get_components(eid)
            .and_then(|c| c.get(comp::ANIMATOR))
            .and_then(|a| a.get("blend_target"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    }

    /// A completed crossfade must be retired in the ECS, not just in the
    /// runtime mirror. Before the fix, `blend_target` stayed set forever and
    /// the sync re-armed the same blend every frame — the clip
    /// replayed only its first `blend_duration` seconds, on loop.
    #[test]
    fn completed_blend_clears_ecs_target_and_does_not_rearm() {
        let mut sync = Clocked::new();
        sync.add_clip(slide_clip("idle", 4.0));
        sync.add_clip(slide_clip("scoot", 4.0));

        let (mut world, eid) = world_with_animator("idle", "scoot", 0.2);
        sync.add_skeleton(eid, one_joint_skeleton());

        // Run 1 second at 60 Hz — far past the 0.2 s crossfade.
        for _ in 0..60 {
            sync.frame(&mut world, 1.0 / 60.0);
        }

        assert_eq!(
            ecs_blend_target(&world, eid),
            "",
            "finished crossfade must clear the ECS blend_target"
        );

        let state = sync.state(eid);
        assert_eq!(
            state.clip_name, "scoot",
            "should have settled on the target clip"
        );
        assert!(
            state.blend_target.is_empty(),
            "runtime blend must not be re-armed"
        );
        // The real symptom: time kept resetting to ~blend_duration. After
        // ~1 s of playback the clip must be well past that.
        assert!(
            state.time > 0.5,
            "clip time {} suggests the blend is restarting (stuck near blend_duration)",
            state.time
        );
    }

    fn ecs_layer0(world: &FlintWorld, eid: EntityId) -> toml::Value {
        world
            .get_components(eid)
            .and_then(|c| c.get(comp::ANIMATOR))
            .and_then(|a| a.get("layers"))
            .and_then(|l| l.as_array())
            .and_then(|l| l.first())
            .cloned()
            .unwrap()
    }

    /// A layer `fade_duration` ramps the runtime weight, publishes it to
    /// the ECS each frame, and retires itself so the next sync doesn't
    /// re-arm the ramp.
    #[test]
    fn layer_fade_ramps_and_retires() {
        let mut sync = Clocked::new();
        sync.add_clip(slide_clip("idle", 4.0));
        sync.add_clip(slide_clip("pose", 4.0));

        let (mut world, eid) = world_with_animator("idle", "", 0.1);
        sync.add_skeleton(eid, one_joint_skeleton());
        let mut layer = toml::map::Map::new();
        layer.insert("clip".into(), toml::Value::String("pose".into()));
        layer.insert("weight".into(), toml::Value::Float(0.0));
        layer.insert("fade_target".into(), toml::Value::Float(1.0));
        layer.insert("fade_duration".into(), toml::Value::Float(0.5));
        world
            .set_field(
                eid,
                comp::ANIMATOR,
                "layers",
                toml::Value::Array(vec![toml::Value::Table(layer)]),
            )
            .unwrap();

        let step = |sync: &mut Clocked, world: &mut FlintWorld, dt: f64| {
            sync.frame(world, dt);
        };

        // 0.25 s in → halfway
        for _ in 0..5 {
            step(&mut sync, &mut world, 0.05);
        }
        let w = sync.layers(&eid).unwrap()[0].weight;
        assert!((w - 0.5).abs() < 1e-4, "weight {w} should be mid-ramp");
        let ecs = ecs_layer0(&world, eid);
        assert!((toml_f32(&ecs["weight"]).unwrap() - 0.5).abs() < 1e-4);
        assert_eq!(sync.layer_fade(&eid, 0).map(|f| f.0), Some(1.0));

        // Finish, then keep syncing: stays at 1.0, fade retired
        for _ in 0..10 {
            step(&mut sync, &mut world, 0.05);
        }
        let ecs = ecs_layer0(&world, eid);
        assert_eq!(toml_f32(&ecs["weight"]), Some(1.0));
        assert_eq!(toml_f32(&ecs["fade_duration"]), Some(0.0));
        assert!(sync.layer_fade(&eid, 0).is_none());
        assert_eq!(sync.layers(&eid).unwrap()[0].weight, 1.0);

        // A plain weight write now wins instantly
        let mut layer = ecs.as_table().unwrap().clone();
        layer.insert("weight".into(), toml::Value::Float(0.25));
        world
            .set_field(
                eid,
                comp::ANIMATOR,
                "layers",
                toml::Value::Array(vec![toml::Value::Table(layer)]),
            )
            .unwrap();
        step(&mut sync, &mut world, 0.05);
        assert_eq!(sync.layers(&eid).unwrap()[0].weight, 0.25);
    }

    /// `fade_anim_layer(id, i, w, s, easing)` (#734): the ramp follows the
    /// engine's easing, written as the layer's `fade_easing`, and a change
    /// of easing alone is a new ramp.
    #[test]
    fn an_eased_layer_fade_follows_its_easing() {
        let mut sync = Clocked::new();
        sync.add_clip(slide_clip("idle", 4.0));
        sync.add_clip(slide_clip("pose", 4.0));
        let (mut world, eid) = world_with_animator("idle", "", 0.1);
        sync.add_skeleton(eid, one_joint_skeleton());
        let fade = |world: &mut FlintWorld, easing: Easing| {
            let mut comps = world.get_components_mut(eid).unwrap();
            animator::edit_layer(&mut comps, 0, |layer| {
                layer.clip("pose").weight(0.0).fade_eased(1.0, 1.0, easing);
            });
        };
        fade(&mut world, Easing::EaseIn);
        let step = |sync: &mut Clocked, world: &mut FlintWorld| {
            sync.frame(world, 0.25);
        };
        step(&mut sync, &mut world);
        step(&mut sync, &mut world);
        let w = sync.layers(&eid).unwrap()[0].weight;
        assert!((w - 0.125).abs() < 1e-5, "half way, ease_in: {w}");
        assert_eq!(
            ecs_layer0(&world, eid)["fade_easing"].as_str(),
            Some("ease_in")
        );

        // Same target and length, another easing: a new ramp from here
        fade(&mut world, Easing::EaseOut);
        step(&mut sync, &mut world);
        let w = sync.layers(&eid).unwrap()[0].weight;
        let expected = 0.125 + 0.875 * Easing::EaseOut.apply(0.25) as f32;
        assert!((w - expected).abs() < 1e-5, "{w} against {expected}");
        for _ in 0..4 {
            step(&mut sync, &mut world);
        }
        assert_eq!(sync.layers(&eid).unwrap()[0].weight, 1.0);
        assert!(sync.layer_fade(&eid, 0).is_none());
    }

    /// A clip that holds the single joint at `x`.
    fn held_clip(name: &str, x: f32) -> SkeletalClip {
        let mut clip = slide_clip(name, 4.0);
        let JointCurve::Translation(track) = &mut clip.joint_tracks[0].curve else {
            unreachable!("slide_clip keys a translation");
        };
        for key in &mut track.keys {
            key.value = [x, 0.0, 0.0];
        }
        clip
    }

    /// Where the joint is half way through a one-second crossfade from a
    /// clip holding it at 0 to one holding it at 1: the crossfade's weight.
    fn half_way_weight(blend_easing: Option<&str>) -> (f32, Clocked, FlintWorld, EntityId) {
        let mut sync = Clocked::new();
        sync.add_clip(held_clip("here", 0.0));
        sync.add_clip(held_clip("there", 1.0));
        let (mut world, eid) = world_with_animator("here", "there", 1.0);
        if let Some(name) = blend_easing {
            world
                .set_field(eid, comp::ANIMATOR, "blend_easing", name.into())
                .unwrap();
        }
        sync.add_skeleton(eid, one_joint_skeleton());
        for _ in 0..2 {
            sync.frame(&mut world, 0.25);
        }
        let x = sync.skeleton(&eid).unwrap().local_poses[0].translation[0];
        (x, sync, world, eid)
    }

    /// `animator.blend_easing` (#1248) eases a crossfade's weight; absent,
    /// the crossfade is linear as it was. Either way it lands on time.
    #[test]
    fn a_crossfade_moves_as_its_blend_easing_says() {
        let (linear, ..) = half_way_weight(None);
        assert!((linear - 0.5).abs() < 1e-5, "absent is linear: {linear}");
        let (named_linear, ..) = half_way_weight(Some("linear"));
        assert_eq!(named_linear, linear);

        let (eased, mut sync, mut world, eid) = half_way_weight(Some("ease_in"));
        assert!((eased - 0.125).abs() < 1e-5, "half way, ease_in: {eased}");
        let (smooth, ..) = half_way_weight(Some("ease_in_out"));
        assert!(
            (smooth - 0.5).abs() < 1e-5,
            "ease_in_out is even at half way"
        );
        let (out, ..) = half_way_weight(Some("ease_out"));
        assert!((out - 0.875).abs() < 1e-5, "half way, ease_out: {out}");

        // Lands at one second, on the target clip
        for _ in 0..2 {
            sync.frame(&mut world, 0.25);
        }
        assert_eq!(sync.state(eid).clip_name, "there");
        assert!(sync.state(eid).blend_target.is_empty());
        assert_eq!(ecs_blend_target(&world, eid), "");
    }

    /// An ease that reaches 1 in `f32` before its time is up (ease_out, a
    /// hair short of the end) still blends until the time is: the fade
    /// lands at its length, not early.
    #[test]
    fn an_eased_crossfade_lands_at_its_length() {
        let mut sync = Clocked::new();
        sync.add_clip(held_clip("here", 0.0));
        sync.add_clip(held_clip("there", 1.0));
        let (mut world, eid) = world_with_animator("here", "there", 1.0);
        world
            .set_field(eid, comp::ANIMATOR, "blend_easing", "ease_out".into())
            .unwrap();
        sync.add_skeleton(eid, one_joint_skeleton());
        sync.frame(&mut world, 0.9995);
        assert_eq!(Easing::EaseOut.apply_f32(0.9995), 1.0, "the premise");
        assert_eq!(sync.state(eid).blend_target, "there", "still blending");
    }

    #[test]
    fn negative_rest_scale_keeps_denominator_sign() {
        let rest = -1.0_f32;
        let denom = rest.abs().max(1e-6).copysign(rest);
        assert_eq!(denom, -1.0);
        let sampled = -2.0_f32;
        assert_eq!(sampled / denom, 2.0);
    }

    /// A clip that doesn't key a joint must leave it at REST, not at
    /// whatever the previous clip wrote (exporters drop held-at-rest
    /// tracks, so "un-keyed" means "rest"). Walk → idle used to freeze the
    /// legs mid-stride because the pose buffer persisted across clips.
    #[test]
    fn unkeyed_joints_return_to_rest_after_clip_change() {
        let mut sync = Clocked::new();
        sync.add_clip(slide_clip("scoot", 4.0));
        sync.add_clip(SkeletalClip {
            name: "still".into(),
            duration: 1.0,
            joint_tracks: vec![], // keys nothing
        });

        let (mut world, eid) = world_with_animator("scoot", "", 0.1);
        sync.add_skeleton(eid, one_joint_skeleton());
        for _ in 0..30 {
            sync.frame(&mut world, 1.0 / 30.0);
        }
        let moved = sync.skeleton(&eid).unwrap().local_poses[0].translation[0];
        assert!(
            moved > 0.5,
            "scoot should have displaced the joint, got {moved}"
        );

        // Crossfade to the clip that keys nothing
        world
            .set_field(
                eid,
                comp::ANIMATOR,
                "blend_target",
                toml::Value::String("still".into()),
            )
            .unwrap();
        for _ in 0..30 {
            sync.frame(&mut world, 1.0 / 30.0);
        }
        let x = sync.skeleton(&eid).unwrap().local_poses[0].translation[0];
        assert!(
            x.abs() < 1e-5,
            "un-keyed joint must be back at rest, got {x}"
        );
    }

    /// Re-issuing the SAME clip must still restart it — body.rhai chains
    /// held-key scoot steps that way.
    #[test]
    fn reissuing_same_clip_restarts_it() {
        let mut sync = Clocked::new();
        sync.add_clip(slide_clip("scoot", 4.0));

        let (mut world, eid) = world_with_animator("scoot", "", 0.1);
        sync.add_skeleton(eid, one_joint_skeleton());

        for _ in 0..60 {
            sync.frame(&mut world, 1.0 / 60.0);
        }
        let before = sync.state(eid).time;
        assert!(before > 0.5);

        // blend_to(me, "scoot", 0.1) — same clip, explicit restart.
        world
            .set_field(
                eid,
                comp::ANIMATOR,
                "blend_target",
                toml::Value::String("scoot".into()),
            )
            .unwrap();
        for _ in 0..12 {
            sync.frame(&mut world, 1.0 / 60.0);
        }

        let after = sync.state(eid).time;
        assert!(
            after < before,
            "re-issuing the playing clip must restart it (before {before}, after {after})"
        );
    }

    // ── Layer tests ─────────────────────────────────────────────────

    /// root -> child, both at rest identity.
    #[test]
    fn a_joint_offset_turns_a_clipless_skeleton_and_what_hangs_from_it() {
        let mut sync = Clocked::new();
        let eid = EntityId::from_raw(1);
        let mut skeleton = two_joint_skeleton();
        skeleton.rest_poses[1].translation = [0.0, 1.0, 0.0];
        skeleton.local_poses = skeleton.rest_poses.clone();
        skeleton.compute_bone_matrices();
        sync.add_skeleton(eid, skeleton);

        // A quarter turn about Z at the root swings the child from +Y to -X.
        let quarter =
            flint_core::quat::quat_from_axis_angle([0.0, 0.0, 1.0], std::f32::consts::FRAC_PI_2);
        sync.set_joint_offset(eid, 0, Some(quarter));
        let at = sync.skeleton(&eid).unwrap().global_matrices[1][3];
        assert!((at[0] + 1.0).abs() < 1e-5 && at[1].abs() < 1e-5, "{at:?}");

        // Nothing piled up in the pose buffer, and it gives back cleanly.
        let held = &sync.skeleton(&eid).unwrap().local_poses[0].rotation;
        assert_eq!(*held, [0.0, 0.0, 0.0, 1.0]);
        sync.set_joint_offset(eid, 0, None);
        let at = sync.skeleton(&eid).unwrap().global_matrices[1][3];
        assert!(at[0].abs() < 1e-5 && (at[1] - 1.0).abs() < 1e-5, "{at:?}");
        assert!(sync.joint_offsets(&eid).unwrap().is_empty());
    }

    fn two_joint_skeleton() -> Skeleton {
        Skeleton {
            joint_names: vec!["root".into(), "child".into()],
            parents: vec![None, Some(0)],
            inverse_bind_matrices: vec![IDENT; 2],
            parent_offsets: vec![None; 2],
            local_poses: vec![JointPose::default(); 2],
            rest_poses: vec![JointPose::default(); 2],
            bone_matrices: vec![IDENT; 2],
            global_matrices: vec![IDENT; 2],
            posed: Vec::new(),
        }
    }

    /// A constant clip that places `joint` at translation `(x,0,0)`.
    fn hold_clip(name: &str, joint: usize, x: f32) -> SkeletalClip {
        SkeletalClip {
            name: name.to_string(),
            duration: 1.0,
            joint_tracks: vec![JointTrack::translation(
                joint,
                Interpolation::Step,
                &[(0.0, [x, 0.0, 0.0])],
            )],
        }
    }

    fn set_layers(world: &mut FlintWorld, eid: EntityId, layers: &[(&str, f64, &str, &str)]) {
        let arr = layers
            .iter()
            .map(|(clip, w, mode, mask)| {
                let mut t = toml::map::Map::new();
                t.insert("clip".into(), toml::Value::String(clip.to_string()));
                t.insert("weight".into(), toml::Value::Float(*w));
                t.insert("mode".into(), toml::Value::String(mode.to_string()));
                t.insert("mask".into(), toml::Value::String(mask.to_string()));
                toml::Value::Table(t)
            })
            .collect();
        world
            .set_field(eid, comp::ANIMATOR, "layers", toml::Value::Array(arr))
            .unwrap();
    }

    fn step(sync: &mut Clocked, world: &mut FlintWorld, frames: usize) {
        for _ in 0..frames {
            sync.frame(world, 1.0 / 60.0);
        }
    }

    fn global_x(sync: &Clocked, eid: EntityId, joint: usize) -> f32 {
        sync.skeletons[&eid].global_matrices[joint][3][0]
    }

    #[test]
    fn legacy_layer_fields_map_to_layer0() {
        let mut sync = Clocked::new();
        sync.add_clip(hold_clip("base", 0, 0.0));
        sync.add_clip(hold_clip("lay", 0, 2.0));
        let (mut world, eid) = world_with_animator("base", "", 0.3);
        world
            .set_field(
                eid,
                comp::ANIMATOR,
                "layer_clip",
                toml::Value::String("lay".into()),
            )
            .unwrap();
        world
            .set_field(eid, comp::ANIMATOR, "layer_weight", toml::Value::Float(0.5))
            .unwrap();
        sync.add_skeleton(eid, one_joint_skeleton());
        step(&mut sync, &mut world, 1);
        let layers = sync.layers(&eid).unwrap();
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].clip, "lay");
        assert_eq!(layers[0].mode, LayerMode::Additive);
        assert!((layers[0].weight - 0.5).abs() < 1e-6);
        // additive: base 0 + (2 - rest 0) * 0.5 = 1
        assert!((global_x(&sync, eid, 0) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn layers_array_beats_legacy_fields() {
        let mut sync = Clocked::new();
        sync.add_clip(hold_clip("base", 0, 0.0));
        sync.add_clip(hold_clip("a", 0, 1.0));
        sync.add_clip(hold_clip("b", 0, 3.0));
        let (mut world, eid) = world_with_animator("base", "", 0.3);
        world
            .set_field(
                eid,
                comp::ANIMATOR,
                "layer_clip",
                toml::Value::String("a".into()),
            )
            .unwrap();
        set_layers(&mut world, eid, &[("b", 1.0, "additive", "")]);
        sync.add_skeleton(eid, one_joint_skeleton());
        step(&mut sync, &mut world, 1);
        assert_eq!(sync.layers(&eid).unwrap()[0].clip, "b");
        assert!((global_x(&sync, eid, 0) - 3.0).abs() < 1e-5);
    }

    #[test]
    fn additive_weight_zero_is_noop_and_full_adds_delta() {
        let mut sync = Clocked::new();
        sync.add_clip(hold_clip("base", 0, 1.0));
        sync.add_clip(hold_clip("lay", 0, 4.0));
        let (mut world, eid) = world_with_animator("base", "", 0.3);
        sync.add_skeleton(eid, one_joint_skeleton());

        set_layers(&mut world, eid, &[("lay", 0.0, "additive", "")]);
        step(&mut sync, &mut world, 1);
        assert!((global_x(&sync, eid, 0) - 1.0).abs() < 1e-5);

        set_layers(&mut world, eid, &[("lay", 1.0, "additive", "")]);
        step(&mut sync, &mut world, 1);
        assert!(
            (global_x(&sync, eid, 0) - 5.0).abs() < 1e-5,
            "base 1 + delta 4"
        );
    }

    #[test]
    fn override_layer_replaces_within_mask_only() {
        let mut sync = Clocked::new();
        // base holds both joints at local x=1, override keys both to x=10
        let mut base = hold_clip("base", 0, 1.0);
        base.joint_tracks
            .push(hold_clip("_", 1, 1.0).joint_tracks.remove(0));
        let mut over = hold_clip("over", 0, 10.0);
        over.joint_tracks
            .push(hold_clip("_", 1, 10.0).joint_tracks.remove(0));
        sync.add_clip(base);
        sync.add_clip(over);
        let (mut world, eid) = world_with_animator("base", "", 0.3);
        sync.add_skeleton(eid, two_joint_skeleton());

        set_layers(&mut world, eid, &[("over", 1.0, "override", "child")]);
        step(&mut sync, &mut world, 1);
        let root = sync.skeletons[&eid].global_matrices[0][3][0];
        let child_local = sync.skeletons[&eid].global_matrices[1][3][0] - root;
        assert!((root - 1.0).abs() < 1e-5, "root outside mask stays base");
        assert!((child_local - 10.0).abs() < 1e-5, "child fully overridden");

        set_layers(&mut world, eid, &[("over", 0.5, "override", "child")]);
        step(&mut sync, &mut world, 1);
        let root = sync.skeletons[&eid].global_matrices[0][3][0];
        let child_local = sync.skeletons[&eid].global_matrices[1][3][0] - root;
        assert!((child_local - 5.5).abs() < 1e-5, "midpoint of 1 and 10");

        let c = sync.layer_contribution(&eid).unwrap();
        assert_eq!(c.last_writer, vec![WRITER_BASE, 1]);
        assert!(c.in_mask(0, 1) && !c.in_mask(0, 0));
        assert!(c.is_keyed(0, 0) && c.is_keyed(0, 1));
        assert!((c.weight(0, 1) - 0.5).abs() < 1e-6 && c.weight(0, 0) == 0.0);
    }

    #[test]
    fn layer_order_matters() {
        let mut sync = Clocked::new();
        sync.add_clip(hold_clip("base", 0, 1.0));
        sync.add_clip(hold_clip("add", 0, 4.0)); // +4 additive
        sync.add_clip(hold_clip("over", 0, 10.0)); // override to 10
        let (mut world, eid) = world_with_animator("base", "", 0.3);
        sync.add_skeleton(eid, one_joint_skeleton());

        set_layers(
            &mut world,
            eid,
            &[("add", 1.0, "additive", ""), ("over", 1.0, "override", "")],
        );
        step(&mut sync, &mut world, 1);
        assert!(
            (global_x(&sync, eid, 0) - 10.0).abs() < 1e-5,
            "override last wins"
        );

        set_layers(
            &mut world,
            eid,
            &[("over", 1.0, "override", ""), ("add", 1.0, "additive", "")],
        );
        step(&mut sync, &mut world, 1);
        assert!(
            (global_x(&sync, eid, 0) - 14.0).abs() < 1e-5,
            "additive on top of override"
        );
    }

    #[test]
    fn layer_does_not_accumulate_across_frames() {
        let mut sync = Clocked::new();
        sync.add_clip(hold_clip("base", 0, 1.0));
        sync.add_clip(hold_clip("lay", 0, 2.0));
        let (mut world, eid) = world_with_animator("base", "", 0.3);
        sync.add_skeleton(eid, one_joint_skeleton());
        set_layers(&mut world, eid, &[("lay", 1.0, "additive", "")]);
        step(&mut sync, &mut world, 1);
        let first = global_x(&sync, eid, 0);
        step(&mut sync, &mut world, 120);
        assert!((global_x(&sync, eid, 0) - first).abs() < 1e-5);
        assert!((first - 3.0).abs() < 1e-5);
    }

    #[test]
    fn layer_survives_crossfade() {
        let mut sync = Clocked::new();
        sync.add_clip(hold_clip("a", 0, 1.0));
        sync.add_clip(hold_clip("b", 0, 2.0));
        sync.add_clip(hold_clip("lay", 0, 10.0));
        let (mut world, eid) = world_with_animator("a", "b", 0.1);
        sync.add_skeleton(eid, one_joint_skeleton());
        set_layers(&mut world, eid, &[("lay", 1.0, "additive", "")]);
        step(&mut sync, &mut world, 60);
        assert_eq!(sync.state(eid).clip_name, "b");
        assert!(
            (global_x(&sync, eid, 0) - 12.0).abs() < 1e-4,
            "b (2) + layer (10)"
        );
    }

    #[test]
    fn muted_layer_is_skipped_but_weight_kept() {
        let mut sync = Clocked::new();
        sync.add_clip(hold_clip("base", 0, 1.0));
        sync.add_clip(hold_clip("lay", 0, 2.0));
        let (mut world, eid) = world_with_animator("base", "", 0.3);
        sync.add_skeleton(eid, one_joint_skeleton());
        set_layers(&mut world, eid, &[("lay", 1.0, "additive", "")]);
        sync.set_layer_mute(eid, 0, true);
        step(&mut sync, &mut world, 1);
        assert!((global_x(&sync, eid, 0) - 1.0).abs() < 1e-5);
        assert!((sync.layers(&eid).unwrap()[0].weight - 1.0).abs() < 1e-6);
        sync.set_layer_mute(eid, 0, false);
        step(&mut sync, &mut world, 1);
        assert!((global_x(&sync, eid, 0) - 3.0).abs() < 1e-5);
    }

    #[test]
    fn inactive_slot_keeps_indices_stable() {
        let mut sync = Clocked::new();
        sync.add_clip(hold_clip("base", 0, 1.0));
        sync.add_clip(hold_clip("lay", 0, 2.0));
        let (mut world, eid) = world_with_animator("base", "", 0.3);
        sync.add_skeleton(eid, one_joint_skeleton());
        set_layers(
            &mut world,
            eid,
            &[("", 1.0, "additive", ""), ("lay", 1.0, "additive", "")],
        );
        step(&mut sync, &mut world, 1);
        let layers = sync.layers(&eid).unwrap();
        assert_eq!(layers.len(), 2);
        assert!(!layers[0].is_active() && layers[1].clip == "lay");
        assert_eq!(sync.layer_contribution(&eid).unwrap().last_writer, vec![2]);
    }

    #[test]
    fn speed_change_in_ecs_applies_to_tracked_entity() {
        let mut sync = Clocked::new();
        sync.add_clip(slide_clip("walk", 4.0));
        let (mut world, eid) = world_with_animator("walk", "", 0.3);
        sync.add_skeleton(eid, one_joint_skeleton());
        step(&mut sync, &mut world, 1);
        world
            .set_field(eid, comp::ANIMATOR, "speed", toml::Value::Float(3.0))
            .unwrap();
        step(&mut sync, &mut world, 1);
        assert!((sync.state(eid).speed - 3.0).abs() < 1e-9);
    }

    // ── play_clip / stop_clip on a tracked entity (#732) ────────────

    /// What `play_clip(e, clip)` writes.
    fn play_clip(world: &mut FlintWorld, eid: EntityId, clip: &str) {
        let mut c = world.get_components_mut(eid).unwrap();
        c.set_field(comp::ANIMATOR, "clip", toml::Value::String(clip.into()));
        c.set_field(comp::ANIMATOR, "playing", toml::Value::Boolean(true));
        c.set_field(
            comp::ANIMATOR,
            "blend_target",
            toml::Value::String(String::new()),
        );
    }

    /// What `stop_clip(e)` writes.
    fn stop_clip(world: &mut FlintWorld, eid: EntityId) {
        world
            .set_field(eid, comp::ANIMATOR, "playing", toml::Value::Boolean(false))
            .unwrap();
    }

    fn ecs_str(world: &FlintWorld, eid: EntityId, field: &str) -> String {
        world.view(eid, comp::ANIMATOR).str(field, "").to_string()
    }

    fn ecs_playing(world: &FlintWorld, eid: EntityId) -> bool {
        world.view(eid, comp::ANIMATOR).bool("playing", false)
    }

    fn set_bool(world: &mut FlintWorld, eid: EntityId, field: &str, v: bool) {
        world
            .set_field(eid, comp::ANIMATOR, field, toml::Value::Boolean(v))
            .unwrap();
    }

    #[test]
    fn play_clip_switches_a_tracked_entity_to_the_new_clip_from_its_start() {
        let mut sync = Clocked::new();
        sync.add_clip(slide_clip("idle", 4.0));
        sync.add_clip(slide_clip("wave", 2.0));
        let (mut world, eid) = world_with_animator("idle", "", 0.3);
        sync.add_skeleton(eid, one_joint_skeleton());
        step(&mut sync, &mut world, 60);
        assert_eq!(sync.state(eid).clip_name, "idle");
        assert!(sync.state(eid).time > 0.9);

        play_clip(&mut world, eid, "wave");
        step(&mut sync, &mut world, 6);
        let s = sync.state(eid);
        assert_eq!(s.clip_name, "wave", "play_clip must switch the clip");
        assert!(
            (s.time - 0.1).abs() < 1e-6,
            "a new clip starts at 0, got {}",
            s.time
        );
        assert!(s.playing);
    }

    #[test]
    fn play_clip_starts_an_entity_that_was_tracked_stopped() {
        let mut sync = Clocked::new();
        sync.add_clip(slide_clip("idle", 4.0));
        let (mut world, eid) = world_with_animator("idle", "", 0.3);
        set_bool(&mut world, eid, "playing", false);
        sync.add_skeleton(eid, one_joint_skeleton());
        step(&mut sync, &mut world, 30);
        assert_eq!(sync.state(eid).time, 0.0, "stopped: holds frame 0");

        play_clip(&mut world, eid, "idle");
        step(&mut sync, &mut world, 30);
        assert!(
            (sync.state(eid).time - 0.5).abs() < 1e-6,
            "play_clip must start it, time {}",
            sync.state(eid).time
        );
    }

    #[test]
    fn stop_clip_freezes_time_and_play_resumes_where_it_stopped() {
        let mut sync = Clocked::new();
        sync.add_clip(slide_clip("walk", 4.0));
        let (mut world, eid) = world_with_animator("walk", "", 0.3);
        sync.add_skeleton(eid, one_joint_skeleton());
        step(&mut sync, &mut world, 30);
        let at_stop = sync.state(eid).time;
        let pose_at_stop = sync.skeleton(&eid).unwrap().local_poses[0].translation[0];

        stop_clip(&mut world, eid);
        step(&mut sync, &mut world, 60);
        assert_eq!(sync.state(eid).time, at_stop, "stop_clip must freeze time");
        assert_eq!(
            sync.skeleton(&eid).unwrap().local_poses[0].translation[0],
            pose_at_stop,
            "and the pose with it"
        );

        play_clip(&mut world, eid, "walk");
        step(&mut sync, &mut world, 6);
        assert!(
            (sync.state(eid).time - (at_stop + 0.1)).abs() < 1e-6,
            "the same clip resumes, not restarts: {}",
            sync.state(eid).time
        );
    }

    #[test]
    fn a_finished_one_shot_replays_on_play_clip() {
        let mut sync = Clocked::new();
        sync.add_clip(slide_clip("attack", 0.5));
        let (mut world, eid) = world_with_animator("attack", "", 0.3);
        set_bool(&mut world, eid, "loop", false);
        sync.add_skeleton(eid, one_joint_skeleton());
        step(&mut sync, &mut world, 60);
        let s = sync.state(eid);
        assert!(!s.playing && s.time == 0.5, "the one-shot ended");
        assert!(
            !ecs_playing(&world, eid),
            "its end is published, so a script can see it finished"
        );

        play_clip(&mut world, eid, "attack");
        step(&mut sync, &mut world, 6);
        let s = sync.state(eid);
        assert!(s.playing, "play_clip must replay a finished one-shot");
        assert!((s.time - 0.1).abs() < 1e-6, "from its start: {}", s.time);

        // Plays through and ends again.
        step(&mut sync, &mut world, 60);
        assert!(!sync.state(eid).playing);
    }

    #[test]
    fn a_finished_crossfade_publishes_its_clip_so_play_clip_can_return() {
        let mut sync = Clocked::new();
        sync.add_clip(slide_clip("idle", 4.0));
        sync.add_clip(slide_clip("walk", 4.0));
        let (mut world, eid) = world_with_animator("idle", "walk", 0.2);
        sync.add_skeleton(eid, one_joint_skeleton());
        step(&mut sync, &mut world, 30);
        assert_eq!(sync.state(eid).clip_name, "walk");
        assert_eq!(ecs_str(&world, eid, "clip"), "walk");
        assert_eq!(ecs_str(&world, eid, "blend_target"), "");

        // Keeps walking: the ECS clip is not read as a change back to idle.
        step(&mut sync, &mut world, 30);
        assert_eq!(sync.state(eid).clip_name, "walk");
        assert!(sync.state(eid).time > 0.5);

        play_clip(&mut world, eid, "idle");
        step(&mut sync, &mut world, 1);
        assert_eq!(sync.state(eid).clip_name, "idle");
    }

    #[test]
    fn play_clip_during_a_crossfade_wins() {
        let mut sync = Clocked::new();
        sync.add_clip(slide_clip("idle", 4.0));
        sync.add_clip(slide_clip("walk", 4.0));
        sync.add_clip(slide_clip("jump", 4.0));
        let (mut world, eid) = world_with_animator("idle", "walk", 1.0);
        sync.add_skeleton(eid, one_joint_skeleton());
        step(&mut sync, &mut world, 10);
        assert_eq!(sync.state(eid).blend_target, "walk");

        play_clip(&mut world, eid, "jump");
        step(&mut sync, &mut world, 120);
        let s = sync.state(eid);
        assert_eq!(s.clip_name, "jump");
        assert!(s.blend_target.is_empty(), "the crossfade is cancelled");
    }

    #[test]
    fn autoplay_keeps_playing_and_stop_clip_still_stops_it() {
        let mut sync = Clocked::new();
        sync.add_clip(slide_clip("idle", 4.0));
        let (mut world, eid) = world_with_animator("idle", "", 0.3);
        set_bool(&mut world, eid, "playing", false);
        set_bool(&mut world, eid, "autoplay", true);
        sync.add_skeleton(eid, one_joint_skeleton());
        // Followed twice before the first write-back, as the previewer's
        // headless render does.
        sync.0.follow(&world);
        step(&mut sync, &mut world, 30);
        assert!((sync.state(eid).time - 0.5).abs() < 1e-6);
        assert!(ecs_playing(&world, eid), "autoplay publishes playing");

        stop_clip(&mut world, eid);
        step(&mut sync, &mut world, 30);
        assert!((sync.state(eid).time - 0.5).abs() < 1e-6);
    }
}
