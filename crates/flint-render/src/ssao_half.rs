//! SSAO at half resolution (#1976): the quality key `ssao_half_res`.
//!
//! On an integrated GPU the full-resolution pass was the largest share of
//! an outdoor frame at 1080p (7.95 of the Range's 19.4 ms on Intel
//! Graphics): 64 depth reads a pixel, scattered over the hemisphere, which
//! the cache can't hold. At half resolution the same pass reads a depth a
//! quarter the size for a quarter of the pixels.
//!
//! Four steps, all inside the frame's one `SSAO` scope:
//!
//! 1. **Down**: the depth to an `R32Float` at half size, each texel the
//!    mean of the four it covers where they are one plane (exact at its
//!    centre, since the projected depth of a plane is affine in the
//!    screen), else the nearest (`ssao_down.wgsl`).
//! 2. **SSAO**: the full pass's own pipeline and uniforms over the half
//!    depth, into a half-size occlusion. Its noise tiles in half texels.
//! 3. **Blur**: the full pass's 4x4 blur, at half size.
//! 4. **Up**: into the full-resolution `ssao_blur` the composite reads,
//!    each pixel the bilinear blend of the four half texels around it
//!    weighed by depth (`ssao_up.wgsl`).
//!
//! The composite is untouched, and with the key off nothing here is built
//! or run: the targets and pipelines are made the first frame that asks.

use std::sync::Arc;

use crate::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use crate::postprocess::{
    fullscreen_pass, PostProcessPipeline, PostProcessResources, SsaoBlurUniforms,
};
use crate::TrustedShader;

/// The half depth's format: the depth's own precision.
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// The occlusion's, as the full pass's.
const AO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// The up step's uniforms: the camera's inverse projection, for view depth.
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct UpUniforms {
    inv_projection: [[f32; 4]; 4],
}

/// The half-size targets, made the first frame a chain draws SSAO at half
/// resolution and kept with the chain (a resize makes a new chain).
pub(crate) struct HalfTargets {
    pub depth: wgpu::Texture,
    depth_view: wgpu::TextureView,
    pub ao: wgpu::Texture,
    ao_view: wgpu::TextureView,
    pub ao_blur: wgpu::Texture,
    ao_blur_view: wgpu::TextureView,
    width: u32,
    height: u32,
}

/// The half size of a `width` x `height` chain: every full pixel has a
/// half texel, an odd edge included.
pub(crate) fn half_size(width: u32, height: u32) -> (u32, u32) {
    (width.div_ceil(2).max(1), height.div_ceil(2).max(1))
}

impl HalfTargets {
    fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let (width, height) = half_size(width, height);
        let make = |label: &str, format| {
            let texture = device.create_texture_counted(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    // Copied out by a frame capture (#1085)
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            (texture, view)
        };
        let (depth, depth_view) = make("SSAO Half Depth", DEPTH_FORMAT);
        let (ao, ao_view) = make("SSAO Half Texture", AO_FORMAT);
        let (ao_blur, ao_blur_view) = make("SSAO Half Blur Texture", AO_FORMAT);
        Self {
            depth,
            depth_view,
            ao,
            ao_view,
            ao_blur,
            ao_blur_view,
            width,
            height,
        }
    }

    /// What the three hold, bytes (#1091).
    pub fn bytes(&self) -> u64 {
        use crate::gpu_counts::bytes_of;
        bytes_of(&self.depth) + bytes_of(&self.ao) + bytes_of(&self.ao_blur)
    }
}

/// The down and up pipelines and the buffers only the half path writes,
/// made the first frame that draws it.
pub(crate) struct HalfPipelines {
    down: Arc<wgpu::RenderPipeline>,
    up: Arc<wgpu::RenderPipeline>,
    up_uniform_bgl: wgpu::BindGroupLayout,
    up_half_bgl: wgpu::BindGroupLayout,
    up_uniform_buffer: CountedBuffer,
    /// The half blur's texel size: the full blur's buffer holds the
    /// full size, written once a chain.
    blur_uniform_buffer: CountedBuffer,
}

fn fullscreen_pipeline(
    device: &wgpu::Device,
    label: &str,
    module: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    entries: (&str, &str),
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some(entries.0),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(entries.1),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

impl HalfPipelines {
    fn new(device: &wgpu::Device, post: &PostProcessPipeline) -> Self {
        let unfilterable = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let up_uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("SSAO Up Uniform BGL"),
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
        });
        let up_half_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("SSAO Up Half BGL"),
            entries: &[unfilterable(0), unfilterable(1)],
        });

        // Down reads the depth through SSAO's own depth group, so the group
        // the full pass keeps over the frame's depth serves it too, and the
        // camera through up's
        let down_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("SSAO Down Pipeline Layout"),
            bind_group_layouts: &[Some(&post.ssao_depth_bgl), Some(&up_uniform_bgl)],
            immediate_size: 0,
        });
        let up_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("SSAO Up Pipeline Layout"),
            bind_group_layouts: &[
                Some(&up_uniform_bgl),
                Some(&post.ssao_depth_bgl),
                Some(&up_half_bgl),
            ],
            immediate_size: 0,
        });
        let down = crate::pipeline_cache::shared(device, "post: ssao_down", (), || {
            let module = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("SSAO Down Shader"),
                source: wgpu::ShaderSource::Wgsl(include_str!("ssao_down.wgsl").into()),
            });
            fullscreen_pipeline(
                device,
                "SSAO Down Pipeline",
                &module,
                &down_layout,
                ("vs_ssao_down", "fs_ssao_down"),
                DEPTH_FORMAT,
            )
        });
        let up = crate::pipeline_cache::shared(device, "post: ssao_up", (), || {
            let module = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("SSAO Up Shader"),
                source: wgpu::ShaderSource::Wgsl(include_str!("ssao_up.wgsl").into()),
            });
            fullscreen_pipeline(
                device,
                "SSAO Up Pipeline",
                &module,
                &up_layout,
                ("vs_ssao_up", "fs_ssao_up"),
                AO_FORMAT,
            )
        });
        let up_uniform_buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("SSAO Up Uniform Buffer"),
            size: std::mem::size_of::<UpUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let blur_uniform_buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("SSAO Half Blur Uniform Buffer"),
            size: std::mem::size_of::<SsaoBlurUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            down,
            up,
            up_uniform_bgl,
            up_half_bgl,
            up_uniform_buffer,
            blur_uniform_buffer,
        }
    }
}

/// The SSAO uniforms' noise scale for a chain of `width` x `height`: the
/// 4x4 noise tiled over the pixels the pass draws.
pub(crate) fn noise_scale(width: u32, height: u32, half: bool) -> [f32; 2] {
    if half {
        let (w, h) = half_size(width, height);
        [w as f32 / 4.0, h as f32 / 4.0]
    } else {
        [width as f32 / 4.0, height as f32 / 4.0]
    }
}

/// What the SSAO bias is multiplied by. A depth read lands up to half a
/// texel from where the sample projects, so on a slope it is off by up to
/// half a texel's rise, either way; the pass counts only the reads that
/// come out nearer than the sample by more than the bias, so that error
/// reads as occlusion where there is none (the ground darkening itself).
/// At half resolution the texel and that error are twice as wide, and so is
/// the bias that holds them back. 1 at full resolution: the bias as set.
pub(crate) fn bias_scale(half: bool) -> f32 {
    if half {
        2.0
    } else {
        1.0
    }
}

/// The groups the full pass made this frame, which the half path binds too.
pub(crate) struct SsaoGroups<'a> {
    pub uniform: &'a wgpu::BindGroup,
    /// Over the frame's full-resolution depth.
    pub depth: &'a wgpu::BindGroup,
    pub noise: &'a wgpu::BindGroup,
}

impl PostProcessPipeline {
    /// Steps 1 to 4 of the module docs, ending in `resources.ssao_blur_view`
    /// as the full pass does. The SSAO uniforms are written already (with
    /// the half noise scale).
    pub(crate) fn run_ssao_half(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        resources: &PostProcessResources,
        groups: SsaoGroups<'_>,
        inv_projection: [[f32; 4]; 4],
    ) {
        let pipes = self
            .ssao_half
            .get_or_init(|| HalfPipelines::new(device, self));
        let half = resources
            .ssao_half
            .get_or_init(|| HalfTargets::new(device, resources.width, resources.height));

        queue.write_buffer_counted(
            &pipes.up_uniform_buffer,
            0,
            bytemuck::cast_slice(&[UpUniforms { inv_projection }]),
        );
        if resources.binds.first_write("ssao half blur") {
            let blur = SsaoBlurUniforms {
                texel_size: [1.0 / half.width as f32, 1.0 / half.height as f32],
                _pad: [0.0; 2],
            };
            queue.write_buffer_counted(
                &pipes.blur_uniform_buffer,
                0,
                bytemuck::cast_slice(&[blur]),
            );
        }

        // The camera, which down and up read
        let up_uniform = resources.binds.get("ssao up uniform", 0, || {
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("SSAO Up Uniform BG"),
                layout: &pipes.up_uniform_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: pipes.up_uniform_buffer.as_entire_binding(),
                }],
            })
        });

        // 1. Down
        fullscreen_pass(
            encoder,
            "SSAO Depth Down Pass",
            &half.depth_view,
            None,
            &pipes.down,
            &[groups.depth, &up_uniform],
        );

        // 2. The occlusion, through the full pass's pipeline
        let half_depth = resources.binds.get("ssao half depth", 0, || {
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("SSAO Half Depth BG"),
                layout: &self.ssao_depth_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&half.depth_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.depth_sampler),
                    },
                ],
            })
        });
        fullscreen_pass(
            encoder,
            "SSAO Generation Pass (half)",
            &half.ao_view,
            Some(wgpu::Color::WHITE),
            &self.ssao_pipeline,
            &[groups.uniform, &half_depth, groups.noise],
        );

        // 3. The blur, at half size
        let blur_uniform = resources.binds.get("ssao half blur uniform", 0, || {
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("SSAO Half Blur Uniform BG"),
                layout: &self.ssao_blur_uniform_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: pipes.blur_uniform_buffer.as_entire_binding(),
                }],
            })
        });
        let blur_texture = resources.binds.get("ssao half blur texture", 0, || {
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("SSAO Half Blur Texture BG"),
                layout: &self.ssao_blur_texture_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&half.ao_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                    },
                ],
            })
        });
        fullscreen_pass(
            encoder,
            "SSAO Blur Pass (half)",
            &half.ao_blur_view,
            Some(wgpu::Color::WHITE),
            &self.ssao_blur_pipeline,
            &[&blur_uniform, &blur_texture],
        );

        // 4. Up, into what the composite reads
        let up_half = resources.binds.get("ssao up half", 0, || {
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("SSAO Up Half BG"),
                layout: &pipes.up_half_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&half.depth_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&half.ao_blur_view),
                    },
                ],
            })
        });
        fullscreen_pass(
            encoder,
            "SSAO Up Pass",
            &resources.ssao_blur_view,
            Some(wgpu::Color::WHITE),
            &pipes.up,
            &[&up_uniform, groups.depth, &up_half],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_full_pixel_has_a_half_texel() {
        assert_eq!(half_size(1920, 1080), (960, 540));
        assert_eq!(half_size(1281, 721), (641, 361));
        assert_eq!(half_size(1, 1), (1, 1));
    }

    #[test]
    fn the_full_noise_scale_is_the_one_before() {
        assert_eq!(noise_scale(1920, 1080, false), [480.0, 270.0]);
        assert_eq!(noise_scale(1920, 1080, true), [240.0, 135.0]);
    }
}
