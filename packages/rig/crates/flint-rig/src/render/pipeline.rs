//! The skinned meshes' pipelines (#1744, moved from flint-render's
//! `skinned_pipeline.rs`): the scene pass's opaque, blended, soft-edge and
//! echo pipelines over the core's skinned vertex stage, the wireframe's
//! posed lines, shallow wooze's woozy set, and the echoes' own coverage
//! in both veils.
//!
//! The scene module is the core's lighting and surface, the style frame's
//! veil and albedo stages over the surface's answers ([`wgsl::COVERAGE`],
//! [`wgsl::ALBEDO`], #1914), the core's `vs_skinned`
//! ([`wgsl::SKINNED_VERTEX`]) and this package's fragment stages, composed
//! in the order flint-render's `wgsl_sources::SKINNED` is, so the pipelines
//! are the ones the core builds and every pixel is what it was.

use flint_render::feature::mesh::{ADDITIVE_BLEND, LIGHTEN_BLEND, MULTIPLY_BLEND};
use flint_render::feature::{targets, FeatureLayouts, SkinnedVertex};
use flint_render::gpu_counts::CountedDevice;
use flint_render::wgsl;
use flint_render::TrustedShader;

/// The fragment stages of a skinned mesh: `fs_skinned`, `fs_skinned_lighten`.
const OWN: &str = include_str!("skinned_shader.wgsl");
/// The wireframe's posed lines (#602).
const WIRE: &str = include_str!("skinned_wire_shader.wgsl");

/// The scene module: the core's surface, its skinned vertex stage, then the
/// fragment stages (the order flint-render's `wgsl_sources::SKINNED` was).
pub fn source() -> String {
    wgsl::compose(&[
        wgsl::LIGHTS,
        wgsl::LIGHT_BINDINGS,
        wgsl::BRDF,
        wgsl::SHADOWS,
        wgsl::DIRECT_LIGHT,
        wgsl::TONEMAP,
        wgsl::MESH_VERTEX,
        wgsl::SKINNING,
        wgsl::FOG_VEIL,
        wgsl::PBR_SURFACE,
        wgsl::COVERAGE,
        wgsl::ALBEDO,
        wgsl::SKINNED_VERTEX,
        OWN,
    ])
}

/// The wireframe's module: the vertex side and its lines.
pub fn wire_source() -> String {
    wgsl::compose(&[wgsl::MESH_VERTEX, wgsl::SKINNING, WIRE])
}

/// The skinned mesh render pipelines at one sample count.
pub struct SkinnedPipeline {
    pub pipeline: wgpu::RenderPipeline,
    /// `pipeline` culling nothing, for glTF `doubleSided` materials (#623).
    pub pipeline_double_sided: wgpu::RenderPipeline,
    /// Skinned wireframe lines (LineList, LessEqual, no depth bias: lines
    /// take none, #944).
    pub wire_line_pipeline: wgpu::RenderPipeline,
    pub transparent_alpha_pipeline: wgpu::RenderPipeline,
    /// Back-face pass of the alpha pipeline (drawn first).
    pub transparent_alpha_back_pipeline: wgpu::RenderPipeline,
    pub transparent_additive_pipeline: wgpu::RenderPipeline,
    pub transparent_multiply_pipeline: wgpu::RenderPipeline,
    /// Living props' echoes that may only add light (`[living] echo_blend =
    /// "lighten"`): front faces, no depth write, a max blend.
    pub echo_lighten_pipeline: wgpu::RenderPipeline,
    /// A body translucent only for its soft edge (#582): front faces, alpha
    /// blended, depth written.
    pub soft_edge_pipeline: wgpu::RenderPipeline,
    /// What shallow wooze's skinned pipelines build on (#215).
    pub(crate) shader: wgpu::ShaderModule,
    pub(crate) pipeline_layout: wgpu::PipelineLayout,
}

impl SkinnedPipeline {
    /// Every skinned pipeline for targets of `format` at `sample_count`,
    /// over the core's groups 0-2 and its bone layout at 3.
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        layouts: &FeatureLayouts<'_>,
        sample_count: u32,
    ) -> Self {
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Skinned PBR Shader"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Skinned PBR Pipeline Layout"),
            bind_group_layouts: &[
                Some(layouts.transform),
                Some(layouts.material),
                Some(layouts.lights),
                Some(layouts.bones),
            ],
            immediate_size: 0,
        });

        let make_opaque = |label: &str, cull_mode: Option<wgpu::Face>| {
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_skinned"),
                    buffers: &[Some(SkinnedVertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_skinned"),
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
        let pipeline = make_opaque("Skinned PBR Render Pipeline", Some(wgpu::Face::Back));
        let pipeline_double_sided = make_opaque("Skinned PBR Render Pipeline (double-sided)", None);

        // The skinned wireframe's vertex and fragment stages (#602: what is
        // left of the old outline shader)
        let wire_shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Skinned Wire Shader"),
            source: wgpu::ShaderSource::Wgsl(wire_source().into()),
        });

        // Alpha-blended meshes draw in two passes, back faces first (cull front) then
        // front faces (cull back). Depth write stays off, but with no sort inside one
        // mesh a single double-sided pass blends its own back faces over its front
        // faces in index order, which shows as triangular patches on a translucent
        // sphere. Two passes make every convex translucent object order-independent.
        let make_transparent = |label: &str,
                                cull_mode: Option<wgpu::Face>,
                                fragment: &str,
                                blend: wgpu::BlendState,
                                depth_write: bool| {
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_skinned"),
                    buffers: &[Some(SkinnedVertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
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
                    depth_write_enabled: Some(depth_write),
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
        let alpha = wgpu::BlendState::ALPHA_BLENDING;
        let transparent_alpha_back_pipeline = make_transparent(
            "Skinned Transparent Alpha Pipeline (back faces)",
            Some(wgpu::Face::Front),
            "fs_skinned",
            alpha,
            false,
        );
        let transparent_alpha_pipeline = make_transparent(
            "Skinned Transparent Alpha Pipeline (front faces)",
            Some(wgpu::Face::Back),
            "fs_skinned",
            alpha,
            false,
        );
        let echo_lighten_pipeline = make_transparent(
            "Skinned Echo Lighten Pipeline",
            Some(wgpu::Face::Back),
            "fs_skinned_lighten",
            LIGHTEN_BLEND,
            false,
        );
        // A body translucent only for its soft edge (#582): front faces, blended,
        // and writing depth, since the body is really there. Without the depth,
        // SSAO, fog and depth of field read the cards behind it through it.
        let soft_edge_pipeline = make_transparent(
            "Skinned Soft Edge Pipeline",
            Some(wgpu::Face::Back),
            "fs_skinned",
            alpha,
            true,
        );
        // Additive and multiply: both faces, no depth write
        let transparent_additive_pipeline = make_transparent(
            "Skinned Transparent Additive Pipeline",
            None,
            "fs_skinned",
            ADDITIVE_BLEND,
            false,
        );
        let transparent_multiply_pipeline = make_transparent(
            "Skinned Transparent Multiply Pipeline",
            None,
            "fs_skinned",
            MULTIPLY_BLEND,
            false,
        );

        // Wireframe line pipeline for skinned meshes — same skinning vertex
        // path as the scene's, drawn as edge lines (LessEqual, unbiased:
        // WebGPU and wgpu 29+ reject a bias on lines, #944) so they follow
        // the animated pose and sit on the solid surface.
        let wire_line_pipeline =
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some("Skinned Wireframe Line Pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &wire_shader,
                    entry_point: Some("vs_skinned_wire"),
                    buffers: &[Some(SkinnedVertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &wire_shader,
                    entry_point: Some("fs_wire"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::LineList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            });

        Self {
            pipeline,
            pipeline_double_sided,
            wire_line_pipeline,
            transparent_alpha_pipeline,
            transparent_alpha_back_pipeline,
            transparent_additive_pipeline,
            transparent_multiply_pipeline,
            echo_lighten_pipeline,
            soft_edge_pipeline,
            shader,
            pipeline_layout,
        }
    }
}

/// The echoes' own coverage (ADR 0141 `Coverage::Own`, #1744): front faces
/// only, as the scene draws them, through the scene module's `vs_skinned`
/// over the surface's veil stages, in the states the core's veils used for
/// them before the move. Single-sample; made the first frame an echo draws.
pub struct EchoVeils {
    /// The fog veil (#513): one that covers by its alpha, one that only
    /// adds light (`echo_blend = "lighten"`).
    pub fog_covers: wgpu::RenderPipeline,
    pub fog_light: wgpu::RenderPipeline,
    /// The style veil (#290).
    pub style: wgpu::RenderPipeline,
}

impl EchoVeils {
    pub fn new(device: &wgpu::Device, layouts: &FeatureLayouts<'_>) -> Self {
        let module = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Echo Veil Skinned Shader"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });
        let make = |label: &str, fs: &str, target: wgpu::ColorTargetState| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[
                    Some(layouts.transform),
                    Some(layouts.material),
                    Some(layouts.lights),
                    Some(layouts.bones),
                ],
                immediate_size: 0,
            });
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_skinned"),
                    buffers: &[Some(SkinnedVertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    targets: &[Some(target)],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: Some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(targets::depth(false)),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            fog_covers: make("Fog Veil Echo (covers)", "fs_fog_veil", targets::fog_veil()),
            fog_light: make(
                "Fog Veil Echo (light)",
                "fs_fog_veil_light",
                targets::fog_veil(),
            ),
            style: make("Style Veil Echo Pipeline", "fs_veil", targets::style_veil()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validated(source: &str, name: &str) {
        let module = naga::front::wgsl::parse_str(source).expect(name);
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::default(),
        )
        .validate(&module)
        .expect(name);
    }

    #[test]
    fn the_shaders_validate() {
        validated(&source(), "the skinned scene module");
        validated(&wire_source(), "the skinned wireframe module");
    }
}
