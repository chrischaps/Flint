//! The water's surface seen from below (#2319): Snell's window and total
//! internal reflection on the plane at a scene's `[environment]
//! water_surface`, for a scene with a `water_underside` and no sea. The
//! shading is `underside.wgsl`'s; the ripples are the core's caustics'
//! (`water_surface_normal` in flint-render's `light_bindings.wgsl`).
//!
//! Bind groups: 0 = the ocean's transform (the camera's), 1 = this
//! block, 2 = lights + shadows (the water's rows among them). Built the
//! first frame a scene has both a `water_underside` and a surface, so any
//! other scene builds nothing.

use bytemuck::{Pod, Zeroable};
use flint_render::gpu_counts::CountedDevice;
use flint_render::TrustedShader;

/// The underside's module: the core's lights (the water's rows, the
/// ripples), the tonemap and the vertex side, then its own shading.
pub fn source() -> String {
    use flint_render::wgsl;
    wgsl::compose(&[
        wgsl::LIGHTS,
        wgsl::LIGHT_BINDINGS,
        wgsl::TONEMAP,
        wgsl::MESH_VERTEX,
        include_str!("underside.wgsl"),
    ])
}

/// Uniform block: `UndersideUniforms` in underside.wgsl.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct UndersideUniformsGpu {
    /// The procedural sky's gradient, which the mirror shows below.
    pub sky_zenith: [f32; 4],
    pub sky_horizon: [f32; 4],
    pub sky_haze: [f32; 4],
    /// [tonemaps itself, the sky draws, the plane's half-width (m), 0].
    pub params: [f32; 4],
    /// The component's [`Look`]: [window, ripples, 0, 0].
    pub look: [f32; 4],
}

/// What a scene's `water_underside` says (its schema's fields).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// The sky's light through the window, 1 as the sun and sky give it.
    pub window: f32,
    /// How steeply the caustics' ripples tilt the surface: 1 a light
    /// breeze, 0 calm.
    pub ripples: f32,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            window: 1.0,
            ripples: 1.0,
        }
    }
}

impl Look {
    /// Read from the component, held to the schema's ranges.
    pub fn from_component(view: &flint_ecs::ComponentView<'_>) -> Self {
        let d = Self::default();
        Self {
            window: view.f32("window", d.window).max(0.0),
            ripples: view.f32("ripples", d.ripples).clamp(0.0, 4.0),
        }
    }
}

/// The underside's pipeline and its group-1 layout.
pub struct UndersidePipeline {
    pub pipeline: wgpu::RenderPipeline,
    pub bind_group_layout: wgpu::BindGroupLayout,
}

impl UndersidePipeline {
    pub fn new(
        device: &wgpu::Device,
        scene_format: wgpu::TextureFormat,
        transform_layout: &wgpu::BindGroupLayout,
        light_layout: &wgpu::BindGroupLayout,
        sample_count: u32,
    ) -> Self {
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Water Underside Shader"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
            label: Some("Water Underside Bind Group Layout"),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            bind_group_layouts: &[
                Some(transform_layout),   // group 0
                Some(&bind_group_layout), // group 1
                Some(light_layout),       // group 2
            ],
            immediate_size: 0,
            label: Some("Water Underside Pipeline Layout"),
        });
        let pipeline = device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
            label: Some("Water Underside Pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_underside"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_underside"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: scene_format,
                    // Opaque and depth-written, as the sea is, so the
                    // composite fogs it at its own distance
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                // Seen from below
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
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
            bind_group_layout,
        }
    }
}

/// The plane's half-width for a camera whose far plane is `far`: to the
/// far plane, where the depth test clips it round, and no further, so the
/// depth keeps its precision.
pub fn half_width(far: f32) -> f32 {
    far.clamp(1.0, 20_000.0)
}

/// Whether the underside draws for an eye at height `eye_y`: the scene asks
/// for it, has a surface, the eye is under it, and no sea of the scene's
/// draws there.
pub fn draws(asked: bool, surface: Option<f32>, eye_y: f32, sea: bool) -> bool {
    asked && !sea && surface.is_some_and(|s| eye_y < s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_draws_only_for_an_eye_under_the_surface_of_a_scene_with_no_sea() {
        assert!(draws(true, Some(10.0), 3.0, false));
        assert!(!draws(false, Some(10.0), 3.0, false), "no water_underside");
        assert!(!draws(true, Some(10.0), 12.0, false), "over the surface");
        assert!(!draws(true, Some(10.0), 3.0, true), "the sea draws its own");
        assert!(!draws(true, None, 3.0, false), "a dry scene");
    }

    #[test]
    fn the_uniform_block_is_five_rows() {
        assert_eq!(std::mem::size_of::<UndersideUniformsGpu>(), 80);
    }

    #[test]
    fn the_module_validates() {
        let module = naga::front::wgsl::parse_str(&source()).expect("underside WGSL parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("underside WGSL validates");
    }
}
