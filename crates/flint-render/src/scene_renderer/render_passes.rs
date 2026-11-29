//! Render pass helpers for `render_to()`.
//!
//! Each method handles one stage of the multi-pass rendering pipeline.

use super::helpers::identity_matrix;
use super::{Blend, Draw, DrawItem, DrawList, Layer, SceneRenderer, Slot, Stage, SteppedPass};
use crate::billboard_pipeline::BillboardUniforms;
use crate::camera::Camera;
use crate::debug::DebugMode;
use crate::feature::{FeatureDraw, PassCx, PassKind, Place, Redraw};
use crate::gpu_counts::{CountedDevice, CountedQueue};
use crate::gpu_labels::{DrawLabel, PassGroup};
use crate::particle_pipeline::ParticleUniforms;
use crate::pipeline::TransformUniforms;
use crate::shadow::{ShadowDrawUniforms, SHADOW_DRAW_STRIDE};
use crate::sprite2d_pipeline::Sprite2dUniforms;

/// Which slice of the main pass to render: the opaque scene (sky, terrain,
/// grass, meshes, billboards, the grid), the ocean, and the rest (2D
/// sprites, the blended draws, echoes, particles, the overlays). `ALL` is
/// the single pass. The ocean's refraction grab ends the pass after the
/// opaque scene (ADR 0094), and the fog veil (#513) after the ocean, to keep
/// a copy of the picture behind the translucent draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RenderPhase {
    opaque: bool,
    ocean: bool,
    rest: bool,
}

impl RenderPhase {
    pub const ALL: Self = Self::of(true, true, true);
    /// Before the ocean's grab
    pub const PRE_OCEAN: Self = Self::of(true, false, false);
    /// After the ocean's grab
    pub const POST_OCEAN: Self = Self::of(false, true, true);
    /// After the grab, before the fog veil's copy
    pub const OCEAN: Self = Self::of(false, true, false);
    /// No grab, before the fog veil's copy
    pub const OPAQUE_AND_OCEAN: Self = Self::of(true, true, false);
    /// After the fog veil's copy
    pub const REST: Self = Self::of(false, false, true);

    const fn of(opaque: bool, ocean: bool, rest: bool) -> Self {
        Self {
            opaque,
            ocean,
            rest,
        }
    }
    fn draws_opaque(self) -> bool {
        self.opaque
    }
    fn draws_ocean(self) -> bool {
        self.ocean
    }
    fn draws_rest(self) -> bool {
        self.rest
    }
}

/// The most shadow cascades the grass casts into: the nearest ones.
const GRASS_SHADOW_CASCADES: usize = 2;

/// What the main pass's selector keeps between the items of a layer, so it
/// rebinds only what changes.
#[derive(Default)]
struct MainPassState<'a> {
    /// The pipeline bound, set only when a draw needs another.
    bound: BoundPipeline<'a>,
    /// Echoes: the transform and bones bound.
    transform: Option<&'a std::sync::Arc<wgpu::BindGroup>>,
    bones: Option<&'a std::sync::Arc<wgpu::BindGroup>>,
}

/// The pipeline the main pass draws one item through (#1151), chosen once
/// by [`SceneRenderer::main_pipe`]: [`draw_main`](SceneRenderer::draw_main)
/// binds only what [`pipelines`](Self::pipelines) hands it, and the frame's
/// description names it by [`name`](Self::name). Both are matches with no
/// wildcard arm, so a new choice is a new variant, and it can't be drawn
/// without its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MainPipe {
    Terrain,
    /// A terrain chunk under a debug view (#1692): normals, depth, UV,
    /// unlit or metal/rough, through `fs_debug`.
    TerrainDebug,
    /// A terrain chunk lit, pushed back a little in depth, under the
    /// wireframe overlay's lines (#1692).
    TerrainUnderLines,
    /// An opaque wireframe box.
    Line,
    /// An opaque mesh: through the woozy vertex stage (#215), and culling
    /// nothing for a glTF `doubleSided` material (#623).
    Mesh {
        woozy: bool,
        double_sided: bool,
    },
    /// An opaque mesh's batch (#1824): every copy the pass draws of it, in
    /// one draw where its first is.
    MeshInstanced {
        double_sided: bool,
    },
    /// A blended mesh; alpha draws its back faces first, then its front.
    MeshBlended {
        woozy: bool,
        mode: crate::pipeline::BlendMode,
    },
    Skinned {
        woozy: bool,
        double_sided: bool,
    },
    /// A skinned mesh translucent only for its soft edge (#582).
    SkinnedSoftEdge,
    SkinnedBlended {
        woozy: bool,
        mode: crate::pipeline::BlendMode,
    },
    Billboard,
    /// A living prop's echo (#228), max-blended when it may only add light.
    Echo {
        lighten: bool,
    },
    Particles(crate::particles::ParticleBlendMode),
}

/// What one [`MainPipe`] binds: for alpha, the back faces' pipeline drawn
/// first, then the draw's own.
struct MainPipelines<'a> {
    back: Option<&'a wgpu::RenderPipeline>,
    front: &'a wgpu::RenderPipeline,
}

impl MainPipe {
    /// Whether it draws through shallow wooze's vertex stage (#215). The
    /// veils redraw an item and follow this (#1241), so they put each
    /// vertex where this pass did.
    pub(super) fn woozy(self) -> bool {
        match self {
            MainPipe::Mesh { woozy, .. }
            | MainPipe::MeshBlended { woozy, .. }
            | MainPipe::Skinned { woozy, .. }
            | MainPipe::SkinnedBlended { woozy, .. } => woozy,
            MainPipe::Terrain
            | MainPipe::TerrainDebug
            | MainPipe::TerrainUnderLines
            | MainPipe::Line
            | MainPipe::MeshInstanced { .. }
            | MainPipe::SkinnedSoftEdge
            | MainPipe::Billboard
            | MainPipe::Echo { .. }
            | MainPipe::Particles(_) => false,
        }
    }

    /// What the frame's description calls it.
    pub(super) fn name(self) -> &'static str {
        use crate::particles::ParticleBlendMode as P;
        use crate::pipeline::BlendMode as M;
        match self {
            MainPipe::Terrain => "terrain",
            MainPipe::TerrainDebug => "terrain debug",
            MainPipe::TerrainUnderLines => "terrain under lines",
            MainPipe::Line => "line",
            MainPipe::Mesh {
                woozy: true,
                double_sided: true,
            } => "wooze opaque double-sided",
            MainPipe::Mesh {
                woozy: true,
                double_sided: false,
            } => "wooze opaque",
            MainPipe::Mesh {
                woozy: false,
                double_sided: true,
            } => "pbr double-sided",
            MainPipe::Mesh {
                woozy: false,
                double_sided: false,
            } => "pbr",
            MainPipe::MeshInstanced { double_sided: true } => "pbr instanced double-sided",
            MainPipe::MeshInstanced {
                double_sided: false,
            } => "pbr instanced",
            MainPipe::MeshBlended { woozy: true, mode } => match mode {
                M::Alpha => "wooze alpha (back, then front)",
                M::Additive => "wooze additive",
                M::Multiply => "wooze multiply",
            },
            MainPipe::MeshBlended { woozy: false, mode } => match mode {
                M::Alpha => "pbr alpha (back, then front)",
                M::Additive => "pbr additive",
                M::Multiply => "pbr multiply",
            },
            MainPipe::Skinned {
                woozy: true,
                double_sided: true,
            } => "wooze skinned double-sided",
            MainPipe::Skinned {
                woozy: true,
                double_sided: false,
            } => "wooze skinned",
            MainPipe::Skinned {
                woozy: false,
                double_sided: true,
            } => "skinned double-sided",
            MainPipe::Skinned {
                woozy: false,
                double_sided: false,
            } => "skinned",
            MainPipe::SkinnedSoftEdge => "skinned soft edge",
            MainPipe::SkinnedBlended { woozy: true, mode } => match mode {
                M::Alpha => "wooze skinned alpha (back, then front)",
                M::Additive => "wooze skinned additive",
                M::Multiply => "wooze skinned multiply",
            },
            MainPipe::SkinnedBlended { woozy: false, mode } => match mode {
                M::Alpha => "skinned alpha (back, then front)",
                M::Additive => "skinned additive",
                M::Multiply => "skinned multiply",
            },
            MainPipe::Billboard => "billboard",
            MainPipe::Echo { lighten: true } => "echo lighten",
            MainPipe::Echo { lighten: false } => "skinned alpha (echo)",
            MainPipe::Particles(blend) => match blend {
                P::Alpha => "particles alpha",
                P::Premultiplied => "particles premultiplied",
                P::Additive => "particles additive",
                P::Multiply => "particles multiply",
            },
        }
    }

    /// The pipelines it draws through, `None` when they weren't made (a
    /// shader that failed, a woozy set not yet built).
    fn pipelines(self, p: &super::pipelines::ScenePipelines) -> Option<MainPipelines<'_>> {
        use crate::pipeline::BlendMode as M;
        let one = |front| MainPipelines { back: None, front };
        // Alpha draws back faces first so the front faces blend over them
        let blended = |mode, back, alpha, additive, multiply| match mode {
            M::Alpha => MainPipelines {
                back: Some(back),
                front: alpha,
            },
            M::Additive => one(additive),
            M::Multiply => one(multiply),
        };
        fn wooze(w: &crate::wooze_pipeline::WoozePipelineSet, mode: M) -> MainPipelines<'_> {
            MainPipelines {
                back: (mode == M::Alpha).then_some(&w.alpha_back),
                front: w.blended(mode),
            }
        }
        let m = &p.main;
        Some(match self {
            MainPipe::Terrain => one(&p.terrain.as_ref()?.pipeline),
            MainPipe::TerrainDebug => one(&p.terrain_debug.as_ref()?.shaded),
            MainPipe::TerrainUnderLines => one(&p.terrain_debug.as_ref()?.lit_under_lines),
            MainPipe::Line => one(&m.line_pipeline),
            MainPipe::Mesh {
                woozy: true,
                double_sided,
            } => {
                let w = p.wooze_standard.as_deref()?;
                one(if double_sided {
                    &w.opaque_double_sided
                } else {
                    &w.opaque
                })
            }
            MainPipe::Mesh {
                woozy: false,
                double_sided,
            } => one(if double_sided {
                &m.pipeline_double_sided
            } else {
                &m.pipeline
            }),
            MainPipe::MeshInstanced { double_sided } => {
                let i = p.instanced.as_deref()?;
                one(if double_sided {
                    &i.pipeline_double_sided
                } else {
                    &i.pipeline
                })
            }
            MainPipe::MeshBlended { woozy: true, mode } => {
                wooze(p.wooze_standard.as_deref()?, mode)
            }
            MainPipe::MeshBlended { woozy: false, mode } => blended(
                mode,
                &m.transparent_alpha_back_pipeline,
                &m.transparent_alpha_pipeline,
                &m.transparent_additive_pipeline,
                &m.transparent_multiply_pipeline,
            ),
            MainPipe::Skinned {
                woozy: true,
                double_sided,
            } => {
                p.skinned.as_ref()?;
                let w = p.wooze_skinned.as_deref()?;
                one(if double_sided {
                    &w.opaque_double_sided
                } else {
                    &w.opaque
                })
            }
            MainPipe::Skinned {
                woozy: false,
                double_sided,
            } => {
                let sp = p.skinned.as_ref()?;
                one(if double_sided {
                    &sp.pipeline_double_sided
                } else {
                    &sp.pipeline
                })
            }
            MainPipe::SkinnedSoftEdge => one(&p.skinned.as_ref()?.soft_edge_pipeline),
            MainPipe::SkinnedBlended { woozy: true, mode } => {
                p.skinned.as_ref()?;
                wooze(p.wooze_skinned.as_deref()?, mode)
            }
            MainPipe::SkinnedBlended { woozy: false, mode } => {
                let sp = p.skinned.as_ref()?;
                blended(
                    mode,
                    &sp.transparent_alpha_back_pipeline,
                    &sp.transparent_alpha_pipeline,
                    &sp.transparent_additive_pipeline,
                    &sp.transparent_multiply_pipeline,
                )
            }
            MainPipe::Billboard => one(&p.billboard.as_ref()?.pipeline),
            MainPipe::Echo { lighten } => {
                let sp = p.skinned.as_ref()?;
                one(if lighten {
                    &sp.echo_lighten_pipeline
                } else {
                    &sp.transparent_alpha_pipeline
                })
            }
            MainPipe::Particles(blend) => one(p.particle.as_ref()?.pipeline(blend)),
        })
    }
}

/// The pipeline the shadow pass draws one caster through (#1151): what
/// [`draw_caster`] binds and what the description names, from one choice,
/// as [`MainPipe`] is for the main pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CasterPipe {
    /// A mesh or a terrain chunk (which never drifts and culls back faces).
    Mesh {
        woozy: bool,
        double_sided: bool,
    },
    Skinned {
        woozy: bool,
        double_sided: bool,
    },
    /// An opaque mesh's batch (#1824): every copy the view takes, in one
    /// draw (`render_shadow_pass` draws it, not [`draw_caster`]).
    MeshInstanced {
        double_sided: bool,
    },
}

impl CasterPipe {
    /// What `caster` casts through, `woozy` when it drifts and the pass has
    /// its woozy set.
    fn of(caster: &Caster<'_>, woozy: bool) -> Self {
        match caster {
            Caster::Mesh(d) => CasterPipe::Mesh {
                woozy,
                double_sided: d.double_sided,
            },
            Caster::Skinned(d) => CasterPipe::Skinned {
                woozy,
                double_sided: d.double_sided,
            },
            Caster::Terrain(_) => CasterPipe::Mesh {
                woozy: false,
                double_sided: false,
            },
            // A feature's mesh, through the core's vertex stage (ADR 0141
            // section 4): it never drifts
            Caster::Feature(m, _) => CasterPipe::Mesh {
                woozy: false,
                double_sided: m.double_sided,
            },
        }
    }

    /// What the frame's description calls it.
    pub(super) fn name(self) -> &'static str {
        match self {
            CasterPipe::Mesh {
                woozy: true,
                double_sided: true,
            } => "wooze shadow double-sided",
            CasterPipe::Mesh {
                woozy: true,
                double_sided: false,
            } => "wooze shadow",
            CasterPipe::Mesh {
                woozy: false,
                double_sided: true,
            } => "shadow double-sided",
            CasterPipe::Mesh {
                woozy: false,
                double_sided: false,
            } => "shadow",
            CasterPipe::Skinned {
                woozy: true,
                double_sided: true,
            } => "wooze skinned shadow double-sided",
            CasterPipe::Skinned {
                woozy: true,
                double_sided: false,
            } => "wooze skinned shadow",
            CasterPipe::Skinned {
                woozy: false,
                double_sided: true,
            } => "skinned shadow double-sided",
            CasterPipe::Skinned {
                woozy: false,
                double_sided: false,
            } => "skinned shadow",
            CasterPipe::MeshInstanced { double_sided: true } => "shadow instanced double-sided",
            CasterPipe::MeshInstanced {
                double_sided: false,
            } => "shadow instanced",
        }
    }

    /// The pipeline and draw bind group it binds; `None` for a woozy one
    /// without the pass's woozy set.
    fn pipeline<'p>(
        self,
        sp: &'p crate::shadow::ShadowPass,
        woozy: Option<&'p crate::shadow::ShadowWooze>,
    ) -> Option<(&'p wgpu::RenderPipeline, &'p wgpu::BindGroup)> {
        Some(match self {
            CasterPipe::Mesh {
                woozy: true,
                double_sided,
            } => {
                let w = woozy?;
                let p = if double_sided {
                    &w.pipeline_double_sided
                } else {
                    &w.pipeline
                };
                (p, &w.bind_group)
            }
            CasterPipe::Mesh {
                woozy: false,
                double_sided,
            } => {
                let p = if double_sided {
                    &sp.shadow_pipeline_double_sided
                } else {
                    &sp.shadow_pipeline
                };
                (p, &sp.draw_bind_group)
            }
            CasterPipe::Skinned {
                woozy: true,
                double_sided,
            } => {
                let w = woozy?;
                let p = if double_sided {
                    &w.skinned_pipeline_double_sided
                } else {
                    &w.skinned_pipeline
                };
                (p, &w.bind_group)
            }
            CasterPipe::Skinned {
                woozy: false,
                double_sided,
            } => {
                let p = if double_sided {
                    &sp.skinned_shadow_pipeline_double_sided
                } else {
                    &sp.skinned_shadow_pipeline
                };
                (p, &sp.draw_bind_group)
            }
            // Its group 0 is the instancing's: a batch is drawn whole by
            // the pass, never one caster at a time
            CasterPipe::MeshInstanced { .. } => return None,
        })
    }
}

/// What the shadow map draws an item as.
enum Caster<'a> {
    Mesh(&'a super::DrawCall),
    Skinned(&'a super::SkinnedDrawCall),
    Terrain(&'a crate::terrain_pipeline::TerrainDrawCall),
    /// A feature's item its kind casts as a mesh, with its bounds.
    Feature(&'a crate::feature::MeshRef, Option<crate::feature::Aabb>),
}

impl Caster<'_> {
    /// Whether it may be inside a cascade's `frustum`. Skinned meshes
    /// always may: their bounds move with their bones.
    fn visible(&self, frustum: &crate::frustum::Frustum) -> bool {
        match self {
            Caster::Mesh(d) => super::draw_visible(d, frustum),
            Caster::Skinned(_) => true,
            Caster::Terrain(d) => frustum.aabb_visible(d.aabb_min, d.aabb_max),
            Caster::Feature(_, bounds) => {
                bounds.is_none_or(|(min, max)| frustum.aabb_visible(min, max))
            }
        }
    }

    fn model(&self) -> [[f32; 4]; 4] {
        match self {
            Caster::Mesh(d) => d.model,
            Caster::Skinned(d) => d.model,
            Caster::Terrain(d) => d.model,
            Caster::Feature(m, _) => m.model,
        }
    }
}

/// The shadow pass's selector: what an item casts as, if anything. Casting
/// is the entity's `material.cast_shadows` (ADR 0100); a wireframe casts
/// nothing, a translucent skinned mesh only when it is translucent for its
/// soft edge alone (#582), and a draw past its level of detail nothing.
fn shadow_caster<'a>(
    item: &'a DrawItem,
    terrain: &'a [crate::terrain_pipeline::TerrainDrawCall],
) -> Option<Caster<'a>> {
    if item.out_of_shadows() {
        return None;
    }
    match &item.draw {
        Draw::Static(d) => (item.casts_shadow && !d.is_wireframe).then_some(Caster::Mesh(d)),
        Draw::Skinned(d) => (item.casts_shadow
            && (item.blend == Blend::Opaque || d.soft_edge_only))
            .then_some(Caster::Skinned(d)),
        Draw::Terrain(n) => terrain.get(*n as usize).map(Caster::Terrain),
        // Its kind's answer (ADR 0141): its mesh, or nothing
        Draw::Feature(d) => match d.answers.shadow {
            Redraw::AsMesh if item.casts_shadow => {
                d.mesh.as_ref().map(|m| Caster::Feature(m, d.bounds))
            }
            Redraw::AsMesh | Redraw::None => None,
        },
        // Translucent copies, cut-out sprites and particles cast nothing
        Draw::Echo(_) | Draw::Billboard(_) | Draw::Particles(_) => None,
    }
}

/// Every item that casts, with what it casts as, in list order: the order
/// both the uniform gather and the draws walk, so the slots line up.
fn shadow_casters<'a>(
    draws: &'a DrawList,
    terrain: &'a [crate::terrain_pipeline::TerrainDrawCall],
) -> impl Iterator<Item = (&'a DrawItem, Caster<'a>)> {
    draws
        .iter()
        .filter_map(move |item| Some((item, shadow_caster(item, terrain)?)))
}

/// Each shadow map layer's pass, by layer: a GPU debugger lists them by
/// these names (#1083).
pub(super) const SHADOW_PASS_LABELS: [&str; crate::shadow::SHADOW_LAYERS] = {
    let mut labels = ["Shadow cascade"; crate::shadow::SHADOW_LAYERS];
    labels[0] = "Shadow cascade 0";
    labels[1] = "Shadow cascade 1";
    labels[2] = "Shadow cascade 2";
    labels[crate::shadow::SPOT_SHADOW_LAYER] = "Spot shadow";
    labels[crate::shadow::POINT_SHADOW_LAYER] = "Point shadow";
    labels
};

/// One shadow map layer a frame draws, and the views it is drawn through:
/// one for a cascade or the spot, six for a point light's cube (#1112), each
/// face into its own square of the layer.
struct ShadowLayerDraw {
    layer: usize,
    views: Vec<ShadowView>,
}

struct ShadowView {
    view_proj: [[f32; 4]; 4],
    frustum: crate::frustum::Frustum,
    /// x, y, size in texels; `None` is the whole layer.
    viewport: Option<[u32; 3]>,
}

impl ShadowLayerDraw {
    fn whole(layer: usize, view_proj: [[f32; 4]; 4]) -> Self {
        Self {
            layer,
            views: vec![ShadowView {
                view_proj,
                frustum: crate::frustum::Frustum::from_view_projection(&view_proj),
                viewport: None,
            }],
        }
    }

    /// Whether any of the layer's views sees `caster`.
    fn sees(&self, caster: &Caster<'_>) -> bool {
        self.views.iter().any(|v| caster.visible(&v.frustum))
    }
}

/// The draw-list layer a pass is drawing, held open as a debug group
/// (#1083) until a draw of another layer or [`leave`](Self::leave).
#[derive(Default)]
struct LayerGroup(Option<(Slot, PassGroup)>);

impl LayerGroup {
    fn enter(&mut self, pass: &mut wgpu::RenderPass<'_>, item: &DrawItem) {
        let slot = item.slot();
        if self.0.as_ref().is_some_and(|(open, _)| *open == slot) {
            return;
        }
        self.leave(pass);
        self.0 = Some((slot, PassGroup::open(pass, item.slot_label())));
    }

    fn leave(&mut self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some((_, group)) = self.0.take() {
            group.close(pass);
        }
    }
}

/// The pipeline a pass has bound, so it sets one only when it changes.
#[derive(Default)]
struct BoundPipeline<'p> {
    bound: Option<&'p wgpu::RenderPipeline>,
    /// The overdraw view's twins (#1203): each pipeline asked for is bound
    /// as its twin. The draw loop skips a draw with none
    /// ([`SceneRenderer::twinned`]), so one is always found.
    twins: Option<&'p Twins>,
}

/// Each scene pipeline's overdraw twin (#1203).
pub(super) type Twins = std::collections::HashMap<wgpu::RenderPipeline, wgpu::RenderPipeline>;

impl<'p> BoundPipeline<'p> {
    fn set(&mut self, pass: &mut wgpu::RenderPass<'_>, pipeline: &'p wgpu::RenderPipeline) {
        let pipeline = match self.twins {
            Some(twins) => match twins.get(pipeline) {
                Some(twin) => twin,
                None => return,
            },
            None => pipeline,
        };
        if self.bound.is_none_or(|b| !std::ptr::eq(b, pipeline)) {
            pass.set_pipeline(pipeline);
            self.bound = Some(pipeline);
        }
    }
}

/// One caster's slot of the shadow pass's shared uniforms, in `view`.
fn gather_caster(
    draw_uniforms: &mut Vec<ShadowDrawUniforms>,
    draw_wooze: &mut Vec<(u32, crate::wooze_pipeline::ShallowWoozeUniforms)>,
    view: &ShadowView,
    item: &DrawItem,
    caster: &Caster<'_>,
) {
    if let Some(wooze) = item.wooze() {
        draw_wooze.push((draw_uniforms.len() as u32, *wooze));
    }
    draw_uniforms.push(ShadowDrawUniforms {
        light_view_proj: view.view_proj,
        model: caster.model(),
    });
}

/// Draw one caster into a cascade, at the next slot of the shared uniforms.
fn draw_caster<'p>(
    pass: &mut wgpu::RenderPass<'_>,
    bound: &mut BoundPipeline<'p>,
    next_slot: &mut u32,
    shadow_pass: &'p crate::shadow::ShadowPass,
    woozy: Option<&'p crate::shadow::ShadowWooze>,
    caster: &Caster<'_>,
) {
    let offset = (*next_slot as u64 * SHADOW_DRAW_STRIDE) as u32;
    *next_slot += 1;
    let Some((pipeline, bind)) =
        CasterPipe::of(caster, woozy.is_some()).pipeline(shadow_pass, woozy)
    else {
        return;
    };
    bound.set(pass, pipeline);
    pass.set_bind_group(0, bind, &[offset]);
    let (vertex, index, count) = match caster {
        Caster::Mesh(d) => (&*d.vertex_buffer, &*d.index_buffer, d.index_count),
        Caster::Skinned(d) => {
            pass.set_bind_group(1, &*d.shadow_bone_bind_group, &[]);
            (&*d.vertex_buffer, &*d.index_buffer, d.index_count)
        }
        Caster::Terrain(d) => (&d.vertex_buffer, &d.index_buffer, d.index_count),
        Caster::Feature(m, _) => (&*m.vertex, &*m.index, m.index_count),
    };
    pass.set_vertex_buffer(0, vertex.slice(..));
    pass.set_index_buffer(index.slice(..), wgpu::IndexFormat::Uint32);
    pass.draw_indexed(0..count, 0, 0..1);
}

impl SceneRenderer {
    /// Log each shadow map layer the pass drew as a pass of its own, with
    /// the casters it drew: the same selector ([`shadow_casters`]) and the
    /// same per-layer frustum test the draws made (#1084).
    fn log_shadow_layers(
        &self,
        pass: &mut crate::frame_capture::LoggedPass,
        layers: &[ShadowLayerDraw],
        grass_cascades: usize,
    ) {
        pass.writes(&["shadow_map"]);
        let woozy_pass = self
            .shadow_pass
            .as_ref()
            .is_some_and(|sp| sp.wooze.is_some());
        for drawn in layers {
            let layer = drawn.layer;
            let mut logged = crate::frame_capture::LoggedPass::default();
            logged.pass.name = SHADOW_PASS_LABELS[layer].to_string();
            logged.pass.ran = true;
            logged.writes(&["shadow_map"]);
            logged.render_pass(SHADOW_PASS_LABELS[layer]);
            if layer < grass_cascades {
                logged.pass.also.push("Grass".into());
            }
            // The features placed in the shadow layers (ADR 0141)
            logged.pass.also.extend(
                self.features
                    .at(Place::InShadows)
                    .map(|p| p.label.to_string()),
            );
            for (item, caster) in shadow_casters(&self.draws, &self.terrain.draws) {
                let woozy = item.wooze().is_some() && woozy_pass;
                let pipe = match &caster {
                    Caster::Mesh(d) if self.instancing.shadow_batched(item) => {
                        CasterPipe::MeshInstanced {
                            double_sided: d.double_sided,
                        }
                    }
                    _ => CasterPipe::of(&caster, woozy),
                };
                let name = pipe.name();
                if !drawn.sees(&caster) {
                    logged
                        .culled
                        .push(self.logged_draw(item, Some("outside the layer"), name));
                } else if self.draws.within(item, SteppedPass::Shadow(layer)) {
                    logged.draws.push(self.logged_draw(item, None, name));
                } else {
                    logged
                        .culled
                        .push(self.logged_draw(item, Some("past the draw limit"), name));
                }
            }
            pass.passes.push(logged);
        }
    }

    /// Render depth from light perspective for cascaded shadow mapping, from
    /// the casting spot's for its layer (#504), and from the casting point
    /// light's six faces for theirs (#1112).
    pub(super) fn render_shadow_pass(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        camera: &Camera,
        camera_pos: [f32; 3],
        log: Option<&mut crate::frame_capture::FrameLog>,
    ) {
        flint_core::scope!("render_shadow_pass");
        // The frame's description (#1084): the pass `encode_to` opened
        let mut logged = log.and_then(|l| l.named("Shadows"));
        // Off, forbidden by the scene, or no sun that gives any light (#627)
        // and no spot or point light that casts (#504, #1112): nothing to draw
        let sun_drawn = self.shadows_drawn();
        let spot = self
            .spot_shadow_drawn()
            .then(|| self.lights.shadow_spot().copied())
            .flatten();
        let point = self
            .point_shadow_drawn()
            .then(|| self.lights.shadow_point().copied())
            .flatten();
        let nothing = !sun_drawn && spot.is_none() && point.is_none();
        if let Some(pass) = logged.as_deref_mut() {
            if nothing {
                pass.drew_nothing(self.shadows_off_reason());
            }
        }
        let shadow_pass = match &mut self.shadow_pass {
            Some(sp) => sp,
            None => return,
        };

        if nothing {
            // The shaders sample the maps whatever this pass does, so a pass
            // turned off at runtime would leave the last frame's shadows
            // standing (FlintKart#55). Zero splits read as "no shadows".
            shadow_pass.write_off_uniforms(queue);
            return;
        }
        shadow_pass.shadows_written_off = false;

        let cascades = if sun_drawn {
            // Use the first directional light for shadows
            let light = &self.lights.uniforms.directional_lights[0];

            // Update cascade matrices. The sun's angular size (radians, 0 =
            // punctual) rides along as tan() for PCSS penumbra math (ADR 0057).
            let camera_inv = camera.inverse_view_projection_matrix();
            let sun_tan_angular = light.angular_size.tan().max(0.0);
            // Quality settings (FlintKart#55): how far shadows reach and how many
            // cascades cover it, 200 m and 3 unless a tier says otherwise. The
            // camera's own planes map the split depths to its frustum.
            shadow_pass.update_cascades(
                light.direction,
                camera_pos,
                camera_inv,
                camera.near,
                camera.far,
                100.0,
                sun_tan_angular,
            );
            shadow_pass.cascades()
        } else {
            shadow_pass.clear_cascades();
            0
        };
        shadow_pass.update_spot(spot.as_ref());
        let cube = shadow_pass.update_point(point.as_ref());

        // The layers drawn, each with the matrices it is drawn through: the
        // cascades, the spot's (#504), the point light's six faces (#1112).
        // Grass casts into the nearest cascades only: it takes no spot or
        // point light.
        let mut layers: Vec<ShadowLayerDraw> = (0..cascades)
            .map(|cascade| {
                ShadowLayerDraw::whole(
                    cascade,
                    shadow_pass.shadow_uniforms().cascade_view_proj[cascade],
                )
            })
            .collect();
        if spot.is_some() {
            layers.push(ShadowLayerDraw::whole(
                crate::shadow::SPOT_SHADOW_LAYER,
                shadow_pass.shadow_uniforms().spot_view_proj,
            ));
        }
        if let Some(cube) = &cube {
            layers.push(ShadowLayerDraw {
                layer: crate::shadow::POINT_SHADOW_LAYER,
                views: cube
                    .faces
                    .iter()
                    .map(|face| ShadowView {
                        view_proj: face.view_proj,
                        frustum: crate::frustum::Frustum::from_view_projection(&face.view_proj),
                        viewport: Some(face.viewport),
                    })
                    .collect(),
            });
        }

        // A replay stepping one layer's casters (#1204): those past its limit
        // are set aside from that layer alone, counted as its log lists them
        for drawn in &layers {
            let stepped = SteppedPass::Shadow(drawn.layer);
            if self.draws.limit_of(stepped).is_some() {
                let terrain = &self.terrain.draws;
                self.draws.cut_pass(stepped, |item| {
                    shadow_caster(item, terrain).is_some_and(|c| drawn.sees(&c))
                });
            }
        }

        // Write shadow uniforms
        queue.write_buffer_counted(
            &shadow_pass.shadow_uniforms_buffer,
            0,
            bytemuck::cast_slice(&[*shadow_pass.shadow_uniforms()]),
        );

        // Gather every draw's uniforms for every cascade up front, in exactly
        // the order the passes below bind them, and upload them once. Each
        // draw then binds the shared buffer at its slot's dynamic offset
        // instead of allocating a buffer + bind group of its own (which was
        // ~800 allocations a frame in a 270-entity scene and dominated the
        // CPU frame time).
        let mut draw_uniforms: Vec<ShadowDrawUniforms> = Vec::new();
        // Shallow wooze's drift, for the slots whose casters have any (#215).
        let mut draw_wooze = Vec::new();
        // Each view's batches (#1824) take a slot each, after the terrain's
        // casters, where the draws below draw them; their members none
        let batched = self.instancing.shadow_on;
        self.instancing.begin_shadows();
        let terrain = &self.terrain.draws;
        for drawn in &layers {
            let stepped = SteppedPass::Shadow(drawn.layer);
            for view in &drawn.views {
                let mut casters = shadow_casters(&self.draws, terrain).peekable();
                while casters
                    .peek()
                    .is_some_and(|(item, _)| item.slot() == Slot::Layer(Layer::Terrain))
                {
                    let (item, caster) = casters.next().expect("peeked");
                    if caster.visible(&view.frustum) && self.draws.within(item, stepped) {
                        gather_caster(&mut draw_uniforms, &mut draw_wooze, view, item, &caster);
                    }
                }
                let draws = &self.draws;
                self.instancing.add_shadow_view(
                    draws,
                    |item| {
                        shadow_caster(item, terrain).is_some_and(|c| c.visible(&view.frustum))
                            && draws.within(item, stepped)
                    },
                    || {
                        draw_uniforms.push(ShadowDrawUniforms {
                            light_view_proj: view.view_proj,
                            model: identity_matrix(),
                        });
                        draw_uniforms.len() as u32 - 1
                    },
                );
                for (item, caster) in casters {
                    if batched && item.instance.is_some() {
                        continue;
                    }
                    if caster.visible(&view.frustum) && self.draws.within(item, stepped) {
                        gather_caster(&mut draw_uniforms, &mut draw_wooze, view, item, &caster);
                    }
                }
            }
        }
        shadow_pass.ensure_draw_capacity(device, draw_uniforms.len() as u32);
        shadow_pass.write_draw_uniforms(queue, &draw_uniforms, &draw_wooze);
        self.instancing.finish_shadows(
            device,
            queue,
            shadow_pass.instanced.as_ref().map(|i| &i.layout),
            &shadow_pass.draw_buffer,
        );

        // Grass casts into the nearest cascades, each through a view
        // buffer and bind group kept across frames (#139; they were made
        // per cascade per frame). Its shadows reach `shadow_distance` from
        // the camera, so it casts into no cascade that starts past that,
        // and into none when that is 0 (#1788).
        let grass_cascades = {
            let reach = self
                .grass
                .config
                .as_ref()
                .map_or(0.0, |c| c.shadow_distance);
            let splits = shadow_pass.shadow_uniforms().cascade_splits;
            if !(self.grass.drawing && self.pipelines.grass.is_some()) || reach <= 0.0 {
                0
            } else {
                1 + (1..GRASS_SHADOW_CASCADES)
                    .take_while(|&cascade| splits[cascade - 1] < reach)
                    .count()
            }
        };
        let grass_casts = grass_cascades > 0;
        if grass_casts {
            while self.grass.shadow_binds.len() < GRASS_SHADOW_CASCADES {
                let buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
                    label: Some("Grass Shadow Transform"),
                    size: std::mem::size_of::<TransformUniforms>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let bind = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    layout: &self.layouts.transform_bind_group_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                    label: Some("Grass Shadow Transform Bind Group"),
                });
                self.grass.shadow_binds.push((buffer, bind));
            }
            for (cascade, (buffer, _)) in self
                .grass
                .shadow_binds
                .iter()
                .enumerate()
                .take(GRASS_SHADOW_CASCADES)
            {
                // Grass shadow pipeline uses TransformUniforms (same layout as PBR)
                let uniforms = TransformUniforms {
                    view_proj: shadow_pass.shadow_uniforms().cascade_view_proj[cascade],
                    model: identity_matrix(),
                    model_inv_transpose: identity_matrix(),
                    camera_pos: [0.0; 3],
                    _pad: 0.0,
                };
                queue.write_buffer_counted(buffer, 0, bytemuck::cast_slice(&[uniforms]));
            }
        }
        let mut next_slot: u32 = 0;
        // A woozy caster draws through its own pipeline and a bind group that sees
        // its drift. If the pass was only just remade (a new resolution), a frame
        // draws plain.
        let shadow_wooze = shadow_pass.wooze.as_ref();

        // Render each layer: the cascades, the spot's, the point's. A GPU
        // debugger sees each as a pass of its own name, its casters grouped
        // by the draw list's layer and, with draw markers on, named (#1083).
        // The point's six faces are one pass, a viewport each.
        let marks = crate::gpu_labels::draws();
        let mut draw_label = DrawLabel::default();
        let mut view_index = 0usize;
        for drawn in &layers {
            let cascade = drawn.layer;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(SHADOW_PASS_LABELS[cascade]),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &shadow_pass.layer_views[cascade],
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let stepped = SteppedPass::Shadow(cascade);
            let mut bound = BoundPipeline::default();
            for view in &drawn.views {
                if let Some([x, y, size]) = view.viewport {
                    let (x, y, size) = (x as f32, y as f32, size as f32);
                    pass.set_viewport(x, y, size, size, 0.0, 1.0);
                    pass.set_scissor_rect(x as u32, y as u32, size as u32, size as u32);
                }
                // Same per-view test as the uniform gather above, so the slots
                // line up.
                let casts = |item: &DrawItem, caster: &Caster<'_>| {
                    caster.visible(&view.frustum) && self.draws.within(item, stepped)
                };
                let mut casters = shadow_casters(&self.draws, &self.terrain.draws).peekable();
                let mut group = LayerGroup::default();
                // The terrain's chunks come first in the list; grass casts after them
                while casters
                    .peek()
                    .is_some_and(|(item, _)| item.slot() == Slot::Layer(Layer::Terrain))
                {
                    let (item, caster) = casters.next().expect("peeked");
                    if casts(item, &caster) {
                        group.enter(&mut pass, item);
                        if marks {
                            self.draws.mark(&mut pass, &mut draw_label, item);
                        }
                        draw_caster(
                            &mut pass,
                            &mut bound,
                            &mut next_slot,
                            shadow_pass,
                            None,
                            &caster,
                        );
                    }
                }

                // Render grass into shadow cascade (the nearest it reaches)
                if cascade < grass_cascades {
                    if let (Some(gp), Some(render_bg), Some(instance_bg), Some(args)) = (
                        &self.pipelines.grass,
                        &self.grass.render_uniform_bind_group,
                        &self.grass.render_instance_bind_group,
                        &self.grass.draw_args_buffer,
                    ) {
                        group.leave(&mut pass);
                        let grass_group = PassGroup::open(&mut pass, "Grass");
                        let grass_shadow_bind = &self.grass.shadow_binds[cascade].1;
                        bound.set(&mut pass, &gp.shadow_pipeline);
                        pass.set_bind_group(0, grass_shadow_bind, &[]);
                        pass.set_bind_group(1, render_bg, &[]);
                        pass.set_bind_group(2, &gp.shadow_dummy_bind_group, &[]);
                        pass.set_bind_group(3, instance_bg, &[]);
                        pass.set_vertex_buffer(0, gp.blade_vertex_buffer.slice(..));
                        // A shadow's own indices and arguments: fewer
                        // blades a tuft, a triangle each (#1788)
                        pass.set_index_buffer(
                            gp.shadow_index_buffer.slice(..),
                            wgpu::IndexFormat::Uint16,
                        );
                        // The count is the compute pass's (ADR 0092)
                        pass.draw_indexed_indirect(
                            args,
                            crate::grass_pipeline::GrassDrawArgsPair::SHADOW_OFFSET,
                        );
                        grass_group.close(&mut pass);
                    }
                }

                // The features placed in the shadow layers (ADR 0141), after
                // the grass, with this view's matrix
                for p in self.features.at(Place::InShadows) {
                    group.leave(&mut pass);
                    let feature_group = PassGroup::open(&mut pass, p.label);
                    let mut cx = PassCx {
                        pass: &mut pass,
                        lights: &self.lights.bind_group,
                        view_proj: view.view_proj,
                        shadow_layer: Some(cascade),
                    };
                    self.features.list[p.feature as usize].draw(Place::InShadows, &mut cx);
                    feature_group.close(&mut pass);
                    bound = BoundPipeline::default();
                }

                // The view's batches (#1824), each every copy it takes in one
                // draw, at the uniform slot the gather gave it
                let runs = self
                    .instancing
                    .shadow_views
                    .get(view_index)
                    .cloned()
                    .unwrap_or_default();
                view_index += 1;
                if let (Some((bind, slots)), Some(inst)) = (
                    self.instancing.shadow_binds(),
                    shadow_pass.instanced.as_ref(),
                ) {
                    let statics = self.draws.layer(Layer::OpaqueStatic);
                    for run in &self.instancing.shadow_runs[runs] {
                        let b = &self.instancing.batches[run.batch as usize];
                        let lead =
                            &statics[self.instancing.members[b.slots.start as usize] as usize];
                        group.enter(&mut pass, lead);
                        if marks {
                            self.draws.mark_batch(
                                &mut pass,
                                &mut draw_label,
                                lead,
                                run.copies.len(),
                            );
                        }
                        bound.set(
                            &mut pass,
                            if b.double_sided {
                                &inst.pipeline_double_sided
                            } else {
                                &inst.pipeline
                            },
                        );
                        let offset = (run.uniform_slot as u64 * SHADOW_DRAW_STRIDE) as u32;
                        pass.set_bind_group(0, bind, &[offset]);
                        pass.set_vertex_buffer(0, b.vertex_buffer.slice(..));
                        pass.set_vertex_buffer(1, slots.slice(..));
                        pass.set_index_buffer(b.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..b.index_count, 0, run.copies.clone());
                        next_slot = run.uniform_slot + 1;
                    }
                }

                for (item, caster) in casters {
                    if batched && item.instance.is_some() {
                        continue;
                    }
                    if casts(item, &caster) {
                        group.enter(&mut pass, item);
                        if marks {
                            self.draws.mark(&mut pass, &mut draw_label, item);
                        }
                        let woozy = item.wooze().and(shadow_wooze);
                        draw_caster(
                            &mut pass,
                            &mut bound,
                            &mut next_slot,
                            shadow_pass,
                            woozy,
                            &caster,
                        );
                    }
                }
                group.leave(&mut pass);
            }
        }
        if let Some(pass) = logged {
            self.log_shadow_layers(pass, &layers, grass_cascades);
        }
    }

    /// Write per-frame uniforms to all GPU buffers and sort transparent draw calls.
    pub(super) fn update_per_frame_uniforms(
        &mut self,
        queue: &wgpu::Queue,
        view_proj: [[f32; 4]; 4],
        camera_pos: [f32; 3],
        debug_mode_u32: u32,
        tonemapping_u32: u32,
        camera: &Camera,
    ) {
        flint_core::scope!("update_per_frame_uniforms", self.draws.len());
        // Blended draws back to front for this camera (each entity's echoes
        // keep their order)
        self.draws.sort_blended(camera_pos);

        // Cached draws' transforms are staged in the arena and go up a page
        // at a time at the end (#139); others are written at once.
        // Taken for the function, so `self`'s methods stay callable.
        let mut arena = std::mem::take(&mut self.draw_bind_cache.arena);
        let mut put =
            |target: &super::TransformTarget,
             uniforms: &TransformUniforms,
             wooze: Option<&crate::wooze_pipeline::ShallowWoozeUniforms>| {
                target.write(queue, &mut arena, uniforms);
                if let Some(wooze) = wooze {
                    target.write_wooze(&mut arena, wooze);
                }
            };

        // Update grid transform
        if let Some(grid) = &self.grid_draw {
            let uniforms = TransformUniforms {
                view_proj,
                model: identity_matrix(),
                model_inv_transpose: identity_matrix(),
                camera_pos,
                _pad: 0.0,
            };
            put(&grid.transform, &uniforms, None);
        }

        // Each item's uniforms for this camera: transforms (static draws
        // only where this camera draws them), the debug mode and tonemapping
        // in each material buffer whose flags changed (draws of the same look
        // share one, `SharedMaterial`), the billboards' camera vectors.
        let billboard_uniforms = BillboardUniforms {
            view_proj,
            camera_right: camera.right_vector(),
            _pad0: 0.0,
            camera_up: camera.up_vector(),
            _pad1: 0.0,
        };
        let transform = |model, model_inv_transpose| TransformUniforms {
            view_proj,
            model,
            model_inv_transpose,
            camera_pos,
            _pad: 0.0,
        };
        // A batch's copy (#1824) reads its matrices from the instance array,
        // so its own slot goes unwritten, unless the style albedo draws
        // every opaque mesh again this frame or the selection outline draws
        // it (selected since the batches were found)
        let albedo = self
            .styles
            .any_uses_albedo(&self.postprocess_config, &self.style_mask.ids);
        let selected = self.selection_set();
        for item in self.draws.iter() {
            match &item.draw {
                Draw::Static(draw) => {
                    if !item.drawn() {
                        continue;
                    }
                    let own = !self.instancing.scene_batched(item)
                        || albedo
                        || item.entity.is_some_and(|e| selected.contains(&e));
                    if own {
                        let uniforms = transform(draw.model, draw.model_inv_transpose);
                        put(&draw.transform, &uniforms, item.wooze());
                    }
                    draw.material_buffer
                        .write_flags(queue, debug_mode_u32, tonemapping_u32);
                }
                Draw::Skinned(draw) => {
                    let uniforms = transform(draw.model, draw.model_inv_transpose);
                    put(&draw.transform, &uniforms, item.wooze());
                    draw.material_buffer
                        .write_flags(queue, debug_mode_u32, tonemapping_u32);
                }
                // Echoes read their entity's transform, so only their materials' flags
                Draw::Echo(draw) => {
                    draw.material_buffer
                        .write_flags(queue, debug_mode_u32, tonemapping_u32)
                }
                Draw::Billboard(draw) => queue.write_buffer_counted(
                    &draw.billboard_buffer,
                    0,
                    bytemuck::cast_slice(&[billboard_uniforms]),
                ),
                Draw::Terrain(n) => {
                    if let Some(chunk) = self.terrain.draws.get(*n as usize) {
                        let uniforms = transform(chunk.model, chunk.model_inv_transpose);
                        queue.write_buffer_counted(
                            &chunk.transform_buffer,
                            0,
                            bytemuck::cast_slice(&[uniforms]),
                        );
                    }
                }
                // The particles' one uniform buffer is written below
                Draw::Particles(_) => {}
                // Its feature writes its own, at `camera` below
                Draw::Feature(_) => {}
            }
        }

        // Grass view uniforms (its vertex shader reads only view_proj and camera_pos)
        if let Some(buf) = &self.grass.transform_buffer {
            let uniforms = TransformUniforms {
                view_proj,
                model: identity_matrix(),
                model_inv_transpose: identity_matrix(),
                camera_pos,
                _pad: 0.0,
            };
            queue.write_buffer_counted(buf, 0, bytemuck::cast_slice(&[uniforms]));
        }

        // The terrain material's frame flags: tonemapping, the debug view
        // and the chunk grid (#1692), after texture_tile, metallic, roughness
        if let Some(buf) = &self.terrain.material_buffer {
            let flags = crate::terrain_pipeline::TerrainFrameFlags {
                enable_tonemapping: tonemapping_u32,
                debug_mode: debug_mode_u32,
                _pad: 0,
                chunks: self.terrain.grid,
            };
            queue.write_buffer_counted(
                buf,
                crate::terrain_pipeline::TerrainUniforms::FRAME_OFFSET,
                bytemuck::bytes_of(&flags),
            );
        }

        // Update ocean uniforms (wave phases in f64, grid follows the camera).
        // Water bodies read them too (ADR 0094), sea or no sea.
        if self.water_active() {
            self.water.upload(
                queue,
                view_proj,
                camera_pos,
                &super::water::WaterFrame {
                    time: self.ocean_time,
                    tonemapping: tonemapping_u32,
                    sky: self.sky.params(),
                    sky_active: self.sky.active(),
                },
            );
        }

        // Update wireframe overlay transforms
        for draw in &self.wireframe_overlay_draws {
            let uniforms = TransformUniforms {
                view_proj,
                model: draw.model,
                model_inv_transpose: draw.model_inv_transpose,
                camera_pos,
                _pad: 0.0,
            };
            put(&draw.transform, &uniforms, None);
        }

        // Update particle uniforms with camera vectors
        if let Some(pp) = &self.particle_buffers {
            if !self.particle_draws.is_empty() {
                let cam_right = camera.right_vector();
                let cam_up = camera.up_vector();
                let particle_uniforms = ParticleUniforms {
                    view_proj,
                    camera_right: cam_right,
                    _pad0: 0.0,
                    camera_up: cam_up,
                    _pad1: 0.0,
                };
                queue.write_buffer_counted(
                    &pp.uniform_buffer,
                    0,
                    bytemuck::cast_slice(&[particle_uniforms]),
                );
            }
        }

        // Update sprite2d uniforms with view_proj
        if let Some(sp) = &self.pipelines.sprite2d {
            if !self.sprite2d_batches.is_empty() {
                let sprite2d_uniforms = Sprite2dUniforms { view_proj };
                queue.write_buffer_counted(
                    &sp.uniform_buffer,
                    0,
                    bytemuck::cast_slice(&[sprite2d_uniforms]),
                );
            }
        }

        // Update normal arrow transforms
        for draw in &self.normal_arrow_draws {
            let uniforms = TransformUniforms {
                view_proj,
                model: draw.model,
                model_inv_transpose: draw.model_inv_transpose,
                camera_pos,
                _pad: 0.0,
            };
            put(&draw.transform, &uniforms, None);
        }

        // Update skeleton + debug overlay transforms
        for draw in self
            .skeleton_overlay_draws
            .iter()
            .chain(self.debug_overlay_draws.iter())
        {
            let uniforms = TransformUniforms {
                view_proj,
                model: draw.model,
                model_inv_transpose: draw.model_inv_transpose,
                camera_pos,
                _pad: 0.0,
            };
            put(&draw.transform, &uniforms, None);
        }

        {
            flint_core::scope!("upload_transforms");
            arena.upload(queue);
        }
        self.draw_bind_cache.arena = arena;

        // Each render feature's uniforms for this camera (ADR 0141)
        self.features.view_proj = view_proj;
        if !self.features.is_empty() {
            self.features_camera(&crate::feature::CameraCx {
                queue,
                view_proj,
                camera_pos,
                right: camera.right_vector(),
                up: camera.up_vector(),
                debug_mode: debug_mode_u32,
                tonemapping: tonemapping_u32,
            });
        }
    }

    /// Execute the main render pass: skybox → terrain → entities → grid → sprites → particles → debug.
    pub(super) fn render_main_pass<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        wireframe_only: bool,
        queue: &wgpu::Queue,
        camera: &Camera,
        phase: RenderPhase,
    ) {
        flint_core::scope!("render_main_pass");
        // Bind lights once for the entire pass (group 2 is shared)
        render_pass.set_bind_group(2, &self.lights.bind_group, &[]);

        // Render sky at the far plane: the procedural sky (driven by the
        // `sky` component) replaces the texture skybox when present.
        if phase.draws_opaque() {
            let group = PassGroup::open(render_pass, "Sky");
            self.sky.draw(
                render_pass,
                queue,
                camera,
                self.pipelines.sky.as_deref(),
                self.pipelines.skybox.as_deref(),
                &self.lights.uniforms.directional_lights[0],
                self.ocean_time,
            );
            group.close(render_pass);
        }

        if wireframe_only {
            let group = PassGroup::open(render_pass, "Wireframe");
            self.render_wireframe_only_pass(render_pass);
            group.close(render_pass);
            if phase.draws_opaque() {
                self.draw_editor_grid(render_pass);
            }
        } else {
            // The editor grid is drawn in here, after the opaque geometry.
            self.render_normal_pass(render_pass, phase, None);
        }

        // Normal arrows pass (always uses line pipeline)
        if self.debug_state.show_normals && phase.draws_rest() {
            let group = PassGroup::open(render_pass, "Normal arrows");
            render_pass.set_pipeline(&self.pipelines.main.line_pipeline);
            for draw in &self.normal_arrow_draws {
                render_pass.set_bind_group(0, &*draw.transform_bind_group, &[]);
                render_pass.set_bind_group(1, &*draw.material_bind_group, &[]);
                render_pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
                render_pass
                    .set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                render_pass.draw_indexed(0..draw.index_count, 0, 0..1);
            }
            group.close(render_pass);
        }

        // Skeleton overlay pass (bone lines, drawn on top of everything — no depth test)
        if self.debug_state.show_skeleton && phase.draws_rest() {
            let group = PassGroup::open(render_pass, "Skeletons");
            render_pass.set_pipeline(&self.pipelines.main.skeleton_line_pipeline);
            render_pass.set_bind_group(2, &self.lights.bind_group, &[]);
            for draw in &self.skeleton_overlay_draws {
                render_pass.set_bind_group(0, &*draw.transform_bind_group, &[]);
                render_pass.set_bind_group(1, &*draw.material_bind_group, &[]);
                render_pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
                render_pass
                    .set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                render_pass.draw_indexed(0..draw.index_count, 0, 0..1);
            }
            group.close(render_pass);
        }

        // Editor/gizmo overlay (ADR 0068): same line pipeline, never gated
        // behind the skeleton toggle.
        if !self.debug_overlay_draws.is_empty() && phase.draws_rest() {
            let group = PassGroup::open(render_pass, "Gizmos");
            render_pass.set_pipeline(&self.pipelines.main.skeleton_line_pipeline);
            // The particle pass may have left its texture bind group at slot 2.
            render_pass.set_bind_group(2, &self.lights.bind_group, &[]);
            for draw in &self.debug_overlay_draws {
                render_pass.set_bind_group(0, &*draw.transform_bind_group, &[]);
                render_pass.set_bind_group(1, &*draw.material_bind_group, &[]);
                render_pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
                render_pass
                    .set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                render_pass.draw_indexed(0..draw.index_count, 0, 0..1);
            }
            group.close(render_pass);
        }
    }

    /// The editor grid, as an overlay (#346): depth-tested against what is
    /// already drawn (LessEqual, no bias), but never writing depth. Drawn
    /// after the opaque geometry, so the grid still shows on a floor at
    /// y = 0 and hides behind anything standing on it, while the depth that
    /// styles, SSAO, fog and the edge passes read holds only the scene. With
    /// depth writes, ASCII's edges traced every grid line.
    fn draw_editor_grid<'a>(&'a self, render_pass: &mut wgpu::RenderPass<'a>) {
        let Some(grid) = &self.grid_draw else {
            return;
        };
        let group = PassGroup::open(render_pass, "Editor grid");
        render_pass.set_pipeline(&self.pipelines.main.overlay_line_pipeline);
        // Billboards may have left their texture group at slot 2.
        render_pass.set_bind_group(2, &self.lights.bind_group, &[]);
        render_pass.set_bind_group(0, &*grid.transform_bind_group, &[]);
        render_pass.set_bind_group(1, &*grid.material_bind_group, &[]);
        render_pass.set_vertex_buffer(0, grid.vertex_buffer.slice(..));
        render_pass.set_index_buffer(grid.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        render_pass.draw_indexed(0..grid.index_count, 0, 0..1);
        group.close(render_pass);
    }

    /// Draw the wireframe edges of every skinned draw call (opaque and
    /// transparent) through the skinned line pipeline so they follow the pose.
    fn draw_skinned_wireframes<'a>(&'a self, render_pass: &mut wgpu::RenderPass<'a>) {
        let Some(sp) = &self.pipelines.skinned else {
            return;
        };
        render_pass.set_pipeline(&sp.wire_line_pipeline);
        for item in self.draws.iter() {
            let draw = match &item.draw {
                Draw::Skinned(draw) => draw,
                Draw::Static(_)
                | Draw::Echo(_)
                | Draw::Billboard(_)
                | Draw::Terrain(_)
                | Draw::Particles(_)
                | Draw::Feature(_) => continue,
            };
            let Some(wire_ib) = &draw.wire_index_buffer else {
                continue;
            };
            render_pass.set_bind_group(0, &*draw.transform_bind_group, &[]);
            render_pass.set_bind_group(3, &*draw.bone_bind_group, &[]);
            render_pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            render_pass.set_index_buffer(wire_ib.slice(..), wgpu::IndexFormat::Uint32);
            render_pass.draw_indexed(0..draw.wire_index_count, 0, 0..1);
        }
    }

    /// Wireframe-only mode rendering: wireframe lines. The selection is
    /// outlined over the finished image (#602).
    fn render_wireframe_only_pass<'a>(&'a self, render_pass: &mut wgpu::RenderPass<'a>) {
        // The terrain first, its depth then its lines (#1692), so its hills
        // hide what stands behind them
        self.draw_terrain_wires(render_pass, true);

        // Wireframe lines: the overlay pipeline (LessEqual, unbiased since #944)
        render_pass.set_pipeline(&self.pipelines.main.overlay_line_pipeline);
        for draw in &self.wireframe_overlay_draws {
            render_pass.set_bind_group(0, &*draw.transform_bind_group, &[]);
            render_pass.set_bind_group(1, &*draw.material_bind_group, &[]);
            render_pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            render_pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            render_pass.draw_indexed(0..draw.index_count, 0, 0..1);
        }

        // Also render entities that are already wireframe (rooms etc.)
        for item in self.draws.layer(Layer::OpaqueStatic) {
            let draw = match &item.draw {
                Draw::Static(draw) if draw.is_wireframe && item.drawn() => draw,
                Draw::Static(_)
                | Draw::Skinned(_)
                | Draw::Echo(_)
                | Draw::Billboard(_)
                | Draw::Terrain(_)
                | Draw::Particles(_)
                | Draw::Feature(_) => continue,
            };
            render_pass.set_pipeline(&self.pipelines.main.overlay_line_pipeline);
            render_pass.set_bind_group(0, &*draw.transform_bind_group, &[]);
            render_pass.set_bind_group(1, &*draw.material_bind_group, &[]);
            render_pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            render_pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            render_pass.draw_indexed(0..draw.index_count, 0, 0..1);
        }

        // Skinned meshes: edges posed by the bone matrices
        self.draw_skinned_wireframes(render_pass);
    }

    /// Normal mode rendering: terrain → grass → (ocean) → opaque statics →
    /// skinned → billboards → grid → sprites → blended statics → blended
    /// skinned → echoes → particles → wireframe. The list's layers in their
    /// order, with what isn't a draw item between them.
    ///
    /// `twins` draws it as the overdraw view (#1203): every draw of the
    /// description's list through its pipeline's counting twin, the water
    /// through its depth-only one, and nothing else (no grid, no overlay).
    /// Without them the frame's draw times are taken here, if asked.
    pub(super) fn render_normal_pass<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        phase: RenderPhase,
        twins: Option<(&'a Twins, &'a Twins)>,
    ) {
        let (twins, depth_twins) = match twins {
            Some((t, d)) => (Some(t), Some(d)),
            None => (None, None),
        };
        // The pipeline a draw outside the list's items binds: its twin in
        // the overdraw view, where one with none draws nothing
        let pick = |p: &'a wgpu::RenderPipeline| match twins {
            Some(t) => t.get(p),
            None => Some(p),
        };
        // The frame's draw times count only the frame's own pass (#1203)
        let timer = twins.is_none().then_some(&self.draw_times);
        // The list's order (ADR 0141 section 2): each band's slots, the
        // features' kinds and places among the core's by rank. A band draws
        // in its phase: the ground and the opaque meshes before the ocean's
        // grab and the fog veil's split, the sprites and the blended after.
        for &(stage, slot) in self.draws.order() {
            let now = match stage {
                Stage::Ground | Stage::Opaque => phase.draws_opaque(),
                Stage::Water => phase.draws_ocean(),
                Stage::Sprites | Stage::Blended => phase.draws_rest(),
            };
            if !now {
                continue;
            }
            match slot {
                Slot::Layer(layer) => self.draw_layer(render_pass, layer, twins),
                Slot::Kind(kind) => self.draw_kind(render_pass, kind, twins),
                Slot::Placed { feature, band } => {
                    self.draw_placed(render_pass, feature, band, twins)
                }
                // Grass rendering (after terrain -- also writes depth)
                Slot::Grass => {
                    if let (Some(gp), Some(render_bg), Some(instance_bg), Some(args)) = (
                        &self.pipelines.grass,
                        &self.grass.render_uniform_bind_group,
                        &self.grass.render_instance_bind_group,
                        &self.grass.draw_args_buffer,
                    ) {
                        if self.grass.drawing && !self.draws.grass_cut() {
                            let group = PassGroup::open(render_pass, "Grass");
                            let slot = timer.and_then(|t| t.before(render_pass));
                            // Bind group 0 (transform): the grass's own view uniforms,
                            // so grass on a game's ground draws with no terrain loaded
                            if let Some(transform_bg) = &self.grass.transform_bind_group {
                                render_pass.set_bind_group(0, transform_bg, &[]);
                            }
                            if let Some(p) = pick(&gp.render_pipeline) {
                                render_pass.set_pipeline(p);
                            }
                            render_pass.set_bind_group(1, render_bg, &[]);
                            render_pass.set_bind_group(2, &self.lights.bind_group, &[]);
                            render_pass.set_bind_group(3, instance_bg, &[]);
                            render_pass.set_vertex_buffer(0, gp.blade_vertex_buffer.slice(..));
                            render_pass.set_index_buffer(
                                gp.blade_index_buffer.slice(..),
                                wgpu::IndexFormat::Uint16,
                            );
                            // The count is the compute pass's, culled to the view (ADR 0092)
                            if pick(&gp.render_pipeline).is_some() {
                                render_pass.draw_indexed_indirect(args, 0);
                            }
                            if let Some(t) = timer {
                                t.after(render_pass, slot);
                            }
                            group.close(render_pass);
                        }
                    } else if self.grass.drawing
                        && self.pipelines.grass.is_some()
                        && !self.draws.grass_cut()
                    {
                        // Listed (`log_scene_draws`) though not drawn
                        if let Some(t) = timer {
                            t.skip(1);
                        }
                    }
                }
                // Ocean rendering (after all opaque — writes depth so fog applies;
                // group 3 holds the grab-pass snapshots, or dummies when disabled)
                Slot::Water => {
                    if self.water_active() {
                        let group = PassGroup::open(render_pass, "Water");
                        match depth_twins {
                            // The overdraw view: the water's depth alone, so what lies
                            // beneath it is tested as in the frame
                            Some(depth) => self.water.draw_through(
                                render_pass,
                                self.pipelines.ocean.as_deref(),
                                &self.lights.bind_group,
                                |p| depth.get(p),
                            ),
                            None => self.water.draw(
                                render_pass,
                                self.pipelines.ocean.as_deref(),
                                &self.lights.bind_group,
                            ),
                        }
                        group.close(render_pass);
                    }
                }
                // 2D sprites (after billboards, instanced batched rendering)
                Slot::Sprites => {
                    if let Some(sp) = &self.pipelines.sprite2d {
                        if !self.sprite2d_batches.is_empty() {
                            let group = PassGroup::open(render_pass, "2D sprites");
                            let pipeline = pick(&sp.pipeline);
                            if let Some(p) = pipeline {
                                render_pass.set_pipeline(p);
                            }
                            render_pass.set_index_buffer(
                                sp.quad_index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            render_pass.set_bind_group(0, &sp.uniform_bind_group, &[]);
                            let drawn = self.draws.sprites_drawn();
                            for batch in self.sprite2d_batches.iter().take(drawn) {
                                let slot = timer.and_then(|t| t.before(render_pass));
                                render_pass.set_bind_group(1, &batch.instance_bind_group, &[]);
                                render_pass.set_bind_group(2, &batch.texture_bind_group, &[]);
                                if pipeline.is_some() {
                                    render_pass.draw_indexed(0..6, 0, 0..batch.instance_count);
                                }
                                if let Some(t) = timer {
                                    t.after(render_pass, slot);
                                }
                            }
                            group.close(render_pass);
                        }
                    }
                }
            }
            // Billboard sprites end the opaque band; after every opaque
            // draw, the grid: an overlay, not geometry (#346)
            if slot == Slot::Layer(Layer::Billboard) && twins.is_none() {
                self.draw_editor_grid(render_pass);
            }
        }

        if !phase.draws_rest() {
            return;
        }

        // Wireframe overlay pass (on top of solid geometry)
        if self.debug_state.mode == DebugMode::WireframeOverlay && twins.is_none() {
            let group = PassGroup::open(render_pass, "Wireframe overlay");
            render_pass.set_pipeline(&self.pipelines.main.overlay_line_pipeline);
            for draw in &self.wireframe_overlay_draws {
                render_pass.set_bind_group(0, &*draw.transform_bind_group, &[]);
                render_pass.set_bind_group(1, &*draw.material_bind_group, &[]);
                render_pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
                render_pass
                    .set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                render_pass.draw_indexed(0..draw.index_count, 0, 0..1);
            }
            self.draw_skinned_wireframes(render_pass);
            self.draw_terrain_wires(render_pass, false);
            group.close(render_pass);
        }
    }

    /// The terrain's triangles as lines (#1692), for the wireframe views:
    /// each chunk the camera sees through `fs_wire`, ink with its chunk's
    /// border in amber. `depth_first` draws every such chunk's depth before
    /// the lines, for the wireframe view, which has no lit terrain under them.
    /// Nothing until `update_from_world` has made the pipelines and edges.
    fn draw_terrain_wires<'a>(&'a self, render_pass: &mut wgpu::RenderPass<'a>, depth_first: bool) {
        let (Some(debug), Some(material)) = (
            self.pipelines.terrain_debug.as_deref(),
            &self.terrain.material_bind_group,
        ) else {
            return;
        };
        let chunks = || {
            self.draws
                .layer(Layer::Terrain)
                .iter()
                .filter(|item| item.drawn())
                .filter_map(|item| match &item.draw {
                    Draw::Terrain(n) => self.terrain_chunk_in_view(*n),
                    Draw::Static(_)
                    | Draw::Skinned(_)
                    | Draw::Echo(_)
                    | Draw::Billboard(_)
                    | Draw::Particles(_)
                    | Draw::Feature(_) => None,
                })
        };
        render_pass.set_bind_group(1, material, &[]);
        render_pass.set_bind_group(2, &self.lights.bind_group, &[]);
        if depth_first {
            render_pass.set_pipeline(&debug.depth);
            for draw in chunks() {
                render_pass.set_bind_group(0, &draw.transform_bind_group, &[]);
                render_pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
                render_pass
                    .set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                render_pass.draw_indexed(0..draw.index_count, 0, 0..1);
            }
        }
        render_pass.set_pipeline(&debug.wire);
        for draw in chunks() {
            let Some((wire, count)) = self.terrain.wire_of(draw) else {
                continue;
            };
            render_pass.set_bind_group(0, &draw.transform_bind_group, &[]);
            render_pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            render_pass.set_index_buffer(wire.slice(..), wgpu::IndexFormat::Uint32);
            render_pass.draw_indexed(0..count, 0, 0..1);
        }
    }

    /// Draw one layer of the list in the main pass: what the layer sets up
    /// once, then each item this camera draws through the main pass's
    /// selector, then what it puts back.
    ///
    /// `twins`: the overdraw view's (#1203), each draw through its
    /// pipeline's twin and one with none left out; without them, the
    /// frame's draw times are taken around each draw the list counts.
    fn draw_layer<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        layer: Layer,
        twins: Option<&'a Twins>,
    ) {
        let items = self.draws.layer(layer);
        if !items.iter().any(DrawItem::drawn) {
            return;
        }
        let timer = twins.is_none().then_some(&self.draw_times);
        // A layer this GPU can't draw still has its draws listed
        let listed = || {
            items
                .iter()
                .filter(|i| i.drawn() && self.main_pass_draws(i))
                .count()
        };
        match layer {
            // Their pipelines are bound by draw_main, as every other's
            Layer::Terrain => {
                let (Some(_), Some(mat_bg)) =
                    (&self.pipelines.terrain, &self.terrain.material_bind_group)
                else {
                    if let Some(t) = timer {
                        t.skip(listed());
                    }
                    return;
                };
                render_pass.set_bind_group(1, mat_bg, &[]);
                render_pass.set_bind_group(2, &self.lights.bind_group, &[]);
            }
            Layer::Billboard => {
                if self.pipelines.billboard.is_none() {
                    if let Some(t) = timer {
                        t.skip(listed());
                    }
                    return;
                }
            }
            // Re-bind lights for group 2 (billboard binds may have displaced them)
            Layer::BlendedStatic | Layer::Echo => {
                render_pass.set_bind_group(2, &self.lights.bind_group, &[]);
            }
            // Draws arrive pre-sorted (order-dependent blends far-to-near,
            // additive last) and all index one shared instance buffer (ADR 0068).
            Layer::Particles => {
                let (Some(_), Some(pp)) = (&self.pipelines.particle, &self.particle_buffers) else {
                    if let Some(t) = timer {
                        t.skip(listed());
                    }
                    return;
                };
                render_pass
                    .set_index_buffer(pp.quad_index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                render_pass.set_bind_group(0, &pp.uniform_bind_group, &[]);
                render_pass.set_bind_group(1, pp.instance_bind_group(), &[]);
            }
            Layer::OpaqueStatic | Layer::OpaqueSkinned | Layer::BlendedSkinned => {}
        }
        // A GPU debugger sees the layer as a group, and with draw markers
        // on each draw named by its entity (#1083)
        let group = PassGroup::open(render_pass, layer.label());
        let marks = crate::gpu_labels::draws();
        let mut label = DrawLabel::default();
        let mut state = MainPassState::default();
        state.bound.twins = twins;
        for (index, item) in items.iter().enumerate().filter(|(_, i)| i.drawn()) {
            let listed = self.main_pass_draws(item);
            if let Some(twins) = twins {
                if !listed || !self.twinned(item, twins) {
                    continue;
                }
            }
            // A batch's member (#1824): the batch draws once, at the first
            // of its members this camera draws, and its others not at all
            if let Some(member) = item.instance.filter(|_| self.instancing.scene_on) {
                let batch = &self.instancing.batches[member.batch as usize];
                if batch.lead == Some(index as u32) {
                    if marks {
                        self.draws
                            .mark_batch(render_pass, &mut label, item, batch.scene.len());
                    }
                    self.draw_batch(render_pass, member.batch, &mut state);
                }
                continue;
            }
            if marks && listed {
                self.draws.mark(render_pass, &mut label, item);
            }
            let slot = match timer {
                Some(t) if listed => t.before(render_pass),
                _ => None,
            };
            self.draw_main(render_pass, item, &mut state);
            if let Some(t) = timer {
                t.after(render_pass, slot);
            }
        }
        group.close(render_pass);
        match layer {
            // Restore the light bind group at slot 2: every line/overlay
            // pipeline that follows (wireframe overlay, normal arrows,
            // skeleton, gizmos) expects it there, and wgpu validates the
            // layout at draw time.
            Layer::Particles => render_pass.set_bind_group(2, &self.lights.bind_group, &[]),
            Layer::Terrain
            | Layer::OpaqueStatic
            | Layer::OpaqueSkinned
            | Layer::Billboard
            | Layer::BlendedStatic
            | Layer::BlendedSkinned
            | Layer::Echo => {}
        }
    }

    /// A feature kind's items in the scene pass (ADR 0141): the ones this
    /// camera draws, in the list's order, handed to their feature as one
    /// run, inside a debug group of the kind's name. The lights go back at
    /// group 2 after, for the band's next draw. The description lists each
    /// item; the frame's draw times count them untimed. The overdraw view
    /// counts the core's draws alone.
    fn draw_kind<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        kind: u16,
        twins: Option<&'a Twins>,
    ) {
        if twins.is_some() {
            return;
        }
        let run: Vec<&FeatureDraw> = self
            .draws
            .slot(Slot::Kind(kind))
            .iter()
            .filter(|i| i.drawn())
            .filter_map(|i| match &i.draw {
                Draw::Feature(d) => Some(d),
                _ => None,
            })
            .collect();
        let Some(first) = run.first() else {
            return;
        };
        self.draw_times.skip(run.len());
        let group = PassGroup::open(render_pass, first.answers.name);
        let mut cx = PassCx {
            pass: &mut *render_pass,
            lights: &self.lights.bind_group,
            view_proj: self.features.view_proj,
            shadow_layer: None,
        };
        self.feature_of(first)
            .draw_items(PassKind::Scene, &mut cx, &run);
        render_pass.set_bind_group(2, &self.lights.bind_group, &[]);
        group.close(render_pass);
    }

    /// A feature's draw at a scene band that is no item (ADR 0141): inside
    /// a debug group of its place's label, the lights put back after.
    fn draw_placed<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        feature: u16,
        band: crate::feature::Band,
        twins: Option<&'a Twins>,
    ) {
        if twins.is_some() {
            return;
        }
        let place = Place::Scene(band);
        for p in self
            .features
            .places
            .iter()
            .filter(|p| p.feature == feature && p.place == place)
        {
            let group = PassGroup::open(render_pass, p.label);
            let mut cx = PassCx {
                pass: &mut *render_pass,
                lights: &self.lights.bind_group,
                view_proj: self.features.view_proj,
                shadow_layer: None,
            };
            self.features.list[feature as usize].draw(place, &mut cx);
            render_pass.set_bind_group(2, &self.lights.bind_group, &[]);
            group.close(render_pass);
        }
    }

    /// Terrain chunk `n`, unless the camera can't see it.
    fn terrain_chunk_in_view(&self, n: u32) -> Option<&crate::terrain_pipeline::TerrainDrawCall> {
        chunk_in_view(&self.terrain.draws, self.camera_frustum.as_ref(), n)
    }

    /// Whether [`draw_main`](Self::draw_main) draws `item` (it passes over
    /// a terrain chunk out of view and a blended wireframe box), so a draw
    /// marker names only a draw.
    pub(super) fn main_pass_draws(&self, item: &DrawItem) -> bool {
        main_pass_draws(&self.terrain.draws, self.camera_frustum.as_ref(), item)
    }

    /// A replay's draw limit (#1089), once this camera's culls are made:
    /// the scene pass's draws past it are set aside, counted as
    /// `log_scene_draws` lists them. Nothing without one.
    pub(super) fn cut_draws_to_limit(&mut self) {
        flint_core::scope!("cut_draws_to_limit");
        let terrain = &self.terrain.draws;
        let frustum = self.camera_frustum.as_ref();
        let grass = self.grass.drawing && self.pipelines.grass.is_some();
        let sprites = if self.pipelines.sprite2d.is_some() {
            self.sprite2d_batches.len()
        } else {
            0
        };
        self.draws.cut_to_limit(
            |item| main_pass_draws(terrain, frustum, item),
            grass,
            sprites,
        );
    }

    /// The pipeline the main pass draws `item` through (#1151), by its
    /// kind, blend, vertex stage and sides; `None` when it draws nothing
    /// (a blended wireframe box, a particle draw that isn't there). What
    /// [`draw_main`](Self::draw_main) binds and the description names.
    pub(super) fn main_pipe(&self, item: &DrawItem) -> Option<MainPipe> {
        let woozy = item.wooze().is_some();
        let woozy_static = woozy && self.pipelines.wooze_standard.is_some();
        let woozy_skinned = woozy && self.pipelines.wooze_skinned.is_some();
        let opaque = item.blend == Blend::Opaque;
        let mode = item.blend.mesh_mode();
        let terrain_debug = self.pipelines.terrain_debug.is_some();
        Some(match &item.draw {
            // A debug view draws a chunk through `fs_debug`, and the
            // wireframe overlay lit under its lines (#1692); their pipelines
            // are made the frame the view is first asked for
            Draw::Terrain(_) if terrain_debug && self.debug_state.mode.as_u32() != 0 => {
                MainPipe::TerrainDebug
            }
            Draw::Terrain(_)
                if terrain_debug && self.debug_state.mode == DebugMode::WireframeOverlay =>
            {
                MainPipe::TerrainUnderLines
            }
            Draw::Terrain(_) => MainPipe::Terrain,
            Draw::Static(d) if d.is_wireframe => {
                if !opaque {
                    return None;
                }
                MainPipe::Line
            }
            Draw::Static(d) if opaque && self.instancing.scene_batched(item) => {
                MainPipe::MeshInstanced {
                    double_sided: d.double_sided,
                }
            }
            Draw::Static(d) if opaque => MainPipe::Mesh {
                woozy: woozy_static,
                double_sided: d.double_sided,
            },
            Draw::Static(_) => MainPipe::MeshBlended {
                woozy: woozy_static,
                mode,
            },
            Draw::Skinned(d) if opaque => MainPipe::Skinned {
                woozy: woozy_skinned,
                double_sided: d.double_sided,
            },
            Draw::Skinned(d) if d.soft_edge_only && !woozy_skinned => MainPipe::SkinnedSoftEdge,
            Draw::Skinned(_) => MainPipe::SkinnedBlended {
                woozy: woozy_skinned,
                mode,
            },
            Draw::Billboard(_) => MainPipe::Billboard,
            Draw::Echo(_) => MainPipe::Echo {
                lighten: item.blend == Blend::Lighten,
            },
            Draw::Particles(n) => MainPipe::Particles(self.particle_draws.get(*n as usize)?.blend),
            // A feature's kind draws through its own (`draw_kind`)
            Draw::Feature(_) => return None,
        })
    }

    /// The pipelines the main pass binds for `item` (#1203: the overdraw
    /// view makes their twins).
    pub(super) fn item_pipelines(&self, item: &DrawItem) -> Vec<wgpu::RenderPipeline> {
        let Some(MainPipelines { back, front }) = self
            .main_pipe(item)
            .and_then(|pipe| pipe.pipelines(&self.pipelines))
        else {
            return Vec::new();
        };
        back.into_iter().chain([front]).cloned().collect()
    }

    /// Whether every pipeline `item` binds has a twin in `twins`.
    // A wgpu handle hashes and compares by identity, which never changes
    #[allow(clippy::mutable_key_type)]
    fn twinned(&self, item: &DrawItem, twins: &Twins) -> bool {
        let pipelines = self.item_pipelines(item);
        !pipelines.is_empty() && pipelines.iter().all(|p| twins.contains_key(p))
    }

    /// The main pass's selector: one item, through the pipelines its
    /// [`main_pipe`](Self::main_pipe) hands it, and nothing else.
    fn draw_main<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        item: &'a DrawItem,
        state: &mut MainPassState<'a>,
    ) {
        let Some(pipelines) = self
            .main_pipe(item)
            .and_then(|pipe| pipe.pipelines(&self.pipelines))
        else {
            return;
        };
        let MainPipelines { back, front } = pipelines;
        match &item.draw {
            Draw::Terrain(n) => {
                let Some(draw) = self.terrain_chunk_in_view(*n) else {
                    return;
                };
                state.bound.set(render_pass, front);
                render_pass.set_bind_group(0, &draw.transform_bind_group, &[]);
                render_pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
                render_pass
                    .set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                render_pass.draw_indexed(0..draw.index_count, 0, 0..1);
            }
            Draw::Static(draw) => {
                render_pass.set_bind_group(0, &*draw.transform_bind_group, &[]);
                render_pass.set_bind_group(1, &*draw.material_bind_group, &[]);
                render_pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
                render_pass
                    .set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                if let Some(back) = back {
                    state.bound.set(render_pass, back);
                    render_pass.draw_indexed(0..draw.index_count, 0, 0..1);
                }
                state.bound.set(render_pass, front);
                render_pass.draw_indexed(0..draw.index_count, 0, 0..1);
            }
            Draw::Skinned(draw) => {
                render_pass.set_bind_group(0, &*draw.transform_bind_group, &[]);
                render_pass.set_bind_group(1, &*draw.material_bind_group, &[]);
                // An opaque one finds the lights at group 2 already
                if item.blend != Blend::Opaque {
                    render_pass.set_bind_group(2, &self.lights.bind_group, &[]);
                }
                render_pass.set_bind_group(3, &*draw.bone_bind_group, &[]);
                render_pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
                render_pass
                    .set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                if let Some(back) = back {
                    state.bound.set(render_pass, back);
                    render_pass.draw_indexed(0..draw.index_count, 0, 0..1);
                }
                state.bound.set(render_pass, front);
                render_pass.draw_indexed(0..draw.index_count, 0, 0..1);
            }
            Draw::Billboard(draw) => {
                let Some(bp) = &self.pipelines.billboard else {
                    return;
                };
                state.bound.set(render_pass, front);
                render_pass.set_bind_group(0, &draw.billboard_bind_group, &[]);
                render_pass.set_bind_group(1, &draw.texture_bind_group, &[]);
                render_pass
                    .set_index_buffer(bp.quad_index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                render_pass.draw_indexed(0..6, 0, 0..1);
            }
            // Front faces only, and in a fixed order with no depth write, so
            // they can't hide each other: drawing the back faces as well would
            // double every two-sided leaf card and muddy the crown. They test
            // against depth, so the part of a copy behind its own tree stays
            // hidden. A prop whose echoes may only add light (`echo_blend =
            // "lighten"`) draws them with a max blend instead.
            Draw::Echo(draw) => {
                state.bound.set(render_pass, front);
                // A tree's echoes share a transform, and an echo's parts its
                // bones, so a grove rebinds those far less often than it draws.
                if state
                    .transform
                    .is_none_or(|t| !std::sync::Arc::ptr_eq(t, &draw.transform_bind_group))
                {
                    render_pass.set_bind_group(0, &*draw.transform_bind_group, &[]);
                    state.transform = Some(&draw.transform_bind_group);
                }
                if state
                    .bones
                    .is_none_or(|b| !std::sync::Arc::ptr_eq(b, &draw.bone_bind_group))
                {
                    render_pass.set_bind_group(3, &*draw.bone_bind_group, &[]);
                    state.bones = Some(&draw.bone_bind_group);
                }
                render_pass.set_bind_group(1, &*draw.material_bind_group, &[]);
                render_pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
                render_pass
                    .set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                render_pass.draw_indexed(0..draw.index_count, 0, 0..1);
            }
            Draw::Particles(n) => {
                let Some(draw) = self.particle_draws.get(*n as usize) else {
                    return;
                };
                state.bound.set(render_pass, front);
                render_pass.set_bind_group(2, draw.texture_bind_group.as_ref(), &[]);
                let first = draw.first_instance;
                render_pass.draw_indexed(0..6, 0, first..first + draw.instance_count);
            }
            // Drawn by its feature, a run at a time (`draw_kind`)
            Draw::Feature(_) => {}
        }
    }

    /// One batch (#1824) in the scene pass: every copy this camera draws,
    /// each its slot of the instance array by the scene's slot list.
    fn draw_batch<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        batch: u32,
        state: &mut MainPassState<'a>,
    ) {
        let b = &self.instancing.batches[batch as usize];
        let (Some((bind, slots)), Some(MainPipelines { front, .. })) = (
            self.instancing.scene_binds(),
            MainPipe::MeshInstanced {
                double_sided: b.double_sided,
            }
            .pipelines(&self.pipelines),
        ) else {
            return;
        };
        state.bound.set(render_pass, front);
        render_pass.set_bind_group(0, bind, &[]);
        render_pass.set_bind_group(1, &*b.material_bind_group, &[]);
        render_pass.set_vertex_buffer(0, b.vertex_buffer.slice(..));
        render_pass.set_vertex_buffer(1, slots.slice(..));
        render_pass.set_index_buffer(b.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        render_pass.draw_indexed(0..b.index_count, 0, b.scene.clone());
    }
    /// Each style id's screen bounds this frame (#385): the projected world
    /// bounds of exactly the draws the mask draws for it (terrain chunks in
    /// view, opaque and transparent models and boxes, skinned meshes as
    /// posed, billboards' quads), so a styled pixel is always inside its
    /// id's rect.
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
            let Some(id) = item.entity.as_ref().and_then(|e| ids.get(e).copied()) else {
                continue;
            };
            // What the mask draws for an id, and where
            let aabb = match &item.draw {
                Draw::Terrain(n) => match self.terrain.draws.get(*n as usize) {
                    Some(d) => Some((d.aabb_min, d.aabb_max)),
                    None => continue,
                },
                Draw::Static(d) if !d.is_wireframe => d.world_aabb.or(d.style_aabb),
                Draw::Skinned(d) => d.world_aabb,
                // Its quad under any turn of the camera (#1011)
                Draw::Billboard(d) => Some(d.world_aabb),
                // Its kind's answers (ADR 0141): masked as it is, where its
                // bounds say (none: anywhere)
                Draw::Feature(d) if d.answers.styled && d.answers.geometry != Redraw::None => {
                    d.bounds
                }
                Draw::Feature(_) => continue,
                // Not in the mask
                Draw::Static(_) | Draw::Echo(_) | Draw::Particles(_) => continue,
            };
            bounds.add(id, of(aabb));
        }
        bounds
    }

    /// Run post-processing: SSAO, bloom, composite HDR → sRGB.
    /// `depth_key`: who vouches for `depth_view` (the HDR chain for the
    /// scaled scene's own, the caller's id for theirs), so bind groups over
    /// it can be kept (#139, #379).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_postprocess(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        depth_view: &wgpu::TextureView,
        depth_key: crate::bind_cache::DepthKey<'_>,
        target_view: &wgpu::TextureView,
        camera: &Camera,
        scopes: &mut crate::frame_capture::FrameScopes,
    ) {
        flint_core::scope!("render_postprocess");
        let pp = match &self.postprocess_pipeline {
            Some(pp) => pp,
            None => return,
        };
        let resources = match &self.postprocess_resources {
            Some(r) => r,
            None => return,
        };

        // GPU timing (ADR 0108): each effect is a scope of its own (#120),
        // so a slow frame names its pass, and a debug group of the same name
        // for GPU debuggers (#1083). All of them are in the frame's one
        // encoder (#139).
        let config = &self.postprocess_config;
        // The depth the post chain reads, in the description's names (#1084)
        let sd = self.scene_depth_id();

        // Stylize passes (#262). The frame every style reads; each stage
        // sets its own size and format.
        let ids = &self.style_mask.ids;
        // The `style` debug view shows the mask over the plain scene (#334):
        // mask_view runs alone, so no other style's output speckles its hues
        let solo = (self.debug_state.mode == DebugMode::StyleMask).then_some("mask_view");
        // and the `edges` view (#349) shows the ASCII style's edge passes
        // over the plain scene: ASCII alone, drawing its edge view
        let solo = solo.or((self.debug_state.mode == DebugMode::StyleEdges).then_some("ascii"));
        let hdr_styles = crate::stylize::solo(
            pp.styles
                .active(crate::stylize::StyleStage::Hdr, config, ids, &self.styles),
            solo,
        );
        let display_styles = crate::stylize::solo(
            pp.styles.active(
                crate::stylize::StyleStage::Display,
                config,
                ids,
                &self.styles,
            ),
            solo,
        );
        // The styles this frame runs, for its description (#1084)
        if let Some(styles) = scopes.log().and_then(|l| l.styles()) {
            for (stage, list) in [("hdr", &hdr_styles), ("display", &display_styles)] {
                styles.extend(
                    list.iter()
                        .map(|(d, _)| crate::frame_capture::StyleDescription {
                            name: d.name.to_string(),
                            stage: stage.to_string(),
                            blend: config.styles.blend(d.name),
                        }),
                );
            }
        }
        // The entity style mask (#263), drawn this frame by encode_to while
        // a style that reads it is on
        let style_mask = self.styles.any_uses_mask(config, ids).then(|| {
            resources.styles.get(
                device,
                crate::style_mask::MASK_TARGET,
                crate::style_mask::STYLE_MASK_FORMAT,
                resources.width,
                resources.height,
            )
        });
        // The style albedo (#869), drawn this frame by encode_to while a
        // style that reads it is on
        let style_albedo = self.styles.any_uses_albedo(config, ids).then(|| {
            resources.styles.get(
                device,
                crate::style_albedo::ALBEDO_TARGET,
                crate::style_albedo::ALBEDO_FORMAT,
                resources.width,
                resources.height,
            )
        });
        // Where each id's entities are (#385), for styles' scissors, and
        // with the scissor off too for what a style keeps only around its
        // entities (#930: ASCII's edge cells)
        let style_bounds = if style_mask.is_some() {
            self.style_bounds(&camera.view_projection_matrix())
        } else {
            crate::style_mask::StyleBounds::default()
        };
        let style_assets = self.asset_scope();
        let mut style_frame = (!hdr_styles.is_empty() || !display_styles.is_empty()).then(|| {
            crate::stylize::StyleFrame {
                device,
                queue,
                config,
                descriptor: hdr_styles.first().or(display_styles.first()).unwrap().0,
                styles: &self.styles,
                width: resources.width,
                height: resources.height,
                format: crate::postprocess::HDR_FORMAT,
                depth: depth_view,
                depth_size: [resources.width, resources.height],
                depth_key,
                camera: crate::stylize::StyleCamera {
                    view_proj: camera.view_projection_matrix(),
                    inv_view_proj: camera.inverse_view_projection_matrix(),
                    position: camera.position_array(),
                    near: camera.near,
                    far: camera.far,
                },
                mask: style_mask.as_ref().map(|m| &m.view),
                mask_fades: self.style_mask_fades(),
                style_ids: &self.style_mask.ids,
                style_bounds: &style_bounds,
                scissor: self.style_mask.scissor,
                edges: None,
                albedo: style_albedo,
                linear_sampler: &pp.linear_sampler,
                // held on twos under a whole-frame motion_hold (#405)
                time: self.post_time(),
                dt: self.style_dt,
                frame: self
                    .style_frame_serial
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                history_epoch: self.style_history_epoch,
                pixels_per_point: self.pixels_per_point,
                scene_dir: self.scene_dir.as_deref(),
                assets: &style_assets,
                debug_mode: self.debug_state.mode,
                binds: &resources.binds,
                targets: &resources.styles,
                snapped_ownership: None,
            }
        });

        // Shared geometry edges (#301): once, before either stage, for every
        // style on this frame that needs them
        if let Some(frame) = &mut style_frame {
            let both: Vec<_> = hdr_styles.iter().chain(&display_styles).copied().collect();
            let edges =
                pp.styles
                    .encode_edges(&both, frame, encoder, &mut |label, encoder, run| {
                        self.run_style_part(device, scopes, label, encoder, run, None, None, None)
                    });
            frame.edges = edges;
            scopes.note(crate::stylize::edges::EDGE_LABEL, |p| {
                p.reads(&[sd]).writes(&["style edges"]);
            });
        }

        // HDR stage: Kuwahara and friends, in linear HDR at scene resolution
        let hdr_steps = crate::stylize::plan(hdr_styles.len(), false);
        // Where each style writes, for a captured frame's taps (#1085)
        let hdr_dsts = style_dsts(
            scopes.taps.is_some(),
            &hdr_styles,
            &hdr_steps,
            crate::stylize::StyleStage::Hdr,
            "hdr_scene",
            "",
        );
        let hdr_result = match &mut style_frame {
            Some(frame) if !hdr_styles.is_empty() => crate::stylize::run_stage(
                &hdr_styles,
                &hdr_steps,
                frame,
                crate::stylize::StyleStage::Hdr,
                encoder,
                crate::stylize::StyleInput {
                    view: &resources.hdr_view,
                    id: crate::stylize::input_id::HDR,
                },
                None,
                pp.styles.blend_pass(),
                pp.styles.ownership(),
                pp.styles.fade(),
                &mut |label, encoder, run| {
                    let dst = dst_of(&hdr_dsts, label);
                    let refuse = history_refusal(scopes.knobs.is_some(), &hdr_styles, label);
                    let held = held_of(scopes.taps.is_some(), &hdr_styles, label);
                    self.run_style_part(device, scopes, label, encoder, run, dst, refuse, held)
                },
            ),
            _ => None,
        };
        log_style_steps(
            scopes,
            &hdr_styles,
            &hdr_steps,
            crate::stylize::StyleStage::Hdr,
            "hdr_scene",
            "",
            sd,
        );
        self.log_skipped_styles(scopes, crate::stylize::StyleStage::Hdr, &hdr_styles);
        let hdr_scene = hdr_result.as_ref().map(|(t, id)| (&t.view, *id));
        // The target the HDR stage left its result in, by the
        // description's name: the ping its last step wrote
        let hdr_result_id = match hdr_steps.last() {
            Some(&(_, slot)) if hdr_scene.is_some() => slot_id(
                crate::stylize::StyleStage::Hdr,
                slot,
                "hdr_scene",
                "hdr_scene",
            ),
            _ => "hdr_scene",
        };

        // Run SSAO if enabled
        if config.enabled && config.ssao_enabled {
            scopes.run("SSAO", encoder, &mut |encoder| {
                pp.run_ssao(
                    queue, encoder, device, resources, config, depth_view, depth_key, camera,
                )
            });
            scopes.note("SSAO", |p| {
                p.reads(&[sd]).writes(&["ssao", "ssao_blur"]);
            });
            self.tap_pass(device, scopes, encoder, "SSAO");
        } else {
            scopes.skip("SSAO", || self.post_off_reason("ssao_enabled"));
        }

        // Run volumetric (god rays) if enabled and shadows are available
        if config.enabled && config.volumetric_enabled {
            if let Some(shadow_pass) = &self.shadow_pass {
                if self.shadows_drawn() {
                    scopes.run("Volumetric", encoder, &mut |encoder| {
                        pp.run_volumetric(
                            queue,
                            encoder,
                            device,
                            resources,
                            config,
                            depth_view,
                            depth_key,
                            camera,
                            crate::postprocess::VolumetricShadow {
                                view: &shadow_pass.shadow_view,
                                sampler: &shadow_pass.shadow_sampler,
                                uniforms: &shadow_pass.shadow_uniforms_buffer,
                                lights: &self.lights.buffer,
                            },
                        )
                    });
                    scopes.note("Volumetric", |p| {
                        p.reads(&[sd, "shadow_map"])
                            .writes(&["volumetric", "volumetric_blur"]);
                    });
                    self.tap_pass(device, scopes, encoder, "Volumetric");
                }
            }
            if !self.shadows_drawn() || self.shadow_pass.is_none() {
                scopes.skip("Volumetric", || {
                    "no sun shadow map to march through this frame".to_string()
                });
            }
        } else {
            scopes.skip("Volumetric", || self.post_off_reason("volumetric_enabled"));
        }

        // Run bloom if post-processing effects are enabled. It reads the
        // unstylized scene, unless an HDR style that ran says it feeds
        // bloom (#300): then the stage's result, so the style's own bright
        // shapes glow.
        if config.enabled && config.bloom_enabled && resources.bloom_mip_count > 0 {
            let source = match hdr_scene {
                Some((view, id)) if hdr_styles.iter().any(|(d, _)| d.feeds_bloom_in(config)) => {
                    crate::stylize::StyleInput { view, id }
                }
                _ => crate::stylize::StyleInput {
                    view: &resources.hdr_view,
                    id: crate::stylize::input_id::HDR,
                },
            };
            let from_style = source.id != crate::stylize::input_id::HDR;
            // A captured frame reads each step's mip as it's written (#1085):
            // the upsample writes over the downsample's
            flint_core::scope!("encode_part", "Bloom");
            // Each step overwrites its mip (the upsample adds into what
            // the downsample just wrote), so a repeat is the same work
            let bloom_times = scopes.times("Bloom");
            if let Some(scope) = scopes.begin_times(encoder, "Bloom", bloom_times) {
                scopes.repeat(bloom_times, |scopes| {
                    if scopes.taps.is_some() {
                        pp.run_bloom(
                            queue,
                            encoder,
                            device,
                            resources,
                            config,
                            &source,
                            Some(&mut |encoder, mip, step| {
                                let id = format!("bloom_mip_{mip}");
                                self.tap_step(device, scopes, encoder, "Bloom", &id, step)
                            }),
                        );
                    } else {
                        pp.run_bloom(queue, encoder, device, resources, config, &source, None);
                    }
                });
                scopes.end(encoder, scope);
                let mips = resources.bloom_mips.len();
                scopes.note("Bloom", |p| {
                    p.reads(&[if from_style {
                        hdr_result_id
                    } else {
                        "hdr_scene"
                    }]);
                    for i in 0..mips {
                        p.writes(&[&format!("bloom_mip_{i}")]);
                    }
                });
            }
        } else if config.enabled && config.bloom_enabled {
            scopes.skip("Bloom", || "no bloom mips at this size".to_string());
        } else {
            scopes.skip("Bloom", || self.post_off_reason("bloom_enabled"));
        }

        // FXAA (ADR 0050): when active, composite renders into the lazily
        // allocated intermediate instead of the swapchain, and the FXAA pass
        // resolves intermediate → target. `encode_to` builds both before the
        // frame (#297); both Options are still checked, falling back to the
        // direct path.
        let fxaa_active = self.postprocess_config.enabled
            && self.postprocess_config.fxaa
            && pp.fxaa.is_some()
            && resources.fxaa.is_some();
        let final_target = if fxaa_active {
            &resources.fxaa.as_ref().unwrap().view
        } else {
            target_view
        };
        // Display stage (#262): with display styles on, the composite draws
        // into the stage's input at output resolution, and the last style
        // writes what the composite would have. The plan (#302) reuses the
        // input as a ping, and with FXAA on its intermediate as the other
        // texture, so the stage adds at most one full-size texture to
        // FXAA's (two without FXAA, from three styles on: in + one ping).
        let display_size = self.surface_size;
        let (composite_slot, display_steps) =
            crate::stylize::display_plan(display_styles.len(), fxaa_active);
        let display_in = (!display_styles.is_empty()).then(|| {
            resources.styles.get(
                device,
                "style display in",
                pp.surface_format,
                display_size.0,
                display_size.1,
            )
        });
        let composite_target = match (&display_in, composite_slot) {
            (Some(input), crate::stylize::Slot::Input) => &input.view,
            _ => final_target,
        };
        // The scene the composite reads: the HDR styles' result, or the
        // HDR buffer
        let scene = match hdr_scene {
            Some((view, id)) => crate::stylize::StyleInput { view, id },
            None => crate::stylize::StyleInput {
                view: &resources.hdr_view,
                id: crate::stylize::input_id::HDR,
            },
        };
        // Composite: HDR + bloom + SSAO + volumetric + fog → tonemapped sRGB surface
        // (always runs — this is what converts Rgba16Float → surface format)
        let composite_timed = !fxaa_active && scopes.timer.is_some();
        // It writes its target whole, so a repeat is the same work (#1317)
        let composite_times = scopes.times("Composite");
        if composite_times == 0 {
            scopes.skip("Composite", || {
                crate::frame_capture::SKIPPED_BY_KNOB.to_string()
            });
        } else if let Some(log) = scopes.log() {
            let pass = log.ran("Composite", composite_timed);
            pass.reads(&[hdr_result_id, sd]);
            if config.bloom_enabled && !resources.bloom_mips.is_empty() {
                pass.reads(&["bloom_mip_0"]);
            }
            if config.ssao_enabled {
                pass.reads(&["ssao_blur"]);
            }
            if config.volumetric_enabled {
                pass.reads(&["volumetric_blur"]);
            }
            pass.writes(&[match (&display_in, composite_slot, fxaa_active) {
                (Some(_), crate::stylize::Slot::Input, _) => "style display in",
                (_, _, true) => "fxaa_in",
                _ => "surface",
            }]);
        }
        pp.composite(
            queue,
            encoder,
            device,
            resources,
            &self.postprocess_config,
            composite_target,
            depth_view,
            depth_key,
            camera,
            // Same f64 phase wrap as the ocean upload — keeps mode animation
            // precise over long sessions. Headless render leaves this 0.0.
            // Held on twos under a whole-frame motion_hold (#405).
            self.post_time(),
            self.ground_fog.as_ref(),
            &scene,
            // The fog veil (#513), while this frame drew it and the
            // composite reads the HDR buffer it was drawn over (an HDR
            // style's result isn't that picture)
            resources
                .fog_veil
                .as_ref()
                .filter(|_| self.fog_veil.drawn && hdr_scene.is_none()),
            if fxaa_active {
                None
            } else {
                scopes.timer.as_mut()
            },
            composite_times,
        );
        if composite_times > 0 {
            self.tap_pass(device, scopes, encoder, "Composite");
        }

        if let (Some(frame), Some(input)) = (&mut style_frame, &display_in) {
            let display_dsts = style_dsts(
                scopes.taps.is_some(),
                &display_styles,
                &display_steps,
                crate::stylize::StyleStage::Display,
                "style display in",
                if fxaa_active { "fxaa_in" } else { "surface" },
            );
            frame.width = input.width;
            frame.height = input.height;
            frame.format = pp.surface_format;
            crate::stylize::run_stage(
                &display_styles,
                &display_steps,
                frame,
                crate::stylize::StyleStage::Display,
                encoder,
                crate::stylize::StyleInput {
                    view: &input.view,
                    id: crate::stylize::input_id::DISPLAY_IN,
                },
                // Read back only when it's FXAA's intermediate
                Some(crate::stylize::StyleInput {
                    view: final_target,
                    id: crate::stylize::input_id::FXAA_IN,
                }),
                pp.styles.blend_pass(),
                pp.styles.ownership(),
                pp.styles.fade(),
                &mut |label, encoder, run| {
                    let dst = dst_of(&display_dsts, label);
                    let refuse = history_refusal(scopes.knobs.is_some(), &display_styles, label);
                    let held = held_of(scopes.taps.is_some(), &display_styles, label);
                    self.run_style_part(device, scopes, label, encoder, run, dst, refuse, held)
                },
            );
            log_style_steps(
                scopes,
                &display_styles,
                &display_steps,
                crate::stylize::StyleStage::Display,
                "style display in",
                if fxaa_active { "fxaa_in" } else { "surface" },
                sd,
            );
        }
        self.log_skipped_styles(scopes, crate::stylize::StyleStage::Display, &display_styles);

        if fxaa_active {
            let timed = scopes.timer.is_some();
            let fxaa_times = scopes.times("FXAA");
            if fxaa_times == 0 {
                scopes.skip("FXAA", || crate::frame_capture::SKIPPED_BY_KNOB.to_string());
            } else {
                if let Some(log) = scopes.log() {
                    log.ran("FXAA", timed)
                        .reads(&["fxaa_in"])
                        .writes(&["surface"]);
                }
                pp.run_fxaa(
                    queue,
                    encoder,
                    device,
                    resources,
                    target_view,
                    scopes.timer.as_mut(),
                    fxaa_times,
                );
                self.tap_pass(device, scopes, encoder, "FXAA");
            }
        } else {
            scopes.skip("FXAA", || self.post_off_reason("fxaa"));
        }
    }

    /// Log each style that is on but left out of this frame's chain, and
    /// why (#399's blend 0, #406's reveal 0).
    fn log_skipped_styles(
        &self,
        scopes: &mut crate::frame_capture::FrameScopes,
        stage: crate::stylize::StyleStage,
        ran: &[(
            &crate::stylize::StyleDescriptor,
            &dyn crate::stylize::StylePass,
        )],
    ) {
        if scopes.log.is_none() {
            return;
        }
        let config = &self.postprocess_config;
        for d in self.styles.iter() {
            if d.stage != stage || !d.is_on(config, &self.style_mask.ids) {
                continue;
            }
            if ran.iter().any(|(r, _)| std::ptr::eq(*r, d)) {
                continue;
            }
            let why = if !config.enabled {
                "post-processing is off".to_string()
            } else if config.styles.blend(d.name) <= 0.0 {
                "blend 0: the chain skips it, the frame is the one without it".to_string()
            } else if !config.styles.shows_in(d.name, config) {
                "not shown this frame (reveal 0, or a tear with no tear)".to_string()
            } else {
                "on but not built yet".to_string()
            };
            scopes.skip(d.label, || why);
        }
    }
}

/// Log what each style of one stage read and wrote, from the plan it ran
/// by (#1084): a step's source and destination slots as target ids.
fn log_style_steps(
    scopes: &mut crate::frame_capture::FrameScopes,
    styles: &[(
        &crate::stylize::StyleDescriptor,
        &dyn crate::stylize::StylePass,
    )],
    steps: &[(crate::stylize::Slot, crate::stylize::Slot)],
    stage: crate::stylize::StyleStage,
    input: &str,
    last: &str,
    sd: &str,
) {
    if scopes.log.is_none() {
        return;
    }
    for ((d, _), (src, dst)) in styles.iter().zip(steps.iter().copied()) {
        let (src, dst) = (
            slot_id(stage, src, input, last),
            slot_id(stage, dst, input, last),
        );
        scopes.note(d.label, |p| {
            p.reads(&[&src, sd]).writes(&[&dst]);
        });
    }
}

/// Each style of one stage with the target its step writes (#1085), by the
/// description's names: what a captured frame reads as the style ends.
/// Empty, and nothing allocated, unless the frame is `capturing`.
fn style_dsts(
    capturing: bool,
    styles: &[(
        &crate::stylize::StyleDescriptor,
        &dyn crate::stylize::StylePass,
    )],
    steps: &[(crate::stylize::Slot, crate::stylize::Slot)],
    stage: crate::stylize::StyleStage,
    input: &'static str,
    last: &'static str,
) -> Vec<(&'static str, &'static str)> {
    if !capturing {
        return Vec::new();
    }
    styles
        .iter()
        .zip(steps.iter().copied())
        .map(|((d, _), (_, dst))| (d.label, slot_id(stage, dst, input, last)))
        .collect()
}

/// The target `label`'s style writes, from [`style_dsts`].
fn dst_of(dsts: &[(&'static str, &'static str)], label: &str) -> Option<&'static str> {
    dsts.iter().find(|(l, _)| *l == label).map(|(_, d)| *d)
}

/// Why the style drawn as `label` draws once whatever a pass knob's repeat
/// asks (#1317): it keeps history from frame to frame. Asked only while a
/// host has knobs on.
fn history_refusal(
    knobs_on: bool,
    styles: &[(
        &crate::stylize::StyleDescriptor,
        &dyn crate::stylize::StylePass,
    )],
    label: &str,
) -> Option<&'static str> {
    (knobs_on
        && styles
            .iter()
            .any(|(d, p)| d.label == label && p.keeps_history()))
    .then_some(crate::pass_knobs::KEEPS_HISTORY)
}

/// Where the style drawing as `label` notes the textures it holds itself,
/// while the frame is captured (#1161): `None` on every other frame, and for
/// a part that is no style's own (a blend, the ownership cut).
fn held_of<'a>(
    capturing: bool,
    styles: &[(
        &crate::stylize::StyleDescriptor,
        &'a dyn crate::stylize::StylePass,
    )],
    label: &str,
) -> Option<&'a crate::stylize::HeldTargets> {
    if !capturing {
        return None;
    }
    styles
        .iter()
        .find(|(d, _)| d.label == label)
        .and_then(|(_, p)| p.held_targets())
}

/// A style stage's slot as the description names its target: the stage's
/// input, one of its two pings (`stylize`'s `HDR_PINGS` / `DISPLAY_PINGS`),
/// or where its last style writes.
fn slot_id<'a>(
    stage: crate::stylize::StyleStage,
    slot: crate::stylize::Slot,
    input: &'a str,
    last: &'a str,
) -> &'a str {
    let pings = match stage {
        crate::stylize::StyleStage::Hdr => ["style hdr ping 0", "style hdr ping 1"],
        crate::stylize::StyleStage::Display => ["style display ping 0", "style display ping 1"],
    };
    match slot {
        crate::stylize::Slot::Input => input,
        crate::stylize::Slot::Ping(n) => pings[n as usize & 1],
        crate::stylize::Slot::Final => last,
    }
}

/// Terrain chunk `n` of `terrain`, unless `frustum` can't see it.
fn chunk_in_view<'a>(
    terrain: &'a [crate::terrain_pipeline::TerrainDrawCall],
    frustum: Option<&crate::frustum::Frustum>,
    n: u32,
) -> Option<&'a crate::terrain_pipeline::TerrainDrawCall> {
    let draw = terrain.get(n as usize)?;
    let hidden = frustum.is_some_and(|f| !f.aabb_visible(draw.aabb_min, draw.aabb_max));
    (!hidden).then_some(draw)
}

/// [`SceneRenderer::main_pass_draws`] from the fields it reads, so a walk
/// that changes the draw list can ask it.
fn main_pass_draws(
    terrain: &[crate::terrain_pipeline::TerrainDrawCall],
    frustum: Option<&crate::frustum::Frustum>,
    item: &DrawItem,
) -> bool {
    match &item.draw {
        Draw::Terrain(n) => chunk_in_view(terrain, frustum, *n).is_some(),
        Draw::Static(d) => item.blend == Blend::Opaque || !d.is_wireframe,
        Draw::Skinned(_)
        | Draw::Echo(_)
        | Draw::Billboard(_)
        | Draw::Particles(_)
        | Draw::Feature(_) => true,
    }
}
