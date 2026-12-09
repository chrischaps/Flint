//! The framework's cross-fade (#396): every mask-reading style gets its
//! entities' `blend` for free.
//!
//! An entity's `blend` (#278) rides in the style mask's `.g`, along with
//! the coverage of anything unstyled in front of it (the veil, #290). A
//! style that reads the mask and doesn't
//! [`blend itself`](super::StyleDescriptor::blends_itself) has this pass
//! drawn over its output right after its own: one full-screen triangle,
//! alpha-blended into the output, that brings the style's input back by
//! `1 - blend` on the style's own entities' pixels and is discarded
//! everywhere else. The chain's ping-pong targets already hold both, so it
//! needs no target of its own, and it is drawn only while some mask pixel
//! may be below 1 ([`StyleFrame::mask_fades`](super::StyleFrame::mask_fades)).
//!
//! Which style a mask id belongs to is a storage table, id -> registry
//! index + 1, written once a frame; which style just drew is the draw's
//! instance index, so one table serves every style in both stages.
//!
//! The mix is the blend unit's: in linear light on an sRGB target and in
//! the HDR stage, in display values on a plain one. ASCII mixes in display
//! values itself and opts out.

use super::variant_table::{storage_entry, GrowingStorage};
use super::{StyleDescriptor, StyleFrame, StyleInput};
use crate::gpu_counts::CountedDevice;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// What `--gpu-time` and the debugger call the pass.
pub(crate) const FADE_LABEL: &str = "Style cross-fade";

const OWNERS_BG: &str = "style fade owners BG";
const INPUT_BG: &str = "style fade input BG";
const MASK_BG: &str = "style fade mask BG";

pub(crate) struct FadePass {
    module: super::kit::Shader,
    owners_bgl: wgpu::BindGroupLayout,
    input_bgl: wgpu::BindGroupLayout,
    mask_bgl: wgpu::BindGroupLayout,
    pipelines: Mutex<HashMap<wgpu::TextureFormat, Arc<wgpu::RenderPipeline>>>,
    /// Each mask id's owner (#740: the framework's growing table).
    owners: Mutex<GrowingStorage>,
    runs: AtomicU64,
}

impl FadePass {
    pub fn new(device: &wgpu::Device) -> Self {
        let owners_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Style Fade Owners BGL"),
            entries: &[storage_entry(0)],
        });
        Self {
            module: super::kit::shader(
                device,
                "Style Fade Shader",
                super::kit::wgsl!("mask_read.wgsl", "fade.wgsl"),
            ),
            input_bgl: super::kit::texture_layout(device, "Style Fade Input BGL"),
            mask_bgl: super::kit::mask_layout(device, "Style Fade Mask BGL"),
            owners_bgl,
            pipelines: Mutex::new(HashMap::new()),
            owners: Mutex::new(GrowingStorage::new(device, "Style Fade Owners", 4)),
            runs: AtomicU64::new(0),
        }
    }

    /// How many times the cross-fade has been drawn.
    pub fn runs(&self) -> u64 {
        self.runs.load(Ordering::Relaxed)
    }

    /// Whether `descriptor`'s pass, just drawn, gets the cross-fade this
    /// frame: it reads the mask and doesn't blend itself, the mask is drawn
    /// and may hold a blend below 1, and some entity asks for the style.
    pub fn applies(frame: &StyleFrame<'_>, descriptor: &StyleDescriptor) -> bool {
        frame.mask_fades
            && frame.mask.is_some()
            && descriptor.framework_fades(frame.config, frame.style_ids)
            && frame.style_ids.requests(descriptor.name)
    }

    /// Draw the cross-fade for `descriptor` over `output`, which its pass
    /// just drew from `input`. Call only when [`applies`](Self::applies).
    pub fn encode(
        &self,
        frame: &StyleFrame<'_>,
        descriptor: &StyleDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        input: &StyleInput<'_>,
        output: &wgpu::TextureView,
    ) {
        let Some(mask) = frame.mask else {
            return;
        };
        let Some(me) = frame.styles.index_of(descriptor.name) else {
            return;
        };
        let me = me as u32 + 1;
        let table = owner_table(frame.config, frame.style_ids, frame.styles);
        let owners_bind = {
            let mut owners = self.owners.lock().unwrap_or_else(|e| e.into_inner());
            owners.write_words(frame.device, frame.queue, &table, 0);
            let buffer = owners.buffer();
            frame.bind(OWNERS_BG, owners.generation(), || {
                frame
                    .device
                    .create_bind_group_counted(&wgpu::BindGroupDescriptor {
                        label: Some(OWNERS_BG),
                        layout: &self.owners_bgl,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        }],
                    })
            })
        };
        let input_bind = frame.bind(INPUT_BG, input.id, || {
            frame
                .device
                .create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    label: Some(INPUT_BG),
                    layout: &self.input_bgl,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(input.view),
                    }],
                })
        });
        let mask_bind = frame.bind(MASK_BG, 0, || {
            frame
                .device
                .create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    label: Some(MASK_BG),
                    layout: &self.mask_bgl,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(mask),
                    }],
                })
        });
        let pipeline = self.pipeline(frame.device, frame.format);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(FADE_LABEL),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &*owners_bind, &[]);
        pass.set_bind_group(1, &*input_bind, &[]);
        pass.set_bind_group(2, &*mask_bind, &[]);
        pass.draw(0..3, me..me + 1);
        self.runs.fetch_add(1, Ordering::Relaxed);
    }

    /// The pipeline drawing into `format`, made the first time.
    fn pipeline(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> Arc<wgpu::RenderPipeline> {
        let mut pipelines = self.pipelines.lock().unwrap_or_else(|e| e.into_inner());
        pipelines
            .entry(format)
            .or_insert_with(|| {
                crate::pipeline_cache::in_scope(("Style Fade", format), || {
                    super::kit::fullscreen_pipeline_with(
                        device,
                        "Style Fade Pipeline",
                        &self.module,
                        "fs_main",
                        &[&self.owners_bgl, &self.input_bgl, &self.mask_bgl],
                        format,
                        Some(wgpu::BlendState {
                            color: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::SrcAlpha,
                                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                operation: wgpu::BlendOperation::Add,
                            },
                            // The output's alpha stays the style's
                            alpha: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::Zero,
                                dst_factor: wgpu::BlendFactor::One,
                                operation: wgpu::BlendOperation::Add,
                            },
                        }),
                    )
                })
            })
            .clone()
    }
}

/// Each mask id's owner, indexed by id: the registry index + 1 of the
/// style its variant names, or 0 for no id, an opt-out (`enabled = false`
/// leaves its pixels alone), a style that isn't registered, or a variant
/// whose style draws its blend itself (#879, pencil's `transition =
/// "draw"`), so the cross-fade passes over it.
pub(crate) fn owner_table(
    config: &crate::postprocess::PostProcessConfig,
    ids: &crate::style_mask::StyleIds,
    registry: &super::StyleRegistry,
) -> Vec<u32> {
    let mut table = vec![0u32; ids.len() + 1];
    for (id, slot) in table.iter_mut().enumerate().skip(1) {
        let Some(v) = ids.variant(id as u16) else {
            continue;
        };
        if v.off {
            continue;
        }
        if let Some(i) = registry.index_of(&v.style) {
            if !registry.styles()[i].draws_own_blend(config, Some(v)) {
                *slot = i as u32 + 1;
            }
        }
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style_mask::{StyleIds, StyleVariant};

    /// A style that draws its blend itself (#879, pencil's `transition =
    /// "draw"`): its variants are nobody's to the cross-fade.
    static DRAWS_ON: crate::stylize::StyleDescriptor = crate::stylize::StyleDescriptor::new(
        "utest_draws_on",
        "Draws on",
        crate::stylize::StyleStage::Display,
        never_built,
    )
    .component("utest_draws_on_style")
    .draws_blend(always);

    fn always(
        _: &crate::postprocess::PostProcessConfig,
        _: Option<&crate::style_mask::StyleVariant>,
    ) -> bool {
        true
    }

    fn never_built(_: &crate::stylize::StyleDevice) -> Box<dyn crate::stylize::StylePass> {
        unreachable!("never built")
    }

    #[test]
    fn owners_name_the_style_each_id_draws_in() {
        // The kernel's styles, the test swatch and a style that draws its
        // own blend (pencil stood for both until #1980)
        let mut registry = crate::style_swatch::registry();
        registry.register(&DRAWS_ON).unwrap();
        let swatch = crate::style_swatch::NAME;
        let mut ids = StyleIds::default();
        let off = StyleVariant {
            off: true,
            ..StyleVariant::plain(swatch)
        };
        ids.set(vec![
            (swatch.into(), StyleVariant::plain(swatch)),
            ("glyph_swatch".into(), StyleVariant::plain("glyph_swatch")),
            ("style_swatch{off}".into(), off),
            ("nonesuch".into(), StyleVariant::plain("nonesuch")),
            (
                "utest_draws_on".into(),
                StyleVariant::plain("utest_draws_on"),
            ),
        ]);
        let index = |name: &str| registry.iter().position(|d| d.name == name).unwrap() as u32 + 1;
        let config = crate::postprocess::PostProcessConfig::default();
        let table = owner_table(&config, &ids, &registry);
        assert_eq!(table.len(), 6);
        assert_eq!(table[0], 0, "id 0 is unstyled");
        assert_eq!(table[ids.id(swatch).unwrap() as usize], index(swatch));
        assert_eq!(
            table[ids.id("glyph_swatch").unwrap() as usize],
            index("glyph_swatch")
        );
        assert_eq!(table[ids.id("style_swatch{off}").unwrap() as usize], 0);
        assert_eq!(table[ids.id("nonesuch").unwrap() as usize], 0);
        assert_eq!(
            table[ids.id("utest_draws_on").unwrap() as usize],
            0,
            "a style drawing its own blend is passed over"
        );
    }
}
