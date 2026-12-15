//! Shared model and texture loading from ECS world
//!
//! Provides [`load_models_from_world`] and [`load_textures_from_world`] that handle
//! the full pipeline: entity scanning, path resolution, GLB import, multi-node
//! expansion, skinned mesh detection, and GPU upload. A skinned model goes to
//! the render feature that draws it (`SceneRenderer::load_feature_model`,
//! #1843: rig's), then up as static meshes too; with no such feature it is
//! said once and not loaded.
//!
//! Callers can perform skeletal animation registration and catalog pre-resolution
//! on top of the returned [`ModelLoadResult`].

use crate::SceneRenderer;
use flint_core::components as comp;
use flint_core::frame_notes::{self, NoteKind};
use flint_core::project::{AssetKind, NotFound, Project};
use flint_core::vfs;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_import::{import_gltf, ImportResult};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Metadata about a single loaded model.
pub struct LoadedModel {
    pub entity_id: EntityId,
    pub asset_name: String,
    /// The full import result — present for skinned models or models with node
    /// animations that were freshly imported (not already cached).
    pub import_result: Option<ImportResult>,
    pub is_skinned: bool,
    pub was_expanded: bool,
    /// For animated multi-node models: maps glTF node names to child entity IDs.
    /// Used by the node clip kind to write animation transforms to the correct entities.
    pub node_map: Option<HashMap<String, EntityId>>,
}

/// Result of loading all models from the world.
pub struct ModelLoadResult {
    pub models: Vec<LoadedModel>,
    /// Entity ID → asset name for entities with skinned meshes.
    pub skinned_entities: HashMap<EntityId, String>,
}

/// Where a scene's models and textures are found: the project's one asset
/// search (ADR 0114) from the scene's directory, after anything a host
/// resolved by other means.
#[derive(Clone)]
pub struct ModelLoadConfig {
    /// The project the scene belongs to. Its resolver does the file search.
    pub project: Project,
    pub scene_dir: PathBuf,
    /// Pre-resolved paths for specific asset names (e.g. from catalog lookup).
    /// Checked before the file search.
    pub overrides: HashMap<String, PathBuf>,
    /// What the host asked before the file search, for a not-found warning
    /// to name beside the paths tried: "the asset catalog", "a procgen spec
    /// of the same name".
    pub asked_first: Vec<&'static str>,
}

impl ModelLoadConfig {
    /// A config for a scene file, with no overrides, in the project found
    /// from the scene. A host that already holds the scene's [`Project`]
    /// uses [`in_project`](Self::in_project) rather than discover it again.
    pub fn from_scene_path(scene_path: &str) -> Self {
        Self::in_project(Project::for_scene(Path::new(scene_path)), scene_path)
    }

    /// A config for a scene file in `project`, with no overrides.
    pub fn in_project(project: Project, scene_path: &str) -> Self {
        let scene_dir = Path::new(scene_path)
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        Self {
            project,
            scene_dir,
            overrides: HashMap::new(),
            asked_first: Vec::new(),
        }
    }

    /// A not-found warning's text: every path tried, and what was asked
    /// before the files.
    pub fn not_found_text(&self, missing: &NotFound) -> String {
        if self.asked_first.is_empty() {
            return missing.to_string();
        }
        format!(
            "{missing}
  and before the files: {}",
            self.asked_first.join(", ")
        )
    }
}

/// Convert a quaternion [x, y, z, w] to Euler angles (degrees) in XYZ order.
pub fn quat_to_euler_xyz(q: [f32; 4]) -> [f32; 3] {
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let sinr_cosp = 2.0 * (w * x + y * z);
    let cosr_cosp = 1.0 - 2.0 * (x * x + y * y);
    let roll = sinr_cosp.atan2(cosr_cosp);
    let sinp = 2.0 * (w * y - z * x);
    let pitch = if sinp.abs() >= 1.0 {
        std::f32::consts::FRAC_PI_2.copysign(sinp)
    } else {
        sinp.asin()
    };
    let siny_cosp = 2.0 * (w * z + x * y);
    let cosy_cosp = 1.0 - 2.0 * (y * y + z * z);
    let yaw = siny_cosp.atan2(cosy_cosp);
    [roll.to_degrees(), pitch.to_degrees(), yaw.to_degrees()]
}

/// Whether a `model` component names a mesh that code uploads at runtime
/// (`runtime = true`) rather than a file on disk. For a table in hand (the
/// CLI's checks); a runtime reader asks `world.view(id, comp::MODEL)
/// .bool("runtime", false)`, which reports a wrong type.
pub fn is_runtime_model(model: &toml::Value) -> bool {
    model
        .get("runtime")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// The file for a model asset name: the catalog override, then the
/// project's search for a model (`models/<name>.glb`, then `.gltf`, beside
/// the scene and beside each directory up to the project root, then in the
/// mounted engine). The error lists every path tried.
pub fn resolve_model_path(config: &ModelLoadConfig, asset_name: &str) -> Result<PathBuf, NotFound> {
    resolve_for(config, AssetKind::Models, asset_name)
}

/// The file for a texture name: the catalog override, then the project's
/// search for a texture (each directory of the walk and its `textures/`; a
/// name with an extension as written, a bare one also as `<name>.png` and
/// `<name>_color.png`, which is how procgen textures are saved).
pub fn resolve_texture_path(config: &ModelLoadConfig, tex_name: &str) -> Result<PathBuf, NotFound> {
    resolve_for(config, AssetKind::Textures, tex_name)
}

fn resolve_for(config: &ModelLoadConfig, kind: AssetKind, name: &str) -> Result<PathBuf, NotFound> {
    if let Some(path) = config.overrides.get(name) {
        if vfs::exists(path) {
            return Ok(path.clone());
        }
    }
    config.project.resolve(kind, name, &config.scene_dir)
}

/// Create child entities preserving the glTF parent-child hierarchy.
///
/// Unlike `expand_nodes_flat()`, this stores each node's LOCAL TRS on the entity
/// (no vertex baking) and sets parent to the node's actual parent entity.
/// This allows the animation system to write to child transforms and have the
/// renderer's `get_world_matrix()` parent chain compose them correctly.
///
/// Returns a map from glTF node names to their corresponding entity IDs, used
/// by the node clip kind to route animation tracks to the right entities.
///
/// Every copy of the asset draws its nodes from one upload, cached under
/// `<asset>/<node>`: a node's mesh is uploaded only when `upload` says so
/// (the first copy of a file just read) or the cache lacks it. Uploading it
/// again for each copy replaced the cached buffers with equal ones, and
/// wgpu frees a dropped buffer only at the next poll, which no load makes,
/// so a forest of 1,000 trees ran the GPU out of memory before its first
/// frame (#1832).
#[allow(clippy::too_many_arguments)]
fn expand_nodes_animated(
    world: &mut FlintWorld,
    import_result: &ImportResult,
    root_node_indices: &[usize],
    parent_entity_id: EntityId,
    parent_entity_name: &str,
    asset_name: &str,
    upload: bool,
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
) -> HashMap<String, EntityId> {
    let mut node_map: HashMap<String, EntityId> = HashMap::new();
    // Map from ImportedNode index to spawned EntityId
    let mut index_to_entity: HashMap<usize, EntityId> = HashMap::new();

    // Walk the node tree recursively (DFS), creating entities for ALL nodes
    // (not just mesh-bearing ones) to preserve the full hierarchy.
    struct StackEntry {
        node_idx: usize,
        parent_ecs_id: EntityId,
        parent_name: String,
    }

    let mut stack: Vec<StackEntry> = root_node_indices
        .iter()
        .rev()
        .map(|&idx| StackEntry {
            node_idx: idx,
            parent_ecs_id: parent_entity_id,
            parent_name: parent_entity_name.to_string(),
        })
        .collect();

    while let Some(entry) = stack.pop() {
        let node = &import_result.nodes[entry.node_idx];
        let child_name = format!("{}__{}", entry.parent_name, node.name);

        // Spawn entity for this node
        let child_id = match world.spawn(&child_name) {
            Ok(id) => id,
            Err(e) => {
                tracing::warn!("Failed to spawn child entity '{}': {:?}", child_name, e);
                for &c in node.children.iter().rev() {
                    stack.push(StackEntry {
                        node_idx: c,
                        parent_ecs_id: entry.parent_ecs_id,
                        parent_name: child_name.clone(),
                    });
                }
                continue;
            }
        };

        // Set transform to node's LOCAL TRS (not baked)
        let transform = toml::Value::Table({
            let mut t = toml::map::Map::new();
            t.insert(
                "position".to_string(),
                toml::Value::Array(vec![
                    toml::Value::Float(node.translation[0] as f64),
                    toml::Value::Float(node.translation[1] as f64),
                    toml::Value::Float(node.translation[2] as f64),
                ]),
            );
            // Store quaternion to preserve exact rotation (avoid Euler conversion)
            t.insert(
                "rotation_quat".to_string(),
                toml::Value::Array(vec![
                    toml::Value::Float(node.rotation[0] as f64),
                    toml::Value::Float(node.rotation[1] as f64),
                    toml::Value::Float(node.rotation[2] as f64),
                    toml::Value::Float(node.rotation[3] as f64),
                ]),
            );
            t.insert(
                "scale".to_string(),
                toml::Value::Array(vec![
                    toml::Value::Float(node.scale[0] as f64),
                    toml::Value::Float(node.scale[1] as f64),
                    toml::Value::Float(node.scale[2] as f64),
                ]),
            );
            t
        });
        let _ = world.set_component(child_id, comp::TRANSFORM, transform);

        // Upload mesh without baking (bake_transform: None)
        if !node.mesh_primitive_indices.is_empty() {
            let cache_key = format!("{}/{}", asset_name, node.name);
            if upload || !renderer.mesh_cache().contains(&cache_key) {
                upload_node(
                    renderer,
                    device,
                    import_result,
                    node,
                    asset_name,
                    &cache_key,
                );
            }

            let model = toml::Value::Table({
                let mut m = toml::map::Map::new();
                m.insert("asset".to_string(), toml::Value::String(cache_key));
                m
            });
            let _ = world.set_component(child_id, comp::MODEL, model);
        }

        // Set parent to preserve hierarchy
        let _ = world.set_parent(child_id, entry.parent_ecs_id);

        // Record in maps
        node_map.insert(node.name.clone(), child_id);
        index_to_entity.insert(entry.node_idx, child_id);

        tracing::debug!(target: "load", "  Expanded node: {} (animated, local TRS)", child_name);

        // Push children for traversal
        for &c in node.children.iter().rev() {
            stack.push(StackEntry {
                node_idx: c,
                parent_ecs_id: child_id,
                parent_name: child_name.clone(),
            });
        }
    }

    node_map
}

/// Upload one node's primitives under `cache_key`, unbaked: its transform
/// lives on the entity.
fn upload_node(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    import_result: &ImportResult,
    node: &flint_import::ImportedNode,
    asset_name: &str,
    cache_key: &str,
) {
    let default_color = [0.5_f32, 0.5, 0.5, 1.0];
    renderer.mesh_cache_mut().upload_mesh_subset(
        device,
        cache_key,
        import_result,
        &node.mesh_primitive_indices,
        default_color,
        None, // No vertex baking — transforms live on the entity
    );
    // The subset clones materials straight from the import, whose
    // texture references are bare names; the textures themselves were
    // uploaded by `load_model` namespaced by asset, so patch to match
    // (otherwise a textured node draws with the default white texture).
    if let Some(meshes) = renderer.mesh_cache_mut().get_mut(cache_key) {
        for mesh in meshes.iter_mut() {
            for tex in [
                &mut mesh.material.base_color_texture,
                &mut mesh.material.normal_texture,
                &mut mesh.material.metallic_roughness_texture,
                &mut mesh.material.emissive_texture,
            ] {
                if let Some(t) = tex.take() {
                    *tex = Some(format!("{}::{}", asset_name, t));
                }
            }
        }
    }
}

/// Load all models referenced by entities in the world.
///
/// Handles path resolution, GLB import, multi-node expansion, skinned mesh
/// detection, and GPU upload. Returns metadata so callers can perform
/// skeletal animation registration on top.
///
/// Entities whose model sets `runtime = true` are skipped: their mesh is
/// uploaded by code at runtime (`SceneRenderer::load_procedural_mesh`), so
/// there's no file to find.
pub fn load_models_from_world(
    world: &mut FlintWorld,
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    config: &ModelLoadConfig,
) -> ModelLoadResult {
    flint_core::scope!("load_models");
    let ids: Vec<EntityId> = world.all_entities().iter().map(|e| e.id).collect();
    let mut imports = HashMap::new();
    let result = load_models(
        world,
        &ids,
        renderer,
        device,
        queue,
        config,
        &|_| true,
        &mut imports,
    );
    load_textures_from_world(world, renderer, device, queue, config);
    result
}

/// What a host keeps between [`load_models_of`] calls in one scene: which
/// assets expanded into nodes, and the import each expanded from, so the
/// next entity of the asset gets children of its own without its file
/// being read again (#1107). Forget it when the scene goes.
#[derive(Default)]
pub struct Expansions {
    expanded: std::collections::HashSet<String>,
    imports: HashMap<String, ImportResult>,
}

impl Expansions {
    /// The assets `loaded` expanded (a scene entry's load, say).
    pub fn remember(&mut self, loaded: &ModelLoadResult) {
        for model in loaded.models.iter().filter(|m| m.was_expanded) {
            self.expanded.insert(model.asset_name.clone());
        }
    }

    /// Forget every asset and import.
    pub fn clear(&mut self) {
        self.expanded.clear();
        self.imports.clear();
    }
}

/// Load the models and textures of the entities `ids` alone: those that
/// arrived after the scene did, from a chunk or a script's `spawn_entity`
/// (#1107). Nothing else in the world is looked at.
///
/// A model whose mesh is already in the renderer's cache is drawn from it.
/// One that expanded into nodes expands again for the new entity: from the
/// import `expansions` holds, else its file is read once more and the
/// import kept. A scene entry ([`load_models_from_world`]) reads each
/// cached file once more to see whether it expands (once a load, however
/// many entities name it, #2383); a chunk or a spawn, which may come every
/// frame, reads only what [`Expansions`] says expanded.
pub fn load_models_of(
    world: &mut FlintWorld,
    ids: &[EntityId],
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    config: &ModelLoadConfig,
    expansions: &mut Expansions,
) -> ModelLoadResult {
    flint_core::scope!("load_models_of", ids.len());
    let Expansions { expanded, imports } = expansions;
    let recheck = |asset: &str| expanded.contains(asset);
    let result = load_models(
        world, ids, renderer, device, queue, config, &recheck, imports,
    );
    expansions.remember(&result);
    load_textures_of(world, ids, renderer, device, queue, config);
    result
}

/// The asset each of `ids` names in its `model`, unless the mesh is made
/// at run time (`runtime = true`): what [`load_models_of`] would load.
/// Empty for entities with no model, which is most of what a game spawns.
pub fn model_assets_of(world: &FlintWorld, ids: &[EntityId]) -> Vec<(EntityId, String)> {
    ids.iter()
        .filter_map(|&id| {
            // Through the typed view (ADR 0115): a wrong type is reported once
            let model = world.view(id, comp::MODEL);
            (!model.bool("runtime", false))
                .then(|| model.opt_str("asset").map(|a| (id, a.to_string())))
                .flatten()
        })
        .collect()
}

/// The models of `ids`, each found, imported, expanded and uploaded. A
/// cached mesh's file is read again, to see whether it expands, only when
/// `recheck(asset)` says so, and at most once a call (#2383).
/// `expansion_cache` holds the import of each asset that expanded, by
/// name, for the next entity of it.
#[allow(clippy::too_many_arguments)]
fn load_models(
    world: &mut FlintWorld,
    ids: &[EntityId],
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    config: &ModelLoadConfig,
    recheck: &dyn Fn(&str) -> bool,
    expansion_cache: &mut HashMap<String, ImportResult>,
) -> ModelLoadResult {
    let mut result = ModelLoadResult {
        models: Vec::new(),
        skinned_entities: HashMap::new(),
    };
    // The assets whose nodes this call uploaded from a file it read: a
    // file read again for another copy (an animated model, which keeps its
    // import) draws from that upload, not from one of its own (#1832)
    let mut uploaded = std::collections::HashSet::new();
    // The assets whose file this call has read and found not to expand
    // (or found no file for): the next entity of one draws from the cache
    // with no file touched. Each copy read it again, so 81,487 scattered
    // trees of two GLBs added 18 s to a load (#2383). Per call, so a
    // reload still reads each file once, in case it changed (#331, #624)
    let mut flat = std::collections::HashSet::new();

    // Pass 1: Collect entity-model pairs (can't mutate world while iterating)
    // Also collect whether each entity has an animator component (for animated expansion)
    let entity_models: Vec<(EntityId, String, String, bool)> = model_assets_of(world, ids)
        .into_iter()
        .filter_map(|(id, asset)| {
            let name = world.get_name(id)?.to_string();
            let has_animator = world.get_component(id, comp::ANIMATOR).is_some();
            Some((id, name, asset, has_animator))
        })
        .collect();

    // Pass 2: Load and expand
    for (entity_id, entity_name, asset_name, has_animator) in &entity_models {
        // A skinned model no render feature here draws was said once, and
        // its file isn't read again (#1843)
        if renderer.model_unheld(asset_name) {
            continue;
        }
        if renderer.has_model(asset_name) {
            // If this asset was previously expanded (same load call), expand for this entity too
            if let Some(cached_import) = expansion_cache.get(asset_name.as_str()) {
                // The import was uploaded when it was read: draw from that
                let nmap = expand_nodes_animated(
                    world,
                    cached_import,
                    &cached_import.root_nodes,
                    *entity_id,
                    entity_name,
                    asset_name,
                    false,
                    renderer,
                    device,
                );
                if let Some(mut components) = world.get_components_mut(*entity_id) {
                    components.remove(comp::MODEL);
                }
                result.models.push(LoadedModel {
                    entity_id: *entity_id,
                    asset_name: asset_name.clone(),
                    import_result: None,
                    is_skinned: false,
                    was_expanded: true,
                    node_map: Some(nmap),
                });
                continue;
            }

            // Mesh cached from a previous scene/load — re-import to check
            // if this is a multi-node model that needs per-entity expansion.
            // Not for a mesh made at runtime (procgen): a file of the same
            // name must not replace it (catalog > procgen > file, #32).
            // Nor for a skinned model: the first entity to load it drew it
            // skinned, and so does every other one (below). Expanding the
            // second into nodes took its model away, so of five figures one
            // drew, in its bind pose (#624). A scene reload (`flint edit
            // --watch`) is the same case for a lone figure: the cache keeps
            // the GLB from the first load, and expanding it there made the
            // figure vanish (#331).
            // Nor for one this call already read and found flat (#2383): an
            // asset that expanded is in `expansion_cache` above, so what
            // is left of the second copy on is the cache's draw
            let file = if renderer.mesh_cache().is_procedural(asset_name)
                || renderer.feature_holds_model(asset_name)
                || !recheck(asset_name)
                || !flat.insert(asset_name.clone())
            {
                None
            } else {
                resolve_model_path(config, asset_name).ok()
            };
            if let Some(model_path) = file {
                // Read again only to see whether it expands (#1077 notes it)
                let _note = frame_notes::begin(NoteKind::ModelLoad, || {
                    format!(
                        "{} (again, to expand)",
                        flint_core::project::shown(&model_path)
                    )
                });
                if let Ok(import_result) = import_gltf(&model_path) {
                    if import_result.needs_expansion() {
                        // Read again: the file may have changed (a reload),
                        // so its first copy this call uploads it afresh
                        let nmap = expand_nodes_animated(
                            world,
                            &import_result,
                            &import_result.root_nodes,
                            *entity_id,
                            entity_name,
                            asset_name,
                            uploaded.insert(asset_name.clone()),
                            renderer,
                            device,
                        );
                        if let Some(mut components) = world.get_components_mut(*entity_id) {
                            components.remove(comp::MODEL);
                        }
                        result.models.push(LoadedModel {
                            entity_id: *entity_id,
                            asset_name: asset_name.clone(),
                            import_result: None,
                            is_skinned: false,
                            was_expanded: true,
                            node_map: Some(nmap),
                        });
                        expansion_cache.insert(asset_name.clone(), import_result);
                        continue;
                    }
                }
            }

            if renderer.feature_holds_model(asset_name) {
                result
                    .skinned_entities
                    .insert(*entity_id, asset_name.clone());
                result.models.push(LoadedModel {
                    entity_id: *entity_id,
                    asset_name: asset_name.clone(),
                    import_result: None,
                    is_skinned: true,
                    was_expanded: false,
                    node_map: None,
                });
            }
            continue;
        }

        let model_path = match resolve_model_path(config, asset_name) {
            Ok(p) => p,
            Err(missing) => {
                tracing::warn!("{}", config.not_found_text(&missing));
                continue;
            }
        };

        // Read, decoded and uploaded on this frame: a frame note (#1077),
        // timed until the entity's model is in place
        let _note = frame_notes::begin(NoteKind::ModelLoad, || {
            flint_core::project::shown(&model_path)
        });
        match import_gltf(&model_path) {
            Ok(import_result) => {
                let has_skins = !import_result.skeletons.is_empty();
                let has_skinned_meshes = import_result
                    .meshes
                    .iter()
                    .any(|m| m.joint_indices.is_some());
                let is_skinned = has_skinned_meshes && has_skins;

                let bounds_info = import_result
                    .bounds()
                    .map(|b| format!(", bounds: {}", b))
                    .unwrap_or_default();

                tracing::debug!(target: "load", kind = "model",
                    "Loaded model: {} ({} meshes, {} nodes{}{})",
                    asset_name,
                    import_result.meshes.len(),
                    import_result.nodes.len(),
                    if has_skins {
                        format!(
                            ", {} skins, {} skeletal clips",
                            import_result.skeletons.len(),
                            import_result.skeletal_clips.len()
                        )
                    } else {
                        String::new()
                    },
                    bounds_info,
                );
                if let Some(chain) =
                    flint_import::lod_chain(&import_result.nodes, &import_result.root_nodes)
                {
                    // The importer banded it (#193), unless the file did.
                    let switches: Vec<String> = chain
                        .iter()
                        .skip(1)
                        .filter_map(|&n| import_result.nodes[n].mesh_primitive_indices.first())
                        .filter_map(|&p| import_result.meshes[p].lod)
                        .map(|band| format!("{:.1}", band.near))
                        .collect();
                    tracing::debug!(target: "load",
                        "  LOD chain: {} levels, switching at {} m",
                        chain.len(),
                        switches.join(", ")
                    );
                }

                let was_expanded;
                let kept_result;
                let node_map;

                if is_skinned {
                    // A render feature's to draw (rig's, #1843); with none
                    // to take it, it was said, and nothing of it loads
                    if !renderer.load_feature_model(device, queue, asset_name, &import_result) {
                        continue;
                    }
                    renderer.load_model(device, queue, asset_name, &import_result);
                    result
                        .skinned_entities
                        .insert(*entity_id, asset_name.clone());
                    was_expanded = false;
                    kept_result = Some(import_result);
                    node_map = None;
                } else if import_result.needs_expansion() {
                    // Use the whole-model upload for any code paths that look
                    // up the asset by its base name (e.g. bounds queries).
                    renderer.load_model(device, queue, asset_name, &import_result);

                    // Always use hierarchy-preserving expansion: keep local TRS
                    // on each child entity so (a) the scene tree shows the real
                    // glTF node hierarchy, and (b) animation can write to them.
                    let has_animations = import_result.has_node_animations() && *has_animator;
                    let nmap = expand_nodes_animated(
                        world,
                        &import_result,
                        &import_result.root_nodes,
                        *entity_id,
                        entity_name,
                        asset_name,
                        uploaded.insert(asset_name.clone()),
                        renderer,
                        device,
                    );

                    if let Some(mut components) = world.get_components_mut(*entity_id) {
                        components.remove(comp::MODEL);
                    }

                    was_expanded = true;
                    if has_animations {
                        // Animated models need the import result for the node clip kind
                        // registration; also cache for subsequent entities.
                        kept_result = Some(import_result);
                    } else {
                        // Cache for subsequent entities referencing the same asset
                        expansion_cache.insert(asset_name.clone(), import_result);
                        kept_result = None;
                    }
                    node_map = Some(nmap);
                } else {
                    renderer.load_model(device, queue, asset_name, &import_result);
                    // Read this call: the next copy needn't read it again
                    flat.insert(asset_name.clone());
                    was_expanded = false;
                    kept_result = None;
                    node_map = None;
                }

                result.models.push(LoadedModel {
                    entity_id: *entity_id,
                    asset_name: asset_name.clone(),
                    import_result: kept_result,
                    is_skinned,
                    was_expanded,
                    node_map,
                });
            }
            Err(e) => {
                tracing::warn!("Failed to load model '{}': {:?}", asset_name, e);
            }
        }
    }

    result
}

/// Load the texture files and fonts the world's entities name.
pub fn load_textures_from_world(
    world: &FlintWorld,
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    config: &ModelLoadConfig,
) {
    let ids: Vec<EntityId> = world.all_entities().iter().map(|e| e.id).collect();
    load_textures_of(world, &ids, renderer, device, queue, config);
}

/// [`load_textures_from_world`] for the entities `ids` alone (#1107).
///
/// What an entity names is what its schemas say (#1852,
/// [`FlintWorld::asset_names`]): each field typed `asset` whose kinds
/// include `textures` (`material.texture`, a package's sprite) is a texture
/// found by the project's search, and each whose kinds include `fonts` (the
/// bitmap fonts: a package's `ui_text.font`) is built into a glyph atlas and
/// uploaded here, so extraction only lays text out (ADR 0113). No component
/// is named.
pub fn load_textures_of(
    world: &FlintWorld,
    ids: &[EntityId],
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    config: &ModelLoadConfig,
) {
    let mut loaded = std::collections::HashSet::new();
    let mut scope = None;

    for &id in ids {
        for font in world.asset_names(id, AssetKind::Fonts) {
            let scope = scope.get_or_insert_with(|| {
                flint_core::project::AssetScope::new(
                    config.project.clone(),
                    config.scene_dir.clone(),
                )
            });
            renderer.load_ui_font(device, queue, font, scope);
        }
        for tex_name in world.asset_names(id, AssetKind::Textures) {
            load_texture_named(tex_name, &mut loaded, renderer, device, queue, config);
        }
    }
}

/// Load the textures named `names`, each found by the project's search as
/// a `material.texture` is, with its `_normal` and
/// `_roughness` companions: what a package's own data names that no
/// component of the world does yet (a flipbook clip's sheet, #1657). A
/// name already uploaded is skipped; one not found is warned, naming every
/// path tried.
pub fn load_textures_named<'n>(
    names: impl IntoIterator<Item = &'n str>,
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    config: &ModelLoadConfig,
) {
    let mut loaded = std::collections::HashSet::new();
    for name in names {
        load_texture_named(name, &mut loaded, renderer, device, queue, config);
    }
}

/// One texture and its companions, unless `loaded` has it already.
fn load_texture_named(
    tex_name: &str,
    loaded: &mut std::collections::HashSet<String>,
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    config: &ModelLoadConfig,
) {
    if !loaded.insert(tex_name.to_string()) {
        return;
    }

    // Already uploaded (procgen made it, or an earlier load did):
    // nothing to find on disk, and nothing missing to warn about.
    if renderer
        .texture_cache()
        .is_some_and(|tc| tc.contains(tex_name))
    {
        return;
    }

    let tex_path = match resolve_texture_path(config, tex_name) {
        Ok(p) => p,
        Err(missing) => {
            tracing::warn!("{}", config.not_found_text(&missing));
            return;
        }
    };

    match renderer.load_texture_file(device, queue, tex_name, &tex_path) {
        Ok(true) => {
            tracing::debug!(target: "load", kind = "texture", "Loaded texture: {}", tex_name);
        }
        Ok(false) => {}
        Err(e) => {
            tracing::warn!("Failed to load texture '{}': {}", tex_name, e);
        }
    }

    // Try loading companion PBR maps (_normal, _roughness) alongside the color texture
    for suffix in &["_normal", "_roughness"] {
        let companion_name = format!("{}{}", tex_name, suffix);
        if loaded.contains(&companion_name) {
            continue;
        }
        if let Ok(companion_path) = resolve_texture_path(config, &companion_name) {
            loaded.insert(companion_name.clone());
            match renderer.load_texture_file(device, queue, &companion_name, &companion_path) {
                Ok(true) => {
                    tracing::debug!(target: "load", kind = "texture", "Loaded texture: {}", companion_name);
                }
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!("Failed to load texture '{}': {}", companion_name, e);
                }
            }
        }
    }
}
