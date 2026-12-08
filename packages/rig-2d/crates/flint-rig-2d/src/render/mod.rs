//! The skinned 2D sprites: [`DeformDraw`], a draw on the sprite package's
//! 2D-draw point ([`Layered2d`]), so a mesh sits among the sprites by its
//! `layer`.
//!
//! Each `sprite_mesh` gets its GPU state the first frame it's drawn and
//! keeps it: a vertex and index buffer of its grid (made again only when
//! its shape changes), a palette of bone matrices and its tint in one
//! uniform each, written every frame with `write_buffer`, and its bind
//! groups (the texture's made again only when the texture changes). No
//! buffer or bind group is made per frame (#139). The bones are read from
//! the world's matrices in `prepare`, after every clip, IK solve and script
//! of the frame, so the skin is the pose the scene shows.

use crate::mesh::{find_bone, skin_matrix, MeshSpec, Vertex2d, MAX_BONES};
use crate::SPRITE_MESH;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_render::feature::{CameraCx, PrepareCx};
use flint_render::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use flint_render::{wgsl, TrustedShader};
use flint_sprite::render::{LayerDraw, Layered2d, Layered2dBuild, Layered2dPass};
use std::collections::HashMap;

/// Its WGSL: the core's `skin_transform`, then the deform stages.
pub fn source() -> String {
    wgsl::compose(&[wgsl::SKINNING, include_str!("deform.wgsl")])
}

/// A mesh's uniform beside its bones: its tint and its layer's depth.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct MeshUniform {
    tint: [f32; 4],
    depth: [f32; 4],
}

/// One mesh's GPU state.
struct MeshGpu {
    /// The spec its grid was built from (texture and tint aside).
    shape: MeshSpec,
    vertices: CountedBuffer,
    indices: CountedBuffer,
    index_count: u32,
    bones: CountedBuffer,
    uniform: CountedBuffer,
    bone_group: wgpu::BindGroup,
    /// The texture its group binds (`""`: white), and the group.
    texture: Option<(String, wgpu::BindGroup)>,
    /// Drawn this frame.
    seen: bool,
}

struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    bone_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
}

/// The 2D-draw point's skinned sprites.
#[derive(Default)]
pub struct DeformDraw {
    pipeline: Option<Pipeline>,
    meshes: HashMap<EntityId, MeshGpu>,
    /// This frame's draws: the meshes, in their draw numbers' order.
    order: Vec<EntityId>,
}

impl DeformDraw {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget every mesh (a new scene's ids are new entities).
    pub fn clear(&mut self) {
        self.meshes.clear();
        self.order.clear();
    }

    /// The meshes drawn last frame.
    pub fn drawn(&self) -> usize {
        self.order.len()
    }
}

/// The spec with what a frame may change without a new grid set aside.
fn shape_of(spec: &MeshSpec) -> MeshSpec {
    MeshSpec {
        texture: String::new(),
        tint: [0.0; 4],
        layer: 0,
        ..spec.clone()
    }
}

fn uniform_layout_entry(binding: u32, stages: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: stages,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

impl Layered2d for DeformDraw {
    fn name(&self) -> &'static str {
        "skinned sprites"
    }

    fn pipeline_name(&self) -> &'static str {
        "Sprite mesh deform"
    }

    fn build(&mut self, cx: &Layered2dBuild<'_>) {
        let device = cx.device;
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Sprite mesh deform shader"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });
        let bone_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Sprite mesh bones layout"),
            entries: &[
                uniform_layout_entry(0, wgpu::ShaderStages::VERTEX),
                uniform_layout_entry(1, wgpu::ShaderStages::VERTEX_FRAGMENT),
            ],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Sprite mesh texture layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Sprite mesh deform layout"),
            bind_group_layouts: &[
                Some(cx.view_layout),
                Some(&bone_layout),
                Some(&texture_layout),
            ],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
            label: Some("Sprite mesh deform"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_deform"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex2d>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x2, 1 => Float32x2, 2 => Uint32x4, 3 => Float32x4
                    ],
                })],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_deform"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: cx.format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(cx.depth()),
            multisample: cx.multisample(),
            multiview_mask: None,
            cache: None,
        });
        // A new pipeline's layouts: the groups made for the old are stale
        self.meshes.clear();
        self.pipeline = Some(Pipeline {
            pipeline,
            bone_layout,
            texture_layout,
        });
    }

    fn prepare(&mut self, cx: &mut PrepareCx<'_>, world: &FlintWorld, draws: &mut Vec<LayerDraw>) {
        self.order.clear();
        let Some(pipeline) = &self.pipeline else {
            return;
        };
        for gpu in self.meshes.values_mut() {
            gpu.seen = false;
        }
        let ids: Vec<EntityId> = world
            .entities_with_component(SPRITE_MESH)
            .iter()
            .copied()
            .collect();
        for id in ids {
            if !world.is_visible(id) {
                continue;
            }
            let Some(spec) = MeshSpec::read(&world.view(id, SPRITE_MESH)) else {
                continue;
            };
            let Some(mesh_world) = world.get_world_matrix(id) else {
                continue;
            };
            // Each bone's skin matrix; a bone not found stays where the
            // mesh's setup puts it
            let mut palette = [[[0.0f32; 4]; 4]; MAX_BONES];
            for (i, name) in spec.bones.iter().enumerate() {
                let bind = spec.bind_point(i);
                palette[i] =
                    match find_bone(world, id, name).and_then(|b| world.get_world_matrix(b)) {
                        Some(bone_world) => skin_matrix(&bone_world, bind),
                        None => mesh_world,
                    };
            }
            let shape = shape_of(&spec);
            let stale = self.meshes.get(&id).is_none_or(|g| g.shape != shape);
            if stale {
                let (vertices, indices) = spec.grid();
                let vertex_buffer =
                    cx.device
                        .create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                            label: Some("Sprite mesh vertices"),
                            contents: bytemuck::cast_slice(&vertices),
                            usage: wgpu::BufferUsages::VERTEX,
                        });
                let index_buffer =
                    cx.device
                        .create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                            label: Some("Sprite mesh indices"),
                            contents: bytemuck::cast_slice(&indices),
                            usage: wgpu::BufferUsages::INDEX,
                        });
                // Kept from an older shape when there was one
                let (bones, uniform, bone_group) = match self.meshes.remove(&id) {
                    Some(old) => (old.bones, old.uniform, old.bone_group),
                    None => {
                        let bones = cx.device.create_buffer_counted(&wgpu::BufferDescriptor {
                            label: Some("Sprite mesh bones"),
                            size: std::mem::size_of_val(&palette) as u64,
                            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        });
                        let uniform = cx.device.create_buffer_counted(&wgpu::BufferDescriptor {
                            label: Some("Sprite mesh uniform"),
                            size: std::mem::size_of::<MeshUniform>() as u64,
                            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        });
                        let bone_group =
                            cx.device
                                .create_bind_group_counted(&wgpu::BindGroupDescriptor {
                                    label: Some("Sprite mesh bones"),
                                    layout: &pipeline.bone_layout,
                                    entries: &[
                                        wgpu::BindGroupEntry {
                                            binding: 0,
                                            resource: bones.as_entire_binding(),
                                        },
                                        wgpu::BindGroupEntry {
                                            binding: 1,
                                            resource: uniform.as_entire_binding(),
                                        },
                                    ],
                                });
                        (bones, uniform, bone_group)
                    }
                };
                self.meshes.insert(
                    id,
                    MeshGpu {
                        shape,
                        vertices: vertex_buffer,
                        indices: index_buffer,
                        index_count: indices.len() as u32,
                        bones,
                        uniform,
                        bone_group,
                        texture: None,
                        seen: false,
                    },
                );
            }
            let Some(gpu) = self.meshes.get_mut(&id) else {
                continue;
            };
            // Its texture's group, made when the texture changes (or first
            // loads: a name not loaded yet draws white and asks again)
            let loaded = cx.textures.and_then(|t| {
                (!spec.texture.is_empty())
                    .then(|| t.get(&spec.texture))
                    .flatten()
            });
            let want = if loaded.is_some() {
                spec.texture.as_str()
            } else {
                ""
            };
            if gpu.texture.as_ref().is_none_or(|(name, _)| name != want) {
                let Some(cache) = cx.textures else {
                    continue;
                };
                let tex = loaded.unwrap_or(&cache.default_white);
                let group = cx
                    .device
                    .create_bind_group_counted(&wgpu::BindGroupDescriptor {
                        label: Some("Sprite mesh texture"),
                        layout: &pipeline.texture_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(&tex.view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(&tex.sampler),
                            },
                        ],
                    });
                gpu.texture = Some((want.to_string(), group));
            }
            cx.queue
                .write_buffer_counted(&gpu.bones, 0, bytemuck::cast_slice(&palette));
            let uniform = MeshUniform {
                tint: spec.tint,
                depth: [spec.layer as f32 * 0.01, 0.0, 0.0, 0.0],
            };
            cx.queue
                .write_buffer_counted(&gpu.uniform, 0, bytemuck::bytes_of(&uniform));
            gpu.seen = true;
            draws.push(LayerDraw {
                layer: spec.layer,
                index: self.order.len() as u32,
                instances: 1,
                triangles: gpu.index_count / 3,
            });
            self.order.push(id);
        }
        // A mesh no longer drawn lets its buffers go
        self.meshes.retain(|_, g| g.seen);
    }

    fn camera(&mut self, _: &CameraCx<'_>) {}

    fn draw(&self, index: u32, cx: &mut Layered2dPass<'_, '_>) {
        let (Some(pipeline), Some(gpu)) = (
            &self.pipeline,
            self.order
                .get(index as usize)
                .and_then(|id| self.meshes.get(id)),
        ) else {
            return;
        };
        let Some((_, texture)) = &gpu.texture else {
            return;
        };
        // Its twin in a replay's overdraw view (#1817)
        if !cx.set_pipeline(&pipeline.pipeline) {
            return;
        }
        cx.pass.set_bind_group(0, cx.view, &[]);
        cx.pass.set_bind_group(1, &gpu.bone_group, &[]);
        cx.pass.set_bind_group(2, texture, &[]);
        cx.pass.set_vertex_buffer(0, gpu.vertices.slice(..));
        cx.pass
            .set_index_buffer(gpu.indices.slice(..), wgpu::IndexFormat::Uint32);
        cx.pass.draw_indexed(0..gpu.index_count, 0, 0..1);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn its_wgsl_parses_with_the_cores_skinning() {
        let source = super::source();
        naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    }
}
