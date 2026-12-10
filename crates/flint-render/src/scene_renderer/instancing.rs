//! Instanced static draws (#1824): the copies of one mesh under one
//! material, drawn once a pass instead of once an entity.
//!
//! A forest is a few kinds of tree a thousand times over, and the draw list
//! had a draw an entity: a thousand trees were thousands of draws in the
//! scene pass and as many again in each shadow view, and their recording
//! and submission were most of the frame. Now, after each extraction,
//! [`Instancing::group`] finds the opaque statics (a `model`'s meshes and
//! procedural `bounds` boxes) that share a vertex buffer, an index buffer
//! and a material bind group (the mesh cache, the box cache and
//! `SharedMaterial` already share them) and cull the same faces, and makes
//! each set of [`MIN_BATCH`] or more a [`Batch`].
//!
//! A batch changes the order copies of different meshes draw in (all of a
//! batch at its first), which only exactly equal depths can see: drawn copy
//! by copy in list order through the instanced pipeline, the frame is the
//! per-entity frame byte for byte. A tie between faces of two batches is
//! no promise (#1833): under a `Less` test it goes to whichever draws
//! first, which was the extraction walk's order and is now the batches'
//! (the same every run). Blockout lies flush (a kerb on a road): batching
//! boxes moved one pixel of one golden's kerb seam, re-blessed.
//!
//! The items stay in the list, each answering every pass as itself: the
//! style mask, the selection outline, the veils, the frame's description,
//! the culls and a replay's controls see the same entities as before. Only
//! the scene pass and the shadow views draw a batch, once, where its first
//! drawn member is, through the instanced pipelines
//! (`instanced_pipeline.rs`, `shadow::InstancedShadow`), and skip its
//! other members. A pass culls a copy at a time as it culls an item (the
//! LOD and draw distance, the frustum, each shadow view's frustum): a
//! batch's draw is the slots of the members it would have drawn, a list of
//! `u32`s a pass, read as a per-instance vertex attribute.
//!
//! Each member's matrices are a slot of one storage buffer, in batch
//! order, written again only when one of them differs from what the buffer
//! holds (a copy moved, a batch gained or lost one). Buffers grow by
//! doubling and their bind groups are made again only then, so a still
//! scene allocates nothing a frame.
//!
//! A frame whose batchable items are the last grouping's (each where it
//! was, under the same key, none come or gone) keeps its batches (#1967):
//! one walk of the list gives each member its old place and reads its
//! matrices again, with no sort. That was 3.6-5.2 ms a frame of a still
//! 5,000-tree forest's extraction; a copy that moved keeps its place too.
//!
//! Off for a frame a replay steps (its controls hide entities, limit draws
//! and time them one by one), and for a pass whose instanced pipelines
//! aren't built: then every member draws as itself, as before.

use super::draw_list::{Blend, Draw, DrawItem, DrawList, Layer, VertexStage};
use crate::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use crate::pipeline::TransformUniforms;
use bytemuck::{Pod, Zeroable};
use std::ops::Range;
use std::sync::Arc;

/// The fewest copies that make a batch: a mesh drawn once draws as it did.
pub(super) const MIN_BATCH: usize = 2;

/// The smallest a buffer starts at, in elements.
const MIN_CAPACITY: u64 = 64;

/// An item's place in a batch: which, and its slot in the instance array.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Member {
    pub batch: u32,
    pub slot: u32,
}

/// One copy's matrices as `instances` holds them (mesh_vertex.wgsl's
/// `InstanceTransform`): its model and the inverse transpose its normals
/// take, both from its draw. A faded copy's band (#1892) is the inverse
/// transpose's last column (`[from, to, 0, 1]`, metres times the
/// draw-distance scale), which no normal reads: they are taken with w = 0.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct InstanceGpu {
    pub model: [[f32; 4]; 4],
    pub model_inv_transpose: [[f32; 4]; 4],
}

/// What makes two draws one batch's: the same mesh (vertex and index
/// buffers, by identity, and how much of them), the same material bind
/// group, the same faces culled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Key {
    vertex: usize,
    index: usize,
    index_count: u32,
    material: usize,
    double_sided: bool,
    /// Its copies dither away with distance (#1892): a pipeline of their own.
    faded: bool,
}

/// An item's key, when it may join a batch: an opaque, solid static mesh
/// (a `model`'s, or a procedural `bounds` box, #1833) through the plain
/// vertex stage. A wireframe box, a woozy draw and a blended one draw as
/// themselves.
fn key_of(item: &DrawItem) -> Option<Key> {
    if item.blend != Blend::Opaque || !matches!(item.vertex, VertexStage::Plain) {
        return None;
    }
    match &item.draw {
        Draw::Static(d) if !d.is_wireframe => Some(Key {
            vertex: Arc::as_ptr(&d.vertex_buffer) as usize,
            index: Arc::as_ptr(&d.index_buffer) as usize,
            index_count: d.index_count,
            material: Arc::as_ptr(&d.material_bind_group) as usize,
            double_sided: d.double_sided,
            faded: d.fade.is_some(),
        }),
        Draw::Static(_) | Draw::Billboard(_) | Draw::Feature(_) => None,
    }
}

/// One mesh under one material, and its members.
pub(super) struct Batch {
    pub vertex_buffer: Arc<CountedBuffer>,
    pub index_buffer: Arc<CountedBuffer>,
    pub index_count: u32,
    pub material_bind_group: Arc<wgpu::BindGroup>,
    pub double_sided: bool,
    /// Its copies dither away with distance (#1892, `lod.fade`).
    pub faded: bool,
    /// Its slots in the instance array (and in [`Instancing::members`]).
    pub slots: Range<u32>,
    /// This camera's scene pass: the first member it draws (its index in
    /// the opaque static layer), where the batch is drawn.
    pub lead: Option<u32>,
    /// The copies the scene pass draws: a range of the scene's slot list.
    pub scene: Range<u32>,
}

/// One batch in one shadow view: the view's uniform slot and its copies.
#[derive(Clone, Debug)]
pub(super) struct ShadowRun {
    pub batch: u32,
    /// Its slot in the shadow pass's shared draw uniforms.
    pub uniform_slot: u32,
    /// A range of the shadow slot list.
    pub copies: Range<u32>,
}

/// A buffer of `T`s that grows by doubling, made again only then.
#[derive(Default)]
struct Grown {
    buffer: Option<CountedBuffer>,
    /// In elements.
    capacity: u64,
}

impl Grown {
    /// Room for `len` elements of `size` bytes; true when the buffer was
    /// made again (its binds go with it).
    fn ensure(
        &mut self,
        device: &wgpu::Device,
        label: &str,
        usage: wgpu::BufferUsages,
        size: u64,
        len: u64,
    ) -> bool {
        if self.buffer.is_some() && len <= self.capacity {
            return false;
        }
        let mut capacity = self.capacity.max(MIN_CAPACITY);
        while capacity < len {
            capacity *= 2;
        }
        self.buffer = Some(device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some(label),
            size: capacity * size,
            usage: usage | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
        self.capacity = capacity;
        true
    }
}

/// The renderer's instanced draws (ADR 0118's subsystem shape): the frame's
/// batches and what their passes draw them with.
#[derive(Default)]
pub(super) struct Instancing {
    pub batches: Vec<Batch>,
    /// Each slot's item, an index in the opaque static layer, batch by batch.
    pub members: Vec<u32>,
    /// Each slot's matrices this extraction.
    transforms: Vec<InstanceGpu>,
    /// What the instance buffer holds.
    uploaded: Vec<InstanceGpu>,
    instances: Grown,
    /// The camera's uniforms an instanced scene draw reads (its `model`
    /// unread): written each camera.
    view: Option<CountedBuffer>,
    /// Group 0 of the scene pass's instanced draws: `view`, `instances`.
    scene_bind: Option<wgpu::BindGroup>,
    /// Group 0 of the shadow views' instanced draws, and the shadow draw
    /// buffer it binds, so it is made again when that grows.
    shadow_bind: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    /// The scene pass's slot list, and its buffer.
    scene_slots: Vec<u32>,
    scene_slot_buffer: Grown,
    /// The shadow views' slot list (every view's, one after another), and
    /// its buffer.
    shadow_slots: Vec<u32>,
    shadow_slot_buffer: Grown,
    /// The shadow views' runs, and each view's range of them, by view in
    /// the order the shadow pass draws its views.
    pub shadow_runs: Vec<ShadowRun>,
    pub shadow_views: Vec<Range<usize>>,
    /// Whether the scene pass draws batches this frame.
    pub scene_on: bool,
    /// Whether the shadow views draw batches this frame.
    pub shadow_on: bool,
    /// Batches and copies the scene pass drew, for the stats.
    pub scene_drawn: (u32, u32),
    /// Batch draws and copies the shadow views drew, for the stats.
    pub shadow_drawn: (u32, u32),
    /// Whether the last `group` kept the batches of the one before
    /// (#1967): the stats' and the tests' answer.
    pub kept: bool,
    /// What the last grouping was made from, in list order: each item
    /// that could join a batch (its key and index in the opaque static
    /// layer) and the place it was given. A frame whose items answer the
    /// same, item for item, has the same batches.
    listed: Vec<Listed>,
    /// The draw-distance scale the last grouping wrote the bands at.
    listed_scale: f32,
    /// Scratch: each listed item's key and its place in `listed`, then
    /// each run's start, end and first item.
    keyed: Vec<(Key, u32)>,
    runs: Vec<(u32, u32, u32)>,
}

/// One item the last grouping could batch: its key, its index in the
/// opaque static layer and, when it joined one, its batch and slot.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Listed {
    key: Key,
    item: u32,
    member: Option<Member>,
}

/// A copy's matrices as the instance array holds them: its draw's, with a
/// faded copy's band (#1892) times `draw_scale` in the last column.
fn instance_of(d: &super::DrawCall, draw_scale: f32) -> InstanceGpu {
    let mut model_inv_transpose = d.model_inv_transpose;
    if let Some([from, to]) = d.fade {
        model_inv_transpose[3] = [from * draw_scale, to * draw_scale, 0.0, 1.0];
    }
    InstanceGpu {
        model: d.model,
        model_inv_transpose,
    }
}

impl Instancing {
    /// Find the frame's batches among the opaque statics just extracted,
    /// and mark their members. After shallow wooze has marked its draws.
    /// An entity `alone` names draws as itself: one the style mask or the
    /// selection outline draws again, through its own transform. A faded
    /// copy (#1892) batches even alone, since only a batch fades; its band
    /// is written times `draw_scale`, the draw-distance scale its cut is
    /// taken at.
    pub fn group(
        &mut self,
        draws: &mut DrawList,
        alone: impl Fn(flint_core::EntityId) -> bool,
        draw_scale: f32,
    ) {
        flint_core::scope!("instancing::group");
        self.kept = self.keep_batches(draws, &alone, draw_scale);
        if self.kept {
            return;
        }
        let items = draws.layer_mut(Layer::OpaqueStatic);
        self.keyed.clear();
        self.listed.clear();
        self.listed_scale = draw_scale;
        for (i, item) in items.iter_mut().enumerate() {
            item.instance = None;
            if item.entity.is_some_and(&alone) {
                continue;
            }
            if let Some(key) = key_of(item) {
                self.keyed.push((key, self.listed.len() as u32));
                self.listed.push(Listed {
                    key,
                    item: i as u32,
                    member: None,
                });
            }
        }
        // Equal keys side by side, each run in list order
        self.keyed.sort_unstable();
        self.runs.clear();
        let mut start = 0;
        while start < self.keyed.len() {
            let key = self.keyed[start].0;
            let end = start
                + self.keyed[start..]
                    .iter()
                    .take_while(|(k, _)| *k == key)
                    .count();
            if end - start >= MIN_BATCH || key.faded {
                let first = self.listed[self.keyed[start].1 as usize].item;
                self.runs.push((start as u32, end as u32, first));
            }
            start = end;
        }
        // Batches in the order their first members are in the list, so the
        // slots (and a frame) come out the same in every run, whatever the
        // buffers' addresses
        self.runs.sort_unstable_by_key(|&(_, _, first)| first);

        self.batches.clear();
        self.members.clear();
        self.transforms.clear();
        for (batch, &(start, end, first)) in self.runs.iter().enumerate() {
            let Draw::Static(d) = &items[first as usize].draw else {
                continue;
            };
            let slots = self.members.len() as u32..self.members.len() as u32 + (end - start);
            self.batches.push(Batch {
                vertex_buffer: d.vertex_buffer.clone(),
                index_buffer: d.index_buffer.clone(),
                index_count: d.index_count,
                material_bind_group: d.material_bind_group.clone(),
                double_sided: d.double_sided,
                faded: d.fade.is_some(),
                slots,
                lead: None,
                scene: 0..0,
            });
            for &(_, n) in &self.keyed[start as usize..end as usize] {
                let listed = &mut self.listed[n as usize];
                let i = listed.item;
                let item = &mut items[i as usize];
                let Draw::Static(d) = &item.draw else {
                    continue;
                };
                let member = Member {
                    batch: batch as u32,
                    slot: self.members.len() as u32,
                };
                item.instance = Some(member);
                listed.member = Some(member);
                self.members.push(i);
                self.transforms.push(instance_of(d, draw_scale));
            }
        }
    }

    /// Give this frame's items the batches of the last grouping, when they
    /// would come out the same (#1967): every item that could join a batch
    /// is where the last one was, under the same key, and no other came or
    /// went, at the same draw-distance scale. Then each member takes its
    /// old place and only the matrices are read again (a copy may have
    /// moved), in one walk of the list: a still forest groups nothing, and
    /// a forest whose trees move only reads where they went. False, having
    /// marked some items and written some slots, when anything differs:
    /// the full grouping after it writes every one.
    ///
    /// A key's buffers and bind group are compared by address. A batch
    /// holds its first member's, so the objects a batch's key names are
    /// alive, and an item with that key now holds those same objects: its
    /// copy draws through the batch as it would alone. An address an item
    /// left that a new object took can only match a key no batch holds,
    /// and such an item draws as itself either way.
    fn keep_batches(
        &mut self,
        draws: &mut DrawList,
        alone: &impl Fn(flint_core::EntityId) -> bool,
        draw_scale: f32,
    ) -> bool {
        if self.listed.is_empty() || draw_scale != self.listed_scale {
            return false;
        }
        let items = draws.layer_mut(Layer::OpaqueStatic);
        let mut listed = self.listed.iter();
        for (i, item) in items.iter_mut().enumerate() {
            item.instance = None;
            if item.entity.is_some_and(alone) {
                continue;
            }
            let Some(key) = key_of(item) else {
                continue;
            };
            let Some(was) = listed.next() else {
                return false;
            };
            if was.key != key || was.item != i as u32 {
                return false;
            }
            if let (Some(member), Draw::Static(d)) = (was.member, &item.draw) {
                item.instance = Some(member);
                self.transforms[member.slot as usize] = instance_of(d, draw_scale);
            }
        }
        listed.next().is_none()
    }

    /// Whether the frame has a batch.
    pub fn any(&self) -> bool {
        !self.batches.is_empty()
    }

    /// Take this camera's switches (`render_to`, after the culls): the
    /// scene pass draws batches when its pipelines are built, the shadow
    /// views when theirs are; neither under a replay's controls.
    pub fn set_on(&mut self, scene: bool, shadow: bool) {
        self.scene_on = self.any() && scene;
        self.shadow_on = self.any() && shadow;
        self.scene_drawn = (0, 0);
        self.shadow_drawn = (0, 0);
    }

    /// Whether the scene pass draws `item` as part of a batch.
    pub fn scene_batched(&self, item: &DrawItem) -> bool {
        self.scene_on && item.instance.is_some()
    }

    /// Whether the shadow views draw `item` as part of a batch.
    pub fn shadow_batched(&self, item: &DrawItem) -> bool {
        self.shadow_on && item.instance.is_some()
    }

    /// Put the copies' matrices on the GPU if they differ from what it
    /// holds, and make the scene pass's group 0 when it has none (or the
    /// instance buffer grew). Once a camera, before any pass records.
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene_layout: Option<&wgpu::BindGroupLayout>,
    ) {
        if !self.any() {
            return;
        }
        flint_core::scope!("instancing::upload", self.transforms.len());
        let grew = self.instances.ensure(
            device,
            "Instance Transforms",
            wgpu::BufferUsages::STORAGE,
            std::mem::size_of::<InstanceGpu>() as u64,
            self.transforms.len() as u64,
        );
        if grew {
            self.scene_bind = None;
            self.shadow_bind = None;
        }
        if grew || self.uploaded != self.transforms {
            if let Some(buffer) = &self.instances.buffer {
                queue.write_buffer_counted(buffer, 0, bytemuck::cast_slice(&self.transforms));
            }
            self.uploaded.clone_from(&self.transforms);
        }
        if self.view.is_none() {
            self.view = Some(device.create_buffer_counted(&wgpu::BufferDescriptor {
                label: Some("Instanced View Uniforms"),
                size: std::mem::size_of::<TransformUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.scene_bind = None;
        }
        if let (None, Some(layout), Some(view), Some(instances)) = (
            &self.scene_bind,
            scene_layout,
            &self.view,
            &self.instances.buffer,
        ) {
            self.scene_bind = Some(
                device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    label: Some("Instanced Transform Bind Group"),
                    layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: view.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: instances.as_entire_binding(),
                        },
                    ],
                }),
            );
        }
    }

    /// This camera's scene pass: each batch's drawn members (as the culls
    /// left them), its lead, the slot list on the GPU, and the camera's
    /// uniforms. After the camera's culls, before the scene pass records.
    pub fn prepare_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        draws: &DrawList,
        camera: &TransformUniforms,
    ) {
        self.scene_slots.clear();
        if !self.scene_on {
            return;
        }
        flint_core::scope!("instancing::prepare_scene", self.members.len());
        let items = draws.layer(Layer::OpaqueStatic);
        let mut drawn = (0u32, 0u32);
        for batch in &mut self.batches {
            batch.lead = None;
            let start = self.scene_slots.len() as u32;
            for slot in batch.slots.clone() {
                let i = self.members[slot as usize];
                if items[i as usize].drawn() {
                    batch.lead.get_or_insert(i);
                    self.scene_slots.push(slot);
                }
            }
            batch.scene = start..self.scene_slots.len() as u32;
            if !batch.scene.is_empty() {
                drawn.0 += 1;
                drawn.1 += batch.scene.len() as u32;
            }
        }
        self.scene_drawn = drawn;
        if let Some(view) = &self.view {
            queue.write_buffer_counted(view, 0, bytemuck::bytes_of(camera));
        }
        upload_slots(
            device,
            queue,
            &mut self.scene_slot_buffer,
            "Instanced Scene Slots",
            &self.scene_slots,
        );
    }

    /// Start the shadow views' runs (`render_shadow_pass`'s gather).
    pub fn begin_shadows(&mut self) {
        self.shadow_slots.clear();
        self.shadow_runs.clear();
        self.shadow_views.clear();
        self.shadow_drawn = (0, 0);
    }

    /// One shadow view's runs: each batch's members `casts` takes, each run
    /// given the next uniform slot by `next_uniform` (which the gather
    /// fills with the view's matrix). Views are added in the order the
    /// pass draws them.
    pub fn add_shadow_view(
        &mut self,
        draws: &DrawList,
        casts: impl Fn(&DrawItem) -> bool,
        mut next_uniform: impl FnMut() -> u32,
    ) {
        let from = self.shadow_runs.len();
        if self.shadow_on {
            let items = draws.layer(Layer::OpaqueStatic);
            for (b, batch) in self.batches.iter().enumerate() {
                let start = self.shadow_slots.len() as u32;
                for slot in batch.slots.clone() {
                    let i = self.members[slot as usize];
                    if casts(&items[i as usize]) {
                        self.shadow_slots.push(slot);
                    }
                }
                let copies = start..self.shadow_slots.len() as u32;
                if !copies.is_empty() {
                    self.shadow_drawn.0 += 1;
                    self.shadow_drawn.1 += copies.len() as u32;
                    self.shadow_runs.push(ShadowRun {
                        batch: b as u32,
                        uniform_slot: next_uniform(),
                        copies,
                    });
                }
            }
        }
        self.shadow_views.push(from..self.shadow_runs.len());
    }

    /// Put the shadow views' slot list on the GPU and make their group 0
    /// over `draw_buffer` (the shadow pass's shared uniforms, after it has
    /// grown for this frame) when it has none for it.
    pub fn finish_shadows(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: Option<&wgpu::BindGroupLayout>,
        draw_buffer: &wgpu::Buffer,
    ) {
        if self.shadow_runs.is_empty() {
            return;
        }
        upload_slots(
            device,
            queue,
            &mut self.shadow_slot_buffer,
            "Instanced Shadow Slots",
            &self.shadow_slots,
        );
        if self
            .shadow_bind
            .as_ref()
            .is_some_and(|(buffer, _)| buffer != draw_buffer)
        {
            self.shadow_bind = None;
        }
        if let (None, Some(layout), Some(instances)) =
            (&self.shadow_bind, layout, &self.instances.buffer)
        {
            let bind = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("Instanced Shadow Bind Group"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: draw_buffer,
                            offset: 0,
                            size: wgpu::BufferSize::new(std::mem::size_of::<
                                crate::shadow::ShadowDrawUniforms,
                            >() as u64),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: instances.as_entire_binding(),
                    },
                ],
            });
            self.shadow_bind = Some((draw_buffer.clone(), bind));
        }
    }

    /// The scene pass's group 0 and slot buffer, when it draws batches.
    pub fn scene_binds(&self) -> Option<(&wgpu::BindGroup, &wgpu::Buffer)> {
        Some((
            self.scene_bind.as_ref()?,
            self.scene_slot_buffer.buffer.as_ref()?,
        ))
    }

    /// The shadow views' group 0 and slot buffer, when they draw batches.
    pub fn shadow_binds(&self) -> Option<(&wgpu::BindGroup, &wgpu::Buffer)> {
        Some((
            &self.shadow_bind.as_ref()?.1,
            self.shadow_slot_buffer.buffer.as_ref()?,
        ))
    }
}

/// Write `slots` into `grown`, growing it first if it must.
fn upload_slots(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    grown: &mut Grown,
    label: &str,
    slots: &[u32],
) {
    if slots.is_empty() {
        return;
    }
    grown.ensure(
        device,
        label,
        wgpu::BufferUsages::VERTEX,
        std::mem::size_of::<u32>() as u64,
        slots.len() as u64,
    );
    if let Some(buffer) = &grown.buffer {
        queue.write_buffer_counted(buffer, 0, bytemuck::cast_slice(slots));
    }
}
