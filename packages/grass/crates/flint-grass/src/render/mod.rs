//! The grass package's render half (ADR 0141, #1742): the grass's compute
//! and draw pipelines, its two shaders and every buffer they read, which
//! flint-render held until this move. Behind the crate's `render` feature,
//! which its `player` part turns on, so a game with `grass = false` links
//! no grass pipeline and its renderer names none.
//!
//! [`GrassFeature`] is a `RenderFeature` with no draw kind: grass is no
//! item. It records at three places, all labelled `Grass`, where the core's
//! grass ran:
//!
//! | place | what |
//! |---|---|
//! | `BeforeShadows` | the compute that scatters this camera's tufts and counts them into the indirect draws' arguments (ADR 0092), refusing a pass knob's repeat (it adds into its target) |
//! | `InShadows` | the blades into the nearest sun cascades its shadows reach (`shadow_distance`, #1788), after the ground's casters |
//! | `Scene(Ground(20))` | the blades, after the terrain package's chunks (`Ground(10)`): one draw it lists, for the description, a replay's draw limit, the draw timer and the stats |
//!
//! It reads the scene's `grass_ground` itself at the bind; a terrain's grass
//! comes from this package's `[with.terrain]` part, over the scene's
//! ground. Its input is [`GrassInput`] (the wind's clock, the comb, the
//! benders), lent by its player part; the comb of woozy grass comes from
//! the living package's beat, read by its `[with.living]` part.

mod ground;
mod pipeline;
mod state;

pub use ground::{load_grass_ground_in, load_scene_grass_ground, LoadedGrassGround};
pub use pipeline::{
    render_source, GrassEntityPosition, GrassGround, GrassHeight, GrassInstanceGpu,
    BLADE_TRIANGLES, MAX_GRASS_ENTITIES,
};

use crate::config::GrassConfig;
use flint_core::components as comp;
use flint_core::field_frame::ShallowWoozeDraw;
use flint_ecs::FlintWorld;
use flint_render::feature::*;
use flint_render::gpu_counts::CountedQueue;
use pipeline::{GrassDrawArgsPair, GrassPipeline};
use serde::{Deserialize, Serialize};
use state::GrassRenderer;
pub use state::TerrainPatch;
use std::sync::Arc;

/// The package's name: the feature's, its capture section's.
pub const NAME: &str = "grass";

/// The most shadow cascades the grass casts into: the nearest ones.
pub const GRASS_SHADOW_CASCADES: usize = 2;

/// Its places' one label: the part's name in F2, a GPU debugger's groups,
/// the pass knobs (`--skip-pass Grass`) and the frame's description.
const LABEL: &str = "Grass";

static PLACES: [PlaceAt; 3] = [
    PlaceAt {
        place: Place::BeforeShadows,
        label: LABEL,
    },
    PlaceAt {
        place: Place::InShadows,
        label: LABEL,
    },
    // The core's grass rank (ADR 0141 section 2): after the terrain's
    // chunks (10), first of the scene's own draws
    PlaceAt {
        place: Place::Scene(Band::Ground(20)),
        label: LABEL,
    },
];

/// What the grass reads of the frame (ADR 0141 section 6): lent by the
/// package's player part through `FrameInputs::features`. Absent, the wind
/// runs on the frame's sway clock (`FrameInputs::sway_time`, else `time`),
/// nothing combs it and nothing bends it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GrassInput {
    /// Holds the wind at this moment (woozy grass's sway on the field's
    /// clock, #252), over the frame's sway clock.
    pub time: Option<f32>,
    /// The comb of woozy grass (#252).
    pub comb: Option<ShallowWoozeDraw>,
    /// What bends the grass (bend-on-contact): the player's camera.
    pub benders: Vec<GrassEntityPosition>,
}

/// The grass a scene's bind grew, and where its settings live (the grass
/// panel's commit writes them there).
#[derive(Debug, Clone, PartialEq)]
pub struct BoundGrass {
    pub config: GrassConfig,
    /// The entity whose component holds the `grass.*` fields.
    pub entity_name: String,
    /// That component: `terrain` or `grass_ground`.
    pub component: &'static str,
}

/// The grass's render feature: the pipelines, the ground it grows on and
/// every buffer the compute and the draws read.
#[derive(Default)]
pub struct GrassFeature {
    /// The compute and draw pipelines at the scene's sample count; `None`
    /// on a device that can't build them (no compute), and then no grass.
    pub(crate) pipeline: Option<Arc<GrassPipeline>>,
    /// The build failed once: an MSAA change doesn't try again.
    failed: bool,
    /// The core's transform layout (the blades' group 0), from
    /// `build_pipelines`, for the grass's own view uniforms.
    pub(crate) transform_layout: Option<wgpu::BindGroupLayout>,
    /// Every buffer and bind group, the config and the ground.
    pub(crate) state: GrassRenderer,
    /// The wind's clock this frame.
    time: f32,
    /// The comb of woozy grass this frame (#252).
    pub(crate) comb: Option<ShallowWoozeDraw>,
    /// What the scene's bind grew, for the panel.
    bound: Option<BoundGrass>,
}

impl GrassFeature {
    /// The maker a package registers (`Registry::render_feature`).
    pub fn make(_: &FeatureCx) -> Box<dyn RenderFeature> {
        Box::<GrassFeature>::default()
    }

    /// What the scene's bind grew: a `grass_ground`'s, or a terrain's (this
    /// package's `[with.terrain]` part sets it).
    pub fn bound(&self) -> Option<&BoundGrass> {
        self.bound.as_ref()
    }

    /// Say what grew (a terrain's grass, `[with.terrain]`).
    pub fn set_bound(&mut self, bound: Option<BoundGrass>) {
        self.bound = bound;
    }

    /// Whether the grass draws this frame: a config that's on, grown on a
    /// ground, on a device with the pipelines.
    fn drawing(&self) -> bool {
        self.state.drawing
    }

    /// The comb and the wind's own clock this frame, from the lent input,
    /// else the living package's beat when the grass asks for it.
    fn woozy(&self, inputs: &FeatureInputs<'_>) -> (Option<f32>, Option<ShallowWoozeDraw>) {
        let input = inputs.get::<GrassInput>();
        let (time, comb) = (input.and_then(|i| i.time), input.and_then(|i| i.comb));
        if time.is_some() || comb.is_some() {
            return (time, comb);
        }
        #[cfg(feature = "living")]
        if let Some(asks) = self.state.config.as_ref().and_then(GrassConfig::wooze_comb) {
            return crate::living::comb(inputs, asks);
        }
        (None, None)
    }
}

impl RenderFeature for GrassFeature {
    fn name(&self) -> &'static str {
        NAME
    }

    fn kinds(&self) -> &'static [KindAnswers] {
        &[]
    }

    fn places(&self) -> &'static [PlaceAt] {
        &PLACES
    }

    /// The compute and draw pipelines (`GrassPipeline`), kept across
    /// renderers by the pipeline cache under the set's key, as the core's
    /// were. A GPU that can't build them goes without grass.
    fn build_pipelines(&mut self, cx: &PipelineCx<'_>) {
        self.transform_layout = Some(cx.layouts.transform.clone());
        if self.failed {
            return;
        }
        let (device, format, samples) = (cx.device, cx.format, cx.samples);
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            flint_render::pipeline_cache::shared_some(
                device,
                "scene: grass",
                cx.cache_key(),
                || {
                    GrassPipeline::new(
                        device,
                        format,
                        cx.layouts.transform,
                        cx.layouts.lights,
                        samples,
                    )
                },
            )
        }))
        .unwrap_or_else(|_| None);
        if built.is_none() {
            tracing::warn!("Grass pipeline creation failed — grass disabled");
            self.failed = true;
        }
        self.pipeline = built;
    }

    fn new_view(&self) -> Option<Box<dyn std::any::Any + Send>> {
        None
    }

    fn swap_view(&mut self, _: &mut Box<dyn std::any::Any + Send>) {}

    /// The last scene's grass unloaded, then this scene's `grass_ground`
    /// grown (ADR 0089). A terrain's comes after, from the package's
    /// `[with.terrain]` part, unless a `grass_ground`'s is in.
    fn bind_scene(&mut self, cx: &mut BindCx<'_>, world: &FlintWorld) {
        self.unload_grass();
        self.bound = None;
        let (project, scene_dir) = (&cx.assets.project, cx.assets.scene_dir.as_path());
        self.bound = load_grass_ground_in(world, project, scene_dir, cx.device, cx.queue, self)
            .map(|ground| BoundGrass {
                config: ground.config,
                entity_name: ground.entity_name,
                component: comp::GRASS_GROUND,
            });
    }

    /// The frame's clock, comb and benders; a config that grew past its
    /// buffer gets a new one; and whether it draws.
    fn prepare(&mut self, cx: &mut PrepareCx<'_>, _: &FlintWorld, inputs: &FeatureInputs<'_>) {
        if self.state.needs_realloc {
            if let Some(config) = self.state.config.clone() {
                self.reload_grass_config(cx.device, config);
            }
        }
        let (time, comb) = self.woozy(inputs);
        self.time = time.unwrap_or(cx.sway_time);
        self.comb = comb;
        let benders = inputs
            .get::<GrassInput>()
            .map_or(&[][..], |i| i.benders.as_slice());
        self.update_grass_entities(cx.queue, benders);
        let enabled = self.state.config.as_ref().is_some_and(|c| c.enabled);
        if !enabled {
            self.state.instance_count = 0;
        }
        self.state.drawing =
            enabled && self.pipeline.is_some() && self.state.draw_args_buffer.is_some();
    }

    /// The blades' own view uniforms (its vertex shader reads only
    /// `view_proj` and `camera_pos`), so grass on a game's ground draws
    /// with no terrain loaded.
    fn camera(&mut self, cx: &CameraCx<'_>) {
        if let Some(buf) = &self.state.transform_buffer {
            let identity = identity();
            let uniforms = TransformUniforms {
                view_proj: cx.view_proj,
                model: identity,
                model_inv_transpose: identity,
                camera_pos: cx.camera_pos,
                _pad: 0.0,
            };
            cx.queue
                .write_buffer_counted(buf, 0, bytemuck::cast_slice(&[uniforms]));
        }
    }

    /// The compute (ADR 0092): this camera's blades, culled to its view,
    /// before the shadow pass so the cascades cast this frame's. Nothing
    /// waits on it: the draws read the count on the GPU, and the stats get
    /// it a frame or so late.
    fn encode(&mut self, place: Place, cx: &mut EncodeCx<'_>) {
        if place != Place::BeforeShadows {
            return;
        }
        let time = self.time;
        self.dispatch_grass_compute(
            cx.device,
            cx.queue,
            cx.encoder,
            cx.camera,
            time,
            cx.sun_shadows,
            cx.size,
        );
        // Its count is read back once the frame is submitted
        self.state.readback_due = true;
    }

    fn records(&self, place: Place) -> Records {
        match place {
            Place::BeforeShadows => match &self.state.config {
                None => Records::Idle("no grass in the scene"),
                Some(c) if !c.enabled => Records::Idle("grass is off (enabled = false)"),
                // It counts blades into its draw arguments, which reset
                // once a frame: a second run would double them (#1317)
                Some(_) => Records::Once(flint_render::pass_knobs::ADDS_INTO_ITS_TARGET),
            },
            _ if self.drawing() => Records::Yes,
            _ => Records::Idle("no grass drawn"),
        }
    }

    /// Into the nearest cascades its shadows reach: `shadow_distance` from
    /// the camera, so no cascade that starts past it, and none at 0 (#1788).
    fn casts_into(&self, layer: usize, from: Option<f32>) -> bool {
        let reach = self
            .state
            .config
            .as_ref()
            .map_or(0.0, |c| c.shadow_distance);
        self.drawing()
            && reach > 0.0
            && layer < GRASS_SHADOW_CASCADES
            && from.is_some_and(|from| from < reach)
    }

    fn grab(&self, _: &mut EncodeCx<'_>) {}

    /// At its in-pass places, while it draws (the core's `also` for the
    /// shadows; the scene's draw is `listed`'s)
    fn draws_at(&self, _: Place) -> bool {
        self.drawing()
    }

    fn targets(&self) -> Vec<(&'static str, wgpu::Texture)> {
        Vec::new()
    }

    fn texture_bytes(&self) -> u64 {
        0
    }

    fn entity_components(&self) -> &'static [&'static str] {
        &[]
    }

    fn entity(
        &mut self,
        _: &mut EntityCx<'_>,
        _: &flint_ecs::FlintWorld,
        _: flint_core::EntityId,
        _: [[f32; 4]; 4],
    ) -> bool {
        false
    }

    /// One draw, its tufts (#1742): the description's `Grass`, a replay's
    /// draw limit and timer, and the stats' row; none while it draws none.
    fn listed(&self, place: Place, list: &mut dyn FnMut(Listed)) -> bool {
        if !matches!(place, Place::Scene(_)) {
            return false;
        }
        if self.drawing() {
            // Each tuft is its blades (the far ones fold some away in the
            // vertex shader, which the count doesn't see)
            let blades = self.state.config.as_ref().map_or(0, |c| c.blades);
            let instances = self.state.instance_count;
            list(Listed {
                what: LABEL,
                pipeline: NAME,
                instances,
                triangles: instances * blades * BLADE_TRIANGLES,
            });
        }
        true
    }

    fn draw(&self, place: Place, cx: &mut PassCx<'_, '_>) {
        let (Some(gp), Some(render_bg), Some(instance_bg), Some(args)) = (
            &self.pipeline,
            &self.state.render_uniform_bind_group,
            &self.state.render_instance_bind_group,
            &self.state.draw_args_buffer,
        ) else {
            return;
        };
        match place {
            Place::InShadows => {
                let Some((buffer, bind)) =
                    cx.shadow_layer.and_then(|l| self.state.shadow_binds.get(l))
                else {
                    return;
                };
                // The cascade's view, in the core's transform layout
                if let Some(queue) = cx.queue {
                    let identity = identity();
                    let uniforms = TransformUniforms {
                        view_proj: cx.view_proj,
                        model: identity,
                        model_inv_transpose: identity,
                        camera_pos: [0.0; 3],
                        _pad: 0.0,
                    };
                    queue.write_buffer_counted(buffer, 0, bytemuck::cast_slice(&[uniforms]));
                }
                let pass = &mut *cx.pass;
                pass.set_pipeline(&gp.shadow_pipeline);
                pass.set_bind_group(0, bind, &[]);
                pass.set_bind_group(1, render_bg, &[]);
                pass.set_bind_group(2, &gp.shadow_dummy_bind_group, &[]);
                pass.set_bind_group(3, instance_bg, &[]);
                pass.set_vertex_buffer(0, gp.blade_vertex_buffer.slice(..));
                // A shadow's own indices and arguments: fewer blades a
                // tuft, a triangle each (#1788)
                pass.set_index_buffer(gp.shadow_index_buffer.slice(..), wgpu::IndexFormat::Uint16);
                // The count is the compute pass's (ADR 0092)
                pass.draw_indexed_indirect(args, GrassDrawArgsPair::SHADOW_OFFSET);
            }
            Place::Scene(_) => {
                // Its one listed draw, unless a replay's draw limit cuts it
                if cx.listed_limit == 0 {
                    return;
                }
                // Its twin in a replay's overdraw view (#1817)
                let Some(pipeline) = cx.pipeline(&gp.render_pipeline) else {
                    return;
                };
                let lights = cx.lights;
                let transform_bg = self.state.transform_bind_group.as_ref();
                cx.timed(|pass| {
                    // Group 0: the grass's own view uniforms
                    if let Some(transform_bg) = transform_bg {
                        pass.set_bind_group(0, transform_bg, &[]);
                    }
                    pass.set_pipeline(&pipeline);
                    pass.set_bind_group(1, render_bg, &[]);
                    pass.set_bind_group(2, lights, &[]);
                    pass.set_bind_group(3, instance_bg, &[]);
                    pass.set_vertex_buffer(0, gp.blade_vertex_buffer.slice(..));
                    pass.set_index_buffer(
                        gp.blade_index_buffer.slice(..),
                        wgpu::IndexFormat::Uint16,
                    );
                    // The count is the compute pass's, culled to the view (ADR 0092)
                    pass.draw_indexed_indirect(args, 0);
                });
            }
            Place::BeforeShadows | Place::AfterScene | Place::OverFrame | Place::Grab => {}
        }
    }

    fn draw_items(&self, _: PassKind, _: &mut PassCx<'_, '_>, _: &[&FeatureDraw]) {}

    /// The blade count's read-back, now the frame that dispatched it is in.
    fn submitted(&mut self) {
        if std::mem::take(&mut self.state.readback_due) {
            if let Some(readback) = &mut self.state.count_readback {
                readback.start_map();
            }
        }
    }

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

    /// Its input as the frame takes it: the wind's own clock and the comb
    /// (the lent input's, else living's beat), and the benders. `None` for a
    /// frame that has none of them, so a capture of a still writes no
    /// section.
    /// A ground's mask, repainted at runtime (`update_grass_mask`), is
    /// the scene's at load in a replay.
    fn fresh_only(&self, world: &FlintWorld) -> Vec<String> {
        if world.entities_with_component(comp::GRASS_GROUND).is_empty() {
            return Vec::new();
        }
        vec!["grass_ground: mask repaints since load (update_grass_mask)".into()]
    }

    fn capture_input(
        &self,
        inputs: &FeatureInputs<'_>,
        _: &FlintWorld,
        _: &mut InputFiles,
    ) -> Option<serde_json::Value> {
        let (time, comb) = self.woozy(inputs);
        let benders: Vec<[f32; 3]> = inputs
            .get::<GrassInput>()
            .map(|i| i.benders.iter().map(|b| b.position).collect())
            .unwrap_or_default();
        let section = GrassSection {
            time,
            comb: comb.map(CombState::of),
            benders,
        };
        (section != GrassSection::default()).then(|| serde_json::to_value(section).ok())?
    }

    /// The input again: from its section, or from a capture before
    /// sections, the core's old `grass_time`, `grass_wooze` and
    /// `grass_benders` (#1742's legacy read).
    fn restore_input(
        &self,
        section: InputSection<'_>,
        _: &FlintWorld,
        _: &InputFiles,
    ) -> Option<OwnedInput> {
        let section = match section {
            InputSection::Written(value) => serde_json::from_value(value.clone()).ok()?,
            InputSection::Legacy(inputs) => GrassSection {
                time: inputs.frame.grass_time,
                comb: inputs.frame.grass_wooze.as_ref().map(|w| CombState {
                    amplitude: w.amplitude,
                    wavelength: w.wavelength,
                    index: w.index,
                    weight: w.weight,
                }),
                benders: inputs.frame.grass_benders.clone(),
            },
        };
        if section == GrassSection::default() {
            return None;
        }
        Some(Box::new(GrassInput {
            time: section.time,
            comb: section.comb.map(|c| ShallowWoozeDraw {
                amplitude: c.amplitude,
                wavelength: c.wavelength,
                index: c.index,
                weight: c.weight,
            }),
            benders: section
                .benders
                .iter()
                .map(|&position| GrassEntityPosition {
                    position,
                    _pad: 0.0,
                })
                .collect(),
        }))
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

/// The grass's section of a capture's inputs (`inputs.json`'s
/// `frame.features.grass`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct GrassSection {
    #[serde(skip_serializing_if = "Option::is_none")]
    time: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    comb: Option<CombState>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    benders: Vec<[f32; 3]>,
}

/// The comb as data (a `ShallowWoozeDraw`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct CombState {
    amplitude: f32,
    wavelength: f32,
    index: u64,
    weight: f32,
}

impl CombState {
    fn of(d: ShallowWoozeDraw) -> Self {
        Self {
            amplitude: d.amplitude,
            wavelength: d.wavelength,
            index: d.index,
            weight: d.weight,
        }
    }
}

fn identity() -> [[f32; 4]; 4] {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_round_trips_and_an_empty_frame_writes_none() {
        let feature = GrassFeature::default();
        let world = FlintWorld::new();
        let none = FeatureInputs::default();
        assert!(feature
            .capture_input(&none, &world, &mut InputFiles::default())
            .is_none());
        let input = GrassInput {
            time: Some(1.25),
            comb: Some(ShallowWoozeDraw {
                amplitude: 0.2,
                wavelength: 3.0,
                index: 7,
                weight: 0.5,
            }),
            benders: vec![GrassEntityPosition {
                position: [1.0, 2.0, 3.0],
                _pad: 0.0,
            }],
        };
        let mut inputs = FeatureInputs::default();
        inputs.give(&input);
        let section = feature
            .capture_input(&inputs, &world, &mut InputFiles::default())
            .unwrap();
        let back = feature
            .restore_input(
                InputSection::Written(&section),
                &world,
                &InputFiles::default(),
            )
            .unwrap();
        assert_eq!(back.downcast_ref::<GrassInput>(), Some(&input));
    }

    /// The places are where the core's grass ran, under its one label.
    #[test]
    fn the_places_are_the_cores_grass_under_one_label() {
        let places: Vec<Place> = PLACES.iter().map(|p| p.place).collect();
        assert_eq!(
            places,
            [
                Place::BeforeShadows,
                Place::InShadows,
                Place::Scene(Band::Ground(20))
            ]
        );
        assert!(PLACES.iter().all(|p| p.label == "Grass"));
    }
}
