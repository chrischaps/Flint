//! The render-feature seam (ADR 0141, #1736): what a package's render half
//! implements to draw in the renderer's frame without the renderer naming it.
//!
//! A feature is a [`RenderFeature`]. A package registers a **maker** for one
//! (`flint_package::render::RenderFeatures`, on the player's `Registry` and
//! the CLI's `Points`), and each host hands the renderer the made features
//! in the launcher's package order through
//! [`RendererConfig::features`](crate::RendererConfig::features), before its
//! first pipeline is built. A host reaches one by type with
//! [`SceneRenderer::feature`](crate::SceneRenderer::feature) /
//! [`feature_mut`](crate::SceneRenderer::feature_mut); no host and no kernel
//! crate names the type.
//!
//! What a feature brings, and where the core asks for it:
//!
//! | Point | What | Asked |
//! |---|---|---|
//! | [`KindAnswers`] | its draw kinds, each a table of answers every pass reads | once, at the renderer's build |
//! | [`PlaceAt`] | where in the frame it records, a closed list ([`Place`]) | once |
//! | [`build_pipelines`](RenderFeature::build_pipelines) | every pipeline it bakes the sample count into | `ScenePipelines::build`: at the build and every `set_msaa` |
//! | [`bind_scene`](RenderFeature::bind_scene) | a scene's load | `SceneRenderer::bind_scene` |
//! | [`prepare`](RenderFeature::prepare) | the frame's input ([`FeatureInputs`]) and the world, into its draw items; it may ask for the refraction grab ([`PrepareCx::ask_grab`]) | `SceneRenderer::prepare` |
//! | [`camera`](RenderFeature::camera) | a camera's uniforms | each `encode_to` (each comic panel) |
//! | [`encode`](RenderFeature::encode) / [`draw`](RenderFeature::draw) | its places, on the frame's encoder or inside a pass ([`draws_at`](RenderFeature::draws_at) says whether an in-pass one draws this frame) | at the place |
//! | [`records`](RenderFeature::records) / [`casts_into`](RenderFeature::casts_into) / [`listed`](RenderFeature::listed) | whether a place records this frame (and why not), the shadow layers its `InShadows` draw reaches, the draws a scene place lists (#1742) | before the place; the description, a replay's draw limit, the draw timer, the stats |
//! | [`targets`](RenderFeature::targets) | the textures it writes, by id, for a frame's description and its capture (#1741) | a described or captured frame |
//! | [`draw_items`](RenderFeature::draw_items) | its items in a pass its kind answered `Own` for (the scene pass always) | once a run of its items |
//! | [`capture`](RenderFeature::capture) / [`restore`](RenderFeature::restore) | its share of a replay's renderer state | a captured frame, a replay |
//! | [`fresh_only`](RenderFeature::fresh_only) | what of its share a replay draws fresh, a note each (#1882) | a captured frame |
//! | [`capture_input`](RenderFeature::capture_input) / [`restore_input`](RenderFeature::restore_input) | its input as a section of a capture (#1737), and its files under `replay/<name>/` ([`InputFiles`], #1738) | a frame a host keeps, a replay |
//! | [`knobs`](RenderFeature::knobs) / [`knob_mut`](RenderFeature::knob_mut) | its F4 rows, as descriptors | the render panel |
//! | [`models`](RenderFeature::models) / [`models_mut`](RenderFeature::models_mut) | the models it holds and draws itself ([`FeatureModels`], #1843) | the model loader; the walk, the description, the memory count |
//!
//! **Every method is required.** None has a default body, so a feature that
//! doesn't draw at a place still says so, as ADR 0118's selectors still say
//! `None` for a kind that doesn't cast. **A new pass question is a new field
//! of [`KindAnswers`]**, which has no `Default`: written as a struct literal,
//! it won't compile in any feature until the feature answers it, the same
//! guarantee as a match with no wildcard arm.
//!
//! The answers are read, not called: every pass's `Draw::Feature` arm reads
//! a field of its kind's table (a pointer and a field read, no virtual call
//! per item). Only `Own` calls the feature, once a run of items.
//!
//! **Bind groups** (section 5): a feature's pipelines that draw in a core
//! pass, and its `AsMesh` items, use the core's layouts for group 0 (the
//! transform, [`TransformUniforms`]) and group 2 (lights, shadow maps, the
//! material sampler), both in [`FeatureLayouts`]; it owns groups 1 and 3. A
//! feature that rebinds group 2 needn't put the lights back: the core
//! rebinds them after every feature call in the scene pass.
//!
//! **Shaders** (section 7) come from [`crate::wgsl`], composed once at
//! `build_pipelines`.

use flint_core::EntityId;
use flint_ecs::FlintWorld;
pub use flint_import::{ImportResult, ImportedMaterial};
use std::any::{Any, TypeId};
use std::sync::Arc;

pub use crate::pipeline::TransformUniforms;
pub use crate::primitives::{SkinnedVertex, Vertex};
pub use crate::scene_renderer::Blend;

/// The inverse transpose of a model matrix's upper 3x3, embedded in a 4x4,
/// as the core's own draws compute [`TransformUniforms::model_inv_transpose`]
/// (#1740): a feature's mesh that writes its own transform takes the same
/// bits.
pub fn inverse_transpose(model: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    crate::scene_renderer::mat4_inv_transpose(model)
}

/// One package's render half (ADR 0141 section 1).
pub trait RenderFeature: Any + Send {
    /// The package's name: its capture section's key, its F4 section's
    /// title, the prefix of its knobs.
    fn name(&self) -> &'static str;

    /// Its draw kinds and their answers (section 3). Read once, when the
    /// renderer is built; a [`FeatureItem`] names one by its place here.
    fn kinds(&self) -> &'static [KindAnswers];

    /// Where in the frame it records (section 2), each with the label its
    /// GPU timer scope or debug group takes. Read once.
    fn places(&self) -> &'static [PlaceAt];

    /// Build every pipeline it bakes the sample count into (section 5).
    /// Called by `ScenePipelines::build`, at construction and at every
    /// `set_msaa`: the only place it is told the sample count, so it can't
    /// hold a pipeline an MSAA change skipped (#735).
    fn build_pipelines(&mut self, cx: &PipelineCx<'_>);

    /// What it keeps per view at the view's size (section 13), made for
    /// each comic panel and swapped in with the panel's view by
    /// [`swap_view`](Self::swap_view). `None`: nothing size-keyed.
    fn new_view(&self) -> Option<Box<dyn Any + Send>>;

    /// Trade its size-keyed state for `view`'s, one [`new_view`](Self::new_view)
    /// made (a comic panel's, ADR 0120).
    fn swap_view(&mut self, view: &mut Box<dyn Any + Send>);

    /// A scene's load (`SceneRenderer::bind_scene`): read its components and
    /// tables, build what it draws, forget the last scene's.
    fn bind_scene(&mut self, cx: &mut BindCx<'_>, world: &FlintWorld);

    /// The frame's input (section 6) and the world, into its draw items
    /// ([`PrepareCx::push`]). Its items of the last frame are gone: a
    /// feature that pushes none this frame draws none.
    fn prepare(&mut self, cx: &mut PrepareCx<'_>, world: &FlintWorld, inputs: &FeatureInputs<'_>);

    /// The components whose entities it draws itself (#1665): an entity
    /// with one of them that the core drew no model for is handed to
    /// [`entity`](Self::entity) in the core's walk of the world. Read once;
    /// empty, the walk never asks.
    fn entity_components(&self) -> &'static [&'static str];

    /// One entity with an [`entity_components`](Self::entity_components)
    /// component, in the core's walk (`update_from_world`, in its order,
    /// before `prepare`): `matrix` is the one it is drawn with, held on
    /// twos (#405). It pushes a core billboard through
    /// [`EntityCx::billboard`], or keeps what it collects for `prepare`.
    /// `true`: it took the entity, which the core then draws no `bounds`
    /// box for. A split view's other side walks the world again with no
    /// `prepare` after it, so a walk is numbered ([`EntityCx::walk`]).
    fn entity(
        &mut self,
        cx: &mut EntityCx<'_>,
        world: &FlintWorld,
        id: EntityId,
        matrix: [[f32; 4]; 4],
    ) -> bool;

    /// A camera's uniforms, before any pass draws through it: once each
    /// `encode_to`, so each comic panel's camera writes its own.
    fn camera(&mut self, cx: &CameraCx<'_>);

    /// Record at one of its encoder places ([`Place::BeforeShadows`],
    /// [`Place::AfterScene`], [`Place::OverFrame`]) into the frame's encoder,
    /// inside the timer scope its [`PlaceAt::label`] names.
    fn encode(&mut self, place: Place, cx: &mut EncodeCx<'_>);

    /// Draw at one of its in-pass places ([`Place::InShadows`],
    /// [`Place::Scene`]): what it draws there that is no item (grass, the
    /// ocean). Its items are drawn by [`draw_items`](Self::draw_items).
    fn draw(&self, place: Place, cx: &mut PassCx<'_, '_>);

    /// Whether it records at `place` this frame (#1742), asked before the
    /// place: an encoder place that is [`Records::Idle`] is logged as
    /// skipped with its reason and opens no timer scope; an in-pass one is
    /// not called, opens no debug group and isn't listed. A
    /// [`Records::Once`] encoder place refuses a pass knob's repeats.
    fn records(&self, place: Place) -> Records;

    /// Whether its [`Place::InShadows`] draw reaches the shadow map layer
    /// `layer` this frame (#1742): asked before each layer's draw, and by
    /// the layer's description, whose `also` names it. `from` is how far
    /// from the camera a sun cascade begins (`None` for the spot's and the
    /// point light's layers).
    fn casts_into(&self, layer: usize, from: Option<f32>) -> bool;

    /// Record the refraction grab ([`Place::Grab`], #1741) into `cx`'s
    /// encoder, between the scene pass's halves. A shared borrow, as the
    /// scene pass's draws are (the frame holds its targets while it
    /// records); what it needs at the view's size it makes at
    /// [`camera`](Self::camera), which runs first.
    fn grab(&self, cx: &mut EncodeCx<'_>);

    /// Whether it draws at the in-pass place `place` this frame (#1741):
    /// asked before [`draw`](Self::draw), whose debug group isn't opened
    /// for a place that draws nothing, and by the frame's description,
    /// which lists a place that draws among its pass's `also`.
    fn draws_at(&self, place: Place) -> bool;

    /// The textures it writes that a frame's description names and its
    /// capture reads (#1741), each by its target id (the ocean's
    /// `ocean_grab_color`): what its places' `writes` say. Asked only of a
    /// frame described or captured, and for the renderer's GPU memory.
    fn targets(&self) -> Vec<(&'static str, wgpu::Texture)>;

    /// The bytes of the textures it loaded into a cache of its own (#1924:
    /// the terrain's splat maps and layers), mips included, a texture two
    /// names share counted once: [`SceneRenderer::gpu_memory`]'s model
    /// textures, beside the renderer's own cache. Not its
    /// [`targets`](Self::targets), which are the scene targets. 0 for one
    /// that loads none.
    ///
    /// [`SceneRenderer::gpu_memory`]: crate::SceneRenderer::gpu_memory
    fn texture_bytes(&self) -> u64;

    /// What it draws at one of its [`Place::Scene`] places this frame that
    /// is no item, as the frame's description, a replay's draw limit and
    /// draw timer and the frame's stats count it (ADR 0141's `listed: n`,
    /// #1665): each draw to `list`, in the order [`draw`](Self::draw)
    /// makes them, which draws at most [`PassCx::listed_limit`] of them,
    /// each through [`PassCx::timed`]. `false`: the place lists no draws
    /// and is named in the scene pass's `also` (grass, the ocean).
    fn listed(&self, place: Place, list: &mut dyn FnMut(Listed)) -> bool;

    /// Draw its `items`, all of one kind and in the list's order, in a pass
    /// that draws them itself: the scene pass, at the kind's band, and the
    /// veils for a kind whose [`coverage`](KindAnswers::coverage) is `Own`.
    fn draw_items(&self, pass: PassKind, cx: &mut PassCx<'_, '_>, items: &[&FeatureDraw]);

    /// After the frame's submission: start a read-back (grass's blade count).
    fn submitted(&mut self);

    /// Its share of a captured frame's renderer state (section 9), as JSON
    /// under its name, naming entities by name ([`CaptureCx::name`]); `None`:
    /// nothing a replay needs. What it keeps on the GPU it copies with
    /// [`CaptureCx::copy`] into files of its own, read back with the frame
    /// and written under `replay/<name>/` (#1744: rig's bone palettes). A
    /// frame only described asks it with no copies made.
    fn capture(&self, cx: &mut CaptureCx<'_>) -> Option<serde_json::Value>;

    /// Put back what [`capture`](Self::capture) wrote, with its files: from
    /// its section, or from a capture made before sections, the core's old
    /// fields ([`RestoreSection::Legacy`], with the old `replay/skinning.bin`
    /// as `skinning.bin`). What it couldn't, a line each.
    fn restore(
        &mut self,
        cx: &mut RestoreCx<'_>,
        section: RestoreSection<'_>,
        files: &InputFiles,
    ) -> Vec<String>;

    /// What of its share a capture can't hold, so a replay of `world`'s
    /// frame draws it fresh: a line each, for the manifest's
    /// `replay.fresh_only` and the reason a replay names when its image
    /// differs (ADR 0126 decision 4, #1882: grass's mask repaints, the
    /// terrain's runtime edits). Empty: a replay draws all of it as
    /// captured.
    fn fresh_only(&self, world: &FlintWorld) -> Vec<String>;

    /// Its input this frame as data (section 9, #1737): what it read of
    /// `inputs`, as JSON under its name in a capture's `inputs.json`
    /// (`frame.features`) and description (`features.<name>.input`), and
    /// what is better kept as bytes put in `files`, which a capture writes
    /// under `replay/<name>/` (#1738: particles' `particles.bin`). Names
    /// entities by name (`world`), never by id. `None`: none was lent, or
    /// nothing a replay needs. Asked only of a frame a host keeps; a frame
    /// only described drops `files`.
    fn capture_input(
        &self,
        inputs: &FeatureInputs<'_>,
        world: &FlintWorld,
        files: &mut InputFiles,
    ) -> Option<serde_json::Value>;

    /// Its input again (section 9, #1737), owned, for a replay to lend
    /// through `FrameInputs::features` as its package did: from what
    /// [`capture_input`](Self::capture_input) wrote, with the files it put
    /// (read back from `replay/<name>/`), or, from a capture made before
    /// sections, the core's old fields ([`InputSection::Legacy`]) with the
    /// capture's other files under `replay/` (#1738). Entities found by
    /// name in `world`. `None`: it is off for the replayed frame.
    fn restore_input(
        &self,
        section: InputSection<'_>,
        world: &FlintWorld,
        files: &InputFiles,
    ) -> Option<OwnedInput>;

    /// Its knobs (section 10): F4 rows, as descriptors.
    fn knobs(&self) -> &'static [Knob];

    /// One of its knobs to read or write, by [`Knob::key`].
    fn knob_mut(&mut self, key: &str) -> Option<KnobMut<'_>>;

    /// The models it holds and draws itself, ones the core's static meshes
    /// can't draw (#1843: rig's skinned models). Read once, when the set is
    /// made; `None`, the model loader never offers it one.
    fn models(&self) -> Option<&dyn FeatureModels>;

    /// [`models`](Self::models), to load into and let go of.
    fn models_mut(&mut self) -> Option<&mut dyn FeatureModels>;
}

/// A model-load point on the seam (#1843): the models a render feature
/// holds, by asset name, beside the core's [`MeshCache`](crate::MeshCache).
/// The model loader offers a feature each imported model the core's static
/// meshes can't draw (one with skinned meshes: `ImportResult::skeletons`
/// and a mesh with joints), through
/// [`SceneRenderer::load_feature_model`](crate::SceneRenderer::load_feature_model),
/// before it uploads the model's static meshes too; the walk then leaves an
/// entity of a model a feature holds to it, and
/// [`SceneRenderer::has_model`](crate::SceneRenderer::has_model) (late
/// models, physics' colliders, procgen) counts it loaded. With no feature to
/// take it, the model isn't loaded and is said once.
pub trait FeatureModels {
    /// Upload `name`'s meshes if they are this feature's to draw. `false`:
    /// it took nothing (the next feature is asked).
    fn load_model(&mut self, cx: &ModelCx<'_>, name: &str, import: &ImportResult) -> bool;

    /// Let go of `name`'s model; whether it held one.
    fn unload_model(&mut self, name: &str) -> bool;

    /// Whether it holds a model by `name`.
    fn holds_model(&self, name: &str) -> bool;

    /// Every model it holds, by name.
    fn model_names(&self) -> Vec<String>;

    /// Let go of every model (`SceneRenderer::clear_model_data`).
    fn clear_models(&mut self);

    /// Each of its meshes for a frame's description (#1084): the vertex
    /// buffer's address (`Arc::as_ptr` of [`MeshRef::vertex`]), the asset's
    /// name, the mesh's index among the asset's and its material's name.
    fn name_meshes(&self, name: &mut dyn FnMut(usize, &str, usize, &str));

    /// The GPU buffers its models hold, bytes, each counted once
    /// (`SceneRenderer::gpu_memory`'s mesh buffers, #1091).
    fn model_bytes(&self) -> u64;
}

/// What [`FeatureModels::load_model`] uploads with.
pub struct ModelCx<'a> {
    pub device: &'a wgpu::Device,
    pub layouts: FeatureLayouts<'a>,
    /// The import's materials, their textures named as the core uploaded
    /// them (`<asset>::<texture>`, `#linear` for a data map's copy).
    pub(crate) materials: &'a [ImportedMaterial],
    /// What a mesh with no material draws with.
    pub(crate) fallback_color: [f32; 4],
}

impl ModelCx<'_> {
    /// Mesh `index`'s material (`ImportedMesh::material_index`), as the core
    /// reads a model's: the import's, its textures the core's, else the
    /// fallback (a plain, opaque material in the core's colour for a model
    /// of this kind).
    pub fn material(&self, index: Option<usize>) -> ImportedMaterial {
        index
            .and_then(|i| self.materials.get(i))
            .cloned()
            .unwrap_or_else(|| crate::gpu_mesh::fallback_material(self.fallback_color))
    }

    /// A vertex or index buffer of `contents` that nothing writes, kept on
    /// the device by its bytes while `pipeline_cache` is on (#961), as the
    /// core's imported meshes are.
    pub fn geometry_buffer(
        &self,
        label: &str,
        contents: &[u8],
        usage: wgpu::BufferUsages,
    ) -> Arc<crate::gpu_counts::CountedBuffer> {
        crate::gpu_mesh::geometry_buffer(self.device, label, contents, usage)
    }
}

/// What makes a feature: the shape a package registers (never an instance,
/// so each renderer gets its own).
pub type MakeFeature = fn(&FeatureCx) -> Box<dyn RenderFeature>;

/// What a maker is told about the host it makes a feature for.
#[derive(Debug, Clone, Copy)]
pub struct FeatureCx {
    /// Which host: `"player"`, `"render"`, `"edit"`, `"test"`...
    pub host: &'static str,
}

// ── Places ────────────────────────────────────────────────────────────

/// Where in the frame a feature records (section 2). The list is closed,
/// and each place is where the core's frame order already has one: a
/// feature names its places and declares no inputs, outputs or order (ADR
/// 0118 decision 3: no render graph).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    /// On the encoder, before the shadow pass (grass's scatter).
    BeforeShadows,
    /// Inside each shadow layer's pass, after the casters, once a view
    /// ([`PassCx::view_proj`] is the light's).
    InShadows,
    /// Inside the scene pass, at a band.
    Scene(Band),
    /// After the scene pass and its tap, before the fog veil and the style
    /// passes.
    AfterScene,
    /// The refraction grab (#1741, ADR 0141 section 14): on the encoder,
    /// between the scene pass's opaque part and its `Water` band, on a
    /// frame a feature asked for it ([`PrepareCx::ask_grab`]) and the HDR
    /// chain draws. The core splits the pass and resolves MSAA's depth
    /// first, then calls [`RenderFeature::grab`]: [`EncodeCx::target`] is
    /// the scene's single-sample HDR colour so far and [`EncodeCx::depth`]
    /// its depth, which the feature copies into what its water reads.
    /// Inside the `Scene` part: not timed, and its label names the render
    /// pass it begins.
    Grab,
    /// Over the finished frame, after the post chain and the depth upscale,
    /// where world lines draw ([`EncodeCx::target`] is the surface).
    OverFrame,
}

impl Place {
    /// Whether it records on the encoder rather than inside a pass.
    pub fn on_encoder(self) -> bool {
        match self {
            Place::BeforeShadows | Place::AfterScene | Place::Grab | Place::OverFrame => true,
            Place::InShadows | Place::Scene(_) => false,
        }
    }
}

/// The scene pass's bands, in the order it draws them. The number is the
/// rank inside the band, which the feature declares, so the order doesn't
/// depend on the launcher's package list. The core keeps ranks for what it
/// still draws itself ([`RESERVED_RANKS`]); no two kinds or places may share
/// a band and rank.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Band {
    /// First, before opaque meshes: terrain (10), grass (20).
    Ground(u8),
    /// The water phase, after the opaque scene: the ocean package's sea
    /// and water bodies (10). A feature here may read the refraction grab
    /// ([`Place::Grab`]), which splits the scene pass before this band.
    Water(u8),
    /// After the opaque static meshes, before billboards: skinned (10).
    Opaque(u8),
    /// After billboards and the grid, before the blended static meshes:
    /// 2D sprites (10).
    Sprites(u8),
    /// After the blended static meshes: blended skinned (10), echoes (20),
    /// particles (30).
    Blended(u8),
}

impl Band {
    /// Its rank inside the band.
    pub fn rank(self) -> u8 {
        match self {
            Band::Ground(r)
            | Band::Water(r)
            | Band::Opaque(r)
            | Band::Sprites(r)
            | Band::Blended(r) => r,
        }
    }

    /// The band, rank aside: 0 Ground .. 4 Blended.
    pub fn index(self) -> usize {
        match self {
            Band::Ground(_) => 0,
            Band::Water(_) => 1,
            Band::Opaque(_) => 2,
            Band::Sprites(_) => 3,
            Band::Blended(_) => 4,
        }
    }

    /// Its name, for messages.
    pub fn name(self) -> &'static str {
        ["Ground", "Water", "Opaque", "Sprites", "Blended"][self.index()]
    }
}

/// The ranks the core still draws at itself, and what draws there: the
/// features ADR 0141's moves take out of flint-render, one per PR. A move
/// takes its rank with it.
/// Particles took theirs, `Blended(30)`, with them (#1738), the heightmap
/// chunks `Ground(10)` (#1740), the 2D sprites `Sprites(10)` (#1665), the
/// rig its three, `Opaque(10)`, `Blended(10)` and `Blended(20)` (#1744), and
/// the water `Water(10)` (#1741) and the grass `Ground(20)` (#1742): none
/// is left.
pub const RESERVED_RANKS: [(Band, &str); 0] = [];

/// Whether a feature records at one of its places this frame
/// ([`RenderFeature::records`], #1742).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Records {
    Yes,
    /// It records, but a second run isn't the same work, and this is why
    /// (`crate::pass_knobs`' reasons): a `--repeat-pass` of its encoder
    /// place records it once.
    Once(&'static str),
    /// Not this frame, and why (`no grass in the scene`).
    Idle(&'static str),
}

/// One place a feature records at, and the label its GPU timer scope (an
/// encoder place) or debug group (an in-pass place) takes. A label is
/// unique in the frame: F2, RenderDoc, the pass knobs and the frame's
/// description name the part by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaceAt {
    pub place: Place,
    pub label: &'static str,
}

// ── Draw kinds ────────────────────────────────────────────────────────

/// What every pass does with a kind's items (section 3). A plain struct
/// with no `Default`: a feature writes it as a struct literal, so a new
/// question (a new field) won't compile in any feature until answered.
/// The questions describe the draw, not the pass that asks: `geometry` is
/// one answer for the style mask, the selection mask and the style bounds,
/// `coverage` one for the fog veil and the style veil.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KindAnswers {
    /// `Draw::kind`: GPU markers, the debug group, the description.
    pub name: &'static str,
    /// Where its items draw in the scene pass.
    pub band: Band,
    /// How its items are ordered for each camera.
    pub sort: Sort,
    /// Whether the camera's frustum culls its items by their bounds.
    pub cull: Cull,
    /// Whether its items are opaque (they write depth) or blended. An
    /// item's own [`Blend`] must agree.
    pub blend: Blends,
    /// What the shadow pass draws an item as (its `casts_shadow` asked
    /// first).
    pub shadow: Redraw,
    /// What the depth-matched passes draw it as: the style mask, the
    /// selection mask, the style bounds.
    pub geometry: Redraw,
    /// An opaque mesh the style albedo draws (needs [`MeshRef::material`]).
    pub albedo: bool,
    /// How a blended item is veiled (the fog veil and the style veil).
    pub coverage: Coverage,
    /// It takes its entity's style id: masked, bounded, and left out of
    /// the veil over its own style.
    pub styled: bool,
    /// The selection outline draws it.
    pub selectable: bool,
    /// Its items drift by their entity's `shallow_wooze` (#215) through the
    /// core's woozy vertex stage (ADR 0141 section 4, #1744): the core marks
    /// each one ([`FeatureDraw::woozy`]), and every pass that redraws it as
    /// a mesh draws it woozy too. Only a kind whose meshes take the core's
    /// vertex stage (`AsMesh`, `AsSkinned`) may say yes.
    pub wooze: bool,
    /// What the wireframe views draw it as (#1740): the overlay over the
    /// lit scene, and the wireframe-only view.
    pub wireframe: Lines,
}

/// What the wireframe views draw a kind's items as (#1740).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lines {
    /// Nothing: it has no lines of its own.
    None,
    /// The feature draws them through
    /// [`draw_items`](RenderFeature::draw_items) with
    /// [`PassKind::Wireframe`], its items the camera draws, in the list's
    /// order (terrain's chunk edges, #1692).
    Own,
    /// Drawn as the core's meshes' lines are (#1744: rig's skinned meshes,
    /// posed by their bones): through
    /// [`draw_items`](RenderFeature::draw_items) with
    /// [`PassKind::Wireframe`] (`depth_first` false), every item, drawn or
    /// not, as the core's own skinned edges were, right after the core's
    /// mesh lines in both views (so before an `Own` kind's in the overlay,
    /// and last in the wireframe-only view).
    Meshes,
}

/// How a kind's items are ordered for each camera.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    /// As the feature pushed them (particles' upload order).
    Kept,
    /// Back to front by their bounds' centre, stable.
    BackToFront,
    /// Back to front by their mesh's origin (the translation of
    /// [`MeshRef::model`]; none sorts as the camera's), stable, so an
    /// entity's parts keep their order (#1744: skinned meshes and echoes
    /// sort as the core's blended layers did).
    ByOrigin,
}

/// Whether the camera's frustum culls a kind's items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cull {
    /// By [`FeatureItem::bounds`] (an item with none is never culled).
    Bounds,
    Never,
}

/// Whether a kind's items write depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blends {
    Opaque,
    Blended,
}

/// What a pass that redraws geometry draws an item as. `AsMesh` draws its
/// [`MeshRef`] through the pass's own pipeline, as the core's meshes are,
/// so the pass reaches into no feature. (`Own` comes with the first feature
/// that needs it.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redraw {
    None,
    AsMesh,
    /// Its [`MeshRef`] posed by its bones ([`MeshRef::bones`], group 3 in
    /// the core's layout; its vertices [`SkinnedVertex`]), through the
    /// pass's skinned pipeline and the core's skinning vertex stage (ADR
    /// 0141 section 4, #1744). The shadow pass binds
    /// [`MeshRef::shadow_bones`] when there are any. A skinned mesh's bounds
    /// move with its bones, so the shadow layers never cull it.
    AsSkinned,
}

/// How a blended item is veiled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    /// Not at all: it covers nothing the veils need to know.
    None,
    /// The core veils it (both veils) as it redraws a skinned mesh: its
    /// [`MeshRef`] posed by its bones, both faces, through the vertex stage
    /// the scene drew it with (woozy or not). An item that is blended only
    /// for its soft edge ([`FeatureItem::soft_edge`]) writes depth in the
    /// scene unless it drifts, so the fog veil leaves it out then (#582,
    /// #1744).
    AsSkinned,
    /// The feature draws its coverage through
    /// [`draw_items`](RenderFeature::draw_items) with
    /// [`PassKind::FogVeil`] and [`PassKind::StyleVeil`], with its own
    /// vertex stage and the core's fragment stages
    /// ([`crate::wgsl::COVERAGE`]'s `fs_veil` / `fs_veil_light` /
    /// `fs_fog_veil` / `fs_fog_veil_light` over the shader's `coverage_of`
    /// and `light_coverage_of`, #1914), into [`targets`]' states.
    Own,
}

/// Which kind of a feature an item is: its place in
/// [`RenderFeature::kinds`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KindId(pub u16);

/// One draw a feature pushes at [`prepare`](RenderFeature::prepare).
#[derive(Clone)]
pub struct FeatureItem {
    /// Who it draws: the style mask, the veil, the selection and the
    /// replay's controls ask.
    pub entity: Option<EntityId>,
    /// How its colour goes on: [`Blend::Opaque`] for an opaque kind, any
    /// other for a blended one.
    pub blend: Blend,
    /// Whether it casts (asked only when its kind's `shadow` isn't `None`).
    pub casts_shadow: bool,
    /// The feature's own draw number, handed back in [`FeatureDraw::index`].
    pub index: u32,
    /// Its geometry, for an answer that reads "as a mesh".
    pub mesh: Option<MeshRef>,
    /// Its world bounds: the frustum cull, the shadow layers' cull, the
    /// style bounds and the back-to-front sort.
    pub bounds: Option<Aabb>,
    /// The triangles it draws, for the frame's stats (#1738): a draw with
    /// no [`mesh`](Self::mesh) says it here (particles: two an instance);
    /// one with a mesh counts the mesh's and leaves this 0.
    pub triangles: u32,
    /// The pipeline the frame's description names its scene draw by
    /// (#1817): what its feature binds for it (`particles additive`,
    /// `terrain lit`). `""` names it by its kind.
    pub pipeline: &'static str,
    /// The instances its scene draw makes, for the description (#1817:
    /// particles, one a particle). A plain mesh draw says 1.
    pub instances: u32,
    /// A blended item that is translucent only at its soft edge (#582): its
    /// feature draws it writing depth unless it drifts, so the fog veil
    /// leaves it out then (the composite fogs it as opaque). Asked only of
    /// a kind whose coverage is [`Coverage::AsSkinned`].
    pub soft_edge: bool,
    /// The camera distances it draws at (#1822): one of several levels of
    /// detail a feature pushes for the same thing, of which the core keeps
    /// the one each camera's distance picks, before the shadow pass, so
    /// every shadow view draws the level the camera sees. `None` draws at
    /// every distance.
    pub lod: Option<FeatureLod>,
}

/// A feature item's level of detail (#1822): drawn while the camera is at
/// least `near` and less than `far` metres from the closest point of
/// `ref_min..ref_max` (a box every level of the thing shares, so the
/// levels hand over at one distance), both times the renderer's
/// `lod_scale` (the quality key), as a model's `flint_lod` levels are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FeatureLod {
    pub near: f32,
    pub far: f32,
    pub ref_min: [f32; 3],
    pub ref_max: [f32; 3],
}

impl FeatureLod {
    /// Whether a camera at `eye` draws this level, its switches times
    /// `lod_scale`: `near` inclusive, `far` exclusive, so two levels that
    /// meet at one distance never both draw (a model level's rule).
    pub fn drawn_from(&self, eye: [f32; 3], lod_scale: f32) -> bool {
        let mut d2 = 0.0;
        for i in 0..3 {
            let v = (self.ref_min[i] - eye[i])
                .max(0.0)
                .max(eye[i] - self.ref_max[i]);
            d2 += v * v;
        }
        let d = f32::sqrt(d2);
        d >= self.near * lod_scale && d < self.far * lod_scale
    }
}

#[cfg(test)]
mod lod_tests {
    use super::FeatureLod;

    /// Three levels over one box hand over at one distance each, exactly
    /// one drawn from anywhere, and `lod_scale` moves the switches.
    #[test]
    fn one_level_of_three_is_drawn_from_any_distance() {
        let band = |near, far| FeatureLod {
            near,
            far,
            ref_min: [0.0, 0.0, 0.0],
            ref_max: [10.0, 5.0, 10.0],
        };
        let levels = [
            band(0.0, 50.0),
            band(50.0, 100.0),
            band(100.0, f32::INFINITY),
        ];
        for x in [5.0, 30.0, 59.9, 60.0, 60.1, 110.0, 300.0, 5000.0] {
            let eye = [x, 2.0, 5.0];
            let drawn: Vec<usize> = (0..3).filter(|&l| levels[l].drawn_from(eye, 1.0)).collect();
            assert_eq!(drawn.len(), 1, "from x = {x}: {drawn:?}");
        }
        // Inside the box: the full level; 60 m off its side: the half
        let inside = [5.0, 2.0, 5.0];
        assert!(levels[0].drawn_from(inside, 1.0));
        assert!(levels[1].drawn_from([70.0, 2.0, 5.0], 1.0));
        // At half the scale the half level comes at 25 m, at twice it at 100
        assert!(levels[1].drawn_from([40.0, 2.0, 5.0], 0.5));
        assert!(levels[0].drawn_from([100.0, 2.0, 5.0], 2.0));
    }
}

/// A world box, min then max.
pub type Aabb = ([f32; 3], [f32; 3]);

/// The handles a pass needs to draw geometry it doesn't own (`Arc`s, never
/// buffers of its own: ADR 0118's no-allocation rule). Its vertices are
/// [`Vertex`], its indices `u32`.
#[derive(Clone)]
pub struct MeshRef {
    pub vertex: Arc<crate::gpu_counts::CountedBuffer>,
    /// Where its vertices start in [`vertex`](Self::vertex), in bytes:
    /// meshes that share one buffer each draw from their own offset
    /// (#1948: a streamed terrain tile's chunks); 0 for a buffer of its own.
    pub vertex_offset: wgpu::BufferAddress,
    pub index: Arc<crate::gpu_counts::CountedBuffer>,
    pub index_count: u32,
    /// Its model matrix: the shadow pass writes it into its own slots.
    pub model: [[f32; 4]; 4],
    /// Group 0 in the core's transform layout, which the feature writes
    /// at [`camera`](RenderFeature::camera).
    pub transform: Arc<wgpu::BindGroup>,
    /// Group 1 in the core's material layout, for the style albedo.
    pub material: Option<Arc<wgpu::BindGroup>>,
    /// Both faces cast (glTF `doubleSided`).
    pub double_sided: bool,
    /// Group 3 in the core's bone layout ([`FeatureLayouts::bones`]): the
    /// pose an `AsSkinned` answer draws it in. Its vertices are then
    /// [`SkinnedVertex`].
    pub bones: Option<Arc<wgpu::BindGroup>>,
    /// The pose its shadow is cast in, when not [`bones`](Self::bones).
    pub shadow_bones: Option<Arc<wgpu::BindGroup>>,
    /// Its transform and material as the core keeps them
    /// ([`PrepareCx::mesh_binds`]): the core writes the transform for each
    /// camera (and the drift of a woozy item) and the material's per-frame
    /// flags, as it does its own draws', and keeps them while the item is
    /// pushed. `None`: the feature writes its own at
    /// [`camera`](RenderFeature::camera).
    pub kept: Option<KeptBinds>,
}

/// A mesh draw's transform slot and material as the core's bind cache keeps
/// them (#1744): what [`PrepareCx::mesh_binds`] and
/// [`PrepareCx::shared_material`] hand back, for [`MeshRef::kept`].
#[derive(Clone)]
pub struct KeptBinds {
    /// The bind cache's key, which the item keeps alive.
    pub(crate) key: Option<(EntityId, u32)>,
    /// Its slot, written each camera; `None` for a draw that reads
    /// another's (an echo reads its entity's first part's).
    pub(crate) transform: Option<crate::scene_renderer::TransformTarget>,
    pub(crate) model_inv_transpose: [[f32; 4]; 4],
    pub(crate) material: Arc<crate::scene_renderer::MaterialBuffer>,
    pub(crate) material_key: u64,
}

impl KeptBinds {
    /// These binds, reading another draw's transform rather than writing
    /// one of their own (an echo reads its entity's): the core writes only
    /// the material's flags.
    pub fn without_transform(mut self) -> Self {
        self.transform = None;
        self.key = None;
        self
    }
}

/// One of a feature's draws as a pass hands it back.
pub struct FeatureDraw {
    /// Its kind.
    pub kind: KindId,
    /// The feature's own draw number ([`FeatureItem::index`]).
    pub index: u32,
    pub mesh: Option<MeshRef>,
    pub bounds: Option<Aabb>,
    /// The triangles it draws with no mesh ([`FeatureItem::triangles`]).
    pub triangles: u32,
    /// [`FeatureItem::pipeline`].
    pub pipeline: &'static str,
    /// [`FeatureItem::instances`].
    pub instances: u32,
    /// It drifts this frame (its kind answered [`KindAnswers::wooze`] and
    /// its entity has a `shallow_wooze`): the core's passes redraw it
    /// through the woozy vertex stage, and its feature draws it so in the
    /// scene. The drift is in its kept transform slot.
    pub woozy: bool,
    /// [`FeatureItem::soft_edge`].
    pub soft_edge: bool,
    /// Which feature, in the renderer's list.
    pub(crate) feature: u16,
    /// Its kind's slot in the draw list (every feature's kinds, in order).
    pub(crate) slot: u16,
    /// Its kind's answers, read by every pass's arm.
    pub(crate) answers: &'static KindAnswers,
    /// Its squared distance from this camera, for `Sort::BackToFront`.
    pub(crate) sort_depth: f32,
    /// Its level of detail ([`FeatureItem::lod`]), which the core's LOD
    /// cull reads.
    pub(crate) lod: Option<FeatureLod>,
}

impl FeatureDraw {
    /// Its kind's answers.
    pub fn answers(&self) -> &'static KindAnswers {
        self.answers
    }
}

// ── Passes and their contexts ─────────────────────────────────────────

/// The pass a [`draw_items`](RenderFeature::draw_items) call draws in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassKind {
    /// The scene pass, at the kind's band: HDR, the scene's sample count,
    /// the scene's depth.
    Scene,
    /// The fog veil ([`targets::fog_veil`]): single-sample, the scene's
    /// depth read-only.
    FogVeil,
    /// The style veil ([`targets::style_veil`]): single-sample, the scene's
    /// depth read-only.
    StyleVeil,
    /// A wireframe view's lines (#1740), for a kind whose
    /// [`wireframe`](KindAnswers::wireframe) is `Own`: in the scene pass
    /// (its targets and sample count), after the meshes' overlay lines, or
    /// first in the wireframe-only view, where `depth_first` asks for the
    /// items' depth before their lines (so a hill hides what is behind
    /// it). The lights are bound at group 2. A
    /// [`Lines::Meshes`] kind's come with the meshes' lines in both
    /// views, `depth_first` false (#1744).
    Wireframe { depth_first: bool },
}

/// The core's three shared layouts a feature's pipelines take groups 0 and
/// 2 from (and 1, for a material its items lend the albedo).
#[derive(Clone, Copy)]
pub struct FeatureLayouts<'a> {
    pub transform: &'a wgpu::BindGroupLayout,
    pub material: &'a wgpu::BindGroupLayout,
    pub lights: &'a wgpu::BindGroupLayout,
    /// Group 3 of a skinned mesh: its bones, one read-only storage buffer
    /// of [`crate::MAX_BONES`] matrices (#1744). The core's, since every
    /// pass's skinned stage binds it (ADR 0141 section 4).
    pub bones: &'a wgpu::BindGroupLayout,
}

/// What [`build_pipelines`](RenderFeature::build_pipelines) builds against.
pub struct PipelineCx<'a> {
    pub device: &'a wgpu::Device,
    /// The scene pass's colour format ([`crate::HDR_FORMAT`]).
    pub format: wgpu::TextureFormat,
    /// The scene pass's sample count: 1 or 4.
    pub samples: u32,
    pub layouts: FeatureLayouts<'a>,
}

impl PipelineCx<'_> {
    /// The scene pass's depth state for an opaque draw (writes, `Less`)
    /// or a blended one (tests only).
    pub fn scene_depth(&self, writes: bool) -> wgpu::DepthStencilState {
        targets::depth(writes)
    }

    /// The scene pass's multisample state.
    pub fn multisample(&self) -> wgpu::MultisampleState {
        wgpu::MultisampleState {
            count: self.samples,
            ..Default::default()
        }
    }

    /// The key a feature's pipelines are kept under in
    /// [`crate::pipeline_cache`] (#911): the format and the sample count.
    pub fn cache_key(&self) -> (wgpu::TextureFormat, u32) {
        (self.format, self.samples)
    }
}

/// The target states of the passes a feature draws into besides the scene.
pub mod targets {
    /// The scene's depth format (every scene pass and both veils).
    pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

    /// The scene's depth: `Less`, written by an opaque draw.
    pub fn depth(writes: bool) -> wgpu::DepthStencilState {
        wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(writes),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }
    }

    /// The fog veil's colour target (#513): `fog_veil_texel` /
    /// `fog_veil_light_texel` "over" blended into its `Rgba16Float`.
    /// Draw against [`depth`]`(false)`, single-sample.
    pub fn fog_veil() -> wgpu::ColorTargetState {
        wgpu::ColorTargetState {
            format: crate::scene_renderer::FOG_VEIL_FORMAT,
            blend: Some(crate::scene_renderer::FOG_VEIL_BLEND),
            write_mask: wgpu::ColorWrites::ALL,
        }
    }

    /// The style veil's colour target (#290): `fs_veil` / `fs_veil_light`'s
    /// texel ([`crate::wgsl::COVERAGE`]), premultiplied, red only, into its
    /// `R8Unorm`. Draw against
    /// [`depth`]`(false)`, single-sample.
    pub fn style_veil() -> wgpu::ColorTargetState {
        wgpu::ColorTargetState {
            format: crate::style_mask::VEIL_FORMAT,
            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::RED,
        }
    }
}

/// What [`bind_scene`](RenderFeature::bind_scene) loads with.
pub struct BindCx<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub layouts: FeatureLayouts<'a>,
    /// The project and the scene's folder, which find the files a
    /// component names.
    pub assets: &'a flint_core::project::AssetScope,
}

/// What [`prepare`](RenderFeature::prepare) pushes its items into.
pub struct PrepareCx<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub layouts: FeatureLayouts<'a>,
    /// The frame's look clock in seconds (#1741): `FrameInputs::look_time`,
    /// else `time`. The sky, the post chain's time and the ocean's waves
    /// run on it.
    pub time: f64,
    /// The core's meshes: a skinned model's sub-meshes, by its asset name
    /// ([`MeshCache::get_skinned`](crate::MeshCache::get_skinned), #1744).
    pub meshes: &'a crate::MeshCache,
    /// The renderer's textures: the scene's images and the `ui_text`
    /// fonts' atlases (`None` while a host has bound none).
    pub textures: Option<&'a crate::TextureCache>,
    /// The walk of the world this frame's items came from
    /// ([`EntityCx::walk`]).
    pub walk: u64,
    /// The debug view the frame is drawn in (#1740): what a feature builds
    /// a debug view's pipelines for the first frame it meets one, as
    /// terrain's are (#1692).
    pub debug: crate::DebugMode,
    /// The clock what sways in the wind reads this frame (#1742):
    /// `FrameInputs::sway_time`, a host's hold, else `time`.
    pub sway_time: f32,
    pub(crate) sink: crate::scene_renderer::ItemSink<'a>,
    pub(crate) grab: &'a mut bool,
    pub(crate) core: crate::scene_renderer::CoreCx<'a>,
}

/// What [`entity`](RenderFeature::entity) draws with, in the core's walk.
pub struct EntityCx<'a> {
    pub device: &'a wgpu::Device,
    /// The renderer's textures: the scene's images and the `ui_text`
    /// fonts' atlases.
    pub textures: &'a crate::TextureCache,
    /// The frame's 2D view (`FrameInputs::view_2d`).
    pub view_2d: crate::View2d,
    /// Which walk of the world this is: a new number every walk, the same
    /// in the [`PrepareCx`] after it.
    pub walk: u64,
    pub(crate) sink: crate::scene_renderer::EntitySink<'a>,
}

impl EntityCx<'_> {
    /// Draw `billboard` as the core's camera-facing quad (ADR 0141's
    /// `Billboard` kind: cut out at half alpha, depth-written, masked,
    /// veiled and outlined by the core's passes).
    pub fn billboard(&mut self, billboard: &Billboard<'_>) {
        self.sink.billboard(self.device, self.textures, billboard);
    }

    /// The `ui_text` font `spec` names, once its atlas is loaded
    /// (`SceneRenderer::load_ui_font`).
    pub fn font(&self, spec: &str) -> Option<&crate::BitmapFont> {
        self.sink.font(self.textures, spec)
    }
}

/// A camera-facing quad the core draws for a feature (#1665): what the
/// `sprite` component's `billboard` mode was to the renderer.
#[derive(Clone, Copy, Debug)]
pub struct Billboard<'s> {
    pub entity: EntityId,
    /// Its world position (the anchor's).
    pub position: [f32; 3],
    /// The texture cache's name for its image; `""` is white.
    pub texture: &'s str,
    pub width: f32,
    pub height: f32,
    /// Its cell of a `frames_x` x `frames_y` sheet.
    pub frame: u32,
    pub frames_x: u32,
    pub frames_y: u32,
    /// How far up the quad its position is, 0 the bottom edge.
    pub anchor_y: f32,
    /// Unlit.
    pub fullbright: bool,
}

/// One draw a feature makes at a scene place that is no item
/// ([`RenderFeature::listed`]): a row of the frame's description.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listed {
    /// What it draws, the description's kind and the stats' row
    /// (`Sprite batch`).
    pub what: &'static str,
    /// The pipeline the description names (`sprite2d`).
    pub pipeline: &'static str,
    pub instances: u32,
    pub triangles: u32,
}

impl PrepareCx<'_> {
    /// One draw of this frame, of `kind`. Out of range, or an opaque kind
    /// given a blend (or the other way about), it is refused with a
    /// warning in debug builds and dropped. Whether it drifts this frame
    /// ([`FeatureDraw::woozy`]; only a kind that answered
    /// [`KindAnswers::wooze`] does).
    pub fn push(&mut self, kind: KindId, item: FeatureItem) -> bool {
        self.sink.push(kind, item)
    }

    /// Whether the debug view draws the wireframe's lines (the overlay or
    /// wireframe-only): a kind that answered [`KindAnswers::wires`] makes
    /// its edges then.
    pub fn wireframes(&self) -> bool {
        matches!(
            self.debug,
            crate::DebugMode::WireframeOverlay | crate::DebugMode::WireframeOnly
        )
    }

    /// The world matrix to draw `entity` with: `live`, or the one kept on
    /// a motion hold's tick (#405), as the core's draws take theirs.
    pub fn held_matrix(&mut self, entity: EntityId, live: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
        self.core.motion_hold.matrix(entity, live)
    }

    /// `entity`'s bones on the GPU are this frame's (#405): a hold that
    /// starts now keeps them for its tick. Call it for every entity with
    /// bones of its own while [`motion_held`](Self::motion_held).
    pub fn bones_shown(&mut self, entity: EntityId) {
        self.core.motion_hold.bones_shown(entity);
    }

    /// Whether anything is drawn on ticks this frame (#405).
    pub fn motion_held(&self) -> bool {
        self.core.motion_hold.any()
    }

    /// `material` (a sub-mesh's, from its import) as the core reads a
    /// model's under `entity`'s components (#1744).
    pub fn model_material(
        &self,
        world: &FlintWorld,
        entity: EntityId,
        material: &flint_import::ImportedMaterial,
    ) -> mesh::ModelMaterial {
        crate::scene_renderer::SceneRenderer::model_material(
            self.core.textures,
            world,
            entity,
            material,
        )
    }

    /// The binds of one mesh draw, `key` its own in the draw cache (`(entity,
    /// mesh::FEATURE_KEY | n)`): its transform slot, made with `transform`
    /// and written by the core for each camera, and `material`'s bind group,
    /// shared with every draw of the same content. Kept while an item
    /// carries [`MeshBinds::kept`](mesh::MeshBinds::kept).
    pub fn mesh_binds(
        &mut self,
        key: (EntityId, u32),
        transform: &TransformUniforms,
        material: &mesh::ModelMaterial,
    ) -> mesh::MeshBinds {
        self.core.mesh_binds(self.device, key, transform, material)
    }

    /// `material`'s bind group alone, shared under `key` with every draw of
    /// it (an echo's, at its own opacity): binds that read another draw's
    /// transform ([`KeptBinds::without_transform`]).
    pub fn shared_material(
        &mut self,
        material: &mesh::ModelMaterial,
        key: u64,
    ) -> (Arc<wgpu::BindGroup>, KeptBinds) {
        self.core.shared_material(self.device, material, key)
    }

    /// A bind group over `bones` in the core's bone layout
    /// ([`FeatureLayouts::bones`]).
    pub fn bone_bind(&self, bones: &wgpu::Buffer) -> wgpu::BindGroup {
        bone_bind(self.device, self.layouts.bones, bones)
    }

    /// Ask for the refraction grab this frame (#1741): the scene pass
    /// splits before the `Water` band and the feature's [`Place::Grab`]
    /// records between, when the frame draws through the HDR chain in a
    /// shaded view ([`CameraCx::grab`] says whether it will).
    pub fn ask_grab(&mut self) {
        *self.grab = true;
    }

    /// The water the scene is under (`[environment] water_absorption`,
    /// `water_surface`, `caustics*`, #2313): what the core's lights take it
    /// for this frame, the default (no water) in a dry scene. The ocean
    /// draws the surface seen from below by it (#2319); the shaders read
    /// the same from the light group's water rows.
    pub fn water(&self) -> crate::Water {
        self.core.water
    }
}

/// A bind group over `bones` in `layout`, the core's bone layout.
pub fn bone_bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    bones: &wgpu::Buffer,
) -> wgpu::BindGroup {
    use crate::gpu_counts::CountedDevice;
    device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: bones.as_entire_binding(),
        }],
        label: Some("Skinned Draw Bone Bind Group"),
    })
}

/// A mesh draw's material and binds, from the core (#1744).
#[path = "feature_mesh.rs"]
pub mod mesh;

/// A camera's uniforms, at each `encode_to`.
pub struct CameraCx<'a> {
    /// For what a view keeps at its size (the ocean's grab copies).
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    /// The scene's size in pixels ([`EncodeCx::size`]).
    pub size: (u32, u32),
    pub view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    /// The debug view (`DebugMode::as_u32`): 0 lit.
    pub debug_mode: u32,
    /// The debug view itself (#1740): the wireframe views are 0 above.
    pub debug: crate::DebugMode,
    /// Whether a shader tonemaps itself (1: no HDR chain).
    pub tonemapping: u32,
    /// The frame's look clock ([`PrepareCx::time`]).
    pub time: f64,
    /// The camera's near and far planes.
    pub near: f32,
    pub far: f32,
    /// The renderer's `lod_scale` (the quality key), which every
    /// [`FeatureLod`] switch is scaled by: with `camera_pos`, which of a
    /// feature's levels the core kept for this camera (#1861: the terrain
    /// remembers each chunk's, for its switch margin).
    pub lod_scale: f32,
    /// The renderer's draw-distance scale (#1892): what an entity's
    /// `lod.draw_distance` and `lod.fade` are taken at, so a feature
    /// handing over from a mesh (the terrain's impostors) takes its band
    /// at the same.
    pub draw_scale: f32,
    /// Whether the refraction grab ([`Place::Grab`]) runs this frame: a
    /// feature asked, and the frame draws through the HDR chain, shaded.
    pub grab: bool,
    /// The procedural sky's colours, which a surface reflects (#1741), and
    /// whether that sky draws this frame (a texture skybox or none: not).
    pub sky: SkyColours,
    pub sky_active: bool,
}

/// The procedural sky's gradient (the `sky` component's), linear RGBA.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyColours {
    pub zenith: [f32; 4],
    pub horizon: [f32; 4],
    pub haze: [f32; 4],
}

/// An encoder place's recording.
pub struct EncodeCx<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub encoder: &'a mut wgpu::CommandEncoder,
    /// At [`Place::OverFrame`]: the finished frame, in [`target_format`](Self::target_format);
    /// at [`Place::Grab`]: the scene's HDR colour so far ([`crate::HDR_FORMAT`]).
    pub target: Option<&'a wgpu::TextureView>,
    pub target_format: wgpu::TextureFormat,
    /// The frame's single-sample depth: the scene's at `AfterScene` and
    /// `Grab`, the surface's at `OverFrame`; `None` before the shadows.
    pub depth: Option<&'a wgpu::TextureView>,
    /// The camera this `encode_to` draws through (#1742: grass scatters
    /// its blades for it before the shadows).
    pub camera: &'a crate::Camera,
    /// The scene's size in pixels: the HDR chain's (render scale applied),
    /// else the surface's.
    pub size: (u32, u32),
    /// The direction toward the sun when its shadows are drawn this frame
    /// (#1742: what casts into them reaches past the view by its shadow).
    pub sun_shadows: Option<[f32; 3]>,
}

/// A pass a feature draws into: its place's or its items'.
pub struct PassCx<'p, 'e> {
    pub pass: &'p mut wgpu::RenderPass<'e>,
    /// Group 2, the lights: bound for the scene pass already.
    pub lights: &'p wgpu::BindGroup,
    /// The view the pass draws through: the camera's, or at
    /// [`Place::InShadows`] the shadow view's.
    pub view_proj: [[f32; 4]; 4],
    /// At [`Place::InShadows`]: the shadow map layer (the sun's cascades
    /// 0-2, the spot 3, the point 4).
    pub shadow_layer: Option<usize>,
    /// At [`Place::InShadows`] (#1742): the frame's queue, for what the
    /// feature writes for this layer's view before the frame's submission
    /// (grass's view of a cascade). `None` elsewhere.
    pub queue: Option<&'p wgpu::Queue>,
    /// At a [`listed`](RenderFeature::listed) place: how many of its listed
    /// draws to draw. All (`usize::MAX`) but under a replay's draw limit.
    pub listed_limit: usize,
    /// A replay's draw timer, when it times the scene pass's draws.
    pub(crate) times: Option<&'p crate::scene_renderer::DrawTimes>,
    /// A replay's overdraw view (#1203, #1817): each pipeline bound through
    /// [`set_pipeline`](Self::set_pipeline) is bound as its twin.
    pub(crate) twins: Option<crate::scene_renderer::TwinPick<'p>>,
}

impl<'p, 'e> PassCx<'p, 'e> {
    /// Bind `pipeline` for the draws after it. In the frame that is the
    /// pipeline itself; in a replay's overdraw view (#1203, #1817) it is its
    /// twin, which keeps the vertex stage and depth test and counts the
    /// pixels it shades (at a place that lists no draws, writes only its
    /// depth, so what lies behind is tested as in the frame). `false`: the
    /// overdraw view has no twin for it, and the feature makes no draw
    /// with it. **A feature's scene-pass draws bind through this, never
    /// `pass.set_pipeline`**: the overdraw view's targets fit no scene
    /// pipeline.
    pub fn set_pipeline(&mut self, pipeline: &wgpu::RenderPipeline) -> bool {
        self.pick().set(self.pass, pipeline)
    }

    /// What [`set_pipeline`](Self::set_pipeline) binds for `pipeline`, for
    /// a draw recorded inside [`timed`](Self::timed): `pipeline` itself
    /// (borrowed: nothing made or counted), or its twin in a replay's
    /// overdraw view; `None` when it has none.
    pub fn pipeline<'r>(
        &self,
        pipeline: &'r wgpu::RenderPipeline,
    ) -> Option<std::borrow::Cow<'r, wgpu::RenderPipeline>> {
        self.pick().pipeline(pipeline)
    }

    /// The choice [`set_pipeline`](Self::set_pipeline) makes, as a handle a
    /// draw handed on can carry (#1817: the sprite package's layered 2D
    /// draws, recorded inside [`timed`](Self::timed)).
    pub fn pick(&self) -> PipelinePick<'p> {
        PipelinePick { twins: self.twins }
    }

    /// Record one listed draw with `draw`, between a replay's two
    /// timestamps when it times the scene pass's draws (#1203).
    pub fn timed(&mut self, draw: impl FnOnce(&mut wgpu::RenderPass<'e>)) {
        let slot = self.times.and_then(|t| t.before(self.pass));
        draw(self.pass);
        if let Some(t) = self.times {
            t.after(self.pass, slot);
        }
    }
}

/// How a feature's draw in the scene pass binds a pipeline (#1817):
/// itself in the frame, its twin in a replay's overdraw view.
/// [`PassCx::pick`] hands it out; `Copy`, so a closure or a draw handed on
/// can take it.
#[derive(Clone, Copy)]
pub struct PipelinePick<'p> {
    twins: Option<crate::scene_renderer::TwinPick<'p>>,
}

impl PipelinePick<'_> {
    /// What to bind for `pipeline` ([`PassCx::pipeline`]).
    pub fn pipeline<'r>(
        &self,
        pipeline: &'r wgpu::RenderPipeline,
    ) -> Option<std::borrow::Cow<'r, wgpu::RenderPipeline>> {
        match self.twins {
            None => Some(std::borrow::Cow::Borrowed(pipeline)),
            Some(pick) => pick.twin(pipeline).map(std::borrow::Cow::Owned),
        }
    }

    /// Bind it on `pass` ([`PassCx::set_pipeline`]); `false`: no twin, so
    /// make no draw with it.
    pub fn set(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &wgpu::RenderPipeline) -> bool {
        match self.pipeline(pipeline) {
            Some(p) => {
                pass.set_pipeline(&p);
                true
            }
            None => false,
        }
    }
}

// ── Inputs ────────────────────────────────────────────────────────────

/// What [`capture`](RenderFeature::capture) is handed: the world to name
/// entities by, and the captured frame's encoder for its GPU copies.
pub struct CaptureCx<'a> {
    pub world: Option<&'a FlintWorld>,
    pub(crate) copies: Option<GpuCopies<'a>>,
    /// Each file's bytes asked for so far, its next copy's offset.
    sizes: std::collections::BTreeMap<String, u64>,
}

/// The frame's encoder and where a capture's copies go.
pub(crate) struct GpuCopies<'a> {
    pub device: &'a wgpu::Device,
    pub encoder: &'a mut wgpu::CommandEncoder,
    pub staged: &'a mut Vec<crate::frame_replay::StagedFile>,
}

impl<'a> CaptureCx<'a> {
    pub(crate) fn new(world: Option<&'a FlintWorld>, copies: Option<GpuCopies<'a>>) -> Self {
        Self {
            world,
            copies,
            sizes: Default::default(),
        }
    }

    /// `id`'s name in the world, else `#<id>`.
    pub fn name(&self, id: EntityId) -> String {
        self.world
            .and_then(|w| w.get_name(id))
            .map(str::to_string)
            .unwrap_or_else(|| format!("#{}", id.0))
    }

    /// Append `buffer`'s bytes to its file `file` (a plain name): copied in
    /// the frame's encoder after its last draw, so they hold what it drew
    /// with, and read back with its images. The byte offset they start at
    /// in the file; `None` for a buffer made without `COPY_SRC`, which
    /// isn't copied. A frame only described copies nothing and says the
    /// offsets all the same.
    pub fn copy(&mut self, file: &str, buffer: &wgpu::Buffer) -> Option<u64> {
        if !buffer.usage().contains(wgpu::BufferUsages::COPY_SRC) {
            return None;
        }
        let size = self.sizes.entry(file.to_string()).or_default();
        let offset = *size;
        *size += buffer.size();
        if let Some(c) = &mut self.copies {
            c.staged.push(crate::frame_replay::StagedFile::copy(
                c.device, c.encoder, file, buffer,
            ));
        }
        Some(offset)
    }

    /// Whether this capture copies (a kept frame) or only describes.
    pub fn copies(&self) -> bool {
        self.copies.is_some()
    }
}

/// What [`restore`](RenderFeature::restore) is handed.
pub struct RestoreCx<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub world: &'a FlintWorld,
    /// The core's meshes (a skinned asset's shared bone buffer, #1744).
    pub meshes: &'a crate::MeshCache,
}

/// Where a replay reads a feature's renderer state from.
#[derive(Clone, Copy, Debug)]
pub enum RestoreSection<'a> {
    /// The section its [`capture`](RenderFeature::capture) wrote.
    Written(&'a serde_json::Value),
    /// A capture made before features had sections: the core's old fields
    /// (#1744: rig reads `skinning`, `asset_bones`, `part_tints`,
    /// `part_softness` and `echo_lighten` from them). ADR 0141 section 9
    /// keeps it until a version removes it.
    Legacy(&'a crate::frame_replay::ReplayRenderer),
}

/// A feature's input as a replay holds it: owned, lent to the frame by
/// [`FeatureInputs::give_owned`].
pub type OwnedInput = Box<dyn Any + Send + Sync>;

/// Where a replay reads a feature's input from
/// ([`RenderFeature::restore_input`]).
#[derive(Clone, Copy, Debug)]
pub enum InputSection<'a> {
    /// The section its [`capture_input`](RenderFeature::capture_input)
    /// wrote.
    Written(&'a serde_json::Value),
    /// A capture made before features had sections (its `frame` table has
    /// no `features`): the frame's inputs as the core's fields held them
    /// (`inputs.frame`), and what else `inputs.json` held then (particles'
    /// top-level `particles`, #1738), for a feature that moved out of one
    /// (the ocean's `ocean_tint` and `contact_velocities`, #1741; grass's
    /// `grass_time`) to read them from.
    /// ADR 0141 section 9 keeps it until a version removes it.
    Legacy(&'a crate::frame_replay::ReplayInputs),
}

/// A feature's files in a capture (#1738, ADR 0141 section 9 as built):
/// each a plain name (`particles.bin`) and its bytes, written under
/// `replay/<feature>/`. In `inputs.json` it is the list of names
/// (`frame.feature_files.<feature>`), so a replay reads the bytes back by
/// them ([`read_feature_files`](crate::frame_replay::read_feature_files)).
/// For a [`InputSection::Legacy`] capture it is the files `replay/` held
/// besides the core's own, by name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputFiles {
    files: std::collections::BTreeMap<String, Vec<u8>>,
}

impl InputFiles {
    /// `bytes` as the file `name`: a plain name, no folder (a name with a
    /// separator, or empty, is refused at the write).
    pub fn put(&mut self, name: &str, bytes: Vec<u8>) {
        self.files.insert(name.to_string(), bytes);
    }

    /// The file `name`'s bytes, when it is there.
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.files.get(name).map(Vec::as_slice)
    }

    /// Every file, by name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.files.iter().map(|(n, b)| (n.as_str(), b.as_slice()))
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Whether `name` is one a capture can write: plain, no folder.
    pub fn plain(name: &str) -> bool {
        !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', ':'])
    }
}

impl serde::Serialize for InputFiles {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.files.keys())
    }
}

impl<'de> serde::Deserialize<'de> for InputFiles {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let names: Vec<String> = serde::Deserialize::deserialize(d)?;
        Ok(Self {
            files: names.into_iter().map(|n| (n, Vec::new())).collect(),
        })
    }
}

/// How many features' inputs a frame holds.
pub const MAX_FEATURE_INPUTS: usize = 16;

/// Each feature's input this frame, by type (section 6): what a package
/// lends in its `Subsystem::frame_inputs`, read by its feature's
/// [`prepare`](RenderFeature::prepare). A fixed array on the stack, so a
/// frame allocates nothing for it. Absent: the feature is off for the
/// frame, and nothing a host forgot lingers (ADR 0118's rule).
#[derive(Clone, Copy)]
pub struct FeatureInputs<'a> {
    slots: [Option<(TypeId, &'a (dyn Any + Sync))>; MAX_FEATURE_INPUTS],
}

impl Default for FeatureInputs<'_> {
    fn default() -> Self {
        Self {
            slots: [None; MAX_FEATURE_INPUTS],
        }
    }
}

impl std::fmt::Debug for FeatureInputs<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeatureInputs")
            .field("given", &self.slots.iter().flatten().count())
            .finish()
    }
}

impl<'a> FeatureInputs<'a> {
    /// Lend `input` for the frame. A type given twice replaces the first
    /// (a panic in debug builds); past [`MAX_FEATURE_INPUTS`] it is dropped
    /// with a warning.
    pub fn give<T: Any + Sync>(&mut self, input: &'a T) {
        self.lend(TypeId::of::<T>(), std::any::type_name::<T>(), input);
    }

    /// Lend an input a replay made ([`RenderFeature::restore_input`]): by
    /// the type inside the box, as [`give`](Self::give) lends a typed one.
    pub fn give_owned(&mut self, input: &'a OwnedInput) {
        let input: &'a (dyn Any + Send + Sync) = &**input;
        // The type inside, read through the vtable (never the box's own)
        let id = (input as &dyn Any).type_id();
        self.lend(id, "a replayed input", input);
    }

    fn lend(&mut self, id: TypeId, name: &str, input: &'a (dyn Any + Sync)) {
        if let Some(slot) = self.slots.iter_mut().flatten().find(|(t, _)| *t == id) {
            debug_assert!(false, "a feature input of type {name} was given twice");
            slot.1 = input;
            return;
        }
        match self.slots.iter_mut().find(|s| s.is_none()) {
            Some(slot) => *slot = Some((id, input)),
            None => tracing::warn!(
                "more than {MAX_FEATURE_INPUTS} feature inputs in a frame: {name} dropped"
            ),
        }
    }

    /// The input of type `T`, if one was lent this frame.
    pub fn get<T: Any>(&self) -> Option<&'a T> {
        let id = TypeId::of::<T>();
        self.slots
            .iter()
            .flatten()
            .find(|(t, _)| *t == id)
            .and_then(|(_, v)| (*v as &dyn Any).downcast_ref::<T>())
    }

    /// How many inputs were lent.
    pub fn len(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

// ── Knobs ─────────────────────────────────────────────────────────────

/// One of a feature's knobs (section 10): a row of its F4 section, as the
/// post effects' descriptors are rows of theirs (#741).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Knob {
    /// Its key inside the feature (`density`); spelled `<feature>.<key>`
    /// outside it.
    pub key: &'static str,
    pub label: &'static str,
    pub kind: KnobKind,
    /// The slider's range (a number's), and a quality key's clamp.
    pub range: (f32, f32),
    /// A quality key too (section 10, #1783): `<feature>.<key>` in
    /// `--quality`, `?quality=`, a dev profile's `[quality]` and scripts'
    /// `set_quality` / `get_quality`, held in `QualitySettings::features`.
    /// A bool, a number or a whole number; a colour is never one.
    pub quality: bool,
    pub help: &'static str,
}

impl Knob {
    /// A quality value as this knob's, clamped to its range: `None` for a
    /// colour, or a value of another kind.
    pub fn value_of(&self, value: flint_core::quality::QualityValue) -> Option<KnobValue> {
        use flint_core::quality::QualityValue as Q;
        let (lo, hi) = self.range;
        let number = match value {
            Q::Int(i) => Some(i as f64),
            Q::Float(f) if f.is_finite() => Some(f),
            _ => None,
        };
        match self.kind {
            KnobKind::Bool => match value {
                Q::Bool(b) => Some(KnobValue::Bool(b)),
                Q::Int(0) => Some(KnobValue::Bool(false)),
                Q::Int(1) => Some(KnobValue::Bool(true)),
                _ => None,
            },
            KnobKind::F32 => number.map(|n| KnobValue::F32((n as f32).clamp(lo, hi))),
            KnobKind::U32 => number.map(|n| {
                KnobValue::U32(n.round().clamp(lo.max(0.0) as f64, hi.max(0.0) as f64) as u32)
            }),
            KnobKind::Rgb => None,
        }
    }
}

impl KnobValue {
    /// As a quality value: `None` for a colour, which no quality key is.
    pub fn quality_value(self) -> Option<flint_core::quality::QualityValue> {
        use flint_core::quality::QualityValue as Q;
        match self {
            KnobValue::Bool(b) => Some(Q::Bool(b)),
            KnobValue::F32(v) => Some(Q::Float(v.to_string().parse().unwrap_or(v as f64))),
            KnobValue::U32(v) => Some(Q::Int(v as i64)),
            KnobValue::Rgb(_) => None,
        }
    }
}

/// A knob's kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnobKind {
    Bool,
    F32,
    U32,
    Rgb,
}

/// A knob's value, to read or write in place.
pub enum KnobMut<'a> {
    Bool(&'a mut bool),
    F32(&'a mut f32),
    U32(&'a mut u32),
    Rgb(&'a mut [f32; 3]),
}

/// A knob's value, held apart from the feature (the render panel's mirror).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KnobValue {
    Bool(bool),
    F32(f32),
    U32(u32),
    Rgb([f32; 3]),
}

impl KnobMut<'_> {
    /// What it holds now.
    pub fn get(&self) -> KnobValue {
        match self {
            KnobMut::Bool(v) => KnobValue::Bool(**v),
            KnobMut::F32(v) => KnobValue::F32(**v),
            KnobMut::U32(v) => KnobValue::U32(**v),
            KnobMut::Rgb(v) => KnobValue::Rgb(**v),
        }
    }

    /// Write `value`; one of another kind is left out, and `false` says so.
    pub fn set(self, value: KnobValue) -> bool {
        match (self, value) {
            (KnobMut::Bool(v), KnobValue::Bool(x)) => *v = x,
            (KnobMut::F32(v), KnobValue::F32(x)) => *v = x,
            (KnobMut::U32(v), KnobValue::U32(x)) => *v = x,
            (KnobMut::Rgb(v), KnobValue::Rgb(x)) => *v = x,
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Ocean(f32);
    struct Blades(u32);

    #[test]
    fn inputs_are_found_by_type_and_absent_ones_are_none() {
        let (ocean, blades) = (Ocean(0.5), Blades(7));
        let mut inputs = FeatureInputs::default();
        assert!(inputs.get::<Ocean>().is_none());
        inputs.give(&ocean);
        inputs.give(&blades);
        assert_eq!(inputs.get::<Ocean>().map(|o| o.0), Some(0.5));
        assert_eq!(inputs.get::<Blades>().map(|g| g.0), Some(7));
        assert_eq!(inputs.len(), 2);
        // A copy is the same lending
        let copy = inputs;
        assert_eq!(copy.get::<Blades>().map(|g| g.0), Some(7));
    }

    #[test]
    fn a_replayed_input_is_found_by_the_type_inside_its_box() {
        let owned: OwnedInput = Box::new(Ocean(0.25));
        let mut inputs = FeatureInputs::default();
        inputs.give_owned(&owned);
        assert_eq!(inputs.get::<Ocean>().map(|o| o.0), Some(0.25));
        assert!(inputs.get::<OwnedInput>().is_none());
        assert!(inputs.get::<Blades>().is_none());
    }

    /// A feature's files are their names in `inputs.json`; the bytes come
    /// back from the files themselves.
    #[test]
    fn a_features_files_serialize_as_their_names() {
        let mut files = InputFiles::default();
        files.put("b.bin", vec![1, 2]);
        files.put("a.bin", vec![3]);
        let json = serde_json::to_string(&files).unwrap();
        assert_eq!(json, r#"["a.bin","b.bin"]"#);
        let back: InputFiles = serde_json::from_str(&json).unwrap();
        assert_eq!(back.get("a.bin"), Some(&[][..]));
        assert!(InputFiles::plain("particles.bin"));
        for bad in ["", "../x", "a/b", r"a\b", ".hidden", "c:x"] {
            assert!(!InputFiles::plain(bad), "{bad}");
        }
    }

    #[test]
    fn reserved_ranks_are_distinct() {
        for (i, (a, _)) in RESERVED_RANKS.iter().enumerate() {
            for (b, _) in &RESERVED_RANKS[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }
}
