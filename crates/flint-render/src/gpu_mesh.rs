//! GPU mesh cache — uploads imported meshes to GPU buffers

use crate::gpu_counts::{CountedBuffer, CountedDevice};
use crate::pipeline::MAX_BONES;
use crate::primitives::{SkinnedVertex, Vertex};
use flint_import::{ImportResult, ImportedMaterial};
use std::collections::HashMap;
use std::sync::Arc;

/// The label [`crate::pipeline_cache`] counts kept mesh buffers under.
pub const KEPT_GEOMETRY_LABEL: &str = "Geometry";

/// A mesh's vertex or index buffer made from `contents`, or, while
/// [`crate::pipeline_cache`] is on (`flint goldens` in one process), the
/// one an earlier renderer on this device made from the same bytes (#961).
/// On WARP the skinned YBot's 3.5 MB took 0.57 s to reach the device, every
/// case that drew it. Only buffers nothing can write are kept: `VERTEX` or
/// `INDEX` usage alone, no `COPY_DST`, so a kept one is the bytes it was made
/// from for every renderer that draws it.
fn geometry_buffer(
    device: &wgpu::Device,
    label: &str,
    contents: &[u8],
    usage: wgpu::BufferUsages,
) -> Arc<CountedBuffer> {
    debug_assert!(
        (wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::INDEX).contains(usage),
        "only geometry nothing writes is kept: {usage:?}"
    );
    let make = || {
        device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents,
            usage,
        })
    };
    if !crate::pipeline_cache::enabled() {
        return Arc::new(make());
    }
    let parts = (usage, contents.len(), flint_pixels::fingerprint(contents));
    crate::pipeline_cache::shared(device, KEPT_GEOMETRY_LABEL, parts, make)
}

/// A single GPU-resident mesh primitive with its material data
pub struct GpuMesh {
    /// Shared with every draw call that renders this mesh: static geometry
    /// is never written after upload, so entities hold `Arc` clones instead
    /// of re-uploading a private copy every frame.
    pub vertex_buffer: Arc<CountedBuffer>,
    pub index_buffer: Arc<CountedBuffer>,
    pub index_count: u32,
    pub material: ImportedMaterial,
    /// Local-space bounds of the vertices, for frustum culling.
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
    /// The camera distances this mesh draws at (its glTF `extras.flint_lod`);
    /// `None` draws at every distance.
    pub lod: Option<flint_import::LodBand>,
    // Keep raw data for creating per-entity copies
    vertex_data: Vec<u8>,
    index_data: Vec<u8>,
}

/// Local-space bounds of `vertices`; all zeros when there are none.
pub fn vertex_bounds(vertices: &[Vertex]) -> ([f32; 3], [f32; 3]) {
    bounds_of(vertices.iter().map(|v| v.position))
}

/// [`vertex_bounds`] of bare positions.
pub fn position_bounds(positions: &[[f32; 3]]) -> ([f32; 3], [f32; 3]) {
    bounds_of(positions.iter().copied())
}

fn bounds_of(positions: impl Iterator<Item = [f32; 3]>) -> ([f32; 3], [f32; 3]) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for p in positions {
        any = true;
        for i in 0..3 {
            min[i] = min[i].min(p[i]);
            max[i] = max[i].max(p[i]);
        }
    }
    if !any {
        return ([0.0; 3], [0.0; 3]);
    }
    (min, max)
}

impl GpuMesh {
    /// Create a copy of the vertex buffer for a new draw call
    pub fn create_vertex_buffer_copy(&self, device: &wgpu::Device) -> CountedBuffer {
        device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
            label: Some("Imported Vertex Buffer Copy"),
            contents: &self.vertex_data,
            usage: wgpu::BufferUsages::VERTEX,
        })
    }

    /// Create a copy of the index buffer for a new draw call
    pub fn create_index_buffer_copy(&self, device: &wgpu::Device) -> CountedBuffer {
        device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
            label: Some("Imported Index Buffer Copy"),
            contents: &self.index_data,
            usage: wgpu::BufferUsages::INDEX,
        })
    }

    /// Reinterpret the raw index data as a slice of u32 triangle indices
    pub fn triangle_indices(&self) -> Vec<u32> {
        bytemuck::cast_slice::<u8, u32>(&self.index_data).to_vec()
    }

    /// Reinterpret the raw vertex data as a slice of Vertex structs
    pub fn vertices(&self) -> Vec<Vertex> {
        bytemuck::cast_slice::<u8, Vertex>(&self.vertex_data).to_vec()
    }
}

/// A GPU-resident skinned mesh with bone buffer for skeletal animation
pub struct GpuSkinnedMesh {
    /// Shared by every draw of the mesh: skinning happens in the vertex
    /// shader, so no draw needs geometry of its own (#121).
    pub vertex_buffer: Arc<CountedBuffer>,
    pub index_buffer: Arc<CountedBuffer>,
    pub index_count: u32,
    pub material: ImportedMaterial,
    /// The asset's bone matrices, one buffer for all its sub-meshes: they
    /// were always written alike, and Float's body was 72 writes a frame
    /// (#139).
    pub bone_buffer: Arc<CountedBuffer>,
    pub bone_bind_group: wgpu::BindGroup,
    pub skin_index: usize,
    /// The bind-pose positions' bounds, in the mesh's own space.
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
    index_data: Vec<u8>,
}

impl GpuSkinnedMesh {
    /// Reinterpret the raw index data as a slice of u32 triangle indices
    pub fn triangle_indices(&self) -> Vec<u32> {
        bytemuck::cast_slice::<u8, u32>(&self.index_data).to_vec()
    }
}

/// Cache of imported meshes uploaded to the GPU, keyed by asset name
#[derive(Default)]
pub struct MeshCache {
    meshes: HashMap<String, Vec<GpuMesh>>,
    skinned_meshes: HashMap<String, Vec<GpuSkinnedMesh>>,
    /// Names whose mesh was made at runtime (procgen, an extension), not
    /// imported from a file: the model loader leaves these alone.
    procedural: std::collections::HashSet<String>,
    /// Moves with every change to what the cache holds (#1831): see
    /// [`Self::stamp`].
    stamp: u64,
}

impl MeshCache {
    /// A stamp new to the process, taken each time a mesh is uploaded,
    /// replaced, lent out to change or removed. Two equal readings mean
    /// every mesh is the one it was, so extraction keeps a still entity's
    /// draws (#1831).
    pub fn stamp(&self) -> u64 {
        self.stamp
    }

    fn changed(&mut self) {
        self.stamp = crate::cache_stamp::next();
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// Upload an imported model's meshes to the GPU
    pub fn upload_imported(
        &mut self,
        device: &wgpu::Device,
        name: &str,
        import_result: &ImportResult,
        default_color: [f32; 4],
    ) {
        let default_material = ImportedMaterial {
            name: "default".to_string(),
            base_color: default_color,
            metallic: 0.0,
            roughness: 0.5,
            base_color_texture: None,
            normal_texture: None,
            metallic_roughness_texture: None,
            use_vertex_color: false,
            alpha_mode: flint_import::AlphaMode::Opaque,
            alpha_cutoff: 0.5,
            ..Default::default()
        };

        // A mesh with no triangle would be an empty index buffer, which
        // panics the first pass that binds it (#1342): it isn't uploaded.
        let gpu_meshes: Vec<GpuMesh> = import_result
            .meshes
            .iter()
            .filter(|mesh| mesh.has_triangles())
            .map(|mesh| {
                let material = mesh
                    .material_index
                    .and_then(|i| import_result.materials.get(i))
                    .cloned()
                    .unwrap_or_else(|| default_material.clone());

                let vertex_count = mesh.positions.len();
                let vertices: Vec<Vertex> = (0..vertex_count)
                    .map(|i| {
                        let position = mesh.positions[i];
                        let normal = if i < mesh.normals.len() {
                            mesh.normals[i]
                        } else {
                            [0.0, 1.0, 0.0]
                        };
                        let uv = if i < mesh.uvs.len() {
                            mesh.uvs[i]
                        } else {
                            [0.0, 0.0]
                        };

                        Vertex {
                            position,
                            normal,
                            color: material.base_color,
                            uv,
                        }
                    })
                    .collect();

                let vertex_data = bytemuck::cast_slice(&vertices).to_vec();
                let index_data = bytemuck::cast_slice(&mesh.indices).to_vec();

                let vertex_buffer = geometry_buffer(
                    device,
                    &format!("{} Vertex Buffer", name),
                    &vertex_data,
                    wgpu::BufferUsages::VERTEX,
                );

                let index_buffer = geometry_buffer(
                    device,
                    &format!("{} Index Buffer", name),
                    &index_data,
                    wgpu::BufferUsages::INDEX,
                );

                let (aabb_min, aabb_max) = vertex_bounds(&vertices);
                GpuMesh {
                    vertex_buffer,
                    index_buffer,
                    index_count: mesh.indices.len() as u32,
                    material,
                    aabb_min,
                    aabb_max,
                    lod: mesh.lod,
                    vertex_data,
                    index_data,
                }
            })
            .collect();

        self.procedural.remove(name);
        self.changed();
        self.meshes.insert(name.to_string(), gpu_meshes);
    }

    /// Upload a subset of an imported model's meshes to the GPU, identified by mesh indices.
    /// Used to upload individual node's primitives under a node-specific cache key.
    /// If `bake_transform` is provided, vertex positions and normals are transformed
    /// by the given 4x4 column-major matrix before upload (used to flatten hierarchies
    /// with non-uniform scale during multi-node GLB expansion).
    pub fn upload_mesh_subset(
        &mut self,
        device: &wgpu::Device,
        name: &str,
        import_result: &ImportResult,
        mesh_indices: &[usize],
        default_color: [f32; 4],
        bake_transform: Option<&[[f32; 4]; 4]>,
    ) {
        // Compute the normal matrix (inverse-transpose of upper-left 3x3) if baking
        let normal_mat = bake_transform.map(|m| {
            let a = m[0][0];
            let b = m[1][0];
            let c = m[2][0];
            let d = m[0][1];
            let e = m[1][1];
            let f = m[2][1];
            let g = m[0][2];
            let h = m[1][2];
            let i = m[2][2];
            let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
            let inv_det = if det.abs() > 1e-10 { 1.0 / det } else { 1.0 };
            // Cofactor matrix rows (= inverse-transpose columns)
            [
                [
                    (e * i - f * h) * inv_det,
                    (f * g - d * i) * inv_det,
                    (d * h - e * g) * inv_det,
                ],
                [
                    (c * h - b * i) * inv_det,
                    (a * i - c * g) * inv_det,
                    (b * g - a * h) * inv_det,
                ],
                [
                    (b * f - c * e) * inv_det,
                    (c * d - a * f) * inv_det,
                    (a * e - b * d) * inv_det,
                ],
            ]
        });

        let default_material = ImportedMaterial {
            name: "default".to_string(),
            base_color: default_color,
            metallic: 0.0,
            roughness: 0.5,
            base_color_texture: None,
            normal_texture: None,
            metallic_roughness_texture: None,
            use_vertex_color: false,
            alpha_mode: flint_import::AlphaMode::Opaque,
            alpha_cutoff: 0.5,
            ..Default::default()
        };

        let gpu_meshes: Vec<GpuMesh> = mesh_indices
            .iter()
            .filter_map(|&idx| import_result.meshes.get(idx))
            .filter(|mesh| mesh.has_triangles())
            .map(|mesh| {
                let material = mesh
                    .material_index
                    .and_then(|i| import_result.materials.get(i))
                    .cloned()
                    .unwrap_or_else(|| default_material.clone());

                let vertex_count = mesh.positions.len();
                let vertices: Vec<Vertex> = (0..vertex_count)
                    .map(|i| {
                        let mut position = mesh.positions[i];
                        let mut normal = if i < mesh.normals.len() {
                            mesh.normals[i]
                        } else {
                            [0.0, 1.0, 0.0]
                        };
                        let uv = if i < mesh.uvs.len() {
                            mesh.uvs[i]
                        } else {
                            [0.0, 0.0]
                        };

                        // Bake transform into vertex data if provided
                        if let Some(m) = bake_transform {
                            let [px, py, pz] = position;
                            position = [
                                m[0][0] * px + m[1][0] * py + m[2][0] * pz + m[3][0],
                                m[0][1] * px + m[1][1] * py + m[2][1] * pz + m[3][1],
                                m[0][2] * px + m[1][2] * py + m[2][2] * pz + m[3][2],
                            ];
                        }
                        if let Some(nm) = &normal_mat {
                            let [nx, ny, nz] = normal;
                            let tnx = nm[0][0] * nx + nm[1][0] * ny + nm[2][0] * nz;
                            let tny = nm[0][1] * nx + nm[1][1] * ny + nm[2][1] * nz;
                            let tnz = nm[0][2] * nx + nm[1][2] * ny + nm[2][2] * nz;
                            let len = (tnx * tnx + tny * tny + tnz * tnz).sqrt();
                            if len > 1e-6 {
                                normal = [tnx / len, tny / len, tnz / len];
                            }
                        }

                        Vertex {
                            position,
                            normal,
                            color: material.base_color,
                            uv,
                        }
                    })
                    .collect();

                let vertex_data = bytemuck::cast_slice(&vertices).to_vec();
                let index_data = bytemuck::cast_slice(&mesh.indices).to_vec();

                let vertex_buffer = geometry_buffer(
                    device,
                    &format!("{} Vertex Buffer", name),
                    &vertex_data,
                    wgpu::BufferUsages::VERTEX,
                );

                let index_buffer = geometry_buffer(
                    device,
                    &format!("{} Index Buffer", name),
                    &index_data,
                    wgpu::BufferUsages::INDEX,
                );

                let (aabb_min, aabb_max) = vertex_bounds(&vertices);
                GpuMesh {
                    vertex_buffer,
                    index_buffer,
                    index_count: mesh.indices.len() as u32,
                    material,
                    aabb_min,
                    aabb_max,
                    lod: mesh.lod,
                    vertex_data,
                    index_data,
                }
            })
            .collect();

        self.procedural.remove(name);
        self.changed();
        self.meshes.insert(name.to_string(), gpu_meshes);
    }

    /// Get cached GPU meshes by asset name
    pub fn get(&self, name: &str) -> Option<&Vec<GpuMesh>> {
        self.meshes.get(name)
    }

    /// Get mutable reference to cached GPU meshes by asset name
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Vec<GpuMesh>> {
        self.changed();
        self.meshes.get_mut(name)
    }

    /// Check if a model is already cached
    pub fn contains(&self, name: &str) -> bool {
        self.meshes.contains_key(name) || self.skinned_meshes.contains_key(name)
    }

    /// Upload skinned meshes from an imported model to the GPU
    pub fn upload_skinned(
        &mut self,
        device: &wgpu::Device,
        name: &str,
        import_result: &ImportResult,
        default_color: [f32; 4],
        bone_bind_group_layout: &wgpu::BindGroupLayout,
    ) {
        let default_material = ImportedMaterial {
            name: "default".to_string(),
            base_color: default_color,
            metallic: 0.0,
            roughness: 0.5,
            base_color_texture: None,
            normal_texture: None,
            metallic_roughness_texture: None,
            use_vertex_color: false,
            alpha_mode: flint_import::AlphaMode::Opaque,
            alpha_cutoff: 0.5,
            ..Default::default()
        };

        let identity_bones: Vec<[[f32; 4]; 4]> = vec![
            [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ];
            MAX_BONES
        ];
        // Create bone storage buffer initialized to identity
        let bone_buffer = Arc::new(device.create_buffer_init_counted(
            &wgpu::util::BufferInitDescriptor {
                label: Some(&format!("{} Bone Buffer", name)),
                contents: bytemuck::cast_slice(&identity_bones),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            },
        ));

        let gpu_skinned: Vec<GpuSkinnedMesh> = import_result
            .meshes
            .iter()
            .filter(|mesh| {
                mesh.has_triangles() && mesh.joint_indices.is_some() && mesh.joint_weights.is_some()
            })
            .map(|mesh| {
                let material = mesh
                    .material_index
                    .and_then(|i| import_result.materials.get(i))
                    .cloned()
                    .unwrap_or_else(|| default_material.clone());

                let skin_index = mesh.skin_index.unwrap_or(0);
                let vertex_count = mesh.positions.len();
                let joints = mesh.joint_indices.as_ref().unwrap();
                let weights = mesh.joint_weights.as_ref().unwrap();

                let vertices: Vec<SkinnedVertex> = (0..vertex_count)
                    .map(|i| {
                        let position = mesh.positions[i];
                        let normal = if i < mesh.normals.len() {
                            mesh.normals[i]
                        } else {
                            [0.0, 1.0, 0.0]
                        };
                        let uv = if i < mesh.uvs.len() {
                            mesh.uvs[i]
                        } else {
                            [0.0, 0.0]
                        };
                        let ji = if i < joints.len() {
                            [
                                joints[i][0] as u32,
                                joints[i][1] as u32,
                                joints[i][2] as u32,
                                joints[i][3] as u32,
                            ]
                        } else {
                            [0, 0, 0, 0]
                        };
                        let jw = if i < weights.len() {
                            weights[i]
                        } else {
                            [1.0, 0.0, 0.0, 0.0]
                        };

                        SkinnedVertex {
                            position,
                            normal,
                            color: material.base_color,
                            uv,
                            joint_indices: ji,
                            joint_weights: jw,
                        }
                    })
                    .collect();

                let index_data = bytemuck::cast_slice(&mesh.indices).to_vec();

                let vertex_buffer = geometry_buffer(
                    device,
                    &format!("{} Skinned Vertex Buffer", name),
                    bytemuck::cast_slice(&vertices),
                    wgpu::BufferUsages::VERTEX,
                );

                let index_buffer = geometry_buffer(
                    device,
                    &format!("{} Skinned Index Buffer", name),
                    &index_data,
                    wgpu::BufferUsages::INDEX,
                );

                let bone_bind_group =
                    device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                        layout: bone_bind_group_layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: bone_buffer.as_entire_binding(),
                        }],
                        label: Some(&format!("{} Bone Bind Group", name)),
                    });

                GpuSkinnedMesh {
                    vertex_buffer,
                    index_buffer,
                    index_count: mesh.indices.len() as u32,
                    material,
                    bone_buffer: bone_buffer.clone(),
                    bone_bind_group,
                    skin_index,
                    aabb_min: position_bounds(&mesh.positions).0,
                    aabb_max: position_bounds(&mesh.positions).1,
                    index_data,
                }
            })
            .collect();

        if !gpu_skinned.is_empty() {
            self.changed();
            self.skinned_meshes.insert(name.to_string(), gpu_skinned);
        }
    }

    /// Get cached skinned GPU meshes by asset name
    pub fn get_skinned(&self, name: &str) -> Option<&Vec<GpuSkinnedMesh>> {
        self.skinned_meshes.get(name)
    }

    /// Get mutable reference to skinned GPU meshes (for bone buffer updates)
    /// No stamp (#1831): bones change here, and no kept draw is skinned.
    pub fn get_skinned_mut(&mut self, name: &str) -> Option<&mut Vec<GpuSkinnedMesh>> {
        self.skinned_meshes.get_mut(name)
    }

    /// Upload a procedural mesh from raw vertex/index data to the GPU,
    /// replacing any mesh already cached under `name`.
    pub fn upload_procedural(
        &mut self,
        device: &wgpu::Device,
        name: &str,
        vertices: &[Vertex],
        indices: &[u32],
        material: ImportedMaterial,
    ) {
        self.upload_procedural_parts(
            device,
            name,
            vec![(vertices.to_vec(), indices.to_vec(), material)],
        );
    }

    /// Upload a procedural mesh made of several parts, each with its own
    /// material (a tree's bark and leaves), all under `name`, replacing any
    /// mesh already cached there. Draws the way a multi-primitive glTF does.
    pub fn upload_procedural_parts(
        &mut self,
        device: &wgpu::Device,
        name: &str,
        parts: Vec<(Vec<Vertex>, Vec<u32>, ImportedMaterial)>,
    ) {
        let meshes = parts
            .into_iter()
            .map(|(vertices, indices, material)| {
                Self::procedural_gpu_mesh(device, name, &vertices, &indices, material)
            })
            .collect();
        // Replacing drops the old buffers here; draw lists still holding
        // them let go at the next `update_from_world`.
        self.procedural.insert(name.to_string());
        self.changed();
        self.meshes.insert(name.to_string(), meshes);
    }

    /// Every cached mesh's vertex buffer by address, with its asset name,
    /// its index among that asset's meshes and its material's name: what a
    /// frame's description names a draw's mesh by (#1084).
    pub(crate) fn names_by_buffer(&self) -> HashMap<usize, (String, usize, String)> {
        let plain = self.meshes.iter().flat_map(|(name, meshes)| {
            meshes.iter().enumerate().map(move |(i, m)| {
                let key = Arc::as_ptr(&m.vertex_buffer) as usize;
                (key, (name.clone(), i, m.material.name.clone()))
            })
        });
        let skinned = self.skinned_meshes.iter().flat_map(|(name, meshes)| {
            meshes.iter().enumerate().map(move |(i, m)| {
                let key = Arc::as_ptr(&m.vertex_buffer) as usize;
                (key, (name.clone(), i, m.material.name.clone()))
            })
        });
        plain.chain(skinned).collect()
    }

    /// Whether `name` was uploaded procedurally (from vertex data, not a file).
    pub fn is_procedural(&self, name: &str) -> bool {
        self.procedural.contains(name)
    }

    fn procedural_gpu_mesh(
        device: &wgpu::Device,
        name: &str,
        vertices: &[Vertex],
        indices: &[u32],
        material: ImportedMaterial,
    ) -> GpuMesh {
        let vertex_data = bytemuck::cast_slice(vertices).to_vec();
        let index_data = bytemuck::cast_slice(indices).to_vec();

        // Never kept (#961): a host replaces a procedural mesh at run time
        // (a living prop, a sweep), and a cache keyed by its bytes would
        // keep every version
        let vertex_buffer = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
            label: Some(&format!("{} Procedural Vertex Buffer", name)),
            contents: &vertex_data,
            usage: wgpu::BufferUsages::VERTEX,
        });

        let index_buffer = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
            label: Some(&format!("{} Procedural Index Buffer", name)),
            contents: &index_data,
            usage: wgpu::BufferUsages::INDEX,
        });

        let (aabb_min, aabb_max) = vertex_bounds(vertices);
        GpuMesh {
            vertex_buffer: Arc::new(vertex_buffer),
            index_buffer: Arc::new(index_buffer),
            index_count: indices.len() as u32,
            material,
            aabb_min,
            aabb_max,
            lod: None,
            vertex_data,
            index_data,
        }
    }

    /// Remove a mesh (static and skinned) by name. Returns whether it
    /// existed. Its GPU buffers are freed once the current frame's draw
    /// lists, which still hold them, are rebuilt.
    pub fn remove(&mut self, name: &str) -> bool {
        self.changed();
        self.procedural.remove(name);
        let had_static = self.meshes.remove(name).is_some();
        let had_skinned = self.skinned_meshes.remove(name).is_some();
        had_static || had_skinned
    }

    /// The vertex, index and bone buffers held, bytes (#1091). A buffer two
    /// sub-meshes share (a skinned asset's one bone buffer) counts once.
    pub fn buffer_bytes(&self) -> u64 {
        let mut bytes = 0u64;
        for subs in self.meshes.values() {
            for m in subs {
                bytes += m.vertex_buffer.size() + m.index_buffer.size();
            }
        }
        for subs in self.skinned_meshes.values() {
            for (i, m) in subs.iter().enumerate() {
                bytes += m.vertex_buffer.size() + m.index_buffer.size();
                // An asset's sub-meshes share its first one's bone buffer
                // (#139); one that doesn't counts its own
                if i == 0 || !Arc::ptr_eq(&m.bone_buffer, &subs[0].bone_buffer) {
                    bytes += m.bone_buffer.size();
                }
            }
        }
        bytes
    }

    /// Number of named meshes (static and skinned) in the cache.
    pub fn len(&self) -> usize {
        self.meshes.len() + self.skinned_meshes.len()
    }

    /// Whether the cache holds no meshes.
    pub fn is_empty(&self) -> bool {
        self.meshes.is_empty() && self.skinned_meshes.is_empty()
    }

    /// Check if a model has skinned meshes cached
    pub fn contains_skinned(&self, name: &str) -> bool {
        self.skinned_meshes.contains_key(name)
    }

    /// Clear all cached meshes (static and skinned)
    pub fn clear(&mut self) {
        self.changed();
        self.meshes.clear();
        self.procedural.clear();
        self.skinned_meshes.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertex_bounds_span_every_position() {
        let v = |p: [f32; 3]| Vertex {
            position: p,
            normal: [0.0, 1.0, 0.0],
            color: [1.0; 4],
            uv: [0.0; 2],
        };
        let (min, max) = vertex_bounds(&[v([1.0, -2.0, 3.0]), v([-4.0, 5.0, 0.5])]);
        assert_eq!(min, [-4.0, -2.0, 0.5]);
        assert_eq!(max, [1.0, 5.0, 3.0]);
        assert_eq!(vertex_bounds(&[]), ([0.0; 3], [0.0; 3]));
    }
}
