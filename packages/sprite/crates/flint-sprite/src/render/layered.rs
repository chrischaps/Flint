//! The sprite package's 2D-draw point (ADR 0141 decision 16, #1665): a
//! draw of another package's that goes between the sprite batches by
//! `sprite.layer`, as #1625's 2D skinned sprites (`rig-2d`) will.
//!
//! The seam's band ranks can't place a draw between two batches of
//! different layers, so the sprite feature offers its own point. A package
//! adds a [`Layered2d`] to the renderer's [`SpriteFeature`] (through
//! `renderer.feature_mut::<SpriteFeature>()`, its player part's own reach:
//! it requires `sprite`), and each frame says which of its draws sit on
//! which layer ([`LayerDraw`]). The batches are split at those layers, and
//! a draw on layer `L` comes after every sprite on a layer at or under `L`
//! and before those over it. With none added, the batches and their order
//! are what they were, byte for byte.
//!
//! A layered draw binds group 0 as the sprites do, the 2D view
//! ([`Layered2dPass::view`], whose layout [`Layered2dBuild::view_layout`]
//! hands its pipelines), and its own groups 1 to 3. It is listed among the
//! batches (the frame's description, a replay's draw limit and timer).
//!
//! [`SpriteFeature`]: super::SpriteFeature

use flint_ecs::FlintWorld;
use flint_render::feature::{CameraCx, PrepareCx};
use std::any::Any;
use std::ops::Range;

/// A package's 2D draws among the sprite layers.
pub trait Layered2d: Any + Send {
    /// What its draws are in a frame's description and stats.
    fn name(&self) -> &'static str;
    /// The pipeline a frame's description names.
    fn pipeline_name(&self) -> &'static str;
    /// Build its pipelines at the scene's sample count: at every
    /// `build_pipelines` of the sprite feature, and the first frame after
    /// it is added.
    fn build(&mut self, cx: &Layered2dBuild<'_>);
    /// This frame's draws, each on a sprite layer, into `draws`.
    fn prepare(&mut self, cx: &mut PrepareCx<'_>, world: &FlintWorld, draws: &mut Vec<LayerDraw>);
    /// A camera's uniforms, before the pass.
    fn camera(&mut self, cx: &CameraCx<'_>);
    /// Draw its draw `index` ([`LayerDraw::index`]), group 0 bound to the
    /// 2D view. It sets its own pipeline, through
    /// [`Layered2dPass::set_pipeline`], and groups 1 to 3.
    fn draw(&self, index: u32, cx: &mut Layered2dPass<'_, '_>);
}

/// One draw of a [`Layered2d`] this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerDraw {
    /// The sprite layer it draws on (`sprite.layer`: higher is in front).
    pub layer: i32,
    /// Its own draw number, handed back to [`Layered2d::draw`].
    pub index: u32,
    pub instances: u32,
    pub triangles: u32,
}

/// What a [`Layered2d`] builds its pipelines against.
pub struct Layered2dBuild<'a> {
    pub device: &'a wgpu::Device,
    pub format: wgpu::TextureFormat,
    pub samples: u32,
    /// Group 0's layout: the 2D view (`view_proj`).
    pub view_layout: &'a wgpu::BindGroupLayout,
}

impl Layered2dBuild<'_> {
    /// The sprites' depth state: tested, never written (layers order them).
    pub fn depth(&self) -> wgpu::DepthStencilState {
        wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }
    }

    pub fn multisample(&self) -> wgpu::MultisampleState {
        wgpu::MultisampleState {
            count: self.samples,
            ..Default::default()
        }
    }
}

/// The pass a layered draw records into.
pub struct Layered2dPass<'p, 'e> {
    pub pass: &'p mut wgpu::RenderPass<'e>,
    /// Group 0: the 2D view, bound already.
    pub view: &'p wgpu::BindGroup,
    /// How it binds its pipeline: itself, or its twin in a replay's
    /// overdraw view (#1817).
    pub pick: flint_render::feature::PipelinePick<'p>,
}

impl Layered2dPass<'_, '_> {
    /// Bind `pipeline` for its draw, as a feature's scene draw does
    /// (`PassCx::set_pipeline`): `false`, make no draw.
    pub fn set_pipeline(&mut self, pipeline: &wgpu::RenderPipeline) -> bool {
        self.pick.set(self.pass, pipeline)
    }
}

/// One step of the 2D sprites' draw: a batch, or a layered draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Batch(usize),
    /// The frame's layered draw `n` (in layer order).
    Layered(usize),
}

/// The batches of instances sorted by (layer, texture): a run of one
/// texture, split also where a layered draw's layer falls between two
/// neighbours' layers, so no batch holds sprites on both sides of it.
pub(super) fn runs(keys: &[(&str, i32)], splits: &[i32]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for i in 1..=keys.len() {
        let breaks = i == keys.len() || keys[i].0 != keys[start].0 || {
            let (before, after) = (keys[i - 1].1, keys[i].1);
            splits.iter().any(|&s| before <= s && s < after)
        };
        if breaks && start < keys.len() {
            out.push(start..i);
            start = i;
        }
    }
    out
}

/// The draw order: each batch (`(lowest, highest)` layer, in order), with
/// each layered draw (layers sorted, stable) before the first batch whose
/// lowest layer is over its own, so it comes after every sprite on its
/// layer or under it.
pub(super) fn steps(batches: &[(i32, i32)], layered: &[i32]) -> Vec<Step> {
    let mut out = Vec::with_capacity(batches.len() + layered.len());
    let mut next = 0;
    for (b, &(lowest, _)) in batches.iter().enumerate() {
        while next < layered.len() && layered[next] < lowest {
            out.push(Step::Layered(next));
            next += 1;
        }
        out.push(Step::Batch(b));
    }
    out.extend((next..layered.len()).map(Step::Layered));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_no_layered_draw_the_runs_are_one_a_texture() {
        let keys = [("a", 0), ("a", 1), ("b", 1), ("b", 5), ("a", 5)];
        assert_eq!(runs(&keys, &[]), [0..2, 2..4, 4..5]);
        assert_eq!(
            steps(&[(0, 1), (1, 5), (5, 5)], &[]),
            [Step::Batch(0), Step::Batch(1), Step::Batch(2)]
        );
        assert!(runs(&[], &[3]).is_empty());
    }

    #[test]
    fn a_layered_draw_splits_the_run_it_falls_inside() {
        // One texture on layers 0, 2 and 6; a draw on layer 2 goes after
        // the layer-2 sprite and before the layer-6 one
        let keys = [("a", 0), ("a", 2), ("a", 6)];
        let ranges = runs(&keys, &[2]);
        assert_eq!(ranges, [0..2, 2..3]);
        assert_eq!(
            steps(&[(0, 2), (6, 6)], &[2]),
            [Step::Batch(0), Step::Layered(0), Step::Batch(1)]
        );
    }

    #[test]
    fn layered_draws_go_under_the_first_batch_above_them_and_last_past_the_top() {
        assert_eq!(
            steps(&[(1, 1), (4, 4)], &[-3, 1, 2, 9]),
            [
                Step::Layered(0),
                Step::Batch(0),
                Step::Layered(1),
                Step::Layered(2),
                Step::Batch(1),
                Step::Layered(3),
            ]
        );
        assert_eq!(steps(&[], &[0]), [Step::Layered(0)]);
    }
}
