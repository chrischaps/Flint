//! Where a living prop's bones go (#1744): the rig package's render half,
//! `flint_rig::render::RigFeature`, which draws skinned meshes, through the
//! `[with.rig]` part (the `rig` feature). Living props are skinned, so a
//! build without the rig draws none, and the writes here go nowhere.

use flint_render::SceneRenderer;

/// The rig feature `renderer` draws skinned meshes with, if it has one.
#[cfg(feature = "rig")]
pub(crate) fn bones(renderer: &mut SceneRenderer) -> Option<&mut flint_rig::render::RigFeature> {
    renderer.feature_mut::<flint_rig::render::RigFeature>()
}

/// Without the rig: no skinned mesh draws, so nothing takes bones.
#[cfg(not(feature = "rig"))]
pub(crate) fn bones(_: &mut SceneRenderer) -> Option<&mut NoRig> {
    None
}

/// The rig feature's writers, standing in for a build without it.
#[cfg(not(feature = "rig"))]
pub(crate) enum NoRig {}

#[cfg(not(feature = "rig"))]
#[allow(clippy::too_many_arguments)]
impl NoRig {
    pub fn write_entity_bones(
        &mut self,
        _: &wgpu::Device,
        _: &wgpu::Queue,
        _: flint_core::EntityId,
        _: usize,
        _: &[[[f32; 4]; 4]],
    ) {
    }
    pub fn write_entity_shadow_bones(
        &mut self,
        _: &wgpu::Device,
        _: &wgpu::Queue,
        _: flint_core::EntityId,
        _: &[[[f32; 4]; 4]],
    ) {
    }
    pub fn write_entity_echo_bones(
        &mut self,
        _: &wgpu::Device,
        _: &wgpu::Queue,
        _: flint_core::EntityId,
        _: usize,
        _: f32,
        _: usize,
        _: &[[[f32; 4]; 4]],
    ) {
    }
    pub fn set_entity_echo_count(&mut self, _: flint_core::EntityId, _: usize) {}
    pub fn set_entity_echo_lighten(&mut self, _: flint_core::EntityId, _: bool) {}
    pub fn set_entity_part_tint(&mut self, _: flint_core::EntityId, _: usize, _: [f32; 3]) {}
    pub fn set_entity_part_softness(&mut self, _: flint_core::EntityId, _: usize, _: f32) {}
}
