//! Mask view (#263): the entity style mask, made visible. Each style id
//! gets its own hue over the scene's shading, unstyled pixels fade to grey,
//! and a white line marks where two ids meet. `flint render --debug-mode
//! style` (and the F4 debug-shading combo's "Style Mask") switch it on;
//! a scene can too:
//!
//! ```toml
//! [post_process.styles.mask_view]
//! dim = 0.35
//! ```
//!
//! It is also the first style that reads the mask, so it doubles as the
//! example for one that does: `uses_mask: MaskUse::Always`, and
//! [`StyleFrame::mask_bind`] for the bind group.

use crate::gpu_counts::{CountedBuffer, CountedQueue};
use super::kit;
use super::{
    StyleDescriptor, StyleDevice, StyleFrame, StyleInput, StyleParam, StylePass,
    StyleStage,
};
use bytemuck::{Pod, Zeroable};

pub(super) static STYLE: StyleDescriptor =
    StyleDescriptor::new("mask_view", "Mask view", StyleStage::Display, create)
        .params(&[
            StyleParam::new("shading", 0.8, 0.0..=1.0)
                .label("Shading")
                .help("How much of the scene's light shows under each style's hue"),
            StyleParam::new("dim", 0.35, 0.0..=1.0)
                .label("Unstyled dim")
                .help("Brightness of the grey unstyled pixels fade to"),
            StyleParam::new("outline", 1.0, 0.0..=4.0)
                .label("Outline (px)")
                .help("Width of the white line where two style ids meet"),
        ])
        .uses_mask(super::MaskUse::Always)
        // It shows every id; nothing is passed through (#384)
        .draws_over_entities()
        // Its chain place since #262: the index it had before invert, ahead of
        // it, left the kernel (#1915, ADR 0143 decision 4)
        .default_order(7.0);

fn create(d: &StyleDevice) -> Box<dyn StylePass> {
    let device = d.device;
    let uniform_bgl = kit::uniform_layout(device, "Mask View Uniform BGL");
    let input_bgl = kit::sampled_layout(device, "Mask View Input BGL");
    let mask_bgl = kit::mask_layout(device, "Mask View Mask BGL");
    Box::new(MaskView {
        pipeline: kit::fullscreen_pipeline(
            device,
            "Mask View Pipeline",
            &kit::shader(device, "Mask View Shader", kit::wgsl!("prelude_core.wgsl", "mask_read.wgsl", "mask_view.wgsl")),
            &[&uniform_bgl, &input_bgl, &mask_bgl],
            d.format,
        ),
        uniforms: kit::uniform_buffer::<MaskViewUniforms>(device, "Mask View Uniforms"),
        uniform_bgl,
        input_bgl,
        mask_bgl,
    })
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct MaskViewUniforms {
    shading: f32,
    dim: f32,
    outline: f32,
    srgb: f32,
}

struct MaskView {
    pipeline: std::sync::Arc<wgpu::RenderPipeline>,
    uniforms: CountedBuffer,
    uniform_bgl: wgpu::BindGroupLayout,
    input_bgl: wgpu::BindGroupLayout,
    mask_bgl: wgpu::BindGroupLayout,
}

impl StylePass for MaskView {
    fn encode(
        &self,
        frame: &StyleFrame<'_>,
        encoder: &mut wgpu::CommandEncoder,
        input: &StyleInput<'_>,
        output: &wgpu::TextureView,
    ) {
        // The framework draws the mask whenever a `uses_mask` style is on
        let Some(mask) = frame.mask_bind("Mask View Mask BG", &self.mask_bgl) else {
            return;
        };
        let uniforms = MaskViewUniforms {
            shading: frame.param("shading").clamp(0.0, 1.0),
            dim: frame.param("dim").clamp(0.0, 1.0),
            outline: frame.param("outline").clamp(0.0, 4.0),
            srgb: if frame.srgb() { 1.0 } else { 0.0 },
        };
        frame
            .queue
            .write_buffer_counted(&self.uniforms, 0, bytemuck::cast_slice(&[uniforms]));
        kit::fullscreen_pass(
            encoder,
            "Mask View Pass",
            output,
            &self.pipeline,
            &[
                &frame.uniform("Mask View Uniform BG", &self.uniform_bgl, &self.uniforms),
                &frame.sampled_input("Mask View Input BG", &self.input_bgl, input),
                &mask,
            ],
        );
    }
}
