//! HDR output (#1356): a window presenting the HDR chain to an HDR display
//! through wgpu 30's surface color spaces.
//!
//! Off, the window is what it always was: an sRGB swapchain the composite
//! tonemaps into, the HUD drawn into a plain view of the same image.
//!
//! On, and when the surface offers an HDR space and the display says HDR is
//! on ([`choose_output`]), the frame goes through two textures of the
//! window's size before the swapchain:
//!
//! - the **stage** ([`STAGE_FORMAT`], linear, 1.0 = SDR white), which every
//!   scene pass draws into in place of the swapchain. The composite
//!   tonemaps with [`HdrTone`]: ACES below the knee, then a shoulder up to
//!   the display's headroom, so highlights go past white;
//! - the **overlay** ([`OVERLAY_FORMAT`], cleared transparent each frame),
//!   which egui and the HUD draw into as they draw into the plain view
//!   today, gamma-encoded and blended in display space.
//!
//! The output pass ([`HdrOutput::encode`]) lays the overlay over the stage
//! in display space, exactly as egui blends over an SDR frame, so the HUD
//! sits at SDR reference white; then it scales to the display's paper
//! white and encodes for the chosen color space.

use crate::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use crate::TrustedShader;

/// The scene passes' target in a window presenting HDR: linear, 1.0 = SDR
/// white, highlights above it.
pub const STAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The HUD's target in a window presenting HDR: egui writes gamma-encoded
/// colour into a plain 8-bit target, as it does over an SDR frame.
pub const OVERLAY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Where the HDR curve leaves ACES: every value ACES maps below this is
/// the SDR picture unchanged.
pub const KNEE: f32 = 0.6;
/// The headroom assumed when the display reports none (the web, Vulkan
/// off Windows), or reports 1 under `force`.
pub const UNKNOWN_HEADROOM: f32 = 2.0;
/// The most headroom tonemapped to: past this the shoulder is flat anyway.
pub const MAX_HEADROOM: f32 = 64.0;
/// scRGB's 1.0, in nits (wgpu's HDR example, DXGI).
pub const SCRGB_UNIT_NITS: f32 = 80.0;
/// SDR reference white for PQ when the display doesn't report its own
/// (ITU-R BT.2408).
pub const PQ_REFERENCE_WHITE_NITS: f32 = 203.0;

/// The words `--hdr-output` and `FLINT_HDR_OUTPUT` take.
pub const HDR_WORDS: [&str; 5] = ["0", "off", "1", "on", "force"];

/// What a window asked for (`--hdr-output`, `FLINT_HDR_OUTPUT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HdrWish {
    /// The sRGB swapchain, as before #1356.
    #[default]
    Off,
    /// HDR when the surface offers it and the display says HDR is on.
    On,
    /// HDR whenever the surface offers it, whatever the display says: for
    /// trying the chain on an SDR display, whose compositor clips it.
    Force,
}

impl HdrWish {
    /// Read one of [`HDR_WORDS`], any case.
    pub fn parse(word: &str) -> Option<Self> {
        match word.trim().to_ascii_lowercase().as_str() {
            "0" | "off" => Some(Self::Off),
            "1" | "on" => Some(Self::On),
            "force" => Some(Self::Force),
            _ => None,
        }
    }

    /// `FLINT_HDR_OUTPUT`, the flag's alias: `None` unset (or a value it
    /// refuses, which it says once).
    pub fn from_env() -> Option<Self> {
        flint_core::env::HDR_OUTPUT.choice().and_then(Self::parse)
    }

    /// The word for it, as `--perf` names it.
    pub fn word(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Force => "force",
        }
    }
}

/// The composite's HDR tone curve: ACES up to [`KNEE`], then a Reinhard
/// shoulder that leaves it at the same value and slope and rises towards
/// `headroom` (in SDR whites). `aces_hdr` in `composite_shader.wgsl` is the
/// GPU's copy; [`Self::map`] is this one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HdrTone {
    /// The display's peak over SDR white, at least 1.
    pub headroom: f32,
    /// The input ACES maps to [`KNEE`].
    pub knee_x: f32,
    /// ACES's slope there.
    pub knee_slope: f32,
}

/// ACES filmic (Narkowicz 2015), `tonemap.wgsl`'s curve.
pub fn aces(x: f32) -> f32 {
    let (a, b, c, d, e) = (2.51, 0.03, 2.43, 0.59, 0.14);
    ((x * (a * x + b)) / (x * (c * x + d) + e)).clamp(0.0, 1.0)
}

impl HdrTone {
    /// The curve for a display `headroom` SDR whites bright at its peak
    /// (clamped to 1..=[`MAX_HEADROOM`]).
    pub fn new(headroom: f32) -> Self {
        let headroom = if headroom.is_finite() {
            headroom.clamp(1.0, MAX_HEADROOM)
        } else {
            UNKNOWN_HEADROOM
        };
        let (a, b, c, d, e) = (2.51f64, 0.03, 2.43, 0.59, 0.14);
        let k = KNEE as f64;
        // x(ax + b) = k(x(cx + d) + e), solved for x
        let (qa, qb, qc) = (a - k * c, b - k * d, -k * e);
        let x = (-qb + (qb * qb - 4.0 * qa * qc).sqrt()) / (2.0 * qa);
        let (n, m) = (x * (a * x + b), x * (c * x + d) + e);
        let slope = ((2.0 * a * x + b) * m - n * (2.0 * c * x + d)) / (m * m);
        Self {
            headroom,
            knee_x: x as f32,
            knee_slope: slope as f32,
        }
    }

    /// The curve at `x` (exposed linear light), in SDR whites.
    pub fn map(&self, x: f32) -> f32 {
        if x <= self.knee_x {
            return aces(x);
        }
        let knee = aces(self.knee_x);
        let span = (self.headroom - knee).max(1e-3);
        let t = self.knee_slope * (x - self.knee_x) / span;
        knee + span * t / (1.0 + t)
    }

    /// The composite's three uniforms: headroom, knee x, knee slope.
    pub fn uniforms(&self) -> [f32; 3] {
        [self.headroom, self.knee_x, self.knee_slope]
    }
}

/// What the output pass writes for the chosen color space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    /// scRGB: linear BT.709, 1.0 = 80 nits.
    ScRgb,
    /// HDR10: BT.2020 primaries, PQ over 0..10,000 nits.
    Pq,
    /// Extended sRGB (a browser's HDR canvas): the sRGB curve past 1.0,
    /// 1.0 = SDR white.
    ExtendedSrgb,
}

impl Encoding {
    fn mode(self) -> u32 {
        match self {
            Self::ScRgb => 0,
            Self::Pq => 1,
            Self::ExtendedSrgb => 2,
        }
    }
}

/// The HDR half of a window's [`OutputChoice`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HdrSpec {
    pub encoding: Encoding,
    pub tone: HdrTone,
    /// SDR white in nits, when the display says (Windows).
    pub sdr_white_nits: Option<f32>,
}

impl HdrSpec {
    /// The output pass's multiplier: scRGB's units per SDR white, PQ's
    /// nits per SDR white, 1 for extended sRGB.
    pub fn scale(&self) -> f32 {
        match self.encoding {
            Encoding::ScRgb => self.sdr_white_nits.map_or(1.0, |n| n / SCRGB_UNIT_NITS),
            Encoding::Pq => self.sdr_white_nits.unwrap_or(PQ_REFERENCE_WHITE_NITS),
            Encoding::ExtendedSrgb => 1.0,
        }
    }
}

/// How a window's swapchain is configured, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputChoice {
    pub format: wgpu::TextureFormat,
    pub color_space: wgpu::SurfaceColorSpace,
    /// `None`: SDR, the swapchain as before #1356.
    pub hdr: Option<HdrSpec>,
    /// Why this one: what `--perf` and the log say.
    pub reason: String,
}

impl OutputChoice {
    /// The SDR swapchain in `format`, for `reason`.
    pub fn sdr(format: wgpu::TextureFormat, reason: impl Into<String>) -> Self {
        Self {
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            hdr: None,
            reason: reason.into(),
        }
    }

    /// One line: the space, format and headroom, then why.
    pub fn summary(&self) -> String {
        match &self.hdr {
            None => format!("SDR sRGB ({:?}): {}", self.format, self.reason),
            Some(hdr) => {
                let name = match hdr.encoding {
                    Encoding::ScRgb => "HDR scRGB",
                    Encoding::Pq => "HDR10 PQ",
                    Encoding::ExtendedSrgb => "HDR extended sRGB",
                };
                let white = hdr
                    .sdr_white_nits
                    .map_or(String::new(), |n| format!(", SDR white {n:.0} nits"));
                format!(
                    "{name} ({:?}, {:?}), headroom {:.1}x{white}: {}",
                    self.color_space, self.format, hdr.tone.headroom, self.reason
                )
            }
        }
    }
}

/// The HDR spaces Flint draws in, best first: scRGB takes the linear stage
/// as it is; PQ needs a gamut change and 10 bits; extended sRGB is a
/// browser's HDR canvas.
const PREFERENCES: [(wgpu::SurfaceColorSpace, wgpu::TextureFormat, Encoding); 3] = [
    (
        wgpu::SurfaceColorSpace::ExtendedSrgbLinear,
        wgpu::TextureFormat::Rgba16Float,
        Encoding::ScRgb,
    ),
    (
        wgpu::SurfaceColorSpace::Bt2100Pq,
        wgpu::TextureFormat::Rgb10a2Unorm,
        Encoding::Pq,
    ),
    (
        wgpu::SurfaceColorSpace::ExtendedSrgb,
        wgpu::TextureFormat::Rgba16Float,
        Encoding::ExtendedSrgb,
    ),
];

/// The swapchain for a window that asked for `wish`, on a surface with
/// `formats` (`SurfaceCapabilities::format_capabilities`) showing a display
/// that reports `info`. `sdr_format` is the swapchain without HDR.
///
/// HDR needs both: an HDR space the surface takes (DX12 offers scRGB and
/// PQ whether or not Windows is in HDR) and a display that says HDR is on.
/// `display_hdr_info` is advisory and `None` means it can't tell, so
/// `On` wants a yes: `high_dynamic_range`, or headroom over 1.
pub fn choose_output(
    wish: HdrWish,
    formats: &[wgpu::SurfaceFormatCapabilities],
    info: &wgpu::DisplayHdrInfo,
    sdr_format: wgpu::TextureFormat,
) -> OutputChoice {
    if wish == HdrWish::Off {
        return OutputChoice::sdr(sdr_format, "HDR output is off (--hdr-output on)");
    }
    let reported = info.tone_map_headroom();
    let hdr_flag = info.coarse.and_then(|c| c.high_dynamic_range);
    let display_on = hdr_flag == Some(true) || reported.is_some_and(|h| h > 1.0 + 1e-3);
    if wish == HdrWish::On && !display_on {
        let why = match (hdr_flag, reported) {
            (Some(false), _) | (_, Some(_)) => {
                "the display is in SDR (turn HDR on in the system's display settings)"
            }
            _ => "the display doesn't say it is in HDR (--hdr-output force tries anyway)",
        };
        return OutputChoice::sdr(sdr_format, why);
    }
    let offers = |space: wgpu::SurfaceColorSpace, format| {
        space.to_color_spaces().is_some_and(|flag| {
            formats
                .iter()
                .any(|f| f.format == format && f.color_spaces.contains(flag))
        })
    };
    let Some(&(color_space, format, encoding)) = PREFERENCES
        .iter()
        .find(|(space, format, _)| offers(*space, *format))
    else {
        return OutputChoice::sdr(
            sdr_format,
            "the surface offers no HDR color space (scRGB, PQ or extended sRGB)",
        );
    };
    let (headroom, said) = match reported.filter(|h| *h > 1.0 + 1e-3) {
        Some(h) => (h, format!("the display reports {h:.1}x headroom")),
        None => (
            UNKNOWN_HEADROOM,
            format!("the display reports no headroom, {UNKNOWN_HEADROOM:.1}x assumed"),
        ),
    };
    let asked = if wish == HdrWish::Force && !display_on {
        "forced on an SDR display; "
    } else {
        ""
    };
    OutputChoice {
        format,
        color_space,
        hdr: Some(HdrSpec {
            encoding,
            tone: HdrTone::new(headroom),
            sdr_white_nits: info
                .luminance
                .and_then(|l| l.sdr_white_nits)
                .filter(|n| n.is_finite() && *n > 0.0),
        }),
        reason: format!("{asked}{said}"),
    }
}

/// The output pass's source.
pub const OUTPUT_WGSL: &str = include_str!("hdr_output.wgsl");

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct OutputUniforms {
    mode: u32,
    scale: f32,
    _pad: [f32; 2],
}

/// A window's HDR stage, HUD overlay and output pass (see the module).
pub struct HdrOutput {
    pub spec: HdrSpec,
    /// The swapchain's format, the output pass's target.
    pub surface_format: wgpu::TextureFormat,
    stage: wgpu::Texture,
    stage_view: wgpu::TextureView,
    overlay_view: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    uniforms: CountedBuffer,
    group: wgpu::BindGroup,
}

impl HdrOutput {
    /// The stage, overlay and pass for a `width` x `height` swapchain in
    /// `surface_format`.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        spec: HdrSpec,
        surface_format: wgpu::TextureFormat,
        (width, height): (u32, u32),
    ) -> Self {
        let module = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("HDR Output Shader"),
            source: wgpu::ShaderSource::Wgsl(OUTPUT_WGSL.into()),
        });
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("HDR Output BGL"),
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
                texture_entry(1),
                texture_entry(2),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("HDR Output Layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
            label: Some("HDR Output Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_output"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_output"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let uniforms = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("HDR Output Uniforms"),
            size: std::mem::size_of::<OutputUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer_counted(
            &uniforms,
            0,
            bytemuck::bytes_of(&OutputUniforms {
                mode: spec.encoding.mode(),
                scale: spec.scale(),
                _pad: [0.0; 2],
            }),
        );
        let (stage, stage_view, overlay_view, group) =
            Self::targets(device, &layout, &uniforms, width, height);
        Self {
            spec,
            surface_format,
            stage,
            stage_view,
            overlay_view,
            pipeline,
            layout,
            uniforms,
            group,
        }
    }

    fn targets(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniforms: &wgpu::Buffer,
        width: u32,
        height: u32,
    ) -> (
        wgpu::Texture,
        wgpu::TextureView,
        wgpu::TextureView,
        wgpu::BindGroup,
    ) {
        let texture = |label, format| {
            device.create_texture_counted(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: width.max(1),
                    height: height.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                // COPY_SRC / COPY_DST: a test writes and reads them
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let stage = texture("HDR Stage", STAGE_FORMAT);
        let overlay = texture("HDR HUD Overlay", OVERLAY_FORMAT);
        let stage_view = stage.create_view(&Default::default());
        let overlay_view = overlay.create_view(&Default::default());
        let group = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            label: Some("HDR Output BG"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&stage_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&overlay_view),
                },
            ],
        });
        (stage, stage_view, overlay_view, group)
    }

    /// The stage and overlay made again at the swapchain's new size.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let (stage, stage_view, overlay_view, group) =
            Self::targets(device, &self.layout, &self.uniforms, width, height);
        self.stage = stage;
        self.stage_view = stage_view;
        self.overlay_view = overlay_view;
        self.group = group;
    }

    /// The texture the scene passes draw into.
    pub fn stage(&self) -> &wgpu::Texture {
        &self.stage
    }

    /// Its view.
    pub fn stage_view(&self) -> &wgpu::TextureView {
        &self.stage_view
    }

    /// The view the HUD draws into.
    pub fn overlay_view(&self) -> &wgpu::TextureView {
        &self.overlay_view
    }

    /// Its texture.
    pub fn overlay(&self) -> &wgpu::Texture {
        self.overlay_view.texture()
    }

    /// The output pass into `target` (the swapchain image's view, in
    /// [`Self::surface_format`]), then the overlay cleared for the next
    /// frame's HUD.
    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        crate::postprocess::fullscreen_pass(
            encoder,
            "HDR Output Pass",
            target,
            Some(wgpu::Color::BLACK),
            &self.pipeline,
            &[&self.group],
        );
        // The HUD of the next frame starts from nothing
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("HDR HUD Overlay Clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.overlay_view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::SurfaceColorSpaces as Spaces;
    use wgpu::TextureFormat as F;

    fn caps(rows: &[(F, Spaces)]) -> Vec<wgpu::SurfaceFormatCapabilities> {
        rows.iter()
            .map(|&(format, color_spaces)| wgpu::SurfaceFormatCapabilities {
                format,
                color_spaces,
            })
            .collect()
    }

    /// DX12's list (wgpu-hal 30 `dx12/adapter.rs`): scRGB and PQ whether
    /// or not Windows is in HDR.
    fn dx12() -> Vec<wgpu::SurfaceFormatCapabilities> {
        caps(&[
            (F::Bgra8UnormSrgb, Spaces::SRGB),
            (F::Bgra8Unorm, Spaces::SRGB),
            (F::Rgb10a2Unorm, Spaces::SRGB | Spaces::BT2100_PQ),
            (F::Rgba16Float, Spaces::EXTENDED_SRGB_LINEAR),
        ])
    }

    fn display(hdr: Option<bool>, max: Option<f32>, white: Option<f32>) -> wgpu::DisplayHdrInfo {
        wgpu::DisplayHdrInfo {
            luminance: Some(wgpu::DisplayLuminance {
                max_nits: max,
                max_full_frame_nits: max,
                min_nits: Some(0.0),
                sdr_white_nits: white,
            }),
            coarse: Some(wgpu::DisplayCoarseRange {
                high_dynamic_range: hdr,
                gamut: None,
            }),
            ..Default::default()
        }
    }

    const SDR: F = F::Bgra8UnormSrgb;

    #[test]
    fn off_is_the_srgb_swapchain_as_before() {
        let c = choose_output(
            HdrWish::Off,
            &dx12(),
            &display(Some(true), Some(1000.0), Some(250.0)),
            SDR,
        );
        assert_eq!(
            (c.format, c.color_space, c.hdr),
            (SDR, wgpu::SurfaceColorSpace::Auto, None)
        );
        assert!(c.summary().starts_with("SDR sRGB"), "{}", c.summary());
    }

    #[test]
    fn an_hdr_display_on_dx12_gets_scrgb_at_its_headroom() {
        let c = choose_output(
            HdrWish::On,
            &dx12(),
            &display(Some(true), Some(1000.0), Some(250.0)),
            SDR,
        );
        assert_eq!(c.format, F::Rgba16Float);
        assert_eq!(c.color_space, wgpu::SurfaceColorSpace::ExtendedSrgbLinear);
        let hdr = c.hdr.unwrap();
        assert_eq!(hdr.encoding, Encoding::ScRgb);
        assert!((hdr.tone.headroom - 4.0).abs() < 1e-5);
        // SDR white at 250 nits is scRGB 3.125
        assert!((hdr.scale() - 250.0 / 80.0).abs() < 1e-5);
        assert!(c.summary().contains("headroom 4.0x"), "{}", c.summary());
    }

    #[test]
    fn an_sdr_display_stays_sdr_and_says_why() {
        // Windows with HDR off: DX12 still offers both spaces
        let c = choose_output(
            HdrWish::On,
            &dx12(),
            &display(Some(false), Some(300.0), Some(80.0)),
            SDR,
        );
        assert_eq!(c.hdr, None);
        assert_eq!(c.format, SDR);
        assert!(c.reason.contains("display is in SDR"), "{}", c.reason);
        // A display that says nothing isn't taken as HDR
        let c = choose_output(HdrWish::On, &dx12(), &wgpu::DisplayHdrInfo::default(), SDR);
        assert_eq!(c.hdr, None);
        assert!(c.reason.contains("force"), "{}", c.reason);
    }

    #[test]
    fn force_runs_the_chain_on_an_sdr_display() {
        let c = choose_output(
            HdrWish::Force,
            &dx12(),
            &display(Some(false), Some(300.0), Some(80.0)),
            SDR,
        );
        let hdr = c.hdr.expect("forced");
        assert_eq!(hdr.tone.headroom, UNKNOWN_HEADROOM);
        assert!(
            c.reason.starts_with("forced on an SDR display"),
            "{}",
            c.reason
        );
    }

    #[test]
    fn pq_when_scrgb_isnt_offered_and_extended_srgb_on_the_web() {
        let vulkan_pq = caps(&[(SDR, Spaces::SRGB), (F::Rgb10a2Unorm, Spaces::BT2100_PQ)]);
        let c = choose_output(
            HdrWish::On,
            &vulkan_pq,
            &display(Some(true), Some(600.0), None),
            SDR,
        );
        assert_eq!(c.color_space, wgpu::SurfaceColorSpace::Bt2100Pq);
        let hdr = c.hdr.unwrap();
        assert_eq!(hdr.scale(), PQ_REFERENCE_WHITE_NITS);
        // Chrome: an rgba16float canvas with extended tone mapping, and only
        // the coarse bucket, so the headroom is assumed
        let chrome = caps(&[
            (F::Bgra8Unorm, Spaces::SRGB | Spaces::DISPLAY_P3),
            (F::Rgba16Float, Spaces::SRGB | Spaces::EXTENDED_SRGB),
        ]);
        let web = wgpu::DisplayHdrInfo {
            coarse: Some(wgpu::DisplayCoarseRange {
                high_dynamic_range: Some(true),
                gamut: None,
            }),
            ..Default::default()
        };
        let c = choose_output(HdrWish::On, &chrome, &web, F::Bgra8Unorm);
        assert_eq!(c.color_space, wgpu::SurfaceColorSpace::ExtendedSrgb);
        assert_eq!(c.hdr.unwrap().tone.headroom, UNKNOWN_HEADROOM);
        assert!(c.reason.contains("assumed"), "{}", c.reason);
        // Firefox refuses the float canvas: SDR, with the reason
        let firefox = caps(&[(F::Bgra8Unorm, Spaces::SRGB)]);
        let c = choose_output(HdrWish::On, &firefox, &web, F::Bgra8Unorm);
        assert_eq!(c.hdr, None);
        assert!(c.reason.contains("no HDR color space"), "{}", c.reason);
    }

    #[test]
    fn the_curve_is_aces_below_the_knee_and_rises_to_the_headroom() {
        let tone = HdrTone::new(4.0);
        assert!((aces(tone.knee_x) - KNEE).abs() < 1e-5);
        // Mid grey and everything under the knee: the SDR picture
        for x in [0.0, 0.05, 0.18, 0.3, tone.knee_x] {
            assert_eq!(tone.map(x), aces(x), "{x}");
        }
        // Continuous in value and slope at the knee
        let h = 1e-3;
        let left = (aces(tone.knee_x) - aces(tone.knee_x - h)) / h;
        let right = (tone.map(tone.knee_x + h) - tone.map(tone.knee_x)) / h;
        assert!((left - right).abs() < 0.01, "{left} vs {right}");
        // Rising, past SDR white, never past the headroom
        let mut last = 0.0;
        for x in [0.5, 1.0, 2.0, 4.0, 16.0, 256.0, 1e6] {
            let y = tone.map(x);
            assert!(y > last && y < 4.0, "{x}: {y}");
            last = y;
        }
        assert!(tone.map(4.0) > 2.0);
        // A headroom of 1 never goes past white
        assert!(HdrTone::new(1.0).map(1e6) <= 1.0);
        assert_eq!(HdrTone::new(f32::NAN).headroom, UNKNOWN_HEADROOM);
        assert_eq!(HdrTone::new(1e9).headroom, MAX_HEADROOM);
    }

    #[test]
    fn the_flag_takes_its_words() {
        assert_eq!(HDR_WORDS, flint_core::env::HDR_OUTPUT_WORDS);
        for word in HDR_WORDS {
            assert!(HdrWish::parse(word).is_some(), "{word}");
            assert!(flint_core::env::HDR_OUTPUT.parse(word).is_ok(), "{word}");
        }
        assert_eq!(HdrWish::parse("ON"), Some(HdrWish::On));
        assert_eq!(HdrWish::parse("Force"), Some(HdrWish::Force));
        assert_eq!(HdrWish::parse("hdr"), None);
    }

    #[test]
    fn output_shader_parses_and_validates() {
        let module = naga::front::wgsl::parse_str(OUTPUT_WGSL).expect("hdr_output.wgsl parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::default(),
        )
        .validate(&module)
        .expect("hdr_output.wgsl validates");
    }
}
