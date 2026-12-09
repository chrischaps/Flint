//! The sprite package's render half (#1665, ADR 0141 section 14): the 2D
//! sprite pass, which was flint-render's.
//!
//! [`SpriteFeature`] has no draw kind. It reads each entity with a `sprite`
//! or a `ui_text` in the renderer's walk of the world
//! ([`RenderFeature::entity`], in the walk's order and with the matrix the
//! entity is drawn with, held on twos): a billboard goes back to the kernel
//! as its `Billboard` kind ([`EntityCx::billboard`]), and a 2D sprite, its
//! tiles and its text's glyphs are collected. At `prepare` they are sorted
//! by layer and texture and grouped into instanced batches, one draw each,
//! which it draws at the scene pass's `Sprites` band
//! (`Place::Scene(Band::Sprites(10))`, the rank the core's 2D sprites had:
//! after the billboards and the grid, before the blended meshes) and lists
//! there ([`RenderFeature::listed`]), so a frame's description, a replay's
//! draw limit and draw timer and the stats count each batch as they did.
//!
//! Its pipeline is built at every `build_pipelines` and kept by no cache:
//! it holds the camera's uniform buffer, which `camera` writes.
//!
//! Another package's 2D draws go between the batches by layer through
//! [`layered`], the 2D-draw point ADR 0141 decision 16 gives this package.

mod extract;
pub mod layered;
mod pipeline;

use layered::Step;
pub use layered::{LayerDraw, Layered2d, Layered2dBuild, Layered2dPass};
pub use pipeline::{Sprite2dBatch, Sprite2dInstanceGpu, Sprite2dPipeline, Sprite2dUniforms};

use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_render::feature::*;
use flint_render::gpu_counts::{CountedDevice, CountedQueue};
use flint_render::TextureCache;

/// What a batch is in a frame's description and its stats.
pub const BATCH: &str = "Sprite batch";
/// The batches' pipeline, as a frame's description names it.
pub const PIPELINE: &str = "sprite2d";

/// The one place it draws at.
const PLACE: Place = Place::Scene(Band::Sprites(10));

static PLACES: [PlaceAt; 1] = [PlaceAt {
    place: PLACE,
    label: crate::PASS_LABEL,
}];

/// The components whose entities it draws: a sprite (and the text on it),
/// and text alone.
static COMPONENTS: [&str; 2] = [crate::components::SPRITE, crate::components::UI_TEXT];

/// One 2D instance collected in the walk: its texture's name and layer,
/// which the batches sort by.
type Collected = (String, i32, Sprite2dInstanceGpu);

/// The sprites' render feature.
#[derive(Default)]
pub struct SpriteFeature {
    /// The 2D pipeline at the scene's sample count, with its camera
    /// uniform.
    pipeline: Option<Sprite2dPipeline>,
    /// The 2D instances of the walk numbered `walk`.
    collected: Vec<Collected>,
    walk: u64,
    /// The frame's batches, in draw order, each with its lowest and highest
    /// layer.
    batches: Vec<Sprite2dBatch>,
    batch_layers: Vec<(i32, i32)>,
    /// The 2D-draw point's draws (`add_layered`), each built yet or not.
    layered: Vec<(Box<dyn Layered2d>, bool)>,
    /// The frame's layered draws, by layer (stable): which, and the draw.
    layer_draws: Vec<(usize, LayerDraw)>,
    /// The frame's draw order.
    steps: Vec<Step>,
    /// The target the pipelines were last built for, for a layered draw
    /// added after.
    target: Option<(wgpu::TextureFormat, u32)>,
}

impl SpriteFeature {
    /// A feature with nothing built yet: what the package's maker makes.
    pub fn new() -> Self {
        Self::default()
    }

    /// The maker the package registers (`Registry::render_feature`).
    pub fn make(_: &FeatureCx) -> Box<dyn RenderFeature> {
        Box::new(Self::new())
    }

    /// The batches of the frame last prepared.
    pub fn batch_count(&self) -> usize {
        self.batches.len()
    }

    /// Add a draw of another package's among the sprite layers (ADR 0141
    /// decision 16): built the next frame, drawn from then on.
    pub fn add_layered(&mut self, draw: Box<dyn Layered2d>) {
        self.layered.push((draw, false));
    }

    /// The layered draw of type `T`, if one was added.
    pub fn layered_mut<T: Layered2d>(&mut self) -> Option<&mut T> {
        self.layered
            .iter_mut()
            .find_map(|(d, _)| (&mut **d as &mut dyn std::any::Any).downcast_mut::<T>())
    }

    /// Build the layered draws not built for `device` at the last target.
    fn build_layered(&mut self, device: &wgpu::Device, all: bool) {
        let (Some(sp), Some((format, samples))) = (&self.pipeline, self.target) else {
            return;
        };
        let cx = Layered2dBuild {
            device,
            format,
            samples,
            view_layout: &sp.uniform_bind_group_layout,
        };
        for (draw, built) in &mut self.layered {
            if all || !*built {
                draw.build(&cx);
                *built = true;
            }
        }
    }

    /// Forget what an earlier walk collected.
    fn walking(&mut self, walk: u64) {
        if self.walk != walk {
            self.collected.clear();
            self.walk = walk;
        }
    }

    /// Sort the collected instances by layer, then texture, and group each
    /// run of one texture into a batch (one instanced draw), split where a
    /// layered draw's layer falls inside one (`splits`, sorted).
    fn batch(&mut self, device: &wgpu::Device, tex_cache: &TextureCache, splits: &[i32]) {
        let mut collected = std::mem::take(&mut self.collected);
        if collected.is_empty() {
            return;
        }
        let Some(sp) = &self.pipeline else {
            return;
        };

        // Sort by (layer, texture_name) for optimal batching
        collected.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

        // Group consecutive same-texture sprites into batches
        let keys: Vec<(&str, i32)> = collected.iter().map(|(t, l, _)| (t.as_str(), *l)).collect();
        for run in layered::runs(&keys, splits) {
            let (batch_start, batch_end) = (run.start, run.end);
            let batch_tex = &collected[batch_start].0;
            self.batch_layers
                .push((collected[batch_start].1, collected[batch_end - 1].1));

            let instances: Vec<Sprite2dInstanceGpu> = collected[batch_start..batch_end]
                .iter()
                .map(|(_, _, inst)| *inst)
                .collect();

            let instance_buffer =
                device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                    label: Some("Sprite2D Instance Buffer"),
                    contents: bytemuck::cast_slice(&instances),
                    usage: wgpu::BufferUsages::STORAGE,
                });

            let instance_bind_group =
                device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    layout: &sp.instance_bind_group_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: instance_buffer.as_entire_binding(),
                    }],
                    label: Some("Sprite2D Instance Bind Group"),
                });

            // The texture, or white when it names none or none is loaded
            let tex = (!batch_tex.is_empty())
                .then(|| tex_cache.get(batch_tex))
                .flatten()
                .unwrap_or(&tex_cache.default_white);

            let texture_bind_group = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                layout: &sp.texture_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&tex.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&tex.sampler),
                    },
                ],
                label: Some("Sprite2D Texture Bind Group"),
            });

            self.batches.push(Sprite2dBatch {
                instance_buffer,
                instance_count: instances.len() as u32,
                texture_bind_group,
                instance_bind_group,
            });
        }
    }
}

impl RenderFeature for SpriteFeature {
    fn name(&self) -> &'static str {
        crate::PACKAGE_NAME
    }

    fn kinds(&self) -> &'static [KindAnswers] {
        &[]
    }

    fn places(&self) -> &'static [PlaceAt] {
        &PLACES
    }

    fn build_pipelines(&mut self, cx: &PipelineCx<'_>) {
        // Not kept across renderers (#911): it holds the camera's uniform
        self.pipeline = Some(Sprite2dPipeline::new(cx.device, cx.format, cx.samples));
        self.target = Some((cx.format, cx.samples));
        self.build_layered(cx.device, true);
    }

    fn new_view(&self) -> Option<Box<dyn std::any::Any + Send>> {
        None
    }

    fn swap_view(&mut self, _: &mut Box<dyn std::any::Any + Send>) {}

    fn bind_scene(&mut self, _: &mut BindCx<'_>, _: &FlintWorld) {
        // Its textures and fonts are the kernel's to load with the scene's
        // (`load_textures_from_world`, `load_ui_font`)
    }

    fn prepare(&mut self, cx: &mut PrepareCx<'_>, world: &FlintWorld, _: &FeatureInputs<'_>) {
        self.walking(cx.walk);
        self.batches.clear();
        self.batch_layers.clear();
        self.layer_draws.clear();
        self.steps.clear();
        // The 2D-draw point's draws first: their layers split the batches
        if !self.layered.is_empty() {
            self.build_layered(cx.device, false);
            let mut draws = Vec::new();
            for (n, (layered, built)) in self.layered.iter_mut().enumerate() {
                if *built {
                    draws.clear();
                    layered.prepare(cx, world, &mut draws);
                    self.layer_draws.extend(draws.iter().map(|d| (n, *d)));
                }
            }
            self.layer_draws.sort_by_key(|(_, d)| d.layer);
        }
        let splits: Vec<i32> = self.layer_draws.iter().map(|(_, d)| d.layer).collect();
        if let Some(tex_cache) = cx.textures {
            self.batch(cx.device, tex_cache, &splits);
        }
        self.collected.clear();
        if self.pipeline.is_some() {
            self.steps = layered::steps(&self.batch_layers, &splits);
        }
    }

    fn entity_components(&self) -> &'static [&'static str] {
        &COMPONENTS
    }

    fn entity(
        &mut self,
        cx: &mut EntityCx<'_>,
        world: &FlintWorld,
        id: EntityId,
        matrix: [[f32; 4]; 4],
    ) -> bool {
        self.walking(cx.walk);
        let world_pos = [matrix[3][0], matrix[3][1], matrix[3][2]];
        let sprite = world.view(id, crate::components::SPRITE);
        if sprite.exists() {
            let turn = extract::Turn::of(&matrix);
            extract::sprite_entity(cx, world, id, &sprite, world_pos, turn, &mut self.collected);
            return true;
        }
        // Text with no sprite under it
        extract::ui_text_entity(cx, world, id, world_pos, &mut self.collected)
    }

    fn camera(&mut self, cx: &CameraCx<'_>) {
        for (layered, _) in &mut self.layered {
            layered.camera(cx);
        }
        if let Some(sp) = &self.pipeline {
            if !self.steps.is_empty() {
                let uniforms = Sprite2dUniforms {
                    view_proj: cx.view_proj,
                };
                cx.queue.write_buffer_counted(
                    &sp.uniform_buffer,
                    0,
                    bytemuck::cast_slice(&[uniforms]),
                );
            }
        }
    }

    fn encode(&mut self, _: Place, _: &mut EncodeCx<'_>) {}

    fn draw(&self, _: Place, cx: &mut PassCx<'_, '_>) {
        let Some(sp) = &self.pipeline else {
            return;
        };
        // The sprites' pipeline, bound again after a layered draw set its own
        let mut bound = false;
        for step in self.steps.iter().take(cx.listed_limit) {
            match *step {
                Step::Batch(b) => {
                    if !bound {
                        // Its twin in a replay's overdraw view (#1817)
                        if !cx.set_pipeline(&sp.pipeline) {
                            continue;
                        }
                        cx.pass.set_index_buffer(
                            sp.quad_index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        cx.pass.set_bind_group(0, &sp.uniform_bind_group, &[]);
                        bound = true;
                    }
                    let batch = &self.batches[b];
                    cx.timed(|pass| {
                        pass.set_bind_group(1, &batch.instance_bind_group, &[]);
                        pass.set_bind_group(2, &batch.texture_bind_group, &[]);
                        pass.draw_indexed(0..6, 0, 0..batch.instance_count);
                    });
                }
                Step::Layered(n) => {
                    let (which, draw) = self.layer_draws[n];
                    let layered = &self.layered[which].0;
                    let pick = cx.pick();
                    cx.timed(|pass| {
                        pass.set_bind_group(0, &sp.uniform_bind_group, &[]);
                        layered.draw(
                            draw.index,
                            &mut Layered2dPass {
                                pass,
                                view: &sp.uniform_bind_group,
                                pick,
                            },
                        );
                    });
                    bound = false;
                }
            }
        }
    }

    fn records(&self, _: Place) -> Records {
        Records::Yes
    }

    fn casts_into(&self, _: usize, _: Option<f32>) -> bool {
        false
    }

    fn grab(&self, _: &mut EncodeCx<'_>) {}

    /// Its place lists its draws, so what it draws this frame is `listed`'s
    fn draws_at(&self, _: Place) -> bool {
        true
    }

    fn targets(&self) -> Vec<(&'static str, wgpu::Texture)> {
        Vec::new()
    }

    fn texture_bytes(&self) -> u64 {
        0
    }

    fn listed(&self, _: Place, list: &mut dyn FnMut(Listed)) -> bool {
        for step in &self.steps {
            list(match *step {
                Step::Batch(b) => {
                    let batch = &self.batches[b];
                    Listed {
                        what: BATCH,
                        pipeline: PIPELINE,
                        instances: batch.instance_count,
                        // Instanced quads, two triangles each
                        triangles: batch.instance_count * 2,
                    }
                }
                Step::Layered(n) => {
                    let (which, draw) = self.layer_draws[n];
                    let layered = &self.layered[which].0;
                    Listed {
                        what: layered.name(),
                        pipeline: layered.pipeline_name(),
                        instances: draw.instances,
                        triangles: draw.triangles,
                    }
                }
            });
        }
        true
    }

    fn draw_items(&self, _: PassKind, _: &mut PassCx<'_, '_>, _: &[&FeatureDraw]) {}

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
        _: &FeatureInputs<'_>,
        _: &FlintWorld,
        _: &mut InputFiles,
    ) -> Option<serde_json::Value> {
        // Read from the world, which a capture keeps
        None
    }

    fn restore_input(
        &self,
        _: InputSection<'_>,
        _: &FlintWorld,
        _: &InputFiles,
    ) -> Option<OwnedInput> {
        None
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

#[cfg(test)]
mod tests {
    #[test]
    fn sprite2d_shader_wgsl_parses() {
        let source = include_str!("sprite2d_shader.wgsl");
        naga::front::wgsl::parse_str(source).expect("sprite2d_shader.wgsl failed to parse");
    }
}
