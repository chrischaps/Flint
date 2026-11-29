//! glTF/GLB file importer

use crate::types::{
    AlphaMode, ImportResult, ImportedChannel, ImportedJoint, ImportedKeyframe, ImportedMaterial,
    ImportedMesh, ImportedNode, ImportedNodeChannel, ImportedNodeClip, ImportedSkeletalClip,
    ImportedSkeleton, ImportedTexture, JointProperty, LodBand,
};
use flint_asset::{AssetMeta, AssetType};
use flint_core::{vfs, ContentHash, FlintError, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Imports kept by path while [`memoize_imports`] is on.
static MEMO: std::sync::Mutex<Option<HashMap<PathBuf, ImportResult>>> = std::sync::Mutex::new(None);

/// Keep every import in memory, by path, and hand out copies (#329), or
/// (`false`) drop them and decode each time again. For a process that
/// loads the same files over and over and knows they won't change under
/// it: `flint goldens` renders dozens of cases that share a few
/// models, and decoding a model's textures is most of a debug build's
/// time a case. Off by default; a watcher reloading a file must not get
/// its old copy.
pub fn memoize_imports(on: bool) {
    *MEMO.lock().unwrap_or_else(|e| e.into_inner()) = on.then(HashMap::new);
}

/// Import a glTF or GLB file
pub fn import_gltf<P: AsRef<Path>>(path: P) -> Result<ImportResult> {
    let path = path.as_ref();
    {
        let memo = MEMO.lock().unwrap_or_else(|e| e.into_inner());
        match memo.as_ref() {
            None => drop(memo),
            Some(kept) => {
                if let Some(hit) = kept.get(path) {
                    return Ok(hit.clone());
                }
                drop(memo);
                let result = decode_gltf(path, Images::Decode)?;
                if let Some(kept) = MEMO.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                    kept.insert(path.to_path_buf(), result.clone());
                }
                return Ok(result);
            }
        }
    }
    decode_gltf(path, Images::Decode)
}

/// A glTF or GLB file's meshes and nodes, without decoding its images:
/// what a collider or a bounds query needs, for a fraction of the time
/// (decoding textures is most of an import). `textures` is empty; the
/// materials still name theirs. A file [`memoize_imports`] already holds
/// is that whole import.
pub fn import_gltf_geometry<P: AsRef<Path>>(path: P) -> Result<ImportResult> {
    let path = path.as_ref();
    if let Some(kept) = MEMO.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if let Some(hit) = kept.get(path) {
            return Ok(hit.clone());
        }
    }
    decode_gltf(path, Images::Skip)
}

/// Whether an import decodes the file's images.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Images {
    Decode,
    Skip,
}

fn decode_gltf(path: &Path, images: Images) -> Result<ImportResult> {
    // A model's import, by file: the parse, its buffers and (unless
    // skipped) the decode of its images (#1096)
    flint_core::scope!("import_model", path);
    let (document, buffers, images) = import_via_vfs(path, images)
        .map_err(|e| FlintError::ImportError(format!("Failed to import glTF: {}", e)))?;

    let hash = ContentHash::from_file(path)
        .map_err(|e| FlintError::ImportError(format!("Failed to hash file: {}", e)))?;

    let file_name = path
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("unnamed")
        .to_string();

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("glb")
        .to_string();

    // Build a map from glTF node index -> skin index for mesh-skin association
    let mut node_skin_map: HashMap<usize, usize> = HashMap::new();
    for node in document.nodes() {
        if let Some(skin) = node.skin() {
            // Associate the mesh node with its skin
            if node.mesh().is_some() {
                node_skin_map.insert(node.mesh().unwrap().index(), skin.index());
            }
        }
    }

    let mut meshes = Vec::new();
    let mut total_vertices = 0u64;
    let mut imported_nodes: Vec<ImportedNode> = Vec::new();
    let mut root_nodes: Vec<usize> = Vec::new();

    // Track which glTF node index maps to which ImportedNode index
    let mut gltf_node_to_imported: HashMap<usize, usize> = HashMap::new();

    // Walk the scene graph via scenes → root nodes → recursive children.
    // This extracts meshes per-node (preserving transforms) instead of per-mesh.
    let scene_root_nodes: Vec<gltf::Node> =
        document.scenes().flat_map(|scene| scene.nodes()).collect();

    // Recursive helper: extract a node and all its children
    #[allow(clippy::too_many_arguments)]
    fn walk_node(
        source: &Path,
        node: &gltf::Node,
        buffers: &[gltf::buffer::Data],
        node_skin_map: &HashMap<usize, usize>,
        meshes: &mut Vec<ImportedMesh>,
        imported_nodes: &mut Vec<ImportedNode>,
        gltf_node_to_imported: &mut HashMap<usize, usize>,
        total_vertices: &mut u64,
    ) -> usize {
        let (translation, rotation, scale) = node.transform().decomposed();

        let node_name = node
            .name()
            .map(String::from)
            .unwrap_or_else(|| format!("node_{}", node.index()));

        let skin_index = if node.skin().is_some() {
            node.skin().map(|s| s.index())
        } else {
            // Check if this node's mesh is associated with a skin via another node
            node.mesh()
                .and_then(|m| node_skin_map.get(&m.index()).copied())
        };

        // Extract mesh primitives if this node has a mesh
        let mut mesh_primitive_indices = Vec::new();
        if let Some(mesh) = node.mesh() {
            let mesh_name = mesh
                .name()
                .map(String::from)
                .unwrap_or_else(|| node_name.clone());

            // A level of detail authored as `extras.flint_lod`, on a primitive
            // or on its mesh. Primitives let one mesh (one node, one entity)
            // carry every level of a model, so the levels cost no extra
            // entities: a node per level would be expanded into a child each.
            let band_in = |extras: &gltf::json::Extras| {
                extras
                    .as_ref()
                    .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw.get()).ok())
                    .and_then(|extras| LodBand::from_extras(&extras))
            };
            let mesh_lod = band_in(mesh.extras());

            for primitive in mesh.primitives() {
                let lod = band_in(primitive.extras()).or(mesh_lod);
                let reader = primitive.reader(|buffer| Some(&buffers[buffer.index()]));

                let positions: Vec<[f32; 3]> = reader
                    .read_positions()
                    .map(|iter| iter.collect())
                    .unwrap_or_default();

                let normals: Vec<[f32; 3]> = reader
                    .read_normals()
                    .map(|iter| iter.collect())
                    .unwrap_or_default();

                let uvs: Vec<[f32; 2]> = reader
                    .read_tex_coords(0)
                    .map(|iter| iter.into_f32().collect())
                    .unwrap_or_default();

                // glTF 2.0 lets a primitive leave out `indices`: it is then
                // drawn from its vertices in order. Give it that list, so
                // every draw path gets real indices (#1342).
                let indices: Vec<u32> = match reader.read_indices() {
                    Some(iter) => iter.into_u32().collect(),
                    None => (0..positions.len() as u32).collect(),
                };

                // Nothing to draw: no vertices, or fewer than three indices.
                // Said here, with the file's name, rather than left to panic
                // in the first pass that binds an empty index buffer.
                // (The rule is `ImportedMesh::has_triangles`.)
                if positions.is_empty() || indices.len() < 3 {
                    tracing::warn!(
                        "{}: mesh '{}' primitive {} has no triangle ({} vertices, {} indices); skipped",
                        source.display(),
                        mesh_name,
                        primitive.index(),
                        positions.len(),
                        indices.len()
                    );
                    continue;
                }

                let material_index = primitive.material().index();

                let joint_indices: Option<Vec<[u16; 4]>> =
                    reader.read_joints(0).map(|iter| iter.into_u16().collect());

                let joint_weights: Option<Vec<[f32; 4]>> =
                    reader.read_weights(0).map(|iter| iter.into_f32().collect());

                *total_vertices += positions.len() as u64;

                let prim_index = meshes.len();
                meshes.push(ImportedMesh {
                    name: mesh_name.clone(),
                    positions,
                    normals,
                    uvs,
                    indices,
                    material_index,
                    joint_indices,
                    joint_weights,
                    skin_index,
                    lod,
                });
                mesh_primitive_indices.push(prim_index);
            }
        }

        // Reserve this node's index
        let node_index = imported_nodes.len();
        gltf_node_to_imported.insert(node.index(), node_index);
        imported_nodes.push(ImportedNode {
            name: node_name,
            translation,
            rotation,
            scale,
            mesh_primitive_indices,
            children: Vec::new(), // filled in below
            skin_index,
        });

        // Recurse into children
        let child_indices: Vec<usize> = node
            .children()
            .map(|child| {
                walk_node(
                    source,
                    &child,
                    buffers,
                    node_skin_map,
                    meshes,
                    imported_nodes,
                    gltf_node_to_imported,
                    total_vertices,
                )
            })
            .collect();

        imported_nodes[node_index].children = child_indices;

        node_index
    }

    for root_node in &scene_root_nodes {
        let idx = walk_node(
            path,
            root_node,
            &buffers,
            &node_skin_map,
            &mut meshes,
            &mut imported_nodes,
            &mut gltf_node_to_imported,
            &mut total_vertices,
        );
        root_nodes.push(idx);
    }

    // `LOD_0`, `LOD_1`, ... at the root are one model's levels, not parts:
    // band them so one draws at a time (#193).
    crate::lod_chain::band_lod_chain(&mut meshes, &imported_nodes, &root_nodes);

    // Name each texture the same way the material references below do
    // (`texture_name`), so embedded textures resolve by name after upload.
    let mut textures = Vec::new();
    for (i, image) in images.iter().enumerate() {
        let tex_name = document
            .textures()
            .nth(i)
            .map(texture_name)
            .unwrap_or_else(|| format!("texture_{}", i));

        let format = match image.format {
            gltf::image::Format::R8 => "r8",
            gltf::image::Format::R8G8 => "rg8",
            gltf::image::Format::R8G8B8 => "rgb8",
            gltf::image::Format::R8G8B8A8 => "rgba8",
            gltf::image::Format::R16 => "r16",
            gltf::image::Format::R16G16 => "rg16",
            gltf::image::Format::R16G16B16 => "rgb16",
            gltf::image::Format::R16G16B16A16 => "rgba16",
            gltf::image::Format::R32G32B32FLOAT => "rgb32f",
            gltf::image::Format::R32G32B32A32FLOAT => "rgba32f",
        };

        textures.push(ImportedTexture {
            name: tex_name,
            width: image.width,
            height: image.height,
            format: format.to_string(),
            data: image.pixels.clone(),
        });
    }

    let mut materials = Vec::new();
    for material in document.materials() {
        let mat_name = material
            .name()
            .map(String::from)
            .unwrap_or_else(|| format!("material_{}", material.index().unwrap_or(0)));

        let pbr = material.pbr_metallic_roughness();
        let base_color = pbr.base_color_factor();
        let metallic = pbr.metallic_factor();
        let roughness = pbr.roughness_factor();

        let base_color_texture = pbr
            .base_color_texture()
            .map(|info| texture_name(info.texture()));

        let normal_texture = material
            .normal_texture()
            .map(|info| texture_name(info.texture()));

        let metallic_roughness_texture = pbr
            .metallic_roughness_texture()
            .map(|info| texture_name(info.texture()));

        let emissive_texture = material
            .emissive_texture()
            .map(|info| texture_name(info.texture()));

        let alpha_mode = match material.alpha_mode() {
            gltf::material::AlphaMode::Opaque => AlphaMode::Opaque,
            gltf::material::AlphaMode::Mask => AlphaMode::Mask,
            gltf::material::AlphaMode::Blend => AlphaMode::Blend,
        };
        let alpha_cutoff = material.alpha_cutoff().unwrap_or(0.5);

        materials.push(ImportedMaterial {
            name: mat_name,
            base_color,
            metallic,
            roughness,
            base_color_texture,
            normal_texture,
            metallic_roughness_texture,
            use_vertex_color: false,
            alpha_mode,
            alpha_cutoff,
            emissive: material.emissive_factor(),
            emissive_strength: material.emissive_strength().unwrap_or(1.0),
            emissive_texture,
            vertex_emission: false,
            double_sided: material.double_sided(),
        });
    }

    // --- Extract skeletons (skins) ---
    let skeletons = extract_skeletons(&document, &buffers);

    // --- Extract skeletal animation clips ---
    let skeletal_clips = extract_skeletal_clips(&document, &buffers, &skeletons);

    // --- Extract node-level animation clips ---
    let node_clips = extract_node_clips(
        &document,
        &buffers,
        &skeletons,
        &gltf_node_to_imported,
        &imported_nodes,
    );

    let mut properties = HashMap::new();
    properties.insert(
        "vertex_count".to_string(),
        toml::Value::Integer(total_vertices as i64),
    );
    properties.insert(
        "mesh_count".to_string(),
        toml::Value::Integer(meshes.len() as i64),
    );
    properties.insert(
        "material_count".to_string(),
        toml::Value::Integer(materials.len() as i64),
    );
    if !skeletons.is_empty() {
        properties.insert(
            "skeleton_count".to_string(),
            toml::Value::Integer(skeletons.len() as i64),
        );
    }
    if !skeletal_clips.is_empty() {
        properties.insert(
            "skeletal_clip_count".to_string(),
            toml::Value::Integer(skeletal_clips.len() as i64),
        );
    }
    if !node_clips.is_empty() {
        properties.insert(
            "node_clip_count".to_string(),
            toml::Value::Integer(node_clips.len() as i64),
        );
    }

    let asset_meta = AssetMeta {
        name: file_name,
        asset_type: AssetType::Mesh,
        hash: hash.to_prefixed_hex(),
        source_path: Some(path.to_string_lossy().to_string()),
        format: Some(ext),
        properties,
        tags: vec![],
    };

    Ok(ImportResult {
        asset_meta,
        meshes,
        textures,
        materials,
        skeletons,
        skeletal_clips,
        node_clips,
        nodes: imported_nodes,
        root_nodes,
    })
}

/// Extract skeleton data from glTF skins
fn extract_skeletons(
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
) -> Vec<ImportedSkeleton> {
    let mut skeletons = Vec::new();

    let nodes: Vec<gltf::Node> = document.nodes().collect();
    let mut node_parent: HashMap<usize, usize> = HashMap::new();
    for node in &nodes {
        for child in node.children() {
            node_parent.insert(child.index(), node.index());
        }
    }

    for skin in document.skins() {
        let skin_name = skin
            .name()
            .map(String::from)
            .unwrap_or_else(|| format!("skin_{}", skin.index()));

        let joint_nodes: Vec<gltf::Node> = skin.joints().collect();

        // Build a map from glTF node index -> joint index within this skin
        let mut node_to_joint: HashMap<usize, usize> = HashMap::new();
        for (joint_idx, node) in joint_nodes.iter().enumerate() {
            node_to_joint.insert(node.index(), joint_idx);
        }

        // Read inverse bind matrices
        let reader = skin.reader(|buf| Some(&buffers[buf.index()]));
        let ibms: Vec<[[f32; 4]; 4]> = reader
            .read_inverse_bind_matrices()
            .map(|iter| iter.collect())
            .unwrap_or_else(|| vec![identity_4x4(); joint_nodes.len()]);

        // Build joint hierarchy
        let mut joints = Vec::with_capacity(joint_nodes.len());
        for (joint_idx, node) in joint_nodes.iter().enumerate() {
            let joint_name = node
                .name()
                .map(String::from)
                .unwrap_or_else(|| format!("joint_{}", joint_idx));

            // Walk up to the nearest ancestor that is a joint, keeping the
            // non-joint nodes passed on the way (#294).
            let (parent, parent_offset) =
                find_parent_joint(&node_parent, &nodes, node.index(), &node_to_joint);

            let ibm = ibms.get(joint_idx).copied().unwrap_or_else(identity_4x4);
            let (rest_translation, rest_rotation, rest_scale) = node.transform().decomposed();

            joints.push(ImportedJoint {
                name: joint_name,
                index: joint_idx,
                parent,
                inverse_bind_matrix: ibm,
                rest_translation,
                rest_rotation,
                rest_scale,
                parent_offset,
            });
        }

        skeletons.push(ImportedSkeleton {
            name: skin_name,
            joints,
        });
    }

    skeletons
}

/// The nearest ancestor of `node_index` that is one of the skin's joints,
/// and the transform of the non-joint nodes between the two (or between the
/// node and the scene root when no ancestor is a joint), `None` when that is
/// identity. See `ImportedJoint::parent_offset`.
fn find_parent_joint(
    node_parent: &HashMap<usize, usize>,
    nodes: &[gltf::Node],
    node_index: usize,
    node_to_joint: &HashMap<usize, usize>,
) -> (Option<usize>, Option<[[f32; 4]; 4]>) {
    let identity = identity_4x4();
    let mut offset: Option<[[f32; 4]; 4]> = None;
    let mut cur = node_parent.get(&node_index).copied();
    // A parent map from a valid glTF is a forest; the bound stops a cycle.
    for _ in 0..nodes.len() {
        let Some(index) = cur else { break };
        if let Some(&joint) = node_to_joint.get(&index) {
            return (Some(joint), offset);
        }
        let m = nodes[index].transform().matrix();
        if m != identity {
            offset = Some(match offset {
                Some(below) => mat4_mul(&m, &below),
                None => m,
            });
        }
        cur = node_parent.get(&index).copied();
    }
    (None, offset)
}

/// Multiply two column-major 4x4 matrices (`m[col][row]`).
fn mat4_mul(a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut out = [[0.0f32; 4]; 4];
    for col in 0..4 {
        for row in 0..4 {
            out[col][row] = (0..4).map(|k| a[k][row] * b[col][k]).sum();
        }
    }
    out
}

/// Extract skeletal animation clips from glTF animations
fn extract_skeletal_clips(
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    skeletons: &[ImportedSkeleton],
) -> Vec<ImportedSkeletalClip> {
    if skeletons.is_empty() {
        return Vec::new();
    }

    // Build a map from glTF node index -> (skeleton_index, joint_index)
    // We rebuild from skeletons since each skeleton was built from skin joints
    let mut node_to_skeleton_joint: HashMap<usize, (usize, usize)> = HashMap::new();
    for skin in document.skins() {
        let skel_idx = skin.index();
        if skel_idx >= skeletons.len() {
            continue;
        }
        for (joint_idx, node) in skin.joints().enumerate() {
            node_to_skeleton_joint.insert(node.index(), (skel_idx, joint_idx));
        }
    }

    let mut clips = Vec::new();

    for animation in document.animations() {
        let clip_name = animation
            .name()
            .map(String::from)
            .unwrap_or_else(|| format!("clip_{}", animation.index()));

        let mut channels = Vec::new();
        let mut max_time: f32 = 0.0;

        for channel in animation.channels() {
            let target_node = channel.target().node().index();

            // Only process channels that target skeleton joints
            let Some(&(_skel_idx, joint_idx)) = node_to_skeleton_joint.get(&target_node) else {
                continue;
            };

            let property = match channel.target().property() {
                gltf::animation::Property::Translation => JointProperty::Translation,
                gltf::animation::Property::Rotation => JointProperty::Rotation,
                gltf::animation::Property::Scale => JointProperty::Scale,
                _ => continue, // Skip morph targets etc.
            };

            let reader = channel.reader(|buf| Some(&buffers[buf.index()]));

            let timestamps: Vec<f32> = reader
                .read_inputs()
                .map(|iter| iter.collect())
                .unwrap_or_default();

            let interpolation = match channel.sampler().interpolation() {
                gltf::animation::Interpolation::Step => "STEP",
                gltf::animation::Interpolation::Linear => "LINEAR",
                gltf::animation::Interpolation::CubicSpline => "CUBICSPLINE",
            };

            let outputs: Vec<Vec<f32>> = match &property {
                JointProperty::Translation | JointProperty::Scale => reader
                    .read_outputs()
                    .map(|out| match out {
                        gltf::animation::util::ReadOutputs::Translations(iter) => {
                            iter.map(|v| vec![v[0], v[1], v[2]]).collect()
                        }
                        gltf::animation::util::ReadOutputs::Scales(iter) => {
                            iter.map(|v| vec![v[0], v[1], v[2]]).collect()
                        }
                        _ => Vec::new(),
                    })
                    .unwrap_or_default(),
                JointProperty::Rotation => reader
                    .read_outputs()
                    .map(|out| match out {
                        gltf::animation::util::ReadOutputs::Rotations(iter) => iter
                            .into_f32()
                            .map(|v| vec![v[0], v[1], v[2], v[3]])
                            .collect(),
                        _ => Vec::new(),
                    })
                    .unwrap_or_default(),
            };

            let keyframes = build_keyframes(&timestamps, &outputs, interpolation);
            for kf in &keyframes {
                if kf.time > max_time {
                    max_time = kf.time;
                }
            }

            channels.push(ImportedChannel {
                joint_index: joint_idx,
                property,
                interpolation: interpolation.to_string(),
                keyframes,
            });
        }

        if !channels.is_empty() {
            clips.push(ImportedSkeletalClip {
                name: clip_name,
                duration: max_time,
                channels,
            });
        }
    }

    clips
}

/// Extract node-level animation clips from glTF animations.
///
/// Processes animation channels where the target node is NOT a skeleton joint,
/// producing node transform animations that can drive entity hierarchies at runtime.
fn extract_node_clips(
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    _skeletons: &[ImportedSkeleton],
    gltf_node_to_imported: &HashMap<usize, usize>,
    imported_nodes: &[ImportedNode],
) -> Vec<ImportedNodeClip> {
    // Build a set of glTF node indices that are skeleton joints
    let mut skeleton_joint_nodes: std::collections::HashSet<usize> =
        std::collections::HashSet::new();
    for skin in document.skins() {
        for node in skin.joints() {
            skeleton_joint_nodes.insert(node.index());
        }
    }

    let mut clips = Vec::new();

    for animation in document.animations() {
        let clip_name = animation
            .name()
            .map(String::from)
            .unwrap_or_else(|| format!("clip_{}", animation.index()));

        let mut channels = Vec::new();
        let mut max_time: f32 = 0.0;

        for channel in animation.channels() {
            let target_node = channel.target().node().index();

            // Only process channels that target NON-skeleton nodes
            if skeleton_joint_nodes.contains(&target_node) {
                continue;
            }

            // Resolve to imported node index and name
            let Some(&imported_idx) = gltf_node_to_imported.get(&target_node) else {
                continue;
            };
            let node_name = imported_nodes[imported_idx].name.clone();

            let property = match channel.target().property() {
                gltf::animation::Property::Translation => JointProperty::Translation,
                gltf::animation::Property::Rotation => JointProperty::Rotation,
                gltf::animation::Property::Scale => JointProperty::Scale,
                _ => continue, // Skip morph targets etc.
            };

            let reader = channel.reader(|buf| Some(&buffers[buf.index()]));

            let timestamps: Vec<f32> = reader
                .read_inputs()
                .map(|iter| iter.collect())
                .unwrap_or_default();

            let interpolation = match channel.sampler().interpolation() {
                gltf::animation::Interpolation::Step => "STEP",
                gltf::animation::Interpolation::Linear => "LINEAR",
                gltf::animation::Interpolation::CubicSpline => "CUBICSPLINE",
            };

            let outputs: Vec<Vec<f32>> = match &property {
                JointProperty::Translation | JointProperty::Scale => reader
                    .read_outputs()
                    .map(|out| match out {
                        gltf::animation::util::ReadOutputs::Translations(iter) => {
                            iter.map(|v| vec![v[0], v[1], v[2]]).collect()
                        }
                        gltf::animation::util::ReadOutputs::Scales(iter) => {
                            iter.map(|v| vec![v[0], v[1], v[2]]).collect()
                        }
                        _ => Vec::new(),
                    })
                    .unwrap_or_default(),
                JointProperty::Rotation => reader
                    .read_outputs()
                    .map(|out| match out {
                        gltf::animation::util::ReadOutputs::Rotations(iter) => iter
                            .into_f32()
                            .map(|v| vec![v[0], v[1], v[2], v[3]])
                            .collect(),
                        _ => Vec::new(),
                    })
                    .unwrap_or_default(),
            };

            let keyframes = build_keyframes(&timestamps, &outputs, interpolation);
            for kf in &keyframes {
                if kf.time > max_time {
                    max_time = kf.time;
                }
            }

            channels.push(ImportedNodeChannel {
                node_index: imported_idx,
                node_name,
                property,
                interpolation: interpolation.to_string(),
                keyframes,
            });
        }

        if !channels.is_empty() {
            clips.push(ImportedNodeClip {
                name: clip_name,
                duration: max_time,
                channels,
            });
        }
    }

    clips
}

fn identity_4x4() -> [[f32; 4]; 4] {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// Pair sampler timestamps with their output values.
///
/// For STEP/LINEAR samplers glTF stores one output per timestamp. For CUBICSPLINE it
/// stores three per timestamp — `[in_tangent, value, out_tangent]` — so the outputs
/// must be consumed in triples or the tangents (typically zero) end up as keyframe
/// values and the animation collapses toward zero between keys.
fn build_keyframes(
    timestamps: &[f32],
    outputs: &[Vec<f32>],
    interpolation: &str,
) -> Vec<ImportedKeyframe> {
    if interpolation == "CUBICSPLINE" {
        if outputs.len() < timestamps.len() * 3 {
            tracing::warn!(
                "CUBICSPLINE sampler has {} outputs for {} timestamps (expected {}); treating as LINEAR",
                outputs.len(),
                timestamps.len(),
                timestamps.len() * 3
            );
        } else {
            return timestamps
                .iter()
                .zip(outputs.chunks_exact(3))
                .map(|(&time, triple)| ImportedKeyframe {
                    time,
                    in_tangent: triple[0].clone(),
                    value: triple[1].clone(),
                    out_tangent: triple[2].clone(),
                })
                .collect();
        }
    }
    timestamps
        .iter()
        .zip(outputs.iter())
        .map(|(&time, value)| ImportedKeyframe {
            time,
            value: value.clone(),
            in_tangent: Vec::new(),
            out_tangent: Vec::new(),
        })
        .collect()
}

/// `gltf::import`, read through the vfs. gltf's importer opens the file and
/// everything it references with `std::fs`, so this does the same steps over
/// the active file source (the disk, or the web's bundle): the document, its
/// buffers (GLB blob, `data:` URI or a file next to it) and its images.
/// `data:` URIs and buffer views never touch a file, so gltf decodes those.
fn import_via_vfs(
    path: &Path,
    decode_images: Images,
) -> gltf::Result<(
    gltf::Document,
    Vec<gltf::buffer::Data>,
    Vec<gltf::image::Data>,
)> {
    let base = path.parent().unwrap_or_else(|| Path::new("./"));
    let bytes = vfs::read(path).map_err(gltf::Error::Io)?;
    let gltf::Gltf { document, mut blob } = gltf::Gltf::from_slice(&bytes)?;

    // As `gltf::import_buffers`: padded to 4 bytes, and no shorter than the
    // length the document declares.
    let mut buffers = Vec::new();
    for buffer in document.buffers() {
        let mut data = match buffer.source() {
            gltf::buffer::Source::Bin => blob.take().ok_or(gltf::Error::MissingBlob)?,
            gltf::buffer::Source::Uri(uri) if uri.starts_with("data:") => {
                gltf::buffer::Data::from_source(buffer.source(), None)?.0
            }
            gltf::buffer::Source::Uri(uri) => read_uri(base, uri)?,
        };
        while data.len() % 4 != 0 {
            data.push(0);
        }
        if data.len() < buffer.length() {
            return Err(gltf::Error::BufferLength {
                buffer: buffer.index(),
                expected: buffer.length(),
                actual: data.len(),
            });
        }
        buffers.push(gltf::buffer::Data(data));
    }

    let mut images = Vec::new();
    let wanted = if decode_images == Images::Decode {
        document.images().len()
    } else {
        0
    };
    for img in document.images().take(wanted) {
        let data = match img.source() {
            gltf::image::Source::Uri { uri, mime_type } if !uri.starts_with("data:") => {
                let encoded = read_uri(base, uri)?;
                // The format the way gltf picks it: the MIME type, else the
                // URI's extension. (gltf's byte sniffing is a feature Flint
                // does not enable.)
                let format = match mime_type {
                    Some("image/png") => image::ImageFormat::Png,
                    Some("image/jpeg") => image::ImageFormat::Jpeg,
                    Some(_) => return Err(gltf::Error::UnsupportedImageEncoding),
                    None => match uri.rsplit('.').next() {
                        Some("png") => image::ImageFormat::Png,
                        Some("jpg") | Some("jpeg") => image::ImageFormat::Jpeg,
                        _ => return Err(gltf::Error::UnsupportedImageEncoding),
                    },
                };
                let decoded = image::load_from_memory_with_format(&encoded, format)
                    .map_err(gltf::Error::Image)?;
                image_data(decoded)?
            }
            // A buffer view or a `data:` URI. gltf only resolves URIs when
            // given a base; this one is never used.
            source => gltf::image::Data::from_source(source, Some(Path::new("")), &buffers)?,
        };
        images.push(data);
    }

    Ok((document, buffers, images))
}

/// An external buffer or image URI, read through the vfs relative to the
/// file's directory: `file:` paths as written, relative ones percent-decoded,
/// any other scheme refused (gltf's rules).
fn read_uri(base: &Path, uri: &str) -> gltf::Result<Vec<u8>> {
    let path = if let Some(rest) = uri
        .strip_prefix("file://")
        .or_else(|| uri.strip_prefix("file:"))
    {
        PathBuf::from(rest)
    } else if uri.contains(':') {
        return Err(gltf::Error::UnsupportedScheme);
    } else {
        base.join(percent_decode(uri))
    };
    vfs::read(path).map_err(gltf::Error::Io)
}

/// `%XX` escapes decoded (`tire%20tread.png` -> `tire tread.png`), as gltf
/// does to a relative URI before opening it. A `%` not followed by two hex
/// digits stays as it is.
fn percent_decode(uri: &str) -> String {
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escape = bytes
            .get(i + 1..i + 3)
            .filter(|h| h.iter().all(u8::is_ascii_hexdigit));
        match (bytes[i], escape) {
            (b'%', Some(hex)) => {
                let hex = std::str::from_utf8(hex).unwrap_or("00");
                out.push(u8::from_str_radix(hex, 16).unwrap_or(0));
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A decoded image as gltf hands it over (its own constructor is private):
/// the pixel layout named by the variant, the raw bytes.
fn image_data(decoded: image::DynamicImage) -> gltf::Result<gltf::image::Data> {
    use gltf::image::Format;
    let format = match decoded {
        image::DynamicImage::ImageLuma8(_) => Format::R8,
        image::DynamicImage::ImageLumaA8(_) => Format::R8G8,
        image::DynamicImage::ImageRgb8(_) => Format::R8G8B8,
        image::DynamicImage::ImageRgba8(_) => Format::R8G8B8A8,
        image::DynamicImage::ImageLuma16(_) => Format::R16,
        image::DynamicImage::ImageLumaA16(_) => Format::R16G16,
        image::DynamicImage::ImageRgb16(_) => Format::R16G16B16,
        image::DynamicImage::ImageRgba16(_) => Format::R16G16B16A16,
        image::DynamicImage::ImageRgb32F(_) => Format::R32G32B32FLOAT,
        image::DynamicImage::ImageRgba32F(_) => Format::R32G32B32A32FLOAT,
        other => return Err(gltf::Error::UnsupportedImageFormat(other)),
    };
    let (width, height) = (decoded.width(), decoded.height());
    Ok(gltf::image::Data {
        pixels: decoded.into_bytes(),
        format,
        width,
        height,
    })
}

/// A texture's name for the cache: the glTF texture name, else its source
/// image's name (Blender names images but not textures — e.g. `tire_normal`,
/// which the texture cache also reads to pick a linear format for normal
/// maps), else `texture_<index>`.
fn texture_name(texture: gltf::Texture<'_>) -> String {
    texture
        .name()
        .map(String::from)
        .or_else(|| texture.source().name().map(String::from))
        .unwrap_or_else(|| format!("texture_{}", texture.index()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// While the memo is on (#329) a path decodes once, even if the file
    /// changes under it; off, every import reads the file again.
    #[test]
    fn memoized_imports_decode_a_path_once() {
        let gltf = |name: &str| {
            format!(
                r#"{{ "asset": {{ "version": "2.0" }}, "materials": [{{ "name": "{name}" }}] }}"#
            )
        };
        let path = std::env::temp_dir().join(format!("flint-memo-{}.gltf", std::process::id()));
        let material = |path: &Path| import_gltf(path).unwrap().materials[0].name.clone();
        std::fs::write(&path, gltf("first")).unwrap();
        memoize_imports(true);
        let first = material(&path);
        std::fs::write(&path, gltf("second")).unwrap();
        let kept = material(&path);
        memoize_imports(false);
        let fresh = material(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!((first.as_str(), kept.as_str()), ("first", "first"));
        assert_eq!(fresh, "second");
    }

    /// glTF `doubleSided` reaches the material (#623), and a material that
    /// doesn't say stays single-sided, glTF's default. The fixture is
    /// `tools/test-models/double_sided_card.py`'s.
    #[test]
    fn double_sided_is_read() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/models/DoubleSidedCard.glb"
        );
        let model = import_gltf(path).unwrap();
        let sides: Vec<_> = model
            .materials
            .iter()
            .map(|m| (m.name.as_str(), m.double_sided))
            .collect();
        assert_eq!(sides, [("two_sided", true), ("one_sided", false)]);
        assert!(!ImportedMaterial::default().double_sided);
    }

    /// A material with painted-on lights keeps its emissive map's name, the
    /// same name the texture is imported under, so the renderer can find it.
    #[test]
    fn the_emissive_texture_is_read() {
        // One 1x1 PNG, used as the emissive map of the only material.
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        let gltf = format!(
            r#"{{
                "asset": {{ "version": "2.0" }},
                "images": [{{ "uri": "data:image/png;base64,{png}", "name": "windows" }}],
                "textures": [{{ "source": 0 }}],
                "materials": [{{
                    "name": "tower",
                    "emissiveFactor": [1.0, 0.8, 0.5],
                    "emissiveTexture": {{ "index": 0 }}
                }}]
            }}"#
        );
        let path = std::env::temp_dir().join(format!("flint-emissive-{}.gltf", std::process::id()));
        std::fs::write(&path, gltf).unwrap();
        let result = import_gltf(&path);
        let _ = std::fs::remove_file(&path);
        let result = result.unwrap();

        let material = &result.materials[0];
        assert_eq!(material.emissive, [1.0, 0.8, 0.5]);
        assert_eq!(material.emissive_texture.as_deref(), Some("windows"));
        assert_eq!(result.textures[0].name, "windows");
        assert_eq!(material.base_color_texture, None);
    }

    /// A `.gltf` whose buffer and texture are separate files imports from a
    /// memory bundle, with the URIs resolved next to the model and
    /// percent-decoded, exactly as it would from disk.
    #[test]
    fn a_gltf_with_external_files_imports_from_a_memory_source() {
        use flint_core::vfs::MemorySource;
        use std::sync::Arc;

        // One triangle: three f32 positions, 36 bytes.
        let positions: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let bin: Vec<u8> = positions
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(2, 1, image::Rgba([255, 128, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let gltf = r#"{
            "asset": { "version": "2.0" },
            "scene": 0,
            "scenes": [{ "nodes": [0] }],
            "nodes": [{ "name": "tri", "mesh": 0 }],
            "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }],
            "buffers": [{ "uri": "tri%20data.bin", "byteLength": 36 }],
            "bufferViews": [{ "buffer": 0, "byteLength": 36 }],
            "accessors": [{
                "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0]
            }],
            "images": [{ "uri": "paint.png", "name": "paint" }],
            "textures": [{ "source": 0 }]
        }"#;

        let mut bundle = MemorySource::new();
        bundle.insert("models/tri.gltf", gltf);
        bundle.insert("models/tri data.bin", bin);
        bundle.insert("models/paint.png", png);
        let result = vfs::scoped(Arc::new(bundle), || import_gltf("models/tri.gltf"));
        let result = result.unwrap();

        assert_eq!(result.meshes.len(), 1);
        assert_eq!(result.meshes[0].positions, positions.to_vec());
        assert_eq!(result.textures[0].name, "paint");
        assert_eq!(
            (result.textures[0].width, result.textures[0].height),
            (2, 1)
        );
        assert_eq!(percent_decode("a%2fb%zz%"), "a/b%zz%");
    }

    /// A collider's triangles (#729): the geometry read skips the images,
    /// and each node's triangles are placed by its chain of transforms.
    #[test]
    fn the_triangles_are_placed_by_their_nodes_and_no_image_is_decoded() {
        use flint_core::vfs::MemorySource;
        use std::sync::Arc;

        let positions: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let bin: Vec<u8> = positions
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        // The same triangle twice: as it is, and under a parent moved 10 up
        // whose child is scaled 2 and turned a quarter about Z
        let gltf = r#"{
            "asset": { "version": "2.0" },
            "scene": 0,
            "scenes": [{ "nodes": [0, 1] }],
            "nodes": [
                { "name": "plain", "mesh": 0 },
                { "name": "lifted", "translation": [0, 10, 0], "children": [2] },
                { "name": "turned", "mesh": 0, "scale": [2, 2, 2],
                  "rotation": [0, 0, 0.70710678, 0.70710678] }
            ],
            "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }],
            "buffers": [{ "uri": "tri.bin", "byteLength": 36 }],
            "bufferViews": [{ "buffer": 0, "byteLength": 36 }],
            "accessors": [{
                "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0]
            }],
            "images": [{ "uri": "missing.png" }],
            "textures": [{ "source": 0 }]
        }"#;
        let mut bundle = MemorySource::new();
        bundle.insert("models/tri.gltf", gltf);
        bundle.insert("models/tri.bin", bin);
        let bundle = Arc::new(bundle);
        // The image isn't there: a full import fails, the geometry doesn't
        // read it
        assert!(vfs::scoped(bundle.clone(), || import_gltf("models/tri.gltf")).is_err());
        let result = vfs::scoped(bundle, || import_gltf_geometry("models/tri.gltf")).unwrap();
        assert!(result.textures.is_empty());

        let (points, triangles) = result.triangles();
        assert_eq!(triangles.len(), 2);
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5);
        let placed: Vec<[f32; 3]> = triangles
            .iter()
            .flat_map(|t| t.map(|i| points[i as usize]))
            .collect();
        let expect = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            // x axis turned to +y, scaled 2, lifted 10
            [0.0, 10.0, 0.0],
            [0.0, 12.0, 0.0],
            [-2.0, 10.0, 0.0],
        ];
        for p in expect {
            assert!(placed.iter().any(|q| near(*q, p)), "{p:?} in {placed:?}");
        }
    }

    /// A primitive with no `indices` (#1342): glTF draws it from its
    /// vertices in order, so its index list is `0..n`, not empty, and a
    /// primitive with no whole triangle is skipped rather than handed to
    /// the renderer as an empty index buffer. The fixture is
    /// `tools/test-models/unindexed.py`'s.
    #[test]
    fn a_primitive_with_no_indices_is_read_in_vertex_order() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/models/Unindexed.glb"
        );
        let result = import_gltf(path).unwrap();

        // The card's six vertices, two triangles; the two-vertex primitive
        // beside it is gone
        assert_eq!(result.meshes.len(), 1, "{:?}", result.meshes);
        let card = &result.meshes[0];
        assert_eq!(card.positions.len(), 6);
        assert_eq!(card.indices, (0..6).collect::<Vec<u32>>());
        assert!(card.has_triangles());
        assert_eq!(result.nodes[0].mesh_primitive_indices, [0]);

        // And a collider reads the same two triangles
        let (_, triangles) = result.triangles();
        assert_eq!(triangles, [[0, 1, 2], [3, 4, 5]]);
    }
}
