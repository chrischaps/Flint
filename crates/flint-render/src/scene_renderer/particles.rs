//! Particle upload bridge and editor helpers (ADR 0068).
//!
//! Player, viewer, particle editor and `flint render` all feed particles to
//! the renderer as `FrameInputs::particles`, a slice of
//! [`ParticleDraw`](crate::ParticleDraw)s the particle system builds
//! (`ParticleSync::draw_data`), so the renderer names no particle system
//! (#1615) and the draw-to-GPU mapping lives in exactly one place.

use super::{DrawCall, SceneRenderer};
use crate::particle_pipeline::{sort_particle_draws, ParticleDrawCall};
use crate::particles::{ParticleBlendMode, ParticleDraw};
use crate::pipeline::{MaterialUniforms, TransformUniforms};
use crate::primitives::Mesh;
use std::path::PathBuf;
use std::sync::Arc;

/// Cache name of the generated fallback sprite.
pub const SOFT_DISC_TEXTURE: &str = "__particle_soft_disc";

/// Cache name of the same disc premultiplied (rgb = alpha), which an
/// untextured `premultiplied` emitter draws (#1722): the straight disc is
/// white to its corners, which that blend adds as light.
pub const SOFT_DISC_PREMULTIPLIED_TEXTURE: &str = "__particle_soft_disc_premultiplied";

impl SceneRenderer {
    /// Upload the frame's particle draws: concatenate all emitters'
    /// instances into the shared storage buffer (one `write_buffer`) and
    /// build sorted draw calls. `prepare` calls it with
    /// `FrameInputs::particles` (an empty slice clears the last frame's); a
    /// host with particle draws of its own calls it after `prepare`, so
    /// they last one frame like every other input.
    pub fn update_particles(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        draws: &[ParticleDraw<'_>],
    ) {
        flint_core::scope!("particles::upload", draws.len());
        self.particle_draws.clear();
        self.draws.set_particles(std::iter::empty());
        if self.pipelines.particle.is_none() || self.particle_buffers.is_none() {
            return;
        }
        self.ensure_soft_disc_texture(device, queue);

        let total: usize = draws.iter().map(|d| d.instances.len()).sum();
        if total == 0 {
            return;
        }

        let mut scratch = std::mem::take(&mut self.particle_upload_scratch);
        scratch.clear();
        scratch.reserve(total);

        let mut calls = Vec::with_capacity(draws.len());
        for data in draws {
            if data.instances.is_empty() {
                continue;
            }
            let first_instance = scratch.len() as u32;
            scratch.extend_from_slice(data.instances);
            let texture_bind_group =
                self.particle_texture_bind_group(device, data.texture, data.blend_mode);
            calls.push(ParticleDrawCall {
                first_instance,
                instance_count: data.instances.len() as u32,
                texture_bind_group,
                blend: data.blend_mode,
                sort_key: data.sort_key,
            });
        }

        if let (Some(pipeline), Some(buffers)) =
            (&self.pipelines.particle, &mut self.particle_buffers)
        {
            buffers.ensure_capacity(device, pipeline, scratch.len() as u32);
            buffers.write_instances(queue, &scratch);
        }
        sort_particle_draws(&mut calls);
        self.draws.set_particles(calls.iter());
        self.particle_draws = calls;
        self.particle_upload_scratch = scratch;
    }

    /// Cached texture bind group for a particle sprite (the soft disc when
    /// the name is empty or not loaded; its premultiplied form for a
    /// `premultiplied` draw).
    fn particle_texture_bind_group(
        &mut self,
        device: &wgpu::Device,
        texture: &str,
        blend: ParticleBlendMode,
    ) -> Arc<wgpu::BindGroup> {
        let key = if !texture.is_empty()
            && self
                .texture_cache
                .as_ref()
                .is_some_and(|tc| tc.contains(texture))
        {
            texture
        } else if blend == ParticleBlendMode::Premultiplied {
            SOFT_DISC_PREMULTIPLIED_TEXTURE
        } else {
            ""
        };
        if let Some(bg) = self.particle_texture_bind_groups.get(key) {
            return bg.clone();
        }
        let pp = self
            .pipelines
            .particle
            .as_ref()
            .expect("particle pipeline present");
        let tc = self
            .texture_cache
            .as_ref()
            .expect("TextureCache required for particle rendering");
        let tex = if key.is_empty() {
            tc.get(SOFT_DISC_TEXTURE).unwrap_or(&tc.default_white)
        } else if key == SOFT_DISC_PREMULTIPLIED_TEXTURE {
            tc.get(key).unwrap_or(&tc.default_white)
        } else {
            tc.get(key).expect("checked above")
        };
        let bg = Arc::new(pp.create_texture_bind_group(
            device,
            &tex.view,
            &tex.sampler,
            &format!("Particle Texture Bind Group ({key})"),
        ));
        self.particle_texture_bind_groups
            .insert(key.to_string(), bg.clone());
        bg
    }

    /// Upload the procedural soft-disc sprite used when an emitter names no
    /// texture: a radial falloff so untextured particles read as glows,
    /// not squares (ADR 0068). Idempotent.
    fn ensure_soft_disc_texture(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let already = self
            .texture_cache
            .as_ref()
            .is_some_and(|tc| tc.contains(SOFT_DISC_TEXTURE));
        if already {
            return;
        }
        let n = SOFT_DISC_SIZE;
        for (name, premultiplied) in [
            (SOFT_DISC_TEXTURE, false),
            (SOFT_DISC_PREMULTIPLIED_TEXTURE, true),
        ] {
            let data = soft_disc_texels(premultiplied);
            if let Err(e) = self.load_texture_rgba(device, queue, name, n, n, &data, false) {
                tracing::warn!("soft disc particle texture upload failed: {e}");
            }
        }
    }

    /// Drop cached particle texture bind groups (call when textures reload).
    pub fn invalidate_particle_textures(&mut self) {
        self.particle_texture_bind_groups.clear();
    }

    /// Editor/gizmo overlay: a line-list mesh drawn on top of the scene
    /// regardless of debug mode (unlike the skeleton overlay).
    pub fn set_debug_overlay(&mut self, device: &wgpu::Device, mesh: &Mesh) {
        self.debug_overlay_draws.clear();
        if mesh.indices.is_empty() {
            return;
        }
        let tex_cache = self.texture_cache.as_ref().expect("texture cache");
        let draw: DrawCall = Self::create_draw_call(
            device,
            &self.layouts,
            mesh,
            true,
            TransformUniforms::new(),
            MaterialUniforms::procedural(),
            tex_cache,
        );
        self.debug_overlay_draws.push(draw);
    }

    pub fn clear_debug_overlay(&mut self) {
        self.debug_overlay_draws.clear();
    }

    /// Whether, once `render` returns, the context's depth view holds the
    /// frame's scene depth, single sample, for overlays drawn against it
    /// such as world text (ADR 0104). It doesn't with MSAA and no HDR
    /// chain, where the multisampled depth is never resolved.
    pub fn frame_depth_ready(&self) -> bool {
        let has_postprocess =
            self.postprocess_pipeline.is_some() && self.postprocess_resources.is_some();
        !self.device_lost && (has_postprocess || self.pipelines.samples() == 1)
    }

    /// Background colour of the main pass (linear RGBA). Editors use this
    /// to review alpha-blended effects against light and dark backdrops.
    pub fn set_clear_color(&mut self, rgba: [f32; 4]) {
        self.clear_color = rgba;
    }

    pub fn clear_color(&self) -> [f32; 4] {
        self.clear_color
    }
}

/// The soft disc's side in texels.
const SOFT_DISC_SIZE: u32 = 64;

/// The soft disc's RGBA8 texels: a radial falloff in alpha, white straight
/// (rgb 255 to the corners) or premultiplied (rgb = alpha, black where it
/// covers nothing). The texture is sRGB and its alpha linear, so the
/// premultiplied rgb is alpha sRGB-encoded: it samples back as alpha.
fn soft_disc_texels(premultiplied: bool) -> Vec<u8> {
    let n = SOFT_DISC_SIZE;
    let mut data = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let u = (x as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let v = (y as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let r = (u * u + v * v).sqrt();
            // Smooth falloff: solid core, feathered edge.
            let a = (1.0 - ((r - 0.35) / 0.65).clamp(0.0, 1.0)).powf(1.6);
            let a8 = (a * 255.0).round() as u8;
            let rgb = if premultiplied {
                (srgb_encode(a8 as f32 / 255.0) * 255.0).round() as u8
            } else {
                255
            };
            data.extend_from_slice(&[rgb, rgb, rgb, a8]);
        }
    }
    data
}

/// The sRGB transfer function, linear to encoded.
fn srgb_encode(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

/// Load every texture the particles name (`ParticleSync::texture_names`:
/// the live instances' and the registered effects') into the renderer's
/// texture cache. Names are cache keys verbatim. Each texture is found by the
/// project's one asset search (`AssetKind::ParticleTextures`, ADR 0114):
/// `particles/<name>`, then `<name>` beside the scene, the same at each
/// directory above it up to the project root, then in the engine. A miss
/// is warned about with every path tried.
pub fn load_scene_particle_textures(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture_names: &[String],
    project: &flint_core::project::Project,
    scene_dir: &std::path::Path,
) {
    use flint_core::project::AssetKind;
    load_textures_found(renderer, device, queue, texture_names, |name| {
        project
            .resolve(AssetKind::ParticleTextures, name, scene_dir)
            .map_err(|not_found| not_found.to_string())
    });
}

fn load_textures_found(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture_names: &[String],
    find: impl Fn(&str) -> Result<PathBuf, String>,
) {
    let mut any_new = false;
    for tex_name in texture_names {
        // Loaded already: nothing to look for (and nothing to warn about twice)
        match find(tex_name) {
            Ok(path) => match renderer.load_texture_file(device, queue, tex_name, &path) {
                Ok(true) => {
                    tracing::debug!(target: "load", kind = "texture", "Loaded particle texture: {tex_name}");
                    any_new = true;
                }
                Ok(false) => {} // already cached
                Err(e) => {
                    tracing::warn!("Failed to load particle texture '{}': {}", tex_name, e)
                }
            },
            Err(not_found) => tracing::warn!("{not_found}"),
        }
    }
    if any_new {
        renderer.invalidate_particle_textures();
    }
}
