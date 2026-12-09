//! A scene's splines and the meshes swept along them, with no GPU (#750,
//! #1651). This is the component adapter over [`crate::sweep`]: it reads
//! `spline` and `spline_mesh`, stores each path's samples on its entity as
//! `spline_data` (what the script spline functions read), spawns a chunked
//! mesh's chunks and hands back every mesh with its look and its collider.
//!
//! The renderer uploads what this makes (`flint_render::load_scene_splines`);
//! a host with no renderer (a headless playtest) takes only the colliders.
//! Both stand on the same triangles, so the road a kart drives on is the
//! road that is drawn.
//!
//! A `spline_mesh` sweeps a box `width` by `height`, or the polygon in
//! `profile` (`profile_closed`, `smooth`). `chunk_size` splits a long sweep
//! into child entities `<name>__chunk_<i>`, each with a `spline_chunk`.
//! Mistakes are warned once each: a spline file's with its file, line and
//! column, a component's with its entity and field.

use crate::components;
use crate::spline::{Span, SplineSample};
use crate::spline_file::SplineFile;
use crate::sweep::{self, Profile, Stripes, SweepPath, SweepStyle, SweptMesh};
use flint_core::components as comp;
use flint_core::diagnostic::{codes, Diagnostic};
use flint_core::project::Project;
use flint_core::toml_util::toml_f32_slice;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// A spline a host holds in memory and sweeps in place of its file: the
/// track editor's, whose points move before they are saved (#1441).
#[derive(Clone, Copy)]
pub struct HeldSpline<'a> {
    /// The entity whose `spline` this is.
    pub entity: &'a str,
    /// Its points, as the host holds them.
    pub file: &'a SplineFile,
}

/// What [`sweep_scene_splines`] made.
#[derive(Default)]
pub struct SceneSweep {
    /// Paths read and sampled.
    pub splines: usize,
    /// One for each `spline_mesh` swept, in the world's order.
    pub meshes: Vec<SweptSplineMesh>,
}

/// One `spline_mesh`, swept: its look, its surface, and its pieces (one,
/// or its chunks).
pub struct SweptSplineMesh {
    /// The `spline_mesh` entity.
    pub entity: EntityId,
    /// Its name, which a warning about it names.
    pub name: String,
    pub look: MeshLook,
    /// What its collider is made of; `None` when it says `collider = false`.
    pub surface: Option<Surface>,
    /// A closed profile's sweep: a solid, with an outside.
    pub solid: bool,
    /// What is drawn and stood on: the entity's own mesh, or each chunk's.
    pub parts: Vec<SweptPart>,
}

/// How a swept mesh is drawn, as its `spline_mesh` says.
pub struct MeshLook {
    pub color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    /// Painted stripes: the colour is in the vertices.
    pub vertex_color: bool,
    /// The texture files as written, found from the scene's folder.
    pub texture: Option<String>,
    pub normal_texture: Option<String>,
}

/// A swept mesh's physical surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surface {
    pub friction: f32,
    pub restitution: f32,
}

/// One piece of a swept `spline_mesh`, in world space.
pub struct SweptPart {
    /// The entity that holds it: the `spline_mesh` entity, or a chunk.
    pub entity: EntityId,
    /// That entity's name, which its uploaded mesh is named by.
    pub name: String,
    pub mesh: SweptMesh,
}

/// A swept mesh's triangles, for a host with physics to make a static
/// trimesh collider of.
pub struct SplineCollider {
    /// The entity that holds the mesh: the `spline_mesh` entity, or one of
    /// its chunks.
    pub entity: EntityId,
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// A solid's: wound counter-clockwise from outside, and met from there
    /// alone. An open profile's surface is met from both sides.
    pub solid: bool,
    pub friction: f32,
    pub restitution: f32,
}

impl SceneSweep {
    /// The colliders of every piece of every mesh whose `collider` is not
    /// false.
    pub fn colliders(&self) -> Vec<SplineCollider> {
        self.meshes
            .iter()
            .filter_map(|m| Some((m, m.surface?)))
            .flat_map(|(m, surface)| {
                m.parts.iter().map(move |part| SplineCollider {
                    entity: part.entity,
                    vertices: part.mesh.positions(),
                    triangles: part.mesh.collider_triangles(),
                    solid: m.solid,
                    friction: surface.friction,
                    restitution: surface.restitution,
                })
            })
            .collect()
    }
}

/// Read every `spline` of the scene at `scene_path` and sweep every
/// `spline_mesh` along its spline, spawning chunks and storing
/// `spline_data`; with `held`, that entity's spline is swept along the
/// points the host holds rather than its file's. Files are found by the
/// project's search from the scene's folder (ADR 0114).
pub fn sweep_scene_splines(
    scene_path: &str,
    project: &Project,
    world: &mut FlintWorld,
    held: Option<HeldSpline>,
) -> SceneSweep {
    let scene_dir = Path::new(scene_path)
        .parent()
        .unwrap_or_else(|| Path::new("."));
    let mut swept = SceneSweep::default();

    // ── The paths ──
    let mut splines: HashMap<String, SampledSpline> = HashMap::new();
    let entities = entities(world);
    for (id, name) in &entities {
        let Some(file_rel) = world
            .view(*id, components::SPLINE)
            .opt_str("file")
            .map(String::from)
        else {
            continue;
        };
        let read;
        let file = match held.filter(|h| h.entity == name) {
            Some(held) => held.file,
            None => {
                let path = project.file_or_beside("spline file", &file_rel, scene_dir);
                read = match SplineFile::read(&path) {
                    Ok(file) => file,
                    Err(e) => {
                        tracing::warn!("spline '{name}': {e}");
                        continue;
                    }
                };
                &read
            }
        };
        splines.insert(name.clone(), sample(world, *id, name, file));
        swept.splines += 1;
    }

    // ── The meshes swept along them ──
    sweep_meshes(world, &entities, &splines, None, &mut swept);
    swept
}

/// Sweep again only what follows `held`'s entity, along the points the
/// host holds: the track editor's, as a point moves (#1441). Its
/// `spline_data` is stored anew and each mesh following it swept again (a
/// chunked one's old chunks despawned first, since their count may
/// change); no file is read and nothing else is touched.
pub fn sweep_held_spline(world: &mut FlintWorld, held: HeldSpline) -> SceneSweep {
    let mut swept = SceneSweep::default();
    let Some(id) = world.get_id(held.entity) else {
        return swept;
    };
    let mut splines = HashMap::new();
    splines.insert(
        held.entity.to_string(),
        sample(world, id, held.entity, held.file),
    );
    swept.splines = 1;
    let entities = entities(world);
    sweep_meshes(world, &entities, &splines, Some(held.entity), &mut swept);
    swept
}

fn entities(world: &FlintWorld) -> Vec<(EntityId, String)> {
    world
        .all_entities()
        .into_iter()
        .map(|e| (e.id, e.name))
        .collect()
}

/// A spline as sampled, ready to sweep along.
struct SampledSpline {
    samples: Vec<SplineSample>,
    closed: bool,
    spacing: f32,
    gaps: Vec<(f32, f32)>,
}

/// A `spline_mesh` component as read.
struct MeshDef {
    spline: String,
    profile: Profile,
    style: SweepStyle,
    metallic: f32,
    roughness: f32,
    friction: f32,
    restitution: f32,
    chunk_size: usize,
    texture: Option<String>,
    normal_texture: Option<String>,
    collider: bool,
}

/// A path sampled, its samples stored on its entity as `spline_data`.
fn sample(world: &mut FlintWorld, id: EntityId, name: &str, file: &SplineFile) -> SampledSpline {
    let samples = file.samples();
    tracing::debug!(
        "spline '{name}': {} control points, {} samples ({})",
        file.control_points.len(),
        samples.len(),
        if file.closed { "closed" } else { "open" }
    );
    store_spline_data(world, id, &samples, file.closed, &file.attr_spans());
    SampledSpline {
        gaps: file.gap_ranges(),
        samples,
        closed: file.closed,
        spacing: file.spacing,
    }
}

/// Sweep each `spline_mesh` of `entities` along its spline in `splines`;
/// with `only`, just the meshes following that spline, whose chunks from
/// an earlier sweep are despawned first.
fn sweep_meshes(
    world: &mut FlintWorld,
    entities: &[(EntityId, String)],
    splines: &HashMap<String, SampledSpline>,
    only: Option<&str>,
    swept: &mut SceneSweep,
) {
    for (id, name) in entities {
        if world.get_component(*id, components::SPLINE_MESH).is_none() {
            continue;
        }
        if let Some(only) = only {
            if world.view(*id, components::SPLINE_MESH).opt_str("spline") != Some(only) {
                continue;
            }
            let chunks: Vec<EntityId> = world
                .get_children(*id)
                .into_iter()
                .filter(|c| world.get_component(*c, components::SPLINE_CHUNK).is_some())
                .collect();
            for chunk in chunks {
                let _ = world.despawn(chunk);
            }
        }
        let Some(def) = mesh_def(world, *id) else {
            continue;
        };
        let Some(spline) = splines.get(&def.spline) else {
            tracing::warn!(
                "spline_mesh '{name}': its spline '{}' is no entity with a spline that loaded",
                def.spline
            );
            continue;
        };
        let path = SweepPath {
            samples: &spline.samples,
            closed: spline.closed,
            spacing: spline.spacing,
            gaps: &spline.gaps,
        };

        let mut parts = Vec::new();
        if def.chunk_size > 0 {
            let chunks = sweep::sweep_chunks(&path, &def.profile, &def.style, def.chunk_size);
            tracing::debug!("spline_mesh '{name}': {} chunks", chunks.len());
            for chunk in chunks {
                let chunk_name = format!("{name}__chunk_{}", chunk.index);
                let Some(chunk_id) = spawn_chunk(world, *id, &chunk_name, &chunk) else {
                    continue;
                };
                parts.push(SweptPart {
                    entity: chunk_id,
                    name: chunk_name,
                    mesh: chunk.mesh,
                });
            }
            // The parent holds nothing of its own
        } else {
            let mesh = sweep::sweep(&path, &def.profile, &def.style);
            if mesh.is_empty() {
                continue;
            }
            tracing::debug!(
                "spline_mesh '{name}': {} vertices, {} triangles",
                mesh.vertices.len(),
                mesh.indices.len() / 3
            );
            parts.push(SweptPart {
                entity: *id,
                name: name.clone(),
                mesh,
            });
        }
        swept.meshes.push(SweptSplineMesh {
            entity: *id,
            name: name.clone(),
            look: MeshLook {
                color: def.style.color,
                metallic: def.metallic,
                roughness: def.roughness,
                vertex_color: def.style.stripes.is_some(),
                texture: def.texture,
                normal_texture: def.normal_texture,
            },
            solid: def.profile.is_closed(),
            surface: def.collider.then_some(Surface {
                friction: def.friction,
                restitution: def.restitution,
            }),
            parts,
        });
    }
}

/// A chunk's child entity under its `spline_mesh`: an identity transform
/// (the geometry is in world space), an opaque material and its
/// `spline_chunk`.
fn spawn_chunk(
    world: &mut FlintWorld,
    parent: EntityId,
    chunk_name: &str,
    chunk: &sweep::SweptChunk,
) -> Option<EntityId> {
    let chunk_id = match world.spawn(chunk_name) {
        Ok(id) => id,
        Err(e) => {
            tracing::error!("spline_mesh chunk '{chunk_name}': {e}");
            return None;
        }
    };
    let _ = world.set_parent(chunk_id, parent);
    let mut transform = toml::map::Map::new();
    transform.insert(
        "position".into(),
        toml::Value::Array(vec![toml::Value::Float(0.0); 3]),
    );
    let _ = world.set_component(chunk_id, comp::TRANSFORM, transform.into());
    let mut material_table = toml::map::Map::new();
    material_table.insert("opacity".into(), toml::Value::Float(1.0));
    let _ = world.set_component(chunk_id, comp::MATERIAL, material_table.into());
    let mut chunk_table = toml::map::Map::new();
    chunk_table.insert(
        "chunk_index".into(),
        toml::Value::Integer(chunk.index as i64),
    );
    chunk_table.insert("t_start".into(), toml::Value::Float(chunk.t_start as f64));
    chunk_table.insert("t_end".into(), toml::Value::Float(chunk.t_end as f64));
    let _ = world.set_component(chunk_id, components::SPLINE_CHUNK, chunk_table.into());
    Some(chunk_id)
}

/// Read a `spline_mesh`, reporting each mistake once (ADR 0115). `None`
/// when it can't be swept.
fn mesh_def(world: &FlintWorld, id: EntityId) -> Option<MeshDef> {
    let view = world.view(id, components::SPLINE_MESH);
    let required = |field: &str, why: &str| {
        view.report(field, || {
            Diagnostic::error(codes::MISSING_FIELD, format!("`{field}` is required{why}"))
                .hint("the mesh is skipped")
        });
    };
    let Some(spline) = view.opt_str("spline").map(String::from) else {
        required("spline", ": the entity whose path this follows");
        return None;
    };

    let profile = if view.has("profile") {
        let points = view
            .raw("profile")
            .and_then(|v| v.as_array())
            .and_then(|points| {
                points
                    .iter()
                    .map(|p| {
                        let xy = toml_f32_slice(p.as_array()?)?;
                        (xy.len() == 2).then(|| [xy[0], xy[1]])
                    })
                    .collect::<Option<Vec<[f32; 2]>>>()
            });
        let Some(points) = points else {
            view.report("profile", || {
                Diagnostic::error(
                    codes::BAD_TYPE,
                    "`profile` is a list of [right, up] points, in metres",
                )
                .hint("the mesh is skipped")
            });
            return None;
        };
        let closed = view.bool("profile_closed", true);
        match Profile::new(points, closed, view.bool("smooth", false)) {
            Ok(profile) => profile,
            Err(why) => {
                view.report("profile", || {
                    Diagnostic::error(codes::BAD_SPLINE, why).hint("the mesh is skipped")
                });
                return None;
            }
        }
    } else {
        let (Some(width), Some(height)) = (view.opt_f32("width"), view.opt_f32("height")) else {
            let field = if view.has("width") { "height" } else { "width" };
            required(field, " (or a `profile`)");
            return None;
        };
        let rect = Profile::rect(width, height);
        if view.bool("smooth", false) {
            Profile::new(rect.points().to_vec(), true, true).unwrap_or(rect)
        } else {
            rect
        }
    };

    let offset = match view.raw("offset") {
        None => [0.0, 0.0],
        Some(value) => match value.as_array().and_then(|arr| toml_f32_slice(arr)) {
            Some(vals) if vals.len() >= 2 => [vals[0], vals[1]],
            _ => {
                view.report("offset", || {
                    Diagnostic::error(
                        codes::BAD_TYPE,
                        format!("expected [right, up], 2 numbers, got {value}"),
                    )
                    .hint("the default [0, 0] is used")
                });
                [0.0, 0.0]
            }
        },
    };
    let stripes = view.opt_color("stripe_color").map(|color| Stripes {
        color,
        width: view.f32("stripe_width", 2.0),
    });
    let texture_length = view
        .opt_f32("texture_length")
        .filter(|l| *l > 0.0)
        .unwrap_or(profile.width().max(0.01));
    let file = |field: &str| {
        view.opt_str(field)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };

    Some(MeshDef {
        spline,
        style: SweepStyle {
            offset,
            color: view.color("color", [0.5, 0.5, 0.5, 1.0]),
            stripes,
            texture_length,
        },
        profile,
        metallic: view.f32("metallic", 0.0),
        roughness: view.f32("roughness", 0.5),
        friction: view.f32("friction", 0.5),
        restitution: view.f32("restitution", 0.1),
        chunk_size: view.i64("chunk_size", 0).max(0) as usize,
        texture: file("texture"),
        normal_texture: file("normal_texture"),
        collider: view.bool("collider", true),
    })
}

/// Store a path's samples as flat arrays in its entity's `spline_data`,
/// which the script spline functions read, and its control points'
/// attributes as spans: `attrs.<name> = { starts, ends, values }` (#855;
/// `gap_after` is one of them, `true` over each gap).
fn store_spline_data(
    world: &mut FlintWorld,
    id: EntityId,
    samples: &[SplineSample],
    closed: bool,
    attrs: &BTreeMap<String, Vec<Span<toml::Value>>>,
) {
    let floats = |f: &dyn Fn(&SplineSample) -> f32| {
        toml::Value::Array(
            samples
                .iter()
                .map(|s| toml::Value::Float(f(s) as f64))
                .collect(),
        )
    };
    let mut table = toml::map::Map::new();
    table.insert("positions_x".into(), floats(&|s| s.position.x));
    table.insert("positions_y".into(), floats(&|s| s.position.y));
    table.insert("positions_z".into(), floats(&|s| s.position.z));
    table.insert("forwards_x".into(), floats(&|s| s.forward.x));
    table.insert("forwards_y".into(), floats(&|s| s.forward.y));
    table.insert("forwards_z".into(), floats(&|s| s.forward.z));
    table.insert("rights_x".into(), floats(&|s| s.right.x));
    table.insert("rights_y".into(), floats(&|s| s.right.y));
    table.insert("rights_z".into(), floats(&|s| s.right.z));
    table.insert("ups_x".into(), floats(&|s| s.up.x));
    table.insert("ups_y".into(), floats(&|s| s.up.y));
    table.insert("ups_z".into(), floats(&|s| s.up.z));
    table.insert("twists".into(), floats(&|s| s.twist));
    table.insert("t_values".into(), floats(&|s| s.t));
    table.insert(
        "sample_count".into(),
        toml::Value::Integer(samples.len() as i64),
    );
    table.insert("closed".into(), toml::Value::Boolean(closed));
    let mut attr_table = toml::map::Map::new();
    for (name, spans) in attrs {
        let ends = |f: fn(&Span<toml::Value>) -> f32| {
            toml::Value::Array(
                spans
                    .iter()
                    .map(|s| toml::Value::Float(f(s) as f64))
                    .collect(),
            )
        };
        let mut runs = toml::map::Map::new();
        runs.insert("starts".into(), ends(|s| s.start));
        runs.insert("ends".into(), ends(|s| s.end));
        runs.insert(
            "values".into(),
            toml::Value::Array(spans.iter().map(|s| s.value.clone()).collect()),
        );
        attr_table.insert(name.clone(), toml::Value::Table(runs));
    }
    table.insert("attrs".into(), toml::Value::Table(attr_table));
    let _ = world.set_component(id, components::SPLINE_DATA, table.into());
}
