//! The renderer's cave feature (ADR 0141): each `cave` entity's wall,
//! drawn chunk by chunk through the rock shader (`cave.wgsl`) over the
//! core's lights and shadows.
//!
//! A cave is bound once a scene: `bind_scene` finds every entity with a
//! `cave`, asks [`crate::bake`] for its recipe's bake and uploads each
//! chunk's vertices. After that a frame makes nothing: `prepare` pushes an
//! item a chunk (the core culls them against the camera and each shadow
//! view), and `camera` writes one transform. Chunks cast as plain meshes,
//! both faces, so the shell of a cave shades its inside from a sun
//! outside it.

use bytemuck::{Pod, Zeroable};
use flint_core::project::AssetKind;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_render::feature::*;
use flint_render::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use flint_render::TrustedShader;
use std::sync::Arc;

/// The feature's module: the meshes' lighting and vertex side from the
/// core's prelude, then `cave.wgsl`.
pub fn source() -> String {
    use flint_render::wgsl::*;
    compose(&[
        LIGHTS,
        LIGHT_BINDINGS,
        BRDF,
        SHADOWS,
        DIRECT_LIGHT,
        TONEMAP,
        MESH_VERTEX,
        include_str!("cave.wgsl"),
    ])
}

static KINDS: [KindAnswers; 1] = [KindAnswers {
    name: "cave",
    band: Band::Opaque(40),
    sort: Sort::Kept,
    cull: Cull::Bounds,
    blend: Blends::Opaque,
    shadow: Redraw::AsMesh,
    geometry: Redraw::AsMesh,
    albedo: false,
    coverage: Coverage::None,
    styled: true,
    selectable: true,
    wooze: false,
    wireframe: Lines::None,
}];

/// The rock's look as the shader reads it (group 1, binding 0): 80 bytes,
/// as `cave.wgsl`'s `CaveUniforms`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct CaveUniforms {
    rock: [f32; 4],
    bed: [f32; 4],
    formation: [f32; 4],
    silt: [f32; 4],
    frame: [f32; 4],
}

/// One cave, bound: its entity, its look's buffer and bind group, and its
/// chunks.
struct Drawn {
    entity: EntityId,
    uniforms: CaveUniforms,
    buffer: CountedBuffer,
    bind: wgpu::BindGroup,
    chunks: Vec<(MeshRef, Aabb, u32)>,
}

/// The cave feature.
#[derive(Default)]
pub struct CaveFeature {
    pipeline: Option<wgpu::RenderPipeline>,
    /// Group 1's layout: the look
    layout: Option<wgpu::BindGroupLayout>,
    /// The one transform every chunk draws through: the camera's, and no
    /// model matrix (a cave stands where its recipe puts it)
    transform: Option<(CountedBuffer, Arc<wgpu::BindGroup>)>,
    caves: Vec<Drawn>,
}

impl CaveFeature {
    /// The feature's maker: what the package registers.
    pub fn make(_: &FeatureCx) -> Box<dyn RenderFeature> {
        Box::<CaveFeature>::default()
    }

    /// How many chunks the bound caves have between them.
    pub fn chunks(&self) -> usize {
        self.caves.iter().map(|c| c.chunks.len()).sum()
    }

    fn look_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Cave look"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        })
    }

    /// One cave uploaded: `None`, said, for a recipe that isn't found or
    /// doesn't read.
    fn bind_cave(
        &mut self,
        cx: &BindCx<'_>,
        world: &FlintWorld,
        entity: EntityId,
    ) -> Option<Drawn> {
        let name = world.get_name(entity).unwrap_or("?").to_string();
        let view = world.view(entity, crate::CAVE);
        let recipe = view.str("recipe", "");
        if recipe.is_empty() {
            tracing::warn!("Cave '{name}' names no recipe, so it draws nothing");
            return None;
        }
        let path = match cx.assets.resolve(AssetKind::Files, recipe) {
            Ok(path) => path,
            Err(e) => {
                tracing::warn!("Cave '{name}': {e}");
                return None;
            }
        };
        let baked = match crate::bake::of_file(&path) {
            Ok(baked) => baked,
            Err(e) => {
                tracing::warn!("Cave '{name}': {e}");
                return None;
            }
        };
        let layout = self
            .layout
            .get_or_insert_with(|| Self::look_layout(cx.device));
        let transform = self.transform.get_or_insert_with(|| {
            let buffer = cx.device.create_buffer_counted(&wgpu::BufferDescriptor {
                label: Some("Cave transform"),
                size: std::mem::size_of::<TransformUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind = cx
                .device
                .create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    label: Some("Cave transform"),
                    layout: cx.layouts.transform,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                });
            (buffer, Arc::new(bind))
        });

        let look = &baked.look;
        let with = |rgb: [f32; 3], a: f32| [rgb[0], rgb[1], rgb[2], a];
        let uniforms = CaveUniforms {
            rock: with(look.rock, look.roughness),
            bed: with(look.bed, look.grain),
            formation: with(look.formation, 0.0),
            silt: with(look.silt, 0.0),
            frame: [0.0; 4],
        };
        let buffer = cx
            .device
            .create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                label: Some("Cave look"),
                contents: bytemuck::bytes_of(&uniforms),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let bind = cx
            .device
            .create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("Cave look"),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });

        let mut chunks = Vec::with_capacity(baked.chunks.len());
        for chunk in &baked.chunks {
            let vertices: Vec<Vertex> = chunk
                .positions
                .iter()
                .zip(&chunk.normals)
                .zip(&chunk.shade)
                .map(|((&position, &normal), shade)| Vertex {
                    position,
                    normal,
                    color: [shade[0], shade[1], 0.0, 1.0],
                    uv: [0.0; 2],
                })
                .collect();
            let vertex = cx
                .device
                .create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                    label: Some("Cave vertices"),
                    contents: bytemuck::cast_slice(&vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                });
            let index = cx
                .device
                .create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                    label: Some("Cave indices"),
                    contents: bytemuck::cast_slice(&chunk.indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
            chunks.push((
                MeshRef {
                    vertex: Arc::new(vertex),
                    vertex_offset: 0,
                    index: Arc::new(index),
                    index_count: chunk.indices.len() as u32,
                    model: TransformUniforms::new().model,
                    transform: transform.1.clone(),
                    material: None,
                    // The shadow views draw both faces: the shell shades
                    // its inside from a light outside it
                    double_sided: true,
                    bones: None,
                    shadow_bones: None,
                    kept: None,
                },
                (chunk.min, chunk.max),
                (chunk.indices.len() / 3) as u32,
            ));
        }
        Some(Drawn {
            entity,
            uniforms,
            buffer,
            bind,
            chunks,
        })
    }
}

impl RenderFeature for CaveFeature {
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
        let device = cx.device;
        let module = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Cave"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });
        let look = self.layout.get_or_insert_with(|| Self::look_layout(device));
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Cave"),
            bind_group_layouts: &[
                Some(cx.layouts.transform),
                Some(look),
                Some(cx.layouts.lights),
            ],
            immediate_size: 0,
        });
        self.pipeline = Some(
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Cave"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_cave"),
                    buffers: &[Some(Vertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_cave"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: cx.format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                // The wall's faces look into the open; from inside the rock
                // there is nothing to see
                primitive: wgpu::PrimitiveState {
                    cull_mode: Some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(cx.scene_depth(true)),
                multisample: cx.multisample(),
                multiview_mask: None,
                cache: None,
            }),
        );
    }

    fn new_view(&self) -> Option<Box<dyn std::any::Any + Send>> {
        None
    }

    fn swap_view(&mut self, _: &mut Box<dyn std::any::Any + Send>) {}

    fn bind_scene(&mut self, cx: &mut BindCx<'_>, world: &FlintWorld) {
        self.caves.clear();
        let entities: Vec<EntityId> = world
            .entities_with_component(crate::CAVE)
            .iter()
            .copied()
            .collect();
        for entity in entities {
            if let Some(drawn) = self.bind_cave(cx, world, entity) {
                self.caves.push(drawn);
            }
        }
    }

    fn prepare(&mut self, cx: &mut PrepareCx<'_>, _: &FlintWorld, _: &FeatureInputs<'_>) {
        for (c, cave) in self.caves.iter().enumerate() {
            for (mesh, bounds, triangles) in &cave.chunks {
                cx.push(
                    KindId(0),
                    FeatureItem {
                        entity: Some(cave.entity),
                        blend: Blend::Opaque,
                        casts_shadow: true,
                        index: c as u32,
                        mesh: Some(mesh.clone()),
                        bounds: Some(*bounds),
                        triangles: *triangles,
                        pipeline: "Cave",
                        instances: 1,
                        soft_edge: false,
                        lod: None,
                    },
                );
            }
        }
    }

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

    fn camera(&mut self, cx: &CameraCx<'_>) {
        if let Some((buffer, _)) = &self.transform {
            let mut t = TransformUniforms::new();
            t.view_proj = cx.view_proj;
            t.camera_pos = cx.camera_pos;
            cx.queue
                .write_buffer_counted(buffer, 0, bytemuck::bytes_of(&t));
        }
        let tonemapping = cx.tonemapping as f32;
        for cave in &mut self.caves {
            if cave.uniforms.frame[0] != tonemapping {
                cave.uniforms.frame[0] = tonemapping;
                cx.queue
                    .write_buffer_counted(&cave.buffer, 0, bytemuck::bytes_of(&cave.uniforms));
            }
        }
    }

    fn encode(&mut self, _: Place, _: &mut EncodeCx<'_>) {}

    fn draw(&self, _: Place, _: &mut PassCx<'_, '_>) {}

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

    fn draw_items(&self, pass: PassKind, cx: &mut PassCx<'_, '_>, items: &[&FeatureDraw]) {
        let (PassKind::Scene, Some(pipeline)) = (pass, &self.pipeline) else {
            return;
        };
        if !cx.set_pipeline(pipeline) {
            return;
        }
        let mut bound = u32::MAX;
        for item in items {
            let (Some(mesh), Some(cave)) = (&item.mesh, self.caves.get(item.index as usize)) else {
                continue;
            };
            if bound != item.index {
                cx.pass.set_bind_group(0, &*mesh.transform, &[]);
                cx.pass.set_bind_group(1, &cave.bind, &[]);
                bound = item.index;
            }
            cx.pass
                .set_vertex_buffer(0, mesh.vertex.slice(mesh.vertex_offset..));
            cx.pass
                .set_index_buffer(mesh.index.slice(..), wgpu::IndexFormat::Uint32);
            cx.pass.draw_indexed(0..mesh.index_count, 0, 0..1);
        }
    }

    fn submitted(&mut self) {}

    fn capture(&self, _: &mut CaptureCx<'_>) -> Option<serde_json::Value> {
        None
    }

    fn restore(
        &mut self,
        _: &mut RestoreCx<'_>,
        _: RestoreSection<'_>,
        _: &InputFiles,
    ) -> Vec<String> {
        Vec::new()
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
        None
    }

    fn models_mut(&mut self) -> Option<&mut dyn FeatureModels> {
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_caves_module_is_valid_wgsl() {
        let module = naga::front::wgsl::parse_str(&super::source()).expect("cave.wgsl parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .expect("cave.wgsl validates");
    }
}
