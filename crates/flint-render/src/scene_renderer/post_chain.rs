//! The post chain (#1912, ADR 0143 section 1): SSAO, the god rays, bloom,
//! auto exposure, the composite and FXAA, recorded into the frame's one
//! encoder (#139).
//!
//! The chain names no style type, and `tests/post_chain_names_no_style.rs`
//! holds it. The style frame has two places in it, which the chain reaches
//! through the hooks in `style_stages.rs`: after the scene, the HDR stage
//! (and the shared edges before it), whose [`HdrStage`] says what the
//! chain's bloom and composite read; and after the composite, the display
//! stage, which may hand the composite a texture to draw into. Every
//! texture handed from one of the chain's passes to the next is the
//! chain's own ([`post_targets`](crate::post_targets)), and the style frame
//! borrows them.
//!
//! [`HdrStage`]: crate::post_targets::HdrStage

use super::SceneRenderer;
use crate::camera::Camera;
use crate::post_targets::StageTarget;

impl SceneRenderer {
    /// Run post-processing: SSAO, bloom, composite HDR → sRGB.
    /// `depth_key`: who vouches for `depth_view` (the HDR chain for the
    /// scaled scene's own, the caller's id for theirs), so bind groups over
    /// it can be kept (#139, #379).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_postprocess(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        depth_view: &wgpu::TextureView,
        depth_key: crate::bind_cache::DepthKey<'_>,
        target_view: &wgpu::TextureView,
        camera: &Camera,
        scopes: &mut crate::frame_capture::FrameScopes,
    ) {
        flint_core::scope!("render_postprocess");
        let pp = match &self.postprocess_pipeline {
            Some(pp) => pp,
            None => return,
        };
        let resources = match &self.postprocess_resources {
            Some(r) => r,
            None => return,
        };

        // GPU timing (ADR 0108): each effect is a scope of its own (#120),
        // so a slow frame names its pass, and a debug group of the same name
        // for GPU debuggers (#1083). All of them are in the frame's one
        // encoder (#139).
        let config = &self.postprocess_config;
        // The depth the post chain reads, in the description's names (#1084)
        let sd = self.scene_depth_id();

        // The style frame's first place (#262): the shared edges, then the
        // HDR stage over the HDR buffer. What the chain reads of it is the
        // stage's result and whether bloom reads that result (#300)
        let style_inputs = self.style_stage_inputs(device, resources, camera);
        let mut styles = self.begin_style_stages(
            &style_inputs,
            device,
            queue,
            pp,
            resources,
            depth_view,
            depth_key,
            camera,
            scopes,
        );
        self.run_style_edges(&mut styles, device, encoder, scopes, sd);
        let hdr = self.run_hdr_styles(&mut styles, device, encoder, scopes, resources, sd);

        // Run SSAO if enabled
        if config.enabled && config.ssao_enabled {
            scopes.run("SSAO", encoder, &mut |encoder| {
                pp.run_ssao(
                    queue, encoder, device, resources, config, depth_view, depth_key, camera,
                )
            });
            scopes.note("SSAO", |p| {
                if config.ssao_half_res {
                    // At half resolution (#1976): down, occlusion, blur, up
                    p.reads(&[sd]).writes(&[
                        "ssao_half_depth",
                        "ssao_half",
                        "ssao_half_blur",
                        "ssao_blur",
                    ]);
                } else {
                    p.reads(&[sd]).writes(&["ssao", "ssao_blur"]);
                }
            });
            self.tap_pass(device, scopes, encoder, "SSAO");
        } else {
            scopes.skip("SSAO", || self.post_off_reason("ssao_enabled"));
        }

        // Run volumetric (god rays) if enabled and shadows are available
        if config.enabled && config.volumetric_enabled {
            // The sun's shafts want its cascades; a lamp's beam or glow
            // (`light.volumetric_intensity` on a spot or a point, #2312)
            // does not
            let sun_shadowed = self.shadows_drawn();
            let lit = sun_shadowed || self.lights.local_volumetric();
            if let Some(shadow_pass) = &self.shadow_pass {
                if lit {
                    scopes.run("Volumetric", encoder, &mut |encoder| {
                        pp.run_volumetric(
                            queue,
                            encoder,
                            device,
                            resources,
                            config,
                            depth_view,
                            depth_key,
                            camera,
                            crate::postprocess::VolumetricShadow {
                                view: &shadow_pass.shadow_view,
                                sampler: &shadow_pass.shadow_sampler,
                                uniforms: &shadow_pass.shadow_uniforms_buffer,
                                lights: &self.lights.buffer,
                            },
                            sun_shadowed,
                        )
                    });
                    scopes.note("Volumetric", |p| {
                        p.reads(&[sd, "shadow_map"])
                            .writes(&["volumetric", "volumetric_blur"]);
                    });
                    self.tap_pass(device, scopes, encoder, "Volumetric");
                }
            }
            if !lit || self.shadow_pass.is_none() {
                scopes.skip("Volumetric", || {
                    "no sun shadow map to march through this frame, and no spot or point \
                     light with a volumetric_intensity"
                        .to_string()
                });
            }
        } else {
            scopes.skip("Volumetric", || self.post_off_reason("volumetric_enabled"));
        }

        // The scene the composite reads: the HDR stage's result, or the
        // HDR buffer
        let scene = hdr.scene(&resources.hdr_view);
        // Auto exposure (#1891): meter the scene the composite reads and
        // step the adapted exposure, on the GPU, before bloom's threshold
        // (#1919) and the composite read it. Off, nothing is built,
        // recorded or described (a frame without it lists the passes it
        // always did), bloom thresholds the scene as it always did and the
        // composite multiplies by `exposure` as before. Stepping twice in a
        // frame would adapt twice, so a repeat knob draws it once.
        let metering = config.auto_exposure;
        let settle = resources.exposure_settle.frame(metering);
        // A captured frame keeps the state it found, for its replay to step
        // from; F2 and `--perf` (the GPU timer's readers) and an asking F4
        // read the state back a frame or two late (#1920)
        let meter_frame = crate::auto_exposure::MeterFrame {
            // The frame's taps ride in the scopes while it is recorded
            capturing: scopes.taps.is_some(),
            read_out: pp.exposure_asks.take_reading() || scopes.timer.is_some(),
        };
        if let (false, Some(targets)) = (metering, resources.exposure.get()) {
            targets.not_metered();
        }
        let mut exposure_state = None;
        if metering {
            scopes.run_refusing(
                crate::auto_exposure::LABEL,
                encoder,
                &mut |encoder| {
                    exposure_state = Some(pp.meter_exposure(
                        device,
                        queue,
                        encoder,
                        resources,
                        scene.view,
                        config,
                        self.style_dt,
                        settle,
                        meter_frame,
                    ));
                },
                Some(crate::pass_knobs::KEEPS_HISTORY),
            );
            scopes.note(crate::auto_exposure::LABEL, |p| {
                p.reads(&[hdr.result_name]);
            });
        }
        // Run bloom if post-processing effects are enabled. It reads the
        // unstylized scene, unless the HDR stage says a style that ran
        // feeds bloom (#300): then the stage's result, so the style's own
        // bright shapes glow. Under auto exposure its threshold compares
        // what's bright on screen, after the adapted exposure (#1919).
        if config.enabled && config.bloom_enabled && resources.bloom_mip_count > 0 {
            let source = hdr.bloom_source(&resources.hdr_view);
            // A captured frame reads each step's mip as it's written (#1085):
            // the upsample writes over the downsample's
            flint_core::scope!("encode_part", "Bloom");
            // Each step overwrites its mip (the upsample adds into what
            // the downsample just wrote), so a repeat is the same work
            let bloom_times = scopes.times("Bloom");
            if let Some(scope) = scopes.begin_times(encoder, "Bloom", bloom_times) {
                scopes.repeat(bloom_times, |scopes| {
                    if scopes.taps.is_some() {
                        pp.run_bloom(
                            queue,
                            encoder,
                            device,
                            resources,
                            config,
                            &source,
                            exposure_state,
                            Some(&mut |encoder, mip, step| {
                                let id = format!("bloom_mip_{mip}");
                                self.tap_step(device, scopes, encoder, "Bloom", &id, step)
                            }),
                        );
                    } else {
                        pp.run_bloom(
                            queue,
                            encoder,
                            device,
                            resources,
                            config,
                            &source,
                            exposure_state,
                            None,
                        );
                    }
                });
                scopes.end(encoder, scope);
                let mips = resources.bloom_mips.len();
                let read = hdr.bloom_source_name();
                scopes.note("Bloom", |p| {
                    p.reads(&[read]);
                    for i in 0..mips {
                        p.writes(&[&format!("bloom_mip_{i}")]);
                    }
                });
            }
        } else if config.enabled && config.bloom_enabled {
            scopes.skip("Bloom", || "no bloom mips at this size".to_string());
        } else {
            scopes.skip("Bloom", || self.post_off_reason("bloom_enabled"));
        }

        // FXAA (ADR 0050): when active, composite renders into the lazily
        // allocated intermediate instead of the swapchain, and the FXAA pass
        // resolves intermediate → target. `encode_to` builds both before the
        // frame (#297); both Options are still checked, falling back to the
        // direct path.
        let fxaa_active = self.postprocess_config.enabled
            && self.postprocess_config.fxaa
            && pp.fxaa.is_some()
            && resources.fxaa.is_some();
        let final_target = if fxaa_active {
            &resources.fxaa.as_ref().unwrap().view
        } else {
            target_view
        };
        // The style frame's second place: with display styles on, the
        // composite may draw into the chain's `DisplayIn` for them
        let display_in = self.plan_display_styles(&mut styles, device, pp, resources, fxaa_active);
        let composite_target = match &display_in {
            Some(input) => &input.view,
            None => final_target,
        };
        // Composite: HDR + bloom + SSAO + volumetric + fog → tonemapped sRGB surface
        // (always runs — this is what converts Rgba16Float → surface format)
        let composite_timed = !fxaa_active && scopes.timer.is_some();
        // It writes its target whole, so a repeat is the same work (#1317)
        let composite_times = scopes.times("Composite");
        if composite_times == 0 {
            scopes.skip("Composite", || {
                crate::frame_capture::SKIPPED_BY_KNOB.to_string()
            });
        } else if let Some(log) = scopes.log() {
            let pass = log.ran("Composite", composite_timed);
            pass.reads(&[hdr.result_name, sd]);
            if config.bloom_enabled && !resources.bloom_mips.is_empty() {
                pass.reads(&["bloom_mip_0"]);
            }
            if config.ssao_enabled {
                pass.reads(&["ssao_blur"]);
            }
            if config.volumetric_enabled {
                pass.reads(&["volumetric_blur"]);
            }
            pass.writes(&[match (&display_in, fxaa_active) {
                (Some(_), _) => StageTarget::DisplayIn.name(),
                (_, true) => "fxaa_in",
                _ => "surface",
            }]);
        }
        pp.composite(
            queue,
            encoder,
            device,
            resources,
            &self.postprocess_config,
            composite_target,
            depth_view,
            depth_key,
            camera,
            // Same f64 phase wrap as the ocean upload — keeps mode animation
            // precise over long sessions. Headless render leaves this 0.0.
            // Held on twos under a whole-frame motion_hold (#405).
            self.post_time(),
            self.ground_fog.as_ref(),
            &scene,
            // The fog veil (#513), while this frame drew it and the
            // composite reads the HDR buffer it was drawn over (an HDR
            // stage's result isn't that picture)
            resources
                .fog_veil
                .as_ref()
                .filter(|_| self.fog_veil.drawn && !hdr.ran()),
            exposure_state,
            if fxaa_active {
                None
            } else {
                scopes.timer.as_mut()
            },
            composite_times,
        );
        if composite_times > 0 {
            self.tap_pass(device, scopes, encoder, "Composite");
        }

        self.run_display_styles(
            &mut styles,
            device,
            encoder,
            scopes,
            pp,
            final_target,
            fxaa_active,
            sd,
        );

        if fxaa_active {
            let timed = scopes.timer.is_some();
            let fxaa_times = scopes.times("FXAA");
            if fxaa_times == 0 {
                scopes.skip("FXAA", || crate::frame_capture::SKIPPED_BY_KNOB.to_string());
            } else {
                if let Some(log) = scopes.log() {
                    log.ran("FXAA", timed)
                        .reads(&["fxaa_in"])
                        .writes(&["surface"]);
                }
                pp.run_fxaa(
                    queue,
                    encoder,
                    device,
                    resources,
                    target_view,
                    scopes.timer.as_mut(),
                    fxaa_times,
                );
                self.tap_pass(device, scopes, encoder, "FXAA");
            }
        } else {
            scopes.skip("FXAA", || self.post_off_reason("fxaa"));
        }
    }
}
