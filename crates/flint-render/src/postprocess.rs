//! Post-processing pipeline: HDR buffer, bloom, composite tonemapping
//!
//! Renders the scene to an Rgba16Float intermediate buffer, optionally
//! applies a bloom downsample/upsample chain, then composites to the
//! sRGB surface with exposure, ACES tonemapping, gamma, and vignette.

use crate::camera::Camera;
use crate::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use crate::TrustedShader;
use bytemuck::{Pod, Zeroable};

/// Maximum number of bloom mip levels in the downsample/upsample chain.
pub const MAX_BLOOM_MIPS: usize = 5;

/// Bytes between the bloom steps' uniform slots: the uniform offset
/// alignment.
const BLOOM_SLOT_STRIDE: u64 = crate::bind_cache::SLOT_STRIDE;

/// HDR texture format used for the intermediate scene buffer and bloom chain.
pub const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The composite's source: [`wgsl::TEAR_MASK`](crate::wgsl::TEAR_MASK) (the
/// frame's tear and grain's `hash2`, in the public prelude since #1912), the tonemap curve every lit
/// shader shares (`tonemap.wgsl`, #738), then `composite_shader.wgsl`, with
/// the fog veil's path (#513) folded out.
pub const COMPOSITE_WGSL: &str = concat!(
    "const FOG_VEILED: bool = false;\n",
    "const HDR_OUTPUT: bool = false;\n",
    include_str!("tear_mask.wgsl"),
    include_str!("tonemap.wgsl"),
    include_str!("composite_shader.wgsl")
);

/// The composite for a frame whose fog reaches a translucent draw (#513):
/// it reads the fog veil and the picture behind, and fogs each veiled pixel
/// as two layers. A pipeline of its own, so the frames without the veil
/// draw from code that never names it.
pub const COMPOSITE_VEILED_WGSL: &str = concat!(
    "const FOG_VEILED: bool = true;\n",
    "const HDR_OUTPUT: bool = false;\n",
    include_str!("tear_mask.wgsl"),
    include_str!("tonemap.wgsl"),
    include_str!("composite_shader.wgsl")
);

/// The composite for a window presenting HDR (#1356): the same source
/// with the HDR tone curve folded in, into the window's float stage.
pub const COMPOSITE_HDR_WGSL: &str = concat!(
    "const FOG_VEILED: bool = false;\n",
    "const HDR_OUTPUT: bool = true;\n",
    include_str!("tear_mask.wgsl"),
    include_str!("tonemap.wgsl"),
    include_str!("composite_shader.wgsl")
);

/// [`COMPOSITE_HDR_WGSL`] for a frame with the fog veil (#513).
pub const COMPOSITE_HDR_VEILED_WGSL: &str = concat!(
    "const FOG_VEILED: bool = true;\n",
    "const HDR_OUTPUT: bool = true;\n",
    include_str!("tear_mask.wgsl"),
    include_str!("tonemap.wgsl"),
    include_str!("composite_shader.wgsl")
);

/// Whether `config` tears the frame this frame (#746: the `[post_process]`
/// `tear` key, which was render modes 1-4 and 6's mix): post-processing on
/// and a tear above the mask's own cut-off. While it doesn't, a style or
/// prop with `blend_source = "tear"` is at blend 0 everywhere, left out of
/// the chain and the mask.
pub fn tear_active(config: &PostProcessConfig) -> bool {
    config.enabled && config.tear > 0.001
}

/// The tear's shape as `tear_mask_at` reads it: amount, scale (0 or less
/// draws as 3), 1 for the iris, the post time. One place, so the style
/// mask and the blend draw can't read it apart.
pub fn tear_params(config: &PostProcessConfig, time: f32) -> [f32; 4] {
    [
        config.tear.clamp(0.0, 1.0),
        config.tear_scale,
        if config.tear_iris { 1.0 } else { 0.0 },
        time,
    ]
}

pub use crate::post_config::{post_process_config_from_def, PostProcessConfig};

/// Uniform data for the composite fullscreen pass.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct PostProcessUniforms {
    pub exposure: f32,
    pub bloom_intensity: f32,
    pub bloom_threshold: f32,
    pub bloom_soft_threshold: f32,
    pub vignette_intensity: f32,
    pub vignette_smoothness: f32,
    pub texel_size: [f32; 2],
    pub chromatic_aberration: f32,
    pub radial_blur: f32,
    pub desaturate: f32,
    /// Film grain intensity (rides the former _pad slot; 0 = off).
    pub grain_intensity: f32,
    // Fog parameters
    pub fog_color: [f32; 3],
    pub fog_density: f32,
    pub fog_start: f32,
    pub fog_end: f32,
    pub fog_height_falloff: f32,
    pub fog_height_origin: f32,
    pub camera_pos: [f32; 3],
    pub fog_enabled: f32,
    pub near: f32,
    pub far: f32,
    pub fog_height_enabled: f32,
    pub dither_intensity: f32,
    pub inv_view_proj: [[f32; 4]; 4],
    // Depth of field (trailing scalar row — appended after the mat4 so every
    // pre-existing offset is untouched; WGSL mirror must match field-for-field)
    pub dof_strength: f32,
    pub dof_focus_distance: f32,
    pub dof_focus_range: f32,
    /// Where dither is added (#503; the former _pad2): 0 linear light,
    /// 1 Bayer in display levels, 2 triangular noise in display levels.
    pub dither_style: f32,
    // The post time film grain reads (must mirror composite_shader.wgsl;
    // the render modes that shared the row are styles since #746)
    pub post_time: f32,
    /// HDR output (#1356; the former `_pad_time` row): headroom, knee x,
    /// knee slope ([`crate::HdrTone`]). Zeros unless the HDR composite runs.
    pub hdr_tone: [f32; 3],
    // Color grade (ADR 0050) — three appended 16-byte rows; grade_enabled is
    // CPU-computed (see PostProcessConfig::grade_active) so the neutral path
    // never relies on pow(x, 1.0) float identity.
    pub grade_lift: [f32; 3],
    pub grade_enabled: f32,
    pub grade_gamma: [f32; 3],
    /// 1 multiplies by the meter's adapted exposure instead of `exposure`
    /// (#1891; the former `_pad3`)
    pub auto_exposure: f32,
    pub grade_gain: [f32; 3],
    /// 1 = the shafts are added over the fog, not under it
    /// (`volumetric_over_fog`, #2312; the former `_pad4`)
    pub volumetric_over_fog: f32,
    // Aerial tint and height fog density (ADR 0101) — two appended rows.
    pub fog_tint_color: [f32; 3],
    pub fog_tint_strength: f32,
    pub fog_tint_start: f32,
    pub fog_tint_end: f32,
    pub fog_height_density: f32,
    pub _pad5: f32,
    // Ground fog (ADR 0106) — four appended rows. The box the pass marches
    // runs from ground_fog_floor_base up to ground_fog_ceiling, over
    // origin..origin + size in X and Z.
    pub ground_fog_color: [f32; 3],
    pub ground_fog_density: f32,
    pub ground_fog_origin: [f32; 2],
    pub ground_fog_size: [f32; 2],
    pub ground_fog_floor_base: f32,
    pub ground_fog_ceiling: f32,
    pub ground_fog_falloff: f32,
    pub ground_fog_steps: f32,
    pub ground_fog_texel: f32,
    pub ground_fog_max_lod: f32,
    pub ground_fog_enabled: f32,
    pub _pad6: f32,
}

/// Uniform data for bloom passes (threshold/downsample/upsample).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct BloomUniforms {
    pub texel_size: [f32; 2],
    pub threshold: f32,
    pub soft_threshold: f32,
}

/// Number of hemisphere samples for SSAO kernel.
pub const SSAO_KERNEL_SIZE: usize = 64;

/// Uniform data for the volumetric ray-march pass.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct VolumetricUniforms {
    pub inv_view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 3],
    pub num_samples: f32,
    pub density: f32,
    pub max_distance: f32,
    pub decay: f32,
    pub near: f32,
    pub far: f32,
    /// Henyey-Greenstein g (`volumetric_anisotropy`, #2312)
    pub anisotropy: f32,
    /// 1 when the sun's cascades were drawn this frame: without them the
    /// suns light no air
    pub sun_shadowed: f32,
    /// What a metre of the medium takes from a sample's light on its way
    /// to the eye (`volumetric_extinction`)
    pub extinction: f32,
}

/// Uniform data for the volumetric bilateral blur pass.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct VolumetricBlurUniforms {
    pub texel_size: [f32; 2],
    pub depth_threshold: f32,
    pub _pad: f32,
}

/// Uniform data for the SSAO generation pass.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct SsaoUniforms {
    pub inv_projection: [[f32; 4]; 4],
    pub projection: [[f32; 4]; 4],
    pub kernel: [[f32; 4]; SSAO_KERNEL_SIZE],
    pub noise_scale: [f32; 2],
    pub radius: f32,
    pub bias: f32,
    pub intensity: f32,
    pub near: f32,
    pub far: f32,
    /// Hemisphere sample count (rides the former padding slot — layout
    /// unchanged). The shader treats out-of-range as the full 64.
    pub sample_count: f32,
    /// View depth past which no occlusion is looked for (#1890,
    /// `ssao_max_distance`); 0 is none.
    pub max_distance: f32,
    pub _pad: [f32; 3],
}

/// Uniform data for the SSAO blur pass.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct SsaoBlurUniforms {
    pub texel_size: [f32; 2],
    pub _pad: [f32; 2],
}

/// What [`PostProcessPipeline::run_bloom`] calls after each step while a
/// frame is captured (#1085): the encoder, the mip written, the step.
pub type BloomStepHook<'a> = &'a mut dyn FnMut(&mut wgpu::CommandEncoder, usize, &'static str);

/// SSAO texture format (single-channel occlusion).
const SSAO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// What the composite fogs translucent draws at their own depth with
/// (#513, `scene_renderer/fog_veil.rs`): the HDR picture as it stood before
/// the first translucent draw, and the veil the translucent draws leave
/// their weight, depth and coverage in. The size of the HDR buffer.
pub struct FogVeilTargets {
    pub behind: wgpu::Texture,
    pub behind_view: wgpu::TextureView,
    pub veil: wgpu::Texture,
    pub veil_view: wgpu::TextureView,
}

impl FogVeilTargets {
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let size = wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        };
        let texture = |label, format, usage| {
            device.create_texture_counted(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let behind = texture(
            "Fog Veil Behind",
            HDR_FORMAT,
            // and copied out by a frame capture (#1085)
            wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let veil = texture(
            "Fog Veil",
            crate::scene_renderer::FOG_VEIL_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        Self {
            behind_view: behind.create_view(&Default::default()),
            veil_view: veil.create_view(&Default::default()),
            behind,
            veil,
        }
    }
}

/// Intermediate target for the FXAA pass (ADR 0050) — only allocated when
/// `fxaa` (Kuwahara lazy pattern). The composite pass renders into
/// this instead of the swapchain; the FXAA pass then samples it and writes
/// the real target. Same format as the composite pipeline's baked fragment
/// target so that pipeline is reused unchanged.
pub struct FxaaResources {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
}

impl FxaaResources {
    pub fn new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Self {
        let texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("FXAA Intermediate Texture"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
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
        Self { texture, view }
    }
}

/// Uniforms for the FXAA pass.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct FxaaUniforms {
    pub texel_size: [f32; 2],
    pub _pad: [f32; 2],
}

/// FXAA pipeline — only created when enabled (Kuwahara lazy pattern).
pub struct FxaaPipeline {
    pub pipeline: wgpu::RenderPipeline,
    pub uniform_bgl: wgpu::BindGroupLayout,
    pub texture_bgl: wgpu::BindGroupLayout,
    pub uniform_buffer: CountedBuffer,
}

impl FxaaPipeline {
    pub fn new(device: &wgpu::Device, surface_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("FXAA Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("fxaa_shader.wgsl").into()),
        });

        let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FXAA Uniform BGL"),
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

        let texture_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FXAA Texture BGL"),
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

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FXAA Pipeline Layout"),
            bind_group_layouts: &[Some(&uniform_bgl), Some(&texture_bgl)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
            label: Some("FXAA Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fxaa"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_fxaa"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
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
        });

        let uniform_buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("FXAA Uniform Buffer"),
            size: std::mem::size_of::<FxaaUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipeline,
            uniform_bgl,
            texture_bgl,
            uniform_buffer,
        }
    }
}

/// GPU resources for the HDR buffer and bloom mip chain.
/// Recreated on resize.
pub struct PostProcessResources {
    pub hdr_texture: wgpu::Texture,
    pub hdr_view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
    // Bloom mip chain (each level is half the size of the previous)
    pub bloom_mips: Vec<BloomMip>,
    pub bloom_mip_count: usize,
    // SSAO textures (full resolution, R8Unorm)
    pub ssao_texture: wgpu::Texture,
    pub ssao_view: wgpu::TextureView,
    pub ssao_blur_texture: wgpu::Texture,
    pub ssao_blur_view: wgpu::TextureView,
    // Volumetric textures (half resolution, Rgba16Float)
    pub volumetric_texture: wgpu::Texture,
    pub volumetric_view: wgpu::TextureView,
    pub volumetric_blur_texture: wgpu::Texture,
    pub volumetric_blur_view: wgpu::TextureView,
    /// The chain's hand-offs when a style stage sits between its passes
    /// (#1912): the HDR stage's ping-pong, which bloom and the composite
    /// read, and the composite's output and the display stage's ping.
    /// Made the first frame a stage asks; the style frame borrows them.
    pub stage: crate::post_targets::StageTargets,
    // FXAA intermediate (full resolution, surface format) — only allocated when enabled
    pub fxaa: Option<FxaaResources>,
    /// The picture behind the translucent draws and their fog veil (#513),
    /// made the first frame the fog reaches a translucent draw.
    pub fog_veil: Option<FogVeilTargets>,
    /// The chain's bind groups, kept until a resize replaces it (#139).
    pub binds: crate::bind_cache::BindCache,
    /// The auto exposure meter's buffers (#1891), made the first frame
    /// that meters, and when it next settles at once.
    pub(crate) exposure: std::sync::OnceLock<crate::auto_exposure::ExposureTargets>,
    pub(crate) exposure_settle: crate::auto_exposure::Settle,
    /// SSAO at half resolution's targets (#1976), made the first frame
    /// that draws it.
    pub(crate) ssao_half: std::sync::OnceLock<crate::ssao_half::HalfTargets>,
}

/// A single level in the bloom mip chain.
pub struct BloomMip {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
}

/// All render pipelines and bind group layouts for post-processing.
pub struct PostProcessPipeline {
    // The eight pipelines are `pipeline_cache::shared` (#911), by surface
    // format: with the cache on, the next renderer on the device takes
    // them. Their buffers and textures stay this renderer's
    // Composite (HDR + bloom → tonemapped sRGB surface)
    pub composite_pipeline: std::sync::Arc<wgpu::RenderPipeline>,
    /// The composite that reads the fog veil (#513), made the first frame
    /// that draws one.
    composite_veiled: std::sync::OnceLock<std::sync::Arc<wgpu::RenderPipeline>>,
    /// The HDR composites (#1356), plain and veiled, made the first frame
    /// a window presenting HDR draws one.
    composite_hdr: [std::sync::OnceLock<std::sync::Arc<wgpu::RenderPipeline>>; 2],
    /// The curve the HDR composite tonemaps with; `None` (every host but a
    /// window presenting HDR) draws the SDR composite.
    hdr_tone: Option<crate::HdrTone>,
    composite_pipeline_layout: wgpu::PipelineLayout,
    pub composite_uniform_bgl: wgpu::BindGroupLayout,
    pub composite_scene_bgl: wgpu::BindGroupLayout,
    pub composite_bloom_bgl: wgpu::BindGroupLayout,
    pub composite_uniform_buffer: CountedBuffer,
    // The sampler shared across composite and bloom passes
    pub linear_sampler: wgpu::Sampler,
    // Bloom pipelines
    pub bloom_threshold_pipeline: std::sync::Arc<wgpu::RenderPipeline>,
    pub bloom_downsample_pipeline: std::sync::Arc<wgpu::RenderPipeline>,
    pub bloom_upsample_pipeline: std::sync::Arc<wgpu::RenderPipeline>,
    pub bloom_uniform_bgl: wgpu::BindGroupLayout,
    pub bloom_texture_bgl: wgpu::BindGroupLayout,
    pub bloom_uniform_buffer: CountedBuffer,
    // A 1x1 black texture used when bloom is disabled
    pub black_texture_view: wgpu::TextureView,
    // SSAO pipelines and resources
    pub ssao_pipeline: std::sync::Arc<wgpu::RenderPipeline>,
    pub ssao_uniform_bgl: wgpu::BindGroupLayout,
    pub ssao_depth_bgl: wgpu::BindGroupLayout,
    pub ssao_noise_bgl: wgpu::BindGroupLayout,
    pub ssao_uniform_buffer: CountedBuffer,
    pub ssao_noise_texture_view: wgpu::TextureView,
    pub ssao_noise_sampler: wgpu::Sampler,
    pub depth_sampler: wgpu::Sampler,
    pub ssao_blur_pipeline: std::sync::Arc<wgpu::RenderPipeline>,
    pub ssao_blur_uniform_bgl: wgpu::BindGroupLayout,
    pub ssao_blur_texture_bgl: wgpu::BindGroupLayout,
    pub ssao_blur_uniform_buffer: CountedBuffer,
    // Composite group 3: SSAO texture + depth texture (for fog) + volumetric texture
    pub composite_ssao_bgl: wgpu::BindGroupLayout,
    // 1x1 white R8Unorm fallback when SSAO disabled
    pub white_texture_view: wgpu::TextureView,
    // Cached hemisphere kernel (generated once)
    pub ssao_kernel: [[f32; 4]; SSAO_KERNEL_SIZE],
    // 1x1 clear map bound when no ground fog is set (ADR 0106)
    pub ground_fog_empty_view: wgpu::TextureView,
    // Volumetric (god rays) pipelines and resources
    pub volumetric_pipeline: std::sync::Arc<wgpu::RenderPipeline>,
    pub volumetric_uniform_bgl: wgpu::BindGroupLayout,
    pub volumetric_depth_bgl: wgpu::BindGroupLayout,
    pub volumetric_shadow_bgl: wgpu::BindGroupLayout,
    pub volumetric_uniform_buffer: CountedBuffer,
    pub volumetric_blur_pipeline: std::sync::Arc<wgpu::RenderPipeline>,
    pub volumetric_blur_uniform_bgl: wgpu::BindGroupLayout,
    pub volumetric_blur_texture_bgl: wgpu::BindGroupLayout,
    pub volumetric_blur_uniform_buffer: CountedBuffer,
    // 1x1 black HDR fallback when volumetric is disabled
    pub volumetric_black_view: wgpu::TextureView,
    /// The composite's target format, which display-stage styles draw in.
    pub surface_format: wgpu::TextureFormat,
    // FXAA pipeline — only created when enabled (ADR 0050)
    pub fxaa: Option<FxaaPipeline>,
    /// The auto exposure meter's pipelines (#1891), built the first frame
    /// that meters.
    auto_exposure: std::sync::OnceLock<std::sync::Arc<crate::auto_exposure::ExposurePipelines>>,
    /// SSAO at half resolution's own pipelines (#1976), built the first
    /// frame that draws it.
    pub(crate) ssao_half: std::sync::OnceLock<crate::ssao_half::HalfPipelines>,
    /// What the composite binds as the meter's state when nothing meters:
    /// never read, since the composite then takes `exposure`.
    exposure_unit: CountedBuffer,
    /// A replay's meter state for the next frame, and a host's ask to read
    /// the meter back (#1920).
    pub(crate) exposure_asks: crate::auto_exposure::Asks,
    /// Bloom's threshold under auto exposure (#1919), built the first
    /// frame that meters and blooms.
    bloom_exposed: std::sync::OnceLock<std::sync::Arc<BloomExposed>>,
}

/// Bloom's threshold pass that compares what's bright on screen (#1919):
/// `fs_bloom_threshold_exposed`, over the bloom layout plus a third group
/// holding the meter's state. Immutable, so kept across renderers (#911).
pub(crate) struct BloomExposed {
    pipeline: wgpu::RenderPipeline,
    state_bgl: wgpu::BindGroupLayout,
}

impl PostProcessPipeline {
    /// Create all post-processing pipelines and shared resources. Stylize
    /// passes (Kuwahara and the rest) are built on demand, so a style that
    /// is never switched on costs no VRAM and no shader compile.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("PostProcess Linear Sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });

        // --- Composite pipeline ---
        let composite_shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Composite Shader"),
            source: wgpu::ShaderSource::Wgsl(COMPOSITE_WGSL.into()),
        });

        // Group 0: PostProcessUniforms
        let composite_uniform_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Composite Uniform BGL"),
                entries: &[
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
                    // The auto exposure meter's state (#1891)
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
        let exposure_unit = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("Composite Exposure Stand-in"),
            size: std::mem::size_of::<crate::auto_exposure::ExposureState>() as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });

        // Group 1: HDR scene texture + sampler
        let composite_scene_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Composite Scene BGL"),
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

        // Group 2: Bloom texture + sampler
        let composite_bloom_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Composite Bloom BGL"),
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

        // Group 3: SSAO texture + sampler + depth texture + depth sampler (for fog) + volumetric texture + sampler
        let composite_ssao_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Composite SSAO+Depth+Volumetric BGL"),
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
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 4,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 5,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    // The ground fog's map (ADR 0106), read through binding 5
                    wgpu::BindGroupLayoutEntry {
                        binding: 6,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    // The fog veil's picture behind (#513), read through
                    // group 1's sampler
                    wgpu::BindGroupLayoutEntry {
                        binding: 7,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    // The fog veil itself, read through binding 3
                    wgpu::BindGroupLayoutEntry {
                        binding: 8,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            });

        let composite_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Composite Pipeline Layout"),
                bind_group_layouts: &[
                    Some(&composite_uniform_bgl),
                    Some(&composite_scene_bgl),
                    Some(&composite_bloom_bgl),
                    Some(&composite_ssao_bgl),
                ],
                immediate_size: 0,
            });

        let composite_pipeline = crate::pipeline_cache::shared(
            device,
            "post: composite_pipeline",
            surface_format,
            || {
                composite_pipeline(
                    device,
                    "Composite Pipeline",
                    &composite_shader,
                    &composite_pipeline_layout,
                    surface_format,
                )
            },
        );

        let composite_uniform_buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("PostProcess Uniform Buffer"),
            size: std::mem::size_of::<PostProcessUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // --- Bloom pipelines ---
        let bloom_shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Bloom Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("bloom_shader.wgsl").into()),
        });

        // Bloom group 0: BloomUniforms
        let bloom_uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Bloom Uniform BGL"),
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

        // Bloom group 1: source texture + sampler
        let bloom_texture_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Bloom Texture BGL"),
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

        let bloom_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Bloom Pipeline Layout"),
                bind_group_layouts: &[Some(&bloom_uniform_bgl), Some(&bloom_texture_bgl)],
                immediate_size: 0,
            });

        let bloom_threshold_pipeline = crate::pipeline_cache::shared(
            device,
            "post: bloom_threshold_pipeline",
            surface_format,
            || {
                device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                    label: Some("Bloom Threshold Pipeline"),
                    layout: Some(&bloom_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &bloom_shader,
                        entry_point: Some("vs_bloom"),
                        buffers: &[],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &bloom_shader,
                        entry_point: Some("fs_bloom_threshold"),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: HDR_FORMAT,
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
            },
        );

        let bloom_downsample_pipeline = crate::pipeline_cache::shared(
            device,
            "post: bloom_downsample_pipeline",
            surface_format,
            || {
                device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                    label: Some("Bloom Downsample Pipeline"),
                    layout: Some(&bloom_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &bloom_shader,
                        entry_point: Some("vs_bloom"),
                        buffers: &[],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &bloom_shader,
                        entry_point: Some("fs_downsample"),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: HDR_FORMAT,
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
            },
        );

        // Upsample uses additive blending: src + dst
        let bloom_upsample_pipeline = crate::pipeline_cache::shared(
            device,
            "post: bloom_upsample_pipeline",
            surface_format,
            || {
                device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                    label: Some("Bloom Upsample Pipeline"),
                    layout: Some(&bloom_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &bloom_shader,
                        entry_point: Some("vs_bloom"),
                        buffers: &[],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &bloom_shader,
                        entry_point: Some("fs_upsample"),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: HDR_FORMAT,
                            blend: Some(wgpu::BlendState {
                                color: wgpu::BlendComponent {
                                    src_factor: wgpu::BlendFactor::One,
                                    dst_factor: wgpu::BlendFactor::One,
                                    operation: wgpu::BlendOperation::Add,
                                },
                                alpha: wgpu::BlendComponent {
                                    src_factor: wgpu::BlendFactor::One,
                                    dst_factor: wgpu::BlendFactor::One,
                                    operation: wgpu::BlendOperation::Add,
                                },
                            }),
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
            },
        );

        // A slot per bloom step (`run_bloom`)
        let bloom_uniform_buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("Bloom Uniform Buffer"),
            size: 2 * MAX_BLOOM_MIPS as u64 * BLOOM_SLOT_STRIDE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // 1x1 black texture for when bloom is disabled
        let black_texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("Black Texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let black_texture_view = black_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // --- SSAO pipelines ---
        let ssao_kernel = generate_ssao_kernel();

        // Non-filtering sampler for Depth32Float (cannot use linear filtering on depth)
        let depth_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("SSAO Depth Sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });

        // Noise sampler with Repeat addressing (tiles the 4x4 noise across the screen)
        let ssao_noise_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("SSAO Noise Sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            ..Default::default()
        });

        // Generate and upload 4x4 noise texture (random rotation vectors)
        let noise_data = generate_ssao_noise();
        let ssao_noise_texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("SSAO Noise Texture"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture_counted(
            wgpu::TexelCopyTextureInfo {
                texture: &ssao_noise_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &noise_data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * 4), // 4 pixels * 4 bytes (RGBA)
                rows_per_image: Some(4),
            },
            wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
        );
        let ssao_noise_texture_view =
            ssao_noise_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // 1x1 white R8Unorm fallback for when SSAO is disabled
        let white_texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("SSAO White Texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SSAO_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture_counted(
            wgpu::TexelCopyTextureInfo {
                texture: &white_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255u8],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(1),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let white_texture_view = white_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // SSAO shader
        let ssao_shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("SSAO Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("ssao_shader.wgsl").into()),
        });

        // SSAO Group 0: SsaoUniforms
        let ssao_uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("SSAO Uniform BGL"),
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

        // SSAO Group 1: depth texture (non-filterable) + non-filtering sampler
        let ssao_depth_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("SSAO Depth BGL"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
            ],
        });

        // SSAO Group 2: noise texture (filterable) + repeat sampler
        let ssao_noise_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("SSAO Noise BGL"),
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

        let ssao_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("SSAO Pipeline Layout"),
            bind_group_layouts: &[
                Some(&ssao_uniform_bgl),
                Some(&ssao_depth_bgl),
                Some(&ssao_noise_bgl),
            ],
            immediate_size: 0,
        });

        let ssao_pipeline =
            crate::pipeline_cache::shared(device, "post: ssao_pipeline", surface_format, || {
                device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                    label: Some("SSAO Pipeline"),
                    layout: Some(&ssao_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &ssao_shader,
                        entry_point: Some("vs_ssao"),
                        buffers: &[],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &ssao_shader,
                        entry_point: Some("fs_ssao"),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: SSAO_FORMAT,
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
            });

        let ssao_uniform_buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("SSAO Uniform Buffer"),
            size: std::mem::size_of::<SsaoUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // SSAO blur shader
        let ssao_blur_shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("SSAO Blur Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("ssao_blur_shader.wgsl").into()),
        });

        // Blur Group 0: SsaoBlurUniforms
        let ssao_blur_uniform_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("SSAO Blur Uniform BGL"),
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

        // Blur Group 1: ssao texture + linear sampler
        let ssao_blur_texture_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("SSAO Blur Texture BGL"),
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

        let ssao_blur_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("SSAO Blur Pipeline Layout"),
                bind_group_layouts: &[Some(&ssao_blur_uniform_bgl), Some(&ssao_blur_texture_bgl)],
                immediate_size: 0,
            });

        let ssao_blur_pipeline = crate::pipeline_cache::shared(
            device,
            "post: ssao_blur_pipeline",
            surface_format,
            || {
                device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                    label: Some("SSAO Blur Pipeline"),
                    layout: Some(&ssao_blur_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &ssao_blur_shader,
                        entry_point: Some("vs_ssao_blur"),
                        buffers: &[],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &ssao_blur_shader,
                        entry_point: Some("fs_ssao_blur"),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: SSAO_FORMAT,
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
            },
        );

        let ssao_blur_uniform_buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("SSAO Blur Uniform Buffer"),
            size: std::mem::size_of::<SsaoBlurUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // --- Volumetric (god rays) pipelines ---
        let volumetric_shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Volumetric Shader"),
            source: wgpu::ShaderSource::Wgsl(crate::wgsl_sources::VOLUMETRIC.into()),
        });

        // Volumetric Group 0: VolumetricUniforms
        let volumetric_uniform_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Volumetric Uniform BGL"),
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
            });

        // Volumetric Group 1: depth texture (non-filterable) + non-filtering sampler
        let volumetric_depth_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Volumetric Depth BGL"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                        count: None,
                    },
                ],
            });

        // Volumetric Group 2: the scene's light group in its slots
        // (light_bindings.wgsl, #738): LightUniforms, shadow maps,
        // comparison sampler, ShadowUniforms
        let volumetric_shadow_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Volumetric Shadow BGL"),
                entries: &[
                    // binding 1: shadow_maps (depth texture array)
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Depth,
                            view_dimension: wgpu::TextureViewDimension::D2Array,
                            multisampled: false,
                        },
                        count: None,
                    },
                    // binding 2: shadow comparison sampler
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                        count: None,
                    },
                    // binding 3: ShadowUniforms (cascade matrices + splits)
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    // binding 0: LightUniforms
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
                ],
            });

        let volumetric_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Volumetric Pipeline Layout"),
                bind_group_layouts: &[
                    Some(&volumetric_uniform_bgl),
                    Some(&volumetric_depth_bgl),
                    Some(&volumetric_shadow_bgl),
                ],
                immediate_size: 0,
            });

        let volumetric_pipeline = crate::pipeline_cache::shared(
            device,
            "post: volumetric_pipeline",
            surface_format,
            || {
                device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                    label: Some("Volumetric Pipeline"),
                    layout: Some(&volumetric_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &volumetric_shader,
                        entry_point: Some("vs_volumetric"),
                        buffers: &[],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &volumetric_shader,
                        entry_point: Some("fs_volumetric"),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: HDR_FORMAT,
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
            },
        );

        let volumetric_uniform_buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("Volumetric Uniform Buffer"),
            size: std::mem::size_of::<VolumetricUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Volumetric blur shader
        let volumetric_blur_shader =
            device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Volumetric Blur Shader"),
                source: wgpu::ShaderSource::Wgsl(
                    include_str!("volumetric_blur_shader.wgsl").into(),
                ),
            });

        // Volumetric blur Group 0: VolumetricBlurUniforms
        let volumetric_blur_uniform_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Volumetric Blur Uniform BGL"),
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

        // Volumetric blur Group 1: source texture + sampler + depth texture + depth sampler
        let volumetric_blur_texture_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Volumetric Blur Texture BGL"),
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
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                        count: None,
                    },
                ],
            });

        let volumetric_blur_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Volumetric Blur Pipeline Layout"),
                bind_group_layouts: &[
                    Some(&volumetric_blur_uniform_bgl),
                    Some(&volumetric_blur_texture_bgl),
                ],
                immediate_size: 0,
            });

        let volumetric_blur_pipeline = crate::pipeline_cache::shared(
            device,
            "post: volumetric_blur_pipeline",
            surface_format,
            || {
                device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                    label: Some("Volumetric Blur Pipeline"),
                    layout: Some(&volumetric_blur_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &volumetric_blur_shader,
                        entry_point: Some("vs_volumetric_blur"),
                        buffers: &[],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &volumetric_blur_shader,
                        entry_point: Some("fs_volumetric_blur"),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: HDR_FORMAT,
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
            },
        );

        let volumetric_blur_uniform_buffer =
            device.create_buffer_counted(&wgpu::BufferDescriptor {
                label: Some("Volumetric Blur Uniform Buffer"),
                size: std::mem::size_of::<VolumetricBlurUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });

        // 1x1 black HDR fallback for when volumetric is disabled
        let volumetric_black_texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("Volumetric Black Texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let volumetric_black_view =
            volumetric_black_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // 1x1 clear ground fog map (zero-initialised) for when none is set
        let ground_fog_empty_view = device
            .create_texture_counted(&wgpu::TextureDescriptor {
                label: Some("Ground Fog Empty Map"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: crate::ground_fog::FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            composite_pipeline,
            composite_veiled: std::sync::OnceLock::new(),
            composite_hdr: Default::default(),
            hdr_tone: None,
            composite_pipeline_layout,
            composite_uniform_bgl,
            composite_scene_bgl,
            composite_bloom_bgl,
            composite_uniform_buffer,
            linear_sampler,
            bloom_threshold_pipeline,
            bloom_downsample_pipeline,
            bloom_upsample_pipeline,
            bloom_uniform_bgl,
            bloom_texture_bgl,
            bloom_uniform_buffer,
            black_texture_view,
            ssao_pipeline,
            ssao_uniform_bgl,
            ssao_depth_bgl,
            ssao_noise_bgl,
            ssao_uniform_buffer,
            ssao_noise_texture_view,
            ssao_noise_sampler,
            depth_sampler,
            ssao_blur_pipeline,
            ssao_blur_uniform_bgl,
            ssao_blur_texture_bgl,
            ssao_blur_uniform_buffer,
            composite_ssao_bgl,
            white_texture_view,
            ssao_kernel,
            volumetric_pipeline,
            volumetric_uniform_bgl,
            volumetric_depth_bgl,
            volumetric_shadow_bgl,
            volumetric_uniform_buffer,
            volumetric_blur_pipeline,
            volumetric_blur_uniform_bgl,
            volumetric_blur_texture_bgl,
            volumetric_blur_uniform_buffer,
            volumetric_black_view,
            ground_fog_empty_view,
            surface_format,
            // FXAA is created on demand via ensure_fxaa_resources (ADR 0050)
            fxaa: None,
            auto_exposure: std::sync::OnceLock::new(),
            ssao_half: std::sync::OnceLock::new(),
            exposure_unit,
            exposure_asks: Default::default(),
            bloom_exposed: std::sync::OnceLock::new(),
        }
    }

    /// Run the FXAA pass: sample the intermediate composite output and write
    /// the real target. Caller guarantees both `self.fxaa` and
    /// `resources.fxaa` exist (see SceneRenderer::ensure_fxaa_resources).
    #[allow(clippy::too_many_arguments)]
    pub fn run_fxaa(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        resources: &PostProcessResources,
        target_view: &wgpu::TextureView,
        timer: Option<&mut crate::gpu_timer::GpuTimer>,
        // Draws in its one scope: 1, or a pass knob's repeat (#1317)
        times: u32,
    ) {
        let (Some(fxaa), Some(fxaa_res)) = (&self.fxaa, &resources.fxaa) else {
            return;
        };

        if resources.binds.first_write("fxaa") {
            let uniforms = FxaaUniforms {
                texel_size: [1.0 / resources.width as f32, 1.0 / resources.height as f32],
                _pad: [0.0; 2],
            };
            queue.write_buffer_counted(&fxaa.uniform_buffer, 0, bytemuck::cast_slice(&[uniforms]));
        }

        let uniform_bg = resources.binds.get("fxaa uniform", 0, || {
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("FXAA Uniform BG"),
                layout: &fxaa.uniform_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: fxaa.uniform_buffer.as_entire_binding(),
                }],
            })
        });
        let texture_bg = resources.binds.get("fxaa texture", 0, || {
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("FXAA Texture BG"),
                layout: &fxaa.texture_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&fxaa_res.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                    },
                ],
            })
        });

        let mut timer = timer;
        let scope = crate::gpu_labels::begin(timer.as_deref_mut(), encoder, "FXAA");
        for _ in 0..times {
            fullscreen_pass(
                encoder,
                "FXAA Pass",
                target_view,
                Some(wgpu::Color::BLACK),
                &fxaa.pipeline,
                &[&uniform_bg, &texture_bg],
            );
        }
        crate::gpu_labels::end(timer, encoder, scope);
    }

    /// Run the bloom downsample/upsample chain.
    /// Reads `source` (the HDR scene, or the HDR styles' result when one
    /// of them feeds bloom, #300) and writes to bloom mip chain. The
    /// threshold's bind group over it is kept, keyed by `source.id`, so
    /// the view must live as long as `resources` (both do).
    ///
    /// Each step reads its own slot of the bloom uniform buffer (#139):
    /// the steps used to share one, rewritten and submitted step by step.
    /// Slot 0 is the threshold, `i` the downsample into mip `i`, and
    /// `mips + i` the upsample into mip `i`.
    ///
    /// `after_step`, while a frame is captured (#1085), is called after
    /// each step with the mip it wrote and the step's name (`threshold`,
    /// `down`, `up`): the upsample writes over the downsample's mips, so
    /// each step is read where it happens. `None` on every other frame.
    #[allow(clippy::too_many_arguments)]
    pub fn run_bloom(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        resources: &PostProcessResources,
        config: &PostProcessConfig,
        source: &crate::post_targets::PostInput<'_>,
        exposure: Option<&wgpu::Buffer>,
        mut after_step: Option<BloomStepHook<'_>>,
    ) {
        let mips = resources.bloom_mip_count;
        if mips == 0 {
            return;
        }
        let stride = BLOOM_SLOT_STRIDE as usize;
        let mut slots = vec![0u8; 2 * mips * stride];
        let mut put = |slot: usize, u: BloomUniforms| {
            slots[slot * stride..slot * stride + std::mem::size_of::<BloomUniforms>()]
                .copy_from_slice(bytemuck::bytes_of(&u));
        };
        put(
            0,
            BloomUniforms {
                texel_size: [1.0 / resources.width as f32, 1.0 / resources.height as f32],
                threshold: config.bloom_threshold,
                soft_threshold: config.bloom_soft_threshold,
            },
        );
        let texel = |mip: &BloomMip| BloomUniforms {
            texel_size: [1.0 / mip.width as f32, 1.0 / mip.height as f32],
            threshold: 0.0,
            soft_threshold: 0.0,
        };
        for i in 1..mips {
            put(i, texel(&resources.bloom_mips[i - 1]));
        }
        for i in 0..mips - 1 {
            put(mips + i, texel(&resources.bloom_mips[i + 1]));
        }
        queue.write_buffer_counted(&self.bloom_uniform_buffer, 0, &slots);

        let uniform_bg = |slot: usize| {
            resources.binds.get("bloom uniform", slot as u64, || {
                device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    label: Some("Bloom Uniform BG"),
                    layout: &self.bloom_uniform_bgl,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.bloom_uniform_buffer,
                            offset: slot as u64 * BLOOM_SLOT_STRIDE,
                            size: wgpu::BufferSize::new(
                                std::mem::size_of::<BloomUniforms>() as u64
                            ),
                        }),
                    }],
                })
            })
        };
        // The source of each step: a mip (1 + i), or the threshold's input
        // under its own name, keyed by the input's id
        let source_bg = |name: &'static str, variant: u64, view: &wgpu::TextureView| {
            resources.binds.get(name, variant, || {
                device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    label: Some("Bloom Source BG"),
                    layout: &self.bloom_texture_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                        },
                    ],
                })
            })
        };

        // Step 1: Threshold — extract bright pixels from HDR into mip[0].
        // Under auto exposure (#1919) it compares the brightness the
        // viewer sees, after the meter's adapted exposure; else the
        // scene's, as it always did
        let threshold = uniform_bg(0);
        let input = source_bg("bloom input", source.id, source.view);
        match exposure {
            Some(state) => {
                let exposed = self.bloom_exposed(device);
                let state_bg = resources.binds.get_bound(
                    "bloom exposure",
                    0,
                    &[crate::bind_cache::Bound::Buffer(state)],
                    || {
                        device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                            label: Some("Bloom Exposure BG"),
                            layout: &exposed.state_bgl,
                            entries: &[wgpu::BindGroupEntry {
                                binding: 0,
                                resource: state.as_entire_binding(),
                            }],
                        })
                    },
                );
                fullscreen_pass(
                    encoder,
                    "Bloom Threshold Pass",
                    &resources.bloom_mips[0].view,
                    Some(wgpu::Color::BLACK),
                    &exposed.pipeline,
                    &[&threshold, &input, &state_bg],
                );
            }
            None => fullscreen_pass(
                encoder,
                "Bloom Threshold Pass",
                &resources.bloom_mips[0].view,
                Some(wgpu::Color::BLACK),
                &self.bloom_threshold_pipeline,
                &[&threshold, &input],
            ),
        }
        if let Some(after) = after_step.as_mut() {
            after(encoder, 0, "threshold");
        }

        // Step 2: Progressive downsample mip[0] → mip[1] → ... → mip[N-1]
        for i in 1..mips {
            fullscreen_pass(
                encoder,
                "Bloom Downsample Pass",
                &resources.bloom_mips[i].view,
                Some(wgpu::Color::BLACK),
                &self.bloom_downsample_pipeline,
                &[
                    &uniform_bg(i),
                    &source_bg("bloom source", i as u64, &resources.bloom_mips[i - 1].view),
                ],
            );
            if let Some(after) = after_step.as_mut() {
                after(encoder, i, "down");
            }
        }

        // Step 3: Progressive upsample mip[N-1] → mip[N-2] → ... → mip[0]
        // Additive blending accumulates the bloom result
        for i in (0..mips - 1).rev() {
            fullscreen_pass(
                encoder,
                "Bloom Upsample Pass",
                &resources.bloom_mips[i].view,
                None,
                &self.bloom_upsample_pipeline,
                &[
                    &uniform_bg(mips + i),
                    &source_bg(
                        "bloom source",
                        (i + 2) as u64,
                        &resources.bloom_mips[i + 1].view,
                    ),
                ],
            );
            if let Some(after) = after_step.as_mut() {
                after(encoder, i, "up");
            }
        }
    }

    /// Run the SSAO generation and blur passes.
    /// Reads the depth buffer and writes blurred AO to `resources.ssao_blur_view`.
    /// `depth_key`: whose `depth_view` is, so the bind group over it can be
    /// kept ([`DepthKey`](crate::bind_cache::DepthKey), #379, #960).
    #[allow(clippy::too_many_arguments)]
    pub fn run_ssao(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        resources: &PostProcessResources,
        config: &PostProcessConfig,
        depth_view: &wgpu::TextureView,
        depth_key: crate::bind_cache::DepthKey<'_>,
        camera: &Camera,
    ) {
        // Write SSAO uniforms
        let ssao_uniforms = SsaoUniforms {
            inv_projection: camera.inverse_projection_matrix(),
            projection: camera.projection_matrix(),
            kernel: self.ssao_kernel,
            noise_scale: crate::ssao_half::noise_scale(
                resources.width,
                resources.height,
                config.ssao_half_res,
            ),
            radius: config.ssao_radius,
            // x1 at full resolution: the bias as set, bit for bit
            bias: config.ssao_bias * crate::ssao_half::bias_scale(config.ssao_half_res),
            intensity: config.ssao_intensity,
            near: camera.near,
            far: camera.far,
            sample_count: config.ssao_samples.clamp(1, SSAO_KERNEL_SIZE as u32) as f32,
            max_distance: config.ssao_max_distance.max(0.0),
            _pad: [0.0; 3],
        };
        queue.write_buffer_counted(
            &self.ssao_uniform_buffer,
            0,
            bytemuck::cast_slice(&[ssao_uniforms]),
        );

        let uniform_bg = resources.binds.get("ssao uniform", 0, || {
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("SSAO Uniform BG"),
                layout: &self.ssao_uniform_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.ssao_uniform_buffer.as_entire_binding(),
                }],
            })
        });
        let depth_bg = resources
            .binds
            .get_over(depth_key, "ssao depth", 0, &[], || {
                device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    label: Some("SSAO Depth BG"),
                    layout: &self.ssao_depth_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(depth_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.depth_sampler),
                        },
                    ],
                })
            });
        let noise_bg = resources.binds.get("ssao noise", 0, || {
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("SSAO Noise BG"),
                layout: &self.ssao_noise_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&self.ssao_noise_texture_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.ssao_noise_sampler),
                    },
                ],
            })
        });

        // At half resolution (#1976): its own four steps, ending where the
        // blur below does
        if config.ssao_half_res {
            let groups = crate::ssao_half::SsaoGroups {
                uniform: &uniform_bg,
                depth: &depth_bg,
                noise: &noise_bg,
            };
            let inv_projection = camera.inverse_projection_matrix();
            self.run_ssao_half(queue, encoder, device, resources, groups, inv_projection);
            return;
        }

        // SSAO generation pass → writes to resources.ssao_view
        fullscreen_pass(
            encoder,
            "SSAO Generation Pass",
            &resources.ssao_view,
            Some(wgpu::Color::WHITE),
            &self.ssao_pipeline,
            &[&uniform_bg, &depth_bg, &noise_bg],
        );

        // Blur pass → reads ssao_view, writes ssao_blur_view
        if resources.binds.first_write("ssao blur") {
            let blur_uniforms = SsaoBlurUniforms {
                texel_size: [1.0 / resources.width as f32, 1.0 / resources.height as f32],
                _pad: [0.0; 2],
            };
            queue.write_buffer_counted(
                &self.ssao_blur_uniform_buffer,
                0,
                bytemuck::cast_slice(&[blur_uniforms]),
            );
        }
        let blur_uniform_bg = resources.binds.get("ssao blur uniform", 0, || {
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("SSAO Blur Uniform BG"),
                layout: &self.ssao_blur_uniform_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.ssao_blur_uniform_buffer.as_entire_binding(),
                }],
            })
        });
        let blur_texture_bg = resources.binds.get("ssao blur texture", 0, || {
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("SSAO Blur Texture BG"),
                layout: &self.ssao_blur_texture_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&resources.ssao_view),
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
            "SSAO Blur Pass",
            &resources.ssao_blur_view,
            Some(wgpu::Color::WHITE),
            &self.ssao_blur_pipeline,
            &[&blur_uniform_bg, &blur_texture_bg],
        );
    }

    /// Run the volumetric ray-march and bilateral blur passes.
    /// Reads the depth buffer and shadow maps, writes blurred god rays to
    /// `resources.volumetric_blur_view`. The bind group over `shadow` is
    /// kept over its objects themselves (#960), `depth_key` as in
    /// [`run_ssao`](Self::run_ssao).
    #[allow(clippy::too_many_arguments)]
    pub fn run_volumetric(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        resources: &PostProcessResources,
        config: &PostProcessConfig,
        depth_view: &wgpu::TextureView,
        depth_key: crate::bind_cache::DepthKey<'_>,
        camera: &Camera,
        shadow: VolumetricShadow<'_>,
        sun_shadowed: bool,
    ) {
        let half_w = (resources.width / 2).max(1);
        let half_h = (resources.height / 2).max(1);

        // Write volumetric uniforms
        let uniforms = VolumetricUniforms {
            inv_view_proj: camera.inverse_view_projection_matrix(),
            camera_pos: camera.position_array(),
            num_samples: config.volumetric_samples as f32,
            density: config.volumetric_density,
            max_distance: config.volumetric_max_distance,
            decay: config.volumetric_decay,
            near: camera.near,
            far: camera.far,
            anisotropy: config.volumetric_anisotropy.clamp(-0.95, 0.95),
            sun_shadowed: if sun_shadowed { 1.0 } else { 0.0 },
            extinction: config.volumetric_extinction.max(0.0),
        };
        queue.write_buffer_counted(
            &self.volumetric_uniform_buffer,
            0,
            bytemuck::cast_slice(&[uniforms]),
        );

        let uniform_bg = resources.binds.get("volumetric uniform", 0, || {
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("Volumetric Uniform BG"),
                layout: &self.volumetric_uniform_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.volumetric_uniform_buffer.as_entire_binding(),
                }],
            })
        });
        let depth_bg = resources
            .binds
            .get_over(depth_key, "volumetric depth", 0, &[], || {
                device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    label: Some("Volumetric Depth BG"),
                    layout: &self.volumetric_depth_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(depth_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.depth_sampler),
                        },
                    ],
                })
            });
        // Over the shadow pass's map and buffers and the lights' buffer, by
        // identity: a shadow pass made again (a resolution change) is a new
        // map, and the group follows it (#960)
        let over = [
            crate::bind_cache::Bound::Buffer(shadow.lights),
            crate::bind_cache::Bound::View(shadow.view),
            crate::bind_cache::Bound::Sampler(shadow.sampler),
            crate::bind_cache::Bound::Buffer(shadow.uniforms),
        ];
        let shadow_bg = resources
            .binds
            .get_bound("volumetric shadow", 0, &over, || {
                device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    label: Some("Volumetric Shadow BG"),
                    layout: &self.volumetric_shadow_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: shadow.lights.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(shadow.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(shadow.sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: shadow.uniforms.as_entire_binding(),
                        },
                    ],
                })
            });

        // Ray-march pass → writes to resources.volumetric_view (half-res)
        fullscreen_pass(
            encoder,
            "Volumetric Ray-March Pass",
            &resources.volumetric_view,
            Some(wgpu::Color::BLACK),
            &self.volumetric_pipeline,
            &[&uniform_bg, &depth_bg, &shadow_bg],
        );

        // Bilateral blur pass → reads volumetric_view + depth, writes volumetric_blur_view
        if resources.binds.first_write("volumetric blur") {
            let blur_uniforms = VolumetricBlurUniforms {
                texel_size: [1.0 / half_w as f32, 1.0 / half_h as f32],
                depth_threshold: 0.01,
                _pad: 0.0,
            };
            queue.write_buffer_counted(
                &self.volumetric_blur_uniform_buffer,
                0,
                bytemuck::cast_slice(&[blur_uniforms]),
            );
        }
        let blur_uniform_bg = resources.binds.get("volumetric blur uniform", 0, || {
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("Volumetric Blur Uniform BG"),
                layout: &self.volumetric_blur_uniform_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.volumetric_blur_uniform_buffer.as_entire_binding(),
                }],
            })
        });
        let blur_texture_bg =
            resources
                .binds
                .get_over(depth_key, "volumetric blur texture", 0, &[], || {
                    device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                        label: Some("Volumetric Blur Texture BG"),
                        layout: &self.volumetric_blur_texture_bgl,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(
                                    &resources.volumetric_view,
                                ),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::TextureView(depth_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: wgpu::BindingResource::Sampler(&self.depth_sampler),
                            },
                        ],
                    })
                });
        fullscreen_pass(
            encoder,
            "Volumetric Blur Pass",
            &resources.volumetric_blur_view,
            Some(wgpu::Color::BLACK),
            &self.volumetric_blur_pipeline,
            &[&blur_uniform_bg, &blur_texture_bg],
        );
    }

    /// Run the composite pass: combine HDR scene + bloom + SSAO + volumetric + fog → tonemapped sRGB surface.
    #[allow(clippy::too_many_arguments)]
    pub fn composite(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        resources: &PostProcessResources,
        config: &PostProcessConfig,
        target_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        depth_key: crate::bind_cache::DepthKey<'_>,
        camera: &Camera,
        time: f32,
        ground_fog: Option<&crate::ground_fog::GroundFogGpu>,
        scene: &crate::post_targets::PostInput<'_>,
        fog_veil: Option<&FogVeilTargets>,
        // The auto exposure meter's state, when this frame metered (#1891):
        // then it multiplies by the adapted exposure, else by `exposure`
        exposure: Option<&wgpu::Buffer>,
        timer: Option<&mut crate::gpu_timer::GpuTimer>,
        // Draws in its one scope: 1, 0 skipped, or a pass knob's repeat
        // (#1317)
        times: u32,
    ) {
        if times == 0 {
            return;
        }
        // SSAO: use blurred AO if enabled, white fallback otherwise
        let ssao_on = config.enabled && config.ssao_enabled;
        let ssao_view = if ssao_on {
            &resources.ssao_blur_view
        } else {
            &self.white_texture_view
        };

        // Volumetric: use blurred god rays if enabled, black fallback otherwise
        let volumetric_on = config.enabled && config.volumetric_enabled;
        let volumetric_view = if volumetric_on {
            &resources.volumetric_blur_view
        } else {
            &self.volumetric_black_view
        };

        // The variant: which of the chain's views it binds. The fog map is
        // a scene's, so the group is kept over the map itself (#960): a
        // scene's new map takes the old one's group's place
        let variant = u64::from(ssao_on)
            | u64::from(volumetric_on) << 1
            | u64::from(fog_veil.is_some()) << 2
            | u64::from(ground_fog.is_some()) << 3;
        let fog_map = ground_fog.map_or(&self.ground_fog_empty_view, |g| &g.view);
        let ssao_depth_bg = resources.binds.get_over(
            depth_key,
            "composite ssao+depth",
            variant,
            &[crate::bind_cache::Bound::View(fog_map)],
            || {
                device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    label: Some("Composite SSAO+Depth+Volumetric BG"),
                    layout: &self.composite_ssao_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(ssao_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(depth_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::Sampler(&self.depth_sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::TextureView(volumetric_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 6,
                            resource: wgpu::BindingResource::TextureView(fog_map),
                        },
                        // The fog veil's (#513), or 1x1 stand-ins the
                        // plain composite never reads
                        wgpu::BindGroupEntry {
                            binding: 7,
                            resource: wgpu::BindingResource::TextureView(
                                fog_veil.map_or(&self.volumetric_black_view, |v| &v.behind_view),
                            ),
                        },
                        wgpu::BindGroupEntry {
                            binding: 8,
                            resource: wgpu::BindingResource::TextureView(
                                fog_veil.map_or(&self.volumetric_black_view, |v| &v.veil_view),
                            ),
                        },
                    ],
                })
            },
        );
        let effects_on = config.enabled;
        let ground_fog = ground_fog.filter(|_| effects_on && config.ground_fog_density > 0.0);
        let falloff = config.ground_fog_falloff.max(1e-3);
        let uniforms = PostProcessUniforms {
            exposure: config.exposure,
            bloom_intensity: if effects_on && config.bloom_enabled {
                config.bloom_intensity
            } else {
                0.0
            },
            bloom_threshold: config.bloom_threshold,
            bloom_soft_threshold: config.bloom_soft_threshold,
            vignette_intensity: if effects_on && config.vignette_enabled {
                config.vignette_intensity
            } else {
                0.0
            },
            vignette_smoothness: config.vignette_smoothness,
            texel_size: [1.0 / resources.width as f32, 1.0 / resources.height as f32],
            // chromatic_aberration/radial_blur predate the effects_on gate and
            // remain ungated; desaturate follows the gated convention.
            chromatic_aberration: config.chromatic_aberration,
            radial_blur: config.radial_blur,
            desaturate: if effects_on { config.desaturate } else { 0.0 },
            grain_intensity: if effects_on { config.film_grain } else { 0.0 },
            fog_color: config.fog_color,
            fog_density: config.fog_density,
            fog_start: config.fog_start,
            fog_end: config.fog_end,
            fog_height_falloff: config.fog_height_falloff,
            fog_height_origin: config.fog_height_origin,
            camera_pos: camera.position_array(),
            fog_enabled: if effects_on && config.fog_enabled {
                1.0
            } else {
                0.0
            },
            near: camera.near,
            far: camera.far,
            fog_height_enabled: if config.fog_height_enabled { 1.0 } else { 0.0 },
            dither_intensity: if effects_on && config.dither_enabled {
                config.dither_intensity
            } else {
                0.0
            },
            inv_view_proj: camera.inverse_view_projection_matrix(),
            dof_strength: if effects_on { config.dof_strength } else { 0.0 },
            dof_focus_distance: config.dof_focus_distance,
            dof_focus_range: config.dof_focus_range.max(0.001),
            dither_style: config.dither_style as f32,
            post_time: time,
            hdr_tone: self.hdr_tone.map_or([0.0; 3], |t| t.uniforms()),
            grade_lift: config.grade_lift,
            grade_enabled: if effects_on && config.grade_active() {
                1.0
            } else {
                0.0
            },
            grade_gamma: config.grade_gamma,
            auto_exposure: if exposure.is_some() { 1.0 } else { 0.0 },
            grade_gain: config.grade_gain,
            volumetric_over_fog: if config.volumetric_over_fog { 1.0 } else { 0.0 },
            fog_tint_color: config.fog_tint_color,
            fog_tint_strength: config.fog_tint_strength.max(0.0),
            fog_tint_start: config.fog_tint_start,
            // smoothstep needs start < end
            fog_tint_end: config.fog_tint_end.max(config.fog_tint_start + 1e-3),
            fog_height_density: config.fog_height_density.max(0.0),
            _pad5: 0.0,
            ground_fog_color: config.ground_fog_color,
            ground_fog_density: config.ground_fog_density.max(0.0),
            ground_fog_origin: ground_fog.map_or([0.0; 2], |g| g.origin),
            ground_fog_size: ground_fog.map_or([1.0; 2], |g| g.size),
            ground_fog_floor_base: ground_fog.map_or(0.0, |g| g.floor_base),
            // Over the highest floor the fog has thinned to e^-7 by here
            ground_fog_ceiling: ground_fog.map_or(0.0, |g| g.floor_top + 7.0 / falloff),
            ground_fog_falloff: falloff,
            ground_fog_steps: config.ground_fog_steps.clamp(1, 64) as f32,
            ground_fog_texel: ground_fog.map_or(1.0, |g| g.texel),
            ground_fog_max_lod: ground_fog.map_or(0.0, |g| (g.mip_count - 1) as f32),
            ground_fog_enabled: if ground_fog.is_some() { 1.0 } else { 0.0 },
            _pad6: 0.0,
        };

        queue.write_buffer_counted(
            &self.composite_uniform_buffer,
            0,
            bytemuck::cast_slice(&[uniforms]),
        );

        // The meter's state, or a stand-in the composite never reads
        let exposure_state = exposure.unwrap_or(&self.exposure_unit);
        let uniform_bg = resources.binds.get_bound(
            "composite uniform",
            u64::from(exposure.is_some()),
            &[crate::bind_cache::Bound::Buffer(exposure_state)],
            || {
                device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    label: Some("Composite Uniform BG"),
                    layout: &self.composite_uniform_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.composite_uniform_buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: exposure_state.as_entire_binding(),
                        },
                    ],
                })
            },
        );

        // The scene: the HDR buffer, or the HDR styles' result (#262)
        let scene_view = scene.view;
        let scene_bg = resources.binds.get("composite scene", scene.id, || {
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("Composite Scene BG"),
                layout: &self.composite_scene_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(scene_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                    },
                ],
            })
        });

        // Use bloom mip[0] if available and bloom enabled, otherwise use black texture
        let bloom_on = config.bloom_enabled && !resources.bloom_mips.is_empty();
        let bloom_view = if bloom_on {
            &resources.bloom_mips[0].view
        } else {
            &self.black_texture_view
        };
        let bloom_bg = resources
            .binds
            .get("composite bloom", u64::from(bloom_on), || {
                device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    label: Some("Composite Bloom BG"),
                    layout: &self.composite_bloom_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(bloom_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                        },
                    ],
                })
            });

        let mut timer = timer;
        let scope = crate::gpu_labels::begin(timer.as_deref_mut(), encoder, "Composite");
        let pipeline = match (fog_veil, self.hdr_tone) {
            (_, Some(_)) => self.composite_hdr(device, fog_veil.is_some()),
            (Some(_), None) => self.composite_veiled(device),
            (None, None) => &self.composite_pipeline,
        };
        for _ in 0..times {
            fullscreen_pass(
                encoder,
                "Composite Pass",
                target_view,
                Some(wgpu::Color::BLACK),
                pipeline,
                &[&uniform_bg, &scene_bg, &bloom_bg, &ssao_depth_bg],
            );
        }
        crate::gpu_labels::end(timer, encoder, scope);
    }
}

impl PostProcessPipeline {
    /// Record the auto exposure meter for this frame over `scene` (#1891),
    /// building its pipelines and `resources`' buffers the first time, and
    /// return the state the composite reads. `dt` is the frame's step;
    /// `settle` lands on the metered exposure at once (unless a replay's
    /// state says otherwise, #1920); `frame` says whether it is captured and
    /// read back.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn meter_exposure<'r>(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        resources: &'r PostProcessResources,
        scene: &wgpu::TextureView,
        config: &PostProcessConfig,
        dt: f32,
        settle: bool,
        frame: crate::auto_exposure::MeterFrame,
    ) -> &'r wgpu::Buffer {
        let pipelines = self
            .auto_exposure
            .get_or_init(|| crate::auto_exposure::ExposurePipelines::new(device));
        let targets = resources
            .exposure
            .get_or_init(|| crate::auto_exposure::ExposureTargets::new(device));
        crate::auto_exposure::encode(
            device,
            queue,
            encoder,
            pipelines,
            targets,
            &resources.binds,
            scene,
            (resources.width, resources.height),
            &crate::auto_exposure::Metering::of(config),
            dt,
            settle,
            &self.exposure_asks,
            frame,
        );
        &targets.state
    }

    /// Bloom's threshold under auto exposure (#1919), built the first time
    /// a frame meters and blooms.
    fn bloom_exposed(&self, device: &wgpu::Device) -> &BloomExposed {
        self.bloom_exposed.get_or_init(|| {
            crate::pipeline_cache::shared(device, "post: bloom_threshold_exposed", (), || {
                let module = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Bloom Shader (exposed)"),
                    source: wgpu::ShaderSource::Wgsl(include_str!("bloom_shader.wgsl").into()),
                });
                let state_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("Bloom Exposure BGL"),
                    entries: &[wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    }],
                });
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("Bloom Exposed Pipeline Layout"),
                    bind_group_layouts: &[
                        Some(&self.bloom_uniform_bgl),
                        Some(&self.bloom_texture_bgl),
                        Some(&state_bgl),
                    ],
                    immediate_size: 0,
                });
                let pipeline =
                    device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                        label: Some("Bloom Threshold Pipeline (exposed)"),
                        layout: Some(&layout),
                        vertex: wgpu::VertexState {
                            module: &module,
                            entry_point: Some("vs_bloom"),
                            buffers: &[],
                            compilation_options: Default::default(),
                        },
                        fragment: Some(wgpu::FragmentState {
                            module: &module,
                            entry_point: Some("fs_bloom_threshold_exposed"),
                            targets: &[Some(wgpu::ColorTargetState {
                                format: HDR_FORMAT,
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
                    });
                BloomExposed {
                    pipeline,
                    state_bgl,
                }
            })
        })
    }

    /// The composite that reads the fog veil (#513), built the first time.
    fn composite_veiled(&self, device: &wgpu::Device) -> &wgpu::RenderPipeline {
        self.composite_veiled.get_or_init(|| {
            crate::pipeline_cache::shared(
                device,
                "post: composite_veiled",
                self.surface_format,
                || {
                    let module =
                        device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
                            label: Some("Composite Shader (fog veil)"),
                            source: wgpu::ShaderSource::Wgsl(COMPOSITE_VEILED_WGSL.into()),
                        });
                    composite_pipeline(
                        device,
                        "Composite Pipeline (fog veil)",
                        &module,
                        &self.composite_pipeline_layout,
                        self.surface_format,
                    )
                },
            )
        })
    }
}

impl PostProcessPipeline {
    /// The curve the composite tonemaps HDR with (#1356), or `None` for the
    /// SDR composite. Set by a window presenting HDR, whose stage is
    /// [`crate::hdr_output::STAGE_FORMAT`].
    pub fn set_hdr_tone(&mut self, tone: Option<crate::HdrTone>) {
        self.hdr_tone = tone;
    }

    /// The curve [`Self::set_hdr_tone`] set.
    pub fn hdr_tone(&self) -> Option<crate::HdrTone> {
        self.hdr_tone
    }

    /// An HDR composite (#1356), plain or veiled, built the first time.
    fn composite_hdr(&self, device: &wgpu::Device, veiled: bool) -> &wgpu::RenderPipeline {
        // DXC reads a module's label as its file name: no colon in it
        let (key, label, source) = if veiled {
            (
                "post: composite_hdr_veiled",
                "Composite Shader (HDR, fog veil)",
                COMPOSITE_HDR_VEILED_WGSL,
            )
        } else {
            (
                "post: composite_hdr",
                "Composite Shader (HDR)",
                COMPOSITE_HDR_WGSL,
            )
        };
        self.composite_hdr[usize::from(veiled)].get_or_init(|| {
            crate::pipeline_cache::shared(device, key, self.surface_format, || {
                let module = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(label),
                    source: wgpu::ShaderSource::Wgsl(source.into()),
                });
                composite_pipeline(
                    device,
                    label,
                    &module,
                    &self.composite_pipeline_layout,
                    self.surface_format,
                )
            })
        })
    }
}

/// A composite pipeline over `module`, into `format`.
fn composite_pipeline(
    device: &wgpu::Device,
    label: &str,
    module: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs_composite"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some("fs_composite"),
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

/// What the volumetric pass reads of the shadow pass and the lights.
pub struct VolumetricShadow<'a> {
    pub view: &'a wgpu::TextureView,
    pub sampler: &'a wgpu::Sampler,
    pub uniforms: &'a wgpu::Buffer,
    pub lights: &'a wgpu::Buffer,
}

/// Record one full-screen triangle into `target`, cleared to `clear` first
/// or blended over what's there, with `groups` bound in order.
pub(crate) fn fullscreen_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    target: &wgpu::TextureView,
    clear: Option<wgpu::Color>,
    pipeline: &wgpu::RenderPipeline,
    groups: &[&wgpu::BindGroup],
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    for (i, group) in groups.iter().enumerate() {
        pass.set_bind_group(i as u32, *group, &[]);
    }
    pass.draw(0..3, 0..1);
}

impl PostProcessResources {
    /// What the frame's own targets here hold, bytes (#1091): the HDR
    /// buffer, bloom's mips, SSAO's and the volumetrics' pairs, FXAA's
    /// intermediate and the fog veil. The style stages' hand-offs
    /// ([`stage`](Self::stage)) are counted with the styles' own textures,
    /// as the style chain's (`SceneRenderer::style_target_summary`).
    pub fn scene_target_bytes(&self) -> u64 {
        use crate::gpu_counts::bytes_of;
        let mut bytes = bytes_of(&self.hdr_texture)
            + bytes_of(&self.ssao_texture)
            + bytes_of(&self.ssao_blur_texture)
            + bytes_of(&self.volumetric_texture)
            + bytes_of(&self.volumetric_blur_texture);
        bytes += self
            .bloom_mips
            .iter()
            .map(|m| bytes_of(&m.texture))
            .sum::<u64>();
        if let Some(f) = &self.fxaa {
            bytes += bytes_of(&f.texture);
        }
        if let Some(v) = &self.fog_veil {
            bytes += bytes_of(&v.behind) + bytes_of(&v.veil);
        }
        if let Some(h) = self.ssao_half.get() {
            bytes += h.bytes();
        }
        bytes
    }

    /// Create HDR buffer and bloom mip chain for the given dimensions.
    /// Stylize targets are made on first use, so a style that is off
    /// allocates nothing.
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let hdr_texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("HDR Scene Texture"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            // Copied from into the fog veil's picture behind (#513)
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let hdr_view = hdr_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // Compute bloom mip count: floor(log2(min(w, h))).min(MAX_BLOOM_MIPS)
        // Minimum mip size is 8x8
        let min_dim = width.min(height).max(1);
        let max_mips = (min_dim as f32).log2().floor() as usize;
        // Subtract 3 so the smallest mip is at least 8x8 (2^3 = 8)
        let bloom_mip_count = max_mips.saturating_sub(3).min(MAX_BLOOM_MIPS);

        let mut bloom_mips = Vec::with_capacity(bloom_mip_count);
        let mut mip_w = (width / 2).max(1);
        let mut mip_h = (height / 2).max(1);

        for i in 0..bloom_mip_count {
            let texture = device.create_texture_counted(&wgpu::TextureDescriptor {
                label: Some(&format!("Bloom Mip {}", i)),
                size: wgpu::Extent3d {
                    width: mip_w,
                    height: mip_h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: HDR_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    // Copied out by a frame capture (#1085)
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

            bloom_mips.push(BloomMip {
                texture,
                view,
                width: mip_w,
                height: mip_h,
            });

            mip_w = (mip_w / 2).max(1);
            mip_h = (mip_h / 2).max(1);
        }

        // SSAO textures (full resolution, R8Unorm)
        let ssao_texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("SSAO Texture"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SSAO_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                // Copied out by a frame capture (#1085)
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let ssao_view = ssao_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let ssao_blur_texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("SSAO Blur Texture"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SSAO_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                // Copied out by a frame capture (#1085)
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let ssao_blur_view = ssao_blur_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // Volumetric textures (half resolution, Rgba16Float)
        let half_w = (width / 2).max(1);
        let half_h = (height / 2).max(1);

        let volumetric_texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("Volumetric Texture"),
            size: wgpu::Extent3d {
                width: half_w,
                height: half_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                // Copied out by a frame capture (#1085)
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let volumetric_view =
            volumetric_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let volumetric_blur_texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("Volumetric Blur Texture"),
            size: wgpu::Extent3d {
                width: half_w,
                height: half_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                // Copied out by a frame capture (#1085)
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let volumetric_blur_view =
            volumetric_blur_texture.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            hdr_texture,
            hdr_view,
            width,
            height,
            bloom_mips,
            bloom_mip_count,
            ssao_texture,
            ssao_view,
            ssao_blur_texture,
            ssao_blur_view,
            volumetric_texture,
            volumetric_view,
            volumetric_blur_texture,
            volumetric_blur_view,
            stage: Default::default(),
            // FXAA intermediate is allocated on demand (ADR 0050)
            fxaa: None,
            fog_veil: None,
            binds: Default::default(),
            exposure: std::sync::OnceLock::new(),
            exposure_settle: Default::default(),
            ssao_half: std::sync::OnceLock::new(),
        }
    }
}

/// Deterministic xorshift32 RNG for kernel/noise generation (no rand crate dependency).
fn xorshift32(state: &mut u32) -> u32 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    x
}

/// Generate a random f32 in [0, 1) from xorshift32.
fn xorshift_f32(state: &mut u32) -> f32 {
    (xorshift32(state) & 0x00FF_FFFF) as f32 / 16_777_216.0
}

/// Generate 64-sample hemisphere kernel for SSAO.
/// Samples are in tangent space (z-up hemisphere) with positions weighted
/// toward the center for better quality at close range.
fn generate_ssao_kernel() -> [[f32; 4]; SSAO_KERNEL_SIZE] {
    let mut kernel = [[0.0f32; 4]; SSAO_KERNEL_SIZE];
    let mut rng_state: u32 = 0xDEAD_BEEF;

    for (i, sample) in kernel.iter_mut().enumerate() {
        // Random direction in tangent-space hemisphere
        let x = xorshift_f32(&mut rng_state) * 2.0 - 1.0;
        let y = xorshift_f32(&mut rng_state) * 2.0 - 1.0;
        let z = xorshift_f32(&mut rng_state); // z in [0, 1) — hemisphere

        // Normalize
        let len = (x * x + y * y + z * z).sqrt().max(0.0001);
        let (nx, ny, nz) = (x / len, y / len, z / len);

        // Scale: accelerating interpolation (more samples closer to the surface)
        let scale = i as f32 / SSAO_KERNEL_SIZE as f32;
        let scale = 0.1 + scale * scale * 0.9; // lerp(0.1, 1.0, scale^2)
        let r = xorshift_f32(&mut rng_state) * scale;

        sample[0] = nx * r;
        sample[1] = ny * r;
        sample[2] = nz * r;
        sample[3] = 0.0; // padding for vec4 alignment
    }

    kernel
}

/// Generate 4x4 noise texture data (64 bytes RGBA8).
/// Each pixel is a random rotation vector in tangent space (XY), with Z=0 and A=255.
fn generate_ssao_noise() -> [u8; 64] {
    let mut data = [0u8; 64];
    let mut rng_state: u32 = 0xCAFE_BABE;

    for i in 0..16 {
        // Random rotation vector in tangent plane
        let x = xorshift_f32(&mut rng_state) * 2.0 - 1.0;
        let y = xorshift_f32(&mut rng_state) * 2.0 - 1.0;
        // Encode [-1,1] → [0,255]
        data[i * 4] = ((x * 0.5 + 0.5) * 255.0) as u8;
        data[i * 4 + 1] = ((y * 0.5 + 0.5) * 255.0) as u8;
        data[i * 4 + 2] = 0; // Z = 0 (tangent plane rotation only)
        data[i * 4 + 3] = 255; // Alpha = 1.0
    }

    data
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Rust uniform struct must byte-match the WGSL PostProcessUniforms
    /// in composite_shader.wgsl. Layout: 12 scalars + texel_size vec2 +
    /// fog block (through dither_intensity) = 112 bytes, inv_view_proj mat4
    /// at 112..176, DoF row (strength/focus/range/pad) at 176..192, the
    /// post time row (time + 3 pads; the render modes' rows until #746) at
    /// 192..208, grade rows (lift+enabled / gamma+pad / gain+pad)
    /// at 208..256 (ADR 0050; grain_intensity reused the former _pad @44),
    /// fog rows (tint color+strength / tint start+end+height density+pad)
    /// at 256..288 (ADR 0101), ground fog rows (color+density / origin+size
    /// / floor base, ceiling, falloff, steps / texel, max lod, enabled, pad)
    /// at 288..352 (ADR 0106).
    #[test]
    fn composite_uniforms_match_wgsl_layout() {
        assert_eq!(std::mem::size_of::<PostProcessUniforms>(), 352);
        assert_eq!(std::mem::size_of::<PostProcessUniforms>() % 16, 0);
    }

    /// `height_fog_depth` in composite_shader.wgsl, line for line.
    fn height_fog_depth(c: &PostProcessConfig, eye: [f32; 3], p: [f32; 3]) -> f32 {
        let dist = (0..3).map(|i| (p[i] - eye[i]).powi(2)).sum::<f32>().sqrt();
        let k = c.fog_height_falloff.max(1e-5);
        let at_eye = c.fog_height_density * (-k * (eye[1] - c.fog_height_origin)).min(30.0).exp();
        let x = (k * (p[1] - eye[1])).max(-30.0);
        let share = if x.abs() > 1e-3 {
            (1.0 - (-x).exp()) / x
        } else {
            1.0 - 0.5 * x
        };
        at_eye * dist * share
    }

    /// The closed form is the density integrated along the ray (ADR 0101):
    /// level, climbing, falling and close to level.
    #[test]
    fn height_fog_is_its_density_along_the_ray() {
        let c = PostProcessConfig {
            fog_height_density: 0.02,
            fog_height_falloff: 0.15,
            fog_height_origin: 1.0,
            ..PostProcessConfig::default()
        };
        let eye = [0.0, 6.0, 0.0];
        let ends: [[f32; 3]; 4] = [
            [300.0, 6.0, 0.0],
            [80.0, 40.0, 30.0],
            [50.0, -3.0, -20.0],
            [200.0, 6.004, 0.0],
        ];
        for p in ends {
            let steps = 20_000;
            let dist = (0..3).map(|i| (p[i] - eye[i]).powi(2)).sum::<f32>().sqrt();
            let density: f32 = (0..steps)
                .map(|s| {
                    let t = (s as f32 + 0.5) / steps as f32;
                    let y = eye[1] + (p[1] - eye[1]) * t;
                    (-c.fog_height_falloff * (y - c.fog_height_origin)).exp()
                })
                .sum::<f32>()
                / steps as f32;
            let numeric = c.fog_height_density * density * dist;
            let closed = height_fog_depth(&c, eye, p);
            assert!(
                (closed - numeric).abs() < 1e-3 * numeric,
                "{p:?}: {closed} vs {numeric}"
            );
        }
        // Thicker toward the origin: the same ray, low and high.
        let low = height_fog_depth(&c, [0.0, 1.5, 0.0], [100.0, 1.5, 0.0]);
        let high = height_fog_depth(&c, [0.0, 30.0, 0.0], [100.0, 30.0, 0.0]);
        assert!(low > 10.0 * high, "{low} vs {high}");
        // Off by default: a scene that only turned height fog on adds
        // nothing, and there's no tint.
        let off = PostProcessConfig {
            fog_height_falloff: 0.15,
            ..PostProcessConfig::default()
        };
        assert_eq!(height_fog_depth(&off, eye, [300.0, 0.0, 0.0]), 0.0);
        assert_eq!(off.fog_tint_strength, 0.0);
    }
}
