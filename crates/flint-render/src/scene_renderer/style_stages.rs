//! The style frame's two places in the post chain (ADR 0143 section 1,
//! #1912): the HDR stage between the scene and bloom, the display stage
//! between the composite and FXAA, and the shared edges before both.
//!
//! The chain (`post_chain.rs`) names no style type. It calls these hooks
//! at its two places and reads back only what is its own: the
//! [`HdrStage`] (the result and whether a style feeds bloom) and the
//! texture the composite draws into when display styles follow it, both
//! [`post_targets`](crate::post_targets) types. The stage ping-pong the
//! styles draw through is the chain's [`StageTargets`], which the
//! [`StyleFrame`](crate::stylize::StyleFrame) borrows; the styles' own
//! textures and built passes are the style frame's ([`StyleFrameState`]).
//!
//! [`HdrStage`]: crate::post_targets::HdrStage
//! [`StageTargets`]: crate::post_targets::StageTargets

use super::SceneRenderer;
use crate::camera::Camera;
use crate::debug::DebugMode;
use crate::post_targets::{HdrStage, PostTexture, StageTarget};
use crate::postprocess::{PostProcessPipeline, PostProcessResources};
use crate::stylize::{Slot, StyleDescriptor, StyleFrame, StyleInput, StylePass, StyleStage};
use std::sync::Arc;

/// The style frame's state for the frame's post chain (#1912): what the
/// chain held for it until then.
#[derive(Default)]
pub(crate) struct StyleFrameState {
    /// Stylize passes whose pipelines exist (#262): built when a style is
    /// first switched on, by `SceneRenderer::ensure_style_resources`.
    pub(crate) set: crate::stylize::StyleSet,
    /// The styles' own textures at this view's size, made the first frame
    /// a style asks (a run with no style makes none). A comic panel's
    /// `ViewSlot` holds its own and swaps it in around its draw; a resize
    /// to a new surface size drops them.
    pub(crate) targets: crate::stylize::StyleTargets,
}

/// One stage's running styles, in order.
type Running<'a> = Vec<(&'a StyleDescriptor, &'a dyn StylePass)>;

/// What the frame's styles read that the chain doesn't make, owned for the
/// frame so the [`StyleStages`] can borrow it: the entity mask and albedo
/// when a style reads them, where each id's entities are, the asset scope.
pub(super) struct StyleStageInputs {
    mask: Option<Arc<PostTexture>>,
    albedo: Option<Arc<PostTexture>>,
    bounds: crate::style_mask::StyleBounds,
    assets: Arc<flint_core::project::AssetScope>,
}

/// A frame's style stages between the chain's passes: the styles each
/// stage runs, the frame they read, and each stage's plan.
pub(super) struct StyleStages<'a> {
    hdr: Running<'a>,
    display: Running<'a>,
    /// `None` when no style of either stage runs.
    frame: Option<StyleFrame<'a>>,
    hdr_steps: Vec<(Slot, Slot)>,
    display_steps: Vec<(Slot, Slot)>,
    /// The display stage's input, the chain's `DisplayIn` (#302)
    display_in: Option<Arc<PostTexture>>,
    /// Whether the composite draws into `display_in` (else into the
    /// chain's own final target, which the stage reads back)
    composite_in: bool,
}

impl SceneRenderer {
    /// The styles each stage runs this frame. The `style` debug view shows
    /// the mask over the plain scene (#334): `mask_view` runs alone, so no
    /// other style's output speckles its hues; and the `edges` view (#349)
    /// shows the edge passes of the style that draws it (ASCII's) over the
    /// plain scene: that style alone, drawing its edge view.
    fn running_styles(&self, stage: StyleStage) -> Running<'_> {
        let solo = (self.debug_state.mode == DebugMode::StyleMask).then_some("mask_view");
        // The `edges` view's style, the one that draws it (#1982)
        let edges = (self.debug_state.mode == DebugMode::StyleEdges)
            .then(|| {
                self.styles
                    .debug_view(DebugMode::StyleEdges)
                    .map(|(d, _)| d.name)
            })
            .flatten();
        let solo = solo.or(edges);
        crate::stylize::solo(
            self.style_frame.set.active(
                stage,
                &self.postprocess_config,
                &self.style_mask.ids,
                &self.styles,
            ),
            solo,
        )
    }

    /// What this frame's styles read that the chain doesn't make: the
    /// entity mask (#263) and albedo (#869), drawn this frame by
    /// `encode_to` while a style that reads them is on, and where each
    /// id's entities are (#385), for styles' scissors, and with the
    /// scissor off too for what a style keeps only around its entities
    /// (#930: ASCII's edge cells).
    pub(super) fn style_stage_inputs(
        &self,
        device: &wgpu::Device,
        resources: &PostProcessResources,
        camera: &Camera,
    ) -> StyleStageInputs {
        let config = &self.postprocess_config;
        let ids = &self.style_mask.ids;
        let mask = self.styles.any_uses_mask(config, ids).then(|| {
            self.style_frame.targets.get(
                device,
                crate::style_mask::MASK_TARGET,
                crate::style_mask::STYLE_MASK_FORMAT,
                resources.width,
                resources.height,
            )
        });
        let albedo = self.styles.any_uses_albedo(config, ids).then(|| {
            self.style_frame.targets.get(
                device,
                crate::style_albedo::ALBEDO_TARGET,
                crate::style_albedo::ALBEDO_FORMAT,
                resources.width,
                resources.height,
            )
        });
        let bounds = if mask.is_some() {
            self.style_bounds(&camera.view_projection_matrix())
        } else {
            crate::style_mask::StyleBounds::default()
        };
        StyleStageInputs {
            mask,
            albedo,
            bounds,
            assets: self.asset_scope(),
        }
    }

    /// The frame's style stages (#262): the styles each runs, logged for
    /// the frame's description (#1084), and the frame every style reads
    /// (each stage sets its own size and format), made only when a style
    /// runs.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn begin_style_stages<'a>(
        &'a self,
        inputs: &'a StyleStageInputs,
        device: &'a wgpu::Device,
        queue: &'a wgpu::Queue,
        pp: &'a PostProcessPipeline,
        resources: &'a PostProcessResources,
        depth_view: &'a wgpu::TextureView,
        depth_key: crate::bind_cache::DepthKey<'a>,
        camera: &Camera,
        scopes: &mut crate::frame_capture::FrameScopes,
    ) -> StyleStages<'a> {
        let config = &self.postprocess_config;
        let hdr = self.running_styles(StyleStage::Hdr);
        let display = self.running_styles(StyleStage::Display);
        // The styles this frame runs, for its description (#1084)
        if let Some(styles) = scopes.log().and_then(|l| l.styles()) {
            for (stage, list) in [("hdr", &hdr), ("display", &display)] {
                styles.extend(
                    list.iter()
                        .map(|(d, _)| crate::frame_capture::StyleDescription {
                            name: d.name.to_string(),
                            stage: stage.to_string(),
                            blend: config.styles.blend(d.name),
                        }),
                );
            }
        }
        let frame = (!hdr.is_empty() || !display.is_empty()).then(|| {
            // This view's frame number, and the chain's run (#1913)
            let (frame, run) = self.style_frame.set.next_frame();
            StyleFrame {
                device,
                queue,
                config,
                descriptor: hdr.first().or(display.first()).unwrap().0,
                styles: &self.styles,
                width: resources.width,
                height: resources.height,
                format: crate::postprocess::HDR_FORMAT,
                depth: depth_view,
                depth_size: [resources.width, resources.height],
                depth_key,
                camera: crate::stylize::StyleCamera {
                    view_proj: camera.view_projection_matrix(),
                    inv_view_proj: camera.inverse_view_projection_matrix(),
                    position: camera.position_array(),
                    near: camera.near,
                    far: camera.far,
                },
                mask: inputs.mask.as_ref().map(|m| &m.view),
                mask_fades: self.style_mask_fades(),
                style_ids: &self.style_mask.ids,
                style_bounds: &inputs.bounds,
                scissor: self.style_mask.scissor,
                edges: None,
                albedo: inputs.albedo.clone(),
                linear_sampler: &pp.linear_sampler,
                // held on twos under a whole-frame motion_hold (#405)
                time: self.post_time(),
                dt: self.style_dt,
                frame,
                run,
                history_epoch: self.style_frame.set.history_epoch(),
                pixels_per_point: self.pixels_per_point,
                scene_dir: self.scene_dir.as_deref(),
                assets: &inputs.assets,
                debug_mode: self.debug_state.mode,
                binds: &resources.binds,
                targets: &self.style_frame.targets,
                stage: &resources.stage,
                snapped_ownership: None,
            }
        });
        StyleStages {
            hdr_steps: crate::stylize::plan(hdr.len(), false),
            hdr,
            display,
            frame,
            display_steps: Vec::new(),
            display_in: None,
            composite_in: false,
        }
    }

    /// Shared geometry edges (#301): once, before either stage, for every
    /// style on this frame that needs them.
    pub(super) fn run_style_edges(
        &self,
        stages: &mut StyleStages<'_>,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scopes: &mut crate::frame_capture::FrameScopes,
        sd: &str,
    ) {
        let Some(frame) = &mut stages.frame else {
            return;
        };
        let both: Vec<_> = stages.hdr.iter().chain(&stages.display).copied().collect();
        let edges =
            self.style_frame
                .set
                .encode_edges(&both, frame, encoder, &mut |label, encoder, run| {
                    self.run_style_part(device, scopes, label, encoder, run, None, None, None)
                });
        frame.edges = edges;
        scopes.note(crate::stylize::edges::EDGE_LABEL, |p| {
            p.reads(&[sd]).writes(&["style edges"]);
        });
    }

    /// The HDR stage: Kuwahara and friends, in linear HDR at scene
    /// resolution, from the chain's HDR buffer through the chain's HDR
    /// ping-pong. What it hands the chain is its result and whether a style
    /// that ran feeds bloom (#300); the chain reads those flags, not the
    /// styles.
    pub(super) fn run_hdr_styles(
        &self,
        stages: &mut StyleStages<'_>,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scopes: &mut crate::frame_capture::FrameScopes,
        resources: &PostProcessResources,
        sd: &str,
    ) -> HdrStage {
        let config = &self.postprocess_config;
        let (hdr, steps) = (&stages.hdr, &stages.hdr_steps);
        // Where each style writes, for a captured frame's taps (#1085)
        let dsts = style_dsts(
            scopes.taps.is_some(),
            hdr,
            steps,
            StyleStage::Hdr,
            "hdr_scene",
            "",
        );
        let result = match &mut stages.frame {
            Some(frame) if !hdr.is_empty() => crate::stylize::run_stage(
                hdr,
                steps,
                frame,
                StyleStage::Hdr,
                encoder,
                StyleInput {
                    view: &resources.hdr_view,
                    id: crate::post_targets::input_id::HDR,
                },
                None,
                self.style_frame.set.blend_pass(),
                self.style_frame.set.ownership(),
                self.style_frame.set.fade(),
                &mut |label, encoder, run| {
                    let dst = dst_of(&dsts, label);
                    let refuse = history_refusal(scopes.knobs.is_some(), hdr, label);
                    let held = held_of(scopes.taps.is_some(), hdr, label);
                    self.run_style_part(device, scopes, label, encoder, run, dst, refuse, held)
                },
            ),
            _ => None,
        };
        log_style_steps(scopes, hdr, steps, StyleStage::Hdr, "hdr_scene", "", sd);
        self.log_skipped_styles(scopes, StyleStage::Hdr, hdr);
        // The target the stage left its result in, by the description's
        // name: the ping its last step wrote
        let result_name = match steps.last() {
            Some(&(_, slot)) if result.is_some() => {
                slot_id(StyleStage::Hdr, slot, "hdr_scene", "hdr_scene")
            }
            _ => "hdr_scene",
        };
        HdrStage {
            feeds_bloom: result.is_some() && hdr.iter().any(|(d, _)| d.feeds_bloom_in(config)),
            result,
            result_name,
        }
    }

    /// Plan the display stage (#262, #302): with display styles on, the
    /// composite draws into the stage's input at output resolution, and
    /// the last style writes what the composite would have. The plan reuses
    /// the input as a ping, and with FXAA on its intermediate as the other
    /// texture, so the stage adds at most one full-size texture to FXAA's
    /// (two without FXAA, from three styles on: in + one ping). The
    /// texture the composite draws into, when it isn't the chain's own
    /// final target.
    pub(super) fn plan_display_styles(
        &self,
        stages: &mut StyleStages<'_>,
        device: &wgpu::Device,
        pp: &PostProcessPipeline,
        resources: &PostProcessResources,
        fxaa_active: bool,
    ) -> Option<Arc<PostTexture>> {
        let (composite_slot, steps) =
            crate::stylize::display_plan(stages.display.len(), fxaa_active);
        stages.display_steps = steps;
        let (width, height) = self.surface_size;
        stages.display_in = (!stages.display.is_empty()).then(|| {
            resources.stage.get(
                device,
                StageTarget::DisplayIn,
                pp.surface_format,
                width,
                height,
            )
        });
        stages.composite_in = stages.display_in.is_some() && composite_slot == Slot::Input;
        stages.display_in.clone().filter(|_| stages.composite_in)
    }

    /// The display stage, after the composite: from the chain's
    /// `DisplayIn` through its display ping into `final_target`, the
    /// surface or FXAA's intermediate (read back only when it's that).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_display_styles(
        &self,
        stages: &mut StyleStages<'_>,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scopes: &mut crate::frame_capture::FrameScopes,
        pp: &PostProcessPipeline,
        final_target: &wgpu::TextureView,
        fxaa_active: bool,
        sd: &str,
    ) {
        let display = &stages.display;
        let steps = &stages.display_steps;
        let last = if fxaa_active { "fxaa_in" } else { "surface" };
        let input_name = StageTarget::DisplayIn.name();
        if let (Some(frame), Some(input)) = (&mut stages.frame, &stages.display_in) {
            let dsts = style_dsts(
                scopes.taps.is_some(),
                display,
                steps,
                StyleStage::Display,
                input_name,
                last,
            );
            frame.width = input.width;
            frame.height = input.height;
            frame.format = pp.surface_format;
            crate::stylize::run_stage(
                display,
                steps,
                frame,
                StyleStage::Display,
                encoder,
                StyleInput {
                    view: &input.view,
                    id: StageTarget::DisplayIn.id(),
                },
                // Read back only when it's FXAA's intermediate
                Some(StyleInput {
                    view: final_target,
                    id: crate::post_targets::input_id::FXAA_IN,
                }),
                self.style_frame.set.blend_pass(),
                self.style_frame.set.ownership(),
                self.style_frame.set.fade(),
                &mut |label, encoder, run| {
                    let dst = dst_of(&dsts, label);
                    let refuse = history_refusal(scopes.knobs.is_some(), display, label);
                    let held = held_of(scopes.taps.is_some(), display, label);
                    self.run_style_part(device, scopes, label, encoder, run, dst, refuse, held)
                },
            );
            log_style_steps(
                scopes,
                display,
                steps,
                StyleStage::Display,
                input_name,
                last,
                sd,
            );
        }
        self.log_skipped_styles(scopes, StyleStage::Display, display);
    }

    /// Log each style that is on but left out of this frame's chain, and
    /// why (#399's blend 0, #406's reveal 0).
    fn log_skipped_styles(
        &self,
        scopes: &mut crate::frame_capture::FrameScopes,
        stage: StyleStage,
        ran: &[(&StyleDescriptor, &dyn StylePass)],
    ) {
        if scopes.log.is_none() {
            return;
        }
        let config = &self.postprocess_config;
        for d in self.styles.iter() {
            if d.stage != stage || !d.is_on(config, &self.style_mask.ids) {
                continue;
            }
            if ran.iter().any(|(r, _)| std::ptr::eq(*r, d)) {
                continue;
            }
            let why = if !config.enabled {
                "post-processing is off".to_string()
            } else if config.styles.blend(d.name) <= 0.0 {
                "blend 0: the chain skips it, the frame is the one without it".to_string()
            } else if !config.styles.shows_in(d.name, config) {
                "not shown this frame (reveal 0, or a tear with no tear)".to_string()
            } else {
                "on but not built yet".to_string()
            };
            scopes.skip(d.label, || why);
        }
    }
}

/// Log what each style of one stage read and wrote, from the plan it ran
/// by (#1084): a step's source and destination slots as target ids.
fn log_style_steps(
    scopes: &mut crate::frame_capture::FrameScopes,
    styles: &[(&StyleDescriptor, &dyn StylePass)],
    steps: &[(Slot, Slot)],
    stage: StyleStage,
    input: &str,
    last: &str,
    sd: &str,
) {
    if scopes.log.is_none() {
        return;
    }
    for ((d, _), (src, dst)) in styles.iter().zip(steps.iter().copied()) {
        let (src, dst) = (
            slot_id(stage, src, input, last),
            slot_id(stage, dst, input, last),
        );
        scopes.note(d.label, |p| {
            p.reads(&[src, sd]).writes(&[dst]);
        });
    }
}

/// Each style of one stage with the target its step writes (#1085), by the
/// description's names: what a captured frame reads as the style ends.
/// Empty, and nothing allocated, unless the frame is `capturing`.
fn style_dsts(
    capturing: bool,
    styles: &[(&StyleDescriptor, &dyn StylePass)],
    steps: &[(Slot, Slot)],
    stage: StyleStage,
    input: &'static str,
    last: &'static str,
) -> Vec<(&'static str, &'static str)> {
    if !capturing {
        return Vec::new();
    }
    styles
        .iter()
        .zip(steps.iter().copied())
        .map(|((d, _), (_, dst))| (d.label, slot_id(stage, dst, input, last)))
        .collect()
}

/// The target `label`'s style writes, from [`style_dsts`].
fn dst_of(dsts: &[(&'static str, &'static str)], label: &str) -> Option<&'static str> {
    dsts.iter().find(|(l, _)| *l == label).map(|(_, d)| *d)
}

/// Why the style drawn as `label` draws once whatever a pass knob's repeat
/// asks (#1317): it keeps history from frame to frame. Asked only while a
/// host has knobs on.
fn history_refusal(
    knobs_on: bool,
    styles: &[(&StyleDescriptor, &dyn StylePass)],
    label: &str,
) -> Option<&'static str> {
    (knobs_on
        && styles
            .iter()
            .any(|(d, p)| d.label == label && p.keeps_history()))
    .then_some(crate::pass_knobs::KEEPS_HISTORY)
}

/// Where the style drawing as `label` notes the textures it holds itself,
/// while the frame is captured (#1161): `None` on every other frame, and for
/// a part that is no style's own (a blend, the ownership cut).
fn held_of<'a>(
    capturing: bool,
    styles: &[(&StyleDescriptor, &'a dyn StylePass)],
    label: &str,
) -> Option<&'a crate::stylize::HeldTargets> {
    if !capturing {
        return None;
    }
    styles
        .iter()
        .find(|(d, _)| d.label == label)
        .and_then(|(_, p)| p.held_targets())
}

/// A style stage's slot as the description names its target: the stage's
/// input, one of its two pings (the chain's [`StageTarget`]s), or where its
/// last style writes.
fn slot_id<'a>(stage: StyleStage, slot: Slot, input: &'a str, last: &'a str) -> &'a str {
    match (slot, stage) {
        (Slot::Input, _) => input,
        (Slot::Ping(n), StyleStage::Hdr) => StageTarget::HdrPing(n).name(),
        (Slot::Ping(n), StyleStage::Display) => StageTarget::DisplayPing(n).name(),
        (Slot::Final, _) => last,
    }
}
