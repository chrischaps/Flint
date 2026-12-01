//! Skinned entities' per-entity state, owned by [`SkinningState`] (ADR 0118,
//! #736; the rig package's since #1744): each entity's own bone buffer (so
//! entities instancing one asset can play different clips) and the CPU copy
//! the style scissor bounds with (#385), shadow bones of their own, living
//! props' echoes (#228) and whether they may only lighten, per-part tints
//! and soft silhouettes (#582), and the skinned draws' bone bind groups
//! kept across frames. Hosts write it through [`RigFeature`](super::RigFeature)'s
//! writers; its `prepare` reads it while it builds the draws.

use flint_core::EntityId;
use flint_render::feature::mesh::MAX_BONES;
use flint_render::frame_replay::{BoneMatrix, PaletteEntry, PaletteKind};
use flint_render::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// The tables the skinned draws are built from.
#[derive(Default)]
pub(crate) struct SkinningState {
    /// Per-entity bone matrix buffers. The `GpuSkinnedMesh` bone buffer is
    /// shared by every entity that instances the asset, so entities playing
    /// different clips need their own storage or the last upload wins.
    pub(crate) bone_buffers: HashMap<EntityId, CountedBuffer>,
    /// The bone matrices last written for each entity, and for each
    /// asset's shared buffer, kept on the CPU to bound the posed meshes
    /// for the per-entity style scissor (#385).
    pub(crate) bone_matrices: HashMap<EntityId, Vec<[[f32; 4]; 4]>>,
    pub(crate) asset_bone_matrices: HashMap<String, Vec<[[f32; 4]; 4]>>,
    /// Which entity each asset's shared palette is written from (#1177): the
    /// lowest id that has written the asset. A scene spawns in name order, so
    /// that is the first by name, the same every run whatever order the
    /// entities' writes come in; the last writer was a different entity from
    /// run to run.
    pub(crate) asset_bone_owner: HashMap<String, EntityId>,
    /// Entities whose shadow follows other bones than they're drawn with.
    pub(crate) shadow_bone_buffers: HashMap<EntityId, CountedBuffer>,
    /// Per entity, what each skinned part's vertex colour is multiplied by.
    pub(crate) part_tints: HashMap<EntityId, Vec<[f32; 3]>>,
    /// Per entity, how soft each skinned part's silhouette is (#582); a part
    /// missing or at 0 is a hard edge.
    pub(crate) part_softness: HashMap<EntityId, Vec<f32>>,
    /// Living props' echoes, in the order they draw. Empty costs nothing.
    pub(crate) echoes: HashMap<EntityId, Vec<EntityEcho>>,
    /// The entities whose echoes may only add light.
    pub(crate) echo_lighten: HashSet<EntityId>,
    /// Bone bind groups of skinned draws, by entity and sub-mesh.
    pub(crate) bone_binds: HashMap<(EntityId, u32), CachedBoneBind>,
}

/// One skinned draw's bone bind group, kept across frames like the core's
/// draw binds. It points at the entity's own bone buffer once
/// `update_bone_matrices` has made one, and at the asset's shared buffer
/// before that; `from_entity` records which, so the switch rebuilds it.
pub(crate) struct CachedBoneBind {
    pub from_entity: bool,
    pub bind_group: Arc<wgpu::BindGroup>,
    pub touched: u64,
}

/// Write `matrices` into a bone buffer from bone `first`, stopping at its end.
pub(crate) fn write_bones(
    queue: &wgpu::Queue,
    buffer: &wgpu::Buffer,
    first: usize,
    matrices: &[[[f32; 4]; 4]],
) {
    let room = MAX_BONES.saturating_sub(first);
    let matrices = &matrices[..matrices.len().min(room)];
    if !matrices.is_empty() {
        queue.write_buffer_counted(
            buffer,
            (first * std::mem::size_of::<[[f32; 4]; 4]>()) as u64,
            bytemuck::cast_slice(matrices),
        );
    }
}

/// The `bone_binds` key bit for a draw's shadow bones, when it has its
/// own apart from the bones it's drawn with.
pub(crate) const SHADOW_BONE_KEY: u32 = 1 << 30;

/// One faint copy of a skinned entity (#228): bones of its own and how opaque
/// it draws. The rest it takes from the entity's own draw at extraction.
pub(crate) struct EntityEcho {
    pub(crate) bones: CountedBuffer,
    pub(crate) bind_group: Arc<wgpu::BindGroup>,
    pub(crate) opacity: f32,
}

impl SkinningState {
    /// Upload an entity's bone matrices to the GPU.
    ///
    /// Each skinned entity gets its own storage buffer (created on first use),
    /// so several entities instancing the same asset can play different clips.
    /// The asset's shared buffer (`asset_buffer`) is also written so code
    /// paths that draw the asset without an entity (previews) keep animating,
    /// and an entity before its own first write draws in a pose; with several
    /// entities on one asset only its owner writes it (`asset_bone_owner`,
    /// #1177). `due` is the motion hold's say (#405,
    /// `SceneRenderer::bones_due`), asked only once the entity has a buffer.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update_bone_matrices(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        due: &mut dyn FnMut(EntityId) -> bool,
        asset_buffer: Option<&wgpu::Buffer>,
        entity_id: EntityId,
        asset_name: &str,
        matrices: &[[[f32; 4]; 4]],
    ) {
        // A pose held on twos (#405) is written once a tick; the frames
        // between draw the buffer as it was, CPU copies included
        if self.bone_buffers.contains_key(&entity_id) && !due(entity_id) {
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(matrices);
        let capacity = MAX_BONES * std::mem::size_of::<[[f32; 4]; 4]>();
        let buffer = self.bone_buffers.entry(entity_id).or_insert_with(|| {
            device.create_buffer_counted(&wgpu::BufferDescriptor {
                label: Some(&format!(
                    "{} Bone Buffer (entity {:?})",
                    asset_name, entity_id
                )),
                size: capacity as u64,
                // COPY_SRC: a frame capture reads the palettes back (#1086)
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        });
        queue.write_buffer_counted(buffer, 0, &bytes[..bytes.len().min(capacity)]);
        let kept = &matrices[..matrices.len().min(MAX_BONES)];
        let entity = self.bone_matrices.entry(entity_id).or_default();
        entity.clear();
        entity.extend_from_slice(kept);
        if !self.write_asset_palette(entity_id, asset_name, kept) {
            return;
        }
        // Its sub-meshes share one buffer
        if let Some(buffer) = asset_buffer {
            queue.write_buffer_counted(buffer, 0, bytes);
        }
    }

    /// Copy `kept` into the asset's CPU palette if `entity_id` owns it, taking
    /// the asset if no lower id has written it yet. Says whether it did, so
    /// the caller writes the shared GPU buffer only then.
    fn write_asset_palette(
        &mut self,
        entity_id: EntityId,
        asset_name: &str,
        kept: &[[[f32; 4]; 4]],
    ) -> bool {
        match self.asset_bone_owner.get_mut(asset_name) {
            Some(owner) if *owner < entity_id => return false,
            Some(owner) => *owner = entity_id,
            None => {
                self.asset_bone_owner
                    .insert(asset_name.to_string(), entity_id);
            }
        }
        if let Some(asset) = self.asset_bone_matrices.get_mut(asset_name) {
            asset.clear();
            asset.extend_from_slice(kept);
        } else {
            self.asset_bone_matrices
                .insert(asset_name.to_string(), kept.to_vec());
        }
        true
    }

    /// Write part of an entity's own bones, from bone `first`, and nothing else.
    ///
    /// This is [`update_bone_matrices`](Self::update_bone_matrices) for a palette
    /// that changes every frame on many entities (#212): that one writes the
    /// asset's shared buffer too, which forty trees would do forty times to no
    /// effect, since each draws from its own.
    pub(crate) fn write_entity_bones(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        entity_id: EntityId,
        first: usize,
        matrices: &[[[f32; 4]; 4]],
    ) {
        let buffer = self
            .bone_buffers
            .entry(entity_id)
            .or_insert_with(|| create_entity_bones(device, "Entity Bone Buffer"));
        write_bones(queue, buffer, first, matrices);
    }

    /// Give an entity's shadow its own bones, from the shadow pass's next frame,
    /// or write them again.
    pub(crate) fn write_entity_shadow_bones(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        entity_id: EntityId,
        matrices: &[[[f32; 4]; 4]],
    ) {
        let buffer = self
            .shadow_bone_buffers
            .entry(entity_id)
            .or_insert_with(|| create_entity_bones(device, "Entity Shadow Bone Buffer"));
        write_bones(queue, buffer, 0, matrices);
    }

    /// Write part of the bones of echo `echo` of a skinned entity, from bone
    /// `first`, and say how opaque it draws. Writing an echo is what makes it
    /// exist. It then draws from the next extraction, after everything opaque,
    /// in the entity's own colours and with no depth write, in `echo` order. An
    /// entity that's never written one pays nothing.
    ///
    /// Write the whole palette first: until then its bones are zero, which puts
    /// it nowhere.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write_entity_echo_bones(
        &mut self,
        bone_layout: Option<&wgpu::BindGroupLayout>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        entity_id: EntityId,
        echo: usize,
        opacity: f32,
        first: usize,
        matrices: &[[[f32; 4]; 4]],
    ) {
        let Some(bone_layout) = bone_layout else {
            return;
        };
        let echoes = self.echoes.entry(entity_id).or_default();
        while echoes.len() <= echo {
            let bones = create_entity_bones(device, "Entity Echo Bone Buffer");
            let bind_group = flint_render::feature::bone_bind(device, bone_layout, &bones);
            echoes.push(EntityEcho {
                bones,
                bind_group: Arc::new(bind_group),
                opacity: 0.0,
            });
        }
        echoes[echo].opacity = opacity;
        write_bones(queue, &echoes[echo].bones, first, matrices);
    }

    /// Stop drawing an entity's echoes from `count` on. Their buffers stay, ready
    /// for the next write, so a slider sweeping a count allocates nothing on its
    /// way back up: an opacity of 0 is what leaves one out at extraction.
    pub(crate) fn set_entity_echo_count(&mut self, entity_id: EntityId, count: usize) {
        if let Some(echoes) = self.echoes.get_mut(&entity_id) {
            for echo in echoes.iter_mut().skip(count) {
                echo.opacity = 0.0;
            }
        }
    }

    /// How an entity's echoes meet what's behind them: over it at their
    /// opacity (`false`, the default), or `lighten`, the brighter of the two,
    /// so an echo can only add light and never darken the form it's behind.
    pub(crate) fn set_entity_echo_lighten(&mut self, entity_id: EntityId, lighten: bool) {
        if lighten {
            self.echo_lighten.insert(entity_id);
        } else {
            self.echo_lighten.remove(&entity_id);
        }
    }

    /// Multiply the vertex colour of one part of an entity's skinned mesh by
    /// `tint`. Materials are shared by content, so a few distinct tints cost a
    /// few materials, however many entities use them: keep them few.
    pub(crate) fn set_entity_part_tint(
        &mut self,
        entity_id: EntityId,
        part: usize,
        tint: [f32; 3],
    ) {
        let tints = self.part_tints.entry(entity_id).or_default();
        if tints.len() <= part {
            tints.resize(part + 1, [1.0; 3]);
        }
        tints[part] = tint;
    }

    /// How soft one part of an entity's skinned mesh is at its silhouette
    /// (#582), 0 to 1: above 0 its alpha falls where the surface turns away
    /// from the eye, so the outline feathers, and the part draws translucent,
    /// after everything opaque; its echoes feather with it. 0 is a hard edge,
    /// drawn exactly as with no softness at all. Shared by content like a
    /// tint, so a few distinct values cost a few materials.
    pub(crate) fn set_entity_part_softness(
        &mut self,
        entity_id: EntityId,
        part: usize,
        softness: f32,
    ) {
        let softness = if softness.is_finite() {
            softness.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let parts = self.part_softness.entry(entity_id).or_default();
        if parts.len() <= part {
            parts.resize(part + 1, 0.0);
        }
        parts[part] = softness;
    }

    /// Drop every table (a scene is unloaded).
    pub(crate) fn clear(&mut self) {
        self.bone_buffers.clear();
        self.bone_matrices.clear();
        self.asset_bone_matrices.clear();
        self.asset_bone_owner.clear();
        self.shadow_bone_buffers.clear();
        self.part_tints.clear();
        self.part_softness.clear();
        self.echoes.clear();
        self.echo_lighten.clear();
        self.bone_binds.clear();
    }
}

fn create_entity_bones(device: &wgpu::Device, label: &str) -> CountedBuffer {
    device.create_buffer_counted(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (MAX_BONES * std::mem::size_of::<[[f32; 4]; 4]>()) as u64,
        // COPY_SRC: a frame capture reads the palettes back (#1086)
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

// ── A frame's capture: the rig's section (ADR 0141 section 9, #1744) ──

/// A per-entity table, by entity name.
fn by_entity<T: Clone>(
    map: &HashMap<EntityId, Vec<T>>,
    cx: &flint_render::feature::CaptureCx<'_>,
) -> BTreeMap<String, Vec<T>> {
    map.iter()
        .map(|(id, v)| (cx.name(*id), v.clone()))
        .collect()
}

/// The file a capture keeps the bone palettes in, under `replay/rig/`.
pub const SKINNING_BIN: &str = "skinning.bin";

/// The rig's section of a captured frame's renderer state: what the core's
/// `ReplayRenderer` held before #1744 (`skinning`, `asset_bones`,
/// `part_tints`, `part_softness`, `echo_lighten`), under the same names, with
/// the palettes in its own `skinning.bin`.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RigSection {
    /// The index of `replay/rig/skinning.bin`: every bone, shadow and echo
    /// palette, by entity name.
    pub skinning: Vec<PaletteEntry>,
    /// Each skinned asset's shared palette (what an entity without its own
    /// buffer draws with), by asset name: kept on the CPU, so copied, not
    /// read back. Empty unless a draw of the frame binds one.
    pub asset_bones: BTreeMap<String, Vec<BoneMatrix>>,
    pub part_tints: BTreeMap<String, Vec<[f32; 3]>>,
    pub part_softness: BTreeMap<String, Vec<f32>>,
    /// The entities whose echoes may only add light.
    pub echo_lighten: Vec<String>,
}

impl SkinningState {
    /// The section for a captured frame: each palette copied into
    /// `skinning.bin` (after the frame's last draw), by entity name, the
    /// rest from the CPU.
    pub(crate) fn capture(&self, cx: &mut flint_render::feature::CaptureCx<'_>) -> RigSection {
        let mut section = RigSection::default();
        // By name, so two runs list them alike
        let by_name = |cx: &flint_render::feature::CaptureCx<'_>, ids: Vec<EntityId>| {
            let mut named: Vec<_> = ids.into_iter().map(|id| (cx.name(id), id)).collect();
            named.sort();
            named
        };
        let mut stage = |cx: &mut flint_render::feature::CaptureCx<'_>,
                         mut entry: PaletteEntry,
                         source: &wgpu::Buffer| {
            if let Some(offset) = cx.copy(SKINNING_BIN, source) {
                entry.offset = offset;
                entry.count = (source.size() / std::mem::size_of::<BoneMatrix>() as u64) as u32;
                section.skinning.push(entry);
            }
        };
        for (entity, id) in by_name(cx, self.bone_buffers.keys().copied().collect()) {
            let entry = PaletteEntry {
                entity,
                kind: PaletteKind::Bones,
                ..Default::default()
            };
            stage(cx, entry, &self.bone_buffers[&id]);
        }
        for (entity, id) in by_name(cx, self.shadow_bone_buffers.keys().copied().collect()) {
            let entry = PaletteEntry {
                entity,
                kind: PaletteKind::Shadow,
                ..Default::default()
            };
            stage(cx, entry, &self.shadow_bone_buffers[&id]);
        }
        for (entity, id) in by_name(cx, self.echoes.keys().copied().collect()) {
            for (i, echo) in self.echoes[&id].iter().enumerate() {
                let entry = PaletteEntry {
                    entity: entity.clone(),
                    kind: PaletteKind::Echo,
                    echo: Some(i),
                    opacity: Some(echo.opacity),
                    ..Default::default()
                };
                stage(cx, entry, &echo.bones);
            }
        }
        // Only while a draw binds an asset's shared palette (an entity
        // before its first own write); it is its owner's, the lowest id
        // that wrote the asset (#1177), so the same every run
        if self.bone_binds.values().any(|b| !b.from_entity) {
            section.asset_bones = self
                .asset_bone_matrices
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
        }
        section.part_tints = by_entity(&self.part_tints, cx);
        section.part_softness = by_entity(&self.part_softness, cx);
        let mut echo_lighten: Vec<String> =
            self.echo_lighten.iter().map(|id| cx.name(*id)).collect();
        echo_lighten.sort();
        section.echo_lighten = echo_lighten;
        section
    }

    /// Put back a section's palettes (`skinning`: `skinning.bin`'s bytes),
    /// asset palettes, part tints and softness and which echoes lighten.
    /// What names no entity of `world`, and palettes past the end of the
    /// file, are said.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn restore(
        &mut self,
        bone_layout: Option<&wgpu::BindGroupLayout>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        world: &flint_ecs::FlintWorld,
        meshes: &flint_render::MeshCache,
        section: &RigSection,
        skinning: &[u8],
    ) -> Vec<String> {
        let mut unknown = std::collections::BTreeSet::new();
        let mut id_of = |name: &str| {
            let id = world.get_id(name);
            if id.is_none() {
                unknown.insert(name.to_string());
            }
            id
        };
        let palette = |e: &PaletteEntry| -> Option<Vec<BoneMatrix>> {
            let start = e.offset as usize;
            let end = start + e.count as usize * std::mem::size_of::<BoneMatrix>();
            skinning
                .get(start..end)
                .map(bytemuck::pod_collect_to_vec::<u8, BoneMatrix>)
        };
        let mut short = 0usize;
        for e in &section.skinning {
            let (Some(id), Some(m)) = (id_of(&e.entity), palette(e)) else {
                short += palette(e).is_none() as usize;
                continue;
            };
            match e.kind {
                PaletteKind::Bones => {
                    self.write_entity_bones(device, queue, id, 0, &m);
                    // The CPU copy the style scissor bounds with
                    let kept = &m[..m.len().min(MAX_BONES)];
                    self.bone_matrices.insert(id, kept.to_vec());
                }
                PaletteKind::Shadow => self.write_entity_shadow_bones(device, queue, id, &m),
                PaletteKind::Echo => {
                    let opacity = e.opacity.unwrap_or(1.0);
                    self.write_entity_echo_bones(
                        bone_layout,
                        device,
                        queue,
                        id,
                        e.echo.unwrap_or(0),
                        opacity,
                        0,
                        &m,
                    );
                }
            }
        }
        for (asset, m) in &section.asset_bones {
            self.asset_bone_matrices.insert(asset.clone(), m.clone());
            if let Some(mesh) = meshes.get_skinned(asset).and_then(|meshes| meshes.first()) {
                queue.write_buffer_counted(&mesh.bone_buffer, 0, bytemuck::cast_slice(m));
            }
        }
        for (name, tints) in &section.part_tints {
            if let Some(id) = id_of(name) {
                for (part, tint) in tints.iter().enumerate() {
                    self.set_entity_part_tint(id, part, *tint);
                }
            }
        }
        for (name, soft) in &section.part_softness {
            if let Some(id) = id_of(name) {
                for (part, s) in soft.iter().enumerate() {
                    self.set_entity_part_softness(id, part, *s);
                }
            }
        }
        for name in &section.echo_lighten {
            if let Some(id) = id_of(name) {
                self.set_entity_echo_lighten(id, true);
            }
        }
        let mut said: Vec<String> = unknown
            .into_iter()
            .map(|n| format!("the capture's renderer state names {n:?}, which the replay's world has no entity of"))
            .collect();
        if short > 0 {
            said.push(format!(
                "{short} bone palettes run past the end of skinning.bin"
            ));
        }
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A palette whose every bone is moved along x by `x`, told apart by it.
    fn palette(x: f32) -> Vec<[[f32; 4]; 4]> {
        let mut m = [[0.0; 4]; 4];
        for (i, row) in m.iter_mut().enumerate() {
            row[i] = 1.0;
        }
        m[3][0] = x;
        vec![m; 3]
    }

    /// Three entities on one asset (the tavern's bartender and two patrons,
    /// #1177), written frame after frame in shuffled orders: the asset's
    /// palette is the lowest id's every frame, so every run agrees.
    #[test]
    fn the_asset_palette_is_the_same_whatever_order_entities_write_in() {
        let ids = [3u64, 7, 12].map(EntityId::from_raw);
        let orders = [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ];
        let asset = "YBotWithIdle.glb";
        let mut runs = Vec::new();
        for (run, order) in orders.iter().enumerate() {
            let mut skinning = SkinningState::default();
            let mut frames = Vec::new();
            for frame in 0..4 {
                // The order turns again from frame to frame
                for k in 0..3 {
                    let i = order[(k + frame + run) % 3];
                    let pose = palette(ids[i].0 as f32 * 100.0 + frame as f32);
                    skinning.write_asset_palette(ids[i], asset, &pose);
                }
                frames.push(skinning.asset_bone_matrices[asset].clone());
            }
            assert_eq!(skinning.asset_bone_owner[asset], ids[0]);
            runs.push(frames);
        }
        for (run, frames) in runs.iter().enumerate() {
            assert_eq!(frames, &runs[0], "run {run} took another palette");
        }
        // The owner's pose of that frame, not one it wrote before
        assert_eq!(runs[0][2], palette(302.0));
    }

    /// An entity alone on its asset (a preview) keeps animating it, a lower
    /// id writing later takes it over, and each asset has its own owner.
    #[test]
    fn a_lone_entity_owns_its_asset_until_a_lower_id_writes() {
        let mut skinning = SkinningState::default();
        let (low, high) = (EntityId::from_raw(2), EntityId::from_raw(9));
        assert!(skinning.write_asset_palette(high, "a", &palette(1.0)));
        assert!(skinning.write_asset_palette(high, "a", &palette(2.0)));
        assert_eq!(skinning.asset_bone_matrices["a"], palette(2.0));
        assert!(skinning.write_asset_palette(low, "a", &palette(3.0)));
        assert!(!skinning.write_asset_palette(high, "a", &palette(4.0)));
        assert_eq!(skinning.asset_bone_matrices["a"], palette(3.0));
        assert!(skinning.write_asset_palette(high, "b", &palette(5.0)));
        assert_eq!(skinning.asset_bone_matrices["b"], palette(5.0));
        // A scene unloaded forgets the owners
        skinning.clear();
        assert!(skinning.write_asset_palette(high, "a", &palette(6.0)));
    }

    /// The section reads what the core's `ReplayRenderer` wrote before
    /// #1744: the same names, so a capture from before restores through it.
    #[test]
    fn the_section_is_the_old_fields_by_their_names() {
        let old = flint_render::frame_replay::ReplayRenderer {
            skinning: vec![PaletteEntry {
                entity: "bot".into(),
                count: 256,
                ..Default::default()
            }],
            echo_lighten: vec!["tree".into()],
            ..Default::default()
        };
        let json = serde_json::to_value(&old).unwrap();
        let section: RigSection = serde_json::from_value(json).unwrap();
        assert_eq!(section.skinning, old.skinning);
        assert_eq!(section.echo_lighten, old.echo_lighten);
    }
}
