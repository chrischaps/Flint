//! What each draw answers the style frame (ADR 0141 section 3, #1911).
//!
//! The style mask, the style albedo, the style bounds, both veils (the
//! style veil and the fog veil) and the selection mask (#1934) redraw other
//! kinds' draws. They ask each item `styled`, `selectable`, `geometry`,
//! `lines`, `bounds`, `albedo` and `coverage`, here and nowhere else: a
//! feature's item answers from its kind's
//! [`KindAnswers`](crate::feature::KindAnswers) and its
//! [`MeshRef`](crate::feature::MeshRef), and the core's own kinds (a static
//! mesh, a billboard) answer the same questions from their draws. What
//! comes back is borrowed handles ([`MeshView`], [`Geometry`]), so a pass
//! draws them through its own pipelines and reaches into no kind's
//! payload, pipeline or buffers. `scripts/package-names-check.py` holds
//! those passes' files to that (`REDRAW_PASSES`).
//!
//! The questions describe the draw, not the pass that asks (section 3), so
//! the style frame can stay the kernel's while the styles leave it
//! (section 15, epic #1909).

use super::{Blend, Draw, DrawItem, SceneRenderer};
use crate::feature::{Aabb, Coverage, Redraw};
use std::sync::Arc;

/// A mesh as a pass that redraws it borrows it: the handles the scene drew
/// it with.
#[derive(Clone, Copy)]
pub(super) struct MeshView<'a> {
    pub vertex: &'a wgpu::Buffer,
    /// Where its vertices start in `vertex`, in bytes ([`MeshRef::vertex_offset`](crate::feature::MeshRef::vertex_offset)).
    pub vertex_offset: wgpu::BufferAddress,
    pub index: &'a wgpu::Buffer,
    pub index_count: u32,
    /// Group 0, the core's transform layout.
    pub transform: &'a wgpu::BindGroup,
    /// Group 1, the core's material layout: what the albedo and the veils
    /// read its colour and alpha from.
    pub material: Option<&'a wgpu::BindGroup>,
    /// Group 3, the core's bone layout: it is posed by these, through the
    /// skinned vertex stage, and its vertices are skinned.
    pub bones: Option<&'a wgpu::BindGroup>,
    /// The scene drew it through the woozy vertex stage (#215, #1241), so
    /// a pass that redraws it does too, and puts each vertex where the
    /// scene did.
    pub woozy: bool,
}

/// What the depth-matched passes redraw an item as: its `geometry` answer.
#[derive(Clone, Copy)]
pub(super) enum Geometry<'a> {
    Mesh(MeshView<'a>),
    /// A camera-facing quad that its texture's alpha cuts out at half (the
    /// core's billboard, #1011): its uniforms and its texture, in the
    /// layouts [`SceneRenderer::quad_layouts`] lends.
    Quad {
        uniforms: &'a wgpu::BindGroup,
        texture: &'a wgpu::BindGroup,
    },
}

/// How a blended item is veiled (the fog veil and the style veil): its
/// `coverage` answer.
#[derive(Clone, Copy)]
pub(super) enum Covers<'a> {
    /// Not at all.
    None,
    /// The core redraws its mesh, through the vertex stage the scene drew
    /// it with. `soft_edge`: it is blended only for its soft edge
    /// (`FeatureItem::soft_edge`, #582), so the scene wrote its depth
    /// unless it drifts.
    Mesh { mesh: MeshView<'a>, soft_edge: bool },
    /// Its feature draws its own (`Coverage::Own`, through `draw_runs`).
    Own,
}

/// The layouts and the quad a pass draws a [`Geometry::Quad`] with: those
/// of the pipeline that drew it (one `Arc`, so a pass holds them while it
/// borrows its own state mutably).
pub(super) struct QuadLayouts(Arc<crate::billboard_pipeline::BillboardPipeline>);

impl QuadLayouts {
    /// Group 0: the quad's uniforms.
    pub fn uniforms(&self) -> &wgpu::BindGroupLayout {
        &self.0.billboard_bind_group_layout
    }

    /// Its texture's group.
    pub fn texture(&self) -> &wgpu::BindGroupLayout {
        &self.0.texture_bind_group_layout
    }

    /// The quad's index buffer.
    pub fn quad(&self) -> &wgpu::Buffer {
        &self.0.quad_index_buffer
    }
}

/// What the answers need of the renderer, taken once: no borrow of it, so
/// a pass asks while it holds the draw list mutably (`DrawList::cut_pass`).
#[derive(Clone, Copy)]
pub(super) struct Asking {
    /// The core's woozy mesh pipelines are made: a drifting core mesh, or
    /// a feature's unposed one, was drawn through them.
    woozy_meshes: bool,
}

impl Asking {
    /// Asking with none of the core's woozy pipelines made: a frame's
    /// answers before its first drifting draw (the selectors' tests).
    #[cfg(test)]
    pub fn plain() -> Self {
        Self {
            woozy_meshes: false,
        }
    }

    /// What `item` answers.
    pub fn of(self, item: &DrawItem) -> Answers<'_> {
        Answers {
            item,
            woozy_meshes: self.woozy_meshes,
        }
    }
}

/// One item's answers.
#[derive(Clone, Copy)]
pub(super) struct Answers<'a> {
    item: &'a DrawItem,
    woozy_meshes: bool,
}

impl SceneRenderer {
    /// What the answers need of this frame.
    pub(super) fn asking(&self) -> Asking {
        Asking {
            woozy_meshes: self.pipelines.wooze_standard.is_some(),
        }
    }

    /// What `item` answers the style frame.
    pub(super) fn answers<'a>(&self, item: &'a DrawItem) -> Answers<'a> {
        self.asking().of(item)
    }

    /// The layouts a [`Geometry::Quad`] is drawn with, once the scene has
    /// the pipeline that drew it.
    pub(super) fn quad_layouts(&self) -> Option<QuadLayouts> {
        self.pipelines.billboard.clone().map(QuadLayouts)
    }

    /// The samples a pixel the scene drew 4x has (1 without MSAA).
    pub(super) fn scene_samples(&self) -> u32 {
        self.pipelines.samples()
    }
}

impl<'a> Answers<'a> {
    /// Who it draws.
    pub fn entity(&self) -> Option<&'a flint_core::EntityId> {
        self.item.entity.as_ref()
    }

    /// It takes its entity's style id: the mask draws it, the style bounds
    /// hold it, and the style veil leaves it out over its own style. One
    /// that doesn't (a feature kind answering `styled: false`) takes no id
    /// on any entity, so the veil draws it (#1933).
    pub fn styled(&self) -> bool {
        match &self.item.draw {
            Draw::Static(_) | Draw::Billboard(_) => true,
            Draw::Feature(d) => d.answers.styled,
        }
    }

    /// The selection outline goes round it when its entity is selected
    /// (#602): every core draw, and a feature's when its kind answers
    /// `selectable` (a translucent copy or a particle isn't the thing
    /// picked).
    pub fn selectable(&self) -> bool {
        match &self.item.draw {
            Draw::Static(_) | Draw::Billboard(_) => true,
            Draw::Feature(d) => d.answers.selectable,
        }
    }

    /// The lines it draws, if it is a wireframe box: no surface, so it has
    /// no [`geometry`](Self::geometry), but its edges are where it is drawn
    /// (the selection mask outlines them, #1934). Its vertices go through
    /// the plain stage: a box doesn't drift.
    pub fn lines(&self) -> Option<MeshView<'a>> {
        match &self.item.draw {
            Draw::Static(d) if d.is_wireframe => Some(MeshView {
                woozy: false,
                ..self.static_mesh(d)
            }),
            Draw::Static(_) | Draw::Billboard(_) | Draw::Feature(_) => None,
        }
    }

    /// What the depth-matched passes draw it as, if anything: a mesh (a
    /// wireframe box is no surface: its [`lines`](Self::lines)), posed when
    /// its kind answers `AsSkinned`, or a billboard's quad.
    pub fn geometry(&self) -> Option<Geometry<'a>> {
        Some(match &self.item.draw {
            Draw::Static(d) if !d.is_wireframe => Geometry::Mesh(self.static_mesh(d)),
            Draw::Static(_) => return None,
            Draw::Billboard(d) => Geometry::Quad {
                uniforms: &d.billboard_bind_group,
                texture: &d.texture_bind_group,
            },
            Draw::Feature(d) => {
                let m = d.mesh.as_ref()?;
                match d.answers.geometry {
                    // Posed, wherever it is (its bounds move with its bones)
                    Redraw::AsSkinned => {
                        Geometry::Mesh(self.feature_mesh(m, d.woozy, Some(m.bones.as_deref()?)))
                    }
                    Redraw::AsMesh => Geometry::Mesh(self.feature_mesh(m, d.woozy, None)),
                    Redraw::None => return None,
                }
            }
        })
    }

    /// Where in the world what [`geometry`](Self::geometry) draws is, for
    /// the style bounds; `None`: anywhere.
    pub fn bounds(&self) -> Option<Aabb> {
        match &self.item.draw {
            // A procedural box isn't culled by its bounds, but has some
            // (#385)
            Draw::Static(d) => d.world_aabb.or(d.style_aabb),
            // Its quad under any turn of the camera (#1011)
            Draw::Billboard(d) => Some(d.world_aabb),
            Draw::Feature(d) => d.bounds,
        }
    }

    /// The opaque mesh the style albedo draws, base colour only: one with a
    /// plain vertex stage (a drifting one moves its vertices in a stage of
    /// its own), and a feature's only when its kind answers `albedo`.
    /// Billboards read as no mesh: their picture is already their albedo
    /// (#1011). Its material is always there.
    pub fn albedo(&self) -> Option<MeshView<'a>> {
        if self.item.blend != Blend::Opaque || self.item.wooze().is_some() {
            return None;
        }
        let mesh = match &self.item.draw {
            Draw::Static(d) if !d.is_wireframe => self.static_mesh(d),
            Draw::Feature(d) if d.answers.albedo => {
                let m = d.mesh.as_ref()?;
                let bones = match d.answers.geometry {
                    Redraw::AsSkinned => Some(m.bones.as_deref()?),
                    Redraw::AsMesh | Redraw::None => None,
                };
                self.feature_mesh(m, false, bones)
            }
            Draw::Static(_) | Draw::Billboard(_) | Draw::Feature(_) => return None,
        };
        mesh.material.map(|_| mesh)
    }

    /// How a blended item is veiled; an opaque one covers nothing the
    /// veils need to know.
    pub fn coverage(&self) -> Covers<'a> {
        if !self.item.blend.blends() {
            return Covers::None;
        }
        match &self.item.draw {
            Draw::Static(d) if !d.is_wireframe => Covers::Mesh {
                mesh: self.static_mesh(d),
                soft_edge: false,
            },
            // A wireframe isn't a surface. Billboards don't blend (a
            // billboard's alpha cuts it out, and what's kept writes depth)
            Draw::Static(_) | Draw::Billboard(_) => Covers::None,
            Draw::Feature(d) => match d.answers.coverage {
                Coverage::Own => Covers::Own,
                // Posed, through the vertex stage its feature drew it with
                Coverage::AsSkinned => match &d.mesh {
                    Some(m) if m.bones.is_some() => Covers::Mesh {
                        mesh: self.feature_mesh(m, d.woozy, m.bones.as_deref()),
                        soft_edge: d.soft_edge,
                    },
                    _ => Covers::None,
                },
                Coverage::None => Covers::None,
            },
        }
    }

    /// A core mesh: drawn woozy when it drifts and the scene's woozy
    /// pipelines drew it so.
    fn static_mesh(&self, d: &'a super::DrawCall) -> MeshView<'a> {
        MeshView {
            vertex: &d.vertex_buffer,
            vertex_offset: 0,
            index: &d.index_buffer,
            index_count: d.index_count,
            transform: &d.transform_bind_group,
            material: Some(&d.material_bind_group),
            bones: None,
            woozy: self.item.wooze().is_some() && self.woozy_meshes,
        }
    }

    /// A feature's mesh: a posed one drifts as its feature drew it (rig
    /// makes its own woozy set, #1744), an unposed one through the core's
    /// woozy mesh pipelines.
    fn feature_mesh(
        &self,
        m: &'a crate::feature::MeshRef,
        woozy: bool,
        bones: Option<&'a wgpu::BindGroup>,
    ) -> MeshView<'a> {
        MeshView {
            vertex: &m.vertex,
            vertex_offset: m.vertex_offset,
            index: &m.index,
            index_count: m.index_count,
            transform: &m.transform,
            material: m.material.as_deref(),
            bones,
            woozy: woozy && (bones.is_some() || self.woozy_meshes),
        }
    }
}
