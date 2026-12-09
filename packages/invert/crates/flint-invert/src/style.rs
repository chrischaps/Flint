//! Invert: the smallest style, and the template for a new one. It turns
//! the finished picture into its negative, `strength` of the way.
//!
//! ```toml
//! [post_process.styles.invert]
//! strength = 1.0
//! ```
//!
//! A style in a package of its own (#1915): its shader is the frame's
//! public prelude and its own file ([`Wgsl::compose`]), its chain place the
//! index it had as a built-in ([`STYLE`]'s `default_order`), and it is
//! registered on the Package API (`player::PACKAGE`), so the kernel names
//! it nowhere.

use bytemuck::{Pod, Zeroable};
use flint_render::gpu_counts::{CountedBuffer, CountedQueue};
use flint_render::stylize::kit::{self, Wgsl};
use flint_render::stylize::prelude::{self, Piece};
use flint_render::stylize::{
    StyleDescriptor, StyleDevice, StyleFrame, StyleInput, StyleParam, StylePass, StyleStage,
};

/// The package's name, as its manifest's `[package] name`.
pub const PACKAGE_NAME: &str = "invert";

/// Its own WGSL: the fragment over the frame's prelude.
const OWN: Piece = Piece::own(PACKAGE_NAME, "invert.wgsl", include_str!("invert.wgsl"));

/// Where it ran in the display chain as a built-in: registration index 6,
/// after display bloom (5) and before the mask view (7). A scene's `order`
/// counts against these (ADR 0143 decision 4).
pub const ORDER: f32 = 6.0;

/// The invert style.
pub static STYLE: StyleDescriptor =
    StyleDescriptor::new("invert", "Invert", StyleStage::Display, create)
        .params(&[StyleParam::new("strength", 1.0, 0.0..=1.0)
            .label("Strength")
            .help("How far toward the negative: 0 = none, 1 = full")])
        .default_order(ORDER);

/// The shader: the prelude's colour helpers, then the invert pass. The
/// same bytes the built-in's `wgsl!("prelude_core.wgsl", "invert.wgsl")`
/// made, so the same pipeline.
pub fn shader() -> Wgsl {
    Wgsl::compose(&[prelude::CORE, OWN])
}

fn create(d: &StyleDevice) -> Box<dyn StylePass> {
    let device = d.device;
    let uniform_bgl = kit::uniform_layout(device, "Invert Uniform BGL");
    let input_bgl = kit::sampled_layout(device, "Invert Input BGL");
    Box::new(Invert {
        pipeline: kit::fullscreen_pipeline(
            device,
            "Invert Pipeline",
            &kit::shader(device, "Invert Shader", shader()),
            &[&uniform_bgl, &input_bgl],
            d.format,
        ),
        uniforms: kit::uniform_buffer::<InvertUniforms>(device, "Invert Uniforms"),
        uniform_bgl,
        input_bgl,
    })
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct InvertUniforms {
    strength: f32,
    /// 1 when the target is sRGB: invert display values, not linear ones
    srgb: f32,
    _pad: [f32; 2],
}

struct Invert {
    pipeline: std::sync::Arc<wgpu::RenderPipeline>,
    uniforms: CountedBuffer,
    uniform_bgl: wgpu::BindGroupLayout,
    input_bgl: wgpu::BindGroupLayout,
}

impl StylePass for Invert {
    fn encode(
        &self,
        frame: &StyleFrame<'_>,
        encoder: &mut wgpu::CommandEncoder,
        input: &StyleInput<'_>,
        output: &wgpu::TextureView,
    ) {
        let uniforms = InvertUniforms {
            strength: frame.param("strength").clamp(0.0, 1.0),
            srgb: if frame.srgb() { 1.0 } else { 0.0 },
            _pad: [0.0; 2],
        };
        frame
            .queue
            .write_buffer_counted(&self.uniforms, 0, bytemuck::cast_slice(&[uniforms]));
        kit::fullscreen_pass(
            encoder,
            "Invert Pass",
            output,
            &self.pipeline,
            &[
                &frame.uniform("Invert Uniform BG", &self.uniform_bgl, &self.uniforms),
                &frame.sampled_input("Invert Input BG", &self.input_bgl, input),
            ],
        );
    }
}
