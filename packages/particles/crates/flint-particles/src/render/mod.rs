//! The particles package's render half (ADR 0141, #1738): the first
//! feature on the render-feature seam. Behind the crate's `render` feature,
//! which its `player` and `cli` parts turn on, so a game with
//! `particles = false` links no particle pipeline and its renderer names
//! none.
//!
//! [`ParticlesFeature`] is a `RenderFeature` with one draw kind,
//! `Particles` at `Blended(30)`: the rank the core's particle layer had,
//! after the blended meshes and the echoes, so the scene pass's order and
//! every pixel are what they were. Its items are sorted by the upload
//! (`Sort::Kept`: order-dependent blends far to near, additive last), never
//! culled, cast nothing, and draw their own coverage into both veils
//! (`Coverage::Own`), through the same WGSL and states the core's veils
//! made for them.
//!
//! Its input is the frame's [`ParticleFrame`], which the package lends
//! (`ParticleSource::lend`, the player's `frame_inputs`); a frame with none
//! lent draws none. A kept frame writes it as the `particles` section of
//! `inputs.json` (each emitter's draw) and `replay/particles/particles.bin`
//! (the packed instances), and a replay makes it again from them, or from a
//! capture made before #1738 (its top-level `particles` list and
//! `replay/particles.bin`).
//!
//! It binds its own groups 0 (the camera, [`ParticleUniforms`]), 1 (the
//! instances, and each draw's slot at a dynamic offset) and 3 (the sprite),
//! which ADR 0141 section 5 allows a kind that no core pass redraws, and the
//! core's lights at group 2 in every pass it draws in: an emitter's
//! `lighting` tints each particle by the light at its centre (#2314,
//! `wgsl::LIGHT_AT`, in the vertex stage).

mod pipeline;
mod upload;

pub use pipeline::{blend_state, fragment_entry, source, ParticleUniforms};
pub use upload::{
    load_scene_particle_textures, SOFT_DISC_PREMULTIPLIED_TEXTURE, SOFT_DISC_TEXTURE,
};

use crate::frame::{EmitterDraw, ParticleBlendMode, ParticleFrame, ParticleInstance};
use flint_ecs::FlintWorld;
use flint_render::feature::*;
use pipeline::{ParticleBuffers, ParticleDrawCall, ParticlePipeline, VeilPipelines};
use std::collections::HashMap;
use std::sync::Arc;

/// Its one kind.
const PARTICLES: KindId = KindId(0);

static KINDS: [KindAnswers; 1] = [KindAnswers {
    name: "Particles",
    // The core's particle layer's rank (ADR 0141 section 2): after the
    // blended skinned meshes (10) and the echoes (20)
    band: Band::Blended(30),
    // As the upload sorted them
    sort: Sort::Kept,
    cull: Cull::Never,
    blend: Blends::Blended,
    shadow: Redraw::None,
    geometry: Redraw::None,
    albedo: false,
    coverage: Coverage::Own,
    styled: false,
    selectable: false,
    wooze: false,
    wireframe: Lines::None,
}];

/// The file a capture keeps the frame's packed instances in.
pub const PARTICLES_BIN: &str = "particles.bin";

/// The particles' render feature.
#[derive(Default)]
pub struct ParticlesFeature {
    /// The scene pipelines, one a blend, at the scene's sample count.
    pipeline: Option<Arc<ParticlePipeline>>,
    /// The veils' pipelines, single-sample, made the first frame with
    /// particles.
    veils: Option<Arc<VeilPipelines>>,
    /// What every draw reads; it outlives an MSAA change, so instances
    /// uploaded before one still draw after it.
    buffers: Option<ParticleBuffers>,
    /// The frame's draws, sorted: an item's index is its place here.
    draws: Vec<ParticleDrawCall>,
    /// Texture bind groups keyed by texture-cache name ("" = white).
    texture_binds: HashMap<String, Arc<wgpu::BindGroup>>,
    /// Reused CPU staging for the per-frame instance upload.
    scratch: Vec<ParticleInstance>,
    /// Reused CPU staging for the draws' slots (#2314).
    draw_scratch: Vec<u8>,
    /// The sprites, its own cache (the renderer's held them until #1738).
    textures: Option<flint_render::TextureCache>,
}

impl ParticlesFeature {
    /// A feature with nothing built yet: what the package's maker makes.
    pub fn new() -> Self {
        Self::default()
    }

    /// The maker the package registers (`Registry::render_feature`).
    pub fn make(_: &FeatureCx) -> Box<dyn RenderFeature> {
        Box::new(Self::new())
    }

    /// The draws of the frame last prepared.
    pub fn draw_count(&self) -> usize {
        self.draws.len()
    }

    /// The particles of the frame last prepared.
    pub fn instance_count(&self) -> u32 {
        self.draws.iter().map(|d| d.instance_count).sum()
    }

    /// The renderer's blend for an emitter's.
    fn blend_of(mode: ParticleBlendMode) -> Blend {
        match mode {
            ParticleBlendMode::Alpha => Blend::Alpha,
            ParticleBlendMode::Premultiplied => Blend::Premultiplied,
            ParticleBlendMode::Additive => Blend::Additive,
            ParticleBlendMode::Multiply => Blend::Multiply,
        }
    }

    /// The scene pipeline a blend draws through, as the frame's description
    /// names it (#1817; the core's names before #1738).
    fn pipeline_name(mode: ParticleBlendMode) -> &'static str {
        match mode {
            ParticleBlendMode::Alpha => "particles alpha",
            ParticleBlendMode::Premultiplied => "particles premultiplied",
            ParticleBlendMode::Additive => "particles additive",
            ParticleBlendMode::Multiply => "particles multiply",
        }
    }

    /// The quad, the camera and the core's lights, bound once for a run
    /// (the instances go with each draw's slot).
    fn bind_shared(&self, pass: &mut wgpu::RenderPass<'_>, lights: &wgpu::BindGroup) -> Option<()> {
        let pp = self.buffers.as_ref()?;
        pass.set_index_buffer(pp.quad_index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.set_bind_group(0, &pp.uniform_bind_group, &[]);
        pass.set_bind_group(2, lights, &[]);
        Some(())
    }
}

impl RenderFeature for ParticlesFeature {
    fn name(&self) -> &'static str {
        crate::PACKAGE_NAME
    }

    fn kinds(&self) -> &'static [KindAnswers] {
        &KINDS
    }

    fn places(&self) -> &'static [PlaceAt] {
        &[]
    }

    fn build_pipelines(&mut self, cx: &PipelineCx<'_>) {
        let (device, format, samples) = (cx.device, cx.format, cx.samples);
        let lights = cx.layouts.lights;
        // Kept across renderers on the device by the set's key (#911); a
        // later renderer's light group fits, its layout pooled by entries
        let pipeline = flint_render::pipeline_cache::shared(
            device,
            "scene: particles",
            cx.cache_key(),
            || ParticlePipeline::new(device, format, samples, lights),
        );
        if self.buffers.is_none() {
            self.buffers = Some(ParticleBuffers::new(device, &pipeline));
        }
        self.pipeline = Some(pipeline);
    }

    fn new_view(&self) -> Option<Box<dyn std::any::Any + Send>> {
        None
    }

    fn swap_view(&mut self, _: &mut Box<dyn std::any::Any + Send>) {}

    fn bind_scene(&mut self, _: &mut BindCx<'_>, _: &FlintWorld) {
        // Its textures are the hosts' to load (`load_scene_particle_textures`),
        // as they were the renderer's: kept across scenes, as before
    }

    fn prepare(&mut self, cx: &mut PrepareCx<'_>, _: &FlintWorld, inputs: &FeatureInputs<'_>) {
        let frame = inputs.get::<ParticleFrame>();
        self.upload(cx.device, cx.queue, frame);
        if self.draws.is_empty() {
            return;
        }
        // The veils' pipelines, the first frame with particles (as the
        // core made them): kept across renderers like the scene's
        if self.veils.is_none() {
            if let Some(pp) = &self.pipeline {
                let device = cx.device;
                self.veils = Some(flint_render::pipeline_cache::shared(
                    device,
                    "particles: veils",
                    (),
                    || VeilPipelines::new(device, pp),
                ));
            }
        }
        for (n, d) in self.draws.iter().enumerate() {
            cx.push(
                PARTICLES,
                FeatureItem {
                    entity: None,
                    blend: Self::blend_of(d.blend),
                    casts_shadow: false,
                    index: n as u32,
                    mesh: None,
                    bounds: None,
                    // Instanced quads, two triangles each
                    triangles: d.instance_count * 2,
                    // As the core named its particle draws (#1817)
                    pipeline: Self::pipeline_name(d.blend),
                    instances: d.instance_count,
                    soft_edge: false,
                    lod: None,
                },
            );
        }
    }

    fn entity_components(&self) -> &'static [&'static str] {
        &[]
    }

    fn entity(
        &mut self,
        _: &mut EntityCx<'_>,
        _: &FlintWorld,
        _: flint_core::EntityId,
        _: [[f32; 4]; 4],
    ) -> bool {
        false
    }

    fn camera(&mut self, cx: &CameraCx<'_>) {
        if self.draws.is_empty() {
            return;
        }
        let Some(pp) = &self.buffers else {
            return;
        };
        use flint_render::gpu_counts::CountedQueue;
        let uniforms = ParticleUniforms {
            view_proj: cx.view_proj,
            camera_right: cx.right,
            _pad0: 0.0,
            camera_up: cx.up,
            _pad1: 0.0,
        };
        cx.queue
            .write_buffer_counted(&pp.uniform_buffer, 0, bytemuck::cast_slice(&[uniforms]));
    }

    fn encode(&mut self, _: Place, _: &mut EncodeCx<'_>) {}

    fn draw(&self, _: Place, _: &mut PassCx<'_, '_>) {}

    fn records(&self, _: Place) -> Records {
        Records::Yes
    }

    fn casts_into(&self, _: usize, _: Option<f32>) -> bool {
        false
    }

    fn grab(&self, _: &mut EncodeCx<'_>) {}

    fn draws_at(&self, _: Place) -> bool {
        false
    }

    fn targets(&self) -> Vec<(&'static str, wgpu::Texture)> {
        Vec::new()
    }

    fn texture_bytes(&self) -> u64 {
        0
    }

    fn listed(&self, _: Place, _: &mut dyn FnMut(Listed)) -> bool {
        false
    }

    fn draw_items(&self, pass: PassKind, cx: &mut PassCx<'_, '_>, items: &[&FeatureDraw]) {
        if self.bind_shared(cx.pass, cx.lights).is_none() {
            return;
        }
        let Some(buffers) = &self.buffers else {
            return;
        };
        let additive = |d: &ParticleDrawCall| d.blend == ParticleBlendMode::Additive;
        for item in items {
            let Some(d) = self.draws.get(item.index as usize) else {
                continue;
            };
            let pipeline = match pass {
                PassKind::Scene => match &self.pipeline {
                    Some(p) => p.pipeline(d.blend),
                    None => return,
                },
                // An additive particle weighs in by the light it adds and
                // hides nothing; every other covers by its alpha
                PassKind::FogVeil => match &self.veils {
                    Some(v) if additive(d) => &v.fog_light,
                    Some(v) => &v.fog_covers,
                    None => return,
                },
                PassKind::StyleVeil => match &self.veils {
                    Some(v) if additive(d) => &v.style_additive,
                    Some(v) => &v.style_alpha,
                    None => return,
                },
                // It answered no lines
                PassKind::Wireframe { .. } => return,
            };
            // Its twin in a replay's overdraw view (#1817)
            if !cx.set_pipeline(pipeline) {
                continue;
            }
            cx.pass.set_bind_group(
                1,
                buffers.instance_bind_group(),
                &[buffers.draw_offset(item.index)],
            );
            cx.pass
                .set_bind_group(3, d.texture_bind_group.as_ref(), &[]);
            let first = d.first_instance;
            cx.pass
                .draw_indexed(0..6, 0, first..first + d.instance_count);
        }
    }

    fn submitted(&mut self) {}

    fn capture(&self, _: &mut CaptureCx<'_>) -> Option<serde_json::Value> {
        None
    }

    fn restore(
        &mut self,
        _: &mut RestoreCx<'_>,
        _: RestoreSection<'_>,
        _: &InputFiles,
    ) -> Vec<String> {
        Vec::new()
    }

    fn fresh_only(&self, _: &FlintWorld) -> Vec<String> {
        Vec::new()
    }

    fn capture_input(
        &self,
        inputs: &FeatureInputs<'_>,
        world: &FlintWorld,
        files: &mut InputFiles,
    ) -> Option<serde_json::Value> {
        let frame = inputs.get::<ParticleFrame>()?;
        let emitters: Vec<EmitterDraw> = frame
            .draws
            .iter()
            .map(|d| EmitterDraw::of(d, |id| flint_render::frame_replay::entity_name(world, id)))
            .collect();
        files.put(PARTICLES_BIN, frame.bytes().to_vec());
        Some(serde_json::json!({ "emitters": emitters }))
    }

    fn restore_input(
        &self,
        section: InputSection<'_>,
        _: &FlintWorld,
        files: &InputFiles,
    ) -> Option<OwnedInput> {
        let emitters: Vec<EmitterDraw> = match section {
            InputSection::Written(v) => serde_json::from_value(v.get("emitters")?.clone()).ok()?,
            // A capture from before #1738: the draws were `inputs.json`'s
            // top-level `particles`, the stream `replay/particles.bin`
            InputSection::Legacy(inputs) => {
                if !inputs.frame.particles {
                    return None;
                }
                inputs
                    .particles
                    .iter()
                    .filter_map(|e| serde_json::from_value(e.clone()).ok())
                    .collect()
            }
        };
        let bytes = files.get(PARTICLES_BIN)?;
        Some(Box::new(ParticleFrame::read(bytes, &emitters)))
    }

    fn knobs(&self) -> &'static [Knob] {
        &[]
    }

    fn knob_mut(&mut self, _: &str) -> Option<KnobMut<'_>> {
        None
    }

    fn models(&self) -> Option<&dyn flint_render::feature::FeatureModels> {
        None
    }

    fn models_mut(&mut self) -> Option<&mut dyn flint_render::feature::FeatureModels> {
        None
    }
}
