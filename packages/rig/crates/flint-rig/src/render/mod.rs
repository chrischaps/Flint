//! The rig package's render half (ADR 0141, #1744): GPU skinning on the
//! render-feature seam. Behind the crate's `render` feature, which its
//! `player` and `cli` parts turn on, so a game with `rig = false` links no
//! skinned pipeline and its renderer draws no skinned mesh.
//!
//! [`RigFeature`] has three draw kinds, at the ranks the core's skinned
//! layers had, so the scene pass's order and every pixel are what they were:
//!
//! | Kind | Band | Shadow, geometry | Coverage |
//! |---|---|---|---|
//! | `Opaque skinned` | `Opaque(10)` | `AsSkinned`, and the style albedo | none |
//! | `Blended skinned` | `Blended(10)`, by origin | `AsSkinned` (it casts only for a soft edge) | `AsSkinned` (a soft edge writes depth: not fog-veiled) |
//! | `Echoes` | `Blended(20)`, by origin | none | `Own` (front faces) |
//!
//! The vertex stage and the bone layout stay the core's (ADR 0141 section
//! 4): every pass that redraws a skinned mesh binds its `MeshRef`'s bones
//! through its own skinned pipeline. What this half owns is the scene's
//! skinned pipelines (opaque, blended, soft edge, echo lighten, the
//! wireframe's lines, shallow wooze's woozy set), the skinned models
//! ([`models`], #1843: each asset's sub-meshes and shared bone buffer,
//! loaded through the seam's model-load point), the bone state
//! ([`skinning`]: each entity's bones, shadow bones, echoes, part tints and
//! softness) and the extraction that reads it into draws, through the
//! core's model material and bind cache (`PrepareCx::model_material`,
//! `mesh_binds`).
//!
//! Its input is no per-frame type: hosts write bones through
//! [`upload_skin`] (a clip's pose, gated by the motion hold) and the
//! writers on the feature itself (`renderer.feature_mut::<RigFeature>()`),
//! which keep their state across frames as the renderer's did. A captured
//! frame keeps it as the `rig` section ([`RigSection`]) and
//! `replay/rig/skinning.bin`; a capture from before #1744 restores from
//! `inputs.json`'s old `renderer` fields and `replay/skinning.bin`.

mod models;
mod pipeline;
mod skinning;

pub use models::{GpuSkinnedMesh, SkinnedModels};
pub use pipeline::{source, wire_source, EchoVeils, SkinnedPipeline};
pub use skinning::{RigSection, SKINNING_BIN};

use flint_core::components as comp;
use flint_core::{EntityId, Transform};
use flint_ecs::FlintWorld;
use flint_render::feature::mesh::{self, BlendMode, WoozePipelineSet, FEATURE_KEY};
use flint_render::feature::*;
use flint_render::gpu_counts::{CountedBuffer, CountedDevice};
use skinning::{CachedBoneBind, SkinningState, SHADOW_BONE_KEY};
use std::sync::Arc;

/// Opaque skinned meshes.
const OPAQUE: KindId = KindId(0);
/// Blended skinned meshes, and a body translucent only for its soft edge.
const BLENDED: KindId = KindId(1);
/// Living props' echoes (#228).
const ECHOES: KindId = KindId(2);

static KINDS: [KindAnswers; 3] = [
    KindAnswers {
        name: "Opaque skinned",
        // After the opaque statics, before billboards: the core's layer's
        band: Band::Opaque(10),
        sort: Sort::Kept,
        // Their bounds move with their bones: never culled, as before
        cull: Cull::Never,
        blend: Blends::Opaque,
        shadow: Redraw::AsSkinned,
        geometry: Redraw::AsSkinned,
        albedo: true,
        coverage: Coverage::None,
        styled: true,
        selectable: true,
        wooze: true,
        wireframe: Lines::Meshes,
    },
    KindAnswers {
        name: "Blended skinned",
        band: Band::Blended(10),
        // Back to front by each mesh's origin, an entity's parts in order
        sort: Sort::ByOrigin,
        cull: Cull::Never,
        blend: Blends::Blended,
        shadow: Redraw::AsSkinned,
        geometry: Redraw::AsSkinned,
        albedo: false,
        coverage: Coverage::AsSkinned,
        styled: true,
        selectable: true,
        wooze: true,
        wireframe: Lines::Meshes,
    },
    KindAnswers {
        name: "Echoes",
        band: Band::Blended(20),
        // By their entity's origin; an entity's echoes keep their order
        // (farthest from now first)
        sort: Sort::ByOrigin,
        cull: Cull::Never,
        blend: Blends::Blended,
        shadow: Redraw::None,
        geometry: Redraw::None,
        albedo: false,
        // Front faces only, as the scene draws them
        coverage: Coverage::Own,
        styled: false,
        selectable: false,
        wooze: false,
        wireframe: Lines::None,
    },
];

/// One draw of the frame: what the scene, the wireframe and the echoes'
/// veils bind.
struct RigDraw {
    vertex: Arc<CountedBuffer>,
    index: Arc<CountedBuffer>,
    index_count: u32,
    transform: Arc<wgpu::BindGroup>,
    material: Arc<wgpu::BindGroup>,
    bones: Arc<wgpu::BindGroup>,
    blend: Blend,
    double_sided: bool,
    /// Translucent only for its soft edge (#582).
    soft_edge_only: bool,
    /// Unique-edge index buffer for the wireframe views (shares the skinned
    /// vertex buffer, so the lines follow the pose), kept in [`Wires`].
    wire: Option<(Arc<CountedBuffer>, u32)>,
}

/// Each skinned mesh's unique edges while the wireframe views draw it
/// (#2297): made once from its triangles, not every frame, and dropped the
/// first prepare that draws none of them. Keyed by the mesh's index buffer,
/// which each entry holds so its address keys no other.
#[derive(Default)]
struct Wires {
    edges: std::collections::HashMap<usize, WireEdges>,
}

struct WireEdges {
    _source: Arc<CountedBuffer>,
    /// `None`: the mesh has no triangle.
    lines: Option<(Arc<CountedBuffer>, u32)>,
    touched: u64,
}

impl Wires {
    /// `skinned`'s edges, made the first frame a view draws it.
    fn of(
        &mut self,
        device: &wgpu::Device,
        skinned: &GpuSkinnedMesh,
        frame: u64,
    ) -> Option<(Arc<CountedBuffer>, u32)> {
        let key = Arc::as_ptr(&skinned.index_buffer) as usize;
        let entry = self.edges.entry(key).or_insert_with(|| {
            let indices = mesh::triangles_to_wireframe_indices(&skinned.triangle_indices());
            let lines = (!indices.is_empty()).then(|| {
                let buffer = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                    label: Some("Skinned Wireframe Index Buffer"),
                    contents: bytemuck::cast_slice(&indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
                (Arc::new(buffer), indices.len() as u32)
            });
            WireEdges {
                _source: skinned.index_buffer.clone(),
                lines,
                touched: frame,
            }
        });
        entry.touched = frame;
        entry.lines.clone()
    }
}

/// GPU skinning's render feature.
#[derive(Default)]
pub struct RigFeature {
    pipeline: Option<Arc<SkinnedPipeline>>,
    /// Shallow wooze's set (#215): made the first frame a skinned draw drifts.
    woozy: Option<Arc<WoozePipelineSet>>,
    /// The echoes' veils, made the first frame an echo draws.
    veils: Option<Arc<EchoVeils>>,
    /// The core's bone layout, kept for the echoes' bind groups.
    bone_layout: Option<wgpu::BindGroupLayout>,
    format: Option<(wgpu::TextureFormat, u32)>,
    skinning: SkinningState,
    /// The skinned models it holds, by asset (#1843).
    models: SkinnedModels,
    /// The frame's draws: an item's index is its place here.
    draws: Vec<RigDraw>,
    /// Counts prepares, for the bone binds' eviction.
    frame: u64,
    /// The wireframe views' edges (#2297).
    wires: Wires,
}

impl RigFeature {
    /// A feature with nothing built yet: what the package's maker makes.
    pub fn new() -> Self {
        Self::default()
    }

    /// The maker the package registers (`Registry::render_feature`).
    pub fn make(_: &FeatureCx) -> Box<dyn RenderFeature> {
        Box::new(Self::new())
    }

    /// The skinned models it holds (#1843).
    pub fn skinned_models(&self) -> &SkinnedModels {
        &self.models
    }

    /// The draws of the frame last prepared.
    pub fn draw_count(&self) -> usize {
        self.draws.len()
    }

    /// Upload an entity's bone matrices (`asset`'s sub-meshes share
    /// `asset_buffer`); see [`upload_skin`], which hosts call.
    #[allow(clippy::too_many_arguments)]
    pub fn update_bone_matrices(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        due: &mut dyn FnMut(EntityId) -> bool,
        asset_buffer: Option<&wgpu::Buffer>,
        entity: EntityId,
        asset: &str,
        matrices: &[[[f32; 4]; 4]],
    ) {
        self.skinning.update_bone_matrices(
            device,
            queue,
            due,
            asset_buffer,
            entity,
            asset,
            matrices,
        );
    }

    /// Write part of an entity's own bones, from bone `first`, and nothing
    /// else: a palette that changes every frame on many entities (#212).
    pub fn write_entity_bones(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        entity: EntityId,
        first: usize,
        matrices: &[[[f32; 4]; 4]],
    ) {
        self.skinning
            .write_entity_bones(device, queue, entity, first, matrices);
    }

    /// Give an entity's shadow its own bones, from the shadow pass's next
    /// frame, or write them again.
    pub fn write_entity_shadow_bones(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        entity: EntityId,
        matrices: &[[[f32; 4]; 4]],
    ) {
        self.skinning
            .write_entity_shadow_bones(device, queue, entity, matrices);
    }

    /// Write part of the bones of echo `echo` of a skinned entity and say
    /// how opaque it draws: writing an echo is what makes it exist (#228).
    #[allow(clippy::too_many_arguments)]
    pub fn write_entity_echo_bones(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        entity: EntityId,
        echo: usize,
        opacity: f32,
        first: usize,
        matrices: &[[[f32; 4]; 4]],
    ) {
        self.skinning.write_entity_echo_bones(
            self.bone_layout.as_ref(),
            device,
            queue,
            entity,
            echo,
            opacity,
            first,
            matrices,
        );
    }

    /// Stop drawing an entity's echoes from `count` on (their buffers stay).
    pub fn set_entity_echo_count(&mut self, entity: EntityId, count: usize) {
        self.skinning.set_entity_echo_count(entity, count);
    }

    /// Whether an entity's echoes may only add light (`echo_blend =
    /// "lighten"`).
    pub fn set_entity_echo_lighten(&mut self, entity: EntityId, lighten: bool) {
        self.skinning.set_entity_echo_lighten(entity, lighten);
    }

    /// Multiply one part's vertex colour by `tint`.
    pub fn set_entity_part_tint(&mut self, entity: EntityId, part: usize, tint: [f32; 3]) {
        self.skinning.set_entity_part_tint(entity, part, tint);
    }

    /// How soft one part is at its silhouette (#582), 0 to 1.
    pub fn set_entity_part_softness(&mut self, entity: EntityId, part: usize, softness: f32) {
        self.skinning
            .set_entity_part_softness(entity, part, softness);
    }

    /// Forget the draws' bone binds (a host cleared the models they bind:
    /// `SceneRenderer::clear_model_data`, the previewer's next model).
    pub fn forget_bone_binds(&mut self) {
        self.skinning.bone_binds.clear();
    }

    /// Drop every entity's bones, echoes, tints and the draws' bone binds:
    /// what a scene's load does, and an editor that replaces its model.
    pub fn clear_entity_bone_buffers(&mut self) {
        self.skinning.clear();
    }

    /// The pipeline of one scene draw, and the back faces' first for alpha.
    fn scene_pipelines<'a>(
        &'a self,
        sp: &'a SkinnedPipeline,
        kind: KindId,
        d: &RigDraw,
        woozy: bool,
    ) -> Option<(Option<&'a wgpu::RenderPipeline>, &'a wgpu::RenderPipeline)> {
        let w = if woozy { self.woozy.as_deref() } else { None };
        if woozy && w.is_none() {
            return None;
        }
        Some(match kind {
            ECHOES => (
                None,
                if d.blend == Blend::Lighten {
                    &sp.echo_lighten_pipeline
                } else {
                    &sp.transparent_alpha_pipeline
                },
            ),
            OPAQUE => match (w, d.double_sided) {
                (Some(w), true) => (None, &w.opaque_double_sided),
                (Some(w), false) => (None, &w.opaque),
                (None, true) => (None, &sp.pipeline_double_sided),
                (None, false) => (None, &sp.pipeline),
            },
            _ if d.soft_edge_only && w.is_none() => (None, &sp.soft_edge_pipeline),
            _ => {
                let mode = d.blend.mesh_mode();
                match (w, mode) {
                    (Some(w), BlendMode::Alpha) => (Some(&w.alpha_back), &w.alpha_front),
                    (Some(w), mode) => (None, w.blended(mode)),
                    (None, BlendMode::Alpha) => (
                        Some(&sp.transparent_alpha_back_pipeline),
                        &sp.transparent_alpha_pipeline,
                    ),
                    (None, BlendMode::Additive) => (None, &sp.transparent_additive_pipeline),
                    (None, BlendMode::Multiply) => (None, &sp.transparent_multiply_pipeline),
                }
            }
        })
    }

    /// Build the woozy set if a draw drifts this frame and it isn't yet.
    fn ensure_woozy(&mut self, device: &wgpu::Device) {
        if self.woozy.is_some() {
            return;
        }
        let (Some(sp), Some(key)) = (&self.pipeline, self.format) else {
            return;
        };
        self.woozy = Some(flint_render::pipeline_cache::shared(
            device,
            "rig: wooze skinned",
            key,
            || {
                WoozePipelineSet::skinned(
                    device,
                    &sp.pipeline_layout,
                    &sp.shader,
                    "fs_skinned",
                    key.0,
                    key.1,
                )
            },
        ));
    }

    /// One skinned entity's draws (#1744, the core's `extract_skinned_entity`
    /// until then): a draw a sub-mesh, its echoes after, each through the
    /// core's material and binds.
    #[allow(clippy::too_many_arguments)]
    fn extract_entity(
        &mut self,
        cx: &mut PrepareCx<'_>,
        world: &FlintWorld,
        entity_id: EntityId,
        asset_name: &str,
        model_matrix: [[f32; 4]; 4],
        need_overlay: bool,
        any_woozy: &mut bool,
        any_echo: &mut bool,
    ) {
        let Some(skinned_meshes) = self.models.get(asset_name) else {
            return;
        };
        let inv_transpose = mesh::inverse_transpose(&model_matrix);
        let pbr = cx.debug == flint_render::DebugMode::Pbr;
        // All of an entity's echoes read the transform of its first part, as
        // every part's holds the same matrices.
        let mut echo_transform: Option<Arc<wgpu::BindGroup>> = None;
        // Debug views are for the geometry itself, and return an alpha of 1.
        let echoes = if pbr {
            self.skinning.echoes.get(&entity_id)
        } else {
            None
        };
        let echoes_lighten = self.skinning.echo_lighten.contains(&entity_id);
        // A soft silhouette (#582). Debug views are of the geometry, opaque.
        let part_softness = if pbr {
            self.skinning.part_softness.get(&entity_id)
        } else {
            None
        };
        // An entity's echoes come a part at a time; they go in a whole echo
        // at a time, in its order, which keeps overlapping copies from
        // flickering
        let mut echo_items: Vec<(usize, RigDraw, FeatureItem)> = Vec::new();
        for (mesh_index, gpu_mesh) in skinned_meshes.iter().enumerate() {
            let transform_uniforms = TransformUniforms {
                view_proj: [[0.0; 4]; 4],
                model: model_matrix,
                model_inv_transpose: inv_transpose,
                camera_pos: [0.0; 3],
                _pad: 0.0,
            };
            let mut material = cx.model_material(world, entity_id, &gpu_mesh.material);
            if let Some(tint) = self
                .skinning
                .part_tints
                .get(&entity_id)
                .and_then(|tints| tints.get(mesh_index))
            {
                for (out, by) in material.uniforms.vertex_tint.iter_mut().zip(tint) {
                    *out *= by;
                }
            }
            if let Some(softness) = part_softness
                .and_then(|parts| parts.get(mesh_index))
                .filter(|softness| **softness > 0.0)
            {
                material.uniforms.set_edge_softness(*softness);
            }
            let key = (entity_id, FEATURE_KEY | mesh_index as u32);
            let binds = cx.mesh_binds(key, &transform_uniforms, &material);

            let entity_bones = self.skinning.bone_buffers.get(&entity_id);
            let from_entity = entity_bones.is_some();
            let stale = self
                .skinning
                .bone_binds
                .get(&key)
                .is_none_or(|b| b.from_entity != from_entity);
            if stale {
                let bind_group = cx.bone_bind(entity_bones.unwrap_or(&gpu_mesh.bone_buffer));
                self.skinning.bone_binds.insert(
                    key,
                    CachedBoneBind {
                        from_entity,
                        bind_group: Arc::new(bind_group),
                        touched: 0,
                    },
                );
            }
            let bone = self.skinning.bone_binds.get_mut(&key).unwrap();
            bone.touched = self.frame;
            let bone_bind_group = bone.bind_group.clone();

            // One draw per echo per part, in the part's own colours (tint and
            // all) at the echo's opacity. No more buffers than the opacities
            // and colours in use: a material is shared by its content.
            for (echo, copy) in echoes.into_iter().flatten().enumerate() {
                if copy.opacity <= 0.0 {
                    continue;
                }
                let mut uniforms = material.clone();
                uniforms.uniforms.opacity = copy.opacity;
                let echo_key = mesh::hash_parts(&[
                    &binds.kept.material_key().to_le_bytes(),
                    &copy.opacity.to_le_bytes(),
                ]);
                let (bind_group, kept) = cx.shared_material(&uniforms, echo_key);
                let blend = if echoes_lighten {
                    Blend::Lighten
                } else {
                    Blend::Alpha
                };
                let transform = echo_transform
                    .get_or_insert_with(|| binds.transform.clone())
                    .clone();
                let draw = RigDraw {
                    vertex: gpu_mesh.vertex_buffer.clone(),
                    index: gpu_mesh.index_buffer.clone(),
                    index_count: gpu_mesh.index_count,
                    transform: transform.clone(),
                    material: bind_group.clone(),
                    bones: copy.bind_group.clone(),
                    blend,
                    double_sided: false,
                    soft_edge_only: false,
                    wire: None,
                };
                // An echo casts nothing: the shadow is the prop's own
                let item = FeatureItem {
                    entity: Some(entity_id),
                    blend,
                    casts_shadow: false,
                    index: 0,
                    mesh: Some(MeshRef {
                        vertex: gpu_mesh.vertex_buffer.clone(),
                        vertex_offset: 0,
                        index: gpu_mesh.index_buffer.clone(),
                        index_count: gpu_mesh.index_count,
                        model: model_matrix,
                        transform,
                        material: Some(bind_group),
                        double_sided: false,
                        bones: Some(copy.bind_group.clone()),
                        shadow_bones: None,
                        kept: Some(kept),
                    }),
                    bounds: None,
                    triangles: 0,
                    pipeline: pipeline_name(ECHOES, blend, false, false),
                    instances: 1,
                    soft_edge: false,
                    lod: None,
                };
                echo_items.push((echo, draw, item));
            }

            // Most draws' shadows follow the bones they're drawn with.
            let shadow_bones = match self.skinning.shadow_bone_buffers.get(&entity_id) {
                None => None,
                Some(bones) => {
                    let shadow_key = (entity_id, key.1 | SHADOW_BONE_KEY);
                    let frame = self.frame;
                    let shadow = self
                        .skinning
                        .bone_binds
                        .entry(shadow_key)
                        .or_insert_with(|| CachedBoneBind {
                            from_entity: true,
                            bind_group: Arc::new(cx.bone_bind(bones)),
                            touched: 0,
                        });
                    shadow.touched = frame;
                    Some(shadow.bind_group.clone())
                }
            };

            // A soft edge (#582) draws translucent too, but stops the light whole.
            let soft_edge_only = !material.see_through && material.uniforms.edge_softness() > 0.0;
            let is_transparent = material.see_through || soft_edge_only;
            let blend = material.blend(is_transparent);
            let opaque = blend == Blend::Opaque;

            // Wireframe edges for debug modes: unique edges of the triangle
            // list, indexed into the same skinned vertex buffer so the lines
            // are posed by the bone matrices exactly like the surface.
            let wire = if need_overlay {
                self.wires.of(cx.device, gpu_mesh, self.frame)
            } else {
                None
            };

            let world_aabb = {
                let bones = self
                    .skinning
                    .bone_matrices
                    .get(&entity_id)
                    .or_else(|| self.skinning.asset_bone_matrices.get(asset_name))
                    .map_or(&[][..], Vec::as_slice);
                let (lo, hi) = posed_aabb(bones, gpu_mesh.aabb_min, gpu_mesh.aabb_max);
                mesh::transform_aabb(&model_matrix, lo, hi)
            };
            let index = self.draws.len() as u32;
            self.draws.push(RigDraw {
                vertex: gpu_mesh.vertex_buffer.clone(),
                index: gpu_mesh.index_buffer.clone(),
                index_count: gpu_mesh.index_count,
                transform: binds.transform.clone(),
                material: binds.material.clone(),
                bones: bone_bind_group.clone(),
                blend,
                double_sided: gpu_mesh.material.double_sided,
                soft_edge_only,
                wire,
            });
            let woozy = cx.push(
                if opaque { OPAQUE } else { BLENDED },
                FeatureItem {
                    entity: Some(entity_id),
                    blend,
                    // A translucent skinned mesh casts only for its soft edge
                    casts_shadow: material.casts_shadow && (opaque || soft_edge_only),
                    index,
                    mesh: Some(MeshRef {
                        vertex: gpu_mesh.vertex_buffer.clone(),
                        vertex_offset: 0,
                        index: gpu_mesh.index_buffer.clone(),
                        index_count: gpu_mesh.index_count,
                        model: model_matrix,
                        transform: binds.transform,
                        material: Some(binds.material),
                        double_sided: gpu_mesh.material.double_sided,
                        bones: Some(bone_bind_group),
                        shadow_bones,
                        kept: Some(binds.kept),
                    }),
                    bounds: Some(world_aabb),
                    triangles: 0,
                    pipeline: pipeline_name(
                        if opaque { OPAQUE } else { BLENDED },
                        blend,
                        gpu_mesh.material.double_sided,
                        soft_edge_only,
                    ),
                    instances: 1,
                    soft_edge: soft_edge_only,
                    lod: None,
                },
            );
            *any_woozy |= woozy;
        }

        // A whole echo at a time, in its order (stable)
        echo_items.sort_by_key(|(echo, _, _)| *echo);
        for (_, draw, mut item) in echo_items {
            item.index = self.draws.len() as u32;
            self.draws.push(draw);
            cx.push(ECHOES, item);
            *any_echo = true;
        }
    }
}

/// Upload a clip's pose of `entity` (its skeleton's bone matrices) to the
/// rig feature `renderer` draws with: what the skeletal kind's skins go up
/// through each frame (the animation package's `Stage::Pose`), the model
/// previewer and procgen's still meshes. A motion hold (#405) lets it
/// through once a tick. Nothing without the feature.
pub fn upload_skin(
    renderer: &mut flint_render::SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    entity: EntityId,
    asset: &str,
    matrices: &[[[f32; 4]; 4]],
) {
    // Its sub-meshes' shared buffer
    let Some(rig) = renderer.feature::<RigFeature>() else {
        return;
    };
    let asset_buffer = rig.models.asset_bones(asset).cloned();
    let has = rig.skinning.bone_buffers.contains_key(&entity);
    // Asked only once the entity has a buffer, as the renderer did
    let due = !has || renderer.bones_due(entity);
    if let Some(rig) = renderer.feature_mut::<RigFeature>() {
        rig.update_bone_matrices(
            device,
            queue,
            &mut |_| due,
            asset_buffer.as_deref().map(|b| &**b),
            entity,
            asset,
            matrices,
        );
    }
}

/// The bounds of a skinned mesh whose bind-pose box is `min..max` once
/// posed by `bones` (#385). A skinned vertex is a weighted blend of its
/// position under up to four bone matrices; with weights summing to one
/// the blend lies in the box around every bone's image of the bind-pose
/// box. The bind-pose box itself (identity bones) and the origin (a bone
/// slot never written reads as zero) are in too, so the bound holds
/// whichever slots a vertex names.
pub fn posed_aabb(bones: &[[[f32; 4]; 4]], min: [f32; 3], max: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let mut lo = [0.0f32; 3];
    let mut hi = [0.0f32; 3];
    for i in 0..3 {
        lo[i] = min[i].min(0.0);
        hi[i] = max[i].max(0.0);
    }
    for bone in bones {
        let (a, b) = mesh::transform_aabb(bone, min, max);
        for i in 0..3 {
            lo[i] = lo[i].min(a[i]);
            hi[i] = hi[i].max(b[i]);
        }
    }
    (lo, hi)
}

/// The pipeline a draw's description names (#1817): the core's names for
/// its skinned draws before #1744. A draw that drifts is named `wooze ...`
/// by the core.
fn pipeline_name(
    kind: KindId,
    blend: Blend,
    double_sided: bool,
    soft_edge_only: bool,
) -> &'static str {
    match kind {
        ECHOES if blend == Blend::Lighten => "echo lighten",
        ECHOES => "skinned alpha (echo)",
        OPAQUE if double_sided => "skinned double-sided",
        OPAQUE => "skinned",
        _ if soft_edge_only => "skinned soft edge",
        _ => match blend.mesh_mode() {
            BlendMode::Alpha => "skinned alpha (back, then front)",
            BlendMode::Additive => "skinned additive",
            BlendMode::Multiply => "skinned multiply",
        },
    }
}

impl RenderFeature for RigFeature {
    fn name(&self) -> &'static str {
        crate::PACKAGE_NAME
    }

    fn kinds(&self) -> &'static [KindAnswers] {
        &KINDS
    }

    fn places(&self) -> &'static [PlaceAt] {
        &[]
    }

    fn build_pipelines(&mut self, cx: &PipelineCx<'_>) {
        let (device, format, samples) = (cx.device, cx.format, cx.samples);
        let layouts = cx.layouts;
        // Kept across renderers on the device by the set's key (#911)
        let pipeline =
            flint_render::pipeline_cache::shared(device, "rig: skinned", cx.cache_key(), || {
                SkinnedPipeline::new(device, format, &layouts, samples)
            });
        self.bone_layout = Some(layouts.bones.clone());
        self.format = Some(cx.cache_key());
        self.pipeline = Some(pipeline);
        // A woozy set at the old sample count is rebuilt at this one
        if self.woozy.take().is_some() {
            self.ensure_woozy(device);
        }
    }

    fn new_view(&self) -> Option<Box<dyn std::any::Any + Send>> {
        None
    }

    fn swap_view(&mut self, _: &mut Box<dyn std::any::Any + Send>) {}

    fn entity_components(&self) -> &'static [&'static str] {
        &[]
    }

    fn entity(
        &mut self,
        _: &mut EntityCx<'_>,
        _: &FlintWorld,
        _: EntityId,
        _: [[f32; 4]; 4],
    ) -> bool {
        false
    }

    fn records(&self, _: Place) -> Records {
        Records::Yes
    }

    fn casts_into(&self, _: usize, _: Option<f32>) -> bool {
        false
    }

    fn grab(&self, _: &mut EncodeCx<'_>) {}

    fn draws_at(&self, _: Place) -> bool {
        false
    }

    fn targets(&self) -> Vec<(&'static str, wgpu::Texture)> {
        Vec::new()
    }

    fn texture_bytes(&self) -> u64 {
        0
    }

    fn listed(&self, _: Place, _: &mut dyn FnMut(Listed)) -> bool {
        false
    }

    fn bind_scene(&mut self, _: &mut BindCx<'_>, _: &FlintWorld) {
        // Nothing of the last scene: its entities' ids never come back
        self.skinning.clear();
        self.draws.clear();
    }

    fn prepare(&mut self, cx: &mut PrepareCx<'_>, world: &FlintWorld, _: &FeatureInputs<'_>) {
        self.frame = self.frame.wrapping_add(1);
        self.draws.clear();
        // Bones went up before the rates were known: a hold that starts
        // this frame keeps what they show (#405)
        if cx.motion_held() {
            for id in self.skinning.bone_buffers.keys() {
                cx.bones_shown(*id);
            }
        }
        let need_overlay = cx.wireframes();
        let hidden = world.hidden_entities();
        let (mut any_woozy, mut any_echo) = (false, false);
        // No copy of each entity's names (#1831): a forest of still models
        // paid 4-5 ms a frame here to find none skinned
        for id in world.ids_by_name() {
            if hidden.contains(&id) {
                continue;
            }
            let model = world.view(id, comp::MODEL);
            let Some(asset) = model.opt_str("asset") else {
                continue;
            };
            if !self.models.holds_model(asset) {
                continue;
            }
            let asset = asset.to_string();
            // Drawn: blended between physics' steps for a moving body (#1683)
            let live = world
                .drawn_matrix(id)
                .unwrap_or_else(|| Transform::default().to_matrix());
            // Held on twos (#405): where it was drawn when its tick began
            let model_matrix = cx.held_matrix(id, live);
            self.extract_entity(
                cx,
                world,
                id,
                &asset,
                model_matrix,
                need_overlay,
                &mut any_woozy,
                &mut any_echo,
            );
        }
        if any_woozy {
            self.ensure_woozy(cx.device);
        }
        if any_echo && self.veils.is_none() {
            let (device, layouts) = (cx.device, cx.layouts);
            self.veils = Some(flint_render::pipeline_cache::shared(
                device,
                "rig: echo veils",
                (),
                || EchoVeils::new(device, &layouts),
            ));
        }
        // Drop the bone binds no draw used this frame
        let frame = self.frame;
        self.skinning.bone_binds.retain(|_, b| b.touched == frame);
        self.wires.edges.retain(|_, e| e.touched == frame);
    }

    fn camera(&mut self, _: &CameraCx<'_>) {
        // The core writes every draw's transform and material flags (their
        // binds are kept, `MeshRef::kept`)
    }

    fn encode(&mut self, _: Place, _: &mut EncodeCx<'_>) {}

    fn draw(&self, _: Place, _: &mut PassCx<'_, '_>) {}

    fn draw_items(&self, pass: PassKind, cx: &mut PassCx<'_, '_>, items: &[&FeatureDraw]) {
        let Some(sp) = self.pipeline.as_deref() else {
            return;
        };
        match pass {
            PassKind::Scene => {
                let mut bound: Option<*const wgpu::RenderPipeline> = None;
                // Through the pass (a replay's overdraw view binds each
                // one's twin, #1817): `false` makes no draw
                fn set(
                    cx: &mut PassCx<'_, '_>,
                    bound: &mut Option<*const wgpu::RenderPipeline>,
                    p: &wgpu::RenderPipeline,
                ) -> bool {
                    if *bound == Some(p as *const _) {
                        return true;
                    }
                    let set = cx.set_pipeline(p);
                    *bound = set.then_some(p as *const _);
                    set
                }
                // Echoes: a tree's echoes share a transform, and an echo's
                // parts its bones, so a grove rebinds those far less often
                // than it draws
                let mut transform: Option<&Arc<wgpu::BindGroup>> = None;
                let mut bones: Option<&Arc<wgpu::BindGroup>> = None;
                for item in items {
                    let Some(d) = self.draws.get(item.index as usize) else {
                        continue;
                    };
                    let Some((back, front)) = self.scene_pipelines(sp, item.kind, d, item.woozy)
                    else {
                        continue;
                    };
                    if item.kind == ECHOES {
                        // Front faces only, and in a fixed order with no
                        // depth write, so they can't hide each other
                        if !set(cx, &mut bound, front) {
                            continue;
                        }
                        if transform.is_none_or(|t| !Arc::ptr_eq(t, &d.transform)) {
                            cx.pass.set_bind_group(0, &*d.transform, &[]);
                            transform = Some(&d.transform);
                        }
                        if bones.is_none_or(|b| !Arc::ptr_eq(b, &d.bones)) {
                            cx.pass.set_bind_group(3, &*d.bones, &[]);
                            bones = Some(&d.bones);
                        }
                        cx.pass.set_bind_group(1, &*d.material, &[]);
                    } else {
                        cx.pass.set_bind_group(0, &*d.transform, &[]);
                        cx.pass.set_bind_group(1, &*d.material, &[]);
                        // An opaque one finds the lights at group 2 already
                        if d.blend != Blend::Opaque {
                            cx.pass.set_bind_group(2, cx.lights, &[]);
                        }
                        cx.pass.set_bind_group(3, &*d.bones, &[]);
                        // The next echo binds its own
                        transform = None;
                        bones = None;
                    }
                    cx.pass.set_vertex_buffer(0, d.vertex.slice(..));
                    cx.pass
                        .set_index_buffer(d.index.slice(..), wgpu::IndexFormat::Uint32);
                    if let Some(back) = back {
                        if set(cx, &mut bound, back) {
                            cx.pass.draw_indexed(0..d.index_count, 0, 0..1);
                        }
                    }
                    if set(cx, &mut bound, front) {
                        cx.pass.draw_indexed(0..d.index_count, 0, 0..1);
                    }
                }
            }
            // The echoes' own coverage, front faces only: each by its alpha,
            // a lightening echo too in the style veil (it can't know how
            // much light it adds there), and only adding light in the fog
            // veil's
            PassKind::FogVeil | PassKind::StyleVeil => {
                let Some(veils) = self.veils.as_deref() else {
                    return;
                };
                for item in items {
                    let Some(d) = self.draws.get(item.index as usize) else {
                        continue;
                    };
                    let pipeline = match pass {
                        PassKind::FogVeil if d.blend == Blend::Lighten => &veils.fog_light,
                        PassKind::FogVeil => &veils.fog_covers,
                        _ => &veils.style,
                    };
                    cx.pass.set_pipeline(pipeline);
                    cx.pass.set_bind_group(0, &*d.transform, &[]);
                    cx.pass.set_bind_group(1, &*d.material, &[]);
                    cx.pass.set_bind_group(2, cx.lights, &[]);
                    cx.pass.set_bind_group(3, &*d.bones, &[]);
                    cx.pass.set_vertex_buffer(0, d.vertex.slice(..));
                    cx.pass
                        .set_index_buffer(d.index.slice(..), wgpu::IndexFormat::Uint32);
                    cx.pass.draw_indexed(0..d.index_count, 0, 0..1);
                }
            }
            // The wireframe views (`Lines::Meshes`): each mesh's edges, posed
            PassKind::Wireframe { .. } => {
                cx.pass.set_pipeline(&sp.wire_line_pipeline);
                for item in items {
                    let Some(d) = self.draws.get(item.index as usize) else {
                        continue;
                    };
                    let Some((wire, count)) = &d.wire else {
                        continue;
                    };
                    cx.pass.set_bind_group(0, &*d.transform, &[]);
                    // Its own material at group 1, which the line pipeline's
                    // layout names and its shader never reads: what the
                    // pass's last draw left there may be another layout's
                    // (terrain's lines, drawn first in the wireframe-only
                    // view since #1740, crashed main with both on screen)
                    cx.pass.set_bind_group(1, &*d.material, &[]);
                    cx.pass.set_bind_group(3, &*d.bones, &[]);
                    cx.pass.set_vertex_buffer(0, d.vertex.slice(..));
                    cx.pass
                        .set_index_buffer(wire.slice(..), wgpu::IndexFormat::Uint32);
                    cx.pass.draw_indexed(0..*count, 0, 0..1);
                }
            }
        }
    }

    fn submitted(&mut self) {}

    fn capture(&self, cx: &mut CaptureCx<'_>) -> Option<serde_json::Value> {
        // A frame only described carries no bone state
        if !cx.copies() {
            return None;
        }
        let section = self.skinning.capture(cx);
        (section != RigSection::default())
            .then(|| serde_json::to_value(section).ok())
            .flatten()
    }

    fn restore(
        &mut self,
        cx: &mut RestoreCx<'_>,
        section: RestoreSection<'_>,
        files: &InputFiles,
    ) -> Vec<String> {
        let section: RigSection = match section {
            RestoreSection::Written(v) => match serde_json::from_value(v.clone()) {
                Ok(s) => s,
                Err(e) => return vec![format!("the rig's section of the capture: {e}")],
            },
            // A capture from before #1744: the core's old fields, by the
            // same names
            RestoreSection::Legacy(r) => RigSection {
                skinning: r.skinning.clone(),
                asset_bones: r.asset_bones.clone(),
                part_tints: r.part_tints.clone(),
                part_softness: r.part_softness.clone(),
                echo_lighten: r.echo_lighten.clone(),
            },
        };
        let skinning = files.get(SKINNING_BIN).unwrap_or(&[]);
        self.skinning.restore(
            self.bone_layout.as_ref(),
            cx.device,
            cx.queue,
            cx.world,
            &self.models,
            &section,
            skinning,
        )
    }

    fn fresh_only(&self, _: &FlintWorld) -> Vec<String> {
        Vec::new()
    }

    fn capture_input(
        &self,
        _: &FeatureInputs<'_>,
        _: &FlintWorld,
        _: &mut InputFiles,
    ) -> Option<serde_json::Value> {
        None
    }

    fn restore_input(
        &self,
        _: InputSection<'_>,
        _: &FlintWorld,
        _: &InputFiles,
    ) -> Option<OwnedInput> {
        None
    }

    fn knobs(&self) -> &'static [Knob] {
        &[]
    }

    fn knob_mut(&mut self, _: &str) -> Option<KnobMut<'_>> {
        None
    }

    fn models(&self) -> Option<&dyn FeatureModels> {
        Some(&self.models)
    }

    fn models_mut(&mut self) -> Option<&mut dyn FeatureModels> {
        Some(&mut self.models)
    }
}
