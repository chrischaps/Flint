//! Post-processing, quality and style configuration (ADR 0118, #736): the
//! HDR chain's size and render scale, the drawn and authored post config
//! and its generation, quality tiers and MSAA, building styles' and FXAA's
//! resources, the style text/edge read-outs, and the post clock.

use super::*;

/// A number no other call in this process returns, for
/// [`SceneRenderer::post_config_generation`].
pub(super) fn next_post_config_generation() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl SceneRenderer {
    /// Resize post-processing resources (call on window resize).
    /// `width` x `height` is the surface's size; the HDR chain is that at the
    /// render scale.
    pub fn resize_postprocess(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let same_surface = self.surface_size == (width, height);
        self.surface_size = (width, height);
        let (w, h) = crate::render_scale::scaled_size(width, height, self.render_scale);
        // Stylize targets live in the resources, so they (and every bind
        // group over one) go with the old size (#262). Every bind group
        // does; but when only the render scale moved (`--render-scale
        // auto` stepping, #270) the surface is the same size, so the
        // display-stage targets are too, and they hold ASCII's per-cell
        // history (#277): keep them, and a step doesn't reset it. HDR-stage
        // targets in the set are remade at the new size on their next use.
        // The stage's hand-offs are the chain's (#1912) and the styles'
        // own textures the style frame's: both are kept so, and both go
        // with a new surface size.
        let kept = same_surface
            .then(|| self.postprocess_resources.take())
            .flatten()
            .map(|old| old.stage);
        let mut resources = PostProcessResources::new(device, w, h);
        if let Some(stage) = kept {
            resources.stage = stage;
        }
        self.postprocess_resources = Some(resources);
        if !same_surface {
            self.style_frame.targets = Default::default();
        }
        // Below the surface's size the scene keeps a depth buffer of its own
        // (#122); at scale 1 it draws into the caller's, as it always has.
        if (w, h) == (width, height) {
            self.scaled_depth = None;
            self.depth_upscale = None;
        } else {
            let depth = crate::render_scale::ScaledDepth::new(device, w, h);
            self.depth_upscale = Some(crate::render_scale::DepthUpscale::new(device, &depth));
            self.scaled_depth = Some(std::sync::Arc::new(depth));
        }
        // The recreated resources drop the FXAA intermediate; re-allocate it
        // at the new size when the pass is active (ADR 0050).
        self.ensure_fxaa_resources(device);
    }

    /// Draw the scene at `scale` of the surface's size on each side, and
    /// upscale it in the composite pass (#122). What's drawn over the
    /// finished frame (world lines, world text, the HUD) stays at the
    /// surface's size. Clamped to [`MIN_RENDER_SCALE`]`..=1`; 1, the
    /// default, draws the scene exactly as before. Rebuilds the HDR chain
    /// when the size it gives changes.
    ///
    /// [`MIN_RENDER_SCALE`]: crate::MIN_RENDER_SCALE
    pub fn set_render_scale(&mut self, device: &wgpu::Device, scale: f32) {
        let scale = crate::render_scale::clamp_render_scale(scale);
        if scale == self.render_scale {
            return;
        }
        let (width, height) = self.surface_size;
        let before = crate::render_scale::scaled_size(width, height, self.render_scale);
        self.render_scale = scale;
        if crate::render_scale::scaled_size(width, height, scale) != before {
            self.resize_postprocess(device, width, height);
        }
    }

    /// Keep the `style` debug view's style (`mask_view`) on while that
    /// mode is set, whatever config was set since, and off once it isn't
    /// unless the config asked for it itself.
    pub(super) fn sync_debug_styles(&mut self) {
        let styles = &mut self.postprocess_config.styles;
        if self.debug_state.mode == DebugMode::StyleMask {
            if !styles.is_enabled("mask_view") {
                styles.set_enabled("mask_view", true);
                self.mask_view_forced = true;
            }
        } else if std::mem::take(&mut self.mask_view_forced) {
            styles.set_enabled("mask_view", false);
        }
        // The `edges` view (#349) is drawn by the style that answers it
        // (`StyleDescriptor::debug_view`: ASCII's, #1982), so a scene
        // without it gets it, at its defaults, for the view. With no such
        // style the view is unavailable, and says so once
        let drawer = self
            .styles
            .debug_view(DebugMode::StyleEdges)
            .map(|(d, _)| d.name);
        if self.debug_state.mode == DebugMode::StyleEdges {
            match drawer {
                Some(name) => {
                    if !styles.is_enabled(name) {
                        styles.set_enabled(name, true);
                        self.debug_view_forced = Some(name);
                    }
                }
                None if !self.debug_view_missing_said => {
                    self.debug_view_missing_said = true;
                    tracing::warn!(
                        "the `edges` debug view is drawn by a style, and none this scene can \
                         see draws it: the frame is the plain scene"
                    );
                }
                None => {}
            }
        } else if let Some(name) = self.debug_view_forced.take() {
            styles.set_enabled(name, false);
        }
    }

    /// Bind groups the post chain keeps (its styles' among them). Steady
    /// from frame to frame while nothing new is switched on, so tests can
    /// show a per-frame change makes none (#269).
    pub fn kept_post_binds(&self) -> usize {
        self.postprocess_resources
            .as_ref()
            .map_or(0, |r| r.binds.len())
    }

    /// Bind groups the post chain has made since it was last rebuilt, the
    /// ones it made for a single frame included: a steady frame adds none
    /// once the caller's depth comes with an id (#379).
    pub fn post_binds_made(&self) -> u64 {
        self.postprocess_resources
            .as_ref()
            .map_or(0, |r| r.binds.made())
    }

    /// The render scale [`set_render_scale`](Self::set_render_scale) set.
    pub fn render_scale(&self) -> f32 {
        self.render_scale
    }

    /// The size the scene is drawn at: the HDR chain's, which is the
    /// surface's at scale 1.
    pub fn scene_size(&self) -> (u32, u32) {
        self.postprocess_resources
            .as_ref()
            .map_or(self.surface_size, |r| (r.width, r.height))
    }

    /// Ensure FXAA GPU resources exist. Every frame does this itself
    /// ([`encode_to`](Self::encode_to), #297), as it builds styles; calling
    /// it after setting a config moves the shader compile off the first
    /// frame that draws FXAA. No-op when `fxaa` is disabled — the
    /// default-off path allocates nothing (ADR 0050, Kuwahara lazy pattern).
    pub fn ensure_fxaa_resources(&mut self, device: &wgpu::Device) {
        if !self.postprocess_config.fxaa {
            return;
        }
        if let Some(pp) = &mut self.postprocess_pipeline {
            if pp.fxaa.is_none() {
                pp.fxaa = Some(crate::postprocess::FxaaPipeline::new(
                    device,
                    self.surface_format,
                ));
            }
        }
        if let Some(resources) = &mut self.postprocess_resources {
            if resources.fxaa.is_none() {
                let (w, h) = (resources.width, resources.height);
                resources.fxaa = Some(crate::postprocess::FxaaResources::new(
                    device,
                    w,
                    h,
                    self.surface_format,
                ));
            }
        }
    }

    /// This frame's drawing for the shading boil (#214), from the wooze field.
    pub(crate) fn set_boil(&mut self, boil: flint_core::field_frame::BoilFrame) {
        self.postprocess_config.boil = boil;
        self.authored_postprocess.boil = boil;
    }

    /// The post-processing configuration as set: the scene's look, before
    /// the quality caps. Change a copy and hand it back with
    /// [`set_post_process_config`](Self::set_post_process_config).
    pub fn post_process_config(&self) -> &PostProcessConfig {
        &self.authored_postprocess
    }

    /// The auto exposure meter's state after the last frame submitted
    /// (#1891): `None` before a frame metered. It waits on the GPU, so it
    /// is for tests and tools, never a frame.
    pub fn read_exposure(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Option<crate::auto_exposure::ExposureState> {
        let state = &self.postprocess_resources.as_ref()?.exposure.get()?.state;
        let size = std::mem::size_of::<crate::auto_exposure::ExposureState>() as u64;
        let staging = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("Auto Exposure Read-back"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Auto Exposure Read-back"),
        });
        encoder.copy_buffer_to_buffer(state, 0, &staging, 0, size);
        queue.submit([encoder.finish()]);
        staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        crate::wait_for_gpu(device).ok()?;
        let read = *bytemuck::from_bytes::<crate::auto_exposure::ExposureState>(
            &staging.slice(..).get_mapped_range().ok()?,
        );
        Some(read)
    }

    /// The meter's state as last read back (#1920): the adapted EV and its
    /// target, a frame or two late; `None` while auto exposure is off or
    /// before a reading came. Readings are taken while the GPU timer is on
    /// or a frame was [asked](Self::ask_exposure_reading).
    pub fn exposure_reading(&self) -> Option<crate::auto_exposure::ExposureState> {
        if !self.postprocess_config.auto_exposure {
            return None;
        }
        self.postprocess_resources
            .as_ref()?
            .exposure
            .get()?
            .readout
            .latest()
    }

    /// Read the meter back after the next frame that meters (F4's Exposure
    /// section asks each frame it shows). Never waits on the GPU.
    pub fn ask_exposure_reading(&self) {
        if let Some(pp) = &self.postprocess_pipeline {
            pp.exposure_asks.ask_reading();
        }
    }

    /// Start the next frame's meter from a captured frame's state (#1920,
    /// `ReplayRenderer::exposure`), stepping or settling as that frame did;
    /// `None` meters as a fresh frame does. Taken by the next frame that
    /// meters, so a replay hands it before each draw.
    pub fn import_exposure(&mut self, state: Option<crate::auto_exposure::ExposureReplay>) {
        if let Some(pp) = &self.postprocess_pipeline {
            pp.exposure_asks.import(state);
        }
    }

    /// The configuration drawn: [`post_process_config`](Self::post_process_config)
    /// with the quality settings' caps applied.
    pub fn effective_post_process_config(&self) -> &PostProcessConfig {
        &self.postprocess_config
    }

    /// Set the post-processing configuration. It's drawn under the quality
    /// settings' caps (`set_quality`), which a scene load doesn't lift.
    pub fn set_post_process_config(&mut self, config: PostProcessConfig) {
        self.postprocess_config = crate::quality::mask_post_process(&config, &self.quality);
        self.authored_postprocess = config;
        self.post_config_generation = next_post_config_generation();
    }

    /// Tonemap for an HDR display (#1356): the composite's HDR variant with
    /// `tone`'s curve, into a target of
    /// [`hdr_output::STAGE_FORMAT`](crate::hdr_output::STAGE_FORMAT) (a
    /// window presenting HDR: [`RenderContext::hdr_tone`](crate::RenderContext::hdr_tone)).
    /// `None`, the default, is the SDR composite.
    pub fn set_hdr_tone(&mut self, tone: Option<crate::HdrTone>) {
        if let Some(post) = &mut self.postprocess_pipeline {
            post.set_hdr_tone(tone);
        }
    }

    /// The curve [`Self::set_hdr_tone`] set.
    pub fn hdr_tone(&self) -> Option<crate::HdrTone> {
        self.postprocess_pipeline
            .as_ref()
            .and_then(|p| p.hdr_tone())
    }

    /// A number that changes whenever [`effective_post_process_config`]
    /// may have: a host keeping a copy of it re-reads it only then.
    ///
    /// [`effective_post_process_config`]: Self::effective_post_process_config
    pub fn post_config_generation(&self) -> u64 {
        self.post_config_generation
    }

    /// The quality settings in force; see [`set_quality`](Self::set_quality).
    pub fn quality(&self) -> &crate::quality::QualitySettings {
        &self.quality
    }

    /// Apply runtime quality settings (FlintKart#55) and return them as
    /// applied (clamped). Call between frames, never with a frame's passes
    /// half encoded: an MSAA change rebuilds every scene pipeline and its
    /// targets, a shadow-resolution change the shadow maps, and a render
    /// scale change the HDR chain. Only what changed is rebuilt, so calling
    /// it every frame with the same settings costs nothing.
    ///
    /// - `render_scale` sets the scene's scale as
    ///   [`set_render_scale`](Self::set_render_scale) does (a player stepping
    ///   the scale itself keeps calling that; `render_scale_auto` is the
    ///   player's and ignored here).
    /// - `msaa`: 1 or 4 samples for the scene passes.
    /// - `shadows`, `shadow_resolution`, `shadow_cascades`, `shadow_distance`.
    /// - `post_process`, `bloom`, `ssao`, `ssao_samples`, `fog`,
    ///   `volumetric` cap the post config: off turns the effect off, on
    ///   leaves it as set.
    /// - `lod_scale`, `draw_distance_scale`: the distance levers, as
    ///   [`set_lod_settings`](Self::set_lod_settings) sets them (#1149).
    /// - `features`: each render feature's quality keys (ADR 0141 section
    ///   10, #1783), handed to its knob clamped to the knob's range when it
    ///   differs from the value last applied. A key `quality` leaves out is
    ///   kept as it is; the settings returned hold every key at its value.
    pub fn set_quality(
        &mut self,
        device: &wgpu::Device,
        quality: &crate::quality::QualitySettings,
    ) -> crate::quality::QualitySettings {
        let mut q = quality.clamped();
        let held = std::mem::take(&mut self.quality.features);
        self.apply_feature_quality(&held, &q.features);
        q.features = self.feature_quality();
        self.set_render_scale(device, q.render_scale);
        self.set_msaa(device, q.msaa);
        if q.shadow_resolution != self.shadow_resolution() {
            self.set_shadow_resolution(device, q.shadow_resolution);
        }
        self.set_shadows(q.shadows);
        if let Some(sp) = &mut self.shadow_pass {
            sp.set_cascades(q.shadow_cascades as usize);
            sp.set_distance(q.shadow_distance);
        }
        self.quality = q.clone();
        self.postprocess_config = crate::quality::mask_post_process(&self.authored_postprocess, &q);
        self.post_config_generation = next_post_config_generation();
        q
    }

    /// The MSAA sample count the scene passes draw with.
    pub fn msaa(&self) -> u32 {
        self.pipelines.samples()
    }

    /// How a 4x frame's colour is resolved (#1941): by shader on DX12,
    /// whose own resolve isn't the same twice, by the render pass
    /// everywhere else ([`MsaaResolve::for_backend`]).
    ///
    /// [`MsaaResolve::for_backend`]: crate::MsaaResolve::for_backend
    pub fn msaa_resolve(&self) -> crate::MsaaResolve {
        self.msaa.color_resolve()
    }

    /// Resolve a 4x frame's colour by `how` from the next frame: an A/B of
    /// the two on one backend (tests, and a DX12 driver's resolve checked
    /// again).
    pub fn set_msaa_resolve(&mut self, how: crate::MsaaResolve) {
        self.msaa.set_color_resolve(how);
    }

    /// Draw the scene passes with `samples` MSAA samples, 1 or 4 (anything
    /// else is 1, with a warning). Rebuilds every scene pipeline, whose
    /// sample count is baked in, and drops the MSAA targets so the next
    /// frame makes them at the new count. Bind groups, meshes and textures
    /// are kept: the new pipelines are made against layouts equal to the
    /// old ones, which wgpu (and WebGPU) treat as the same layout.
    pub fn set_msaa(&mut self, device: &wgpu::Device, samples: u32) -> u32 {
        let samples = Self::resolve_sample_count(samples);
        if samples == self.pipelines.samples() {
            return samples;
        }
        self.quality.msaa = samples;
        // The whole set at once, so no pipeline can be left at the old count.
        self.pipelines = self
            .pipelines
            .rebuilt(device, samples, &self.layouts, &mut self.features);

        // The targets are remade at the new count by the next frame.
        self.msaa.drop_targets();
        tracing::info!("[quality] MSAA {samples}x");
        samples
    }

    /// Start building, on worker threads, the pipelines of every stylize
    /// pass `config` switches on that isn't built yet (#1121): a look the
    /// game will show later, not the one it draws now. The frame goes on
    /// drawing meanwhile, and the first frame after a style is ready to
    /// draw with it costs nothing to switch on: ASCII's 15 pipelines took
    /// 1.3 s (Vulkan) to 1.7 s (DX12) on the frame that first drew it. A
    /// frame that needs a style still building waits for it, which is never
    /// longer than building it would have been. Returns the styles started
    /// (none when post-processing is off, or all are built or building).
    /// On the web it builds now, there being no threads: call it where a
    /// hitch is hidden (a loading screen, a fade to black).
    pub fn prepare_styles(
        &mut self,
        device: &wgpu::Device,
        config: &PostProcessConfig,
    ) -> Vec<&'static str> {
        self.prepare_styles_with(device, config, &[])
    }

    /// [`prepare_styles`](Self::prepare_styles), with every stage draw
    /// built for the styles named in `every_draw` (#1159): the blend, the
    /// reveal and the tear, whatever their tables in `config` say now. A
    /// frame otherwise builds each the first time a style's `reveal` lies
    /// between 0 and 1 (Plaintext's tear: 92 ms), its `blend` drops under 1
    /// or it follows the tear. A scene's `[post_process] preload_styles`.
    pub fn prepare_styles_with(
        &mut self,
        device: &wgpu::Device,
        config: &PostProcessConfig,
        every_draw: &[&str],
    ) -> Vec<&'static str> {
        flint_core::scope!("prepare_styles");
        let Some(pp) = &self.postprocess_pipeline else {
            return Vec::new();
        };
        let surface_format = pp.surface_format;
        self.style_frame.set.prepare_with(
            device,
            surface_format,
            config,
            &self.style_mask.ids,
            &self.styles,
            every_draw,
        )
    }

    /// The styles [`prepare_styles`](Self::prepare_styles) has building
    /// that no frame has taken in yet, by name.
    pub fn styles_preparing(&self) -> Vec<&'static str> {
        self.style_frame.set.preparing()
    }

    /// Whether style `name`'s passes are built (prepared or drawn).
    pub fn style_built(&self, name: &str) -> bool {
        self.style_frame.set.is_built(name)
    }

    /// Build the pipelines of every stylize pass the config switches on
    /// that isn't built yet (#262). Every frame does this itself; calling
    /// it after setting a config moves the shader compile off the first
    /// frame that draws the style. A style's textures are made on that
    /// frame.
    ///
    /// Building runs under `catch_unwind` because some GPU drivers (Intel
    /// Skylake) crash with unrecoverable device loss compiling these
    /// shaders; a style that fails stays off and marks the device lost.
    pub fn ensure_style_resources(&mut self, device: &wgpu::Device) {
        flint_core::scope!("ensure_style_resources");
        let Some(pp) = &self.postprocess_pipeline else {
            return;
        };
        let surface_format = pp.surface_format;
        let mut failures = Vec::new();
        for failed in self.style_frame.set.ensure(
            device,
            surface_format,
            &self.postprocess_config,
            &self.style_mask.ids,
            &self.styles,
        ) {
            failures.push(failed);
        }
        // A style built again from a changed shader file (#418) made new
        // buffers: the kept bind groups hold the old ones
        if self.style_frame.set.take_rebuilt() {
            if let Some(resources) = &self.postprocess_resources {
                resources.binds.clear();
            }
        }
        // A user style replaced by an edit (#275) left its old install's
        // groups, which nothing asks for again (#427). Gone is what this
        // renderer's registry no longer holds, never what another renderer
        // replaced (#1271). Asked of whichever view is swapped in, so each
        // comic panel's cache drops them at its draw
        if let Some(resources) = &self.postprocess_resources {
            resources
                .binds
                .evict_gone_installs(|install| self.styles.holds_install(install));
        }
        for failed in failures {
            if failed.is_user() {
                // A user style (ADR 0112) that panicked building is its
                // author's bug, not a lost device: it stays off and says so
                self.styles.report_build_panic(failed.name);
                self.postprocess_config
                    .styles
                    .set_enabled(failed.name, false);
                continue;
            }
            if self.styles.is_game_style(failed.name) {
                // A game's Rust style (#419) whose `create` panicked is the
                // game's bug too: off, said once, the device kept
                tracing::error!(
                    "game style '{}' panicked building its pipelines; it stays off",
                    failed.name
                );
                self.postprocess_config
                    .styles
                    .set_enabled(failed.name, false);
                self.authored_postprocess
                    .styles
                    .set_enabled(failed.name, false);
                continue;
            }
            tracing::warn!(
                "{} style unavailable: GPU driver crashed during shader compilation. \
                 Try updating your graphics drivers.",
                failed.label
            );
            self.postprocess_config
                .styles
                .set_enabled(failed.name, false);
            self.authored_postprocess
                .styles
                .set_enabled(failed.name, false);
            self.device_lost = true;
        }
    }

    /// How many times the shared style edge pass (#301) has been drawn
    /// since this renderer was made: one a frame while any style that
    /// needs the edges is on, however many do.
    /// Have glyph styles (ASCII) keep each frame's character grid as text
    /// (#317), for [`style_text`](Self::style_text). Costs one pass of a
    /// fragment per cell and a copy to the CPU a frame, so it's off unless
    /// asked for. Does nothing without post-processing, where no style runs.
    pub fn set_style_text_capture(&mut self, on: bool) {
        self.style_frame.set.set_text_capture(on);
    }

    /// The character grid style `name` drew in the last frame rendered
    /// with text capture on, once its submission is done (this waits on
    /// the device). `None` if that style draws no glyphs or didn't run.
    pub fn style_text(
        &self,
        device: &wgpu::Device,
        name: &str,
    ) -> Option<crate::stylize::GlyphText> {
        self.style_frame.set.read_text(name, device)
    }

    /// The character grid the last frame drew, of the first style that
    /// keeps one (`StyleDescriptor::keeps_text`, #1982) and drew it: what
    /// `--ascii-text`, flip counts and look measures read, naming no style.
    pub fn drawn_text(&self, device: &wgpu::Device) -> Option<crate::stylize::GlyphText> {
        self.styles
            .text_styles()
            .find_map(|d| self.style_frame.set.read_text(d.name, device))
    }

    pub fn style_edge_runs(&self) -> u64 {
        self.style_frame.set.edge_runs()
    }

    /// How many times the framework's cross-fade (#396) has been drawn:
    /// once after each style it fades, on each frame some mask pixel is
    /// below a blend of 1.
    pub fn style_fade_runs(&self) -> u64 {
        self.style_frame.set.fade_runs()
    }

    /// Validate the configured MSAA sample count (ADR 0058): 1 or 4;
    /// anything else clamps to 1 with a warning.
    pub(super) fn resolve_sample_count(requested: u32) -> u32 {
        match requested {
            1 | 4 => requested,
            other => {
                tracing::warn!(
                    "Unsupported MSAA sample count {} - falling back to 1 (supported: 1, 4)",
                    other
                );
                1
            }
        }
    }

    /// Forget what styles remember of earlier frames (ASCII's temporal
    /// stability, #277): call it when the picture stops following on from
    /// the last one, on a scene change or a camera cut. The next frame is
    /// drawn as if it were the first, auto exposure included: it meters
    /// that frame and settles at once instead of adapting (#1891).
    pub fn reset_style_history(&mut self) {
        self.style_frame.set.reset_history();
        if let Some(resources) = &self.postprocess_resources {
            resources.exposure_settle.ask();
        }
    }

    /// The post time styles, grain and the tear read this frame: the
    /// look clock wrapped as [`motion_hold::post_time`]
    /// (crate::motion_hold::post_time) does, held to the start of its tick
    /// under a whole-frame `[post_process] motion_hold` (#405).
    pub fn post_time(&self) -> f32 {
        let time = crate::motion_hold::post_time(self.look_clock);
        crate::motion_hold::held_time(time, self.postprocess_config.motion_hold)
    }

    /// The style chain's textures (#302): see
    /// [`StyleTargets::summary`](crate::stylize::StyleTargets::summary).
    pub fn style_target_summary(&self) -> crate::stylize::TargetSummary {
        crate::post_targets::TargetSummary::of(
            &self.style_target_entries(),
            self.surface_format,
            self.surface_size.0,
            self.surface_size.1,
        )
    }

    /// Each of the style chain's textures with its size and bytes (#412):
    /// the built-ins' and every user style's targets (`<style>.<target>`,
    /// `.a`/`.b` for a history pair), sorted by name.
    pub fn style_target_entries(&self) -> Vec<crate::stylize::TargetEntry> {
        // The stage's hand-offs are the chain's since #1912, the styles'
        // own textures the style frame's: one listing, as before
        let mut entries = self.style_frame.targets.entries();
        if let Some(r) = &self.postprocess_resources {
            entries.extend(r.stage.entries());
        }
        entries.sort_by(|a, b| a.name.cmp(b.name));
        entries
    }
}
