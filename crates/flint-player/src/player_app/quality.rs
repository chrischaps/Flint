//! Runtime quality settings (FlintKart#55): one path from every source to
//! the renderer. The desktop's `--msaa`, `--render-scale`, `--quality` and
//! its environment aliases (`FLINT_SHADOWS`, `FLINT_SHADOW_RES`,
//! `FLINT_LOD_SCALE`, `FLINT_DRAW_DISTANCE_SCALE`, #1149), the page's `?msaa=`, `?scale=` and
//! `?quality=`, an Android dev profile and a script's `set_quality` all end
//! in [`PlayerApp::apply_quality`], between frames.
//!
//! The render scale stays the player's: the setting's `scale` is the
//! quality's `render_scale`, and `update_render_scale` still caps it by the
//! pixel ratio and steps it under load each frame. Everything else is the
//! renderer's (`SceneRenderer::set_quality`).

use super::PlayerApp;
use flint_render::QualitySettings;

impl PlayerApp {
    /// The settings startup asks for: the MSAA and render-scale fields, the
    /// quality keys' environment aliases (`QualitySettings::from_env`:
    /// `FLINT_SHADOWS=0` A/Bs the shadow pass headlessly, `FLINT_LOD_SCALE`
    /// the distance levers), then `quality_overrides`, which win. The
    /// render features' keys (`<package>.<key>`, #1783) are the renderer's,
    /// so a feature key is known only once it exists (else it's warned of).
    fn startup_quality(&self) -> QualitySettings {
        let features = self
            .scene_renderer
            .as_ref()
            .map(|r| r.quality().features.clone())
            .unwrap_or_default();
        let mut q = QualitySettings {
            render_scale: self.launch.render_scale.scale,
            render_scale_auto: self.launch.render_scale.dynamic,
            msaa: self.launch.msaa_sample_count,
            ssao_half_res: self.gpu_is_integrated(),
            features,
            ..QualitySettings::from_env()
        };
        for e in q.apply_str(&self.launch.quality_overrides) {
            tracing::warn!("--quality: {e}");
        }
        q.clamped()
    }

    /// True when the window's GPU is a laptop's or desktop's on-chip one
    /// (`GpuInfo::class` "integrated"), whose SSAO starts at half
    /// resolution (#1976: 7.95 ms of the Range's 19.4 at 1080p on Intel
    /// Graphics). `--quality ssao_half_res=off` puts the full pass back.
    fn gpu_is_integrated(&self) -> bool {
        self.render_context
            .as_ref()
            .is_some_and(|c| flint_render::gpu_info(&c.adapter).class == "integrated")
    }

    /// Apply the startup settings and tell scripts what the GPU is. Call
    /// once the renderer exists and before any script's `on_init`.
    pub(super) fn init_quality(&mut self) {
        if let Some(context) = &self.render_context {
            let info = flint_render::gpu_info(&context.adapter);
            tracing::info!(
                "[quality] GPU {:?}: {} {} on {} ({})",
                info.name,
                info.vendor,
                info.device_type,
                info.backend,
                info.class
            );
            self.core.script.set_gpu_info(info);
        }
        let q = self.startup_quality();
        self.apply_quality(q);
        tracing::info!("[quality] {}", self.quality.settings.to_query());
    }

    /// Apply `q` now. Call between frames: an MSAA change rebuilds the
    /// scene pipelines, a shadow-resolution change the shadow maps.
    pub(crate) fn apply_quality(&mut self, q: QualitySettings) {
        let q = q.clamped();
        if q.render_scale_auto != self.launch.render_scale.dynamic || !q.render_scale_auto {
            // A fresh start under the new ceiling (and none when fixed).
            self.quality.dynamic_scale = Default::default();
        }
        self.launch.render_scale.scale = q.render_scale;
        self.launch.render_scale.dynamic = q.render_scale_auto;
        let (render_scale, render_scale_auto) = (q.render_scale, q.render_scale_auto);
        let mut applied = q.clone();
        if let (Some(context), Some(renderer)) = (&self.render_context, &mut self.scene_renderer) {
            // The scale is update_render_scale's to set (with the pixel
            // ratio cap and the dynamic step); keep the one drawn now so
            // the HDR chain is rebuilt once, there, not twice.
            let r = QualitySettings {
                render_scale: renderer.render_scale(),
                ..q
            };
            applied = QualitySettings {
                render_scale,
                render_scale_auto,
                ..renderer.set_quality(&context.device, &r)
            };
        }
        self.core.script.set_quality_state(applied.clone());
        self.quality.settings = applied;
    }

    /// A script's `set_quality` from this frame, applied before the frame
    /// draws.
    pub(super) fn apply_script_quality(&mut self) {
        if let Some(q) = self.quality.script_request.take() {
            if q != self.quality.settings {
                tracing::info!("[quality] script: {}", q.clamped().to_query());
                self.apply_quality(q);
            } else {
                // Asked for what's in force; just hand the state back.
                self.core
                    .script
                    .set_quality_state(self.quality.settings.clone());
            }
        }
    }

    /// After Android brings the surface back: the renderer and its settings
    /// outlive the surface, but the surface may come back another size, so
    /// apply the settings again over the resized chain.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(super) fn reapply_quality(&mut self) {
        let q = self.quality.settings.clone();
        self.apply_quality(q);
    }

    /// The quality settings in force.
    pub fn quality(&self) -> &QualitySettings {
        &self.quality.settings
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_ecs::FlintWorld;

    /// The web page's `?quality=` and `--quality` both land in
    /// `quality_overrides` (flint_web.rs, player_args.rs): the distance
    /// levers ride it like any other key (#1149), over their aliases
    #[test]
    fn the_quality_string_reaches_the_distance_levers() {
        let mut app = PlayerApp::new(
            FlintWorld::new(),
            "lod.scene.toml".into(),
            false,
            None,
            None,
        );
        app.launch.quality_overrides = "lod_scale=0.5,draw_distance_scale=2".into();
        let q = app.startup_quality();
        assert_eq!((q.lod_scale, q.draw_distance_scale), (0.5, 2.0));
        app.apply_quality(q);
        assert_eq!(app.quality().lod_scale, 0.5);
        assert_eq!(app.quality().draw_distance_scale, 2.0);
    }
}
