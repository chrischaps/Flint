//! The selection outline's half that walks the frame's draw lists (#602):
//! which draws are the selection, and the mask pass over them. The
//! pipelines, the mask and the outline pass are `crate::selection_outline`.
//!
//! The mask redraws other kinds' draws, so it asks each item what it
//! answers (`scene_renderer/answers.rs`, ADR 0141 section 3, #1934):
//! `selectable`, then its `geometry` (or a wireframe box's `lines`), and
//! binds the handles those lend. It names no kind, as the style passes
//! don't (`scripts/package-names-check.py`, `REDRAW_PASSES`).

use super::answers::{Geometry, MeshView, QuadLayouts};
use super::SceneRenderer;
use crate::gpu_counts::CountedDevice;
use crate::selection_outline::{OutlineLayouts, SelectionOutline};
use flint_core::EntityId;
use std::collections::HashSet;

/// What the selection mask draws an item through (#1151): the one choice
/// the encode binds by and the frame's description names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectionPipe {
    /// A mesh or a terrain chunk.
    Tris,
    /// A wireframe box.
    Lines,
    WoozyTris,
    Skinned,
    WoozySkinned,
    Billboard,
}

/// What the mask binds for one draw: the handles an item's answers lend.
#[derive(Clone, Copy)]
enum Shape<'a> {
    /// A mesh, or a wireframe box's lines (the pipe says which).
    Mesh(MeshView<'a>),
    /// A billboard's quad: its uniforms, its texture and the quad's
    /// indices.
    Quad {
        uniforms: &'a wgpu::BindGroup,
        texture: &'a wgpu::BindGroup,
        quad: &'a wgpu::Buffer,
    },
}

impl SelectionPipe {
    /// The mask's pipeline for a mesh: the vertex stage the scene drew it
    /// with, posed by its bones when it has them.
    fn of_mesh(m: &MeshView<'_>) -> Self {
        match (m.bones.is_some(), m.woozy) {
            (false, false) => SelectionPipe::Tris,
            (false, true) => SelectionPipe::WoozyTris,
            (true, false) => SelectionPipe::Skinned,
            (true, true) => SelectionPipe::WoozySkinned,
        }
    }

    fn name(self) -> &'static str {
        match self {
            SelectionPipe::Tris => "selection mask",
            SelectionPipe::Lines => "selection mask lines",
            SelectionPipe::WoozyTris => "selection mask woozy",
            SelectionPipe::Skinned => "selection mask skinned",
            SelectionPipe::WoozySkinned => "selection mask woozy skinned",
            SelectionPipe::Billboard => "selection mask billboard",
        }
    }

    /// Its pipeline; `None` for one the mask couldn't make (skinned without
    /// the skinned layouts, a billboard without the billboard's).
    fn pipeline(
        self,
        p: &crate::selection_outline::MaskPipelines,
    ) -> Option<&wgpu::RenderPipeline> {
        match self {
            SelectionPipe::Tris => Some(&p.static_tris),
            SelectionPipe::Lines => Some(&p.static_lines),
            SelectionPipe::WoozyTris => Some(&p.woozy_tris),
            SelectionPipe::Skinned => p.skinned.as_ref(),
            SelectionPipe::WoozySkinned => p.woozy_skinned.as_ref(),
            SelectionPipe::Billboard => p.billboard.as_ref(),
        }
    }
}

impl SceneRenderer {
    /// Set the entity the editor outlines (#602), or None to clear. The
    /// outline goes round it and everything under it in the hierarchy, so
    /// a parent with no mesh of its own, or a glTF model whose nodes were
    /// expanded into child entities, is outlined whole.
    pub fn set_selected_entity(&mut self, id: Option<EntityId>) {
        self.selected_entity = id;
    }

    /// The entity set with [`set_selected_entity`](Self::set_selected_entity).
    pub fn selected_entity(&self) -> Option<EntityId> {
        self.selected_entity
    }

    /// The selected entity and its descendants, as the last
    /// `update_from_world` saw the hierarchy. Empty with nothing selected.
    pub(super) fn selection_set(&self) -> HashSet<EntityId> {
        let mut set = HashSet::new();
        let Some(root) = self.selected_entity else {
            return set;
        };
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if set.insert(id) {
                if let Some(children) = self.entity_children.get(&id) {
                    stack.extend(children.iter().copied());
                }
            }
        }
        set
    }

    /// Draw the selection into its mask against the frame's single-sample
    /// `depth_view` (scene resolution). Records how many draws it made, so
    /// the outline pass is skipped when the selection drew nothing.
    pub(super) fn encode_selection_mask(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth_view: &wgpu::TextureView,
        selection: &HashSet<EntityId>,
    ) {
        let surface_format = self.surface_format;
        let size = self.scene_size();
        let quads = self.quad_layouts();
        let outline = self.selection_outline.get_or_insert_with(|| {
            SelectionOutline::new(
                device,
                &OutlineLayouts {
                    transform: &self.layouts.transform_bind_group_layout,
                    bones: Some(&self.layouts.bone_bind_group_layout),
                    billboard: quads.as_ref().map(|q| (q.uniforms(), q.texture())),
                },
                surface_format,
            )
        });
        outline.last_draws.set(0);
        outline.ensure_mask(device, size);
        let Some(outline) = self.selection_outline.as_ref() else {
            return;
        };
        let mask_view = outline.mask_view();
        // One bind group a frame over the depth, and only while something
        // is selected: the editor's, never a game's
        let depth_bind = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            label: Some("Selection Mask Depth"),
            layout: &outline.depth_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(depth_view),
            }],
        });
        let mut draws = 0usize;
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Selection Mask"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: mask_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            // Every item of the selection this camera draws, through the
            // mask's pipeline for what it answers (`selection_draws`). The
            // mask keeps the most any draw wrote, so order is free.
            for (_, shape, _, pipeline) in self.selection_draws(&outline.mask, &quads, selection) {
                pass.set_pipeline(pipeline);
                match shape {
                    Shape::Mesh(m) => {
                        pass.set_bind_group(0, m.transform, &[]);
                        pass.set_bind_group(1, &depth_bind, &[]);
                        if let Some(bones) = m.bones {
                            pass.set_bind_group(2, bones, &[]);
                        }
                        pass.set_vertex_buffer(0, m.vertex.slice(m.vertex_offset..));
                        pass.set_index_buffer(m.index.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..m.index_count, 0, 0..1);
                    }
                    Shape::Quad {
                        uniforms,
                        texture,
                        quad,
                    } => {
                        pass.set_bind_group(0, uniforms, &[]);
                        pass.set_bind_group(1, texture, &[]);
                        pass.set_bind_group(2, &depth_bind, &[]);
                        pass.set_index_buffer(quad.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..6, 0, 0..1);
                    }
                }
                draws += 1;
            }
        }
        if let Some(outline) = &self.selection_outline {
            outline.last_draws.set(draws);
        }
    }

    /// The selection mask's draws (#602, #1151): every item of `selection`
    /// this camera draws and that answers `selectable`, with the shape it
    /// is drawn as and the mask pipeline that is, from its answers (#1934).
    /// Its `geometry`: a mesh through the stage the scene drew it with
    /// (woozy when it drifts, posed when it has bones), or a billboard's
    /// quad cut out by its alpha (once the scene has the quad); else a
    /// wireframe box's `lines`. The encode and the description both walk
    /// this.
    fn selection_draws<'a>(
        &'a self,
        mask: &'a crate::selection_outline::MaskPipelines,
        quads: &'a Option<QuadLayouts>,
        selection: &'a HashSet<EntityId>,
    ) -> impl Iterator<
        Item = (
            &'a super::DrawItem,
            Shape<'a>,
            SelectionPipe,
            &'a wgpu::RenderPipeline,
        ),
    > + 'a {
        let asking = self.asking();
        self.draws
            .drawn()
            .filter(|i| i.entity.is_some_and(|id| selection.contains(&id)))
            .filter_map(move |item| {
                let a = asking.of(item);
                if !a.selectable() {
                    return None;
                }
                let (shape, pipe) = match a.geometry() {
                    Some(Geometry::Mesh(m)) => (Shape::Mesh(m), SelectionPipe::of_mesh(&m)),
                    Some(Geometry::Quad { uniforms, texture }) => (
                        Shape::Quad {
                            uniforms,
                            texture,
                            quad: quads.as_ref()?.quad(),
                        },
                        SelectionPipe::Billboard,
                    ),
                    None => (Shape::Mesh(a.lines()?), SelectionPipe::Lines),
                };
                Some((item, shape, pipe, pipe.pipeline(mask)?))
            })
    }

    /// Log the selection mask's draws (#1151) into the description's pass.
    pub(super) fn log_selection_draws(
        &self,
        pass: &mut crate::frame_capture::LoggedPass,
        selection: &HashSet<EntityId>,
    ) {
        let Some(outline) = &self.selection_outline else {
            return;
        };
        let quads = self.quad_layouts();
        for (item, _, pipe, _) in self.selection_draws(&outline.mask, &quads, selection) {
            pass.draws.push(self.logged_draw(item, None, pipe.name()));
        }
    }

    /// Ink the outline over the finished image in `target_view`, which is
    /// in the surface's format (the pass is built for it, as the composite
    /// is).
    pub(super) fn encode_selection_outline(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
    ) {
        let Some(outline) = &self.selection_outline else {
            return;
        };
        outline.encode_outline(
            queue,
            encoder,
            target_view,
            self.surface_size,
            self.pixels_per_point,
        );
    }
}
