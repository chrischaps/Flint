//! The skinned models the rig's feature holds (#1843): each asset's
//! sub-meshes in the core's skinned vertex format (ADR 0141 section 4) and
//! the one bone buffer they share. Loaded through the seam's model-load
//! point ([`FeatureModels`]), which the core's model loader offers every
//! skinned model before it uploads the model's static meshes too; until
//! #1843 they were the core mesh cache's `GpuSkinnedMesh`es.

use flint_render::feature::mesh::MAX_BONES;
use flint_render::feature::{FeatureModels, ImportResult, ModelCx, SkinnedVertex};
use flint_render::gpu_counts::{CountedBuffer, CountedDevice};
use std::collections::HashMap;
use std::sync::Arc;

/// A GPU-resident skinned mesh with bone buffer for skeletal animation
pub struct GpuSkinnedMesh {
    /// Shared by every draw of the mesh: skinning happens in the vertex
    /// shader, so no draw needs geometry of its own (#121).
    pub vertex_buffer: Arc<CountedBuffer>,
    pub index_buffer: Arc<CountedBuffer>,
    pub index_count: u32,
    pub material: flint_render::feature::ImportedMaterial,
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

/// Every skinned model the feature holds, by asset name.
#[derive(Default)]
pub struct SkinnedModels {
    meshes: HashMap<String, Vec<GpuSkinnedMesh>>,
}

impl SkinnedModels {
    /// An asset's skinned sub-meshes.
    pub fn get(&self, name: &str) -> Option<&[GpuSkinnedMesh]> {
        self.meshes.get(name).map(Vec::as_slice)
    }

    /// The bone buffer an asset's sub-meshes share.
    pub fn asset_bones(&self, name: &str) -> Option<&Arc<CountedBuffer>> {
        self.meshes
            .get(name)
            .and_then(|m| m.first())
            .map(|m| &m.bone_buffer)
    }
}

/// The bounds of `positions`; all zeros when there are none.
fn position_bounds(positions: &[[f32; 3]]) -> ([f32; 3], [f32; 3]) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    if positions.is_empty() {
        return ([0.0; 3], [0.0; 3]);
    }
    for p in positions {
        for i in 0..3 {
            min[i] = min[i].min(p[i]);
            max[i] = max[i].max(p[i]);
        }
    }
    (min, max)
}

/// `import`'s skinned meshes uploaded as `name`: each mesh with triangles,
/// joints and weights, in the skinned vertex format, all reading one bone
/// buffer of identity matrices. Empty when it has none.
fn upload(cx: &ModelCx<'_>, name: &str, import: &ImportResult) -> Vec<GpuSkinnedMesh> {
    let device = cx.device;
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

    import
        .meshes
        .iter()
        .filter(|mesh| {
            mesh.has_triangles() && mesh.joint_indices.is_some() && mesh.joint_weights.is_some()
        })
        .map(|mesh| {
            let material = cx.material(mesh.material_index);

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

            let vertex_buffer = cx.geometry_buffer(
                &format!("{} Skinned Vertex Buffer", name),
                bytemuck::cast_slice(&vertices),
                wgpu::BufferUsages::VERTEX,
            );

            let index_buffer = cx.geometry_buffer(
                &format!("{} Skinned Index Buffer", name),
                &index_data,
                wgpu::BufferUsages::INDEX,
            );

            let bone_bind_group = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                layout: cx.layouts.bones,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: bone_buffer.as_entire_binding(),
                }],
                label: Some(&format!("{} Bone Bind Group", name)),
            });

            let (aabb_min, aabb_max) = position_bounds(&mesh.positions);
            GpuSkinnedMesh {
                vertex_buffer,
                index_buffer,
                index_count: mesh.indices.len() as u32,
                material,
                bone_buffer: bone_buffer.clone(),
                bone_bind_group,
                skin_index,
                aabb_min,
                aabb_max,
                index_data,
            }
        })
        .collect()
}

impl FeatureModels for SkinnedModels {
    fn load_model(&mut self, cx: &ModelCx<'_>, name: &str, import: &ImportResult) -> bool {
        let meshes = upload(cx, name, import);
        if meshes.is_empty() {
            return false;
        }
        self.meshes.insert(name.to_string(), meshes);
        true
    }

    fn unload_model(&mut self, name: &str) -> bool {
        self.meshes.remove(name).is_some()
    }

    fn holds_model(&self, name: &str) -> bool {
        self.meshes.contains_key(name)
    }

    fn model_names(&self) -> Vec<String> {
        self.meshes.keys().cloned().collect()
    }

    fn clear_models(&mut self) {
        self.meshes.clear();
    }

    fn name_meshes(&self, name: &mut dyn FnMut(usize, &str, usize, &str)) {
        for (asset, meshes) in &self.meshes {
            for (i, m) in meshes.iter().enumerate() {
                name(
                    Arc::as_ptr(&m.vertex_buffer) as usize,
                    asset,
                    i,
                    &m.material.name,
                );
            }
        }
    }

    fn model_bytes(&self) -> u64 {
        let mut bytes = 0u64;
        for subs in self.meshes.values() {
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
}
