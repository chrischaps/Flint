//! A scene's splines and the meshes swept along them (#750), loaded the
//! one way the player and `flint render` both use. The reading and the
//! sweep are `flint_geometry::scene_sweep`'s, with no GPU, so a headless
//! host stands on the same triangles (#1651); this uploads each mesh with
//! its material, names it in its entity's `model.asset` and hands back
//! the colliders for a host with physics.

use super::SceneRenderer;
use crate::primitives::Vertex;
use flint_core::components as comp;
use flint_core::project::Project;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_geometry::scene_sweep::{self, SceneSweep};
use flint_geometry::sweep::SweptMesh;
use flint_import::ImportedMaterial;
use std::path::Path;

pub use flint_geometry::scene_sweep::{HeldSpline, SplineCollider};

/// What [`load_scene_splines`] made.
#[derive(Default)]
pub struct LoadedSplines {
    /// Paths read and sampled.
    pub splines: usize,
    /// `spline_mesh` components swept.
    pub meshes: usize,
    /// One for each mesh (or chunk) whose `collider` is not false.
    pub colliders: Vec<SplineCollider>,
}

/// Load every `spline` of the scene and sweep every `spline_mesh` along
/// its spline, uploading the meshes to `renderer` and giving each entity
/// (or chunk) a `model.asset` naming its mesh. Files are found by the
/// project's search from the scene's folder (ADR 0114).
pub fn load_scene_splines(
    scene_path: &str,
    world: &mut FlintWorld,
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> LoadedSplines {
    load_scene_splines_holding(scene_path, world, renderer, device, queue, None)
}

/// [`load_scene_splines`], with `held`'s entity swept along the points
/// the host holds rather than its file's (the track editor's load and
/// reload, so unsaved edits stay on screen; #1441).
pub fn load_scene_splines_holding(
    scene_path: &str,
    world: &mut FlintWorld,
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    held: Option<HeldSpline>,
) -> LoadedSplines {
    let project = Project::for_scene(Path::new(scene_path));
    let swept = scene_sweep::sweep_scene_splines(scene_path, &project, world, held);
    let loaded = upload_sweep(scene_path, &project, world, renderer, device, queue, swept);
    if loaded.splines > 0 || loaded.meshes > 0 {
        tracing::info!(
            "splines: {} paths, {} meshes swept",
            loaded.splines,
            loaded.meshes
        );
    }
    loaded
}

/// Sweep again only what follows `held`'s entity, along the points the
/// host holds: the track editor's, as a point moves (#1441). Its
/// `spline_data` is stored anew and each mesh following it uploaded again
/// under its name (a chunked one's old chunks despawned first, since their
/// count may change); no file is read and nothing else is touched.
pub fn sweep_held_spline(
    scene_path: &str,
    world: &mut FlintWorld,
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    held: HeldSpline,
) -> LoadedSplines {
    let project = Project::for_scene(Path::new(scene_path));
    let swept = scene_sweep::sweep_held_spline(world, held);
    upload_sweep(scene_path, &project, world, renderer, device, queue, swept)
}

/// Upload each piece of `swept` with its mesh's material (its textures
/// found from the scene's folder) and name it in its entity's model.
fn upload_sweep(
    scene_path: &str,
    project: &Project,
    world: &mut FlintWorld,
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    swept: SceneSweep,
) -> LoadedSplines {
    let scene_dir = Path::new(scene_path)
        .parent()
        .unwrap_or_else(|| Path::new("."));
    let loaded = LoadedSplines {
        splines: swept.splines,
        meshes: swept.meshes.len(),
        colliders: swept.colliders(),
    };
    for mesh in swept.meshes {
        let name = &mesh.name;
        let mut texture = |rel: &Option<String>| {
            let rel = rel.as_deref()?;
            let file = project.file_or_beside("spline_mesh texture", rel, scene_dir);
            match renderer.load_texture_file_mipmapped(device, queue, rel, &file) {
                Ok(_) => Some(rel.to_string()),
                Err(e) => {
                    tracing::warn!("spline_mesh '{name}' texture '{rel}': {e}");
                    None
                }
            }
        };
        let base_color_texture = texture(&mesh.look.texture);
        let normal_texture = texture(&mesh.look.normal_texture);
        for part in &mesh.parts {
            let material = ImportedMaterial {
                name: part.name.clone(),
                base_color: mesh.look.color,
                metallic: mesh.look.metallic,
                roughness: mesh.look.roughness,
                base_color_texture: base_color_texture.clone(),
                normal_texture: normal_texture.clone(),
                metallic_roughness_texture: None,
                use_vertex_color: mesh.look.vertex_color,
                alpha_mode: flint_import::AlphaMode::Opaque,
                alpha_cutoff: 0.5,
                ..Default::default()
            };
            upload(renderer, device, &part.name, &part.mesh, material);
            set_model_asset(world, part.entity, &part.name);
        }
    }
    loaded
}

fn upload(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    name: &str,
    mesh: &SweptMesh,
    material: ImportedMaterial,
) {
    let vertices: Vec<Vertex> = mesh
        .vertices
        .iter()
        .map(|v| Vertex {
            position: v.position,
            normal: v.normal,
            color: v.color,
            uv: v.uv,
        })
        .collect();
    renderer.load_procedural_mesh(device, name, &vertices, &mesh.indices, material);
}

/// Name the uploaded mesh in the entity's `model.asset`, so it is drawn.
fn set_model_asset(world: &mut FlintWorld, id: EntityId, asset: &str) {
    if let Some(mut comps) = world.get_components_mut(id) {
        comps.set_field(comp::MODEL, "asset", toml::Value::String(asset.into()));
    } else {
        let mut model = toml::map::Map::new();
        model.insert("asset".into(), toml::Value::String(asset.into()));
        let _ = world.set_component(id, comp::MODEL, model.into());
    }
}
