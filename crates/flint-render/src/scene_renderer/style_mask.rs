//! Per-entity styles' state, owned by [`StyleMaskState`] (ADR 0118, #736):
//! which styles entities ask for and the id each styled entity has in the
//! mask (#263), how far each is drawn into its style (#278) and which
//! follow the tear (#397) or the screen field (#859), the frame's field,
//! whether the last mask drew a veil (#290), the scissor switch (#385), and
//! the mask and albedo passes (#869).
//!
//! What the passes draw is gathered here too, by `SceneRenderer`'s
//! `encode_style_mask` and `encode_style_albedo`: each is a selector over
//! the frame's one draw list (#737), and the state holds no draws of its own.
//! The style bounds are made here from the same answers.
//!
//! Every selector asks an item what it answers (`SceneRenderer::answers`,
//! ADR 0141 section 3, #1911): whether it is styled, its geometry, its
//! albedo and its coverage, never its kind's payload, pipelines or buffers.
//! `scripts/package-names-check.py` holds this file to that.

use super::answers::{Answers, Covers, Geometry, MeshView};
use super::{DrawItem, SceneRenderer, SteppedPass};
use crate::camera::Camera;
use crate::postprocess::PostProcessConfig;
use crate::style_albedo::StyleAlbedoPass;
use crate::style_mask::{BlendSource, StyleIds, StyleMaskPass};
use flint_core::style_field::StyleField;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use std::collections::HashMap;

/// Who is styled and how, and the passes that draw them into the mask
/// and the albedo.
pub(crate) struct StyleMaskState {
    /// The passes, at the view's size; a comic panel keeps its own.
    passes: StylePasses,
    /// Style names entities ask for, numbered for the mask.
    pub(crate) ids: StyleIds,
    /// Styled entities -> their mask id, rebuilt each `update_from_world`
    /// while the mask is wanted (empty otherwise).
    pub(crate) by_entity: HashMap<EntityId, u16>,
    /// Whether per-entity styles scissor their passes to their entities'
    /// screen bounds (#385); `FLINT_STYLE_SCISSOR=0` starts it off.
    pub(crate) scissor: bool,
    /// The blend of each styled entity drawn at less than 1 (#278).
    pub(crate) blend_by_entity: HashMap<EntityId, f32>,
    /// The styled entities whose blend follows the reality tear (#397) or
    /// the screen field (#859); one at its own blend isn't listed.
    pub(crate) blend_sources: HashMap<EntityId, BlendSource>,
    /// The frame's screen field (#859), from `FrameInputs::style_field`:
    /// empty unless the host filled one this frame.
    pub(crate) field: StyleField,
    /// Whether the last style mask drew a veil over its entities (#290):
    /// something unstyled in front, so the mask's blend is below 1 there
    /// even with every entity fully styled (#396 cross-fades by it).
    veiled: bool,
}

/// The entity style mask's pass (#263) and the style albedo's (#869), each
/// made the first frame that needs it. A comic panel's `ViewSlot` holds
/// its own pair and swaps it in around its draw.
#[derive(Default)]
pub(crate) struct StylePasses {
    pub(crate) mask: Option<StyleMaskPass>,
    pub(crate) albedo: Option<StyleAlbedoPass>,
}

impl StyleMaskState {
    pub(crate) fn new() -> Self {
        Self {
            passes: StylePasses::default(),
            ids: Default::default(),
            by_entity: HashMap::new(),
            scissor: crate::stylize::scissor_enabled(),
            blend_by_entity: HashMap::new(),
            blend_sources: HashMap::new(),
            field: StyleField::default(),
            veiled: false,
        }
    }

    /// Ids for every styled entity: they say which styles are on for
    /// entities alone (#266) as well as what the mask holds (#263).
    pub(crate) fn resolve(
        &mut self,
        world: &FlintWorld,
        styles: &crate::stylize::StyleRegistry,
        config: &PostProcessConfig,
    ) {
        crate::style_mask::resolve_blended(
            world,
            styles,
            config,
            &mut self.ids,
            &mut self.by_entity,
            &mut self.blend_by_entity,
            &mut self.blend_sources,
        );
    }

    /// No styled entities: post-processing is off.
    pub(crate) fn clear(&mut self) {
        self.ids.set(Vec::new());
        self.by_entity.clear();
        self.blend_by_entity.clear();
        self.blend_sources.clear();
    }

    /// Whether some pixel of the last style mask may hold a blend below 1
    /// (#396). See [`SceneRenderer::style_mask_fades`].
    pub(crate) fn fades(&self, config: &PostProcessConfig) -> bool {
        let tear = crate::postprocess::tear_active(config);
        !self.blend_by_entity.is_empty()
            || self.veiled
            || self.blend_sources.values().any(|s| match s {
                BlendSource::Own => false,
                BlendSource::Tear => tear,
                BlendSource::Field => !self.field.is_empty(),
            })
    }

    /// The mask's per-draw uniform bytes and how many styled draws the last
    /// frame masked (#311); `None` before a frame needed the mask.
    pub(crate) fn draw_stats(&self) -> Option<(u64, usize)> {
        self.passes
            .mask
            .as_ref()
            .map(|p| (p.draw_buffer_bytes(), p.last_draws()))
    }

    /// Trade this view's passes for a panel's (`views::ViewSlot`).
    pub(crate) fn swap_passes(&mut self, other: &mut StylePasses) {
        std::mem::swap(&mut self.passes, other);
    }

    /// Pass each `grid = "local"` variant's frame through `held` (#544):
    /// the matrix a motion hold draws its root with, so a held prop's own
    /// strokes stay on it (`StyleIds::hold_local_frames`).
    pub(crate) fn hold_local_frames(
        &mut self,
        held: impl FnMut(EntityId, [[f32; 4]; 4]) -> [[f32; 4]; 4],
    ) {
        self.ids.hold_local_frames(held);
    }
}

impl SceneRenderer {
    /// Record the style mask pass over this frame's visible draws of
    /// styled entities: terrain chunks, opaque static, procedural and
    /// skinned draws and billboards (#1011), then transparents over them
    /// (#310). The mask is cleared even with none, so a style never reads
    /// a stale frame.
    pub(super) fn encode_style_mask(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        depth_view: &wgpu::TextureView,
        depth_key: crate::bind_cache::DepthKey<'_>,
    ) {
        flint_core::scope!("encode_style_mask");
        self.style_mask.veiled = false;
        // A replay stepping the mask (#1204): its styled draws past the limit
        let (asking, state) = (self.asking(), &self.style_mask);
        self.draws.cut_pass(SteppedPass::StyleMask, |item| {
            item.drawn() && mask_draw(asking.of(item), state).is_some()
        });
        let Some(resources) = &self.postprocess_resources else {
            return;
        };
        let samples = self.scene_samples();
        let bones = &self.layouts.bone_bind_group_layout;
        let pass = self.style_mask.passes.mask.get_or_insert_with(|| {
            crate::style_mask::StyleMaskPass::new(
                device,
                &crate::style_mask::MaskLayouts {
                    transform: &self.layouts.transform_bind_group_layout,
                    material: &self.layouts.material_bind_group_layout,
                    light: &self.layouts.light_bind_group_layout,
                    bones,
                },
            )
        });
        // Under MSAA the mask is drawn 4x against the scene's own samples
        // and resolved, so a feature thinner than a pixel keeps the pixels
        // the scene's samples gave it (#306).
        let msaa_depth = match self.msaa.depth_at(resources.width, resources.height) {
            Some(view) if samples == crate::style_mask::MSAA_SAMPLES => {
                pass.ensure_msaa(device, &self.layouts.transform_bind_group_layout, bones);
                Some(crate::style_mask::MsaaDepth { view })
            }
            _ => None,
        };
        let veil_target = self.style_frame.targets.get(
            device,
            crate::style_mask::VEIL_TARGET,
            crate::style_mask::VEIL_FORMAT,
            resources.width,
            resources.height,
        );
        let mask = self.style_frame.targets.get(
            device,
            crate::style_mask::MASK_TARGET,
            crate::style_mask::STYLE_MASK_FORMAT,
            resources.width,
            resources.height,
        );
        let ids = &self.style_mask.by_entity;
        let mut draws = Vec::new();
        if !ids.is_empty() {
            draws.extend(
                self.draws
                    .drawn()
                    .filter(|item| self.draws.within(item, SteppedPass::StyleMask))
                    .filter_map(|item| mask_draw(asking.of(item), &self.style_mask)),
            );
        }
        if draws.iter().any(|d| d.woozy) {
            if let Some(pass) = &mut self.style_mask.passes.mask {
                pass.ensure_wooze(device, &self.layouts.transform_bind_group_layout, bones);
            }
        }
        // A styled billboard (#1011): its quad's layouts are the ones the
        // scene drew it with
        let quad = draws
            .iter()
            .any(|d| d.is_billboard())
            .then(|| self.quad_layouts())
            .flatten();
        if let (Some(pass), Some(q)) = (&mut self.style_mask.passes.mask, &quad) {
            pass.ensure_billboard(device, q.uniforms(), q.texture(), q.quad());
        }
        // The veil's selector (#290, #1933): what's in front of them, every
        // item that blends and that the mask doesn't draw, drawn as its
        // coverage
        let mut veil = crate::style_mask::Veil {
            light_bind_group: &self.lights.bind_group,
            meshes: Vec::new(),
            own: None,
        };
        // The feature items that draw their own coverage (ADR 0141)
        let mut own: Vec<&DrawItem> = Vec::new();
        if !draws.is_empty() {
            for item in self.draws.drawn() {
                let a = asking.of(item);
                if !in_style_veil(a, ids) {
                    continue;
                }
                match a.coverage() {
                    // Through the vertex stage the scene drew it with
                    // (#1241), so it covers where it drifted to; a posed
                    // mesh posed (the soft edge too, which the scene drew
                    // translucent)
                    Covers::Mesh { mesh, .. } => {
                        if let Some(material) = mesh.material {
                            veil.meshes.push(crate::style_mask::VeilMesh {
                                vertex_buffer: mesh.vertex,
                                vertex_offset: mesh.vertex_offset,
                                index_buffer: mesh.index,
                                index_count: mesh.index_count,
                                transform_bind_group: mesh.transform,
                                material_bind_group: material,
                                bones: mesh.bones,
                                woozy: mesh.woozy,
                            })
                        }
                    }
                    // Its feature draws its coverage (a living prop's
                    // echoes, rig's, #228, #737, #1744)
                    Covers::Own => own.push(item),
                    Covers::None => {}
                }
            }
        }
        let (features, lights) = (&self.features, &self.lights.bind_group);
        let draw_own = |pass: &mut wgpu::RenderPass<'_>| {
            features.draw_runs(
                pass,
                crate::feature::PassKind::StyleVeil,
                own.iter().copied(),
                lights,
            )
        };
        if !own.is_empty() {
            veil.own = Some(&draw_own);
        }
        if veil.meshes.iter().any(|m| m.woozy) {
            if let Some(pass) = &mut self.style_mask.passes.mask {
                pass.ensure_veil_wooze(
                    device,
                    &crate::style_mask::MaskLayouts {
                        transform: &self.layouts.transform_bind_group_layout,
                        material: &self.layouts.material_bind_group_layout,
                        light: &self.layouts.light_bind_group_layout,
                        bones: &self.layouts.bone_bind_group_layout,
                    },
                );
            }
        }
        let veiled = !veil.is_empty();
        // The frame's tear (#397, #746), for the draws whose blend follows
        // it: the same config and post time the styles that follow it read
        let config = &self.postprocess_config;
        let tear = crate::style_mask::Tear {
            on: crate::postprocess::tear_active(config),
            params: crate::postprocess::tear_params(config, self.post_time()),
        };
        if let Some(pass) = &mut self.style_mask.passes.mask {
            pass.encode(
                device,
                queue,
                encoder,
                &resources.binds,
                &mask,
                &veil_target.view,
                depth_view,
                depth_key,
                msaa_depth,
                &draws,
                &veil,
                tear,
                &self.style_mask.field,
            );
        }
        self.style_mask.veiled = veiled;
    }

    /// Record the style albedo (#869): the frame's opaque static,
    /// procedural and skinned draws once more, base colour only, against
    /// the depth the scene drew (its samples under MSAA, resolved), for the
    /// styles that divide the picture by it. Woozy draws (#215) move their
    /// vertices in a stage of their own and are left out, as are terrain,
    /// grass and the ocean: their pixels read as no mesh.
    pub(super) fn encode_style_albedo(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth_view: &wgpu::TextureView,
    ) {
        flint_core::scope!("encode_style_albedo");
        let Some(resources) = &self.postprocess_resources else {
            return;
        };
        let target = self.style_frame.targets.get(
            device,
            crate::style_albedo::ALBEDO_TARGET,
            crate::style_albedo::ALBEDO_FORMAT,
            resources.width,
            resources.height,
        );
        // The scene's own samples while it drew 4x at this size
        let samples = self.scene_samples();
        let (scene_depth, samples) = match self.msaa.depth_at(resources.width, resources.height) {
            Some(view) if samples > 1 => (view, samples),
            _ => (depth_view, 1),
        };
        // A replay stepping the albedo (#1204): its meshes past the limit
        let asking = self.asking();
        self.draws.cut_pass(SteppedPass::StyleAlbedo, |item| {
            item.drawn() && albedo_mesh(asking.of(item)).is_some()
        });
        let meshes: Vec<crate::style_albedo::AlbedoMesh<'_>> = self
            .draws
            .drawn()
            .filter(|item| self.draws.within(item, SteppedPass::StyleAlbedo))
            .filter_map(|item| albedo_mesh(asking.of(item)))
            .collect();
        let layouts = crate::style_albedo::AlbedoLayouts {
            transform: &self.layouts.transform_bind_group_layout,
            material: &self.layouts.material_bind_group_layout,
            light: &self.layouts.light_bind_group_layout,
            bones: &self.layouts.bone_bind_group_layout,
        };
        let pass = self
            .style_mask
            .passes
            .albedo
            .get_or_insert_with(|| crate::style_albedo::StyleAlbedoPass::new(device));
        pass.encode(
            device,
            encoder,
            &layouts,
            &target,
            scene_depth,
            samples,
            &self.lights.bind_group,
            &meshes,
        );
    }

    /// The style ids the mask uses: which number each `style_mask` style
    /// name has this frame.
    pub fn style_ids(&self) -> &crate::style_mask::StyleIds {
        &self.style_mask.ids
    }

    /// The style mask id of each styled entity, as of the last
    /// [`update_from_world`](Self::update_from_world) (empty while no
    /// style reads the mask).
    pub fn styled_entities(&self) -> &HashMap<flint_core::EntityId, u16> {
        &self.style_mask.by_entity
    }

    /// How much of its style each styled entity drawn at less than 1 is
    /// drawn with (#278); an entity missing here is fully styled.
    pub fn styled_blends(&self) -> &HashMap<flint_core::EntityId, f32> {
        &self.style_mask.blend_by_entity
    }

    /// Whether some pixel of the last style mask may hold a blend below 1
    /// (#396): an entity drawn part-way into its style (#278), or a veil
    /// over a styled one (#290). While neither, the framework's
    /// cross-fade is skipped.
    pub fn style_mask_fades(&self) -> bool {
        self.style_mask.fades(&self.postprocess_config)
    }

    /// The entity style mask's per-draw uniform bytes and how many styled
    /// draws the last frame masked (#311); `None` before a frame needed
    /// the mask.
    pub fn style_mask_draws(&self) -> Option<(u64, usize)> {
        self.style_mask.draw_stats()
    }

    /// Whether per-entity styles draw only inside their entities' screen
    /// bounds (#385). On by default (`FLINT_STYLE_SCISSOR=0` starts it
    /// off); the frame is the same either way, only cheaper with it on.
    pub fn set_style_scissor(&mut self, on: bool) {
        self.style_mask.scissor = on;
    }

    pub fn style_scissor(&self) -> bool {
        self.style_mask.scissor
    }

    /// Where each style id's entities are on screen under `camera`, from
    /// the draws of the last [`update_from_world`](Self::update_from_world)
    /// (#385): what the per-entity style scissor reads.
    pub fn style_screen_bounds(&self, camera: &Camera) -> crate::style_mask::StyleBounds {
        self.style_bounds(&camera.view_projection_matrix())
    }

    /// Whether this frame draws the entity style mask: post-processing is
    /// up and a style that reads it is on (#263).
    pub(super) fn style_mask_wanted(&self) -> bool {
        self.postprocess_resources.is_some()
            && self
                .styles
                .any_uses_mask(&self.postprocess_config, &self.style_mask.ids)
    }

    /// Log the style mask's styled draws (#1204): the same selector
    /// ([`mask_draw`]) over the same drawn items, with those a replay's
    /// limit set aside beside them. The veil drawn with them is `also`.
    pub(super) fn log_style_mask_draws(&self, pass: &mut crate::frame_capture::LoggedPass) {
        if !self.style_mask.by_entity.is_empty() {
            for item in self.draws.drawn() {
                let Some(d) = mask_draw(self.answers(item), &self.style_mask) else {
                    continue;
                };
                let name = match (d.is_billboard(), d.bones().is_some(), d.woozy) {
                    (true, _, _) => "style mask billboard",
                    (false, false, false) => "style mask",
                    (false, true, false) => "style mask skinned",
                    (false, false, true) => "style mask woozy",
                    (false, true, true) => "style mask woozy skinned",
                };
                if self.draws.within(item, SteppedPass::StyleMask) {
                    pass.draws.push(self.logged_draw(item, None, name));
                } else {
                    pass.culled
                        .push(self.logged_draw(item, Some("past the draw limit"), name));
                }
            }
        }
        if self.style_mask.veiled {
            pass.pass.also.push("Veil".into());
        }
    }

    /// Log the style albedo's meshes (#1204), as
    /// [`log_style_mask_draws`](Self::log_style_mask_draws) logs the mask's.
    pub(super) fn log_style_albedo_draws(&self, pass: &mut crate::frame_capture::LoggedPass) {
        for item in self.draws.drawn() {
            let Some(m) = albedo_mesh(self.answers(item)) else {
                continue;
            };
            let name = if m.bones.is_some() {
                "style albedo skinned"
            } else {
                "style albedo"
            };
            if self.draws.within(item, SteppedPass::StyleAlbedo) {
                pass.draws.push(self.logged_draw(item, None, name));
            } else {
                pass.culled
                    .push(self.logged_draw(item, Some("past the draw limit"), name));
            }
        }
    }

    /// Each style id's screen bounds this frame (#385): the projected world
    /// bounds of exactly the draws the mask draws for it (their geometry
    /// answer, where their bounds answer says: a feature's meshes in view,
    /// opaque and transparent models and boxes, skinned meshes as posed,
    /// billboards' quads), so a styled pixel is always inside its id's rect.
    pub(super) fn style_bounds(&self, view_proj: &[[f32; 4]; 4]) -> crate::style_mask::StyleBounds {
        use crate::style_mask::IdBounds;
        let mut bounds = crate::style_mask::StyleBounds::known();
        let ids = &self.style_mask.by_entity;
        if ids.is_empty() {
            return bounds;
        }
        let frustum = self.camera_frustum.as_ref();
        let of = |aabb: Option<([f32; 3], [f32; 3])>| match aabb {
            Some((min, max)) if frustum.is_some_and(|f| !f.aabb_visible(min, max)) => {
                IdBounds::Nowhere
            }
            Some((min, max)) => IdBounds::of_box(view_proj, min, max),
            None => IdBounds::Everywhere,
        };
        for item in self.draws.drawn() {
            let a = self.answers(item);
            let Some(id) = a.entity().and_then(|e| ids.get(e).copied()) else {
                continue;
            };
            // Not in the mask
            if !a.styled() || a.geometry().is_none() {
                continue;
            }
            bounds.add(id, of(a.bounds()));
        }
        bounds
    }
}

/// The mask's selector: what it draws an item as, from its answers, if
/// anything. Every item of a styled entity this camera draws, in list
/// order. The ground comes first (#310: the terrain package's chunks,
/// #1740), and the props on it after: each fragment's depth test decides
/// who owns a pixel anyway. Styled blended meshes come last, back to front
/// as the scene drew them (#310): they write no depth, so the depth test
/// keeps them behind the opaques in front of them and nothing else, and
/// where one shows, it is the nearest styled surface and its id replaces
/// what's behind. A styled glass is a lens, drawing what's seen through it
/// in its style. A styled billboard is opaque too (#1011): its quad, cut
/// out by its alpha at 0.5 as the main pass cut it. Whether the camera
/// draws it is the caller's to ask (a kind that culls by its bounds was
/// culled by them for this camera already).
fn mask_draw<'a>(
    a: Answers<'a>,
    state: &StyleMaskState,
) -> Option<crate::style_mask::MaskDraw<'a>> {
    use crate::style_mask::MaskShape;
    let entity = a.entity()?;
    let id = state.by_entity.get(entity).copied()?;
    if !a.styled() {
        return None;
    }
    let (shape, woozy) = match a.geometry()? {
        // Through the woozy vertex stages when the scene drew it through
        // its own (#737), so the two put each vertex alike
        Geometry::Mesh(m) => (
            MaskShape::Mesh {
                vertex_buffer: m.vertex,
                vertex_offset: m.vertex_offset,
                index_buffer: m.index,
                index_count: m.index_count,
                transform_bind_group: m.transform,
                bones: m.bones,
            },
            m.woozy,
        ),
        // Its quad, cut out by its alpha as the scene drew it, with its
        // own bind groups (#1011)
        Geometry::Quad { uniforms, texture } => (
            MaskShape::Billboard {
                billboard_bind_group: uniforms,
                texture_bind_group: texture,
            },
            false,
        ),
    };
    Some(crate::style_mask::MaskDraw {
        shape,
        id,
        blend: state.blend_by_entity.get(entity).copied().unwrap_or(1.0),
        source: state.blend_sources.get(entity).copied().unwrap_or_default(),
        woozy,
    })
}

/// Whether the veil may draw an item, from its answers: every item but one
/// that takes its entity's style id (#1933). Such an item is in the mask
/// itself, a lens over what's behind it (#310), so it veils nothing over
/// its own style. A kind that answers `styled: false` takes no id, even on
/// a styled entity (a styled living prop's echoes): it is in front of the
/// styled surfaces behind it like anything unstyled, and veils them by its
/// coverage. Whether it blends, and how it covers, is its `coverage`
/// answer's to say.
fn in_style_veil(a: Answers<'_>, ids: &HashMap<EntityId, u16>) -> bool {
    !(a.styled() && a.entity().is_some_and(|e| ids.contains_key(e)))
}

/// The albedo's selector: an item's albedo answer, an opaque mesh with a
/// plain vertex stage (a feature's when its kind answered `albedo`, posed
/// when it answers `AsSkinned`, #1744). A billboard is never lit (its
/// fragment stage returns the texture's colour), so where it draws the
/// picture is already its albedo, which is what a reader falls back on
/// there: a styled billboard needs no albedo draw (#1011). Whether the
/// camera draws it is the caller's to ask.
fn albedo_mesh(a: Answers<'_>) -> Option<crate::style_albedo::AlbedoMesh<'_>> {
    let MeshView {
        vertex,
        vertex_offset,
        index,
        index_count,
        transform,
        material,
        bones,
        woozy: _,
    } = a.albedo()?;
    Some(crate::style_albedo::AlbedoMesh {
        vertex_buffer: vertex,
        vertex_offset,
        index_buffer: index,
        index_count,
        transform_bind_group: transform,
        material_bind_group: material?,
        bones,
    })
}

#[cfg(test)]
mod tests {
    use super::super::answers::Asking;
    use super::super::{Blend, Draw, DrawItem};
    use super::*;
    use crate::feature::*;

    /// A blended feature kind that answers `styled` as asked and draws its
    /// own coverage: rig's echoes when unstyled.
    fn kind(styled: bool) -> &'static KindAnswers {
        static STYLED: KindAnswers = blended(true);
        static UNSTYLED: KindAnswers = blended(false);
        if styled {
            &STYLED
        } else {
            &UNSTYLED
        }
    }

    const fn blended(styled: bool) -> KindAnswers {
        KindAnswers {
            name: "veiled",
            band: Band::Blended(20),
            sort: Sort::ByOrigin,
            cull: Cull::Never,
            blend: Blends::Blended,
            shadow: Redraw::None,
            geometry: Redraw::None,
            albedo: false,
            coverage: Coverage::Own,
            styled,
            selectable: false,
            wooze: false,
            wireframe: Lines::None,
        }
    }

    /// One item of `answers`' kind drawing `entity`, blended.
    fn item(entity: Option<EntityId>, answers: &'static KindAnswers) -> DrawItem {
        DrawItem::new(
            entity,
            Blend::Alpha,
            false,
            Draw::Feature(FeatureDraw {
                kind: KindId(0),
                index: 0,
                mesh: None,
                bounds: None,
                triangles: 0,
                feature: 0,
                slot: 0,
                answers,
                sort_depth: 0.0,
                woozy: false,
                soft_edge: false,
                lod: None,
                pipeline: "",
                instances: 1,
            }),
        )
    }

    /// `KindAnswers::styled`'s doc and the veil's selector agree (#1933):
    /// only an item that takes its entity's style id is left out of the
    /// veil. A styled entity's unstyled kind (its echoes) veils what's
    /// behind it, as an unstyled entity's items and an item of no entity
    /// (particles) do.
    #[test]
    fn the_veil_leaves_out_only_what_takes_its_entitys_style_id() {
        let (oak, stone) = (EntityId::from_raw(1), EntityId::from_raw(2));
        let ids: HashMap<EntityId, u16> = [(oak, 1)].into();
        let asking = Asking::plain();
        let veils_item =
            |entity, styled| in_style_veil(asking.of(&item(entity, kind(styled))), &ids);
        // On the styled oak: its styled kind is the mask's, its echoes aren't
        assert!(!veils_item(Some(oak), true));
        assert!(veils_item(Some(oak), false));
        // On the unstyled stone, either kind veils: neither takes an id
        assert!(veils_item(Some(stone), true));
        assert!(veils_item(Some(stone), false));
        // An item of no entity (the particles') takes no id
        assert!(veils_item(None, true));
        assert!(veils_item(None, false));
    }
}
