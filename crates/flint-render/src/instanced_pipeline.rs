//! The main pass's instanced static draws (#1824): many copies of one mesh
//! under one material in one draw.
//!
//! The pipelines are the PBR pipeline's opaque pair (`pipeline::RenderPipeline`'s
//! `pipeline` and `pipeline_double_sided`) with another vertex stage,
//! `vs_instanced`, and another group 0: the camera's `TransformUniforms`
//! (binding 0, its `model` unread) and every copy's matrices (binding 1, a
//! storage array). A second vertex buffer steps once a copy and gives each
//! its slot in that array ([`SLOT_LAYOUT`]), so a pass draws a batch's
//! copies it can see from one list of slots, culled a copy at a time. The
//! fragment stage is the PBR shader's own, from the same files.

use crate::gpu_counts::CountedDevice;
use crate::pipeline::SceneLayouts;
use crate::primitives::Vertex;
use crate::trusted_shader::TrustedShader;

/// One copy's place in the instance array, a `u32` a copy.
pub(crate) const SLOT_ATTRIBUTES: [wgpu::VertexAttribute; 1] =
    wgpu::vertex_attr_array![4 => Uint32];

/// The slot buffer's layout: one `u32` a copy, stepping per instance.
pub(crate) const SLOT_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: std::mem::size_of::<u32>() as wgpu::BufferAddress,
    step_mode: wgpu::VertexStepMode::Instance,
    attributes: &SLOT_ATTRIBUTES,
};

/// Group 0 of an instanced draw: the view's uniforms at 0, the copies'
/// matrices at 1. `dynamic` is the shadow pass's form (its uniforms a slot
/// of its shared draw buffer, `shadow::ShadowDrawUniforms`).
pub(crate) fn instance_group_layout(
    device: &wgpu::Device,
    label: &str,
    dynamic: Option<u64>,
) -> wgpu::BindGroupLayout {
    let view_visibility = if dynamic.is_some() {
        wgpu::ShaderStages::VERTEX
    } else {
        wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: view_visibility,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: dynamic.is_some(),
                    min_binding_size: dynamic.and_then(wgpu::BufferSize::new),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    })
}

/// The main pass's instanced pipelines at one sample count.
pub(crate) struct InstancedPipelines {
    /// Group 0's layout: what the renderer makes its instanced binds with.
    /// A rebuild at another sample count makes an equal one, which wgpu
    /// takes as the same, so binds made against the old one stay good.
    pub group_layout: wgpu::BindGroupLayout,
    /// Back faces culled, as the PBR pipeline.
    pub pipeline: wgpu::RenderPipeline,
    /// Culling nothing, for glTF `doubleSided` materials (#623).
    pub pipeline_double_sided: wgpu::RenderPipeline,
    /// Copies that dither away with distance (#1892, `lod.fade`):
    /// `vs_instanced_faded` and `fs_faded`, back faces culled and not.
    pub faded: wgpu::RenderPipeline,
    pub faded_double_sided: wgpu::RenderPipeline,
}

impl InstancedPipelines {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        sample_count: u32,
        layouts: &SceneLayouts,
    ) -> Self {
        let source = crate::wgsl_sources::instanced_scene();
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("PBR Shader (instanced)"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let group_layout =
            instance_group_layout(device, "Instanced Transform Bind Group Layout", None);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("PBR Pipeline Layout (instanced)"),
            bind_group_layouts: &[
                Some(&group_layout),
                Some(&layouts.material_bind_group_layout),
                Some(&layouts.light_bind_group_layout),
            ],
            immediate_size: 0,
        });
        // The PBR pipeline's opaque states, all but the vertex stage
        let make = |label: &str, cull_mode: Option<wgpu::Face>, (vs, fs): (&str, &str)| {
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    buffers: &[Some(Vertex::desc()), Some(SLOT_LAYOUT)],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let plain = ("vs_instanced", "fs_main");
        let faded = ("vs_instanced_faded", "fs_faded");
        Self {
            pipeline: make(
                "PBR Render Pipeline (instanced)",
                Some(wgpu::Face::Back),
                plain,
            ),
            pipeline_double_sided: make(
                "PBR Render Pipeline (instanced, double-sided)",
                None,
                plain,
            ),
            faded: make(
                "PBR Render Pipeline (instanced, faded)",
                Some(wgpu::Face::Back),
                faded,
            ),
            faded_double_sided: make(
                "PBR Render Pipeline (instanced, faded, double-sided)",
                None,
                faded,
            ),
            group_layout,
        }
    }
}
