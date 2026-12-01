//! The contour style (#214, a registered style since #599, the contour
//! package's since #1916): ink lines, found in screen space, that can boil.
//!
//! One full-screen draw at the HDR stage, reading depth and whatever the
//! scene colour is by then, so it inks over the Kuwahara paint and never
//! smears it: registered after every other built-in, it is the last HDR
//! style unless a table's `order` moves it. Its cost doesn't grow with the
//! scene, and nothing is allocated, compiled or run until a scene turns it
//! on. Settings are `[post_process.styles.contour]` (`width`, `threshold`,
//! `strength`, `luma`, `color`, `fade`, `boil`); a scene's older
//! `contour_enabled`, `contour_width`... keys fold into that table when it
//! loads: they are this descriptor's `legacy_keys`, which a registry hands
//! the scene reader (`flint_scene::fold_legacy_style_keys`, ADR 0143
//! decision 4).
//!
//! Lines come from breaks in depth (the shared edges' steps since #743,
//! the frame's [`edges`], which leave out a plane seen edge-on, so flat ground
//! draws none) and in luminance. In a scene with a `[wooze]`
//! field, `boil` re-decides on each drawing of the field where a line runs,
//! how wide it is and how hard the pen pressed; at 0 none of that runs.
//! Its `boil` is the shading boil's ink (`ShadingBoil::Ink`), which the
//! kernel's boil amounts, a wooze preset's `[boil]` and living's tuning
//! read and write through the registry.
//!
//! A style in a package of its own (#1916, ADR 0143): its shader is the
//! frame's public prelude (the colour helpers, the noise and the shared
//! edges' readers) and its own `contour.wgsl` ([`Wgsl::compose`]), the
//! edges it reads are the frame's, bound through the frame's image entry,
//! and its chain place is the index it had as a built-in ([`ORDER`]).

use bytemuck::{Pod, Zeroable};
use flint_render::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use flint_render::postprocess::{PostProcessConfig, HDR_FORMAT};
use flint_render::stylize::kit::{self, Wgsl};
use flint_render::stylize::prelude::{self, Piece};
use flint_render::stylize::{
    edges, images, ShadingBoil, StyleDescriptor, StyleDevice, StyleFrame, StyleInput, StyleNeed,
    StyleParam, StylePass, StyleStage,
};

/// The package's name, as its manifest's `[package] name`: the style's
/// own.
pub const PACKAGE_NAME: &str = "contour";

/// Its own WGSL: the ink pass, after the prelude's pieces.
const OWN: Piece = Piece::own(PACKAGE_NAME, "contour.wgsl", include_str!("contour.wgsl"));

/// Where it ran in the HDR chain as a built-in: registration index 9, last
/// of the built-ins, so the ink goes over Kuwahara's paint (#599). A
/// scene's `order` counts against these (ADR 0143 decision 4).
pub const ORDER: f32 = 9.0;

/// Its old flat `[post_process]` keys (#214, folded into its table since
/// #599): each the flat key and its key in `[post_process.styles.contour]`.
/// The package's schema declares the same eight
/// (`packages/contour/schemas/scene/post_process.toml`).
pub const LEGACY_KEYS: &[(&str, &str)] = &[
    ("contour_enabled", "enabled"),
    ("contour_width", "width"),
    ("contour_threshold", "threshold"),
    ("contour_strength", "strength"),
    ("contour_luma", "luma"),
    ("contour_color", "color"),
    ("contour_fade", "fade"),
    ("contour_boil", "boil"),
];

/// The contour style.
pub static STYLE: StyleDescriptor = StyleDescriptor::new(
    "contour",
    "Contour",
    StyleStage::Hdr,
    create,
)
.params(&[
    StyleParam::new("width", 1.25, 0.25..=5.0)
        .label("Width (px)")
        .help("Half a line's width, in pixels at 1080p; scaled with the frame"),
    StyleParam::new("threshold", 0.08, 0.01..=0.5)
        .label("Threshold")
        .help("How strong an edge must be before it inks; lower draws more"),
    StyleParam::new("strength", 0.9, 0.0..=1.0)
        .label("Strength")
        .help("How dark the ink goes"),
    StyleParam::new("luma", 0.5, 0.0..=2.0)
        .label("Luma")
        .help("How much edges in luminance count against edges in depth; 0 is silhouettes only"),
    StyleParam::new("color_r", 0.015, 0.0..=1.0)
        .label("Ink")
        .help("The ink's colour, as the HDR scene holds it (linear)"),
    StyleParam::new("color_g", 0.012, 0.0..=1.0),
    StyleParam::new("color_b", 0.02, 0.0..=1.0),
    StyleParam::new("fade", 30.0, 0.0..=200.0)
        .label("Fade (m)")
        .help(
            "Metres at which a line has faded by half, so distance doesn't go solid; 0 never fades",
        ),
    StyleParam::new("boil", 0.0, 0.0..=2.0)
        .label("Boil")
        .help("How far each drawing of the wooze field moves the lines; needs a [wooze] table")
        // The shading boil's ink (ADR 0143 decision 4)
        .shading_boil(ShadingBoil::Ink),
])
// Its silhouettes (#743): the depth steps, no creases
.needs(&[StyleNeed::EdgeSteps])
// Its chain place since #599, kept as invert (#1915) and then contour
// itself left the kernel (ADR 0143 decision 4)
.default_order(ORDER)
.legacy_keys(LEGACY_KEYS);

fn create(d: &StyleDevice) -> Box<dyn StylePass> {
    Box::new(Contour::new(d))
}

/// The style's shader: the prelude's colour helpers, the noise, the shared
/// edges' readers, then its own pass, in the built-in's order
/// (`wgsl!("prelude_core.wgsl", "noise.wgsl", "edges_read.wgsl",
/// "contour.wgsl")`): the same bytes.
pub fn shader() -> Wgsl {
    Wgsl::compose(&[prelude::CORE, prelude::NOISE, prelude::EDGES_READ, OWN])
}

/// Uniform data for the contour pass. Matches `contour.wgsl`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct ContourUniforms {
    pub texel_size: [f32; 2],
    pub width: f32,
    pub threshold: f32,
    pub color: [f32; 3],
    pub strength: f32,
    pub near: f32,
    pub far: f32,
    pub luma: f32,
    pub boil: f32,
    pub seed: u32,
    pub fade: f32,
    /// The shared edges' `edge_depth`, to read their steps back (#743).
    pub edge_depth: f32,
    pub _pad: u32,
}

impl ContourUniforms {
    /// This frame's uniforms for a target of the given size. `width` is
    /// authored at 1080p and scaled, so a line is the same share of the
    /// frame at any size.
    pub fn new(config: &PostProcessConfig, width: u32, height: u32, near: f32, far: f32) -> Self {
        let param = |name| STYLE.param(config, name);
        Self {
            texel_size: [1.0 / width.max(1) as f32, 1.0 / height.max(1) as f32],
            // Depth is read by the nearest texel, so a reach under a pixel sees nothing.
            width: (param("width") * height as f32 / 1080.0).max(0.75),
            threshold: param("threshold").max(1e-4),
            color: STYLE.color(config, "color"),
            strength: param("strength"),
            near,
            far,
            luma: param("luma").max(0.0),
            // Scaled by this frame's drawing from the wooze field (0 with no field)
            boil: param("boil").max(0.0) * config.boil.amount,
            seed: config.boil.seed,
            fade: param("fade").max(0.0),
            edge_depth: config.edge_depth.max(edges::MIN_THRESHOLD),
            _pad: 0,
        }
    }
}

struct Contour {
    pipeline: std::sync::Arc<wgpu::RenderPipeline>,
    uniform_bgl: wgpu::BindGroupLayout,
    scene_bgl: wgpu::BindGroupLayout,
    depth_bgl: wgpu::BindGroupLayout,
    uniforms: CountedBuffer,
    /// Depth and the shared edges are read by the nearest texel (the
    /// edges through it since #1257). One kept bind group holds it,
    /// bound once a frame, so the DX12 sampler heap is safe.
    depth_sampler: wgpu::Sampler,
    /// Bound if the shared edge pass couldn't be built: one texel of no edge.
    _no_edges: wgpu::Texture,
    no_edges_view: wgpu::TextureView,
}

impl Contour {
    fn new(d: &StyleDevice) -> Self {
        let device = d.device;
        let uniform_bgl = kit::uniform_layout(device, "Contour Uniform BGL");
        let scene_bgl = kit::sampled_layout(device, "Contour Scene BGL");
        let depth_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Contour Depth BGL"),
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
                // The shared edges (#743), or the blank stand-in
                images::image_entry(2),
            ],
        });
        let pipeline = kit::fullscreen_pipeline(
            device,
            "Contour Pipeline",
            &kit::shader(device, "Contour Shader", shader()),
            &[&uniform_bgl, &scene_bgl, &depth_bgl],
            HDR_FORMAT,
        );
        let depth_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Contour Depth Sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let no_edges = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("Contour No Edges"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: edges::EDGE_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let no_edges_view = no_edges.create_view(&Default::default());
        Self {
            _no_edges: no_edges,
            no_edges_view,
            uniforms: kit::uniform_buffer::<ContourUniforms>(device, "Contour Uniform Buffer"),
            pipeline,
            uniform_bgl,
            scene_bgl,
            depth_bgl,
            depth_sampler,
        }
    }
}

impl StylePass for Contour {
    fn encode(
        &self,
        frame: &StyleFrame<'_>,
        encoder: &mut wgpu::CommandEncoder,
        input: &StyleInput<'_>,
        output: &wgpu::TextureView,
    ) {
        let uniforms = ContourUniforms::new(
            frame.config,
            frame.width,
            frame.height,
            frame.camera.near,
            frame.camera.far,
        );
        frame
            .queue
            .write_buffer_counted(&self.uniforms, 0, bytemuck::cast_slice(&[uniforms]));
        // Kept over the edges themselves (#960)
        let over = [frame.edges_or(&self.no_edges_view)];
        let depth = frame.depth_bind_over("Contour Depth BG", 0, &over, || {
            frame
                .device
                .create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    label: Some("Contour Depth BG"),
                    layout: &self.depth_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(frame.depth),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.depth_sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(
                                frame
                                    .edges
                                    .as_ref()
                                    .map_or(&self.no_edges_view, |e| &e.view),
                            ),
                        },
                    ],
                })
        });
        kit::fullscreen_pass(
            encoder,
            "Contour Pass",
            output,
            &self.pipeline,
            &[
                &frame.uniform("Contour Uniform BG", &self.uniform_bgl, &self.uniforms),
                &frame.sampled_input("Contour Scene BG", &self.scene_bgl, input),
                &depth,
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// texel/width/threshold, colour/strength, near/far/luma/boil, seed/fade/pad.
    #[test]
    fn uniforms_match_wgsl_layout() {
        assert_eq!(std::mem::size_of::<ContourUniforms>(), 64);
    }

    /// A width is authored at 1080p, and the field's jitter scales the boil.
    #[test]
    fn uniforms_scale_with_the_frame_and_the_field() {
        let mut config = PostProcessConfig::default();
        let mut styles = flint_render::stylize::StyleRegistry::new();
        styles.register_from(PACKAGE_NAME, &STYLE).unwrap();
        flint_render::post_style::set_post_style_param(
            &mut config,
            &styles,
            "contour",
            "width",
            2.0.into(),
        )
        .unwrap();
        flint_render::post_style::set_post_style_param(
            &mut config,
            &styles,
            "contour",
            "boil",
            0.5.into(),
        )
        .unwrap();
        config.boil.amount = 1.5;
        config.boil.seed = 9;
        let u = ContourUniforms::new(&config, 1920, 540, 0.1, 100.0);
        assert_eq!(u.width, 1.0);
        assert_eq!(u.boil, 0.75);
        assert_eq!(u.seed, 9);
        assert_eq!(u.color, [0.015, 0.012, 0.02]);
        config.boil.amount = 0.0;
        let still = ContourUniforms::new(&config, 1920, 540, 0.1, 100.0);
        assert_eq!(still.boil, 0.0);
    }

    /// The pass with the pieces it is built with (#743), on the validator
    /// the player's GPU runs: the kernel's `shading_boil_shaders_validate`
    /// held it until #1916.
    #[test]
    fn the_shader_validates() {
        let wgsl = shader();
        let module = naga::front::wgsl::parse_str(wgsl.text).expect("failed to parse");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::default(),
        )
        .validate(&module)
        .expect("failed to validate");
        assert_eq!(
            wgsl.files,
            [
                "prelude_core.wgsl",
                "noise.wgsl",
                "edges_read.wgsl",
                "contour:contour.wgsl"
            ]
        );
    }

    /// Its boil is the shading boil's ink, and its chain place the one it
    /// had as a built-in (ADR 0143 decision 4).
    #[test]
    fn it_answers_what_the_kernel_knew_of_it() {
        let boil = STYLE.params.iter().find(|p| p.name == "boil").unwrap();
        assert_eq!(boil.shading_boil, Some(ShadingBoil::Ink));
        assert_eq!(STYLE.default_order, Some(9.0));
        assert_eq!(STYLE.legacy_keys.len(), 8);
    }

    /// Off unless a table turns it on, as `contour_enabled` was.
    #[test]
    fn off_by_default() {
        assert!(!STYLE.is_enabled(&PostProcessConfig::default()));
    }
}
