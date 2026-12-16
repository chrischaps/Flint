//! Frame loop for `PlayerApp` — code-motion sibling of `mod.rs`
//! (player_app decomposition; see the decomposition ADR). Owns per-frame
//! tick (scripts, subsystems, transitions), render, the egui HUD pass,
//! and the stats overlay.

use super::camera_cut;
use super::hud_render::render_draw_commands;
use super::offscreen::HudTarget;
use super::subsystem::{EncodeCtx, FrameCtx};
use super::PlayerApp;
use super::TransitionPhase;
use flint_render::{FrameInputs, View2d};
use std::collections::HashSet;

/// Pixels a point of the HUD's points: egui's, once a window's egui has
/// run. With no window the pinned scale (a playtest's `--pixels-per-point`,
/// #2100) is egui's from its first pass on, so it holds before that pass
/// too, and a playtest that draws nothing still divides by it.
pub(crate) fn hud_scale(windowed: bool, pinned: Option<f32>, egui: f32) -> f32 {
    match (windowed, pinned) {
        (false, Some(ppp)) => ppp,
        _ => egui,
    }
    .max(0.01)
}

impl PlayerApp {
    /// Pixels a point the game pins, or `None` to follow the display's
    /// scale factor. In order: `--pixels-per-point` (#435); else the run's
    /// `--points-wide` / `--points-high`, else the project's `[project.ui]`
    /// (#2113), over the frame's pixels as they are now, so a resize lays
    /// the HUD out again at the points asked for. Every scale read goes
    /// through here: egui's zoom, the renderer's, the scripts' screen and
    /// pointer, and the stage contexts'.
    pub(crate) fn pinned_pixels_per_point(&self) -> Option<f32> {
        if let Some(ppp) = self.launch.pixels_per_point {
            return Some(ppp);
        }
        let layout = self.launch.points.or(self.core.project.ui_points)?;
        let (width, height) = self.frame_pixels();
        Some(layout.pixels_per_point(width, height))
    }

    /// The frame's size in pixels: the window's, else the offscreen
    /// target's (a rendered playtest), else the size the launch was given.
    fn frame_pixels(&self) -> (f32, f32) {
        if let Some(window) = &self.window {
            let size = window.inner_size();
            return (size.width as f32, size.height as f32);
        }
        if let Some(target) = HudTarget::of(self.render_context.as_ref(), self.offscreen) {
            return (target.size[0] as f32, target.size[1] as f32);
        }
        let (width, height) = self.launch.window_size;
        (width as f32, height as f32)
    }

    /// Pin egui's scale to [`pinned_pixels_per_point`](Self::pinned_pixels_per_point)
    /// through its zoom (#435), so glyphs, panels and the HUD are drawn at
    /// it; a scale no longer pinned (a transition into a project with no
    /// `[project.ui]`) gives the zoom back. Before every pass that reads
    /// the window's input, so a resize lays out at the new scale at once.
    pub(super) fn pin_egui_scale(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        let native = (window.scale_factor() as f32).max(0.01);
        match self.pinned_pixels_per_point() {
            Some(ppp) => {
                let zoom = ppp / native;
                if (self.hud.egui_ctx.zoom_factor() - zoom).abs() > 1e-4 {
                    self.hud.egui_ctx.set_zoom_factor(zoom);
                }
                self.hud.zoom_pinned = true;
            }
            None if self.hud.zoom_pinned => {
                self.hud.egui_ctx.set_zoom_factor(1.0);
                self.hud.zoom_pinned = false;
            }
            None => {}
        }
    }

    /// The screen in points as scripts see it (`screen_width()` and
    /// `screen_height()`, and the UI documents' layout): egui's screen, once
    /// it agrees with the window. For egui's first passes its `screen_rect()`
    /// is a 10,000-point placeholder (15,000 once a `--pixels-per-point`
    /// zoom lands on a 1.5x display), and a script sizing its HUD by the
    /// screen asked for lettering 14 to 21 times too big, whose glow wanted
    /// a texture past the GPU's limit (#657). Until egui agrees, it's the
    /// window's size at the scale egui is about to use.
    pub(super) fn script_screen_size(&self) -> (f32, f32) {
        let rect = self.hud.egui_ctx.content_rect();
        let egui_size = (rect.width(), rect.height());
        let Some(window) = &self.window else {
            return self.launch.headless_screen.unwrap_or(egui_size);
        };
        let size = window.inner_size();
        let ppp = self
            .pinned_pixels_per_point()
            .unwrap_or(window.scale_factor() as f32)
            .max(0.01);
        let window_size = (size.width as f32 / ppp, size.height as f32 / ppp);
        let agrees = (egui_size.0 - window_size.0).abs() <= 1.0
            && (egui_size.1 - window_size.1).abs() <= 1.0;
        if agrees || size.width == 0 || size.height == 0 {
            egui_size
        } else {
            window_size
        }
    }

    /// What the frame is drawn with, laid before it is drawn: a look the
    /// scripts or a panel asked for, a look's cross-fade at this game time,
    /// then the scripts' post overrides over both. The window's frame and a
    /// rendered playtest's (#1191) both start here.
    pub(super) fn lay_frame_looks(&mut self) {
        if let Some((look, seconds)) = self.style.pending_look.take() {
            if let Err(e) = self.fade_to_look(look.as_deref(), seconds) {
                tracing::warn!("look: {e}");
            }
        }
        // A look's cross-fade (#496) eases what the two looks differ in, at
        // this frame's game time (#1157), under the scripts' overrides
        // stamped below
        self.lay_look_fade(self.core.clock.total_time);

        // Apply script-driven post-processing overrides before rendering.
        // The Rendering & Effects panel's freeze switch (ADR 0053) skips the
        // stamp entirely so panel edits to contended fields stick; the
        // drained overrides are plain Options re-filled each tick, so nothing
        // piles up and un-freezing resumes on the next script write.
        let pp_stamp_frozen = self.post.debug_freeze;
        if let Some(renderer) = &mut self.scene_renderer {
            if !pp_stamp_frozen && self.post.any() {
                let mut config = renderer.post_process_config().clone();
                self.post.stamp(&mut config);
                renderer.set_post_process_config(config);
            }
        }
    }

    pub(super) fn render(&mut self) {
        flint_core::scope!("render");
        // On Android, window may be None between suspended() and resumed()
        if self.window.is_none() {
            return;
        }
        self.update_render_scale();
        // `--pixels-per-point` (#435) or a layout in points (#2113) pins
        // egui's scale with the renderer's (`renderer_pixels_per_point`),
        // so a capture's glyphs and panels are the same size on any display
        // and a HUD the same share of any window
        self.pin_egui_scale();
        self.lay_frame_looks();
        // The presented frame as a PNG (#583): a capture line on the
        // expression socket, `--record`. Nothing at all while neither asks
        #[cfg(not(target_arch = "wasm32"))]
        self.take_capture_asks();
        // A picture asked larger than the window (#2353) is drawn first, in
        // its own submission, so the window's HUD pass is egui's last
        #[cfg(not(target_arch = "wasm32"))]
        self.draw_scaled_pictures();
        #[cfg(not(target_arch = "wasm32"))]
        let grab = (!self.frame_grabs.idle())
            .then(|| self.frame_grabs.has_asks().then(|| self.capture_line_dir()));
        // The web's pictures (#2351): the same copies, offered as downloads
        #[cfg(target_arch = "wasm32")]
        let pictures = !self.web_pictures.idle();
        let Some(context) = &self.render_context else {
            return;
        };
        let Some(renderer) = &mut self.scene_renderer else {
            return;
        };

        // The wait for the image is the swapchain's, not the renderer's
        // (#1123): a compositor stall reads as `elsewhere`. A field borrow,
        // as below: `context` is held.
        let acquired = {
            flint_core::scope!("acquire");
            self.stats.perf.acquire(&context.surface)
        };
        let output = match acquired {
            Ok(output) => output,
            Err(flint_render::SurfaceError::Lost | flint_render::SurfaceError::Outdated) => {
                return;
            }
            Err(e) => {
                tracing::warn!("Surface error: {:?}", e);
                return;
            }
        };

        let view = context.frame_view(&output.texture);

        // Every panel applies its edits and reads back what it shows (#744):
        // one loop, no panel asked its name, by the run's debug HUD (#1559).
        // What they tell the player comes back through `PanelHost`.
        // The panels are held out of the resources while they sync, so a
        // panel finds its package's state there by type (#1616), the
        // particles' among them (#1622)
        let panels = match self.hud.debug {
            Some(_) => self.core.resources.remove::<flint_package::DebugPanels>(),
            None => None,
        };
        if let (Some(hud), Some(mut panels)) = (self.hud.debug.as_mut(), panels) {
            flint_core::scope!("sync_debug_panels", panels.len());
            let mut host = flint_package::panels::PanelHost {
                particles_render: self.particles_render_enabled,
                ..Default::default()
            };
            hud.sync(
                &mut panels,
                &mut flint_package::panels::PanelCtx {
                    world: &mut self.core.world,
                    scene_path: &self.core.scene_path,
                    renderer: &mut *renderer,
                    device: &context.device,
                    camera: &mut self.camera,
                    resources: &mut self.core.resources,
                    host: &mut host,
                },
            );
            self.core.resources.insert(panels);
            if let Some(freeze) = host.freeze_scripts {
                self.post.debug_freeze = freeze;
            }
            if let Some(look) = host.look {
                self.style.pending_look = Some((look, host.look_seconds));
            }
            self.particles_render_enabled = host.particles_render;
        }

        // F2's stats show the GPU's time too (ADR 0108), as does the perf
        // readout unless it was asked not to (#120): time the frame while
        // either is up. Timing the game turned on stays on after.
        if self.stats.view == super::StatsView::Full
            || (self.stats.perf.readout && self.stats.perf.gpu_wanted)
            || self.stats.perf.trace.is_some()
            || self.stats.report.is_some()
        {
            if !renderer.gpu_timing() {
                self.stats.gpu_timing =
                    renderer.set_gpu_timing(&context.device, &context.queue, true);
            }
        } else if self.stats.gpu_timing {
            renderer.set_gpu_timing(&context.device, &context.queue, false);
            self.stats.gpu_timing = false;
        }

        // The whole frame (scene, HUD, the GPU timer's resolve) goes into
        // one encoder and one submission (#139): on the web each submission
        // crosses into JS.
        let mut encoder = context
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Frame Encoder"),
            });
        // A frame capture (#1086): the renderer describes this frame and
        // copies each pass's targets as it goes
        #[cfg(not(target_arch = "wasm32"))]
        let capture_adapter = self
            .frame_captures
            .armed()
            .then(|| context.adapter.get_info());
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(info) = &capture_adapter {
            let targets = super::frame_capture::Targets::of(context, &output.texture, info);
            self.frame_captures.arm(renderer, &targets);
        }
        // A scene of comic panels draws each panel's camera, submitting all
        // but the last itself (#880, ADR 0120); one view is one submission
        renderer.encode_frame_to(
            &context.device,
            &context.queue,
            &mut encoder,
            // With its id, so bind groups over it are kept (#379)
            context.depth_target(),
            &self.camera,
            &view,
            Some(&self.core.world),
        );
        // A second look drawn over part of the frame, before the HUD (the
        // Living Props A/B split, #238)
        if !self.core.subsystems.is_empty() {
            let mut ctx = EncodeCtx {
                encoder: &mut encoder,
                device: &context.device,
                queue: &context.queue,
                // The frame as drawn so far: the swapchain's, or the HDR
                // stage (#1356)
                output: context.frame_texture(&output.texture),
                depth_view: &context.depth_view,
                formats: (context.view_format, context.frame_copy_format()),
                renderer: &mut *renderer,
                world: &self.core.world,
                camera: &self.camera,
                resources: &mut self.core.resources,
            };
            self.core.subsystems.post_encode(&mut ctx);
        }
        // A field borrow, not `perf_mark`: `context` is still held.
        self.stats.perf.mark(super::perf::Phase::Render);
        let perf = &mut self.stats.perf;
        self.core
            .subsystems
            .take_times(|took| perf.record_subsystems(super::perf::Phase::Render, took));

        // A picture asked for without the HUD (#2349): the frame as the
        // scene left it, copied before the HUD pass
        #[cfg(not(target_arch = "wasm32"))]
        if grab.is_some() {
            flint_core::scope!("frame_grab");
            self.frame_grabs.before_hud(
                &context.device,
                &mut encoder,
                &output.texture,
                context.surface_copyable,
                super::frame_grab::GrabClock {
                    game_time: self.core.clock.total_time,
                    stepped: self.core.clock.frame_step.is_some(),
                },
            );
        }
        #[cfg(target_arch = "wasm32")]
        if pictures {
            flint_core::scope!("frame_grab");
            self.web_pictures.before_hud(
                &context.device,
                &mut encoder,
                &output.texture,
                context.surface_copyable,
            );
        }

        // A sprite asked for without the HUD (#2354): the frame as the
        // scene left it, copied on the GPU before the HUD pass
        if let (true, Some(egui_renderer)) =
            (self.hud.captured.waiting(), self.hud.egui_renderer.as_mut())
        {
            flint_core::scope!("capture_to_sprite");
            self.hud.captured.copy(
                &context.device,
                &mut encoder,
                &output.texture,
                context.surface_copyable,
                false,
                egui_renderer,
            );
        }

        // Render egui HUD overlay on top of the 3D scene
        // HUD draws into a non-sRGB view of the same texture (see
        // RenderContext::hud_view) so egui blends in display space.
        let hud_view = context.hud_view(&output.texture);
        self.render_hud(&hud_view, &mut encoder);
        // Presenting HDR, the HUD and the stage become the swapchain image
        // here (#1356); nothing on the sRGB swapchain
        if let Some(context) = &self.render_context {
            context.finish_frame(&mut encoder, &output.texture);
        }
        if let (Some(context), Some(renderer)) = (&self.render_context, &mut self.scene_renderer) {
            // A captured frame's HUD and bone palettes, in its encoder (#1086)
            #[cfg(not(target_arch = "wasm32"))]
            if capture_adapter.is_some() {
                let device = &context.device;
                self.frame_captures
                    .host_pass(renderer, device, &mut encoder, &output.texture);
                self.frame_captures
                    .record_replay(renderer, device, &mut encoder, &self.core.world);
            }
            // The recorder's GPU track (#1097): this frame's scopes carry
            // its index, to be laid beside it when they come back
            let tracing = flint_core::profile::COMPILED_IN && self.stats.perf.trace.is_some();
            if let (true, Some(timer)) = (tracing, renderer.gpu_timer_mut()) {
                timer.trace(true);
                timer.set_frame_tag(flint_core::profile::frame() as u64);
            }
            // A sprite asked for with the HUD (#2354): the frame as shown
            if let (true, Some(egui_renderer)) =
                (self.hud.captured.waiting(), self.hud.egui_renderer.as_mut())
            {
                flint_core::scope!("capture_to_sprite");
                self.hud.captured.copy(
                    &context.device,
                    &mut encoder,
                    &output.texture,
                    context.surface_copyable,
                    true,
                    egui_renderer,
                );
            }
            // The frame as shown, scene and HUD, copied for a capture line
            // or the recording (#583), in the same encoder
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(dir) = &grab {
                flint_core::scope!("frame_grab");
                let at = super::frame_grab::GrabClock {
                    game_time: self.core.clock.total_time,
                    stepped: self.core.clock.frame_step.is_some(),
                };
                let place = super::frame_grab::GrabPlace {
                    capture_dir: dir.as_deref(),
                    scene_path: &self.core.scene_path,
                };
                self.frame_grabs.before_submit(
                    &context.device,
                    &mut encoder,
                    &output.texture,
                    context.surface_copyable,
                    at,
                    &place,
                );
            }
            #[cfg(target_arch = "wasm32")]
            if pictures {
                flint_core::scope!("frame_grab");
                self.web_pictures.before_submit(
                    &context.device,
                    &mut encoder,
                    &output.texture,
                    context.surface_copyable,
                );
            }
            // Its GPU time comes back under its number in the history, to
            // be laid on its own record a frame or two on (#1104)
            if let Some(timer) = renderer.gpu_timer_mut() {
                timer.set_frame_index(self.stats.perf.gpu_frame_index());
            }
            renderer.encode_gpu_timings(&context.device, &mut encoder);
            {
                flint_core::scope!("submit");
                context.queue.submit(std::iter::once(encoder.finish()));
            }
            renderer.frame_submitted();
            // Its map asked for, and earlier ones polled, never waited on
            #[cfg(not(target_arch = "wasm32"))]
            if grab.is_some() {
                flint_core::scope!("frame_grab_poll");
                self.frame_grabs.submitted();
                self.frame_grabs.poll(&context.device);
            }
            #[cfg(target_arch = "wasm32")]
            if pictures {
                self.web_pictures.submitted();
            }
            if let (true, Some(trace), Some(timer)) = (
                tracing,
                self.stats.perf.trace.as_deref_mut(),
                renderer.gpu_timer_mut(),
            ) {
                trace.tracks.gpu(timer.take_traced(), timer.timestamps());
            }
            // The GPU times read back this frame, each onto the frame it
            // timed in the history
            for time in renderer.take_gpu_frame_times() {
                self.stats.perf.gpu_time(time.index, time.ms);
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                if let Some(info) = &capture_adapter {
                    let targets = super::frame_capture::Targets::of(context, &output.texture, info);
                    // The particles the frame drew are its feature's section
                    // of the inputs kept before `prepare` (#1738)
                    let facts = super::frame_capture::FrameFacts {
                        world: &self.core.world,
                        scene_path: &self.core.scene_path,
                        project: &self.core.project,
                        index: self
                            .stats
                            .perf
                            .recording()
                            .then(|| self.stats.perf.under_way_index()),
                        game_time: self.core.clock.total_time,
                        dt: self.core.clock.delta_time,
                    };
                    if let Some(line) = self.frame_captures.submitted(renderer, &targets, &facts) {
                        self.hud.key_note.say("capture", &line);
                    }
                    self.stats.perf.capturing();
                }
                // A capture on its way back: polled, never waited on
                let timed = self.core.script.timing();
                if self.frame_captures.poll(
                    renderer,
                    &context.device,
                    &context.queue,
                    &self.stats.perf,
                    self.stats.hitches.hitches(),
                    timed,
                ) {
                    self.stats.perf.capturing();
                }
                // A capture handed to its writer gets the trace beside it
                self.traces_into_captures();
            }
        }
        self.say_frame_captures();
        // Pictures written since, as scripts' events (#2349)
        #[cfg(not(target_arch = "wasm32"))]
        self.hear_pictures();
        #[cfg(target_arch = "wasm32")]
        self.hear_web_pictures();
        // Sprites captured this frame, drawable from the next (#2354)
        self.hear_sprites();
        self.perf_mark(super::perf::Phase::Hud);

        // Capture the composited frame (scene + HUD) before it is presented.
        self.capture.last_frame_time = Some(self.core.run_time());
        if let Some(path) = self.capture_path_due() {
            flint_core::scope!("screenshot");
            // The read-back waits on the GPU and the PNG is written here, on
            // the frame: noted, so the hitch it makes names it rather than
            // reading as time elsewhere (#1129)
            let _shot = flint_core::frame_notes::begin(
                flint_core::frame_notes::NoteKind::Screenshot,
                || flint_core::project::shown(&path),
            );
            match self.write_screenshot(&output.texture, &path) {
                Ok(shot) => {
                    self.capture.written += 1;
                    self.capture.shots.push(shot);
                }
                Err(reason) => {
                    tracing::warn!("screenshot: {reason}");
                    self.capture.note_failure(reason);
                }
            }
        }
        // An input script's `screenshot <file>` lines (#1191)
        for path in self.capture.take_scripted() {
            let _shot = flint_core::frame_notes::begin(
                flint_core::frame_notes::NoteKind::Screenshot,
                || flint_core::project::shown(&path),
            );
            match self.write_screenshot(&output.texture, &path) {
                Ok(shot) => self.capture.shots.push(shot),
                Err(reason) => {
                    tracing::warn!("screenshot: {reason}");
                    self.capture.scripted_failures.push(reason);
                }
            }
        }

        if let Some(context) = &self.render_context {
            flint_core::scope!("present");
            context.queue.present(output);
            // The page holds Begin until the first frames are built (#1349)
            #[cfg(target_arch = "wasm32")]
            super::web_startup::frame_presented(&context.queue);
        }
        let presented = web_time::Instant::now();
        // A load's first frame is on screen: its table (#1092)
        self.frame_presented_for_loads();
        self.stats.perf.presented_at(presented);
        self.perf_mark(super::perf::Phase::Present);
        #[cfg(target_arch = "wasm32")]
        self.show_perf();
        #[cfg(not(target_arch = "wasm32"))]
        self.print_perf();

        if let Some(exit_after) = self.capture.exit_after {
            if self.core.run_time() >= super::PERF_SKIP_SECS {
                // `--perf-report`'s GPU passes: every frame from here (#1093)
                if self.stats.report.is_some() {
                    if let Some(timer) =
                        self.scene_renderer.as_mut().and_then(|r| r.gpu_timer_mut())
                    {
                        if !timer.tallying() {
                            timer.tally(true);
                        }
                    }
                }
                self.capture.perf_frames += 1;
                self.capture.perf_time += self.core.clock.delta_time;
                self.capture
                    .perf_pacing
                    .record(self.core.clock.delta_time, presented);
                if let Some(renderer) = &self.scene_renderer {
                    let stats = renderer.collect_stats();
                    self.capture.perf_draws += stats.draw_calls as u64;
                    self.capture.perf_entity_draws += stats.entity_draws as u64;
                    self.capture.perf_culled += stats.culled_draws as u64;
                    self.capture.perf_lod_culled += stats.lod_culled_draws as u64;
                    self.capture.perf_shadow_triangles += stats.shadow_triangles as u64;
                    self.capture.perf_triangles += stats.triangles as u64;
                    if stats.gpu_frame_ms > 0.0 {
                        self.capture.perf_gpu_ms += stats.gpu_frame_ms as f64;
                        self.capture.perf_gpu_frames += 1;
                    }
                    self.capture.perf_gpu_calls += stats.gpu_calls;
                    if stats.gpu_calls.created() > 0 {
                        self.capture.perf_gpu_creating += 1;
                    }
                }
            }
            // A shot that's due but failed waits for its retries (#639).
            // The run's clock: a prewarmed scene's take counts from frame 1
            let now = self.core.run_time();
            // A script's `quit_game()` this frame has already said it (#659).
            if now >= exit_after && !self.capture.shot_pending(now) && !self.outcome.exit_requested
            {
                self.outcome.exit_requested = true;
                self.print_exit_report();
            }
        }
    }

    /// `--exit-after`'s report, at its time or at a script's `quit_game()`
    /// before it (#659).
    pub(super) fn print_exit_report(&mut self) {
        // Headless perf figure: average frame time over the run, so a
        // scene change can be A/B'd without watching the overlay.
        // The lines and `--perf-report`'s file both come from these (#1093)
        let numbers = self.exit_numbers();
        if let Some(n) = &numbers {
            let (frames, avg_ms) = (n.frames, n.mean_ms());
            // The run's figures as fields too, for `--log-format json` (#716)
            tracing::info!(
                target: "report",
                frames,
                avg_ms = (avg_ms * 100.0).round() / 100.0,
                fps = (10_000.0 / avg_ms).round() / 10.0,
                "[perf] {frames} frames over {:.2} s after t={:.0}: avg {avg_ms:.2} ms/frame ({:.1} fps)",
                n.secs,
                super::PERF_SKIP_SECS,
                1000.0 / avg_ms
            );
            // How even they were: a mean hides bursts (#406); the F2
            // overlay's main figures, averaged, so a capture can compare
            // draw counts and culling headlessly (H9); the GPU's time when
            // the frames were timed (--stats, ADR 0108), which under vsync
            // reads high on an idle GPU's clocks (#380)
            let present = self
                .render_context
                .as_ref()
                .map(|c| c.present_mode_in_use());
            let note = n.gpu.map_or(String::new(), |g| {
                super::perf::gpu_vsync_note(present, g.mean_ms as f32, avg_ms as f32)
            });
            // The last is the GPU memory the renderer holds as the run ends
            // (#1091), the report's `gpu_memory` (#1429)
            for line in n.lines(&note) {
                tracing::info!(target: "report", "{line}");
            }
            // That GPU total leaves out the scopes that read zero (#1316)
            if n.gpu.is_some() {
                if let Some(why) = self.gpu_timestamps_unusable() {
                    tracing::warn!(target: "report",
                        "[perf] {}: {why}, so the GPU total counts only the scopes that read",
                        flint_render::TIMESTAMPS_UNAVAILABLE
                    );
                }
            }
        }
        // The run's hitches (#1079): a mean hides the one long frame. The
        // log's last lines are written now, with the frames after them
        // that there are.
        if self.stats.perf.recording() {
            self.stats.watch.finish();
            for line in self.stats.watch.report() {
                tracing::info!(target: "report", "{line}");
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.write_perf_report(numbers.as_ref());
        for line in self.subsystem_report() {
            tracing::info!(target: "report", "{line}");
        }
        // Every script error of the run, each once with its count (#693)
        for line in self.core.script.errors().summary() {
            tracing::info!(target: "report", "{line}");
        }
        // The input script's expect and wait lines (#714): what's left is
        // not reached, then a line each that failed
        let now = self.core.run_time();
        if let Some(script) = &mut self.capture.input_script {
            if script.has_checks() {
                script.finish(now);
                for line in super::input_checks::summary(script.outcomes()) {
                    tracing::info!(target: "report", "{line}");
                }
            }
        }
    }

    /// Decide whether this frame should be written to disk, and to where.
    ///
    /// Single-shot: the first frame at or after `capture.at`. Interval mode:
    /// the first frame at or after `capture.at`, then every `every` seconds,
    /// numbered `<stem>_0001.<ext>`, `<stem>_0002.<ext>`, ...
    pub(super) fn capture_path_due(&mut self) -> Option<std::path::PathBuf> {
        let base = self.capture.path.clone()?;
        let now = self.core.run_time();
        // Tolerance so `--screenshot-at` means the frame at that time: 210 steps of
        // 1/60 add up to a hair under 3.5, and the next frame is a step too late.
        let reached = now + 1e-6 >= self.capture.at;
        match self.capture.every {
            None => {
                if self.capture.taken || !reached {
                    return None;
                }
                self.capture.taken = true;
                Some(base)
            }
            Some(every) => {
                if !self.capture.taken {
                    if !reached {
                        return None;
                    }
                    self.capture.taken = true;
                    self.capture.next_due = now;
                }
                // Tolerance so `--screenshot-every` equal to `--frame-step`
                // writes every frame instead of losing some to rounding.
                if now + 1e-6 < self.capture.next_due {
                    return None;
                }
                self.capture.sequence += 1;
                self.capture.next_due = now + every.max(1.0 / 240.0);
                Some(numbered_capture_path(&base, self.capture.sequence))
            }
        }
    }

    /// Read the swapchain texture back and save it as a PNG; the reason
    /// it couldn't, if it couldn't (#639).
    fn write_screenshot(
        &self,
        texture: &wgpu::Texture,
        path: &std::path::Path,
    ) -> Result<super::ShotWritten, String> {
        let Some(context) = &self.render_context else {
            return Err("no render context".into());
        };
        if !context.surface_copyable {
            return Err(format!(
                "skipped {}: the surface has no COPY_SRC usage on this adapter",
                path.display()
            ));
        }
        let pixels = context
            .read_surface_rgba(texture)
            .map_err(|e| format!("read-back of {} failed: {e}", path.display()))?;
        self.save_screenshot(pixels, texture.width(), texture.height(), path)
    }

    /// Save a frame's RGBA pixels as a PNG at `path`, its folder made: the
    /// window's screenshots and a rendered playtest's (#1191).
    pub(super) fn save_screenshot(
        &self,
        pixels: Vec<u8>,
        width: u32,
        height: u32,
        path: &std::path::Path,
    ) -> Result<super::ShotWritten, String> {
        let img = image::RgbaImage::from_raw(width, height, pixels)
            .ok_or_else(|| format!("pixel buffer size mismatch for {}", path.display()))?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
        }
        img.save(path)
            .map_err(|e| format!("failed to save {}: {e}", path.display()))?;
        let at = self.core.run_time();
        tracing::info!(
            "screenshot written: {} ({width}x{height} at t={at:.2}s)",
            path.display(),
        );
        Ok(super::ShotWritten {
            path: path.to_path_buf(),
            at,
            width,
            height,
        })
    }

    pub(super) fn tick(&mut self) {
        flint_core::scope!("tick");
        // A frame begins: the frame history's clock (#120, #1076).
        self.stats.perf.begin_frame();
        use super::perf::Phase;

        // The page's Begin click and the browser's pointer lock (#102).
        #[cfg(target_arch = "wasm32")]
        self.sync_pointer_lock();

        {
            flint_core::scope!("poll_devices");
            // Pads are held while a text field has focus (ADR 0110), before
            // they're polled.
            self.gate_gamepads();

            // The touch controls' layout follows the window and page (#133).
            self.sync_touch_controls();
            // The phone's latest tilt, and Begin's rest (#2404)
            #[cfg(target_arch = "wasm32")]
            super::web_tilt::drain(&mut self.input);

            // Before the clock ticks: a subsystem that reads the pads its own
            // way does it here (the rhythm session's capture drain, ADR 0018),
            // and the player polls them only while none holds them.
            super::game_core::run_stage(self, super::subsystem::Stage::Clock, None);
            if !self.pads_lent {
                self.poll_gamepad_events();
            } else if let Some(read) = &mut self.frame_read {
                // Given back, the pads start over as a fresh gilrs does
                read.reader.forget_all();
            }
        }

        // Advance game clock. Its tick measured the frame just closed: that
        // is the history's newest frame, which is judged now (#1076).
        self.core.clock.tick();
        let mut found = 0;
        if self.stats.perf.recording() {
            flint_core::scope!("frame_history");
            self.stats
                .perf
                .clock_ticked(super::frame_history::ClockSample::of(&self.core.clock));
            self.stats.perf.game_time(self.core.clock.total_time);
            found = self.stats.hitches.observe(&self.stats.perf);
            // `--perf-report`'s phase and script totals (#1093), and its
            // mean frame with the hitch frames apart (#1414): the `found`
            // hitches are the newest the detector holds
            if let Some(report) = &mut self.stats.report {
                let hitches = self.stats.hitches.hitches();
                let found_at = || hitches.iter().rev().take(found).map(|h| h.index);
                report
                    .totals
                    .add_closed(&self.stats.perf, super::PERF_SKIP_SECS, |i| {
                        found_at().any(|h| h == i)
                    });
            }
            // The hitch log, the exit report's counts and the gate (#1079)
            self.stats
                .watch
                .observe(found, &self.stats.hitches, &self.stats.perf);
        }
        // Frame captures (#1086): a hitch just found, a time reached
        self.frame_capture_triggers(found);
        // `--trace-on-hitch` (#1097), a few frames after it
        self.trace_triggers(found);
        if self
            .launch
            .hold_at
            .is_some_and(|t| self.core.run_time() >= t)
            && self.core.clock.frame_step != Some(0.0)
        {
            self.core.clock.frame_step = Some(0.0);
            tracing::info!("game time held at {:.3} s", self.core.clock.total_time);
        }

        // `--stats`: the overlay starts open, and F2 can still close it.
        if std::mem::take(&mut self.capture.show_stats) {
            let view = match self.capture.stats_view {
                super::StatsView::Off => super::StatsView::Full,
                view => view,
            };
            self.set_stats_view(view);
        }

        // Scripted input due by now (`--input-script`), before anything reads it.
        // Keys and the pointer go the way a real keyboard's and mouse's do:
        // egui first (ADR 0082, 0097), then the debug keys (H9) and InputState.
        // Its `expect` and `wait` lines (#714) ask the game as it stands
        // before this frame's step.
        let drawn = self.capture.last_frame_time.is_some();
        if let Some(script) = &mut self.capture.input_script {
            flint_core::scope!("input_script");
            if self.core.event_log.is_none() && script.has_checks() {
                self.core.event_log = Some(Vec::new());
            }
            // The last frame drawn, for a `frame` line (#1191): the HUD's
            // draw list and, once a frame has been drawn, its renderer
            let probe = super::input_probe::CoreProbe {
                core: &self.core,
                frame: super::input_probe::FrameSeen {
                    hud: &self.hud.draw_commands,
                    renderer: self.scene_renderer.as_ref().filter(|_| drawn),
                },
            };
            // The run's clock (#1760): a script's times count from frame 1
            let now = self.core.run_time();
            let applied = script.apply_probed(now, &mut self.input, &probe);
            for event in applied.events {
                self.scripted_event(event);
            }
        }

        // The game's frame (ADR 0117 decision 4): the stages, with this
        // window's part in them (`impl FrameHost for PlayerApp` below)
        super::game_core::step(self);

        // The built-in `screenshot` action (#2349): this frame, HUD in
        self.screenshot_key();

        // Script audio/cursor frame overrides, then per-frame input clear
        {
            flint_core::scope!("finish_frame");
            self.finish_frame();
        }
        self.stats.perf.fixed_steps(self.core.fixed_steps);
        self.perf_mark(Phase::Sync);
    }

    pub(super) fn run_extension_pre_updates(&mut self) {
        flint_core::scope!("run_extension_pre_updates");
        self.each_extension(|ext, ctx| {
            ext.pre_update(ctx);
            false
        });
    }

    /// `f` for each extension in the order they were added, with an
    /// `ExtensionCtx` over the player's fields, until one returns `true`
    /// (which this returns). Events they fire join the frame's bus. With no
    /// extension it returns at once.
    pub(super) fn each_extension(
        &mut self,
        mut f: impl FnMut(
            &mut dyn crate::extension::PlayerExtension,
            &mut crate::extension::ExtensionCtx,
        ) -> bool,
    ) -> bool {
        if self.extensions.is_empty() {
            return false;
        }
        let mut fired_events = Vec::new();
        let rays = self
            .scene_renderer
            .as_ref()
            .map(|r| r.ray_scene())
            .unwrap_or_default();
        let mut taken = false;
        // The window's device, else a rendered playtest's (#2288)
        let offscreen = self.offscreen;
        for ext in &mut self.extensions {
            let device = self
                .render_context
                .as_ref()
                .map(|c| (&c.device, &c.queue))
                .or(offscreen.map(|g| (&g.device, &g.queue)));
            let gpu = match (&mut self.scene_renderer, device) {
                (Some(renderer), Some((device, queue))) => Some(crate::extension::ExtensionGpu {
                    renderer,
                    device,
                    queue,
                }),
                _ => None,
            };
            let mut ctx = crate::extension::ExtensionCtx {
                world: &mut self.core.world,
                clock: &self.core.clock,
                input: &self.input,
                camera: &self.camera,
                gpu,
                persist: &mut self.core.store,
                resources: &mut self.core.resources,
                rays: rays.clone(),
                scene_tables: &self.scene.tables,
                fired_events: &mut fired_events,
                cursor_captured: self.focus.cursor_captured,
                script: &mut self.core.script,
            };
            if f(ext.as_mut(), &mut ctx) {
                taken = true;
                break;
            }
        }
        // Onto the frame's bus, so collect_game_events hands them to scripts
        // and audio this frame (or the next, from a later stage).
        for event in fired_events {
            self.core.events.push(event);
        }
        taken
    }

    pub(super) fn finish_frame(&mut self) {
        // A script's master low-pass is the audio package's, at
        // `Stage::Sync` (#1619)

        // A menu put the touch controls away, or play brought them back.
        if let Some(enabled) = self.core.script_requests.touch_controls.take() {
            self.input.touch_controls_mut().set_enabled(enabled);
        }
        // A script made the device as held its rest (#2404)
        if std::mem::take(&mut self.core.script_requests.tilt_recenter) {
            self.input.tilt_recenter();
        }

        // A script's set_lod_scale moved the distance levers (#56), which
        // are the quality keys lod_scale and draw_distance_scale (#1149):
        // the quality in force follows, so get_quality() reads them too.
        if let Some(renderer) = &mut self.scene_renderer {
            let lod = self.core.script_requests.lod_scale.take();
            let draw = self.core.script_requests.draw_distance_scale.take();
            let mut s = renderer.lod_settings();
            if lod.is_some() || draw.is_some() {
                s.lod_scale = lod.unwrap_or(s.lod_scale);
                s.draw_distance_scale = draw.unwrap_or(s.draw_distance_scale);
                renderer.set_lod_settings(s);
                s = renderer.lod_settings();
                self.quality.settings.lod_scale = s.lod_scale;
                self.quality.settings.draw_distance_scale = s.draw_distance_scale;
                self.core
                    .script
                    .set_quality_state(self.quality.settings.clone());
            }
            self.core
                .script
                .set_lod_state(s.lod_scale, s.draw_distance_scale);
        }

        // Apply cursor capture request from scripts (skipped while a debug
        // panel is open — the panel needs the mouse).
        if let Some(capture) = self.core.script_requests.cursor_captured.take() {
            let panel_open = self.panels_open() > 0;
            if capture && !panel_open && !self.focus.cursor_captured {
                self.capture_cursor();
            } else if !capture && self.focus.cursor_captured {
                self.release_cursor();
            }
        }

        // Debounced save of the persistent store (1 s after the last change,
        // or now if a script called persist_save()).
        self.flush_persistent_store(false, "debounce");

        // Clear per-frame input state
        self.input.end_frame();
    }

    /// The asset makers' frame (procgen's budgeted queue), as the frame
    /// runs it (tests).
    #[cfg(test)]
    pub(super) fn tick_procgen(&mut self) {
        use super::game_core::FrameHost;
        let (core, lent) = self.lend();
        core.tick_asset_makers(lent);
    }

    /// Hot reload of user styles' descriptions (#275, natively): a few
    /// times a second, look for edited or new `styles/*.shader.toml`, and
    /// read the scene's settings again for each style that changed, since
    /// its tables were checked against the old parameters. The WGSL files
    /// are polled by the styles themselves.
    fn poll_user_styles(&mut self) {
        flint_core::scope!("poll_user_styles");
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::sync::atomic::{AtomicU32, Ordering};
            static FRAMES: AtomicU32 = AtomicU32::new(0);
            if FRAMES.fetch_add(1, Ordering::Relaxed) % 15 != 0 {
                return;
            }
            let scope = self.kept_asset_scope();
            let reload = self.core.styles.reload_changed_for(&scope);
            for message in &reload.messages {
                tracing::warn!("{message}");
            }
            if !reload.changed() {
                return;
            }
            // A description read again may take other fields: the scene's
            // components of the styles it touched are checked against the
            // new schema, as `bind_scene` checked them at load (#556)
            let touched: Vec<String> = reload
                .replaced
                .iter()
                .chain(&reload.added)
                .cloned()
                .collect();
            for warning in flint_render::stylize::component_schema::user_style_component_warnings(
                &self.core.world,
                &self.core.styles,
                &scope.project.allow,
                Some(&touched),
            ) {
                tracing::warn!("{warning}");
            }
            // The renderer draws the new installs from the next frame
            if let Some(renderer) = &mut self.scene_renderer {
                renderer.set_styles(self.core.styles.clone());
            }
            // What the scene authors, with --style over it, so a reloaded
            // style a word names keeps the word's settings (#328)
            let authored = self.scene_post_config();
            if let Some(renderer) = &mut self.scene_renderer {
                let mut config = renderer.post_process_config().clone();
                flint_render::stylize::refresh_settings(&mut config, &authored, &reload);
                renderer.set_post_process_config(config);
            }
        }
    }

    fn sync_renderer(&mut self) {
        flint_core::scope!("sync_renderer");
        self.poll_user_styles();

        // The camera is final for the frame: a cut (a teleport, a jump to a
        // new shot) means the picture no longer follows on from the last
        // one, so styles that keep history start over (#343)
        let cut = self.style.camera_cut.observe(
            camera_cut::Shot::of(&self.camera),
            self.core.clock.delta_time as f32,
        );
        if cut {
            if let Some(renderer) = &mut self.scene_renderer {
                renderer.reset_style_history();
            }
        }

        // Particles packed, camera-sorted, for the upload (ADR 0068): the
        // particles package's system, through the kernel's point (#1622)
        if self.particles_render_enabled && self.scene_renderer.is_some() {
            if let Some(particles) = particles_mut(&mut self.core.resources) {
                particles.pack(Some(self.camera.position_array()));
            }
        }
        // The subsystems' and the frame's inputs (#739)

        // The frame's inputs, and the world read into the draw lists (#739)
        let ppp = self.renderer_pixels_per_point();
        // The window's device, or a rendered playtest's (#1191)
        let gpu = match (&self.render_context, self.offscreen) {
            (Some(c), _) => (&c.device, &c.queue),
            (None, Some(g)) => (&g.device, &g.queue),
            (None, None) => return,
        };
        let Some(renderer) = &mut self.scene_renderer else {
            return;
        };
        // A hull on a dynamic body foams with the velocity the solver gave
        // it (#749): the ocean package's share of the inputs, below
        // (#1741); the rest have their drawn motion differenced
        let mut inputs = FrameInputs {
            // The look clock (the ocean package's waves among it) runs on
            // the clock scripts see via total_time(), keeping a script's
            // ocean_height() on the drawn sea, and so do held poses (#405),
            // the grass and the post time
            time: self.core.clock.total_time,
            // History styles decay by game time (#342), so a --frame-step
            // capture settles alike at any step
            dt: self.core.clock.delta_time as f32,
            // --style-time holds the post time, as `flint render`'s does (#328)
            look_time: self.launch.style_time.map(f64::from),
            pixels_per_point: ppp,
            view_2d: View2d::of(&self.camera),
            world_lines: &self.hud.world_lines,
            style_field: self.hud.style_field.shapes(),
            ..Default::default()
        };
        // The deprecated render mode (#746), lent to the render features
        // (the ocean package's sea, #1741): a frame behind its drain, as
        // the stamp that sets it lands after this
        if let Some(mode) = self.post.shown_mode() {
            inputs.features.give(mode);
        }
        // What the subsystems draw: the boil, shallow wooze, woozy grass
        let frame = FrameCtx {
            camera: &self.camera,
            boil_on: renderer.post_process_config().boil_on,
        };
        // Its own `subsystems` scope, each one's inside (#2259)
        self.core.subsystems.frame_inputs(&frame, &mut inputs);
        // The particles as packed this frame, lent to the particles
        // package's render feature (#1738); F4 may switch them off
        if self.particles_render_enabled {
            lend_particles(&self.core.resources, &mut inputs.features);
        }
        // A frame being captured keeps what it was drawn with (#1086)
        if self.frame_captures.take_for_frame() {
            // The core's fields and each render feature's section (#1737)
            self.frame_captures
                .keep_inputs(renderer.frame_inputs_state(&inputs, &self.core.world));
        }
        renderer.prepare(gpu.0, gpu.1, &self.core.world, &inputs);
        // Next frame's scripts cast against what this one draws (ADR 0105).
        self.core.script.set_ray_scene(renderer.ray_scene());
    }

    /// Physical pixels per logical point the renderer draws at: the
    /// window's scale factor, which changes when it moves to another
    /// monitor, unless `--pixels-per-point` (#435) or a layout in points
    /// (#2113) pins it. Styles sized in points (ASCII cells, #265) follow it.
    /// With no window (a rendered playtest) it is the pinned scale or 1,
    /// as egui's offscreen input has it (#2100).
    fn renderer_pixels_per_point(&self) -> f32 {
        let native = self
            .window
            .as_ref()
            .map_or(1.0, |w| w.scale_factor() as f32);
        self.pinned_pixels_per_point().unwrap_or(native)
    }

    fn drain_post_overrides(&mut self) {
        // Script post-processing overrides for this frame (the commands
        // are in by now: both drains run before this), in place of last
        // frame's, with what a subsystem filled in at the procgen stage (the
        // rhythm ladder's values, ADR 0021). DoF is script-owned (ADR 0027);
        // scene loads reset the sticky config from the def.
        self.post.take_from(&mut self.core.script_requests);
    }

    pub(super) fn render_hud(
        &mut self,
        target_view: &wgpu::TextureView,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        self.render_hud_pass(target_view, encoder, None);
    }

    /// The HUD pass into `target_view`: the window's (or a rendered
    /// playtest's) frame, or with `picture` a picture drawn larger than it
    /// (#2353), whose pass runs before the window's in the same frame: no
    /// input events, egui's last time (so nothing animates on), the
    /// target's size at `scale` times the window's pixels a point, no GPU
    /// timer scope and nothing said to the window. What a frame keeps is
    /// left for the window's pass: the draw lists, world text, F2's
    /// smoothing and its overlay note.
    pub(super) fn render_hud_pass(
        &mut self,
        target_view: &wgpu::TextureView,
        encoder: &mut wgpu::CommandEncoder,
        picture: Option<super::pictures::PictureHud<'_>>,
    ) {
        flint_core::scope!("render_hud");
        // The first pass to draw an F2 view lays out what it shows and
        // uploads the glyphs that takes: the pass is timed as a note, so a
        // hitch it makes names the overlay rather than the game's HUD (#1129)
        let opened = picture.is_none()
            && self.stats.view.is_open()
            && self.stats.view != self.stats.drawn_view;
        if picture.is_none() {
            self.stats.drawn_view = self.stats.view;
        }
        let view = self.stats.view;
        let _overlay = opened.then(|| {
            flint_core::frame_notes::begin(flint_core::frame_notes::NoteKind::StatsOverlay, || {
                match view {
                    super::StatsView::Graph => "opened (graph)",
                    _ => "opened",
                }
                .to_string()
            })
        });
        // Lazy-load any sprite textures referenced by draw commands
        // (must happen before egui_winit borrow)
        self.load_pending_sprites();
        // The F1 card's table (#717), while the subsystems are here to ask
        let key_table = self.hud.key_table_open.then(|| self.debug_key_table());
        // The pass knobs, worded only while F2's full overlay shows (#1412)
        let pass_knobs = (view == super::StatsView::Full)
            .then(|| self.pass_knob_words())
            .flatten();

        // The window's target, or a rendered playtest's (#1191), which has
        // no window: egui's input is then the target's size and no events
        let Some(mut target) = HudTarget::of(self.render_context.as_ref(), self.offscreen) else {
            return;
        };
        // egui's scale for this pass: a picture's is its own; the window's
        // is the last pass's, unless that pass was a picture's
        let window_points = self
            .hud
            .points_before_picture
            .take()
            .unwrap_or_else(|| self.hud.egui_ctx.pixels_per_point());
        let pass_points = match &picture {
            Some(p) => {
                target.size = p.size;
                target.depth_view = p.depth_view;
                self.hud.points_before_picture = Some(window_points);
                window_points * p.scale
            }
            None => window_points,
        };
        let pinned = self.pinned_pixels_per_point();
        let window = self.window.as_ref();
        let mut egui_winit = match window {
            Some(_) => match self.hud.egui_winit.as_mut() {
                Some(state) => Some(state),
                None => return,
            },
            None => None,
        };

        let mut raw_input = match (&picture, &mut egui_winit, window) {
            (Some(p), _, _) => {
                super::pictures::picture_input(&self.hud.egui_ctx, window_points, p.scale)
            }
            (None, Some(state), Some(window)) => state.take_egui_input(window),
            _ => super::offscreen::raw_input(target.size, pinned.unwrap_or(1.0)),
        };
        // Under --frame-step egui runs on the game clock too (#435): its
        // animations (a header opening, a tooltip fading) would otherwise
        // follow the wall clock, and a slow capture frame would land them
        // somewhere else on every run. A picture's pass keeps the last
        // pass's time
        if let (None, Some(step)) = (&picture, self.core.clock.frame_step) {
            raw_input.time = Some(self.core.clock.total_time);
            raw_input.predicted_dt = step as f32;
        }

        let draw_commands = std::mem::take(&mut self.hud.draw_commands);
        let mut extensions = std::mem::take(&mut self.extensions);
        let mut subsystems = std::mem::take(&mut self.core.subsystems);
        // The run's debug HUD and its panels, out for the pass (#1559)
        let mut debug_hud = self.hud.debug.take();
        let mut debug_panels =
            super::debug_panels::panels_mut_of(&mut self.core.resources).map(std::mem::take);
        let view_proj = self.camera.view_projection_matrix();
        let (ui_textures, captured) = (&self.hud.textures, &self.hud.captured);
        let sprite_id = |name: &str| {
            captured
                .id(name)
                .or_else(|| ui_textures.get(name).map(|t| t.id()))
        };
        let ui_fonts = &self.hud.fonts;
        let ui_fonts_warned = &mut self.hud.fonts_warned;
        let text_halos = &mut self.hud.text_halos;
        text_halos.begin_frame();
        let key_note = &mut self.hud.key_note;

        // World text needs the frame's depth to be drawn against.
        let world_texts = match picture {
            Some(_) => self.hud.world_texts.clone(),
            None => std::mem::take(&mut self.hud.world_texts),
        };
        let text_view = (!world_texts.is_empty()
            && self
                .scene_renderer
                .as_ref()
                .is_some_and(|r| r.frame_depth_ready()))
        .then(|| super::world_text::TextView {
            view_proj: self.camera.view_projection_matrix(),
            eye: self.camera.position_array(),
            screen: [
                target.size[0] as f32 / pass_points,
                target.size[1] as f32 / pass_points,
            ],
            px_per_point: pass_points,
        });
        let mut laid_text = Vec::new();

        let touch_widgets = self.input.touch_controls().widgets();
        let touch_opacity = self.input.touch_controls().opacity();

        let stats_view = self.stats.view;
        let show_stats = stats_view == super::StatsView::Full;
        // The adapter, and on DX12 its shader compiler (#912)
        let gpu_label = if show_stats {
            flint_render::gpu_select::adapter_short(&target.adapter_info())
        } else {
            String::new()
        };
        let stats_data = if show_stats {
            self.scene_renderer.as_ref().map(|r| {
                let mut stats = r.collect_stats();
                // FPS smoothing: rolling window of delta_time samples, one
                // a frame (a picture's pass adds none)
                if picture.is_none() {
                    self.stats.frame_times.push_back(self.core.clock.delta_time);
                }
                while self.stats.frame_times.len() > 60 {
                    self.stats.frame_times.pop_front();
                }
                let avg_dt: f64 = self.stats.frame_times.iter().sum::<f64>()
                    / self.stats.frame_times.len().max(1) as f64;
                stats.fps = (1.0 / avg_dt) as f32;
                stats.frame_time_ms = (avg_dt * 1000.0) as f32;
                if let Some(ctx) = &self.render_context {
                    stats.resolution = [ctx.config.width, ctx.config.height];
                    stats.device_memory = flint_render::gpu_counts::device_memory(&ctx.device);
                }
                // A frame that made GPU objects is one frame of the
                // overlay: keep it, so the row can say it (#1091)
                if stats.gpu_calls.created() > 0 {
                    self.stats.last_gpu_objects =
                        Some((self.core.clock.total_time, stats.gpu_calls));
                }
                stats
            })
        } else {
            None
        };
        let last_gpu_objects = self
            .stats
            .last_gpu_objects
            .filter(|_| show_stats)
            .map(|(at, calls)| (self.core.clock.total_time - at, calls));
        // Each style texture's row (#561), only while the full overlay
        // shows: closed, nothing is read or allocated
        let style_target_rows = match (&stats_data, self.scene_renderer.as_ref()) {
            (Some(stats), Some(r)) if stats.style_targets > 0 => {
                super::stats_view::style_target_rows(&r.style_target_entries())
            }
            _ => Vec::new(),
        };
        // The frame-time graph's frames and counters (#1078), while F2
        // shows anything and the run has a debug HUD to draw it: nothing is
        // read or allocated otherwise
        let clock = &self.core.clock;
        let mut graph = if debug_hud.is_some() {
            self.stats.overlay_graph(|| {
                // The display's refresh: the budget line
                clock.vsync_period().or_else(|| {
                    let mhz = window?.current_monitor()?.refresh_rate_millihertz()?;
                    (mhz > 0).then(|| 1000.0 / mhz as f64)
                })
            })
        } else {
            None
        };

        // What the corner cards show (the debug HUD's): the scripts that
        // fail (#693), the styles that don't compile or load, from the
        // registry they came from (#742)
        let styles = &self.core.styles;
        let script_errors = self.core.script.errors();

        // A real frame: its texture updates are uploaded below (#944)
        // egui's frame: script UI, the game's, the debug panels (#1096)
        let mut full_output = {
            flint_core::scope!("egui_run");
            #[allow(clippy::disallowed_methods)]
            let full_output = self.hud.egui_ctx.run_ui(raw_input, |ui| {
                let ctx = &ui.ctx().clone();
                // Layers, back to front: script UI, game egui, debug panels.
                // Script UI first: it shares the background layer with any game
                // panels, so issuing it first puts those panels in front of it
                // (see render_draw_commands). Items a script pushed over the
                // UI go on their own Middle layer, above the game's panels and
                // windows and below the debug panels (ADR 0085).
                render_draw_commands(
                    ctx,
                    &draw_commands,
                    &sprite_id,
                    ui_fonts,
                    ui_fonts_warned,
                    text_halos,
                );

                // World text is laid out here, so the glyphs it needs go up
                // with this pass's font atlas.
                if let Some(view) = &text_view {
                    laid_text = super::world_text::lay_out(
                        ctx,
                        &world_texts,
                        view,
                        ui_fonts,
                        ui_fonts_warned,
                        text_halos,
                    );
                }

                // The game's own egui, on the root Ui (PlayerExtension::ui,
                // ADR 0121). Its panels sit on the background layer and its
                // windows on Middle, both below the debug panels, which float
                // on Foreground.
                crate::extension::draw_ui(&mut extensions, ui);

                // On-screen touch controls (#133), over the game's UI.
                super::touch_overlay::paint(ctx, &touch_widgets, touch_opacity);

                // The subsystems' own (which preset is where, while two living
                // props presets are compared, #238)
                subsystems.ui(ui);

                // The debug HUD's panels (#1559): what they paint in the
                // world (the Living Props pose overlay, #218), then the open
                // ones in their columns, a game's drawn by its extension
                let debug_width = match (debug_hud.as_mut(), debug_panels.as_mut()) {
                    (Some(hud), Some(panels)) => hud.ui(flint_package::hud::HudUi {
                        ctx,
                        panels,
                        view_proj,
                        draw: &mut |panel, ui| {
                            super::debug_panels::draw_panel(panel, &mut extensions, ui)
                        },
                    }),
                    _ => 0.0,
                };

                // F2's graph is the debug HUD's to draw
                {
                    let mut graph = match (graph.as_mut(), debug_hud.as_mut()) {
                        (Some(graph), Some(hud)) => Some((graph, hud)),
                        _ => None,
                    };
                    match (stats_view, stats_data.as_ref()) {
                        (super::StatsView::Full, Some(stats)) => render_stats_overlay(
                            ctx,
                            stats,
                            last_gpu_objects,
                            OverlayWords {
                                style_targets: &style_target_rows,
                                gpu: &gpu_label,
                                pass_knobs: pass_knobs.as_deref(),
                            },
                            graph.as_mut(),
                            debug_width,
                        ),
                        (super::StatsView::Graph, _) => {
                            render_graph_overlay(ctx, graph.as_mut(), debug_width)
                        }
                        _ => {}
                    }
                }

                // On the web, above the page's wordmark in the same corner
                // (index.html's `.mark`, two lines at bottom 20px; #415)
                // The debug keys' card (F1, #717), and a debug key's note (#367)
                // over everything
                if let Some(table) = &key_table {
                    super::debug_keys::paint_key_table(ctx, table);
                }
                key_note.paint(ctx, 16.0);

                // The script card in the corner, the style card above it,
                // and what a style's cap left out above that
                if let Some(hud) = debug_hud.as_mut() {
                    let inset = if cfg!(target_arch = "wasm32") {
                        52.0
                    } else {
                        0.0
                    };
                    hud.cards(
                        ctx,
                        &flint_package::hud::Cards {
                            script_errors,
                            styles,
                            inset,
                        },
                    );
                }
            });
            full_output
        };

        self.hud.draw_commands = draw_commands;
        self.extensions = extensions;
        self.core.subsystems = subsystems;
        self.hud.debug = debug_hud;
        if let (Some(panels), Some(home)) = (
            debug_panels,
            super::debug_panels::panels_mut_of(&mut self.core.resources),
        ) {
            *home = panels;
        }
        // Fonts exist from here on; measure_text may now lay text out for real.
        self.hud
            .egui_fonts_ready
            .store(true, std::sync::atomic::Ordering::Relaxed);
        // The font atlas of the pass that built the fonts (#2237) goes up first
        let textures = std::mem::take(&mut full_output.textures_delta);
        full_output.textures_delta = self.hud.pending_textures.take_before(textures);

        if let (None, Some(state), Some(window)) = (&picture, egui_winit, window) {
            state.handle_platform_output(window, full_output.platform_output);
        }

        let (paint_jobs, glyphs) = {
            flint_core::scope!("egui_tessellate");
            let paint_jobs = self
                .hud
                .egui_ctx
                .tessellate(full_output.shapes, full_output.pixels_per_point);
            let glyphs = text_view
                .map(|view| super::world_text::tessellate(&self.hud.egui_ctx, laid_text, &view))
                .unwrap_or_default();
            (paint_jobs, glyphs)
        };

        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: target.size,
            pixels_per_point: full_output.pixels_per_point,
        };

        let mut egui_renderer = self.hud.egui_renderer.take().unwrap();

        // A pass knob may skip the HUD's drawing (#1317); it blends over
        // the frame, so it never repeats
        let ui_times = self.scene_renderer.as_mut().map_or(1, |r| {
            r.pass_times("UI", Some(flint_render::pass_knobs::DRAWS_OVER_THE_FRAME))
        });
        // The HUD's GPU time, with the renderer's phases (ADR 0108), and its
        // debug group for GPU debuggers (#1083).
        // A picture's encoder is its own submission: it opens no scope of
        // the frame's timer
        let ui_scope = (ui_times > 0).then(|| {
            let timer = match picture {
                Some(_) => None,
                None => self.scene_renderer.as_mut().and_then(|r| r.gpu_timer_mut()),
            };
            flint_render::gpu_labels::begin(timer, encoder, "UI")
        });

        {
            flint_core::scope!("egui_upload", paint_jobs.len());
            for (id, deltas) in &full_output.textures_delta.set {
                for image_delta in deltas {
                    egui_renderer.update_texture(target.device, target.queue, *id, image_delta);
                }
            }

            egui_renderer.update_buffers(
                target.device,
                target.queue,
                encoder,
                &paint_jobs,
                &screen_descriptor,
            );
        }

        // World text goes under the HUD, against the scene's depth.
        if !glyphs.is_empty() && ui_scope.is_some() {
            let pipeline = self.hud.world_text_pipeline.get_or_insert_with(|| {
                super::world_text::WorldTextPipeline::new(target.device, target.hud_format)
            });
            pipeline.draw(
                target.device,
                target.queue,
                encoder,
                target_view,
                target.depth_view,
                &glyphs,
                &egui_renderer,
            );
        }

        if ui_scope.is_some() {
            let render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("HUD Render Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load, // overlay on top of 3D
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            let mut render_pass = render_pass.forget_lifetime();
            flint_core::scope!("egui_encode");
            egui_renderer.render(&mut render_pass, &paint_jobs, &screen_descriptor);
        }

        if let Some(ui_scope) = ui_scope {
            let timer = match picture {
                Some(_) => None,
                None => self.scene_renderer.as_mut().and_then(|r| r.gpu_timer_mut()),
            };
            flint_render::gpu_labels::end(timer, encoder, ui_scope);
        }

        for id in &full_output.textures_delta.free {
            egui_renderer.free_texture(id);
        }
        // Applied above: egui 0.36 asserts when a delta drops unhandled (#944)
        full_output.textures_delta.clear();

        self.hud.egui_renderer = Some(egui_renderer);
    }

    /// What the debug HUD's panels draw in the world this frame (#1559):
    /// each panel's own `DebugPanel::world_lines` (#1837), such as the
    /// ocean package's CPU/GPU parity probe (#749), on the clock the
    /// renderer's waves run on.
    fn add_panel_world_lines(&mut self) {
        let (Some(hud), Some(panels)) = (
            self.hud.debug.as_mut(),
            super::debug_panels::panels_mut_of(&mut self.core.resources),
        ) else {
            return;
        };
        let view = flint_package::hud::WorldView {
            world: &self.core.world,
            time: self.core.clock.total_time,
            eye: self.camera.position_array(),
            forward: self.camera.forward_vector(),
        };
        hud.world_lines(panels, &view, &mut self.hud.world_lines);
    }

    /// `--debug-mode` on a renderer just made (#1770): a shading mode is
    /// the renderer's; a package's view goes in the run's `ShownViews`,
    /// drawn from the first frame (its panel turns it off).
    pub(super) fn lay_debug_mode(&mut self, renderer: &mut flint_render::SceneRenderer) {
        use flint_package::debug_view::{DebugChoice, ShownViews};
        match self.launch.debug_mode {
            Some(DebugChoice::Shading(mode)) => renderer.set_debug_mode(mode),
            Some(DebugChoice::View(name)) => {
                tracing::info!(target: "player", "debug view: {name}");
                self.core
                    .resources
                    .get_or_insert_with(ShownViews::default)
                    .set(name, true);
            }
            None => {}
        }
    }

    /// The lines of every package's debug view the run shows (#1770), on
    /// the package's live state, after the scripts' and the panels'. One
    /// lookup a frame when none is shown.
    fn add_debug_view_lines(&mut self) {
        use flint_package::debug_view::{ShownViews, ViewCx, ViewEye};
        let shown = match self.core.resources.get::<ShownViews>() {
            Some(shown) if !shown.0.is_empty() => shown.clone(),
            _ => return,
        };
        let Some(views) = crate::packages::registry().debug_views() else {
            return;
        };
        for view in views.0.iter().filter(|v| shown.shows(v.name)) {
            let mut cx = ViewCx {
                world: &mut self.core.world,
                resources: &mut self.core.resources,
                live: true,
                models: None,
                eye: ViewEye {
                    position: self.camera.position_array(),
                    forward: self.camera.forward_vector(),
                },
                out: &mut self.hud.world_lines,
            };
            (view.draw)(&mut cx);
        }
    }
}
/// The player's part in the game's frame (ADR 0117 decision 4): what
/// `game_core::step` calls back, in the order it does.
impl super::game_core::FrameHost for PlayerApp {
    fn lend(&mut self) -> (&mut super::game_core::GameCore, super::game_core::Lent<'_>) {
        let offscreen = self.offscreen;
        (
            &mut self.core,
            super::game_core::Lent {
                input: &mut self.input,
                camera: &mut self.camera,
                renderer: self.scene_renderer.as_mut(),
                // The window's device, else a rendered playtest's (#2288):
                // what a stage uploads (tracks, grass, made assets) is then
                // drawn offscreen as in a window
                gpu: self
                    .render_context
                    .as_ref()
                    .map(|c| (&c.device, &c.queue))
                    .or(offscreen.map(|g| (&g.device, &g.queue))),
                pixels_per_point: self.hud.egui_ctx.pixels_per_point(),
                cursor_captured: self.focus.cursor_captured,
                scene_file_writable: self.launch.scene_file_writable,
                note: &mut self.hud.key_note,
                pads: Some(super::subsystem::Pads::new(
                    &mut self.gilrs,
                    &mut self.pad_rumble,
                    &mut self.pads_lent,
                )),
                quit: Some(&mut self.outcome.exit_requested),
            },
        )
    }

    fn core(&mut self) -> &mut super::game_core::GameCore {
        &mut self.core
    }

    fn before_events(&mut self) {
        // Advance transition phase timing
        {
            flint_core::scope!("advance_transition");
            self.advance_transition();
        }
        // Game extensions, before anything below reads the world
        self.run_extension_pre_updates();
    }

    /// A scope of their own, and a time beside the subsystems' (#2259): a
    /// game's Rust told apart from the packages'.
    fn extensions_at(&mut self, stage: super::subsystem::Stage) {
        if self.extensions.is_empty() {
            return;
        }
        flint_core::scope!("extensions", stage.label());
        let start = self.core.subsystems.timing().then(web_time::Instant::now);
        self.each_extension(|ext, ctx| {
            ext.update(stage, ctx);
            false
        });
        if let Some(start) = start {
            self.core
                .subsystems
                .extensions_took(stage.label(), start.elapsed());
        }
    }

    fn extension_takes(&mut self, command: &flint_script::context::ScriptCommand) -> bool {
        self.each_extension(|ext, ctx| ext.script_command(command, ctx))
    }

    fn phase_done(&mut self, phase: super::perf::Phase) {
        self.perf_mark(phase);
        // Every phase can call scripts (on_update, on_draw_ui, animation
        // ends, scene changes): what each called is this frame's (#703)
        // Empty, and no allocation, unless script timing is on (`--perf`)
        let times = self.core.script.take_times();
        if !times.is_empty() {
            self.stats.perf.record_scripts(&times);
        }
        // ... and inside each callback, its functions (#1100)
        let functions = self.core.script.take_function_times();
        if !functions.is_empty() {
            self.stats.perf.record_functions(&functions);
        }
    }

    fn window_for_scripts(&mut self) {
        // Transition state for script access
        let script = &mut self.core.script;
        match &self.transition_phase {
            TransitionPhase::Idle => {
                script.set_transition_state(-1.0, "idle");
            }
            TransitionPhase::Exiting { elapsed, .. } => {
                script.set_transition_state(*elapsed as f64, "exiting");
            }
            TransitionPhase::Loading { .. } => {
                script.set_transition_state(1.0, "loading");
            }
            TransitionPhase::Entering { elapsed } => {
                script.set_transition_state(*elapsed as f64, "entering");
            }
        }
        // The look drawn now (#497): F4's pick and a script's set_look
        // already said so; this hears a game that set it by hand
        self.publish_look();
        let (screen_w, screen_h) = self.script_screen_size();
        let pinned = self.pinned_pixels_per_point();
        let script = &mut self.core.script;
        script.set_screen_size(screen_w, screen_h);
        // Cursor in the same logical-point space as screen_width()/draw_*:
        // InputState holds physical pixels, egui's ppp is the window scale.
        {
            let ppp = hud_scale(
                self.window.is_some(),
                pinned,
                self.hud.egui_ctx.pixels_per_point(),
            );
            let (mx, my) = self.input.mouse_position;
            script.set_mouse_position(mx as f32 / ppp, my as f32 / ppp);
        }
        script.set_cursor_captured(self.focus.cursor_captured);

        // Sync loaded chunk IDs so scripts can query is_chunk_loaded()
        let chunk_ids: HashSet<String> = self.loaded_chunks.keys().cloned().collect();
        script.set_loaded_chunk_ids(chunk_ids);

        // The sounds' clocks (#658, #1000) are the audio package's, the
        // music clock and the conducted snapshot the music subsystem's:
        // each set at `Stage::PreScripts`, just before this
    }

    fn host_command(&mut self, command: flint_script::context::ScriptCommand) {
        flint_script::host::apply(self, command);
    }

    fn script_ui_drawn(&mut self) {
        flint_core::scope!("collect_script_ui");
        // Collect draw commands for this frame (scripts + data-driven UI)
        let mut commands = self.core.script.drain_draw_commands();
        let (screen_w, screen_h) = self.script_screen_size();
        let ui_commands = self
            .core
            .script
            .generate_ui_draw_commands(screen_w, screen_h);
        commands.extend(ui_commands);
        self.hud.draw_commands = commands;

        // Depth-tested world lines (ADR 0083) render with this frame's
        // scene, handed over with its inputs
        self.hud.world_lines = self.core.script.drain_world_lines();
        // The style field (#859), on_update's shapes and on_draw_ui's
        self.hud.style_field = self.core.script.drain_style_field();
        // The panels' own lines draw with them (a parity probe, #749, #1837)
        self.add_panel_world_lines();
        // And each package's debug view the run shows (#1770)
        self.add_debug_view_lines();
        // World text (ADR 0104) is laid out in the HUD's egui pass.
        self.hud.world_texts = self.core.script.drain_world_texts();
    }

    fn late_models(&mut self) {
        self.load_late_models();
    }

    fn bones_posed(&mut self) {
        // The motion-hold clock, before the bones go up at `Stage::Pose`
        // (the animation package uploads them there, #1620)
        if let Some(renderer) = &mut self.scene_renderer {
            // The clock poses held on twos tick by (#405), before the bones
            // go up: the same seconds the post time reads, so a held pose
            // and a style's boil turn on the same frame
            renderer.set_motion_time(self.core.clock.total_time);
            // ...and the emitters held entities carry (#873), which step
            // right after this, on the same clock and whole-frame rate
            if let Some(particles) = particles_mut(&mut self.core.resources) {
                particles.set_motion(
                    self.core.clock.total_time,
                    Some(renderer.effective_post_process_config().motion_hold),
                );
            }
        }
    }

    fn sync(&mut self) {
        // Renderer sync: transforms, particle upload, grass/ocean time
        self.sync_renderer();

        // Script post-override drain (a subsystem's share is in by now)
        flint_core::scope!("post_overrides_and_quality");
        self.drain_post_overrides();

        // A script's set_quality (FlintKart#55), applied here, between the
        // frame's scripts and its draw
        self.apply_script_quality();
    }
}

use super::stats_view::OverlayGraph;

/// The full overlay's graph and the compact one's, in points.
const GRAPH_FULL: egui::Vec2 = egui::vec2(360.0, 72.0);
const GRAPH_COMPACT: egui::Vec2 = egui::vec2(280.0, 40.0);

/// F2's graph this frame, and the debug HUD that draws it.
type GraphPart<'a, 'g> = (
    &'a mut OverlayGraph<'g>,
    &'a mut Box<dyn flint_package::DebugHud>,
);

/// The F2 overlay's fill when the debug panels are opaque.
const OVERLAY_FILL: egui::Color32 = egui::Color32::from_rgba_premultiplied(0, 0, 0, 209);

/// The F2 overlay's panel: dark, a hairline edge, monospace. Its fill
/// follows the debug panels' opacity (#2300), the slider at the head of
/// F3/F4's columns, so the three see through together.
pub(super) fn overlay_frame(opacity: f32) -> egui::Frame {
    egui::Frame::NONE
        .fill(flint_package::hud::panel_fill(OVERLAY_FILL, opacity))
        .stroke(egui::Stroke::new(
            1.0f32,
            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 38),
        ))
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::same(10))
}

/// The overlay's corner, beside the debug columns rather than over them.
fn overlay_area(id: &str, right_inset: f32) -> egui::Area {
    egui::Area::new(egui::Id::new(id))
        .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-8.0 - right_inset, 8.0))
        .order(egui::Order::Foreground)
        .interactable(false)
}

/// The graph, its counters and, in the full form, the bands' legend, as
/// the debug HUD draws them from the player's frames (#1559).
fn show_graph(ui: &mut egui::Ui, (g, hud): &mut GraphPart, full: bool) {
    let layout = flint_package::hud::GraphLayout {
        size: if full { GRAPH_FULL } else { GRAPH_COMPACT },
        window_secs: if full {
            super::stats_view::GRAPH_SECS
        } else {
            super::stats_view::COMPACT_SECS
        },
        budget_ms: g.budget_ms,
        fps_labels: full,
    };
    hud.graph(
        ui,
        &flint_package::hud::GraphView {
            frames: &g.graph.frames,
            counters: g.graph.counters(g.hitches),
            layout,
            full,
        },
    );
}

/// F2's compact form (`--stats=graph`): the graph and its counters alone.
fn render_graph_overlay(ctx: &egui::Context, graph: Option<&mut GraphPart>, right_inset: f32) {
    let Some(graph) = graph else { return };
    overlay_area("render_stats_graph", right_inset).show(ctx, |ui| {
        overlay_frame(flint_package::hud::panel_opacity(ctx))
            .inner_margin(egui::Margin::same(7))
            .show(ui, |ui| show_graph(ui, graph, false));
    });
}

/// What the full F2 overlay says beside the renderer's stats, worded by the
/// frame before the pass.
struct OverlayWords<'a> {
    /// A row for each of the style chain's textures
    /// (`stats_view::style_target_rows`).
    style_targets: &'a [String],
    /// The adapter, and on DX12 its shader compiler (#912).
    gpu: &'a str,
    /// The pass knobs, `PassKnobs::describe`'s words (#1412).
    pass_knobs: Option<&'a str>,
}

/// `right_inset`: width the debug columns take at the right edge, so the
/// overlay sits beside them rather than over them.
fn render_stats_overlay(
    ctx: &egui::Context,
    stats: &flint_render::RenderStats,
    last_gpu_objects: Option<(f64, flint_render::gpu_counts::GpuCalls)>,
    words: OverlayWords<'_>,
    graph: Option<&mut GraphPart>,
    right_inset: f32,
) {
    use flint_render::format_count;
    let OverlayWords {
        style_targets,
        gpu,
        pass_knobs,
    } = words;

    let opacity = flint_package::hud::panel_opacity(ctx);
    // Its greys lifted as the fill thins, as the labels are (#2300)
    let grey = |g: u8| flint_package::hud::see_through(egui::Color32::from_gray(g), opacity);
    overlay_area("render_stats_overlay", right_inset).show(ctx, |ui| {
        overlay_frame(opacity).show(ui, |ui| {
            flint_package::hud::see_through_text(ui.visuals_mut(), opacity);
            ui.style_mut().override_font_id = Some(egui::FontId::monospace(11.0));
            ui.set_min_width(180.0);

            // Header
            ui.colored_label(grey(136), egui::RichText::new("RENDERING STATS").size(9.0));
            ui.separator();

            // Frame times, a bar a frame, and the hitches (#1078)
            if let Some(graph) = graph {
                show_graph(ui, graph, true);
                ui.separator();
            }

            let tone = |tone: super::stats_view::Tone| match tone {
                super::stats_view::Tone::Calm => grey(200),
                super::stats_view::Tone::Quiet => grey(136),
                super::stats_view::Tone::Alert => egui::Color32::from_rgb(245, 166, 35),
            };
            // The pass knobs, above every number they change (#1412): the
            // FPS and the GPU's times are a knobbed frame's, not the game's
            if let Some(row) = super::stats_view::pass_knobs_row(pass_knobs) {
                ui.colored_label(tone(row.tone), row.text);
            }

            // Core metrics
            ui.horizontal(|ui| {
                ui.label("FPS:");
                ui.colored_label(
                    egui::Color32::from_rgb(74, 222, 128),
                    format!("{:.0}", stats.fps),
                );
                ui.colored_label(grey(102), format!("({:.1}ms)", stats.frame_time_ms));
            });
            ui.label(format!("Draw Calls: {}", stats.draw_calls));
            ui.label(format!("Triangles: {}", format_count(stats.triangles)));
            // What auto exposure adapted to and is heading for (#1920),
            // read back a frame or two late like the GPU times; near the
            // top, where a long style list can't push it off the window
            if let Some(row) = super::stats_view::exposure_row(stats) {
                ui.label(row);
            }

            ui.separator();

            // GPU objects created this frame (#1091): zero on a steady
            // frame, amber when not, and the last frame that made any
            for row in super::stats_view::gpu_alloc_rows(stats, last_gpu_objects) {
                ui.colored_label(tone(row.tone), row.text);
            }

            ui.separator();

            // Breakdown
            if stats.culled_draws > 0 {
                ui.label(format!(
                    "Entities: {} ({} culled)",
                    stats.entity_draws, stats.culled_draws
                ));
            } else {
                ui.label(format!("Entities: {}", stats.entity_draws));
            }
            if stats.skinned_draws > 0 {
                ui.label(format!("Skinned: {}", stats.skinned_draws));
            }
            if stats.transparent_draws > 0 {
                ui.label(format!("Transparent: {}", stats.transparent_draws));
            }
            if stats.billboard_draws > 0 {
                ui.label(format!("Billboards: {}", stats.billboard_draws));
            }
            // Each render feature kind's draws (#1738: particles'; #1740:
            // the terrain's chunks), and what a feature's place lists (#1665:
            // sprite batches)
            for kind in &stats.kinds {
                ui.label(format!(
                    "{}: {} ({} tris)",
                    kind.name,
                    kind.draws,
                    format_count(kind.triangles)
                ));
            }
            // A feature's listed draw's instances (#1742: the grass package's tufts)
            for kind in stats.kinds.iter().filter(|k| k.instances > 0) {
                ui.label(format!(
                    "{}: {} inst",
                    kind.name,
                    format_count(kind.instances)
                ));
            }
            // Repeated meshes drawn a batch at a time (#1824), the batches
            // kept from the frame before when nothing joined or left (#1967)
            if stats.instanced_batches > 0 {
                ui.label(format!(
                    "Instanced: {} copies in {} draws{}",
                    format_count(stats.instanced_copies),
                    stats.instanced_batches,
                    if stats.instanced_kept { ", kept" } else { "" }
                ));
            }
            // Still models' draws kept from the frame before (#1831)
            if stats.kept_entities > 0 {
                ui.label(format!(
                    "Kept: {} still, {} read",
                    format_count(stats.kept_entities),
                    format_count(stats.read_entities)
                ));
            }
            // Style chain memory (#302): every target, and how
            // many are full output size (FXAA's included)
            if stats.style_targets > 0 {
                ui.label(format!(
                    "Style targets: {} ({:.1} MB, {} full-size)",
                    stats.style_targets,
                    stats.style_target_bytes as f64 / (1024.0 * 1024.0),
                    stats.full_size_targets
                ));
                // and each of them, with its size and MB (#561)
                for row in style_targets {
                    ui.colored_label(grey(170), row);
                }
            }

            ui.separator();

            // Shadow pass
            ui.label(format!("Shadow Calls: {}", stats.shadow_draw_calls));
            ui.label(format!(
                "Shadow Tris: {}",
                format_count(stats.shadow_triangles)
            ));

            ui.separator();

            // What draws: the adapter, its backend and, on DX12,
            // the shader compiler (#912)
            ui.colored_label(grey(170), gpu);

            // GPU time per phase (ADR 0108), where the device can time
            if let (true, Some(why)) = (!stats.gpu_passes.is_empty(), stats.gpu_timestamps.why()) {
                // Zeros that look like an answer are worse than none (#1316)
                ui.label(flint_render::TIMESTAMPS_UNAVAILABLE);
                ui.colored_label(grey(170), format!("  {why}"));
                ui.separator();
            } else if !stats.gpu_passes.is_empty() {
                ui.label(format!("GPU: {:.2}ms", stats.gpu_frame_ms));
                for pass in &stats.gpu_passes {
                    ui.colored_label(grey(170), format!("  {:<13}{:>6.2}", pass.label, pass.ms));
                }
                ui.separator();
            }

            // Resolution, and the scene's below render scale 1 (#122)
            let scene = stats.scene_resolution;
            let resolution = if scene == stats.resolution || scene == [0, 0] {
                format!("{}x{}", stats.resolution[0], stats.resolution[1])
            } else {
                format!(
                    "{}x{}, scene {}x{}",
                    stats.resolution[0], stats.resolution[1], scene[0], scene[1]
                )
            };
            ui.colored_label(grey(102), resolution);
        });
    });
}

/// `hud.png` + 3 -> `hud_0003.png`; extension-less paths get `.png`.
pub(crate) fn numbered_capture_path(base: &std::path::Path, n: u32) -> std::path::PathBuf {
    let stem = base
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "frame".to_string());
    let ext = base
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_else(|| "png".to_string());
    base.with_file_name(format!("{stem}_{n:04}.{ext}"))
}

/// The run's particles, when the particles package is in it (#1622): the
/// system its `run_resources` put in, reached through the kernel's point.
pub(super) fn particles_mut(
    resources: &mut flint_package::Resources,
) -> Option<&mut dyn flint_package::particles::ParticleSource> {
    let point = crate::packages::registry().point::<flint_package::particles::Particles>()?;
    (point.of_mut)(resources)
}

/// Lend the run's particles, as packed last, to the frame's feature inputs
/// (#1738); none without the package.
pub(super) fn lend_particles<'a>(
    resources: &'a flint_package::Resources,
    inputs: &mut flint_render::feature::FeatureInputs<'a>,
) {
    if let Some(particles) = crate::packages::registry()
        .point::<flint_package::particles::Particles>()
        .and_then(|point| (point.of)(resources))
    {
        particles.lend(inputs);
    }
}

#[cfg(test)]
mod capture_tests {
    use super::numbered_capture_path;
    use std::path::Path;

    #[test]
    fn numbered_path_keeps_dir_and_extension() {
        let p = numbered_capture_path(Path::new("renders/hud.png"), 7);
        assert_eq!(p, Path::new("renders/hud_0007.png"));
    }

    #[test]
    fn numbered_path_defaults_extension() {
        let p = numbered_capture_path(Path::new("shot"), 12);
        assert_eq!(p, Path::new("shot_0012.png"));
    }
}
