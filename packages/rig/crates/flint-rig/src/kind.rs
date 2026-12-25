//! The rig's two clip kinds on the animation package's clock (ADR 0139
//! section 5, #1621): [`SkeletalKind`] poses a skeleton's joints into bone
//! matrices, and [`NodeKind`] moves a model's child nodes found by name, at
//! the slots they ran at inside `AnimationSystem` (skeletal, then node, then
//! the flipbook's), so a frame steps exactly as before the split. The
//! playbacks they step are the core's (#1671): neither kind holds a clock.
//!
//! The skeletal kind also holds what reads its pose: two-bone IK on chains
//! of entities (ADR 0070) and on a skin's joints (#2363), then bone probes,
//! in [`ClipKind::pose`], and the skinned entities
//! whose bones go to the GPU ([`ClipKind::skins`]).
//!
//! [`Rig`] is the rig's calls on an [`AnimationSystem`]: what the system
//! answered for skeletons and nodes before #1621, spelled the same, found
//! through the kinds ([`AnimationSystem::kind_of`]). Registering a clip, a
//! skeleton or a node map adds the kind it needs if the system has none.

use crate::fit::Misfit;
use crate::ik_pass::IkPass;
use crate::ik_skin::SkinIk;
use crate::joint_turns;
use crate::node_clip::NodeClip;
use crate::node_sync::NodeSync;
use crate::skeletal_clip::SkeletalClip;
use crate::skeletal_sync::{LayerContribution, SkeletalSync};
use crate::skeleton::Skeleton;
use flint_animation::{
    AnimLayer, AnimationSystem, ClipKind, ClipNews, ClipPlaybackState, EachSkin, Playing,
    SLOT_NODE, SLOT_SKELETAL,
};
use flint_core::components as comp;
use flint_core::diagnostic::{codes, Diagnostic};
use flint_core::euler_deg_to_quat;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use std::collections::{BTreeMap, HashMap};

/// The skeletal kind's name.
pub const SKELETAL: &str = "skeletal";
/// The node kind's name.
pub const NODE: &str = "node";

/// Skeletal clips on skinned models: joints to bone matrices, layers and
/// crossfades composed (`blend.rs`), then bone probes and IK.
#[derive(Default)]
pub struct SkeletalKind {
    sync: SkeletalSync,
    /// Skinned entities and their model's asset, in id order: whose bones
    /// go to the GPU. Every skinned model the scene loaded, whether a
    /// skeleton could be built for it or not.
    skinned: Vec<(EntityId, String)>,
    ik: IkPass,
    /// Two-bone IK on the skins' joints (#2363)
    skin_ik: SkinIk,
    /// The `skeleton.clip_size` last written on each entity whose clip was
    /// made for another body (#2440)
    sizes: HashMap<EntityId, f32>,
}

impl SkeletalKind {
    pub fn new() -> Self {
        Self::default()
    }

    /// The clips, skeletons and poses.
    pub fn sync(&self) -> &SkeletalSync {
        &self.sync
    }

    /// [`Self::sync`], to change it.
    pub fn sync_mut(&mut self) -> &mut SkeletalSync {
        &mut self.sync
    }

    /// Skinned entities and their asset, in id order.
    pub fn skinned(&self) -> &[(EntityId, String)] {
        &self.skinned
    }

    /// Both IK passes over the world as it stands: chains of entities
    /// (ADR 0070), then chains of a skin's joints (#2363).
    pub fn solve_ik(&mut self, world: &mut FlintWorld) {
        flint_core::scope!("animation::ik");
        self.ik.run(world);
        self.skin_ik.run(&mut self.sync, world);
    }

    /// Say these entities are skinned, drawing these assets.
    pub fn add_skinned(&mut self, skinned: impl IntoIterator<Item = (EntityId, String)>) {
        self.skinned.extend(skinned);
        self.skinned.sort();
    }

    /// Each skinned entity's `skeleton.joint_rotations` (#2362) onto its
    /// joint offsets, a joint found by its glTF name; a name the skeleton
    /// hasn't is said once. Returns the entities whose turns changed.
    fn follow_joint_turns(&mut self, world: &FlintWorld) -> Vec<EntityId> {
        let mut changed = Vec::new();
        let mut resolved = Vec::new();
        for &(entity, _) in &self.skinned {
            let Some(skeleton) = self.sync.skeleton(&entity) else {
                continue;
            };
            resolved.clear();
            for (name, [x, y, z]) in joint_turns::read(world, entity) {
                match skeleton.joint_index(&name) {
                    Some(joint) => resolved.push((joint, euler_deg_to_quat(x, y, z))),
                    None => say_unknown_joint(world, entity, &name, skeleton),
                }
            }
            if self.sync.follow_joint_turns(entity, &resolved) {
                changed.push(entity);
            }
        }
        changed
    }

    /// How much taller the entity stands than the body its clip was made
    /// for, onto `skeleton.clip_size` when it changes: what a script
    /// multiplies a walk's ground speed by so the feet don't slide (#2440).
    /// An entity that has only played its own clips is never written to.
    fn publish_clip_size(
        &mut self,
        world: &mut FlintWorld,
        entity: EntityId,
        state: &ClipPlaybackState,
    ) {
        let size = self.sync.clip_size(&entity, &state.clip_name);
        if self.sizes.get(&entity).copied().unwrap_or(1.0) == size {
            return;
        }
        self.sizes.insert(entity, size);
        let value = toml::Value::Float(f64::from(size));
        if let Err(e) = world.set_field(entity, comp::SKELETON, CLIP_SIZE, value) {
            tracing::warn!("skeleton.{CLIP_SIZE} of {entity:?} not written: {e}");
        }
    }
}

/// The `skeleton` field [`SkeletalKind`] writes and `clip_size(id)` reads.
pub const CLIP_SIZE: &str = "clip_size";

/// Joints a clip moves that the body it was put on hasn't got, said once a
/// clip and body.
fn say_misfit(world: &FlintWorld, misfit: &Misfit) {
    let name = world.get_name(misfit.entity).unwrap_or("?");
    let clip = &misfit.clip;
    let field = format!("clip \"{clip}\"");
    world.read_reports().once(name, comp::SKELETON, &field, || {
        let count = misfit.missing.len();
        let named: Vec<String> = misfit
            .missing
            .iter()
            .take(3)
            .map(|j| format!("\"{j}\""))
            .collect();
        let named = named.join(", ") + if count > 3 { ", ..." } else { "" };
        let (what, hint) = if misfit.strangers {
            (
                format!("clip \"{clip}\" was made for a skeleton with none of this one's joints ({named}); its tracks play by their place in the list"),
                "a clip is fitted to another skeleton by its joints' names: give both the same ones",
            )
        } else {
            (
                format!("clip \"{clip}\" moves {count} joint(s) this skeleton hasn't got ({named}); they are left out"),
                "nothing to do if this model is meant to do without them",
            )
        };
        Diagnostic::warning(codes::UNKNOWN_JOINT, what)
            .entity(name)
            .component(comp::SKELETON)
            .field(&field)
            .hint(hint)
    });
}

/// A joint name the entity's skeleton hasn't, said once an entity and
/// name, with the names it has that come closest.
fn say_unknown_joint(world: &FlintWorld, entity: EntityId, joint: &str, skeleton: &Skeleton) {
    let name = world.get_name(entity).unwrap_or("?");
    let field = format!("{}.{joint}", joint_turns::JOINT_ROTATIONS);
    world.read_reports().once(name, comp::SKELETON, &field, || {
        let what = format!("the model's skeleton has no joint named \"{joint}\"; it isn't turned");
        let near = near_joint_names(joint, &skeleton.joint_names);
        let hint = if near.is_empty() {
            format!(
                "a joint is named as the glTF names it ({} joints, the first \"{}\")",
                skeleton.joint_names.len(),
                skeleton
                    .joint_names
                    .first()
                    .map(String::as_str)
                    .unwrap_or("")
            )
        } else {
            format!("did you mean {}?", near.join(" or "))
        };
        Diagnostic::warning(codes::UNKNOWN_JOINT, what)
            .entity(name)
            .component(comp::SKELETON)
            .field(&field)
            .hint(hint)
    });
}

/// The skeleton's joint names whose last part (after a `:` prefix such as
/// Mixamo's) holds what was asked or is held in it, whatever the case
/// (`mixamorig:Spine` for `Spine` or `Spine1`), quoted, three at most.
fn near_joint_names(joint: &str, names: &[String]) -> Vec<String> {
    let tail = |name: &str| name.rsplit(':').next().unwrap_or(name).to_lowercase();
    let asked = tail(joint);
    if asked.is_empty() {
        return Vec::new();
    }
    names
        .iter()
        .filter(|n| {
            let n = tail(n);
            !n.is_empty() && (n.contains(&asked) || asked.contains(&n))
        })
        .take(3)
        .map(|n| format!("\"{n}\""))
        .collect()
}

impl ClipKind for SkeletalKind {
    fn name(&self) -> &'static str {
        SKELETAL
    }

    fn slot(&self) -> u32 {
        SLOT_SKELETAL
    }

    fn clip_count(&self) -> usize {
        self.sync.clip_count()
    }

    fn has_clip(&self, clip: &str) -> bool {
        self.sync.get_clip_duration(clip).is_some()
    }

    /// On a skinned entity: one with a skeleton built for it, and a
    /// `skeleton` and an `animator`.
    fn duration_of(&self, world: &FlintWorld, entity: EntityId, clip: &str) -> Option<f64> {
        if !self.sync.has_skeleton(&entity) {
            return None;
        }
        let components = world.get_components(entity)?;
        if !components.has(comp::ANIMATOR) || !components.has(comp::SKELETON) {
            return None;
        }
        self.sync.get_clip_duration(clip)
    }

    fn composes(&self) -> bool {
        true
    }

    fn follow(
        &mut self,
        world: &FlintWorld,
        entity: EntityId,
        state: &mut ClipPlaybackState,
        started: bool,
    ) {
        self.sync.follow(world, entity, state, started);
    }

    /// The clips on, the bone matrices computed, then the finished
    /// crossfades retired in the ECS (or they re-arm forever).
    fn advance(
        &mut self,
        world: &mut FlintWorld,
        mut playing: Playing<'_>,
        dt: f64,
        news: &mut ClipNews,
    ) {
        flint_core::scope!("animation::skeletal");
        // The joints scripts turn (#2362), on before the clips sample
        let mut turned = self.follow_joint_turns(world);
        {
            // Sampling, crossfades, layers and the bone matrices, for every
            // skinned entity: one scope, the count its detail (#1096)
            flint_core::scope!("animation::sample_and_skin", playing.count());
            for (entity, state) in playing.iter_mut() {
                self.sync.advance_and_compute(entity, state, dt, news);
                turned.retain(|&e| e != entity);
            }
        }
        // A skeleton no clip plays shows its new turns all the same
        for entity in turned {
            self.sync.pose_offsets_now(entity);
        }
        for (entity, state) in playing.iter_mut() {
            self.sync.write_back(world, entity, state);
            self.publish_clip_size(world, entity, state);
        }
        for misfit in self.sync.take_misfits() {
            say_misfit(world, &misfit);
        }
    }

    /// Two-bone IK (ADR 0070) on chains of entities, then on the skins'
    /// joints (#2363), whose targets may hang from a chain; then bone
    /// probes, which read the solved skins. The last writer of transforms
    /// and bone matrices the renderer sees: the host uploads the skins
    /// after this.
    fn pose(&mut self, world: &mut FlintWorld) {
        self.solve_ik(world);
        flint_core::scope!("publish_bone_probes");
        publish_bone_probes(&self.sync, world);
    }

    fn skins(&self, each: &mut EachSkin) {
        for (id, asset) in &self.skinned {
            each(*id, asset, self.sync.bone_matrices(id));
        }
    }

    fn forget(&mut self, entity: EntityId) {
        self.sync.forget(&entity);
    }

    fn clear(&mut self) {
        self.sync.clear();
        self.ik.clear();
        self.skin_ik.clear();
        self.sizes.clear();
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// Node clips: a model's child nodes, found by name, moved by the joint
/// tracks skeletal clips use (until #1664).
#[derive(Default)]
pub struct NodeKind {
    sync: NodeSync,
}

impl NodeKind {
    pub fn new() -> Self {
        Self::default()
    }

    /// The clips and node maps.
    pub fn sync(&self) -> &NodeSync {
        &self.sync
    }

    /// [`Self::sync`], to change it.
    pub fn sync_mut(&mut self) -> &mut NodeSync {
        &mut self.sync
    }
}

impl ClipKind for NodeKind {
    fn name(&self) -> &'static str {
        NODE
    }

    fn slot(&self) -> u32 {
        SLOT_NODE
    }

    fn clip_count(&self) -> usize {
        self.sync.clip_count()
    }

    fn has_clip(&self, clip: &str) -> bool {
        self.sync.get_clip_duration(clip).is_some()
    }

    fn duration_of(&self, world: &FlintWorld, entity: EntityId, clip: &str) -> Option<f64> {
        self.sync.duration_on(world, entity, clip)
    }

    fn advance(
        &mut self,
        world: &mut FlintWorld,
        playing: Playing<'_>,
        dt: f64,
        news: &mut ClipNews,
    ) {
        flint_core::scope!("animation::node");
        self.sync.advance(world, playing, dt, news);
    }

    /// It keeps nothing beside the playback.
    fn forget(&mut self, _entity: EntityId) {}

    fn clear(&mut self) {
        self.sync.clear();
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// Write each `bone_probe`'s joint, in model space, into its component, right
/// after the pose is computed, so scripts read this frame's pose (a seat camera
/// following an eye, say). Moved from the player by #1620, to the rig by #1621.
pub fn publish_bone_probes(skeletal: &SkeletalSync, world: &mut FlintWorld) {
    let probe_ids: Vec<EntityId> = world
        .entities_with_component(comp::BONE_PROBE)
        .iter()
        .copied()
        .collect();
    for id in probe_ids {
        let joint = world
            .view(id, comp::BONE_PROBE)
            .opt_str("joint")
            .map(String::from);
        let Some(joint) = joint else {
            continue;
        };
        if let Some(pos) = skeletal.joint_position(&id, &joint) {
            for (field, value) in [("x", pos[0]), ("y", pos[1]), ("z", pos[2])] {
                let _ = world.set_field(
                    id,
                    comp::BONE_PROBE,
                    field,
                    toml::Value::Float(value as f64),
                );
            }
        }
    }
}

/// The rig's calls on an animation system, as it answered them before
/// #1621: through its [`SkeletalKind`] and [`NodeKind`].
pub trait Rig {
    /// The skeletal kind, if the system has one.
    fn skeletal(&self) -> Option<&SkeletalKind>;
    /// The skeletal kind, added if the system has none.
    fn skeletal_mut(&mut self) -> &mut SkeletalKind;
    /// The node kind, if the system has one.
    fn nodes(&self) -> Option<&NodeKind>;
    /// The node kind, added if the system has none.
    fn nodes_mut(&mut self) -> &mut NodeKind;

    // ── Registration ──

    /// Register a skeletal animation clip
    fn add_skeletal_clip(&mut self, clip: SkeletalClip) {
        self.skeletal_mut().sync.add_clip(clip);
    }

    /// Register a skeletal clip with the skeleton it was made for, so another
    /// body plays it fitted (#2440)
    fn add_skeletal_clip_made_for(&mut self, clip: SkeletalClip, skeleton: &Skeleton) {
        self.skeletal_mut().sync.add_clip_made_for(clip, skeleton);
    }

    /// Register a skeleton for an entity
    fn add_skeleton(&mut self, entity_id: EntityId, skeleton: Skeleton) {
        self.skeletal_mut().sync.add_skeleton(entity_id, skeleton);
    }

    /// Register a node transform animation clip
    fn add_node_clip(&mut self, clip: NodeClip) {
        self.nodes_mut().sync.add_clip(clip);
    }

    /// Register an entity's node name → EntityId mapping for node animation
    fn register_node_entity(&mut self, entity_id: EntityId, node_map: HashMap<String, EntityId>) {
        self.nodes_mut().sync.register_entity(entity_id, node_map);
    }

    // ── Queries ──

    /// Get computed bone matrices for an entity (skeletal animation)
    fn bone_matrices(&self, entity_id: &EntityId) -> Option<&[[[f32; 4]; 4]]> {
        self.skeletal()?.sync.bone_matrices(entity_id)
    }

    /// The skeleton driving an entity (joint hierarchy + model-space globals
    /// from the last pose computation, e.g. for a debug armature overlay)
    fn skeleton(&self, entity_id: &EntityId) -> Option<&Skeleton> {
        self.skeletal()?.sync.skeleton(entity_id)
    }

    /// Model-space position of a named joint (bone_probe: camera anchors,
    /// attachment points)
    fn joint_position(&self, entity_id: &EntityId, joint: &str) -> Option<[f32; 3]> {
        self.skeletal()?.sync.joint_position(entity_id, joint)
    }

    /// Turn a joint by hand, in its own frame, on top of what the clips say;
    /// `None` gives it back. Takes effect at once, with or without a clip.
    fn set_joint_offset(&mut self, entity_id: EntityId, joint: usize, rotation: Option<[f32; 4]>) {
        self.skeletal_mut()
            .sync
            .set_joint_offset(entity_id, joint, rotation);
    }

    /// The joints turned by [`Self::set_joint_offset`].
    fn joint_offsets(&self, entity_id: &EntityId) -> Option<&BTreeMap<usize, [f32; 4]>> {
        self.skeletal()?.sync.joint_offsets(entity_id)
    }

    /// Seconds left and target of a layer weight ramp, if one is running
    fn skeletal_layer_fade(&self, entity_id: &EntityId, index: usize) -> Option<(f32, f32)> {
        self.skeletal()?.sync.layer_fade(entity_id, index)
    }

    /// Get skeletal playback state for an entity
    fn skeletal_playback_state(&self, entity_id: &EntityId) -> Option<&ClipPlaybackState>;

    /// Get node playback state for an entity
    fn node_playback_state(&self, entity_id: &EntityId) -> Option<&ClipPlaybackState>;

    /// Get the duration of a skeletal clip by name
    fn skeletal_clip_duration(&self, clip_name: &str) -> Option<f64> {
        self.skeletal()?.sync.get_clip_duration(clip_name)
    }

    /// Get the duration of a node clip by name
    fn node_clip_duration(&self, clip_name: &str) -> Option<f64> {
        self.nodes()?.sync.get_clip_duration(clip_name)
    }

    /// Names of all registered skeletal clips (sorted)
    fn skeletal_clip_names(&self) -> Vec<String> {
        let mut names = self
            .skeletal()
            .map(|k| k.sync.clip_names())
            .unwrap_or_default();
        names.sort();
        names
    }

    /// The resolved layer list driving an entity
    fn skeletal_layers(&self, entity_id: &EntityId) -> Option<&[AnimLayer]> {
        self.skeletal_playback_state(entity_id)
            .map(|s| s.layers.as_slice())
    }

    /// Per-joint composition bookkeeping from the last skeletal advance
    fn skeletal_layer_contribution(&self, entity_id: &EntityId) -> Option<&LayerContribution> {
        self.skeletal()?.sync.layer_contribution(entity_id)
    }

    /// Which joints a skeletal clip keys
    fn skeletal_clip_keyed_joints(&self, clip: &str, joint_count: usize) -> Option<Vec<bool>> {
        self.skeletal()?.sync.clip_keyed_joints(clip, joint_count)
    }

    // ── Stepping by hand (the model previewer) ──

    /// Advance skeletal clips, compute bone matrices, and retire finished
    /// crossfades and layer fades in the ECS
    fn advance_skeletal(&mut self, world: &mut FlintWorld, dt: f64);

    /// Advance node clips and write the child transforms
    fn advance_nodes(&mut self, world: &mut FlintWorld, dt: f64);

    /// Runtime-only mute for a layer (previewer solo/mute); not persisted
    fn set_skeletal_layer_mute(&mut self, entity_id: EntityId, index: usize, muted: bool) {
        self.skeletal_mut()
            .sync
            .set_layer_mute(entity_id, index, muted);
    }

    /// Clear runtime mutes for an entity
    fn clear_skeletal_layer_mutes(&mut self, entity_id: &EntityId) {
        self.skeletal_mut().sync.clear_layer_mutes(entity_id);
    }

    /// Two-bone IK over the world as it stands, with the skeletal kind's
    /// passes (their rest captures kept between calls): chains of entities
    /// (ADR 0070), then of a skin's joints (#2363).
    fn run_ik(&mut self, world: &mut FlintWorld) {
        self.skeletal_mut().solve_ik(world);
    }
}

impl Rig for AnimationSystem {
    fn skeletal(&self) -> Option<&SkeletalKind> {
        self.kind_of::<SkeletalKind>()
    }

    fn skeletal_mut(&mut self) -> &mut SkeletalKind {
        if self.kind_of::<SkeletalKind>().is_none() {
            self.add_kind(Box::new(SkeletalKind::new()));
        }
        self.kind_of_mut::<SkeletalKind>()
            .expect("the skeletal kind was just added")
    }

    fn nodes(&self) -> Option<&NodeKind> {
        self.kind_of::<NodeKind>()
    }

    fn nodes_mut(&mut self) -> &mut NodeKind {
        if self.kind_of::<NodeKind>().is_none() {
            self.add_kind(Box::new(NodeKind::new()));
        }
        self.kind_of_mut::<NodeKind>()
            .expect("the node kind was just added")
    }

    fn skeletal_playback_state(&self, entity_id: &EntityId) -> Option<&ClipPlaybackState> {
        self.state_of(SKELETAL, entity_id)
    }

    fn node_playback_state(&self, entity_id: &EntityId) -> Option<&ClipPlaybackState> {
        self.state_of(NODE, entity_id)
    }

    fn advance_skeletal(&mut self, world: &mut FlintWorld, dt: f64) {
        self.advance_kind(SKELETAL, world, dt);
    }

    fn advance_nodes(&mut self, world: &mut FlintWorld, dt: f64) {
        self.advance_kind(NODE, world, dt);
    }
}
