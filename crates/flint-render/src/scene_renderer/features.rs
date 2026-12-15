//! The renderer's render features (ADR 0141, #1736): the list a host
//! handed it at its build, each feature's kinds as draw-list slots, and the
//! order of the scene pass with them in it.
//!
//! [`FeatureSet::new`] reads every feature's kinds and places once. A kind
//! becomes a slot of the draw list, numbered across features in their
//! order, and every slot and place is put in the scene pass's order by its
//! band and rank, among the ranks the core still draws at itself
//! ([`RESERVED_RANKS`](crate::feature::RESERVED_RANKS)). A feature whose
//! kind or place takes a rank that is already taken, or a label another
//! part has, is left out with an error naming both: two parts at one rank
//! would draw in an order nothing decides.
//!
//! With no feature the order is [`CORE_ORDER`], the frame's own, so a
//! kernel frame takes every path it took before the seam.

use super::draw_list::{Blend, Draw, DrawItem, Slot, Stage, CORE_ORDER};
use super::Layer;
use crate::feature::{
    Band, Blends, FeatureDraw, FeatureItem, KindAnswers, KindId, Place, RenderFeature, Sort,
};
use flint_import::ImportResult;
use std::collections::HashSet;

/// One feature kind, as a slot of the draw list.
pub(crate) struct KindSlot {
    pub answers: &'static KindAnswers,
}

/// One place a feature records at.
#[derive(Clone, Copy)]
pub(crate) struct FeaturePlace {
    pub feature: u16,
    pub place: Place,
    pub label: &'static str,
}

/// The renderer's features, in the host's order, and what they asked for.
#[derive(Default)]
pub(crate) struct FeatureSet {
    pub list: Vec<Box<dyn RenderFeature>>,
    /// Every feature's kinds, in order: the draw list's kind slots.
    pub kinds: Vec<KindSlot>,
    /// Each feature's first kind slot, and one past its last.
    pub kind_ranges: Vec<std::ops::Range<usize>>,
    /// Every place, in the features' order.
    pub places: Vec<FeaturePlace>,
    /// Each feature that draws entities itself, and the components it
    /// asks for them by (`RenderFeature::entity_components`, #1665).
    pub entity_components: Vec<(u16, &'static [&'static str])>,
    /// The scene pass's order with the features' kinds and places in it.
    pub order: Vec<(Stage, Slot)>,
    /// The camera this view draws through, set at
    /// `update_per_frame_uniforms`, for the scene pass's [`PassCx`](crate::feature::PassCx).
    pub view_proj: [[f32; 4]; 4],
    /// A host took this frame's inputs as data
    /// ([`frame_inputs_state`](super::SceneRenderer::frame_inputs_state),
    /// #1737), so the next `prepare` keeps the features' input sections for
    /// the frame's description, which the player arms only after it.
    pub keep_inputs: bool,
    /// The input sections of the frame last prepared, when it was kept,
    /// described or captured: `describe_frame`'s `features.<name>.input`.
    pub frame_inputs: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    /// A feature asked for the refraction grab this frame
    /// ([`PrepareCx::ask_grab`](crate::feature::PrepareCx::ask_grab), #1741).
    pub grab_asked: bool,
    /// The grab runs this frame: asked, through the HDR chain, shaded.
    pub grab_this_frame: bool,
    /// Where a pass gathers the run it hands a feature, kept from run to
    /// run ([`runs`](Self::runs), #1786).
    run: RunBuffer,
    /// The features that hold models ([`RenderFeature::models`], read once,
    /// #1843), by place in `list`.
    model_holders: Vec<usize>,
    /// The models no feature here would take, each said once: the model
    /// loader reads none of their files again.
    unheld: HashSet<String>,
}

/// The buffer a run of one kind's draws is gathered in (#1786). A run
/// borrows the frame's draw list, so the set keeps the buffer empty, as
/// borrows of no frame, and lends it to each run: a steady frame allocates
/// nothing to hand a feature its items, where a `Vec` a run made one a kind
/// a pass. `Cell`, since the passes hold the renderer shared; a run that
/// starts while another holds it gathers in a buffer of its own.
#[derive(Default)]
struct RunBuffer(std::cell::Cell<Vec<&'static FeatureDraw>>);

/// `run` emptied, as borrows of another lifetime, in its own allocation:
/// collecting a vector's `into_iter().map(..)` into a type of the same size
/// and alignment reuses the source's buffer (std's in-place collect), and
/// an empty one maps nothing. `tests/feature_frame_allocs.rs` holds it.
fn recycle<'b>(mut run: Vec<&FeatureDraw>) -> Vec<&'b FeatureDraw> {
    run.clear();
    run.into_iter().map(|_| unreachable!("emptied")).collect()
}

/// Runs of feature draws handed to their features as a pass walks the
/// list in its order ([`FeatureSet::runs`]): an item of the run's kind
/// joins it, one of another kind hands the run over first, and the pass
/// hands it over with [`flush`](Self::flush) before it draws something of
/// its own (the fog veil's meshes) and at its end.
pub(crate) struct Runs<'s, 'a> {
    set: &'s FeatureSet,
    kind: crate::feature::PassKind,
    lights: &'s wgpu::BindGroup,
    run: Vec<&'a FeatureDraw>,
    /// The overdraw view's twins, lent to each run's `PassCx` (#1817).
    twins: Option<crate::scene_renderer::TwinPick<'s>>,
}

impl<'s, 'a> Runs<'s, 'a> {
    /// Lend each run the overdraw view's twins (#1817): the feature's
    /// `PassCx::set_pipeline` then binds each pipeline's counting twin.
    pub fn lend_twins(mut self, twins: Option<crate::scene_renderer::TwinPick<'s>>) -> Self {
        self.twins = twins;
        self
    }

    /// Add `item` to the run; an item that is no feature's is passed over.
    pub fn push(&mut self, pass: &mut wgpu::RenderPass<'_>, item: &'a DrawItem) {
        let Draw::Feature(d) = &item.draw else {
            return;
        };
        if self.run.first().is_some_and(|f| f.slot != d.slot) {
            self.flush(pass);
        }
        self.run.push(d);
    }

    /// Hand the run gathered so far to its feature, one `draw_items`.
    pub fn flush(&mut self, pass: &mut wgpu::RenderPass<'_>) {
        let Some(first) = self.run.first() else {
            return;
        };
        let mut cx = crate::feature::PassCx {
            pass,
            lights: self.lights,
            view_proj: self.set.view_proj,
            shadow_layer: None,
            queue: None,
            listed_limit: usize::MAX,
            times: None,
            twins: self.twins,
        };
        self.set.list[first.feature as usize].draw_items(self.kind, &mut cx, &self.run);
        self.run.clear();
    }
}

impl Drop for Runs<'_, '_> {
    fn drop(&mut self) {
        debug_assert!(self.run.is_empty(), "a run left unflushed");
        self.set.run.0.set(recycle(std::mem::take(&mut self.run)));
    }
}

/// The core's own parts at a band's ranks, in the scene pass's order: none
/// is left since the ocean (#1741) and the grass (#1742) moved out.
fn reserved(_: Band) -> Option<Slot> {
    None
}

fn stage_of(band: Band) -> Stage {
    match band {
        Band::Ground(_) => Stage::Ground,
        Band::Water(_) => Stage::Water,
        Band::Opaque(_) => Stage::Opaque,
        Band::Sprites(_) => Stage::Sprites,
        Band::Blended(_) => Stage::Blended,
    }
}

/// The core's labels a feature's place may not take (the frame's timed
/// parts and the scene pass's groups).
const CORE_LABELS: &[&str] = &[
    "Shadows",
    "Scene",
    "Overdraw",
    "Fog veil",
    "Style mask",
    "Style albedo",
    "Selection mask",
    "Selection outline",
    "World lines",
    "Depth upscale",
    "Composite",
    "FXAA",
    "Bloom",
    "SSAO",
    "Volumetric",
    "Sky",
];

impl FeatureSet {
    /// The set of `features`, each read once; one that takes a rank or a
    /// label already taken is left out, with an error.
    pub fn new(features: Vec<Box<dyn RenderFeature>>) -> Self {
        let mut set = Self::default();
        // Each (band, rank) and label taken, and by whom
        let mut ranks: Vec<(Band, String)> = crate::feature::RESERVED_RANKS
            .iter()
            .map(|(band, who)| (*band, format!("the core's {who}")))
            .collect();
        let mut labels: Vec<(&'static str, String)> = CORE_LABELS
            .iter()
            .map(|l| (*l, "the core".to_string()))
            .chain(
                Layer::ALL
                    .iter()
                    .map(|l| (l.label(), "the core".to_string())),
            )
            .collect();
        for feature in features {
            let name = feature.name();
            let mut taken: Vec<(Band, String)> = Vec::new();
            let mut problem = None;
            let claims = feature
                .kinds()
                .iter()
                .map(|k| (k.band, format!("{name}'s kind {}", k.name)))
                .chain(feature.places().iter().filter_map(|p| match p.place {
                    Place::Scene(band) => Some((band, format!("{name}'s place {}", p.label))),
                    _ => None,
                }));
            for (band, who) in claims {
                if let Some((_, other)) = ranks.iter().chain(taken.iter()).find(|(b, _)| *b == band)
                {
                    problem = Some(format!(
                        "{who} takes {} rank {}, which {other} has",
                        band.name(),
                        band.rank()
                    ));
                    break;
                }
                taken.push((band, who));
            }
            let mut new_labels = Vec::new();
            for label in feature
                .places()
                .iter()
                .map(|p| p.label)
                .chain(feature.kinds().iter().map(|k| k.name))
            {
                if problem.is_some() {
                    break;
                }
                // A feature's own places may share one label, the part's
                // name (grass's scatter, blades in the shadows and in the
                // scene are all `Grass`, #1742)
                if new_labels.iter().any(|(l, _)| *l == label) {
                    continue;
                }
                if let Some((_, other)) = labels.iter().find(|(l, _)| l.eq_ignore_ascii_case(label))
                {
                    problem = Some(format!("{name}'s label \"{label}\" is {other}'s already"));
                }
                new_labels.push((label, name.to_string()));
            }
            if feature.kinds().len() > u16::MAX as usize || set.list.len() >= u16::MAX as usize {
                problem = Some(format!("{name} has too many kinds"));
            }
            if let Some(problem) = problem {
                tracing::error!("render feature {name} left out: {problem}");
                continue;
            }
            ranks.extend(taken);
            labels.extend(new_labels);
            let id = set.list.len() as u16;
            let first = set.kinds.len();
            for answers in feature.kinds() {
                set.kinds.push(KindSlot { answers });
            }
            set.kind_ranges.push(first..set.kinds.len());
            for p in feature.places() {
                set.places.push(FeaturePlace {
                    feature: id,
                    place: p.place,
                    label: p.label,
                });
            }
            let components = feature.entity_components();
            if !components.is_empty() {
                set.entity_components.push((id, components));
            }
            if feature.models().is_some() {
                set.model_holders.push(set.list.len());
            }
            set.list.push(feature);
        }
        set.order = set.scene_order();
        set
    }

    /// The scene pass's order with every kind and band place in it: each
    /// band's head, then its ranked parts (the core's reserved ones, the
    /// features' kinds and places) by rank, then its tail.
    fn scene_order(&self) -> Vec<(Stage, Slot)> {
        if self.kinds.is_empty()
            && !self
                .places
                .iter()
                .any(|p| matches!(p.place, Place::Scene(_)))
        {
            return CORE_ORDER.to_vec();
        }
        // Every ranked part, by band
        let mut ranked: Vec<(Band, Slot)> = crate::feature::RESERVED_RANKS
            .iter()
            .filter_map(|(band, _)| Some((*band, reserved(*band)?)))
            .collect();
        ranked.extend(
            self.kinds
                .iter()
                .enumerate()
                .map(|(k, slot)| (slot.answers.band, Slot::Kind(k as u16))),
        );
        ranked.extend(self.places.iter().filter_map(|p| match p.place {
            Place::Scene(band) => Some((
                band,
                Slot::Placed {
                    feature: p.feature,
                    band,
                },
            )),
            _ => None,
        }));
        ranked.sort_by_key(|(band, _)| (band.index(), band.rank()));
        let mut order = Vec::with_capacity(ranked.len() + 3);
        for (stage, head, tail) in [
            (Stage::Ground, None, None),
            (Stage::Water, None, None),
            (
                Stage::Opaque,
                Some(Slot::Layer(Layer::OpaqueStatic)),
                Some(Slot::Layer(Layer::Billboard)),
            ),
            (Stage::Sprites, None, None),
            (
                Stage::Blended,
                Some(Slot::Layer(Layer::BlendedStatic)),
                None,
            ),
        ] {
            order.extend(head.map(|s| (stage, s)));
            order.extend(
                ranked
                    .iter()
                    .filter(|(band, _)| stage_of(*band) == stage)
                    .map(|(_, slot)| (stage, *slot)),
            );
            order.extend(tail.map(|s| (stage, s)));
        }
        order
    }

    /// How each kind sorts, by slot.
    pub fn sorts(&self) -> Vec<Sort> {
        self.kinds.iter().map(|k| k.answers.sort).collect()
    }

    /// The places of the encoder kind `place` is, in the features' order.
    pub fn at(&self, place: Place) -> impl Iterator<Item = FeaturePlace> + '_ {
        self.places
            .iter()
            .copied()
            .filter(move |p| p.place == place)
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Every draw a feature's band place `slot` lists this frame (#1665),
    /// in its order; none for any other slot, or a place that lists none.
    pub fn listed_at(&self, slot: Slot, mut each: impl FnMut(crate::feature::Listed)) {
        let Slot::Placed { feature, band } = slot else {
            return;
        };
        self.list[feature as usize].listed(Place::Scene(band), &mut |l| each(l));
    }

    /// How many draws `slot` lists ([`listed_at`](Self::listed_at)).
    pub fn listed_count(&self, slot: Slot) -> usize {
        let mut n = 0;
        self.listed_at(slot, |_| n += 1);
        n
    }

    /// Whether the band place `slot` lists its draws (rather than being
    /// the pass's `also`).
    pub fn lists(&self, slot: Slot) -> bool {
        let Slot::Placed { feature, band } = slot else {
            return false;
        };
        self.list[feature as usize].listed(Place::Scene(band), &mut |_| {})
    }

    /// Hand `items` (feature draws, in the list's order) to their features
    /// in `pass`, a run of one kind per call: a pass's `Own` arm (ADR 0141
    /// section 3). Each run is one `draw_items`, so the fog veil calls a
    /// feature once with its thirty draws, not thirty times. Nothing is
    /// allocated (#1786): `items` is walked, and the run gathered in the
    /// set's buffer.
    pub fn draw_runs<'a>(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        kind: crate::feature::PassKind,
        items: impl IntoIterator<Item = &'a DrawItem>,
        lights: &wgpu::BindGroup,
    ) {
        let mut runs = self.runs(kind, lights);
        for item in items {
            runs.push(pass, item);
        }
        runs.flush(pass);
    }

    /// Runs for a pass that draws between them ([`Runs`]), in the set's
    /// buffer.
    pub fn runs<'s, 'a>(
        &'s self,
        kind: crate::feature::PassKind,
        lights: &'s wgpu::BindGroup,
    ) -> Runs<'s, 'a> {
        Runs {
            set: self,
            kind,
            lights,
            run: recycle(self.run.0.take()),
            twins: None,
        }
    }
}

/// What a feature's [`EntityCx`](crate::feature::EntityCx) reaches of the
/// core in the walk (#1665): the draw list for a billboard, and the
/// `ui_text` fonts.
pub(crate) struct EntitySink<'a> {
    pub(super) draws: &'a mut super::DrawList,
    pub(super) billboard: Option<&'a crate::billboard_pipeline::BillboardPipeline>,
    pub(super) fonts: &'a std::collections::HashMap<String, Option<crate::BitmapFont>>,
}

impl EntitySink<'_> {
    pub fn billboard(
        &mut self,
        device: &wgpu::Device,
        textures: &crate::TextureCache,
        b: &crate::feature::Billboard<'_>,
    ) {
        if let Some(bp) = self.billboard {
            super::extract::push_billboard(self.draws, bp, device, textures, b);
        }
    }

    pub fn font(&self, textures: &crate::TextureCache, spec: &str) -> Option<&crate::BitmapFont> {
        self.fonts
            .get(spec)?
            .as_ref()
            .filter(|f| textures.contains(&f.texture))
    }
}

/// Where one feature's [`PrepareCx::push`](crate::feature::PrepareCx::push)
/// puts its items: its kinds' slots of the draw list.
pub(crate) struct ItemSink<'a> {
    pub(super) kinds: &'a mut [Vec<DrawItem>],
    pub(super) answers: &'a [KindSlot],
    pub(super) feature: u16,
    pub(super) first_slot: u16,
    pub(super) name: &'static str,
    /// The frame's shallow wooze (#215), for a kind that drifts.
    pub(super) shallow_wooze: &'a std::collections::HashMap<
        flint_core::EntityId,
        flint_core::field_frame::ShallowWoozeDraw,
    >,
    /// Some pushed item drifts this frame.
    pub(super) any_woozy: &'a mut bool,
}

impl ItemSink<'_> {
    pub fn push(&mut self, kind: KindId, item: FeatureItem) -> bool {
        let k = kind.0 as usize;
        let (Some(items), Some(slot)) = (self.kinds.get_mut(k), self.answers.get(k)) else {
            debug_assert!(
                false,
                "{} pushed kind {k}, which it doesn't have",
                self.name
            );
            return false;
        };
        let answers = slot.answers;
        let opaque = item.blend == Blend::Opaque;
        if opaque != (answers.blend == Blends::Opaque) {
            debug_assert!(
                false,
                "{}'s {} item has blend {:?}, which its kind's {:?} doesn't take",
                self.name, answers.name, item.blend, answers.blend
            );
            return false;
        }
        let FeatureItem {
            entity,
            blend,
            casts_shadow,
            index,
            mesh,
            bounds,
            triangles,
            pipeline,
            instances,
            soft_edge,
            lod,
        } = item;
        // Its drift, through the core's woozy vertex stage (ADR 0141
        // section 4, #1744)
        let drift = answers
            .wooze
            .then(|| {
                use crate::wooze_pipeline::DriftUniforms;
                Some(self.shallow_wooze.get(&entity?)?.uniforms())
            })
            .flatten();
        let mut item = DrawItem::new(
            entity,
            blend,
            casts_shadow,
            Draw::Feature(FeatureDraw {
                kind,
                index,
                mesh,
                bounds,
                triangles,
                pipeline,
                instances,
                woozy: drift.is_some(),
                soft_edge,
                feature: self.feature,
                slot: self.first_slot + kind.0,
                answers,
                sort_depth: 0.0,
                lod,
            }),
        );
        if let Some(drift) = drift {
            item.vertex = super::draw_list::VertexStage::Wooze(drift);
            *self.any_woozy = true;
        }
        items.push(item);
        drift.is_some()
    }
}

/// What a feature's [`PrepareCx`](crate::feature::PrepareCx) lends of the
/// core (#1744): the bind cache its mesh draws share, the textures their
/// materials read, the motion hold.
pub(crate) struct CoreCx<'a> {
    pub(super) cache: &'a mut super::DrawBindCache,
    pub(super) frame: u64,
    pub(super) layouts: &'a crate::pipeline::SceneLayouts,
    pub textures: &'a crate::TextureCache,
    pub motion_hold: &'a mut crate::motion_hold::MotionHold,
    /// The scene's water ([`PrepareCx::water`], #2319).
    pub(crate) water: super::Water,
}

impl CoreCx<'_> {
    /// The four texture views a material reads.
    fn views<'t>(
        textures: &'t crate::TextureCache,
        material: &crate::feature::mesh::ModelMaterial,
    ) -> [&'t wgpu::TextureView; 4] {
        let [bc, nm, mr, em] = &material.textures;
        let view = |name: &Option<String>, default: &'t crate::texture_cache::GpuTexture| {
            super::SceneRenderer::resolve_texture(textures, name.as_deref(), default).0
        };
        [
            view(bc, &textures.default_white),
            view(nm, &textures.default_normal),
            view(mr, &textures.default_metallic_roughness),
            view(em, &textures.default_white),
        ]
    }

    pub fn mesh_binds(
        &mut self,
        device: &wgpu::Device,
        key: (flint_core::EntityId, u32),
        transform: &crate::pipeline::TransformUniforms,
        material: &crate::feature::mesh::ModelMaterial,
    ) -> crate::feature::mesh::MeshBinds {
        let [bc, nm, mr, em] = Self::views(self.textures, material);
        let material_key = material.key();
        let binds = super::SceneRenderer::cached_binds(
            self.cache,
            self.frame,
            device,
            self.layouts,
            key,
            transform,
            &material.uniforms,
            material_key,
            bc,
            nm,
            mr,
            em,
        );
        crate::feature::mesh::MeshBinds {
            transform: binds.transform_bind_group.clone(),
            material: binds.material_bind_group.clone(),
            kept: crate::feature::KeptBinds {
                key: Some(key),
                transform: Some(binds.transform.clone()),
                model_inv_transpose: transform.model_inv_transpose,
                material: binds.material_buffer.clone(),
                material_key,
            },
        }
    }

    pub fn shared_material(
        &mut self,
        device: &wgpu::Device,
        material: &crate::feature::mesh::ModelMaterial,
        key: u64,
    ) -> (std::sync::Arc<wgpu::BindGroup>, crate::feature::KeptBinds) {
        let [bc, nm, mr, em] = Self::views(self.textures, material);
        let (buffer, bind_group) = super::SceneRenderer::shared_material(
            self.cache,
            self.frame,
            device,
            self.layouts,
            &material.uniforms,
            key,
            bc,
            nm,
            mr,
            em,
        );
        (
            bind_group,
            crate::feature::KeptBinds {
                key: None,
                transform: None,
                model_inv_transpose: [[0.0; 4]; 4],
                material: buffer,
                material_key: key,
            },
        )
    }
}

impl FeatureSet {
    /// Whether a feature holds the model `name` (#1843): the walk leaves
    /// its entities to that feature.
    pub fn holds_model(&self, name: &str) -> bool {
        self.model_holders
            .iter()
            .any(|&i| self.list[i].models().is_some_and(|m| m.holds_model(name)))
    }

    /// The features' model stores.
    pub fn models(&self) -> impl Iterator<Item = &dyn crate::feature::FeatureModels> {
        self.model_holders
            .iter()
            .filter_map(|&i| self.list[i].models())
    }

    /// Each feature's model store, to load into or let go of.
    fn models_mut(&mut self) -> impl Iterator<Item = &mut dyn crate::feature::FeatureModels> {
        let holders = &self.model_holders;
        self.list
            .iter_mut()
            .enumerate()
            .filter(|(i, _)| holders.contains(i))
            .filter_map(|(_, f)| f.models_mut())
    }

    /// The layouts a feature's contexts lend it.
    pub(super) fn layouts(
        layouts: &crate::pipeline::SceneLayouts,
    ) -> crate::feature::FeatureLayouts<'_> {
        crate::feature::FeatureLayouts {
            transform: &layouts.transform_bind_group_layout,
            material: &layouts.material_bind_group_layout,
            lights: &layouts.light_bind_group_layout,
            bones: &layouts.bone_bind_group_layout,
        }
    }
}

impl super::SceneRenderer {
    /// The render feature of type `T`, if this renderer draws one (ADR 0141
    /// section 1): what a package's own player and CLI parts reach theirs
    /// by. No host names the type.
    pub fn feature<T: RenderFeature>(&self) -> Option<&T> {
        self.features
            .list
            .iter()
            .find_map(|f| (&**f as &dyn std::any::Any).downcast_ref::<T>())
    }

    /// [`feature`](Self::feature), to change.
    pub fn feature_mut<T: RenderFeature>(&mut self) -> Option<&mut T> {
        self.features
            .list
            .iter_mut()
            .find_map(|f| (&mut **f as &mut dyn std::any::Any).downcast_mut::<T>())
    }

    /// Draw with `features` and `composer` from now on, in place of those
    /// it was built with or last handed (#1801): what a host does when the
    /// next scene's project lets in other packages than the last one's (the
    /// player's transition into another project). Only the new features'
    /// pipelines are built, at the renderer's sample count; the last
    /// features and their views go, and the quality keys are theirs. Call
    /// it before the scene's `bind_scene`, which binds the new set.
    pub fn set_features(
        &mut self,
        device: &wgpu::Device,
        features: Vec<Box<dyn RenderFeature>>,
        composer: Option<Box<dyn crate::view_composer::ViewComposer>>,
    ) {
        // A model the old features held is loaded again for the new ones
        // (#1843): its static meshes go with it, so the model loader reads
        // its file afresh rather than take it for a static model
        let held: Vec<String> = self
            .features
            .models()
            .flat_map(|m| m.model_names())
            .collect();
        for name in held {
            self.mesh_cache.remove(&name);
        }
        let mut set = FeatureSet::new(features);
        super::pipelines::build_feature_pipelines(
            device,
            self.pipelines.format(),
            self.pipelines.samples(),
            &self.layouts,
            &mut set,
        );
        self.draws.set_kinds(set.order.clone(), set.sorts());
        self.features = set;
        self.views.set_composer(composer);
        self.quality.features = self.feature_quality();
    }

    /// Offer the imported model `name` to the render features that hold
    /// models (#1843, [`FeatureModels`](crate::feature::FeatureModels)): the
    /// model loader's call for a model the core's static meshes can't draw
    /// (a skinned one), before it uploads the static meshes too. The first
    /// feature to take it holds it, and its textures are uploaded as
    /// `<asset>::<texture>`, as [`load_model`](Self::load_model)'s are.
    /// `false`: no feature here takes it, which is said once by name; the
    /// loader then loads nothing of it.
    pub fn load_feature_model(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        name: &str,
        import_result: &ImportResult,
    ) -> bool {
        flint_core::scope!("upload_model", name);
        // The textures' names as they'll be uploaded
        let both = super::assets::textures_read_both_ways(import_result);
        let materials: Vec<flint_import::ImportedMaterial> = import_result
            .materials
            .iter()
            .map(|m| {
                let mut m = m.clone();
                super::assets::namespace_textures(&mut m, name, &both);
                m
            })
            .collect();
        let cx = crate::feature::ModelCx {
            device,
            layouts: FeatureSet::layouts(&self.layouts),
            materials: &materials,
            fallback_color: super::SKINNED_MODEL_FALLBACK_COLOR,
        };
        let taken = self
            .features
            .models_mut()
            .any(|m| m.load_model(&cx, name, import_result));
        if !taken {
            if self.features.unheld.insert(name.to_string()) {
                tracing::warn!(
                    "model '{name}' is skinned, and no render feature here draws a skinned                      model (the rig package does): it isn't loaded"
                );
            }
            return false;
        }
        self.features.unheld.remove(name);
        self.mesh_cache.touch();
        self.upload_model_textures(device, queue, name, import_result);
        true
    }

    /// Whether a render feature holds the model `name` (#1843).
    pub fn feature_holds_model(&self, name: &str) -> bool {
        self.features.holds_model(name)
    }

    /// Whether no render feature here would take the model `name`
    /// ([`load_feature_model`](Self::load_feature_model) said so): the model
    /// loader doesn't read its file again.
    pub fn model_unheld(&self, name: &str) -> bool {
        self.features.unheld.contains(name)
    }

    /// Whether the model `name` is loaded: its static meshes are cached
    /// ([`MeshCache::contains`]) or a render feature holds it.
    pub fn has_model(&self, name: &str) -> bool {
        self.mesh_cache.contains(name) || self.features.holds_model(name)
    }

    /// Let every render feature go of its models (`clear_model_data`).
    pub(super) fn clear_feature_models(&mut self) {
        for m in self.features.models_mut() {
            m.clear_models();
        }
        self.features.unheld.clear();
    }

    /// Let every render feature go of the model `name` (`remove_mesh`);
    /// whether one held it.
    pub(super) fn unload_feature_model(&mut self, name: &str) -> bool {
        let mut held = false;
        for m in self.features.models_mut() {
            held |= m.unload_model(name);
        }
        held
    }

    /// Whether it draws with a view composer.
    pub fn has_view_composer(&self) -> bool {
        self.views.has_composer()
    }

    /// The names of the features it draws, in order.
    pub fn feature_names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.features.list.iter().map(|f| f.name())
    }

    /// Each feature's knobs (ADR 0141 section 10), by its name: the render
    /// panel's F4 sections.
    pub fn feature_knobs(
        &self,
    ) -> impl Iterator<Item = (&'static str, &'static [crate::feature::Knob])> + '_ {
        self.features.list.iter().map(|f| (f.name(), f.knobs()))
    }

    /// One feature's knob, by the feature's name and the knob's key.
    pub fn feature_knob_mut(
        &mut self,
        feature: &str,
        key: &str,
    ) -> Option<crate::feature::KnobMut<'_>> {
        self.features
            .list
            .iter_mut()
            .find(|f| f.name() == feature)?
            .knob_mut(key)
    }

    /// Every feature's quality keys (ADR 0141 section 10, #1783),
    /// `<feature>.<key>` for each knob with `quality`, at its value now:
    /// what `QualitySettings::features` holds for this renderer.
    pub(super) fn feature_quality(
        &mut self,
    ) -> std::collections::BTreeMap<String, flint_core::quality::QualityValue> {
        let mut keys = std::collections::BTreeMap::new();
        for f in self.features.list.iter_mut() {
            let name = f.name();
            for knob in f.knobs().iter().filter(|k| k.quality) {
                let value = f.knob_mut(knob.key).map(|k| k.get());
                match value.and_then(crate::feature::KnobValue::quality_value) {
                    Some(v) => {
                        keys.insert(format!("{name}.{}", knob.key), v);
                    }
                    None => tracing::warn!(
                        "{name}.{}: a quality knob that is a colour or has no value is no quality key",
                        knob.key
                    ),
                }
            }
        }
        keys
    }

    /// Hand each feature key of `asked` that isn't what `held` (the keys
    /// as last applied) says to its feature, clamped to its knob's range.
    /// A key only F4 changed since stays as F4 left it.
    pub(super) fn apply_feature_quality(
        &mut self,
        held: &std::collections::BTreeMap<String, flint_core::quality::QualityValue>,
        asked: &std::collections::BTreeMap<String, flint_core::quality::QualityValue>,
    ) {
        for (key, value) in asked {
            if held.get(key) == Some(value) {
                continue;
            }
            let Some((name, knob_key)) = key.split_once('.') else {
                continue;
            };
            let Some(f) = self.features.list.iter_mut().find(|f| f.name() == name) else {
                tracing::warn!("quality: no render feature `{name}` for `{key}`");
                continue;
            };
            let knob = f.knobs().iter().find(|k| k.quality && k.key == knob_key);
            let Some(v) = knob.and_then(|k| k.value_of(*value)) else {
                tracing::warn!("quality: `{key}` can't be {value}");
                continue;
            };
            if let Some(m) = f.knob_mut(knob_key) {
                m.set(v);
            }
        }
    }

    /// Each feature's frame: its last frame's items gone, then its
    /// `prepare` with this frame's inputs (`SceneRenderer::prepare`).
    pub(super) fn prepare_features(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        world: &flint_ecs::FlintWorld,
        inputs: &crate::feature::FeatureInputs<'_>,
    ) {
        if self.features.is_empty() {
            return;
        }
        flint_core::scope!("prepare_features");
        // The frame's input sections, for its description (#1737): only on
        // a frame a host keeps or the renderer describes
        let keep = std::mem::take(&mut self.features.keep_inputs)
            || self.describing_frame()
            || self.capturing_frame();
        self.features.frame_inputs = keep.then(|| {
            // A described frame keeps the sections alone: the files are a
            // capture's, taken by `frame_inputs_state`
            self.capture_feature_inputs(inputs, world, &mut Default::default())
        });
        let time = self.look_clock;
        let water = self.lights.water();
        let super::SceneRenderer {
            features,
            draws,
            layouts,
            draw_bind_cache,
            texture_cache,
            mesh_cache,
            motion_hold,
            shallow_wooze,
            debug_state,
            sway_time,
            extract_frame,
            ..
        } = self;
        let Some(textures) = texture_cache.as_ref() else {
            return;
        };
        let FeatureSet {
            list,
            kinds,
            kind_ranges,
            grab_asked,
            ..
        } = features;
        *grab_asked = false;
        let mut any_woozy = false;
        for (id, feature) in list.iter_mut().enumerate() {
            let range = kind_ranges[id].clone();
            let items = draws.kinds_mut(range.clone());
            for kind in items.iter_mut() {
                kind.clear();
            }
            let mut cx = crate::feature::PrepareCx {
                device,
                queue,
                layouts: FeatureSet::layouts(layouts),
                time,
                grab: &mut *grab_asked,
                meshes: mesh_cache,
                textures: texture_cache.as_ref(),
                walk: *extract_frame,
                debug: debug_state.mode,
                sway_time: *sway_time,
                sink: ItemSink {
                    kinds: items,
                    answers: &kinds[range.clone()],
                    feature: id as u16,
                    first_slot: range.start as u16,
                    name: feature.name(),
                    shallow_wooze,
                    any_woozy: &mut any_woozy,
                },
                core: CoreCx {
                    cache: draw_bind_cache,
                    frame: *extract_frame,
                    layouts,
                    textures,
                    motion_hold,
                    water,
                },
            };
            feature.prepare(&mut cx, world, inputs);
        }
        // A feature's woozy mesh casts through the shadow pass's woozy
        // stage, made the first frame one drifts (#1744)
        if any_woozy {
            if let Some(shadow_pass) = &mut self.shadow_pass {
                shadow_pass.ensure_wooze(device);
            }
        }
    }

    /// Keep the bind cache's entries the features' items carry (#1744):
    /// a feature's mesh draws are made at its `prepare`, after the core's
    /// own extraction touched theirs, so they are touched here, before the
    /// cache lets go of what no draw used this frame.
    pub(super) fn touch_feature_binds(&mut self) {
        let frame = self.extract_frame;
        let cache = &mut self.draw_bind_cache;
        for item in self.draws.feature_items() {
            let crate::scene_renderer::draw_list::Draw::Feature(d) = &item.draw else {
                continue;
            };
            let Some(kept) = d.mesh.as_ref().and_then(|m| m.kept.as_ref()) else {
                continue;
            };
            if let Some(entry) = kept.key.and_then(|k| cache.draws.get_mut(&k)) {
                entry.touched = frame;
            }
            if let Some(m) = cache.materials.get_mut(&kept.material_key) {
                m.touched = frame;
            }
        }
    }

    /// Hand `id` to the first feature that draws entities with one of its
    /// components and takes it (`RenderFeature::entity`, #1665), in
    /// `update_from_world`'s walk: `true` when one did.
    pub(super) fn feature_entity(
        &mut self,
        device: &wgpu::Device,
        textures: &crate::TextureCache,
        world: &flint_ecs::FlintWorld,
        id: flint_core::EntityId,
        matrix: [[f32; 4]; 4],
    ) -> bool {
        let super::SceneRenderer {
            features,
            draws,
            pipelines,
            bitmap_font_cache,
            extract_frame,
            camera_offset,
            ortho_height,
            aspect_ratio,
            ..
        } = self;
        for &(feature, components) in &features.entity_components {
            if !components
                .iter()
                .any(|c| world.get_component(id, c).is_some())
            {
                continue;
            }
            let mut cx = crate::feature::EntityCx {
                device,
                textures,
                view_2d: crate::View2d {
                    camera_offset: *camera_offset,
                    ortho_height: *ortho_height,
                    aspect_ratio: *aspect_ratio,
                },
                walk: *extract_frame,
                sink: EntitySink {
                    draws: &mut *draws,
                    billboard: pipelines.billboard.as_deref(),
                    fonts: bitmap_font_cache,
                },
            };
            if features.list[feature as usize].entity(&mut cx, world, id, matrix) {
                return true;
            }
        }
        false
    }

    /// Each feature's scene load (`bind_scene`).
    pub(super) fn bind_features(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        world: &flint_ecs::FlintWorld,
    ) {
        if self.features.is_empty() {
            return;
        }
        let assets = self.asset_scope();
        let mut cx = crate::feature::BindCx {
            device,
            queue,
            layouts: FeatureSet::layouts(&self.layouts),
            assets: &assets,
        };
        for feature in &mut self.features.list {
            feature.bind_scene(&mut cx, world);
        }
    }

    /// Each feature's uniforms for this camera (`update_per_frame_uniforms`).
    pub(super) fn features_camera(&mut self, cx: &crate::feature::CameraCx<'_>) {
        for feature in &mut self.features.list {
            feature.camera(cx);
        }
    }

    /// Each feature placed at the encoder place `place`, in order, each in
    /// its own timer scope and debug group (`scopes.begin`, ADR 0141
    /// section 10), logged and read as the core's parts are.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_features(
        &mut self,
        place: Place,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scopes: &mut crate::frame_capture::FrameScopes,
        target: Option<&wgpu::TextureView>,
        depth: Option<&wgpu::TextureView>,
        camera: &crate::Camera,
    ) {
        if self.features.places.is_empty() {
            return;
        }
        let target_format = self.surface_format;
        let size = self.scene_size();
        let sun_shadows = self
            .shadows_drawn()
            .then(|| self.lights.uniforms.directional_lights[0].direction);
        for i in 0..self.features.places.len() {
            let FeaturePlace {
                feature,
                place: at,
                label,
            } = self.features.places[i];
            if at != place {
                continue;
            }
            // Whether it records this frame, and whether twice is the same
            // work (#1742): an idle place is the description's skip
            let refusal = match self.features.list[feature as usize].records(place) {
                crate::feature::Records::Idle(why) => {
                    scopes.skip(label, || why.to_string());
                    continue;
                }
                crate::feature::Records::Once(why) => Some(why),
                crate::feature::Records::Yes => None,
            };
            let n = scopes.times_refusing(label, refusal);
            let Some(scope) = scopes.begin_times(encoder, label, n) else {
                continue;
            };
            for _ in 0..n {
                let mut cx = crate::feature::EncodeCx {
                    device,
                    queue,
                    encoder: &mut *encoder,
                    target,
                    target_format,
                    depth,
                    camera,
                    size,
                    sun_shadows,
                };
                self.features.list[feature as usize].encode(place, &mut cx);
            }
            scopes.end(encoder, scope);
            self.tap_pass(device, scopes, encoder, label);
        }
    }

    /// The refraction grab's place (`Place::Grab`, #1741): each feature
    /// placed there, in order, between the scene pass's halves. Inside the
    /// `Scene` part, so untimed; the description names each label as one
    /// of that part's render passes and its targets as its writes.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_grab(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scopes: &mut crate::frame_capture::FrameScopes,
        hdr: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        camera: &crate::Camera,
    ) {
        let size = self.scene_size();
        let sun_shadows = self
            .shadows_drawn()
            .then(|| self.lights.uniforms.directional_lights[0].direction);
        for i in 0..self.features.places.len() {
            let FeaturePlace {
                feature,
                place,
                label,
            } = self.features.places[i];
            if place != Place::Grab {
                continue;
            }
            let f = &self.features.list[feature as usize];
            scopes.note("Scene", |p| {
                let ids: Vec<&'static str> = f.targets().into_iter().map(|(id, _)| id).collect();
                p.writes(&ids);
                p.render_pass(label);
            });
            let mut cx = crate::feature::EncodeCx {
                device,
                queue,
                encoder: &mut *encoder,
                target: Some(hdr),
                target_format: crate::postprocess::HDR_FORMAT,
                depth: Some(depth),
                camera,
                size,
                sun_shadows,
            };
            f.grab(&mut cx);
        }
    }

    /// A texture a feature wrote, by its target id (`tap_texture`'s last
    /// stop, #1741).
    pub(super) fn feature_target(&self, id: &str) -> Option<wgpu::Texture> {
        self.features
            .list
            .iter()
            .flat_map(|f| f.targets())
            .find(|(t, _)| *t == id)
            .map(|(_, texture)| texture)
    }

    /// What each feature says a replay of `world`'s frame draws fresh,
    /// in the features' order (#1882): `frame_replay::fresh_only`'s
    /// share from the packages.
    pub(crate) fn features_fresh_only(&self, world: &flint_ecs::FlintWorld) -> Vec<String> {
        self.features
            .list
            .iter()
            .flat_map(|f| f.fresh_only(world))
            .collect()
    }

    /// What each feature starts once the frame is submitted.
    pub(super) fn features_submitted(&mut self) {
        for feature in &mut self.features.list {
            feature.submitted();
        }
    }

    /// Each feature's capture section, by its name (ADR 0141 section 9),
    /// and the copies of its GPU state it made in `encoder` (#1744).
    #[allow(clippy::type_complexity)]
    pub(super) fn capture_features(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        world: &flint_ecs::FlintWorld,
    ) -> (
        std::collections::BTreeMap<String, serde_json::Value>,
        Vec<(String, Vec<crate::frame_replay::StagedFile>)>,
    ) {
        let mut sections = std::collections::BTreeMap::new();
        let mut copies = Vec::new();
        for f in &self.features.list {
            let mut staged = Vec::new();
            let mut cx = crate::feature::CaptureCx::new(
                Some(world),
                Some(crate::feature::GpuCopies {
                    device,
                    encoder: &mut *encoder,
                    staged: &mut staged,
                }),
            );
            if let Some(section) = f.capture(&mut cx) {
                sections.insert(f.name().to_string(), section);
            }
            if !staged.is_empty() {
                copies.push((f.name().to_string(), staged));
            }
        }
        (sections, copies)
    }

    /// Each feature's input this frame as data (ADR 0141 section 9, #1737),
    /// by its name: what its `capture_input` wrote of `inputs`, and the
    /// files it put, into `files` by its name (#1738).
    fn capture_feature_inputs(
        &self,
        inputs: &crate::feature::FeatureInputs<'_>,
        world: &flint_ecs::FlintWorld,
        files: &mut std::collections::BTreeMap<String, crate::feature::InputFiles>,
    ) -> std::collections::BTreeMap<String, serde_json::Value> {
        let mut out = std::collections::BTreeMap::new();
        for f in &self.features.list {
            let mut own = crate::feature::InputFiles::default();
            if let Some(section) = f.capture_input(inputs, world, &mut own) {
                out.insert(f.name().to_string(), section);
                if !own.is_empty() {
                    files.insert(f.name().to_string(), own);
                }
            }
        }
        out
    }

    /// The frame's inputs as data, for a capture's `replay/inputs.json`
    /// (#1086): the core's fields ([`FrameInputsState::of`]) and each
    /// render feature's input as a section under its name (#1737), with
    /// its files (`FrameInputsState::feature_files`, written under
    /// `replay/<name>/`, #1738). Call with the inputs about to be handed to
    /// [`prepare`](Self::prepare), before it: that frame's description then
    /// carries the sections too.
    ///
    /// [`FrameInputsState::of`]: crate::frame_replay::FrameInputsState::of
    pub fn frame_inputs_state(
        &mut self,
        inputs: &crate::FrameInputs<'_>,
        world: &flint_ecs::FlintWorld,
    ) -> crate::frame_replay::FrameInputsState {
        let mut state = crate::frame_replay::FrameInputsState::of(inputs, world);
        if !self.features.is_empty() {
            state.features =
                self.capture_feature_inputs(&inputs.features, world, &mut state.feature_files);
            self.features.keep_inputs = true;
        }
        state
    }

    /// A captured frame's inputs made again for `world` (#1089, #1737):
    /// the core's fields ([`FrameInputsState::owned`]) and each render
    /// feature's input, which the feature makes from its section and its
    /// files (#1738, read in by
    /// [`read_feature_files`](crate::frame_replay::read_feature_files)), or
    /// from the core's old fields and the capture's other files when it has
    /// no sections ([`InputSection::Legacy`](crate::feature::InputSection::Legacy)).
    /// A section for a feature this build lacks is said in `notes`
    /// (`feature-missing: <name>`) and drawn without.
    ///
    /// [`FrameInputsState::owned`]: crate::frame_replay::FrameInputsState::owned
    pub fn replay_inputs(
        &self,
        inputs: &crate::frame_replay::ReplayInputs,
        world: &flint_ecs::FlintWorld,
    ) -> crate::frame_replay::OwnedFrameInputs {
        use crate::feature::InputSection;
        let state = &inputs.frame;
        let mut owned = state.owned(world);
        let none = crate::feature::InputFiles::default();
        for feature in &self.features.list {
            let (section, files) = if state.features.is_empty() {
                (Some(InputSection::Legacy(inputs)), &state.legacy_files)
            } else {
                (
                    state
                        .features
                        .get(feature.name())
                        .map(InputSection::Written),
                    state.feature_files.get(feature.name()).unwrap_or(&none),
                )
            };
            if let Some(input) = section.and_then(|s| feature.restore_input(s, world, files)) {
                owned.features.push(input);
            }
        }
        owned.notes.extend(
            state
                .features
                .keys()
                .filter(|name| !self.features.list.iter().any(|f| f.name() == *name))
                .map(|name| format!("feature-missing: {name}")),
        );
        owned
    }

    /// Each feature's section of the frame's description (#1737): its
    /// input as the frame last prepared took it (when kept), and its
    /// renderer state ([`capture_features`](Self::capture_features)).
    pub(super) fn describe_features(
        &mut self,
        world: Option<&flint_ecs::FlintWorld>,
    ) -> std::collections::BTreeMap<String, crate::frame_capture::FeatureDescription> {
        let mut inputs = self.features.frame_inputs.take().unwrap_or_default();
        let mut out = std::collections::BTreeMap::new();
        for feature in &self.features.list {
            let input = inputs.remove(feature.name());
            let state = feature.capture(&mut crate::feature::CaptureCx::new(world, None));
            if input.is_some() || state.is_some() {
                out.insert(
                    feature.name().to_string(),
                    crate::frame_capture::FeatureDescription { input, state },
                );
            }
        }
        out
    }

    /// Hand each feature its section of a replay and its files; a section
    /// for a feature this build lacks is said, and drawn without. A capture
    /// with no sections hands each feature the core's old fields and the
    /// old `replay/skinning.bin` as `skinning.bin` (#1744).
    pub(super) fn restore_features(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        world: &flint_ecs::FlintWorld,
        state: &crate::frame_replay::ReplayRenderer,
        skinning: &[u8],
    ) -> Vec<String> {
        use crate::feature::{InputFiles, RestoreSection};
        let mut said = Vec::new();
        let super::SceneRenderer {
            features,
            mesh_cache,
            ..
        } = self;
        let mut cx = crate::feature::RestoreCx {
            device,
            queue,
            world,
            meshes: mesh_cache,
        };
        let none = InputFiles::default();
        if state.features.is_empty() {
            let mut legacy = InputFiles::default();
            if !skinning.is_empty() {
                legacy.put("skinning.bin", skinning.to_vec());
            }
            for feature in &mut features.list {
                said.extend(feature.restore(&mut cx, RestoreSection::Legacy(state), &legacy));
            }
            return said;
        }
        for (name, section) in &state.features {
            match features.list.iter_mut().find(|f| f.name() == name) {
                Some(feature) => {
                    let files = state.feature_files.get(name).unwrap_or(&none);
                    said.extend(feature.restore(&mut cx, RestoreSection::Written(section), files));
                }
                None => said.push(format!("feature-missing: {name}")),
            }
        }
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::*;

    /// A feature of kinds and places only, for the order's tests.
    struct Ranked {
        name: &'static str,
        kinds: &'static [KindAnswers],
        places: &'static [PlaceAt],
    }

    impl RenderFeature for Ranked {
        fn name(&self) -> &'static str {
            self.name
        }
        fn kinds(&self) -> &'static [KindAnswers] {
            self.kinds
        }
        fn places(&self) -> &'static [PlaceAt] {
            self.places
        }
        fn build_pipelines(&mut self, _: &PipelineCx<'_>) {}
        fn new_view(&self) -> Option<Box<dyn std::any::Any + Send>> {
            None
        }
        fn swap_view(&mut self, _: &mut Box<dyn std::any::Any + Send>) {}
        fn bind_scene(&mut self, _: &mut BindCx<'_>, _: &flint_ecs::FlintWorld) {}
        fn prepare(
            &mut self,
            _: &mut PrepareCx<'_>,
            _: &flint_ecs::FlintWorld,
            _: &FeatureInputs<'_>,
        ) {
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
        fn camera(&mut self, _: &CameraCx<'_>) {}
        fn encode(&mut self, _: Place, _: &mut EncodeCx<'_>) {}
        fn draw(&self, _: Place, _: &mut PassCx<'_, '_>) {}
        fn records(&self, _: Place) -> Records {
            Records::Yes
        }
        fn casts_into(&self, _: usize, _: Option<f32>) -> bool {
            true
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
        fn fresh_only(&self, _: &flint_ecs::FlintWorld) -> Vec<String> {
            Vec::new()
        }

        fn capture_input(
            &self,
            _: &FeatureInputs<'_>,
            _: &flint_ecs::FlintWorld,
            _: &mut InputFiles,
        ) -> Option<serde_json::Value> {
            None
        }
        fn restore_input(
            &self,
            _: InputSection<'_>,
            _: &flint_ecs::FlintWorld,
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

        fn models(&self) -> Option<&dyn crate::feature::FeatureModels> {
            None
        }

        fn models_mut(&mut self) -> Option<&mut dyn crate::feature::FeatureModels> {
            None
        }
    }

    const fn kind(name: &'static str, band: Band) -> KindAnswers {
        KindAnswers {
            name,
            band,
            sort: Sort::Kept,
            cull: Cull::Never,
            blend: Blends::Opaque,
            shadow: Redraw::None,
            geometry: Redraw::None,
            albedo: false,
            coverage: Coverage::None,
            styled: false,
            selectable: false,
            wooze: false,
            wireframe: Lines::None,
        }
    }

    #[test]
    fn with_no_feature_the_order_is_the_cores() {
        assert_eq!(FeatureSet::new(Vec::new()).order, CORE_ORDER.to_vec());
    }

    #[test]
    fn kinds_and_places_take_their_ranks_among_the_cores() {
        static A: [KindAnswers; 2] = [
            kind("a ground", Band::Ground(15)),
            kind("a late", Band::Blended(40)),
        ];
        static B: [KindAnswers; 1] = [kind("b first", Band::Blended(5))];
        static B_PLACES: [PlaceAt; 1] = [PlaceAt {
            place: Place::Scene(Band::Opaque(20)),
            label: "b opaque",
        }];
        let set = FeatureSet::new(vec![
            Box::new(Ranked {
                name: "a",
                kinds: &A,
                places: &[],
            }),
            Box::new(Ranked {
                name: "b",
                kinds: &B,
                places: &B_PLACES,
            }),
        ]);
        let slots: Vec<Slot> = set.order.iter().map(|(_, s)| *s).collect();
        use Layer as L;
        assert_eq!(
            slots,
            [
                Slot::Kind(0),
                Slot::Layer(L::OpaqueStatic),
                Slot::Placed {
                    feature: 1,
                    band: Band::Opaque(20)
                },
                Slot::Layer(L::Billboard),
                Slot::Layer(L::BlendedStatic),
                Slot::Kind(2),
                Slot::Kind(1),
            ]
        );
        assert_eq!(set.kind_ranges, [0..2, 2..3]);
    }

    #[test]
    fn a_taken_rank_or_label_leaves_the_feature_out() {
        static FIRST: [KindAnswers; 1] = [kind("first", Band::Opaque(50))];
        static SECOND: [KindAnswers; 1] = [kind("second", Band::Opaque(50))];
        static SAME_LABEL: [KindAnswers; 1] = [kind("First", Band::Opaque(60))];
        let set = FeatureSet::new(vec![
            Box::new(Ranked {
                name: "first",
                kinds: &FIRST,
                places: &[],
            }),
            Box::new(Ranked {
                name: "second",
                kinds: &SECOND,
                places: &[],
            }),
            Box::new(Ranked {
                name: "same label",
                kinds: &SAME_LABEL,
                places: &[],
            }),
        ]);
        let names: Vec<_> = set.list.iter().map(|f| f.name()).collect();
        assert_eq!(names, ["first"]);
    }
}
