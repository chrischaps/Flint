# ADR 0141: The render-feature seam: a feature records at the frame's fixed places, answers every pass from a table per draw kind, and brings its own pipelines, inputs, shaders and capture section

Status: accepted, 2026-11-28 (proposed the same day, #1735). Epic #1734
(Modularity, Phase 4a). Chris accepted every recommendation under
"Decisions" as written.
Builds on [ADR 0118](0118-renderer-owners-for-pipelines-draws-and-frame-inputs.md)
(one owner each for pipelines, draw kinds and frame inputs: this record
opens each owner to a package without unmaking it),
[ADR 0137](0137-the-public-package-api.md) (the `Registry` and the
launchers' package list, section 5), [ADR 0138](0138-the-standard-packages.md)
(decision 5: the renderer keeps plain data) and
[ADR 0139](0139-the-shape-of-animation.md) (sections 11-13: GPU skinning and
sprite drawing wait for this seam). It uses
[ADR 0126](0126-what-a-frame-capture-holds-and-how-it-replays.md)'s capture
format, [ADR 0129](0129-the-style-registry-is-a-value.md)'s style registry,
[ADR 0120](0120-comic-panels-as-views-swapped-into-one-renderer.md)'s panel
views and [ADR 0112](0112-user-authored-styles.md)'s user styles. It shapes
#1736 to #1746, Phase 4b (stylize, section 15) and #1625's 2D skinned
sprites (section 16).

## Context

After Phase 3 a game can leave out physics, audio, animation, particles and
terrain, but every game links every renderer feature. flint-render is
105,035 lines of Rust and WGSL; `scene_renderer/` alone is 20,594. Measured
on `10968a88`, the features this epic moves are:

| Feature | Files in flint-render | Lines |
|---|---|---|
| ocean and water bodies | `ocean_pipeline.rs`, `ocean_shader.wgsl`, `water_body.rs`, `scene_renderer/water.rs`, `grab_blit_shader.wgsl` | 3,806 |
| grass | `grass_pipeline.rs`, `grass_compute.wgsl`, `grass_render.wgsl`, `scene_renderer/grass.rs`, `scene_renderer/grass_ground.rs` | 2,659 |
| comic panels | `panels.rs`, `scene_renderer/panels.rs` | 1,208 |
| particles (GPU half) | `particle_pipeline.rs`, `particle_shader.wgsl`, `particles.rs`, `scene_renderer/particles.rs` | 1,131 |
| wooze's pipelines | `wooze_pipeline.rs`, `wooze_vertex.wgsl`, `wooze_shadow_shader.wgsl`, `wooze_noise.wgsl`, `style_mask_wooze.wgsl` | 1,045 |
| terrain (GPU half) | `terrain_pipeline.rs`, `terrain_shader.wgsl`, `scene_renderer/terrain.rs` | 948 |
| GPU skinning | `skinned_pipeline.rs`, `skinned_shader.wgsl`, `skinned_wire_shader.wgsl`, `skinning.wgsl`, `scene_renderer/skinning.rs` | 875 |
| 2D sprites (#1665) | `sprite2d_pipeline.rs`, `sprite2d_shader.wgsl` | 346 |
| *ground fog and the fog veil (stay)* | `ground_fog.rs`, `scene_renderer/fog_veil.rs`, `fog_veil.wgsl` | 1,096 |
| *stylize (Phase 4b)* | `stylize/` (31,140 lines of Rust, 54 WGSL files), `style_mask.rs`, `entity_style.rs`, `look.rs`, `palette.rs` and more | about 45,000 |

Each feature that leaves asks the same questions, and ADR 0118 built the
renderer for a closed set of answers.

**The draw list is closed.** `Draw` (`scene_renderer/draw_list.rs:24`) has
six variants: `Static`, `Skinned`, `Echo`, `Billboard`, `Terrain(n)` and
`Particles(n)`. Twenty-eight functions match on it with no wildcard arm:
`layer`, `kind`, `mark`, `sort_blended`, `echo_order` and `sort_depth`
(draw_list.rs); `cull_draws_to_lod`, `cull_draws_to_camera` and
`apply_shallow_wooze` (draws.rs); `shadow_caster`,
`update_per_frame_uniforms`, `draw_skinned_wireframes`,
`render_wireframe_only_pass`, `draw_terrain_wires`, `main_pipe`, `draw_main`,
`style_bounds` and `main_pass_draws` (render_passes.rs); `veils` and
`encode_fog_veil` (fog_veil.rs); `mask_draw`, `albedo_mesh` and
`encode_style_mask` (style_mask.rs); `selection_draws` and
`encode_selection_mask` (selection.rs); `collect_stats`; and `cull_reason`
and `logged_draw` (describe.rs). That closure is what made #737's veil miss
impossible to repeat. A package can't add a variant to a kernel enum, so
the seam has to keep the closure without the variants.

**Three features are not draw kinds.** Grass draws in the shadow and main
passes with no item: `describe.rs` pushes it into the pass's draws as an
extra draw, and the draw limit and the draw timer special-case it
(`grass_cut`). The ocean has no item either (the description lists it under
the pass's "also"), and it splits the scene pass in two around its refraction grab
(`RenderPhase`, with the fog veil's split interlocked). 2D sprites are
batches walked by their own loop. Wooze is no draw at all: it is a vertex
stage (`VertexStage::Wooze`, draw_list.rs:113) on other kinds' draws, with
woozy twins in the main pass, the shadow pass, the style mask, both veils
and the selection mask.

**The passes that redraw geometry read the payloads.** The shadow pass,
the style mask, the style albedo, the selection mask and the fog veil each
draw an item's geometry again with their own fragment stage. They reach
into the kinds to do it. `mask_draw` reads a terrain chunk's buffers from
`self.terrain.draws`, the veil reads `pipelines.particle` and
`particle_buffers`, and both read `pipelines.skinned`'s bone layout.

**Pipelines and inputs are fields by name.** `ScenePipelines`
(`scene_renderer/pipelines.rs:63`) names each feature's pipeline
(`terrain`, `terrain_debug`, `grass`, `ocean`, `particle`, `wooze_standard`,
`wooze_skinned`, `skinned`, `sprite2d`), and `Present` names the optional
ones. `FrameInputs` (`scene_renderer/frame.rs:46`) has 16 fields. Eight of
them belong to one feature: `grass_time`, `grass_wooze`, `grass_benders`
(grass); `contact_velocities`, `ocean_tint` (ocean); `particles`;
`shallow_wooze` (wooze); `style_field` (stylize). (`look_time` holds the
ocean, the sky and the post chain at once, so it is the core's.) A
capture's `FrameInputsState` (`frame_replay.rs:403`) mirrors them, so the
capture format names every feature too.

**The bind group budget is four** (wgpu 30). The scene's shared layouts
(`SceneLayouts`, `pipeline.rs:442`) take three: transform 0, material 1,
lights 2 (with the shadow maps and the material sampler). Group 3 is each
kind's own: bones (skinned, woozy skinned), grass instances, the ocean's
grab. Particles bind their own 0 to 2 and rebind the lights after their
layer. Grass binds its own group 0 and a dummy group 2 in the shadow pass.

**Hosts call features by name.** The player, the viewer and `flint render`
call `load_terrain*`, `set_terrain_entity`, `set_water_body*`,
`load_grass`, `set_grass_*`, `update_particles`, `set_panels` and the bone
writers on `SceneRenderer`. flint-package already has a kernel point for
particles (`crates/flint-package/src/particles.rs`: a `Particles` struct of
makers over flint-render's `ParticleSource` trait, inserted as a point on both
the player's `Registry` and the CLI's `Points`), which is the shape a render
half's registration can take.

Two constraints come from earlier records. ADR 0118 decision 3 refused a
render graph, and Chris confirmed that on 2026-11-10. And one submission a
frame (#139) holds for everything but comic panels, whose views submit one
encoder each by design (ADR 0120).

## Decision

### 1. One trait, `RenderFeature`, in flint-render; a package registers a maker

```rust
// flint_render::feature
pub trait RenderFeature: Send {
    /// The package's name: the capture section's key, the F4 section's title.
    fn name(&self) -> &'static str;
    /// Its draw kinds and their answers (section 3). Read once, at `add_feature`.
    fn kinds(&self) -> &'static [KindAnswers];
    /// Where in the frame it records (section 2). Read once.
    fn places(&self) -> &'static [Place];

    /// Every pipeline it bakes the sample count into (section 5). Called by
    /// `ScenePipelines::build`, at construction and at every `set_msaa`.
    fn build_pipelines(&mut self, cx: &PipelineCx);
    /// What it keeps per view at the view's size (section 13): made for each
    /// comic panel and swapped with the view.
    fn new_view(&self, cx: &ViewCx) -> Box<dyn Any + Send>;

    /// A scene's load: read its components, build what it draws.
    fn bind_scene(&mut self, cx: &mut BindCx, world: &FlintWorld);
    /// The frame's input (section 6) and the world, into its draw items.
    fn prepare(&mut self, cx: &mut PrepareCx, world: &FlintWorld, input: &FeatureInputs);
    /// Record at one of its places, into the caller's encoder or pass.
    fn record(&mut self, place: Place, cx: &mut RecordCx);
    /// Draw its items of one kind in a pass that answered `Own` for them.
    fn draw_items(&self, pass: PassKind, pass_cx: &mut PassCx, items: &[&FeatureDraw]);
    /// After the frame's submit: read-backs (grass's blade count).
    fn submitted(&mut self, cx: &SubmittedCx);

    /// Its capture section (section 9), and putting one back.
    fn capture(&self, cx: &mut CaptureCx) -> Option<Section>;
    fn restore(&mut self, cx: &mut RestoreCx, section: &Section);
    /// Its knobs: quality keys and F4 rows (section 10).
    fn knobs(&self) -> &'static [Knob];
    fn knob_mut(&mut self, key: &str) -> Option<KnobMut<'_>>;
}
```

The method names are a sketch; #1736 settles them. What is decided is the
shape. Every method is required: none has a default body, so a feature
that doesn't draw at a place still says so, as ADR 0118's selectors still
say `None` for a kind that doesn't cast.

A package registers a **maker**, never an instance:
`registry.render_feature(fn(&FeatureCx) -> Box<dyn RenderFeature>)` on the
player's `Registry`, and the same on the CLI's `Points`, as
`flint_package::particles` does today. A renderer gets its features before
its first pipeline is built:
`SceneRenderer::new(.., features: Vec<Box<dyn RenderFeature>>)` (and
`new_headless`), in the launcher's package order. A host reaches one by
type: `renderer.feature::<OceanFeature>()` and `feature_mut`, which the
package's own player and CLI parts use. No host and no kernel crate names
the type.

### 2. The frame's fixed places

A feature records only at places the core's frame order already has. The
list is closed, and each place is where today's code for that feature
already runs. A feature names its places; it declares no inputs, outputs
or order (ADR 0118 decision 3).

```rust
pub enum Place {
    /// On the encoder, before the shadow pass: compute the shadows and the
    /// scene read (grass's scatter).
    BeforeShadows,
    /// Inside each shadow layer's pass, after the casters: its own casters
    /// (grass's blades in the near cascades).
    InShadows,
    /// Inside the scene pass, at a band (below).
    Scene(Band),
    /// After the scene pass and its tap, before the fog veil and the style
    /// passes.
    AfterScene,
    /// In the post chain: after the HDR styles, before SSAO and bloom; or
    /// after the composite, before FXAA (the two places stylize uses, section 15).
    Post(PostPlace),
    /// After the post chain and the depth upscale, over the frame, where
    /// world lines draw.
    OverFrame,
}

pub enum Band {
    /// The scene pass's first band, before opaque meshes (nothing of the
    /// core's draws before it). Terrain's chunks (rank 10), then grass (rank 20).
    Ground(u8),
    /// The ocean phase. A feature here may ask for the refraction grab
    /// (`KindAnswers::grab`), which splits the scene pass as today.
    Water(u8),
    /// After the opaque static meshes, before billboards. Skinned meshes.
    Opaque(u8),
    /// After billboards and the grid, before the blended static meshes.
    /// 2D sprites (#1665).
    Sprites(u8),
    /// After the blended static meshes, each kind sorted on its own.
    /// Blended skinned (rank 10), echoes (20), particles (30).
    Blended(u8),
}
```

The rank inside a band is a number the feature declares, so the order
doesn't depend on the launcher's alphabetical package list. Today's order
is the ranks above, and a test holds that no two registered kinds share a
band and rank. At each band the core draws its own items, then calls each
feature placed there in rank order: one call per feature per band per
pass, with that feature's items for the band (possibly none, for grass and
the ocean, which draw no items).

The core keeps the frame's own machinery: `RenderPhase` and the grab split,
the fog veil's split, the MSAA depth resolves, the post chain and its
targets, `encode_again_to` and the panels' loop.

### 3. Draw kinds: one `Draw::Feature` variant, and a table of answers per kind

`Draw` keeps `Static` and `Billboard`, the kernel's own kinds, and gains one
variant:

```rust
pub(super) enum Draw {
    Static(DrawCall),
    Billboard(BillboardDrawCall),
    /// A feature's draw. What every pass does with it is its kind's answers.
    Feature(FeatureDraw),
}

pub struct FeatureDraw {
    pub feature: FeatureId,   // index into the renderer's features
    pub kind: KindId,         // index into that feature's `kinds()`
    pub index: u32,           // the feature's own draw n, as Terrain(n) and Particles(n) are now
    pub mesh: Option<MeshRef>, // for the answers that read "as a mesh"
    pub bounds: Option<Aabb>, // for the frustum cull and the style bounds
}

/// The handles a pass needs to draw geometry it doesn't own, from the bind
/// cache (`Arc`s, never buffers of its own: ADR 0118's no-allocation rule).
pub struct MeshRef {
    pub vertex: Arc<wgpu::Buffer>,
    pub index: Arc<wgpu::Buffer>,
    pub index_count: u32,
    pub transform: Arc<wgpu::BindGroup>, // group 0, the core's layout
    pub material: Option<Arc<wgpu::BindGroup>>, // group 1, for the albedo
    pub bones: Option<Arc<wgpu::BindGroup>>, // group 3, the core's skinning layout
}
```

**The answers are a table per kind, not a method per item.** Each kind is
a `KindAnswers`, a plain struct with no `Default`. A feature writes it as a
struct literal, so a new pass question (a new field) won't compile in any
feature until it is answered: the same guarantee as a match with no
wildcard.

```rust
pub struct KindAnswers {
    pub name: &'static str,     // `Draw::kind`, GPU markers, the description
    pub band: Band,             // where its items draw in the scene pass
    pub sort: Sort,             // Kept | BackToFront | Upload
    pub cull: Cull,             // Bounds (frustum on `bounds`) | Never
    pub blend: Blends,          // Opaque | Blended (the fog veil and the style veil take it)
    pub shadow: Redraw,         // None | AsMesh | AsSkinned | Own
    pub geometry: Redraw,       // the depth-matched passes: style mask, selection, style bounds
    pub albedo: bool,           // an opaque mesh the style albedo draws (needs `mesh.material`)
    pub coverage: Coverage,     // None | Own: how a blended draw is veiled (fog veil, style veil)
    pub styled: bool,           // takes its entity's style id
    pub selectable: bool,
    pub wooze: bool,            // may carry `VertexStage::Wooze` (section 4)
    pub grab: bool,             // asks for the refraction grab (Band::Water only)
    pub stats: Stat,            // which `RenderStats` counter it adds to
}
```

Every selector's `Draw::Feature(f)` arm reads
`self.features.kinds[f.feature][f.kind]`, which is a vector index and a
field read, not a virtual call. An answer of `AsMesh` or `AsSkinned` draws
`f.mesh` through the pass's own pipeline, as `mask_draw` draws a terrain
chunk now, so the pass reaches into no feature. Only `Own` calls the
feature, through `draw_items`, once for each run of its items in the pass.
For example, the fog veil calls particles once with its 30 draws, not 30
times.

**The questions describe the draw, not the pass that asks.** `geometry`
is one answer for the style mask, the selection mask and the style bounds,
because all three redraw an item's geometry depth-matched. `coverage` is
one answer for the fog veil and the style veil. So a feature answers
stylize's passes without naming stylize, and stylize can later move
without every feature answering it again (section 15).

**What each kind answers today**, the table #1736's toy and each move hold
to (✓ = yes, — = no):

| Kind | Band | Shadow | Geometry | Albedo | Coverage | Styled | Selectable | Cull | Wooze |
|---|---|---|---|---|---|---|---|---|---|
| `Static` (core) | the core's opaque and blended layers | mesh (not a wire box) | mesh | ✓ opaque, plain stage | blended ones | ✓ | ✓ | LOD, distance, frustum (not a wire box) | ✓ |
| `Billboard` (core) | the core's cutout layer | — | billboard | — | — | ✓ | ✓ | none | — |
| terrain chunk | `Ground(10)` | `AsMesh` | `AsMesh` | — | — | ✓ | ✓ | `Bounds` per pass (`chunk_in_view`) | — |
| skinned mesh | `Opaque(10)`, `Blended(10)` | `AsSkinned` (opaque, or translucent only for its soft edge) | `AsSkinned` | ✓ opaque, plain stage | blended ones; a soft-edge body writes depth and isn't veiled | ✓ | ✓ | none | ✓ |
| echo | `Blended(20)` | — | — | — | `Own` (front faces) | — | — | none | — |
| particles | `Blended(30)` | — | — | — | `Own` (both veils) | — | — | `Never` (upload order) | — |

Grass and the ocean have no kinds: they record at places (section 2), and
the core lists their draws in the description and the draw timer from a
count the feature returns (`record` reports `listed: n`). That replaces
`grass_cut` and the "also" special cases. 2D sprites are #1665's
(section 16).

**As built (#1911, Phase 4b's 4b-B): the style passes read the answers.**
After Phase 4a the payloads the context names (`self.terrain.draws`,
`pipelines.particle`, `particle_buffers`) had left with their features,
but the style passes still matched on `Draw` for the core's own kinds, and
reached `main_pipe(item).woozy()`, `pipelines.wooze_standard` and
`pipelines.billboard`'s layouts. Now one file asks and the passes read
what it answers: `scene_renderer/answers.rs`, where
`SceneRenderer::answers(item)` gives `styled`, `geometry`
(`Geometry::Mesh(MeshView)` or a billboard's `Geometry::Quad`), `bounds`,
`albedo` and `coverage` (`Covers::None`, `Covers::Mesh { mesh, soft_edge }`,
`Covers::Own`). A feature's item answers from its `KindAnswers` and
`MeshRef` alone, and `Static` and `Billboard` answer the same questions from
their draws, so the table above is now one code path for every row.
`MeshView` is the handles borrowed, plus `woozy`: the vertex stage the
scene drew it with, which replaced `MainPipe::woozy` and `masks_woozy`.
`Asking` (`asking()`, `Asking::of`) is the same without a borrow of the
renderer, for a selector inside `DrawList::cut_pass`. `mask_draw`,
`albedo_mesh`, the style veil's selector and the style bounds (moved from
render_passes.rs to style_mask.rs beside them) and the fog veil's `veils`
read nothing else. No `KindAnswers` field was added: the four answers were
there, and the core kinds needed answers, not new questions.
`scripts/package-names-check.py`'s rule 5 holds the two files
(`scene_renderer/style_mask.rs`, `fog_veil.rs`) to it: a `Draw::` variant,
a payload type, `.draw`, `.answers`, `self.pipelines` or `main_pipe` fails,
and main's two files failed it 46 times. Two answers changed to what they
always meant, with no pixel moved: the mask no longer culls an `AsMesh` item
by its bounds itself (every walk is over drawn items, which the kind's
`cull` answer culled with the same frustum), and the style bounds hold an
item only when the mask draws it. All 144 goldens' 308 outputs were
byte-identical before and after (every package on), and the kernel's with
no package.

**As built (#1933): `styled` is the kind's answer in the style veil too.**
#1911 kept one selector as it was: the style veil left out every item whose
entity had a style id, whatever its kind answered. A kind answering
`styled: false` (rig's echoes) takes no id, so on a styled entity it was
neither in the mask nor in the veil, and the styles behind it drew straight
through it. The veil now leaves out only an item that is `styled` on an
entity with an id (`in_style_veil`), so the mask and the veil split the
items between them as the answer's doc says. A styled prop's echoes now veil
its own glyphs where they hang in front of it, as anything unstyled in front
does; styling the echoes themselves would be a new answer (`geometry` and
`styled` for the echo kind), not a selector's exception. Golden
`style-veil-styled-echo` (the living package's) holds it.

### 4. Vertex stages are the core's; pipelines and draws are the features'

A depth-matched pass has to put every vertex where the scene put it, so it
needs the vertex stage the scene drew with. Today there are four: plain,
skinned, woozy and woozy skinned. Every one of them is used by every
geometry pass. So:

- **The vertex stages stay in the core, as WGSL and plain data**:
  `mesh_vertex.wgsl` (with its `//FLINT_WOOZE` drift), `skinning.wgsl`,
  `wooze_noise.wgsl`, the drift's 48 bytes in the transform arena's slot and
  the shadow slot, and `VertexStage::Wooze(ShallowWoozeUniforms)` on an item.
  So do the woozy twins of the *core's* passes (`ShadowPass::wooze`, the
  style mask's `ensure_wooze`, the veils' `WoozyPairs`, the selection
  mask's line), and the woozy main-pass pipelines of the core's `Static`
  kind. They are built on first use, so a game with no wooze pays nothing,
  as today.
- **A feature that moves vertices another way answers `Own`** in every
  pass that redraws it, or `None`.
- **GPU skinning splits on the same line.** The bone layout (group 3,
  binding 0) and `skin_transform` stay in the core, which every geometry
  pass's skinned variant needs (`MASK_VERTEX`, the shadow's skinned
  pipelines). The skinned PBR pipelines, `SkinningState` (bone buffers,
  shadow and echo palettes, part tints, `asset_bone_owner`), the skinned
  extraction and the host's bone writers go to rig (#1744).

**As built (#1744): GPU skinning, rig's three kinds.**
`flint_rig::render::RigFeature` (the crate's `render` feature, which
`player` and `cli` turn on) is three kinds at the ranks the core's skinned
layers had: `Opaque skinned` at `Opaque(10)`, `Blended skinned` at
`Blended(10)` and `Echoes` at `Blended(20)`, all three now free in
`RESERVED_RANKS`. The core keeps `skinned_vertex.wgsl` (`vs_skinned`, the
bone binding, `wgsl::SKINNED_VERTEX`), `skinning.wgsl`, the bone layout
(`SceneLayouts::bone_bind_group_layout`, `FeatureLayouts::bones`),
`MAX_BONES`, every pass's skinned variant and `GpuSkinnedMesh` in its mesh
cache. Rig composes the core's pieces in the order `wgsl_sources::SKINNED`
had them, with its `fs_skinned` / `fs_skinned_lighten` after, so its
pipelines are the ones the core built. What the seam gained, each the least
the move needed:

1. **`Redraw::AsSkinned`** (shadow, geometry, the albedo when `albedo`):
   the pass draws the item's `MeshRef` through its own skinned pipeline,
   binding `MeshRef::bones` at group 3 (`shadow_bones` in the shadow pass
   when set). A skinned caster is never culled per cascade, as before.
2. **`Coverage::AsSkinned`**: the core veils the item as a skinned mesh,
   both faces, woozy when it drifts. A blended item that is translucent only
   for its soft edge says so (`FeatureItem::soft_edge`): the fog veil leaves
   it out unless it drifts. Echoes answer `Own` and draw both veils
   themselves, front faces only, through the core's veil states.
3. **`Sort::ByOrigin`**: back to front by `MeshRef::model`'s translation,
   which is what the core's blended skinned and echo layers sorted by
   (bounds' centres would have reordered them).
4. **`KindAnswers::wooze`** and **`FeatureDraw::woozy`**: a kind whose items
   take the core's vertex stage may drift; the core marks an item at its
   push (`PrepareCx::push` returns it) from the frame's shallow wooze, writes
   the drift into its kept transform slot, and redraws it woozy in every
   pass. `WoozePipelineSet::skinned` is public so rig builds its woozy set
   over the core's `vs_skinned_wooze`.
5. **`Lines::Meshes`**, a third answer to #1740's `KindAnswers::wireframe`:
   the wireframe views (overlay and wireframe-only) hand such a kind's items
   to its feature for their posed edges through `PassKind::Wireframe`
   (`depth_first` false), every item, drawn or not, where the core drew its
   skinned edges: right after the meshes' lines in both views, so before an
   `Own` kind's in the overlay and last in the wireframe-only view. `Own`
   (terrain's) draws first there, so rig answering it would have reordered
   the lines.
6. **The model material and bind cache, lent** (`feature::mesh`,
   `PrepareCx::model_material`, `mesh_binds`, `shared_material`,
   `MeshRef::kept`): a feature that draws a model's meshes reads a
   sub-mesh's material as the core's model draws do and shares their
   transform arena and materials. The core writes a kept transform for
   each camera and the material's flags, and keeps the entries while an
   item carries them. Rig's tints and soft edges are its own, laid over.
7. **The renderer state's files and a legacy restore**: `capture` takes a
   `CaptureCx` (entity names, and `copy(file, buffer)` for GPU state read
   back with the frame into `replay/<feature>/<file>`, listed in
   `ReplayRenderer::feature_files`); `restore` takes a `RestoreCx` (device,
   queue, world, the core's meshes), `RestoreSection::Written` or `Legacy(&ReplayRenderer)`,
   and its files. Rig's section holds `skinning`, `asset_bones`,
   `part_tints`, `part_softness` and `echo_lighten` under the names the
   core's `ReplayRenderer` gave them, its palettes `replay/rig/skinning.bin`;
   a capture from before restores from those fields and `replay/skinning.bin`.
   A frame only described carries no rig section.
8. **Bones reach rig by host calls, not a frame input**: `upload_skin`
   (gated by `SceneRenderer::bones_due`, the motion hold's) and the writers
   on the feature (`feature_mut::<RigFeature>()`). Animation names no
   package: its `KindEntry::skins` is the writer rig's skeletal kind brings.
   Living and procgen reach it through `[with.rig]` parts; without rig a
   skinned model loads and draws nothing (since #1843 it isn't loaded, and
   is said once).

`GpuSkinnedMesh` stayed in the core's mesh cache, against the ticket's
scope: the skinned vertex format is the core's vertex stage, and the model
loader, the frame description's mesh names and the memory count read the
cache. Moving it is #1843.

**As built (#1843): a model-load point, and the skinned upload in rig.**
`RenderFeature` gained `models()` / `models_mut()`, each feature's
`Option<&dyn FeatureModels>` (every one but rig's answers `None`; read
once, when the set is made). `FeatureModels` is the point beside the
feature list: `load_model(&ModelCx, name, import) -> bool`, `unload_model`,
`holds_model`, `model_names`, `clear_models`, `name_meshes` (the frame
description's `<asset>#<n>` names, by vertex buffer) and `model_bytes`
(`gpu_memory`'s mesh buffers). `ModelCx` lends the device, the layouts
(the bone layout among them), each mesh's material with its textures named
as the core uploads them (`material(index)`, the skinned fallback colour
for none) and the core's kept geometry buffers (`geometry_buffer`, #961).
The model loader offers a model the core's static meshes can't draw (skins
and a mesh with joints) through `SceneRenderer::load_feature_model`, which
uploads its textures only once a feature took it, then uploads the static
meshes too, as before. The walk leaves an entity of a model a feature
holds to it (`FeatureSet::holds_model`), and `SceneRenderer::has_model`
(the static cache or a feature) is what late models, physics' colliders
and procgen ask. `remove_mesh` and `clear_model_data` ask the features too,
and `set_features` drops the static copies of the old features' models so
the next load reads them afresh. `GpuSkinnedMesh`, the upload and the
asset's shared bone buffer are `flint_rig::render::models`
(`SkinnedModels`); `upload_skin` and a replay's restore find the asset's
buffer there. **Without the rig a skinned model isn't loaded**, and is said
once by name (`model_unheld`: its file isn't read again for the next
entity). Drawing its bind pose through the static path was the other
choice; it would have been a figure frozen in its rest pose, and a model
loaded whole by one entity and expanded into nodes by the next (#624's
case), so a rig-less build now says what it can't draw instead of drawing
it wrong.

So **wooze's vertex stage stays as plain data**, and `wooze_pipeline.rs`
stays in the core with it. Its `WoozePipelineSet`s are the core's own
kinds' pipelines under the core's vertex stage. Moving them to living would
need a second seam, vertex-stage providers that every geometry pass asks,
for one client. The `shallow_wooze` component and its clocks are already
living's (flint-wooze, #1330). So #1743 shrinks to two things: the comb
(`grass_wooze`) becomes grass's `[with.living]` input (#1742), and the
reason this stays goes into `crates/flint-render/CLAUDE.md`. The names stay
too (`wooze`, `ShallowWoozeDraw` in `flint_core::field_frame`). #1746's
names check takes them as plain data, as it takes `BoilFrame`.

**As built (#1743).** Nothing moved. The reason is now beside the code:
`wooze_pipeline.rs`'s module doc and `crates/flint-render/CLAUDE.md`'s
"Wooze's vertex stage stays the core's". Its pay-nothing claim is the
existing test `a_scene_without_it_builds_none_of_it_and_one_with_it_only_what_it_uses`,
and only living's subsystem, the viewer's `living` feature and a replay
fill `FrameInputs::shallow_wooze`. The comb stays in #1742's scope, which
already lists `grass_wooze` and the `[with.living]` part.

### 5. Pipelines: built in `ScenePipelines::build`, and the bind group budget

`ScenePipelines` keeps the core's pipelines by name (`main`, `billboard`,
`sky`, `skybox`, and the woozy `Static` sets) and loses every feature's.
`ScenePipelines::build` calls `build_pipelines(&PipelineCx { device, format,
samples, layouts, .. })` on every feature, and `set_msaa` calls `build`.
That is the one path, so #735's miss can't come back: a feature can't hold
a sample-count pipeline that `set_msaa` skips, because the only place it is
told the sample count is that call. A feature builds through
`pipeline_cache::shared` under the set's `(format, samples)` key (#911),
and lazily built ones (terrain's debug views, the woozy skinned sets) are
`Option`s it rebuilds when present, as `Present` does now.
`tests/quality.rs::msaa_switches_with_every_draw_kind_on_screen` runs the
toy feature too.

**Bind groups.** A feature's pipelines that draw in a core pass, or `AsMesh`
items, use the core's layouts for **group 0** (transform, the arena's
256-byte slot) and **group 2** (lights, shadow maps, material sampler).
They own **group 1** (material or uniforms) and **group 3** (instances,
bones, a grab). Today's features already fit: terrain (0 core, 1 own,
2 core), skinned (3 bones), the ocean (1 own, 3 grab), grass (1 own,
3 instances). Two bind their own group 0, grass's view uniforms and
particles' camera uniform. Both are allowed for a kind whose `shadow` and
`geometry` are `Own` or `None`, since no core pass binds that draw's group
0. A feature that rebinds group 2 (particles) puts the lights back before
its `record` or `draw_items` returns: the band's next draw expects them.

### 6. Per-frame inputs: a feature's typed input, lent through `FrameInputs::features`

`FrameInputs` keeps the core's fields: `time`, `dt`, `look_time`,
`pixels_per_point`, `view_2d`, `world_lines`, `draw_controls`, `boil`,
`shallow_wooze` (section 4) and `style_field` (section 15). It gains one:

```rust
pub struct FrameInputs<'a> {
    // .. the core's fields
    /// Each feature's input this frame, by type. Absent: the feature is off.
    pub features: FeatureInputs<'a>,
}

pub struct FeatureInputs<'a> {
    slots: ArrayVec<(TypeId, &'a (dyn Any + Sync)), MAX_FEATURE_INPUTS>,
}
impl<'a> FeatureInputs<'a> {
    pub fn give<T: Any + Sync>(&mut self, input: &'a T);
    pub fn get<T: Any>(&self) -> Option<&'a T>;
}
```

- **The input is the package's own type, lent by reference.** It must be
  `'static` as a type (it is an `Any`), but it is borrowed for the frame,
  so it can hold the package's packed data. Particles lend a
  `ParticleFrame` they own, which replaces `Option<&[ParticleDraw<'a>]>`.
  The ocean lends `OceanInput { tint, contact_velocities }`, and grass
  lends `GrassInput { time, comb, benders }`.
- **A package fills it in the `frame_inputs` hook it already has**
  (`Subsystem::frame_inputs`, `crates/flint-package/src/subsystem.rs:111`):
  `inputs.features.give(&self.ocean_input)`. `flint render`'s stages and
  the viewer fill it through the same package parts, found from the
  package list (section 11).
- **ADR 0118's rule still holds.** A feature with no input this frame is
  off for the frame, and nothing a host forgot lingers. The map is a fixed
  array on the stack (no allocation a frame), and `give` of a type twice
  panics in debug builds.
- **A feature never takes an input by setter.** Its scene-load state
  (`set_water_body`, `load_grass`) is the package's to build at
  `bind_scene` or through `feature_mut` (section 11).

### 7. Shader modules: the core's prelude is public, and a feature composes its module at build

WGSL has no include, and `concat!` can't join another crate's constants.
So the core's shared WGSL becomes a public module of named pieces:
`flint_render::wgsl::{LIGHTS, LIGHT_BINDINGS, BRDF, SHADOWS, DIRECT_LIGHT,
LOCAL_LIGHTS, TONEMAP, PBR_SURFACE, MESH_VERTEX, SKINNING, WOOZE_NOISE,
FOG_VEIL, COVERAGE}`. A feature builds its module once, at
`build_pipelines`: `wgsl::compose(&[wgsl::LIGHTS, .., OWN_WGSL])` returns a
`String`, and `device.create_trusted_shader_module` takes it (#944). The
pipeline cache already keys by the WGSL's hash, so `FLINT_STYLE_SHADER_DIR`
and hot reload work as they do.

- **What a feature may import is that list, and nothing else.** It is the
  vertex side (section 4), the lighting (#738: written once), the PBR
  surface (#1744's skinned path reuses `pbr_surface.wgsl`'s `shade()`), and
  `COVERAGE`, the fragment stages of the fog veil and the style veil. A
  `Coverage::Own` kind draws its veils with its own vertex stage over those
  fragment stages, so what a veil pixel means stays the core's. Particles
  do this today with `fs_veil` in `particle_shader.wgsl`. That entry moves
  into `COVERAGE`, beside `fog_veil.wgsl`'s.
- **The "written once" tests reach the features.** `the_lighting_is_written_once`,
  `the_vertex_side_is_written_once` and
  `the_transform_is_the_rust_structs_in_every_module` scan `src/` of
  flint-render today. They scan every package crate with a `render`
  feature too (#1736), so a feature that pastes `struct LightUniforms` fails.
- **Every loop in a feature's WGSL must end on every input**, as #945 asks
  of the core's. Its modules are trusted code, and loop bounding is off.

**As built (#1914, Phase 4b's 4b-E): one fragment contract for the veils
and the albedo.** The veils' and the style albedo's fragment stages are the
style frame's, written once. A module answers what they ask of a fragment,
and the core's meshes and a feature answer in the same words:

- `wgsl::COVERAGE` (`coverage.wgsl`) holds the four veil stages, `fs_veil`,
  `fs_veil_light`, `fs_fog_veil` and `fs_fog_veil_light`, with the style
  veil's texel. The module that composes it names its fragment input
  `VertexOutput` (with `@builtin(position) clip_position`), composes
  `FOG_VEIL`'s texels, and answers `coverage_of(in) -> f32` (how much of
  what's behind it the fragment hides) and `light_coverage_of(in) -> f32`
  (the same, drawn so it only adds light), each in [0, 1].
- `wgsl::ALBEDO` (`albedo.wgsl`, new) holds `fs_albedo` over
  `albedo_of(in) -> vec3<f32>`.
- `pbr_surface.wgsl` keeps no stage. It answers all three questions:
  `coverage_of` is the old `veil_alpha`, `light_coverage_of` is the same (a
  mesh that adds light covers as its alpha says, which is what its fog veil
  and style veil drew), and `albedo_of` is the old `fs_albedo`'s body
  before the clamp. The core's two mesh modules (`wgsl_sources::SCENE`,
  `SKINNED`) and the rig's take `COVERAGE` and `ALBEDO` right after it.
- The particles' shader has no veil stage either. It answers
  `coverage_of` (its alpha) and `light_coverage_of` (alpha times its
  brightest channel), and its module is `FOG_VEIL`, `COVERAGE`, then its
  own. The additive style veil's entry is `fs_veil_light`, the old
  `fs_veil_additive`, named as the fog veil's light stage is.
- The fog veil's stages moved too, which the ticket didn't name. Section 7
  calls `COVERAGE` the fragment stages of both veils, and `Coverage::Own`
  is one answer for both, so one contract has to cover both. A feature that
  kept its own fog stages would still speak a second one.
- **The names check holds it** (`scripts/package-names-check.py` rule 6): a
  render feature's WGSL (every `.wgsl` under a package crate's
  `src/render/`) that declares or calls any `fn` that `coverage.wgsl`,
  `albedo.wgsl` or `fog_veil.wgsl` declare, or has `style` as a word of a
  name, fails. A listed piece that is gone fails too. The Rust side is
  `wgsl_sources::the_vertex_side_is_written_once`, which now finds each
  stage and the texel declared once, in its piece, across this crate, its
  tests' raw strings and every package crate.
- **Byte identity**: each answer is the expression the old stage held, and
  the only new operation is a clamp of a value already clamped (the style
  veil's texel over `coverage_of`), which is exact. Against main's binary
  built before the edit (RTX 4070), every golden output was byte-identical
  all-on and with no package, on Vulkan and DX12 (counts in the PR).

### 8. What a feature reads from a scene

- **Its own components**, through `world.view(id, comp::X)` (ADR 0115),
  at `bind_scene` or `prepare`. The components are in its package's
  `[provides]`: `ocean`, `ocean_contact` and `water_body` move from the
  engine manifest's `# ocean` group to the ocean package, and
  `grass_ground` from `# grass` to grass.
- **The kernel's components, read only**: `transform`, `material`,
  `visible`, `sky`, `motion_hold`, `style_mask`. The ocean reads the sky's
  colours, and the core hands them in `RecordCx` (today's `WaterFrame`)
  rather than lending the sky.
- **Its own scene table**, if it has one (`[panels]`), registered with the
  package's schemas as today.
- **No key in a kernel table.** Terrain, the ocean, grass, particles and
  skinning read no key of `[post_process]` or `[environment]` today. Panels
  carry a per-panel `post_process` table of `[post_process]` keys, but that
  is a look the core draws the panel's view with, not a key the feature
  reads for itself. The post-effect descriptors
  (`post_effects!`, flint-schema) are a compile-time list, which a package
  can't add to. A feature that wants a post key puts it in its own table
  or component. This only gets in the way of ground fog, and ground fog
  stays in the core.
- **Another package's data, through `[with.Q]`** (ADR 0137 decision 10). A
  `[with.terrain]` part of grass reads terrain's heights and splat when
  both are listed. Terrain's `bind_terrain` hands them over today
  (`load_grass` arguments). A `[with.living]` part reads the comb.

### 9. Frame captures, replays and descriptions: a section per feature

- **The description** needs nothing new. A feature records through the
  `FrameScopes` in its `RecordCx` (`scopes.begin`, `note`, `skip`,
  `tap_pass`), as the core's parts do. A target id a feature writes is
  found by `tap_texture`'s fallback, which asks each feature
  (`RecordCx::target(id)`) after the core's and `StyleTargets`'. Its draws
  are logged by the same selectors (section 3) through `main_pass_draws`.
- **A capture's inputs and renderer state get a section per feature.**
  `ReplayInputs` (`replay/inputs.json`) and `ReplayRenderer` gain
  `features: BTreeMap<String, serde_json::Value>`, keyed by package name
  and written by `RenderFeature::capture`. A feature's files go under
  `replay/<package>/` (`particles.bin` becomes
  `replay/particles/particles.bin`).
- **Today's captures still load (recommended).** `FrameInputsState`'s
  feature fields stay readable, `#[serde(default)]` and not written. A
  capture with no `features` key hands them to each feature's `restore` as
  its section (`Section::Legacy(&FrameInputsState)`), and the old
  `particles.bin` path is read when the new one is missing. The version
  number doesn't change, as ADR 0126 asks of a format that only adds. The
  legacy read goes when a version removes it.
- **A capture names a feature the build lacks**: the replay says so in its
  notes (`feature-missing: ocean`), draws without it, and `frame diff`
  reports the section as not compared.
- **Draw controls step a feature's draws** as items. `cut_pass` and
  `within` already read the selectors, and a feature's extra draws (grass
  in the scene pass) are counted from `listed`. #1737 builds this section.

**As built (#1738): particles, the first feature, and what the seam
gained for it.** `flint_particles::render::ParticlesFeature` (the crate's
`render` feature, which `player` and `cli` turn on; flint-render is now an
optional dependency, section 12) is one kind, `Particles` at
`Blended(30)`, the core's old particle rank, now free in
`RESERVED_RANKS`. Its input is the package's `ParticleFrame` (the packed
instances and a draw an emitter), which `ParticleSystem` packs into in
place and every host lends through `ParticleSource::lend`; the trait moved
from flint-render to `flint_package::particles` with the point, with
`load_textures` in place of the hosts' `load_scene_particle_textures` call.
The WGSL is `compose(&[FOG_VEIL, own])`, the bytes `wgsl!` made, and the
pipelines' states are the core's veils' (`feature::targets`), so every
golden is byte-identical. Four amendments, each the least the move needed:

1. **A feature's files** (section 9): `capture_input` takes
   `&mut InputFiles` and `restore_input` `&InputFiles`. A capture writes
   each under `replay/<feature>/` and lists the names in `inputs.json`
   (`frame.feature_files`); `frame_replay::read_feature_files` reads them
   back before `replay_inputs`. `particles.bin` is
   `replay/particles/particles.bin`, as this section planned.
2. **The legacy section is the whole `ReplayInputs`**:
   `InputSection::Legacy(&ReplayInputs)`, not `&FrameInputsState`, since a
   capture before sections kept particles' draws at `inputs.json`'s top
   level. Its files are what the manifest lists under `replay/` besides the
   core's three. `FrameInputsState::particles` and `ReplayInputs::particles`
   stay as read-only legacy (written false and empty), so a frame with no
   feature still writes the bytes it did.
3. **A draw with no mesh says its triangles** (`FeatureItem::triangles`):
   the frame's stats, which counted particle instances, count a feature
   kind's draws and triangles in `RenderStats::kinds` (where
   `particle_draws` / `particle_instances` were). This stands in for the
   `stats: Stat` answer section 3 sketched.
4. **The fog veil's `fs_fog_veil` stays in `particle_shader.wgsl`**, and
   so does the style veil's `fs_veil`, rather than moving into `COVERAGE`
   (section 7). `COVERAGE`'s `style_veil_texel` is the same clamp, but a
   changed module risks a driver's codegen moving golden pixels (#879), and
   the move's done-when is byte identity. #1914 moved them, still
   byte-identical (section 7's "As built (#1914)").

What it doesn't do yet, filed for this epic: a feature kind's scene draws
are untimed by `--draw-times` and left out of the overdraw view
(`draw_kind` skips both), which the core's particle layer had.

**As built (#1740): terrain, the first `AsMesh` kind.**
`flint_terrain::render::TerrainFeature` is one kind, `Terrain` at
`Ground(10)` (the core's old rank, freed in `RESERVED_RANKS`): an item a
chunk, `Cull::Bounds`, `shadow` and `geometry` `AsMesh` through its
`MeshRef`, styled, selectable, no input (the binder loads it through
`feature_mut`). Its WGSL composes the prelude into the bytes `wgsl!` made.
Every golden is byte-identical (134 cases), and 44 of 44 A/B images
against main's binary. Two amendments:

1. **A kind's lines** (`KindAnswers::wireframe: Lines`, `None | Own`):
   the wireframe views hand an `Own` kind its drawn items through
   `draw_items(PassKind::Wireframe { depth_first }, ..)` (terrain's chunk
   edges, #1692).
2. **The debug view in the contexts** (`PrepareCx::debug`,
   `CameraCx::debug`): terrain builds its debug views at `prepare` the
   first frame one meets it and picks them at its draw. (`debug_mode`'s
   `as_u32` is 0 for the wireframe views, so the enum is lent.)

**As built (#1741): the ocean, the first feature of places alone, and the
grab.** `flint_ocean::render::OceanFeature` (the new standard `ocean`
package, `packages/ocean/crates/flint-ocean`, its `render` feature, which
`player` turns on) has no kinds and two places: `Scene(Water(10))`
("Water", the sea then the bodies, which left `RESERVED_RANKS` and the
core's `Slot::Water`) and a new encoder place, `Place::Grab` ("Ocean Grab
Blit"). The split stays the core's, as section 14 planned; the feature
only asks. Its `prepare` calls `PrepareCx::ask_grab()` while any water
draws, and `encode_to` splits the scene pass when one asked, the HDR
chain draws and the view is shaded: pass A, MSAA's depth resolved, then
each feature's new `RenderFeature::grab(&self, &mut EncodeCx)` with the
scene's HDR colour and single-sample depth (`EncodeCx::size` is new),
then pass B. `grab` borrows shared because the scene pass's closure holds
the frame's targets while it records; what the grab needs at the view's
size it makes at `camera`, which runs first, so `CameraCx` gained
`device`, `size`, `grab` (whether it runs), `time` (the look clock, which
`PrepareCx::time` carries too, for the hulls' differenced motion), `near`
/ `far` and the sky's colours (`SkyColours`, `sky_active`): the
`WaterFrame` section 8 said `RecordCx` would carry. Its `OceanGrab` is its
`new_view`, so a comic panel has its own. Three amendments:

1. **`draws_at(place) -> bool`** (required): whether an in-pass place
   draws this frame. The core opens its debug group only then, and the
   description lists the place's label in its pass's `also` only then, as
   it listed "Water" only while water drew.
2. **`targets() -> Vec<(&'static str, wgpu::Texture)>`** (required): the
   textures a feature writes, by target id. `frame_targets` lists them,
   `tap_texture` finds them after the core's own, and `gpu_memory` counts
   them with the scene targets (the grab copies, `ocean_grab_color` /
   `ocean_grab_depth`, keep their ids).
3. **Its input is two types.** `flint_ocean::OceanInput { tint,
   contact_velocities }` (what `FrameInputs::ocean_tint` and
   `contact_velocities` were) is lent by the package's subsystem, which
   fills the velocities from physics in its `[with.physics]` part (physics
   gathered them before, by the ocean's component name). The deprecated
   render mode's tint (`set_render_mode` 2 and 5) is the kernel's own
   type lent beside it: a host lends `RenderModeShim::shown()`'s
   `RenderMode` and the feature maps it (`OceanTint::of_render_mode`), so
   no kernel crate names `OceanTint`. The `ocean` section of a capture
   holds the tint drawn and the velocities by name; a capture from before
   is read from `FrameInputsState::ocean_tint` / `contact_velocities`,
   which stay as read-only legacy fields, written empty.

The WGSL is `compose(&[LIGHTS, LIGHT_BINDINGS, BRDF, SHADOWS,
LOCAL_LIGHTS, TONEMAP, MESH_VERTEX, own])`, the bytes the core's `wgsl!`
made, and the uniforms are filled field for field as `WaterRenderer` did,
so every frame with water is byte-identical (Float's stills and playtest
and the examples' four water scenes against a main binary). What it
doesn't do: the overdraw view no longer draws the water's depth (a
feature's places aren't in it, as #1817 says of its kinds), and the Ocean
Debug panel stays debug-hud's, over flint-geometry's wave model, since a
`ScenePanels` maker isn't handed the scene's path its Save writes to.
The waves (`flint_geometry::ocean`) and a water body's mesh
(`flint_geometry::water_body`, re-exported by flint-player for a release)
stay plain data in flint-geometry.
**As built (#1742): grass, the first feature of places and no kind.**
`flint_grass::render::GrassFeature` (the new standard package `grass`,
`packages/grass`) records at `BeforeShadows` (the compute), `InShadows`
and `Scene(Ground(20))` (the core's old rank, freed), all labelled
`Grass`, and reads its `grass_ground` at `bind_scene`. Every golden is
byte-identical (135 cases, the one drift `terrain-forest`'s on main's
binary too), and 35 of 35 A/B images against main's binary (terrain
grass, its shadows near and none, MSAA 4, every debug view, ASCII and
pencil, a grass ground, woozy grass at five `--time` moments, the grove).
The kernel's eleven stylize cases whose scenes have a `grass_ground` moved
to `packages/grass/goldens/`. What the move needed:

1. **A place says whether it records** (`records(place) -> Records`:
   `Yes`, `Once(why)`, `Idle(why)`): an idle encoder place is the
   description's skip with its reason and opens no timer scope, an idle
   in-pass place no debug group; `Once` is a pass knob's refusal
   (`ADDS_INTO_ITS_TARGET`). The ocean's `draws_at` (#1741) is this
   question for in-pass places.
2. **Which shadow layers an `InShadows` draw reaches**
   (`casts_into(layer, from)`, `from` where a sun cascade begins), asked
   once a layer, so the layer's `also` is what drew; `PassCx::queue` there
   for the view the feature writes.
3. **A scene place's listed draw**, through the sprites' `listed(place,
   list)` (#1665, which landed first; this branch had built a one-draw
   `Option<Listed>` and merged onto it): one `Grass` draw of its tufts,
   none while it draws none, its scene draw skipped at a
   `PassCx::listed_limit` of 0 and wrapped in `PassCx::timed`. The stats'
   row gained `KindStats::instances`, where `grass_instances` was.
4. **The camera at encoder places** (`EncodeCx::camera`, `size`,
   `sun_shadows`): the compute scatters for the view before the shadows,
   culled past the sun's reach.
5. **The hosts' clock hold stays the core's**, renamed `sway_time`
   (`PrepareCx::sway_time`): a still's rest and a sequence's clock are
   kernel hosts', which can't lend a package's type. `GrassInput { time,
   comb, benders }` holds woozy grass's clock and the comb (from living's
   `ViewerBeat`, read by the `[with.living]` part, so living names no
   grass) and the player's camera as the bender.
6. **What grows on the ground** (`Registry::ground_grower`, run after
   every scene binder with the ground they made): the `[with.terrain]`
   part grows a terrain's grass on the `SceneGround` (heights, size, splat
   weights) rather than in terrain's binder, so neither package's binder
   runs before the other's. `BoundScene` is empty.

`GrassConfig` stays flint-geometry's plain data: a terrain's recipe and
component carry the `grass.*` keys and terrain must read them without
requiring grass. The grass panel is the package's, at `ScenePanels`, and
`PanelCtx::scene_path` is its commit's file.

### 10. Quality keys, F4 rows and GPU timer scopes

- **Knobs are descriptors**, as the post effects are (#741):
  `Knob { key, label, kind: Bool | F32 | U32 | Rgb, default, range, quality: bool, help }`,
  read and written through `knob_mut`. One list serves two places.
  - **Quality keys:** a knob with `quality: true` is a key of
    `--quality`, `?quality=`, `dev_profile.toml`'s `[quality]` and scripts'
    `set_quality` / `get_quality`, spelled `<package>.<key>`
    (`grass.density=0.5`). `QualitySettings` (flint-core) gains
    `features: BTreeMap<String, QualityValue>`. An unknown key is refused,
    with the feature keys listed. No feature has a quality key today, so
    nothing is renamed.
  - **F4 rows:** the render panel (`flint-widgets/src/render_panel.rs`)
    draws a section per feature from its knobs, the way it draws the post
    effects' rows. flint-render stays free of egui. A feature's debug
    *panel* (the ocean's and grass's debug panels in debug-hud) is a
    debug-hud panel registered by the package (#1559's point), reaching the
    feature through `feature_mut`.
- **GPU timer scopes** open through `scopes.begin` / `scopes.run` with the
  feature's labels, so F2, RenderDoc's groups, pass knobs (`--skip-pass`,
  `--repeat-pass`, with `times_refusing` for grass's
  `ADDS_INTO_ITS_TARGET`) and the description stay one list (ADR 0108,
  #1083, #1317). `GpuTimer` has 32 scopes a frame (`MAX_SCOPES`), shared,
  so #1736 adds a test that the frame with every feature and every built-in
  style on fits. A label must be unique, and the test checks that too.

### 11. Hosts compose features from the package list

The player, `flint edit` (the viewer), `flint render`, `flint capture`, the
model and procgen previewers, and a replay build their renderer from the
makers the launcher's packages registered (ADR 0137 section 5). They name
no feature. Each host's per-feature calls today become the package's own
code. Here is each one and where it goes:

| Today's host call | Becomes |
|---|---|
| `bind_terrain` after `bind_scene` (player, viewer, `flint render`) | terrain's `RenderFeature::bind_scene`; the `LoadedTerrain` the player needs (heights for its collider) is published as now, by the package's player part |
| `set_water_body*`, `remove_water_body`, `clear_water_bodies` (player extension) | the ocean package's script module and player part, through `feature_mut::<OceanFeature>()` |
| `load_grass`, `set_grass_*`, `unload_grass` | grass's `bind_scene` and its `[with.terrain]` part |
| `update_particles`, `load_scene_particle_textures` | particles' input and `bind_scene` |
| `set_panels`, `set_panel_layout`, `encode_frame_to` | panels' view composer (section 13) |
| bone writers, `set_motion_time` stamps | rig's player part, through `feature_mut`; `set_motion_time` stays the core's (motion holds are the core's) |

A host with no makers draws the kernel's frame. That is the kernel build's
golden run (#1745) and #1746's gate.

### 12. Where a render half lives: a `render` Cargo feature on the package's crate

As `flint-terrain` has done since #1623: `render = ["dep:flint-render",
"dep:wgpu", "dep:tracing"]`, and the package's `player` and `cli` features turn it on.
Physics, scripts, procgen and the headless CLI (`--no-default-features`)
read a package's components and data without linking wgpu. flint-particles
depends on flint-render unconditionally today (its `Cargo.toml`), so #1738
makes that dependency optional. #1624's dependency rule needs nothing new:
a render half is the package's own crate.

### 13. Panels, and size-keyed state per view

Comic panels aren't a place in the frame. `encode_frame_to` runs the whole
`encode_to` once per panel, with the panel's camera and look, swapping a
`ViewSlot` of size-keyed state and submitting each panel but the last
(ADR 0120). So panels become a **view composer**:
`registry.view_composer(make)` registers at most one. `encode_frame_to`
asks it for the views, draws each through `encode_to`, and hands it the
page at `OverFrame`. With none registered there is one view, which is what
a whole-frame panel draws already, byte for byte.

A feature's own size-keyed state rides in the `ViewSlot`. Each feature's
`new_view` makes its part, and the core swaps the whole slot. The ocean's
`OceanGrab` is the case today (it is in `ViewSlot`), and ADR 0120's rule
("a new size-keyed field goes in `ViewSlot`") becomes the same rule for a
feature.

**As built (#1739).** `flint_render::view_composer::ViewComposer` has six
required methods: `name`, `page_pass` (the page's pass in a description,
`Panels`), `bind_scene` (the scene's top-level tables and a `Looks`, the
scene's `[post_process]` a view's look is laid over), `lay_out` (how many
views this frame; 0 is the one view), `view(i)` (name, size, camera, its
own resolved look) and `picture` / `compose` (what the page reads of each
picture, made once with it, and the page itself over the frame). A host
hands it to `RendererConfig::composer`, made from
`Registry::view_composer` through `RenderFeatures::composer`, and calls
`SceneRenderer::bind_scene_views(tables, scene, base)` where it used to
call `set_panels`; a package edits it with
`edit_views::<T, _>(|composer, looks| ..)`, which is how the panels
package's subsystem takes its script module's commands. The core keeps
the drawing (`scene_renderer/views.rs`: the `ViewSlot`s, the kept views by
name, the submissions, the description and the page's tap). The panels
crate has no `render` feature, unlike section 12's rule: nothing reads a
`[panels]` table without drawing it (`flint check` reads the schema), so
flint-render is a plain dependency. A whole-frame panel still draws the
frame byte for byte, and with no composer every golden is byte-identical.

### 14. The package map, and every feature walked through the seam

| Package | Takes | Tier |
|---|---|---|
| `particles` | `particle_pipeline.rs`, `particle_shader.wgsl`, the upload (`scene_renderer/particles.rs`, `particle_buffers`, `particle_draws`), the particles kind | standard, exists |
| `terrain` | `terrain_pipeline.rs`, `terrain_shader.wgsl`, `TerrainRenderer`, `TerrainDebugPipelines`, the chunk kind | standard, exists |
| `rig` | `skinned_pipeline.rs`, `skinned_shader.wgsl`, `skinned_wire_shader.wgsl`, `SkinningState`, `GpuSkinnedMesh`, the skinned and echo kinds | standard, exists |
| `living` | nothing of the renderer's (section 4); the comb becomes grass's `[with.living]` input; echoes are filled through rig's input by a `[with.rig]` part | standard, exists |
| `ocean` (new) | `ocean_pipeline.rs`, `ocean_shader.wgsl`, `grab_blit_shader.wgsl`, `water_body.rs`, `WaterRenderer`, `OceanGrab`; `ocean`, `ocean_contact`, `water_body`; the `ocean` script module | standard |
| `grass` (new) | `grass_pipeline.rs`, both grass WGSL files, `GrassRenderer`, `grass_ground.rs`, `GrassConfig`; `grass_ground`; `[with.terrain]`, `[with.living]` | standard |
| `panels` (new) | `panels.rs`, `scene_renderer/panels.rs`, `PanelCompositor`, the `panels` table and script module | standard |
| `sprite` (#1665) | `sprite2d_pipeline.rs`, `sprite2d_shader.wgsl`, the `Sprites` band; `sprite`, `parallax`, `screen_anchor`, `ui_fill`, `ui_text`; the `sprite` and `screen_ui` script modules (as built, section 16) | standard, exists |
| *kernel* | `Static`, `Billboard`, the sky, skybox, lights, shadows, MSAA, the vertex stages, ground fog and the fog veil, the post chain, the style frame (section 15), world lines, the grid, the selection outline | |

Ground fog and its veil stay in the core's post chain. They pull no
dependency, and the fog veil is the reader of every kind's `coverage`
answer.

**Each feature through the seam:**

| Feature | Places | Draw kinds | Input (section 6) | Shaders it composes | Capture section | Gap, and its ticket |
|---|---|---|---|---|---|---|
| particles | `Scene(Blended(30))` | particles: coverage `Own`, cull `Never`, sort `Upload` | `ParticleFrame` (today `FrameInputs::particles`) | `FOG_VEIL`, `COVERAGE` + its own | `particles`: the draws (`ParticlesState`) and `particles.bin` | Its loose `SceneRenderer` fields and the unconditional flint-render dependency (#1738). It rebinds group 2 (section 5) |
| terrain | `Scene(Ground(10))` | chunk: shadow, geometry `AsMesh`; `Bounds` | none | `LIGHTS`..`MESH_VERTEX` (today's `TERRAIN`) | none (the scene binds it) | `set_terrain_entity` becomes the chunk items' `entity`; its debug views read the core's `debug_mode` from `PrepareCx` (#1740) |
| ocean, water bodies | `Scene(Water(10))` and `Grab` (as built, #1741: section 9) | none | `OceanInput { tint, contact_velocities }`, and the render mode's `RenderMode` | today's `OCEAN` (with `LOCAL_LIGHTS`) | `ocean`: tint, contact velocities by name | The grab splits the core's pass, so the split stays the core's and the feature only asks (`PrepareCx::ask_grab`). `OceanGrab` per view (section 13). The sky's colours come in `CameraCx` (#1741) |
| grass | `BeforeShadows`, `InShadows`, `Scene(Ground(20))`, and `submitted` | none; `listed: 1` | `GrassInput { time, comb, benders }` | today's `GRASS` (with `WOOZE_NOISE`) | `grass`: time, comb, benders | It reads the cascades' binds from `ShadowPass` (in `RecordCx`), takes terrain's heights through `[with.terrain]`, and refuses repeats (#1742) |
| panels | view composer, `OverFrame` (the page) | none | none (`pixels_per_point` is the core's) | its compositor's own | none: each view is logged (`FrameLog::panels`) as today | Per-panel submissions stay (ADR 0120). The style passes' per-view state is in `ViewSlot` already (#1739) |
| wooze | none: the core's vertex stage | none | `shallow_wooze` stays a core field | the core's | `shallow_wooze` stays the core's | None: section 4 keeps it plain data (#1743, rescoped) |
| GPU skinning | `Scene(Opaque(10))`, `Scene(Blended(10))`, `Scene(Blended(20))` | skinned: shadow, geometry `AsSkinned`, albedo; echo: coverage `Own` | `RigInput` (bone palettes as plain data, after `set_motion_time`) | `SKINNING`, `PBR_SURFACE`, `LIGHTS`.. | `rig`: today's `ReplayRenderer.skinning`, `asset_bones`, `part_tints`, `part_softness`, `echo_lighten` | Echoes are living's draws on rig's pipeline, so living's `[with.rig]` part fills the echo bones (#1744). The CPU bone copies the style scissor reads are lent to the core (`MeshRef` bounds) |
| sprites | `Scene(Sprites(10))` | none (batches); `listed: n` | none | its own | none | #1665. 2D layering for #1625 (section 16) |
| ground fog (stays) | the core's post chain | — | — | — | — | none |

### 15. Stylize walked through the seam, and Phase 4b's tickets

Stylize is about 45,000 lines: 31,140 of Rust and 54 WGSL files in
`stylize/`, plus `style_mask.rs`, `entity_style.rs` (991), `post_style.rs`
(447), `look.rs` (962), `look_fade.rs` (570), `palette.rs` (812) and
`render_mode.rs` (262). Outside the renderer, 58 code files name it: 22 in
flint-player, 22 in flint-cli, 8 in flint-script, 4 in flint-debug-ui,
4 in flint-widgets, 3 in flint-viewer, 3 in flint-package, and one each in
flint-rig, flint-particles, flint-asset-gen, flint-scene and flint-core.

**What it does in the frame:**

| Part | Where | The seam's place |
|---|---|---|
| Builds styles, sets the tear and the field, `ensure_style_resources` | frame start (`frame.rs:442-452`) | none: frame start is the core's |
| Resolves style ids per entity (`StyleMaskState::resolve`) | extraction (`mod.rs:1354`) | `prepare` |
| Style mask, its veil, the albedo | after the scene, the overdraw and the fog veil (`frame.rs:971-1016`) | `AfterScene` |
| Style bounds, shared edges, HDR stage | post chain, before SSAO, volumetric and bloom (`render_passes.rs:2095-2195`) | `Post(AfterHdr)` |
| Display stage | after the composite, before FXAA (`render_passes.rs:2437-2483`) | `Post(AfterComposite)` |
| Blend, tear, reveal, fade, ownership | inside each style's scope | inside its places |

**What doesn't fit a feature that only records at places:**

- **It asks every draw.** The mask, albedo, veil and bounds read every kind
  (the `geometry`, `albedo`, `coverage` and `styled` answers). Today they
  read the kinds' payloads directly (`self.terrain.draws`,
  `pipelines.particle`, `particle_buffers`, `pipelines.skinned`'s bone
  layout, `main_pipe(item).woozy()`).
- **The core's post chain runs through its targets.** `StyleTargets` is
  inside `PostProcessResources`. The composite writes into "style display
  in", FXAA's intermediate is its Final slot, bloom reads the HDR stage's
  result when a style `feeds_bloom`, and the fog veil is ignored once an
  HDR style has run. The composite shares `tear_mask.wgsl`.
- **The core holds its state.** `style_frame_serial`, `style_history_epoch`
  and `hold_local_frames` are on `SceneRenderer`. `StyleRegistry` comes
  from `SceneBinding`, and the debug config changes with it.
  (Since #1913 the serial and the epoch are `StyleSet`'s and the hold is
  `StyleMaskState`'s; ADR 0143, "As built (#1913)".)
- **Its fragment stages are in core shaders**: `fs_veil` and `fs_albedo` in
  `pbr_surface.wgsl`, `fs_veil` and `fs_veil_additive` in
  `particle_shader.wgsl`. (#1914 made them `wgsl::COVERAGE`'s and
  `wgsl::ALBEDO`'s, over each module's answers: section 7.)
- **Panels split it.** `ViewSlot` swaps `PostProcessResources` and the
  `StylePasses`, but `StyleSet` stays in `PostProcessPipeline` and its
  serial is shared across panels.
  (Since #1913 each view also trades a `ViewStyles`: its own serial and
  each style's state, through `StylePass::swap_view`.)

**What the walk-through shows:** the part of stylize every draw has to
answer is a frame-wide service, not a feature. That part is the mask, the
albedo, the veil, the bounds, `StyleTargets` and the post chain's two style
places. Call it **the style frame**. The styles themselves (ASCII, pencil,
watercolor, Kuwahara, contour, palette, the reality styles, display bloom,
blood, drunk, invert, matrix) are already values in a registry (ADR 0129)
that a game adds to (`PlayerExtension::styles`, `registry.styles`). They
read the style frame through `StyleFrame` and register their own kit
pipelines. They are the part that can leave, and they need no
`RenderFeature`: a style package registers styles. Section 3's answers are
pass-neutral for this reason. Once the styles are out, the style frame's
questions are the core's, and no feature has named stylize.

**Phase 4b's tickets** (accepted with decision 15; filed when Chris places them, #291):

| | Ticket | Depends on |
|---|---|---|
| 4b-A | ADR: the style frame stays the kernel's and the styles leave. It decides where the line falls (`StyleTargets`, the blend/tear/fade/reveal/ownership passes, looks, palettes and the glyph atlas with the frame; each built-in style with its package). It decides one style package or one per family, the fate of `entity_style.rs`'s per-style components (`ascii_style`, `pencil_style`, `watercolor_style`), and whether user styles' runtime (`stylize/custom/`, 8,877 lines) is the kernel's or a `user-styles` package. It takes a number after open PRs' | #1736 |
| 4b-B | The style passes read the answers: `mask_draw`, `albedo_mesh`, the veils and `style_bounds` read `KindAnswers` and `MeshRef`, never another kind's payload, pipeline or buffers. Goldens byte-identical | #1736, #1738 (first `Own` coverage) |
| 4b-C | The post chain owns its targets: the composite's output, FXAA's input and bloom's source become the chain's own ping-pong, which `StyleTargets` borrows; "an HDR style ran" is a flag the chain reads, not a style lookup; `tear_mask.wgsl` moves into the public prelude | 4b-A |
| 4b-D | The style frame's state leaves `SceneRenderer`: `style_frame_serial`, `style_history_epoch` and `hold_local_frames` into `StyleMaskState` / `StyleSet`; per-view history under panels checked (the serial is shared across panels today) | 4b-A |
| 4b-E | `fs_veil` and `fs_albedo` move into `wgsl::COVERAGE` and a public albedo stage, so a feature's `Own` coverage and the core's meshes use one fragment contract | 4b-B |
| 4b-F | The first style package: the smallest family (invert, blood, drunk, matrix, or the five reality styles), with its components, F4 rows (descriptor-driven `StylesEditor` stays the kernel's), goldens and book pages; the 2d template leaves it out | 4b-A, 4b-C, #1745 |
| 4b-G | Each remaining family, one per PR, largest last (ASCII, with its history export, held targets and glyph atlas use) | 4b-F |
| 4b-H | The `style` and `style_field` script modules and the `style` command stay the kernel's (they name styles through the registry, and flint-script reaches them through `StyleReader`); the gate holds that flint-render names no built-in style | 4b-G |

**As built (#1917): Phase 4b's styles are out, and held out.** ADR 0143
rewrote 4b-F to 4b-H. 4b-F was invert (#1915). 4b-G was eight more
families, a package each, ASCII last (#1916). The style frame stayed
the kernel's: the mask and its two views, the blend, fade, reveal and
tear passes, looks, palettes, the glyph atlas and user styles. 4b-H
is `scripts/package-names-check.py` rule 7. It reads the built-in
styles, looks and style components off the packages, and fails on one
named in flint-render as a word, in any kernel crate as a string, a
third style in `register_styles!`, or a look compiled into the kernel.
flint-player's `tests/style_script_no_package.rs` runs the `style` and
`style_field` modules with no style package in. ADR 0143's "As built
(#1917)" has the plants and the measurements.

### 16. #1625's 2D skinned sprites through the seam

A mesh-deform rig (ADR 0139 section 13) bends a sprite mesh by bones. In
`rig-2d`'s render half, it would be:

| Question | Answer |
|---|---|
| Package | `rig-2d`, which requires `rig` (for bone palettes, through rig's input type) and `sprite` |
| Place | the `Sprites` band. **Gap:** 2D sprites are batches sorted by `sprite.layer` inside the sprite pass, so a skinned sprite has to draw between two batches of different layers. A band rank can't do that. The `sprite` package (#1665) offers a 2D-draw point of its own, keyed by layer, which `rig-2d` registers on. The seam doesn't learn 2D layering |
| Draw kind | none of the seam's: a 2D draw on sprite's point |
| Vertex stage | the core's `SKINNING` (`skin_transform`) over a 2D vertex: position, UV, four joints and weights |
| Bind groups | 0 sprite's 2D view, 1 the sprite's texture, 3 rig's bone palette (the core's skinning layout) |
| Shadow, geometry, coverage | none. 2D sprites take no shadow, style mask or selection today. If they ever do, `AsSkinned` with a `MeshRef` works because its vertex stage is the core's |
| Input | rig's palettes, already lent for 3D skinning |
| Capture | rig's section holds the palettes; `rig-2d` has the mesh, from the scene |
| Gaps | the 2D-draw point is #1665's to add; the skeleton of bone entities is #1625's (ADR 0139 section 13) |

**As built (#1665): sprites, the first feature with no draw kind.** The
`sprite` package (`packages/sprite/crates/flint-sprite`) takes the 2D
pipeline and its WGSL (byte for byte), the batching, every read of a
`sprite` and of its 2D UI, and the `sprite` and `screen_ui` script
modules. Its components are `sprite`, `parallax`, `screen_anchor`,
`ui_fill` and `ui_text`, since the last four draw only through its pass;
the archetype `sprite` goes with them. `camera_2d` and `View2d` stay the
kernel's (the camera is the core's), as do the texture cache, the
`ui_text` fonts' glyph atlases (ASCII's too) and `BitmapFont`, whose
`layout_text` now returns plain `Glyph`s. `flipbook` requires `sprite`.
Three amendments, each a required trait method (every feature answers):

- **A feature that draws entities**: `entity_components()` and
  `entity(&mut EntityCx, world, id, matrix) -> bool`. The core's walk of
  the world hands it each entity with one of those components that it drew
  no model for, in the walk's order and with the matrix it is drawn with
  (held on twos), before the `bounds` fallback; `true` takes the entity.
  So a sprite on a model still draws the model, a sprite never gets a
  bounds box, and billboards keep the walk's order. `EntityCx` lends the
  texture cache, the 2D view and the fonts, and `billboard(&Billboard)`
  pushes the kernel's `Billboard` kind: the `sprite` component's billboard
  mode (its default) is the package's to read and the kernel's to draw, so
  the style mask, both veils and the selection outline need nothing new,
  and a project with `sprite = false` draws no billboard either. A split
  view's other side walks again with no `prepare`, so a walk is numbered
  (`EntityCx::walk`, `PrepareCx::walk`).
- **`listed(place, list) -> bool`**, the section's `listed: n`: a band
  place hands each draw it makes (`Listed { what, pipeline, instances,
  triangles }`), which the description, a replay's draw limit
  (`PassCx::listed_limit`), its draw timer (`PassCx::timed`) and the stats
  (a `RenderStats::kinds` row, where `sprite_batches` was) count; `false` is
  the pass's `also`, for grass and the ocean.
- **`PrepareCx::textures`**, the renderer's texture cache, which the
  batches bind.

The place is `Scene(Sprites(10))` with the core's old label, `2D sprites`,
so the pass knobs, F2 and RenderDoc name it as before. **The 2D-draw point
(decision 16)** is `flint_sprite::render::Layered2d`, added with
`renderer.feature_mut::<SpriteFeature>().add_layered(..)`: each frame its
`LayerDraw`s (a layer each) split the batches where they fall, and each
draws after the sprites on its layer or under it and before those over it,
with group 0 the 2D view; with none added the batches are what they were.
The overdraw view draws no band place yet, so a replay's overdraw no longer
counts the 2D batches (#1851). Every sprite scene and the kernel's
and the sprite package's goldens are byte-identical with a binary built
before the change (24 renders of the examples' sprite, billboard, 2D UI and
font scenes and the 2d template, with and without `--scripts`).

## Alternatives considered

- **A method per pass question on the trait, with no default** (the issue's
  first recommendation). It gives the same compile-time guarantee per
  question, but each selector would make a virtual call per item. That is
  the hot-loop cost the epic's risk names: the extract and pass loops walk
  every item about ten times a frame. A table read once per kind costs a
  vector index per item. Methods remain for `Own` draws, once per run.
- **One `Draw` variant per feature behind Cargo features** (`#[cfg(feature
  = "ocean")] Ocean(..)`). The kernel would name every feature, which
  #1746 forbids. And the matches would compile differently per build, so a
  kernel build could miss an arm a full build has.
- **Features declare inputs and outputs, and the core orders them.** That
  is the render graph ADR 0118 decision 3 refused. Fixed places need no
  ordering, and the ranks are numbers a test holds.
- **Wooze's vertex stage leaves with living.** That needs vertex-stage
  providers that every geometry pass asks, a second seam for one client.
  Its cost when unused is already nothing. Section 4.
- **Stylize as one `RenderFeature`.** Every kind's answers would then be
  stylize's questions under stylize's name, and a feature would name the
  package it answers. The style frame stays, and the styles leave
  (section 15).
- **Feature inputs as `Box<dyn Any>`** (owned per frame). That is an
  allocation per feature per frame, and the host's data would be copied.
  Lending a `'static` type by reference costs neither.
- **Leave the capture format as one struct and add fields per move.** The
  kernel's format would keep naming every feature, which is what #1737
  exists to stop.

## Consequences

- **Byte-identical output is the gate** for every move, as ADR 0118's steps
  were: every `flint goldens` case and the stylize suite, against
  main's binary before the phase. The ranks in section 2 are chosen to
  keep today's order, and a move that changes a pixel is a move that
  changed an order.
- **Performance is measured before #1736 lands, and after each move.** Take
  `--gpu-time` and the CPU frame phases on the woozy grove and a
  270-entity scene. Count allocations in a steady frame (they must equal
  main's) and WebGPU calls a frame on the web (`?perf=1`). A
  `Draw::Feature` arm is a table read, so the measured cost should be
  noise. If it isn't, the table is wrong, not the plan.
- **`SceneRenderer`'s public surface narrows.** The terrain, water-body,
  grass, particle, panel and bone methods leave it for the packages'
  parts, through `feature_mut`. Float, FlintKart and Kandinski have no Rust
  outside `engine/` (ADR 0118 decision 2), so only this repo's hosts
  change. The ocean's re-exports from flint-player stay for one release
  (#1741).
- **`crates/flint-render/CLAUDE.md` changes with #1736.** "A new kind of
  draw is a new `Draw` variant" becomes "a new kind is a `KindAnswers` in
  its feature". "A new scene pipeline goes in `ScenePipelines`" becomes
  "in its feature's `build_pipelines`". "A new per-frame input is a
  `FrameInputs` field" becomes "a feature's input type, or a core field
  only when every feature could read it".
- **The kernel's frame with no feature** is a real configuration from
  #1736 on: the sky, static meshes, billboards, lights and shadows, ground
  fog, the post chain and the style frame. #1745 gives it its own goldens.
- **Two seams, not one.** Sprites' 2D-draw point (#1665) and the view
  composer (section 13) sit beside the render-feature trait. Both are
  small, and each has one client in sight.

## Decisions

Each one is Chris's. The recommendation is written first. Chris accepted
all sixteen as written on 2026-11-28: decision 3 takes the table over the
issue's methods, decision 4 keeps wooze's vertex stage in the core (so
#1743 is rescoped), and decision 15 takes the style frame / styles split,
with Phase 4b's tickets as proposed in section 15.

1. **One trait, `RenderFeature`, in flint-render**, every method required,
   registered as a maker on the player's `Registry` and the CLI's `Points`,
   reached by type with `feature_mut` (section 1). Recommended as written. **Accepted.**
2. **Fixed places and banded ranks** (section 2): `BeforeShadows`,
   `InShadows`, `Scene(Band)`, `AfterScene`, `Post`, `OverFrame`; ranks the
   feature declares, which keep today's order. No render graph.
   Recommended as written. **Accepted.**
3. **Draw kinds as one `Draw::Feature` variant with a `KindAnswers` table
   per kind**, pass-neutral questions, `MeshRef` for "as a mesh", and
   `draw_items` once per run for `Own` (section 3). The issue recommended
   methods with no default; the table gives the same guarantee without a
   virtual call per item. Recommended: the table. **Accepted.**
4. **Vertex stages stay the core's** (section 4): wooze's vertex stage and
   `wooze_pipeline.rs` stay as plain data, and #1743 is rescoped to the
   comb and the CLAUDE.md note; skinning's vertex math and bone layout stay
   the core's, and its pipelines and state go to rig. The alternative is a
   vertex-stage seam for wooze. Recommended: stay. **Accepted.**
5. **Pipelines built only in `ScenePipelines::build`**, and the bind group
   rule: groups 0 and 2 the core's, 1 and 3 the feature's, its own 0 only
   for a kind no core pass redraws (section 5). Recommended as written. **Accepted.**
6. **Typed inputs lent through `FrameInputs::features`**, `'static` types by
   reference in a fixed array, filled in `Subsystem::frame_inputs`
   (section 6). Recommended as written. **Accepted.**
7. **A public WGSL prelude composed at build**, the list in section 7 and
   nothing else, with the "written once" tests scanning feature crates.
   Recommended as written. **Accepted.**
8. **Scene reads**: own components and tables, the kernel's components read
   only, no keys in a kernel table, other packages through `[with.Q]`
   (section 8). Recommended as written. **Accepted.**
9. **A section per feature in captures, with today's files loading through
   a legacy read** and no version bump (section 9). Recommended: keep
   today's files loading. **Accepted.**
10. **Knobs as descriptors** for quality keys (`<package>.<key>`) and F4
    rows; timer scopes through `FrameScopes`, with a budget test on
    `MAX_SCOPES` (section 10). Recommended as written. **Accepted.**
11. **Hosts compose from the package list and name no feature**
    (section 11). Recommended as written. **Accepted.**
12. **A render half is a `render` Cargo feature on the package's crate**
    (section 12). Recommended as written. **Accepted.**
13. **Panels as a view composer**, and features' size-keyed state per view
    through `new_view` (section 13). Recommended as written. **Accepted.**
14. **The package map** (section 14): particles, terrain and rig take their
    GPU halves; echoes go to rig as its second kind, with living's
    `[with.rig]` part filling their bones; new standard packages `ocean`,
    `grass` and `panels`; `sprite` is #1665's; ground fog and the fog veil
    stay. Recommended as written. **Accepted.**
15. **Stylize: the style frame stays the kernel's and the styles leave**,
    with Phase 4b's tickets 4b-A to 4b-H (section 15). Recommended as
    written. The alternative is stylize as one feature. **Accepted.**
16. **2D skinned sprites** on a 2D-draw point that `sprite` offers (#1665),
    with the core's skinning vertex stage (section 16). Recommended as
    written. **Accepted.**
