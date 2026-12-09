//! What a render feature that draws a model's meshes builds its draws with
//! (#1744, ADR 0141 sections 3 and 4): the core's own material reading and
//! bind cache, lent through [`PrepareCx`](super::PrepareCx), so a model a
//! feature draws (a skinned one, rig's) takes its entity's `material` and
//! `material_overrides` exactly as the core's model draws do, and shares
//! their transform arena and materials.
//!
//! A feature reads one sub-mesh's [`ModelMaterial`] with
//! [`PrepareCx::model_material`](super::PrepareCx::model_material), changes
//! what is its own to change (rig's part tints and soft edges), then takes
//! the binds with [`PrepareCx::mesh_binds`](super::PrepareCx::mesh_binds):
//! a transform slot the core writes for each camera and a material shared
//! by content, both kept while an item carries them in
//! [`MeshRef::kept`](super::MeshRef::kept).

use super::{Aabb, Blend, KeptBinds};
use std::sync::Arc;

pub use crate::pipeline::{
    BlendMode, MaterialUniforms, ADDITIVE_BLEND, LIGHTEN_BLEND, MAX_BONES, MULTIPLY_BLEND,
};
pub use crate::primitives::triangles_to_wireframe_indices;
pub use crate::wooze_pipeline::WoozePipelineSet;

/// The draw cache's key bit a feature's draws take (`(entity, FEATURE_KEY
/// | n)`), which keeps them apart from the core's own draws of an entity.
pub const FEATURE_KEY: u32 = 1 << 31;

/// One sub-mesh's material as the core reads a model's: the import's,
/// under its entity's `material` component and `material_overrides` (the
/// entity and then its parents), its textures from the core's cache.
#[derive(Clone)]
pub struct ModelMaterial {
    /// Its uniforms, ready but for what the feature adds.
    pub uniforms: MaterialUniforms,
    /// The base colour it draws with (the override's, else the import's).
    pub base_color: [f32; 4],
    /// It lets what's behind show: an opacity, an alpha, a blend mode or
    /// a glTF `BLEND` says so.
    pub see_through: bool,
    /// The entity's `material.cast_shadows` (ADR 0100).
    pub casts_shadow: bool,
    pub(crate) blend_mode: crate::pipeline::BlendMode,
    /// The texture cache's names: base colour, normal, metallic-roughness,
    /// emissive.
    pub(crate) textures: [Option<String>; 4],
}

impl ModelMaterial {
    /// How a draw of it goes on: opaque, or its material's blend when
    /// `transparent`.
    pub fn blend(&self, transparent: bool) -> Blend {
        Blend::of_mesh(transparent, self.blend_mode)
    }

    /// The bytes a material is shared by: its uniforms and its textures'
    /// names, as the core's model draws key theirs.
    pub fn key(&self) -> u64 {
        let name = |i: usize| self.textures[i].as_deref().unwrap_or("").as_bytes();
        crate::scene_renderer::hash_parts(&[
            bytemuck::bytes_of(&self.uniforms),
            name(0),
            name(1),
            name(2),
            name(3),
        ])
    }
}

/// The binds of one mesh draw: what its passes bind, and what the core
/// keeps ([`MeshRef::kept`](super::MeshRef::kept)).
pub struct MeshBinds {
    pub transform: Arc<wgpu::BindGroup>,
    pub material: Arc<wgpu::BindGroup>,
    pub kept: KeptBinds,
}

impl KeptBinds {
    /// The key its material is shared under ([`ModelMaterial::key`]).
    pub fn material_key(&self) -> u64 {
        self.material_key
    }
}

/// FNV-1a over a few byte slices, the key the core's caches use.
pub fn hash_parts(parts: &[&[u8]]) -> u64 {
    crate::scene_renderer::hash_parts(parts)
}

/// The world box around a local box under `model` (column-major), exact
/// for the transformed box.
pub fn transform_aabb(model: &[[f32; 4]; 4], min: [f32; 3], max: [f32; 3]) -> Aabb {
    crate::scene_renderer::transform_aabb(model, min, max)
}

/// The inverse transpose of a model matrix's upper 3x3, in a 4x4: what a
/// transform's normals are turned by.
pub fn inverse_transpose(model: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    crate::scene_renderer::mat4_inv_transpose(model)
}
