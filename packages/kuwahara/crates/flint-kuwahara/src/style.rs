//! The anisotropic Kuwahara filter (Kyprianidis et al.), the first style on
//! the framework: three passes, structure tensor -> tensor blur -> filter,
//! in HDR before fog, bloom and tonemapping. Ported unchanged from
//! `postprocess.rs` (#262): same shaders, same targets, same clears, so its
//! output is byte-identical. Its settings are `[post_process.styles.kuwahara]`
//! like every other style's (#298); a scene's older `kuwahara_enabled`,
//! `kuwahara_radius`... keys are folded into that table when it loads: they
//! are this descriptor's `legacy_keys` ([`LEGACY_KEYS`]), which a registry
//! hands the scene reader (ADR 0143 decision 4). In a scene with a `[wooze]`
//! field the paint also boils (#214): `boil` moves the kernel and turns the
//! strokes a little on each drawing of the field (the flat
//! `[post_process] kuwahara_boil` before #599, folded in the same way); it
//! is the shading boil's paint (`ShadingBoil::Paint`).
//!
//! A style in a package of its own (#1957, ADR 0143): its shaders are the
//! frame's public prelude and its own three files ([`Wgsl::compose`]), its
//! chain place the index it had as a built-in ([`ORDER`], first of the HDR
//! chain, so contour's ink still goes over its paint).

use bytemuck::{Pod, Zeroable};
use flint_render::gpu_counts::{CountedBuffer, CountedQueue};
use flint_render::postprocess::HDR_FORMAT;
use flint_render::stylize::kit::{self, Wgsl};
use flint_render::stylize::prelude::{self, Piece};
use flint_render::stylize::{
    ShadingBoil, StyleDescriptor, StyleDevice, StyleFrame, StyleInput, StyleParam, StylePass,
    StyleStage,
};

/// The package's name, as its manifest's `[package] name`: the style's
/// own.
pub const PACKAGE_NAME: &str = "kuwahara";

/// Its own WGSL: the structure tensor, its blur and the filter.
const TENSOR: Piece = Piece::own(
    PACKAGE_NAME,
    "kuwahara_tensor.wgsl",
    include_str!("kuwahara_tensor.wgsl"),
);
const TENSOR_BLUR: Piece = Piece::own(
    PACKAGE_NAME,
    "kuwahara_tensor_blur.wgsl",
    include_str!("kuwahara_tensor_blur.wgsl"),
);
const FILTER: Piece = Piece::own(PACKAGE_NAME, "kuwahara.wgsl", include_str!("kuwahara.wgsl"));

/// Where it ran in the HDR chain as a built-in: registration index 0, the
/// first. A scene's `order` counts against these (ADR 0143 decision 4).
pub const ORDER: f32 = 0.0;

/// Its old flat `[post_process]` keys (#298; `kuwahara_boil` #214), each
/// the flat key and its key in `[post_process.styles.kuwahara]`. The
/// package's schema declares the same six
/// (`packages/kuwahara/schemas/scene/post_process.toml`).
pub const LEGACY_KEYS: &[(&str, &str)] = &[
    ("kuwahara_enabled", "enabled"),
    ("kuwahara_radius", "radius"),
    ("kuwahara_sharpness", "sharpness"),
    ("kuwahara_hardness", "hardness"),
    ("kuwahara_anisotropy", "anisotropy"),
    ("kuwahara_boil", "boil"),
];

/// Its look (#279), registered with the style (`Registry::look`).
pub const INK_WASH: (&str, &str) = (
    "ink_wash",
    include_str!("../../../styles/ink_wash.look.toml"),
);

/// The three shaders, in the built-in's order and bytes: the tensor
/// (`prelude_core.wgsl`, `kuwahara_tensor.wgsl`), its blur, and the filter
/// (`noise.wgsl`, `kuwahara.wgsl`).
pub fn shaders() -> [Wgsl; 3] {
    [
        Wgsl::compose(&[prelude::CORE, TENSOR]),
        Wgsl::compose(&[TENSOR_BLUR]),
        Wgsl::compose(&[prelude::NOISE, FILTER]),
    ]
}

/// The Kuwahara style.
pub static STYLE: StyleDescriptor = StyleDescriptor::new(
    "kuwahara",
    "Kuwahara",
    StyleStage::Hdr,
    create,
)
.params(&[
    StyleParam::new("radius", 4.0, 1.0..=8.0)
        .label("Radius (px)")
        .help("The brush: each sector's reach in scene pixels; bigger is more painterly and costs more")
        .integer(),
    StyleParam::new("sharpness", 8.0, 1.0..=16.0)
        .label("Sharpness")
        .help("How strongly the least varied sector wins; lower blends sectors more softly"),
    StyleParam::new("hardness", 8.0, 1.0..=16.0)
        .label("Hardness")
        .help("How sharply sectors fall off; lower gives broader, smoother strokes"),
    StyleParam::new("anisotropy", 1.0, 0.0..=2.0)
        .label("Anisotropy")
        .help("How far strokes stretch along the image's edges; 0 is round"),
    StyleParam::new("boil", 0.0, 0.0..=1.0)
        .label("Boil")
        .help("How far each drawing of the wooze field moves the paint, as a share of the radius; needs a [wooze] table")
        // The shading boil's paint (ADR 0143 decision 4)
        .shading_boil(ShadingBoil::Paint),
])
// Its chain place as a built-in, and its old flat keys (ADR 0143 decision 4)
.default_order(ORDER)
.legacy_keys(LEGACY_KEYS);

fn create(d: &StyleDevice) -> Box<dyn StylePass> {
    Box::new(Kuwahara::new(d))
}

/// The tensor passes' uniforms.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct TexelUniforms {
    texel_size: [f32; 2],
    _pad: [f32; 2],
}

/// The largest radius the filter takes, in pixels (#945). A scene's radius
/// is kept as written past its tuned 1..8, but the shader's sector loops run
/// `-radius..=radius` with loop bounding off (built-in WGSL is trusted), so
/// it is capped here: a radius near `i32::MAX` would wrap and never end. At
/// 32 a pixel already reads 65 x 65 x 8 taps.
const MAX_RADIUS: f32 = 32.0;

/// The filter pass's uniforms.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct KuwaharaUniforms {
    texel_size: [f32; 2],
    radius: f32,
    sharpness: f32,
    hardness: f32,
    anisotropy: f32,
    /// Which drawing this is (#214): changes on the wooze field's beat.
    boil_seed: u32,
    /// How far the paint moves this frame, as a share of the radius. 0 is off.
    boil: f32,
}

struct Kuwahara {
    uniform_bgl: wgpu::BindGroupLayout,
    sampled_bgl: wgpu::BindGroupLayout,
    tensor_pipeline: std::sync::Arc<wgpu::RenderPipeline>,
    tensor_uniforms: CountedBuffer,
    blur_pipeline: std::sync::Arc<wgpu::RenderPipeline>,
    blur_uniforms: CountedBuffer,
    pipeline: std::sync::Arc<wgpu::RenderPipeline>,
    uniforms: CountedBuffer,
}

impl Kuwahara {
    fn new(d: &StyleDevice) -> Self {
        let device = d.device;
        let uniform_bgl = kit::uniform_layout(device, "Kuwahara Uniform BGL");
        let sampled_bgl = kit::sampled_layout(device, "Kuwahara Texture BGL");
        let layouts = [&uniform_bgl, &sampled_bgl];
        // The structure tensor is an intermediate, always HDR
        let tensor_pipeline = kit::fullscreen_pipeline(
            device,
            "Kuwahara Tensor Pipeline",
            &kit::shader(
                device,
                "Kuwahara Tensor Shader",
                Wgsl::compose(&[prelude::CORE, TENSOR]),
            ),
            &layouts,
            HDR_FORMAT,
        );
        let blur_pipeline = kit::fullscreen_pipeline(
            device,
            "Kuwahara Tensor Blur Pipeline",
            &kit::shader(
                device,
                "Kuwahara Tensor Blur Shader",
                Wgsl::compose(&[TENSOR_BLUR]),
            ),
            &layouts,
            HDR_FORMAT,
        );
        let pipeline = kit::fullscreen_pipeline(
            device,
            "Kuwahara Pipeline",
            &kit::shader(
                device,
                "Kuwahara Shader",
                Wgsl::compose(&[prelude::NOISE, FILTER]),
            ),
            &[&uniform_bgl, &sampled_bgl, &sampled_bgl],
            d.format,
        );
        Self {
            tensor_uniforms: kit::uniform_buffer::<TexelUniforms>(
                device,
                "Kuwahara Tensor Uniform Buffer",
            ),
            blur_uniforms: kit::uniform_buffer::<TexelUniforms>(
                device,
                "Kuwahara Tensor Blur Uniform Buffer",
            ),
            uniforms: kit::uniform_buffer::<KuwaharaUniforms>(device, "Kuwahara Uniform Buffer"),
            uniform_bgl,
            sampled_bgl,
            tensor_pipeline,
            blur_pipeline,
            pipeline,
        }
    }
}

impl StylePass for Kuwahara {
    fn encode(
        &self,
        frame: &StyleFrame<'_>,
        encoder: &mut wgpu::CommandEncoder,
        input: &StyleInput<'_>,
        output: &wgpu::TextureView,
    ) {
        let texel_size = frame.texel_size();
        if frame.first_write("kuwahara tensors") {
            let texel = TexelUniforms {
                texel_size,
                _pad: [0.0; 2],
            };
            let bytes = bytemuck::cast_slice(std::slice::from_ref(&texel));
            frame
                .queue
                .write_buffer_counted(&self.tensor_uniforms, 0, bytes);
            frame
                .queue
                .write_buffer_counted(&self.blur_uniforms, 0, bytes);
        }
        let tensor = frame.target("kuwahara tensor", HDR_FORMAT);
        let tensor_blur = frame.target("kuwahara tensor blur", HDR_FORMAT);

        // Pass 1: the structure tensor of the input
        kit::fullscreen_pass(
            encoder,
            "Kuwahara Tensor Pass",
            &tensor.view,
            &self.tensor_pipeline,
            &[
                &frame.uniform(
                    "Kuwahara Tensor Uniform BG",
                    &self.uniform_bgl,
                    &self.tensor_uniforms,
                ),
                &frame.sampled_input("Kuwahara Tensor Texture BG", &self.sampled_bgl, input),
            ],
        );

        // Pass 2: blur it
        kit::fullscreen_pass(
            encoder,
            "Kuwahara Tensor Blur Pass",
            &tensor_blur.view,
            &self.blur_pipeline,
            &[
                &frame.uniform(
                    "Kuwahara Tensor Blur Uniform BG",
                    &self.uniform_bgl,
                    &self.blur_uniforms,
                ),
                &frame.sampled(
                    "Kuwahara Tensor Blur Texture BG",
                    &self.sampled_bgl,
                    &tensor.view,
                ),
            ],
        );

        // Pass 3: the filter, oriented by the blurred tensor
        let uniforms = KuwaharaUniforms {
            texel_size,
            // Whole pixels, as the old `kuwahara_radius: u32` was, and at
            // most MAX_RADIUS so the shader's `y <= radius` loops end
            radius: frame.param("radius").round().max(1.0).min(MAX_RADIUS),
            sharpness: frame.param("sharpness"),
            hardness: frame.param("hardness"),
            anisotropy: frame.param("anisotropy"),
            // The shading boil (#214): `boil`, scaled by this frame's
            // drawing from the wooze field (0 with no field)
            boil_seed: frame.config.boil.seed,
            boil: frame.param("boil").max(0.0) * frame.config.boil.amount,
        };
        frame
            .queue
            .write_buffer_counted(&self.uniforms, 0, bytemuck::cast_slice(&[uniforms]));
        kit::fullscreen_pass(
            encoder,
            "Kuwahara Pass",
            output,
            &self.pipeline,
            &[
                &frame.uniform("Kuwahara Uniform BG", &self.uniform_bgl, &self.uniforms),
                &frame.sampled_input("Kuwahara HDR BG", &self.sampled_bgl, input),
                &frame.sampled(
                    "Kuwahara Tensor Input BG",
                    &self.sampled_bgl,
                    &tensor_blur.view,
                ),
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The boil's seed and amount (#214) ride the two floats that padded the
    /// filter's uniforms, so its buffer is the size it always was.
    #[test]
    fn boil_rides_the_old_padding() {
        assert_eq!(std::mem::size_of::<super::KuwaharaUniforms>(), 32);
    }

    /// The three shaders with the pieces they are built with, on the
    /// validator the player's GPU runs (the kernel's
    /// `shading_boil_shaders_validate` held the filter until #1957).
    #[test]
    fn the_shaders_validate() {
        let [tensor, blur, filter] = shaders();
        for wgsl in [&tensor, &blur, &filter] {
            let module = naga::front::wgsl::parse_str(wgsl.text).expect("failed to parse");
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::default(),
            )
            .validate(&module)
            .expect("failed to validate");
        }
        assert_eq!(
            tensor.files,
            ["prelude_core.wgsl", "kuwahara:kuwahara_tensor.wgsl"]
        );
        assert_eq!(blur.files, ["kuwahara:kuwahara_tensor_blur.wgsl"]);
        assert_eq!(filter.files, ["noise.wgsl", "kuwahara:kuwahara.wgsl"]);
    }

    /// Its boil is the shading boil's paint, its chain place the one it had
    /// as a built-in, and its look the shipped file (ADR 0143 decision 4).
    #[test]
    fn it_answers_what_the_kernel_knew_of_it() {
        let boil = STYLE.params.iter().find(|p| p.name == "boil").unwrap();
        assert_eq!(boil.shading_boil, Some(ShadingBoil::Paint));
        assert_eq!(STYLE.default_order, Some(0.0));
        assert_eq!(STYLE.legacy_keys.len(), 6);
        assert!(INK_WASH.1.contains("name = \"ink_wash\""));
    }
}
