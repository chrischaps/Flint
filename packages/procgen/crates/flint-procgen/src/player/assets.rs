//! Procgen in the player's asset resolution (#32): **catalog > procgen > file**.
//!
//! At scene load every `model.asset`, `mesh`/`convex` `collider.model`
//! (#1768) and `material`/`sprite` `texture` name is resolved in that order. A catalog entry (`ModelLoadConfig::overrides`)
//! wins outright. A name with a matching `*.procgen.toml` (`meta.name`) is
//! generated through the [`ProcGenResolver`]'s cache and uploaded under that
//! name, *before* the file loader runs, so the file loader finds it cached
//! and leaves it alone. Anything else is the file loader's, as before.
//!
//! When procgen can't make an asset (an unregistered generator, a generator
//! error, an output the renderer can't draw) it warns and falls through to
//! the file. If there is no file either, a placeholder is uploaded under the
//! name and stays: a magenta box for a model, a 1x1 magenta texel for a
//! texture, so a missing asset is seen rather than silently absent.
//!
//! With [`ProcGenMode::Deferred`] nothing is generated at load: each asset
//! gets its placeholder at once and is queued on the resolver (Task 6.3's
//! frame-budgeted queue); [`apply_completed`] swaps the real asset in under
//! the same name as it finishes, and [`apply_failures`] falls back to the
//! file for the ones that fail.
//!
//! Everything here speaks to the renderer through [`AssetSink`], so the
//! resolution order is tested without a GPU; [`GpuSink`] is the real one.
//! (Until #1557 this was flint-player's `procgen_assets.rs`; the package's
//! maker, `maker.rs`, is what the player calls now.)

use std::collections::HashSet;
use std::path::Path;

use crate::{
    AssetKind, ChannelSemantics, CompletedAsset, FailedAsset, GeneratorOutput, ImageData,
    LivingRig, MeshData, ProcGenResolver,
};
use flint_core::components as comp;
use flint_core::project::Project;

/// Physics' component, by its name (`flint_physics::components::COLLIDER`):
/// procgen makes a `mesh` collider's triangles and links no physics (#1688).
const COLLIDER: &str = "collider";
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_package::assets::MadeMeshes;
use flint_render::model_loader::{self, ModelLoadConfig};
use flint_render::SceneRenderer;

/// When a scene's procgen assets are made: the kernel's
/// [`MakeMode`](flint_package::assets::MakeMode), the player's
/// `LaunchOptions::procgen_mode`.
pub use flint_package::assets::MakeMode as ProcGenMode;

/// The magenta of "this asset is missing or still coming", in linear RGB.
pub const PLACEHOLDER_RGBA: [f32; 4] = [0.85, 0.05, 0.7, 1.0];
/// The 1x1 placeholder texel (sRGB bytes).
pub const PLACEHOLDER_TEXEL: [u8; 4] = [255, 0, 255, 255];

/// One asset name the scene asks for, with somewhere to stand for queue priority.
#[derive(Debug, Clone, PartialEq)]
pub struct AssetRequest {
    pub name: String,
    pub kind: AssetKind,
    pub position: [f32; 3],
}

/// What became of one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Generated now (a cache miss).
    Generated,
    /// Served from the resolver's cache, no generation.
    CacheHit,
    /// Placeholder shown; queued for generation.
    Deferred,
    /// Procgen couldn't make it (the reason); the file loader takes it.
    FileFallback(String),
    /// Procgen couldn't make it (the reason) and there is no file: placeholder for good.
    Placeholder(String),
}

/// Where the resolved assets go. The player's is [`GpuSink`].
pub trait AssetSink {
    /// A mesh is already uploaded under `name` (a previous scene, say).
    fn has_mesh(&self, name: &str) -> bool;
    /// The file loader would find a file for `name`.
    fn has_file(&self, name: &str, kind: AssetKind) -> bool;
    /// When `name` has no file: the not-found text, with every path tried.
    /// `None` when there is a file, or the sink can't say where it looked.
    fn missing_file(&self, _name: &str, _kind: AssetKind) -> Option<String> {
        None
    }
    /// Upload (or replace) the mesh `name`.
    fn upload_mesh(&mut self, name: &str, mesh: &MeshData);
    /// Upload (or replace) a living lineage's skinned rest mesh as `name`.
    fn upload_living(&mut self, name: &str, rig: &LivingRig);
    /// Write one entity's own bone buffer, drawing the skinned mesh `name`.
    fn upload_bones(&mut self, entity: EntityId, name: &str, palette: &[[[f32; 4]; 4]]);
    /// Upload (or replace) the texture `name`.
    fn upload_image(&mut self, name: &str, image: &ImageData);
    /// Upload (or replace) the placeholder for `name`.
    fn upload_placeholder(&mut self, name: &str, kind: AssetKind);
    /// Drop what is under `name` and load its file instead. Returns whether it loaded.
    fn load_file(&mut self, name: &str, kind: AssetKind) -> bool;
}

/// Index the specs the scene can see into `resolver`: every
/// `*.procgen.toml` the project's one search lists (`AssetKind::Specs`:
/// `specs/` and `models/`, with their subfolders, beside the scene, in each
/// directory above it up to the project root, then in the engine), each
/// under its `[meta] name`, the nearest of a name winning.
pub fn discover_specs(resolver: &mut ProcGenResolver, project: &Project, scene_path: &str) {
    let scene_dir = Path::new(scene_path)
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    for listed in project.list(flint_core::project::AssetKind::Specs, scene_dir) {
        // The list holds one file a name, the nearest, so none overwrites
        // another. A spec that doesn't parse is skipped, as it always was.
        match crate::ProcGenSpec::from_file(&listed.path) {
            Ok(spec) => resolver.index_spec(spec),
            Err(e) => tracing::debug!(
                "procgen spec {} skipped: {e}",
                flint_core::project::shown(&listed.path)
            ),
        }
    }
}

/// The names in `world` that procgen should provide: those with a spec, not
/// in the catalog (`config.overrides`), and (for models) not already uploaded.
/// Each (name, kind) once, at the first entity that asks.
pub fn collect_requests(
    world: &FlintWorld,
    config: &ModelLoadConfig,
    resolver: &ProcGenResolver,
    sink: &dyn AssetSink,
) -> Vec<AssetRequest> {
    let ids: Vec<EntityId> = world.all_entities().iter().map(|e| e.id).collect();
    collect_requests_of(world, &ids, config, resolver, sink)
}

/// [`collect_requests`] for the entities `ids` alone: a chunk's, or a
/// script's spawns (#1107).
pub fn collect_requests_of(
    world: &FlintWorld,
    ids: &[EntityId],
    config: &ModelLoadConfig,
    resolver: &ProcGenResolver,
    sink: &dyn AssetSink,
) -> Vec<AssetRequest> {
    let mut seen: HashSet<(String, bool)> = HashSet::new();
    let mut requests = Vec::new();
    let mut want = |name: &str, kind: AssetKind, position: [f32; 3]| {
        if name.is_empty() || config.overrides.contains_key(name) || !resolver.has_spec(name) {
            return; // catalog wins; no spec is the file loader's
        }
        if kind == AssetKind::Model && sink.has_mesh(name) {
            return;
        }
        if seen.insert((name.to_string(), kind == AssetKind::Model)) {
            requests.push(AssetRequest {
                name: name.to_string(),
                kind,
                position,
            });
        }
    };

    for &id in ids {
        if world.get_components(id).is_none() {
            continue;
        }
        // Through the typed view (ADR 0115): a wrong type is reported once
        let position = world.view(id, comp::TRANSFORM).vec3("position", [0.0; 3]);
        let model = world.view(id, comp::MODEL);
        if !model.bool("runtime", false) {
            if let Some(name) = model.opt_str("asset") {
                want(name, AssetKind::Model, position);
            }
        }
        // A `mesh` or `convex` collider's own `model` (#1768): a spec only
        // a collider names is made as one a model names, for its triangles
        // (`Recording` keeps them for physics); nothing draws it
        let collider = world.view(id, COLLIDER);
        if matches!(collider.opt_str("shape"), Some("mesh" | "convex")) {
            if let Some(name) = collider.opt_str("model") {
                want(name, AssetKind::Model, position);
            }
        }
        // Each texture a field its schemas type `asset` names (#1852)
        for tex in world.asset_names(id, flint_core::project::AssetKind::Textures) {
            want(tex, AssetKind::Texture, position);
        }
    }
    requests
}

/// The names the `mesh` and `convex` colliders of `ids` take their
/// triangles from (`None`: every entity), for a scene no renderer binds
/// (#1769): each collider's `collider.model`, else its entity's
/// `model.asset` (physics' own rule, `collider_mesh_requests`), when a spec
/// makes it, the catalog doesn't name it and no triangles of it are made
/// yet. A runtime model with no `collider.model` is a game's upload, never
/// a spec's. Each name once, at the first entity that asks.
pub fn collider_requests(
    world: &FlintWorld,
    ids: Option<&[EntityId]>,
    config: &ModelLoadConfig,
    resolver: &ProcGenResolver,
    made: &flint_package::surfaces::MadeTriangles,
) -> Vec<AssetRequest> {
    let all;
    let ids = match ids {
        Some(ids) => ids,
        None => {
            all = world
                .entities_with_component(COLLIDER)
                .iter()
                .copied()
                .collect::<Vec<_>>();
            &all
        }
    };
    let mut seen: HashSet<&str> = HashSet::new();
    let mut requests = Vec::new();
    for &id in ids {
        let collider = world.view(id, COLLIDER);
        if !matches!(collider.opt_str("shape"), Some("mesh" | "convex")) {
            continue;
        }
        let model = world.view(id, comp::MODEL);
        let name = match collider.opt_str("model").filter(|m| !m.is_empty()) {
            Some(own) => own,
            None if model.bool("runtime", false) => continue,
            None => match model.opt_str("asset") {
                Some(asset) => asset,
                None => continue,
            },
        };
        if name.is_empty()
            || config.overrides.contains_key(name)
            || !resolver.has_spec(name)
            || made.get(name).is_some()
            || !seen.insert(name)
        {
            continue;
        }
        requests.push(AssetRequest {
            name: name.to_string(),
            kind: AssetKind::Model,
            position: world.view(id, comp::TRANSFORM).vec3("position", [0.0; 3]),
        });
    }
    requests
}

/// Resolve each request through procgen, falling through to the file and
/// then to a placeholder. Returns each request's outcome, in order.
pub fn resolve(
    requests: &[AssetRequest],
    resolver: &mut ProcGenResolver,
    sink: &mut dyn AssetSink,
    mode: ProcGenMode,
) -> Vec<(AssetRequest, Outcome)> {
    let mut outcomes = Vec::with_capacity(requests.len());
    for req in requests {
        // Each asset by name in a load report (#1092)
        let _span =
            flint_core::load_report::span(flint_core::load_report::Stage::MadeAssets, || {
                req.name.clone()
            });
        let outcome = resolve_one(req, resolver, sink, mode);
        log_outcome(req, &outcome);
        outcomes.push((req.clone(), outcome));
    }
    outcomes
}

fn resolve_one(
    req: &AssetRequest,
    resolver: &mut ProcGenResolver,
    sink: &mut dyn AssetSink,
    mode: ProcGenMode,
) -> Outcome {
    // A spec naming a generator that isn't registered can never succeed:
    // say so now rather than queue it.
    if let Err(reason) = resolver.check_generator(&req.name) {
        return fall_through(req, reason, sink);
    }

    let cached = resolver.is_cached(&req.name);
    if mode == ProcGenMode::Deferred && !cached {
        sink.upload_placeholder(&req.name, req.kind);
        resolver.enqueue(&req.name, req.position, req.kind);
        return Outcome::Deferred;
    }

    match resolver.generate(&req.name) {
        Ok(output) => match upload_output(&req.name, req.kind, &output, sink) {
            Ok(()) if cached => Outcome::CacheHit,
            Ok(()) => Outcome::Generated,
            Err(reason) => fall_through(req, reason, sink),
        },
        Err(e) => fall_through(req, e.to_string(), sink),
    }
}

/// Procgen gave up on `req`: the file loader takes it if it can, otherwise a
/// placeholder stays under its name.
fn fall_through(req: &AssetRequest, reason: String, sink: &mut dyn AssetSink) -> Outcome {
    if sink.has_file(&req.name, req.kind) {
        Outcome::FileFallback(reason)
    } else {
        // Both were tried: the outcome's line says why the spec gave
        // nothing, and this one where the file was looked for.
        if let Some(missing) = sink.missing_file(&req.name, req.kind) {
            tracing::warn!("{missing}\n  and before the files: its procgen spec, which failed");
        }
        sink.upload_placeholder(&req.name, req.kind);
        Outcome::Placeholder(reason)
    }
}

fn log_outcome(req: &AssetRequest, outcome: &Outcome) {
    let what = match req.kind {
        AssetKind::Model => "model",
        AssetKind::Texture => "texture",
    };
    match outcome {
        Outcome::Generated => tracing::info!("Procgen generated {what} '{}'", req.name),
        Outcome::CacheHit => tracing::info!("Procgen {what} '{}' from cache", req.name),
        Outcome::Deferred => tracing::info!("Procgen {what} '{}' queued (placeholder)", req.name),
        Outcome::FileFallback(reason) => tracing::warn!(
            "Procgen couldn't make {what} '{}' ({reason}); loading its file",
            req.name
        ),
        Outcome::Placeholder(reason) => tracing::warn!(
            "Procgen couldn't make {what} '{}' ({reason}) and there is no file; showing a placeholder",
            req.name
        ),
    }
}

/// The texture name each map of an image set goes under: the first (the
/// colour) under the spec's own name, the rest as `<name>_<map>`, which is
/// how the material path finds companion maps.
pub fn image_set_name(name: &str, index: usize, semantics: ChannelSemantics) -> String {
    if index == 0 {
        return name.to_string();
    }
    let suffix = match semantics {
        ChannelSemantics::Color => "color",
        ChannelSemantics::Normal => "normal",
        ChannelSemantics::Roughness => "roughness",
        ChannelSemantics::Metallic => "metallic",
        ChannelSemantics::Height => "height",
        ChannelSemantics::Mask => "mask",
        ChannelSemantics::Splat => "splat",
    };
    format!("{name}_{suffix}")
}

/// Upload one generator output under `name`, or say why it can't be drawn.
pub fn upload_output(
    name: &str,
    kind: AssetKind,
    output: &GeneratorOutput,
    sink: &mut dyn AssetSink,
) -> Result<(), String> {
    match (output, kind) {
        (GeneratorOutput::Mesh(mesh), AssetKind::Model) => sink.upload_mesh(name, mesh),
        (GeneratorOutput::MeshWithLods(lods), AssetKind::Model) => match lods.first() {
            Some(mesh) => sink.upload_mesh(name, mesh),
            None => return Err("it produced no LODs".into()),
        },
        // Nothing here moves its bones, so it draws as the still mesh it is:
        // a `living_prop` is what asks for the skinned path and a pose ring.
        (GeneratorOutput::SkinnedMesh(skinned), AssetKind::Model) => {
            sink.upload_mesh(name, &skinned.rest_mesh())
        }
        (GeneratorOutput::Image(image), _) => sink.upload_image(name, image),
        (GeneratorOutput::ImageSet(images), _) if !images.is_empty() => {
            for (i, image) in images.iter().enumerate() {
                sink.upload_image(&image_set_name(name, i, image.channel_semantics), image);
            }
        }
        (other, kind) => {
            return Err(format!(
                "a {} can't be drawn as a {}",
                output_label(other),
                match kind {
                    AssetKind::Model => "model",
                    AssetKind::Texture => "texture",
                }
            ))
        }
    }
    Ok(())
}

fn output_label(output: &GeneratorOutput) -> &'static str {
    match output {
        GeneratorOutput::Mesh(_) => "mesh",
        GeneratorOutput::MeshWithLods(_) => "LOD mesh",
        GeneratorOutput::Image(_) => "image",
        GeneratorOutput::ImageSet(_) => "image set",
        GeneratorOutput::SkinnedMesh(_) => "skinned mesh",
        GeneratorOutput::Sound(_) => "sound",
        #[allow(unreachable_patterns)]
        _ => "output",
    }
}

/// Swap queued assets in over their placeholders as they finish.
pub fn apply_completed(completed: &[CompletedAsset], sink: &mut dyn AssetSink) {
    for asset in completed {
        match upload_output(&asset.spec_name, asset.asset_kind, &asset.output, sink) {
            Ok(()) => tracing::info!("Procgen swapped in '{}'", asset.spec_name),
            Err(reason) => fail_queued(&asset.spec_name, asset.asset_kind, &reason, sink),
        }
    }
}

/// Queued assets that failed: load the file in place of the placeholder,
/// or keep the placeholder when there is none.
pub fn apply_failures(failures: &[FailedAsset], sink: &mut dyn AssetSink) {
    for failed in failures {
        fail_queued(&failed.spec_name, failed.asset_kind, &failed.error, sink);
    }
}

fn fail_queued(name: &str, kind: AssetKind, reason: &str, sink: &mut dyn AssetSink) {
    if sink.has_file(name, kind) && sink.load_file(name, kind) {
        tracing::warn!("Procgen couldn't make '{name}' ({reason}); loaded its file");
    } else {
        tracing::warn!("Procgen couldn't make '{name}' ({reason}); keeping the placeholder");
    }
}

// ── The renderer's sink ───────────────────────────────────────────────────

/// [`AssetSink`] over the scene renderer.
pub struct GpuSink<'a> {
    pub renderer: &'a mut SceneRenderer,
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub config: &'a ModelLoadConfig,
}

impl GpuSink<'_> {
    fn material(mat: &crate::MaterialData) -> flint_import::ImportedMaterial {
        flint_import::ImportedMaterial {
            name: mat.name.clone(),
            base_color: mat.base_color,
            metallic: mat.metallic,
            roughness: mat.roughness,
            use_vertex_color: true,
            alpha_mode: flint_import::AlphaMode::Opaque,
            alpha_cutoff: 0.5,
            ..Default::default()
        }
    }
}

impl AssetSink for GpuSink<'_> {
    fn has_mesh(&self, name: &str) -> bool {
        self.renderer.mesh_cache().contains(name)
    }

    fn has_file(&self, name: &str, kind: AssetKind) -> bool {
        match kind {
            AssetKind::Model => model_loader::resolve_model_path(self.config, name).is_ok(),
            AssetKind::Texture => model_loader::resolve_texture_path(self.config, name).is_ok(),
        }
    }

    fn missing_file(&self, name: &str, kind: AssetKind) -> Option<String> {
        match kind {
            AssetKind::Model => model_loader::resolve_model_path(self.config, name),
            AssetKind::Texture => model_loader::resolve_texture_path(self.config, name),
        }
        .err()
        .map(|missing| missing.to_string())
    }

    fn upload_mesh(&mut self, name: &str, mesh: &MeshData) {
        let default_material = crate::MaterialData::default();
        // One part per sub-mesh (one for the whole mesh when it has none),
        // all under `name`: a tree's bark and leaves draw as one model.
        let whole = [crate::SubMesh {
            index_start: 0,
            index_count: mesh.indices.len() as u32,
            material_index: 0,
        }];
        let subs: &[crate::SubMesh] = if mesh.submeshes.is_empty() {
            &whole
        } else {
            &mesh.submeshes
        };

        let mut parts = Vec::with_capacity(subs.len());
        for (i, sub) in subs.iter().enumerate() {
            let mat = mesh
                .materials
                .get(sub.material_index)
                .unwrap_or(&default_material);
            let start = sub.index_start as usize;
            let end = (start + sub.index_count as usize).min(mesh.indices.len());
            let indices = &mesh.indices[start.min(end)..end];
            if indices.is_empty() {
                continue;
            }
            // Compact the vertex range this part touches.
            let lo = *indices.iter().min().unwrap() as usize;
            let hi = *indices.iter().max().unwrap() as usize;
            let vertices: Vec<flint_render::Vertex> = mesh.vertices[lo..=hi]
                .iter()
                .map(|v| flint_render::Vertex {
                    position: v.position,
                    normal: v.normal,
                    color: mat.base_color,
                    uv: v.uv,
                })
                .collect();
            let indices: Vec<u32> = indices.iter().map(|&ix| ix - lo as u32).collect();

            let mut material = Self::material(mat);
            if let Some(normal) = &mat.normal_map {
                let tex = format!("{name}_part{i}_normal");
                self.upload_image(&tex, normal);
                material.normal_texture = Some(tex);
            }
            parts.push((vertices, indices, material));
        }
        self.renderer
            .load_procedural_mesh_parts(self.device, name, parts);
    }

    fn upload_living(&mut self, name: &str, rig: &LivingRig) {
        // A placeholder may be standing under this name.
        self.renderer.remove_mesh(name);
        // Only living props make rigs: a run without the living package
        // never asks for one.
        let import = super::import_of(name, rig);
        self.renderer
            .load_skinned_model(self.device, self.queue, name, &import);
    }

    /// A living rig's pose, to the rig package's render half (the
    /// `[with.rig]` part, #1744); without it no skinned mesh draws.
    fn upload_bones(&mut self, entity: EntityId, name: &str, palette: &[[[f32; 4]; 4]]) {
        #[cfg(feature = "rig")]
        flint_rig::render::upload_skin(
            self.renderer,
            self.device,
            self.queue,
            entity,
            name,
            palette,
        );
        #[cfg(not(feature = "rig"))]
        let _ = (entity, name, palette);
    }

    fn upload_image(&mut self, name: &str, image: &ImageData) {
        let is_normal = matches!(image.channel_semantics, ChannelSemantics::Normal);
        if let Err(e) = self.renderer.replace_texture_rgba(
            self.device,
            self.queue,
            name,
            image.width,
            image.height,
            // A terrain_v1 heightmap is 16-bit grey (#1168): drawn as grey
            &image.to_rgba8(),
            is_normal,
        ) {
            tracing::warn!("Failed to upload procgen texture '{name}': {e}");
        }
    }

    fn upload_placeholder(&mut self, name: &str, kind: AssetKind) {
        match kind {
            AssetKind::Model => {
                // A unit box standing on the entity's origin, as a model's base does.
                let mut box_mesh = flint_render::create_box_mesh(1.0, 1.0, 1.0, PLACEHOLDER_RGBA);
                for v in &mut box_mesh.vertices {
                    v.position[1] += 0.5;
                }
                let material = flint_import::ImportedMaterial {
                    name: format!("{name} (placeholder)"),
                    base_color: PLACEHOLDER_RGBA,
                    roughness: 0.6,
                    use_vertex_color: true,
                    ..Default::default()
                };
                self.renderer.load_procedural_mesh_parts(
                    self.device,
                    name,
                    vec![(box_mesh.vertices, box_mesh.indices, material)],
                );
            }
            AssetKind::Texture => {
                if let Err(e) = self.renderer.replace_texture_rgba(
                    self.device,
                    self.queue,
                    name,
                    1,
                    1,
                    &PLACEHOLDER_TEXEL,
                    false,
                ) {
                    tracing::warn!("Failed to upload placeholder texture '{name}': {e}");
                }
            }
        }
    }

    fn load_file(&mut self, name: &str, kind: AssetKind) -> bool {
        match kind {
            AssetKind::Model => {
                let Ok(path) = model_loader::resolve_model_path(self.config, name) else {
                    return false;
                };
                let _note = flint_core::frame_notes::begin(
                    flint_core::frame_notes::NoteKind::ModelLoad,
                    || flint_core::project::shown(&path),
                );
                match flint_import::import_gltf(&path) {
                    Ok(import) => {
                        self.renderer.remove_mesh(name);
                        self.renderer.mesh_cache_mut().upload_imported(
                            self.device,
                            name,
                            &import,
                            [0.7, 0.7, 0.7, 1.0],
                        );
                        true
                    }
                    Err(e) => {
                        tracing::warn!("Failed to load '{}': {e}", path.display());
                        false
                    }
                }
            }
            AssetKind::Texture => {
                let Ok(path) = model_loader::resolve_texture_path(self.config, name) else {
                    return false;
                };
                self.renderer.remove_texture(name);
                self.renderer
                    .load_texture_file(self.device, self.queue, name, &path)
                    .is_ok()
            }
        }
    }
}

/// [`AssetSink`] for a scene nothing draws (#1769): it uploads nothing, so
/// under [`Recording`] only the triangles of what a spec made are kept.
/// The file loader's search still says whether a failed spec has a file to
/// fall back to, which physics then reads for itself.
pub struct TrianglesOnly<'a> {
    pub config: &'a ModelLoadConfig,
}

impl AssetSink for TrianglesOnly<'_> {
    fn has_mesh(&self, _name: &str) -> bool {
        false
    }
    fn has_file(&self, name: &str, kind: AssetKind) -> bool {
        match kind {
            AssetKind::Model => model_loader::resolve_model_path(self.config, name).is_ok(),
            AssetKind::Texture => model_loader::resolve_texture_path(self.config, name).is_ok(),
        }
    }
    fn upload_mesh(&mut self, _name: &str, _mesh: &MeshData) {}
    fn upload_living(&mut self, _name: &str, _rig: &LivingRig) {}
    fn upload_bones(&mut self, _entity: EntityId, _name: &str, _palette: &[[[f32; 4]; 4]]) {}
    fn upload_image(&mut self, _name: &str, _image: &ImageData) {}
    fn upload_placeholder(&mut self, _name: &str, _kind: AssetKind) {}
    fn load_file(&mut self, _name: &str, _kind: AssetKind) -> bool {
        false
    }
}

/// An [`AssetSink`] that keeps the triangles of each mesh it passes on for
/// the colliders that name it (#1222), and forgets a name a placeholder or
/// a file takes: the kernel's [`MadeMeshes`].
pub struct Recording<'s> {
    pub sink: &'s mut dyn AssetSink,
    pub colliders: &'s mut dyn MadeMeshes,
}

impl AssetSink for Recording<'_> {
    fn has_mesh(&self, name: &str) -> bool {
        self.sink.has_mesh(name)
    }
    fn has_file(&self, name: &str, kind: AssetKind) -> bool {
        self.sink.has_file(name, kind)
    }
    fn missing_file(&self, name: &str, kind: AssetKind) -> Option<String> {
        self.sink.missing_file(name, kind)
    }
    fn upload_mesh(&mut self, name: &str, mesh: &MeshData) {
        let positions = mesh.vertices.iter().map(|v| v.position).collect();
        let triangles = mesh.indices.as_chunks::<3>().0.to_vec();
        self.colliders.made(name, positions, triangles);
        self.sink.upload_mesh(name, mesh);
    }
    fn upload_living(&mut self, name: &str, rig: &LivingRig) {
        self.colliders.forget(name);
        self.sink.upload_living(name, rig);
    }
    fn upload_bones(&mut self, entity: EntityId, name: &str, palette: &[[[f32; 4]; 4]]) {
        self.sink.upload_bones(entity, name, palette);
    }
    fn upload_image(&mut self, name: &str, image: &ImageData) {
        self.sink.upload_image(name, image);
    }
    fn upload_placeholder(&mut self, name: &str, kind: AssetKind) {
        if kind == AssetKind::Model {
            self.colliders.forget(name);
        }
        self.sink.upload_placeholder(name, kind);
    }
    fn load_file(&mut self, name: &str, kind: AssetKind) -> bool {
        if kind == AssetKind::Model {
            self.colliders.forget(name);
        }
        self.sink.load_file(name, kind)
    }
}

#[cfg(test)]
#[path = "assets_tests.rs"]
mod tests;
