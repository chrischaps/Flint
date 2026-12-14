//! The frame's upload and the sprites' textures (ADR 0068): flint-render's
//! `scene_renderer/particles.rs` until #1738, the same steps on the
//! feature's own state.
//!
//! Every host lends the frame's [`ParticleFrame`] (the package's
//! `ParticleSource::lend`), and [`ParticlesFeature::prepare`] uploads it:
//! all emitters' instances into the one storage buffer (one `write_buffer`)
//! and a sorted draw call each, so the draw-to-GPU mapping lives in exactly
//! one place.

use super::pipeline::{sort_particle_draws, DrawParams, ParticleDrawCall};
use super::ParticlesFeature;
use crate::frame::{ParticleBlendMode, ParticleFrame};
use std::path::PathBuf;
use std::sync::Arc;

/// Cache name of the generated fallback sprite.
pub const SOFT_DISC_TEXTURE: &str = "__particle_soft_disc";

/// Cache name of the same disc premultiplied (rgb = alpha), which an
/// untextured `premultiplied` emitter draws (#1722): the straight disc is
/// white to its corners, which that blend adds as light.
pub const SOFT_DISC_PREMULTIPLIED_TEXTURE: &str = "__particle_soft_disc_premultiplied";

impl ParticlesFeature {
    /// Upload `frame`: every emitter's instances into the shared storage
    /// buffer (one `write_buffer`) and a sorted draw call each. The last
    /// frame's are gone first, so a frame with none draws none.
    pub(super) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: Option<&ParticleFrame>,
    ) {
        flint_core::scope!("particles::upload", frame.map_or(0, |f| f.draws.len()));
        self.draws.clear();
        if self.pipeline.is_none() || self.buffers.is_none() {
            return;
        }
        let Some(frame) = frame else {
            return;
        };
        self.ensure_soft_disc_texture(device, queue);

        let total: usize = frame.iter().map(|d| d.instances.len()).sum();
        if total == 0 {
            return;
        }

        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.clear();
        scratch.reserve(total);

        // The calls' room kept from frame to frame
        let mut calls = std::mem::take(&mut self.draws);
        for data in frame.iter() {
            if data.instances.is_empty() {
                continue;
            }
            let first_instance = scratch.len() as u32;
            scratch.extend_from_slice(data.instances);
            let texture_bind_group =
                self.texture_bind_group(device, queue, data.texture, data.blend_mode);
            calls.push(ParticleDrawCall {
                first_instance,
                instance_count: data.instances.len() as u32,
                texture_bind_group,
                blend: data.blend_mode,
                sort_key: data.sort_key,
                lighting: data.lighting.clamp(0.0, 1.0),
            });
        }
        // A draw's slot is its place in the sorted list, its item's index
        sort_particle_draws(&mut calls);

        if let (Some(pipeline), Some(buffers)) = (&self.pipeline, &mut self.buffers) {
            buffers.ensure_capacity(device, pipeline, scratch.len() as u32, calls.len() as u32);
            buffers.write_instances(queue, &scratch);
            // Each draw's slot (#2314): its `lighting`, the rest zeros
            let stride = buffers.draw_stride() as usize;
            let mut slots = std::mem::take(&mut self.draw_scratch);
            slots.clear();
            slots.resize(calls.len() * stride, 0);
            for (n, call) in calls.iter().enumerate() {
                let params = DrawParams {
                    params: [call.lighting, 0.0, 0.0, 0.0],
                };
                slots[n * stride..n * stride + std::mem::size_of::<DrawParams>()]
                    .copy_from_slice(bytemuck::bytes_of(&params));
            }
            buffers.write_draws(queue, &slots);
            self.draw_scratch = slots;
        }
        self.draws = calls;
        self.scratch = scratch;
    }

    /// The feature's texture cache, made the first time it is needed (a
    /// feature is made before any device is lent it).
    fn textures(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> &mut flint_render::TextureCache {
        self.textures
            .get_or_insert_with(|| flint_render::TextureCache::new(device, queue))
    }

    /// Cached texture bind group for a particle sprite (the soft disc when
    /// the name is empty or not loaded; its premultiplied form for a
    /// `premultiplied` draw).
    fn texture_bind_group(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &str,
        blend: ParticleBlendMode,
    ) -> Arc<wgpu::BindGroup> {
        let loaded = !texture.is_empty() && self.textures(device, queue).contains(texture);
        let key = if loaded {
            texture
        } else if blend == ParticleBlendMode::Premultiplied {
            SOFT_DISC_PREMULTIPLIED_TEXTURE
        } else {
            ""
        };
        if let Some(bg) = self.texture_binds.get(key) {
            return bg.clone();
        }
        let pp = self.pipeline.clone().expect("particle pipeline present");
        let tc = self.textures(device, queue);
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
        self.texture_binds.insert(key.to_string(), bg.clone());
        bg
    }

    /// Upload the procedural soft-disc sprite used when an emitter names no
    /// texture: a radial falloff so untextured particles read as glows,
    /// not squares (ADR 0068). Idempotent.
    fn ensure_soft_disc_texture(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let tc = self.textures(device, queue);
        if tc.contains(SOFT_DISC_TEXTURE) {
            return;
        }
        let n = SOFT_DISC_SIZE;
        for (name, premultiplied) in [
            (SOFT_DISC_TEXTURE, false),
            (SOFT_DISC_PREMULTIPLIED_TEXTURE, true),
        ] {
            let data = soft_disc_texels(premultiplied);
            if let Err(e) = tc.upload_rgba(
                device,
                queue,
                name,
                n,
                n,
                &data,
                flint_render::MapKind::Colour,
            ) {
                tracing::warn!("soft disc particle texture upload failed: {e}");
            }
        }
    }

    /// Drop cached particle texture bind groups (call when textures reload).
    pub fn invalidate_textures(&mut self) {
        self.texture_binds.clear();
    }

    /// Load `names` into the feature's texture cache, each found by `find`:
    /// what [`load_scene_particle_textures`] does once it has the feature.
    pub fn load_textures_found(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        names: &[String],
        find: impl Fn(&str) -> Result<PathBuf, String>,
    ) {
        let mut any_new = false;
        for tex_name in names {
            match find(tex_name) {
                Ok(path) => match self
                    .textures(device, queue)
                    .load_file(device, queue, tex_name, &path)
                {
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
            self.invalidate_textures();
        }
    }

    /// Whether a texture of this name is loaded (a test's or the editor's
    /// question).
    pub fn has_texture(&self, name: &str) -> bool {
        self.textures.as_ref().is_some_and(|tc| tc.contains(name))
    }

    /// The bytes its textures hold, mips included.
    pub fn texture_bytes(&self) -> u64 {
        self.textures.as_ref().map_or(0, |tc| tc.bytes())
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
/// the live instances' and the registered effects') into `renderer`'s
/// particles feature. Names are cache keys verbatim. Each texture is found
/// by the project's one asset search (`AssetKind::ParticleTextures`, ADR
/// 0114): `particles/<name>`, then `<name>` beside the scene, the same at
/// each directory above it up to the project root, then in the engine. A
/// miss is warned about with every path tried. A renderer without the
/// feature (a host that made it with none) loads nothing.
pub fn load_scene_particle_textures(
    renderer: &mut flint_render::SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture_names: &[String],
    project: &flint_core::project::Project,
    scene_dir: &std::path::Path,
) {
    use flint_core::project::AssetKind;
    let Some(feature) = renderer.feature_mut::<ParticlesFeature>() else {
        return;
    };
    feature.load_textures_found(device, queue, texture_names, |name| {
        project
            .resolve(AssetKind::ParticleTextures, name, scene_dir)
            .map_err(|not_found| not_found.to_string())
    });
}
