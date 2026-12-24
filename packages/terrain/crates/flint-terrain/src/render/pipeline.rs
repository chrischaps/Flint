//! Terrain rendering pipeline — splat-map blended PBR terrain. flint-render's
//! until #1740, when the terrain's GPU half joined the terrain package's
//! `render` feature (ADR 0141).

use bytemuck::{Pod, Zeroable};
use flint_render::feature::Vertex;
use flint_render::gpu_counts::CountedDevice;
use flint_render::TrustedShader;

/// The terrain's module (ADR 0141 section 7): the meshes' lighting and
/// vertex side from the core's prelude, then `terrain_shader.wgsl`. The
/// same bytes flint-render's `wgsl!` made of the same pieces (#1740), so
/// the drivers compile what they did.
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
        include_str!("terrain_shader.wgsl"),
    ])
}

/// The tracked stages' module (#1987): [`source`] then `tracks.wgsl`
/// (`fs_tracked`, `fs_layered_tracked`). A module of its own, so the plain
/// terrain's module is the bytes it always was.
pub fn tracked_source() -> String {
    let mut s = source();
    s.push('\n');
    s.push_str(include_str!("tracks.wgsl"));
    s
}

/// The tracked debug views' module (#2273): [`tracked_source`] then
/// `tracks_debug.wgsl` (`fs_debug_tracked`, `fs_debug_layered_tracked`). A
/// third module, so the tracked lit one is the bytes it always was and a
/// game that never opens a debug view never compiles this.
pub fn tracked_debug_source() -> String {
    let mut s = tracked_source();
    s.push('\n');
    s.push_str(include_str!("tracks_debug.wgsl"));
    s
}

/// Terrain-specific uniform data (bind group 1, binding 0)
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct TerrainUniforms {
    pub texture_tile: f32,
    pub metallic: f32,
    pub roughness: f32,
    /// What each frame writes from here on: [`TerrainFrameFlags`], 20 bytes
    /// at [`Self::FRAME_OFFSET`] (its `chunks` is a `vec2`, aligned to 8:
    /// offset 24).
    pub frame: TerrainFrameFlags,
    /// Each layer's surface past its colour (#1823), at byte 32: read by
    /// the layered stages alone (`fs_layered`, `fs_debug_layered`). The
    /// struct is 80 bytes, as the WGSL's (each layer's sparkle, #2425,
    /// its last 16).
    pub layers: TerrainLayerUniforms,
}

/// The four layers' surfaces (#1823), as the layered stages read them.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct TerrainLayerUniforms {
    /// Each layer's roughness: its own, else the terrain's.
    pub roughness: [f32; 4],
    /// Each layer's [`LAYER_NORMAL`] and [`LAYER_TRIPLANAR`] bits.
    pub flags: [u32; 4],
    /// Each layer's glitter (#2425): 0 none.
    pub sparkle: [f32; 4],
}

/// A layer's flag: its normal map is loaded (binding `11 + layer`).
pub const LAYER_NORMAL: u32 = 1;
/// A layer's flag: it is sampled from all three world axes.
pub const LAYER_TRIPLANAR: u32 = 2;

/// The tail of [`TerrainUniforms`] a frame writes (byte offset 12): the
/// tonemapping flag, the debug view and the chunk grid (#1692).
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct TerrainFrameFlags {
    pub enable_tonemapping: u32,
    /// [`flint_render::DebugMode::as_u32`]: which view `fs_debug` draws.
    pub debug_mode: u32,
    pub _pad: u32,
    /// Chunks along x and z, for `fs_wire`'s chunk borders.
    pub chunks: [f32; 2],
}

impl TerrainUniforms {
    /// Where [`TerrainFrameFlags`] starts in the uniform buffer.
    pub const FRAME_OFFSET: u64 = 12;
}

/// The binding of layer `i`'s normal map (#1823): 11 to 14, after the
/// four layers' colour, with one sampler for all four at
/// [`NORMAL_SAMPLER`].
pub const fn normal_binding(i: u32) -> u32 {
    11 + i
}

/// The one sampler the four normal maps share: they are all loaded
/// repeating, with mips.
pub const NORMAL_SAMPLER: u32 = 15;

/// A draw call for one terrain chunk. The buffers and the transform group
/// are `Arc`s, which each frame's item lends the core's passes as its
/// `MeshRef` (the shadows, the style mask, the selection) with no buffer
/// of their own (ADR 0118's rule).
pub struct TerrainDrawCall {
    /// The vertex block its vertices are in, from `vertex_offset` bytes
    /// on (#1948: a terrain's chunks share a few, `ChunkBuffers`).
    pub vertex_buffer: std::sync::Arc<flint_render::gpu_counts::CountedBuffer>,
    pub vertex_offset: wgpu::BufferAddress,
    /// Its levels of detail, finest first (#1822): one, the chunk's own
    /// triangles, unless the terrain has a `lod_distance`.
    pub levels: Vec<ChunkLevel>,
    /// Its slot of the terrain's transform buffer, which `camera` writes.
    pub transform_bind_group: std::sync::Arc<wgpu::BindGroup>,
    pub model: [[f32; 4]; 4],
    pub model_inv_transpose: [[f32; 4]; 4],
    /// World-space AABB minimum corner (chunk local AABB + model translation)
    pub aabb_min: [f32; 3],
    /// World-space AABB maximum corner (chunk local AABB + model translation)
    pub aabb_max: [f32; 3],
}

/// One level of a chunk (#1822): its triangles, as an index buffer into
/// the chunk's vertices.
pub struct ChunkLevel {
    pub index_buffer: std::sync::Arc<flint_render::gpu_counts::CountedBuffer>,
    pub index_count: u32,
    /// Which of the terrain's chunk shapes (its triangle lists, kept once
    /// each) this level is: where the wireframe views find its edges.
    pub shape: usize,
}

/// The terrain render pipeline
pub struct TerrainPipeline {
    pub pipeline: wgpu::RenderPipeline,
    pub material_bind_group_layout: wgpu::BindGroupLayout,
    /// What [`Self::debug_pipelines`] builds from, later: the module, the
    /// layout, and the targets the lit pipeline was built for.
    shader: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
    sample_count: u32,
    /// The core's groups 0 and 2, for the tracked layout (#1987).
    transform_layout: wgpu::BindGroupLayout,
    light_layout: wgpu::BindGroupLayout,
}

/// The lit pipelines of a terrain with tracks over it (#1987): its own
/// module ([`tracked_source`]) and a layout with group 3, the tracks.
pub struct TrackedPipelines {
    /// `fs_tracked`: the lit chunk with its grooves.
    pub plain: wgpu::RenderPipeline,
    /// `fs_layered_tracked`: a layered terrain's.
    pub layered: wgpu::RenderPipeline,
}

/// The debug views' pipelines of a terrain with tracks over it (#2273):
/// [`TerrainDebugPipelines`]' twins that draw the grooves, over
/// [`tracked_debug_source`] and the tracked layout. The wire and depth
/// pipelines have no twin: a groove is no geometry, so its edges and depth
/// are the surface's.
pub struct TrackedDebugPipelines {
    /// `fs_debug_tracked`: normals, unlit and metal/rough with the grooves.
    pub shaded: wgpu::RenderPipeline,
    /// `fs_debug_layered_tracked`: a layered terrain's.
    pub shaded_layered: wgpu::RenderPipeline,
    /// `fs_tracked` pushed back by [`LINE_ROOM`], for the wireframe overlay.
    pub lit_under_lines: wgpu::RenderPipeline,
    /// `fs_layered_tracked` pushed back by [`LINE_ROOM`].
    pub layered_under_lines: wgpu::RenderPipeline,
}

/// The debug views' pipelines for a terrain's chunks (#1692), over the lit
/// pipeline's module and layout, so a chunk binds the same groups. Built the
/// first frame a debug view draws a terrain (the feature's `prepare`), so a
/// game pays nothing for them. The lit `fs_main` is none of them: a frame with no debug view is
/// drawn by the code it always was.
pub struct TerrainDebugPipelines {
    /// `fs_debug` over a chunk's triangles: normals, depth, UV checker,
    /// unlit and metal/rough, by the uniforms' `debug_mode`.
    pub shaded: wgpu::RenderPipeline,
    /// `fs_wire` over a chunk's edges (a line list): depth-tested
    /// `LessEqual` against what is drawn and writing none, as the meshes'
    /// overlay lines are, and unbiased (#944).
    pub wire: wgpu::RenderPipeline,
    /// A chunk's depth and no colour, pushed back by [`LINE_ROOM`]: the
    /// wireframe view draws it before the lines, so a hill hides the lines
    /// behind it and its own lie on it unbroken.
    pub depth: wgpu::RenderPipeline,
    /// The lit chunk (`fs_main`) pushed back by [`LINE_ROOM`]: what the
    /// wireframe overlay draws the terrain with, so its lines aren't cut to
    /// dashes where they and the surface round to the same depth.
    pub lit_under_lines: wgpu::RenderPipeline,
    /// `shaded` for a layered terrain (#1823): `fs_debug_layered`, whose
    /// normals are the normal maps' and whose roughness is the layers'.
    pub shaded_layered: wgpu::RenderPipeline,
    /// `lit_under_lines` for a layered terrain: `fs_layered`, pushed back.
    pub layered_under_lines: wgpu::RenderPipeline,
}

/// How far a chunk drawn under its own lines is pushed back: a few depth
/// steps, and more where the surface slopes away from the eye.
const LINE_ROOM: wgpu::DepthBiasState = wgpu::DepthBiasState {
    constant: 16,
    slope_scale: 1.0,
    clamp: 0.0,
};

/// How one terrain pipeline differs from the lit one.
struct Variant {
    label: &'static str,
    /// The vertex stage: `vs_main`, or the tracked twins' `vs_tracked`.
    vertex: &'static str,
    entry: &'static str,
    topology: wgpu::PrimitiveTopology,
    depth_write: bool,
    compare: wgpu::CompareFunction,
    write_mask: wgpu::ColorWrites,
    bias: wgpu::DepthBiasState,
}

impl Variant {
    /// The lit chunk: back faces culled, depth written, no bias.
    const LIT: Self = Self {
        label: "Terrain Render Pipeline",
        vertex: "vs_main",
        entry: "fs_main",
        topology: wgpu::PrimitiveTopology::TriangleList,
        depth_write: true,
        compare: wgpu::CompareFunction::Less,
        write_mask: wgpu::ColorWrites::ALL,
        bias: wgpu::DepthBiasState {
            constant: 0,
            slope_scale: 0.0,
            clamp: 0.0,
        },
    };

    /// The lit chunk of a terrain whose layers ask for more than a colour
    /// (#1823): `fs_layered`, the lit one's state.
    const LAYERED: Self = Self {
        label: "Terrain Layered Pipeline",
        entry: "fs_layered",
        ..Self::LIT
    };

    /// The lit chunk with tracks over it (#1987).
    const TRACKED: Self = Self {
        label: "Terrain Tracked Pipeline",
        vertex: "vs_tracked",
        entry: "fs_tracked",
        ..Self::LIT
    };

    /// A layered terrain's lit chunk with tracks over it (#1987).
    const LAYERED_TRACKED: Self = Self {
        label: "Terrain Layered Tracked Pipeline",
        vertex: "vs_tracked",
        entry: "fs_layered_tracked",
        ..Self::LIT
    };
}

impl TerrainPipeline {
    /// Create a new terrain pipeline.
    ///
    /// `transform_layout` and `light_layout` are shared with the main PBR pipeline.
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        transform_layout: &wgpu::BindGroupLayout,
        light_layout: &wgpu::BindGroupLayout,
        sample_count: u32,
    ) -> Self {
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Terrain Shader"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });

        // Bind group 1: terrain material (uniforms + splat + 4 layers)
        let material_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Terrain Material Bind Group Layout"),
                entries: &[
                    // binding 0: TerrainUniforms
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    // binding 1: splat map texture
                    texture_entry(1),
                    // binding 2: splat map sampler
                    sampler_entry(2),
                    // binding 3: layer 0 texture
                    texture_entry(3),
                    // binding 4: layer 0 sampler
                    sampler_entry(4),
                    // binding 5: layer 1 texture
                    texture_entry(5),
                    // binding 6: layer 1 sampler
                    sampler_entry(6),
                    // binding 7: layer 2 texture
                    texture_entry(7),
                    // binding 8: layer 2 sampler
                    sampler_entry(8),
                    // binding 9: layer 3 texture
                    texture_entry(9),
                    // binding 10: layer 3 sampler
                    sampler_entry(10),
                    // bindings 11-14: the layers' normal maps (#1823)
                    texture_entry(normal_binding(0)),
                    texture_entry(normal_binding(1)),
                    texture_entry(normal_binding(2)),
                    texture_entry(normal_binding(3)),
                    // binding 15: the sampler they share
                    sampler_entry(NORMAL_SAMPLER),
                ],
            });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Terrain Pipeline Layout"),
            bind_group_layouts: &[
                Some(transform_layout),
                Some(&material_bind_group_layout),
                Some(light_layout),
            ],
            immediate_size: 0,
        });

        let pipeline = build(
            device,
            &shader,
            &layout,
            format,
            sample_count,
            &Variant::LIT,
        );
        Self {
            pipeline,
            material_bind_group_layout,
            shader,
            layout,
            format,
            sample_count,
            transform_layout: transform_layout.clone(),
            light_layout: light_layout.clone(),
        }
    }

    /// The tracked pipelines for this pipeline's targets (#1987), over the
    /// tracks' group 3 layout: built the first frame a track lies under a
    /// drawn terrain, so a scene with none never compiles them.
    pub fn tracked_pipelines(
        &self,
        device: &wgpu::Device,
        tracks_layout: &wgpu::BindGroupLayout,
    ) -> TrackedPipelines {
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Terrain Tracked Shader"),
            source: wgpu::ShaderSource::Wgsl(tracked_source().into()),
        });
        let layout = self.tracked_layout(device, tracks_layout);
        let make = |variant: &Variant| {
            build(
                device,
                &shader,
                &layout,
                self.format,
                self.sample_count,
                variant,
            )
        };
        TrackedPipelines {
            plain: make(&Variant::TRACKED),
            layered: make(&Variant::LAYERED_TRACKED),
        }
    }

    /// The tracked debug views' pipelines (#2273) for this pipeline's
    /// targets: built the first frame a debug view meets a terrain with
    /// tracks over it.
    pub fn tracked_debug_pipelines(
        &self,
        device: &wgpu::Device,
        tracks_layout: &wgpu::BindGroupLayout,
    ) -> TrackedDebugPipelines {
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Terrain Tracked Debug Shader"),
            source: wgpu::ShaderSource::Wgsl(tracked_debug_source().into()),
        });
        let layout = self.tracked_layout(device, tracks_layout);
        let make = |variant: Variant| {
            build(
                device,
                &shader,
                &layout,
                self.format,
                self.sample_count,
                &variant,
            )
        };
        TrackedDebugPipelines {
            shaded: make(Variant {
                label: "Terrain Tracked Debug Pipeline",
                entry: "fs_debug_tracked",
                ..Variant::TRACKED
            }),
            shaded_layered: make(Variant {
                label: "Terrain Layered Tracked Debug Pipeline",
                entry: "fs_debug_layered_tracked",
                ..Variant::TRACKED
            }),
            lit_under_lines: make(Variant {
                label: "Terrain Tracked Under Lines Pipeline",
                bias: LINE_ROOM,
                ..Variant::TRACKED
            }),
            layered_under_lines: make(Variant {
                label: "Terrain Layered Tracked Under Lines Pipeline",
                bias: LINE_ROOM,
                ..Variant::LAYERED_TRACKED
            }),
        }
    }

    /// The tracked stages' layout: the lit one's three groups, then the
    /// tracks' group 3.
    fn tracked_layout(
        &self,
        device: &wgpu::Device,
        tracks_layout: &wgpu::BindGroupLayout,
    ) -> wgpu::PipelineLayout {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Terrain Tracked Pipeline Layout"),
            bind_group_layouts: &[
                Some(&self.transform_layout),
                Some(&self.material_bind_group_layout),
                Some(&self.light_layout),
                Some(tracks_layout),
            ],
            immediate_size: 0,
        })
    }

    /// The colour format it draws into.
    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// The sample count it was built for.
    pub fn sample_count(&self) -> u32 {
        self.sample_count
    }

    /// The lit pipeline for a layered terrain (#1823), for this pipeline's
    /// targets: built the first frame a layered terrain draws, so a plain
    /// one never compiles it.
    pub fn layered_pipeline(&self, device: &wgpu::Device) -> wgpu::RenderPipeline {
        build(
            device,
            &self.shader,
            &self.layout,
            self.format,
            self.sample_count,
            &Variant::LAYERED,
        )
    }

    /// The debug views' pipelines, for this pipeline's targets.
    pub fn debug_pipelines(&self, device: &wgpu::Device) -> TerrainDebugPipelines {
        let make = |variant: Variant| {
            build(
                device,
                &self.shader,
                &self.layout,
                self.format,
                self.sample_count,
                &variant,
            )
        };
        TerrainDebugPipelines {
            shaded: make(Variant {
                label: "Terrain Debug Pipeline",
                entry: "fs_debug",
                ..Variant::LIT
            }),
            wire: make(Variant {
                label: "Terrain Wire Pipeline",
                entry: "fs_wire",
                topology: wgpu::PrimitiveTopology::LineList,
                depth_write: false,
                compare: wgpu::CompareFunction::LessEqual,
                ..Variant::LIT
            }),
            depth: make(Variant {
                label: "Terrain Depth Pipeline",
                entry: "fs_wire",
                write_mask: wgpu::ColorWrites::empty(),
                bias: LINE_ROOM,
                ..Variant::LIT
            }),
            lit_under_lines: make(Variant {
                label: "Terrain Under Lines Pipeline",
                bias: LINE_ROOM,
                ..Variant::LIT
            }),
            shaded_layered: make(Variant {
                label: "Terrain Layered Debug Pipeline",
                entry: "fs_debug_layered",
                ..Variant::LIT
            }),
            layered_under_lines: make(Variant {
                label: "Terrain Layered Under Lines Pipeline",
                bias: LINE_ROOM,
                ..Variant::LAYERED
            }),
        }
    }
}

/// One terrain pipeline: the lit one's state but for what `variant` says.
/// Triangles cull their back faces; lines cull nothing.
fn build(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
    sample_count: u32,
    variant: &Variant,
) -> wgpu::RenderPipeline {
    let lines = variant.topology == wgpu::PrimitiveTopology::LineList;
    device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
        label: Some(variant.label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(variant.vertex),
            buffers: &[Some(Vertex::desc())],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(variant.entry),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: variant.write_mask,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: variant.topology,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: (!lines).then_some(wgpu::Face::Back),
            polygon_mode: wgpu::PolygonMode::Fill,
            unclipped_depth: false,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(variant.depth_write),
            depth_compare: Some(variant.compare),
            stencil: wgpu::StencilState::default(),
            bias: variant.bias,
        }),
        multisample: wgpu::MultisampleState {
            count: sample_count,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    })
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}
