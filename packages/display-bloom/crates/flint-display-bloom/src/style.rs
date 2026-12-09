//! Display bloom (#321): a bloom over the displayed picture, after the
//! styles that draw past the HDR bloom. ASCII's glyphs are drawn at the
//! display stage, so they can't feed the scene's bloom, and its own `glow`
//! is a halo inside each cell. This one spreads across cells: a bright
//! glyph lights its neighbours and a bright run of cells blooms as one.
//!
//! ```toml
//! [post_process.styles.display_bloom]
//! intensity = 1.5    # how much halo is added
//! threshold = 0.55   # display value (0-1) a pixel's brightest channel must pass
//! knee = 0.25        # softness of that threshold, as a share of it
//! levels = 5         # how far it reaches: each level doubles it (in points)
//! saturation = 1.0   # 1 keeps the glyph's hue, 0 glows white
//! ```
//!
//! It runs after ASCII and pencil by registration order (`order` moves
//! it). The chain is the HDR bloom's shape: a threshold into a half-size
//! mip, a 13-tap downsample per level, a tent upsample added back up, and
//! a composite that adds mip 0 over the input. Its mips are the first mip
//! chain a display style keeps, each a [`StyleFrame::target_sized`] in
//! `Rgba16Float` (linear light, whatever the surface is). `levels` is in
//! points: on a 2x display it takes one more level, so the halo keeps its
//! size against the glyph cells beside it.
//!
//! A style in a package of its own (#1966, ADR 0143): the first package
//! style with a chain of targets of its own sizes, its shader the frame's
//! prelude and its own `display_bloom.wgsl` ([`Wgsl::compose`]), its chain
//! place the index it had as a built-in ([`ORDER`]).

use bytemuck::{Pod, Zeroable};
use flint_render::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use flint_render::stylize::kit::{self, Wgsl};
use flint_render::stylize::prelude::{self, Piece};
use flint_render::stylize::{
    StyleDescriptor, StyleDevice, StyleFrame, StyleInput, StyleParam, StylePass, StyleStage,
};

/// The package's name, as its manifest's `[package] name`. The style is
/// `display_bloom` (a style's name is an identifier); only `[packages]`
/// says `display-bloom`.
pub const PACKAGE_NAME: &str = "display-bloom";

/// Its own WGSL: the threshold, the down and up steps and the composite.
const OWN: Piece = Piece::own(
    PACKAGE_NAME,
    "display_bloom.wgsl",
    include_str!("display_bloom.wgsl"),
);

/// Where it ran in the display chain as a built-in: index 5, after palette
/// (4) and before invert (6). A scene's `order` counts against these (ADR
/// 0143 decision 4).
pub const ORDER: f32 = 5.0;

/// The style's shader: the prelude's colour helpers, then its own pass, in
/// the built-in's order (`wgsl!("prelude_core.wgsl", "display_bloom.wgsl")`).
pub fn shader() -> Wgsl {
    Wgsl::compose(&[prelude::CORE, OWN])
}

/// The most levels the chain draws.
pub const MAX_LEVELS: usize = 8;

/// The mips' names in [`StyleFrame::target_sized`].
const MIP_NAMES: [&str; MAX_LEVELS] = [
    "display_bloom.mip0",
    "display_bloom.mip1",
    "display_bloom.mip2",
    "display_bloom.mip3",
    "display_bloom.mip4",
    "display_bloom.mip5",
    "display_bloom.mip6",
    "display_bloom.mip7",
];

const MIP_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Bytes between uniform slots: the uniform offset alignment.
const SLOT_STRIDE: u64 = 256;
/// Threshold, a downsample and an upsample per further level, composite.
const SLOTS: usize = 2 * MAX_LEVELS;

/// The display bloom style.
pub static STYLE: StyleDescriptor = StyleDescriptor::new(
    "display_bloom",
    "Display bloom",
    StyleStage::Display,
    create,
)
// Glow over the finished frame, crossing styles as light does (#384)
.draws_over_entities()
.params(&[
    StyleParam::new("intensity", 1.5, 0.0..=4.0)
        .label("Intensity")
        .help("How much halo is added over the picture"),
    StyleParam::new("threshold", 0.55, 0.0..=1.0)
        .label("Threshold")
        .help("The display value (0-1) a pixel's brightest channel must pass to glow"),
    StyleParam::new("knee", 0.25, 0.0..=1.0)
        .label("Knee")
        .help("How softly the threshold starts, as a share of it"),
    StyleParam::new("levels", 5.0, 1.0..=7.0)
        .label("Reach")
        .help("Mip levels: each doubles how far the halo spreads (in points)")
        .integer(),
    StyleParam::new("saturation", 1.0, 0.0..=1.0)
        .label("Saturation")
        .help("1 keeps the glowing pixel's hue, 0 glows white"),
])
// A display style draws after bloom; it is the bloom here
.feeds_bloom(false)
// Its chain place since #321: the index it had before the palette style,
// ahead of it, left the kernel (#1916, ADR 0143 decision 4)
.default_order(ORDER);

fn create(d: &StyleDevice) -> Box<dyn StylePass> {
    let device = d.device;
    let uniform_bgl = kit::uniform_layout(device, "Display Bloom Uniform BGL");
    let sampled_bgl = kit::sampled_layout(device, "Display Bloom Source BGL");
    let module = kit::shader(device, "Display Bloom Shader", shader());
    let chain_layouts = [&uniform_bgl, &sampled_bgl];
    let pipeline = |label: &str, entry: &str, format, blend, layouts: &[_]| {
        kit::fullscreen_pipeline_with(device, label, &module, entry, layouts, format, blend)
    };
    let additive = wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent::OVER,
    };
    Box::new(DisplayBloom {
        threshold: pipeline(
            "Display Bloom Threshold",
            "fs_threshold",
            MIP_FORMAT,
            None,
            &chain_layouts,
        ),
        down: pipeline(
            "Display Bloom Down",
            "fs_down",
            MIP_FORMAT,
            None,
            &chain_layouts,
        ),
        up: pipeline(
            "Display Bloom Up",
            "fs_up",
            MIP_FORMAT,
            Some(additive),
            &chain_layouts,
        ),
        composite: pipeline(
            "Display Bloom Composite",
            "fs_composite",
            d.format,
            None,
            &[&uniform_bgl, &sampled_bgl, &sampled_bgl],
        ),
        uniforms: device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("Display Bloom Uniforms"),
            size: SLOTS as u64 * SLOT_STRIDE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }),
        uniform_bgl,
        sampled_bgl,
    })
}

#[repr(C)]
#[derive(Copy, Clone, Default, Pod, Zeroable)]
struct BloomUniforms {
    /// The step's source texel size
    texel: [f32; 2],
    threshold: f32,
    knee: f32,
    intensity: f32,
    /// 1 when the target is sRGB: threshold on display values
    srgb: f32,
    saturation: f32,
    _pad: f32,
}

struct DisplayBloom {
    threshold: std::sync::Arc<wgpu::RenderPipeline>,
    down: std::sync::Arc<wgpu::RenderPipeline>,
    up: std::sync::Arc<wgpu::RenderPipeline>,
    composite: std::sync::Arc<wgpu::RenderPipeline>,
    uniforms: CountedBuffer,
    uniform_bgl: wgpu::BindGroupLayout,
    sampled_bgl: wgpu::BindGroupLayout,
}

/// Mip `i`'s size for an output of `width` x `height`: half the output at
/// mip 0, halving each level after.
pub fn mip_size(width: u32, height: u32, i: usize) -> (u32, u32) {
    ((width >> (i + 1)).max(1), (height >> (i + 1)).max(1))
}

/// How many levels to draw: the `levels` asked for, one more per doubling
/// of the display's scale (so the reach is in points), and no more than
/// fit while the smallest mip keeps two texels a side.
pub fn level_count(levels: f32, pixels_per_point: f32, width: u32, height: u32) -> usize {
    let dpi = pixels_per_point.max(1.0).log2().round();
    let wanted = (levels.round() + dpi).clamp(1.0, MAX_LEVELS as f32) as usize;
    let mut fit = 1;
    while fit < wanted {
        let (w, h) = mip_size(width, height, fit);
        if w.min(h) < 2 {
            break;
        }
        fit += 1;
    }
    fit
}

impl StylePass for DisplayBloom {
    fn encode(
        &self,
        frame: &StyleFrame<'_>,
        encoder: &mut wgpu::CommandEncoder,
        input: &StyleInput<'_>,
        output: &wgpu::TextureView,
    ) {
        let (width, height) = (frame.width, frame.height);
        let levels = level_count(frame.param("levels"), frame.pixels_per_point, width, height);
        let mips: Vec<_> = (0..levels)
            .map(|i| {
                let (w, h) = mip_size(width, height, i);
                frame.target_sized(MIP_NAMES[i], MIP_FORMAT, w, h)
            })
            .collect();
        let texel = |w: u32, h: u32| [1.0 / w as f32, 1.0 / h as f32];

        // Slots: 0 threshold, 1..levels downsamples (slot i reads mip i-1),
        // levels..2*levels-1 upsamples (levels + i reads mip i+1), and the
        // composite last. One write: every step's values land before the
        // frame's one submission (#139), so each step has a slot of its own
        let base = BloomUniforms {
            threshold: frame.param("threshold").clamp(0.0, 1.0),
            knee: frame.param("knee").clamp(0.0, 1.0),
            // The upsample sums the levels: divide them out, so the reach
            // doesn't change how bright the halo is
            intensity: frame.param("intensity").max(0.0) / levels as f32,
            srgb: if frame.srgb() { 1.0 } else { 0.0 },
            saturation: frame.param("saturation").clamp(0.0, 1.0),
            ..Default::default()
        };
        let composite_slot = SLOTS - 1;
        let mut slots = vec![0u8; SLOTS * SLOT_STRIDE as usize];
        let mut put = |slot: usize, texel: [f32; 2]| {
            let at = slot * SLOT_STRIDE as usize;
            let u = BloomUniforms { texel, ..base };
            slots[at..at + std::mem::size_of::<BloomUniforms>()]
                .copy_from_slice(bytemuck::bytes_of(&u));
        };
        put(0, texel(width, height));
        for i in 1..levels {
            put(i, texel(mips[i - 1].width, mips[i - 1].height));
        }
        for i in 0..levels.saturating_sub(1) {
            put(levels + i, texel(mips[i + 1].width, mips[i + 1].height));
        }
        put(composite_slot, texel(width, height));
        frame.queue.write_buffer_counted(&self.uniforms, 0, &slots);

        let uniform = |slot: usize| {
            frame.bind("display_bloom.uniform", slot as u64, || {
                frame
                    .device
                    .create_bind_group_counted(&wgpu::BindGroupDescriptor {
                        label: Some("Display Bloom Uniform BG"),
                        layout: &self.uniform_bgl,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &self.uniforms,
                                offset: slot as u64 * SLOT_STRIDE,
                                size: wgpu::BufferSize::new(
                                    std::mem::size_of::<BloomUniforms>() as u64
                                ),
                            }),
                        }],
                    })
            })
        };
        // A mip's bind group. Kept with the chain: the mips' sizes follow
        // the output's alone, and a resize drops the chain's binds with
        // its targets
        let mip = |i: usize| {
            frame.bind("display_bloom.mip", i as u64, || {
                frame
                    .device
                    .create_bind_group_counted(&wgpu::BindGroupDescriptor {
                        label: Some("Display Bloom Mip BG"),
                        layout: &self.sampled_bgl,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(&mips[i].view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(frame.linear_sampler),
                            },
                        ],
                    })
            })
        };
        let source = frame.sampled_input("display_bloom.input", &self.sampled_bgl, input);
        let pass = |encoder: &mut wgpu::CommandEncoder,
                    label: &str,
                    target: &wgpu::TextureView,
                    clear: bool,
                    pipeline: &wgpu::RenderPipeline,
                    groups: &[&wgpu::BindGroup]| {
            // Cleared to black, or added over what the target holds
            if clear {
                kit::fullscreen_pass(encoder, label, target, pipeline, groups);
            } else {
                kit::fullscreen_pass_over(encoder, label, target, pipeline, groups);
            }
        };

        pass(
            encoder,
            "Display Bloom Threshold",
            &mips[0].view,
            true,
            &self.threshold,
            &[&uniform(0), &source],
        );
        for (i, target) in mips.iter().enumerate().skip(1) {
            pass(
                encoder,
                "Display Bloom Down",
                &target.view,
                true,
                &self.down,
                &[&uniform(i), &mip(i - 1)],
            );
        }
        for i in (0..levels - 1).rev() {
            pass(
                encoder,
                "Display Bloom Up",
                &mips[i].view,
                false,
                &self.up,
                &[&uniform(levels + i), &mip(i + 1)],
            );
        }
        pass(
            encoder,
            "Display Bloom Composite",
            output,
            true,
            &self.composite,
            &[&uniform(composite_slot), &source, &mip(0)],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_are_in_points_and_fit_the_output() {
        assert_eq!(level_count(5.0, 1.0, 1920, 1080), 5);
        // One more on a 2x display, two more at 4x
        assert_eq!(level_count(5.0, 2.0, 3840, 2160), 6);
        assert_eq!(level_count(5.0, 4.0, 7680, 4320), 7);
        // A tiny output takes what fits: 16 px tall halves to 8, 4, 2
        assert_eq!(level_count(7.0, 1.0, 64, 16), 3);
        assert_eq!(level_count(0.0, 1.0, 640, 360), 1);
        assert!(level_count(99.0, 8.0, 1 << 14, 1 << 14) <= MAX_LEVELS);
    }

    #[test]
    fn mips_halve_from_half_size() {
        assert_eq!(mip_size(1920, 1080, 0), (960, 540));
        assert_eq!(mip_size(1920, 1080, 3), (120, 67));
        assert_eq!(mip_size(3, 3, 4), (1, 1));
    }

    /// The shader with the piece it is built with, on the validator the
    /// player's GPU runs, and its chain place the built-in's (#1966).
    #[test]
    fn the_shader_validates_and_keeps_its_place() {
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
            ["prelude_core.wgsl", "display-bloom:display_bloom.wgsl"]
        );
        assert_eq!(STYLE.default_order, Some(5.0));
        assert!(
            !STYLE.yields,
            "it draws over every pixel, as the composite does"
        );
    }

    #[test]
    fn uniforms_fit_a_slot() {
        assert!(std::mem::size_of::<BloomUniforms>() as u64 <= SLOT_STRIDE);
        // Threshold, a down and an up per further level, composite
        assert!(1 + 2 * (MAX_LEVELS - 1) < SLOTS);
    }
}
