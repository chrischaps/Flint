//! Depth-tested world text (ADR 0104).
//!
//! Scripts queue `WorldText`s with `draw_world_text`. Each frame the player
//! lays them out with egui's fonts, the HUD's own, inside the egui pass, so
//! any glyph they need reaches the font atlas with that pass's upload. After
//! the pass each label is tessellated on its own and its vertices are moved
//! into the 3D frame: a billboard keeps its screen layout at its anchor's
//! depth, and text on a plane is laid in that plane and projected corner by
//! corner. They're drawn onto the HUD's target before the HUD, against the
//! scene's resolved depth (`LessEqual`, no depth write), sampling egui's
//! font atlas (and, for a wide stroke or a glow, the HUD's halo picture,
//! #626). Colours, strokes, glows and shadows are the HUD's, and so is the
//! blend, so a name looks the same as it would drawn with `draw_text_opts`.
//! Fog, bloom and tonemapping don't touch it.

use super::fonts::{resolve_font_id, text_layout_job, warn_missing_glyphs, TextScale};
use super::hud_render::to_color32;
use super::text_halo::{stamp_offsets, wants_halo, HaloSpec, TextHalos};
use bytemuck::{Pod, Zeroable};
use flint_core::world_text::WorldText;
use flint_render::TrustedShader;
use flint_render::WORLD_LINE_DEPTH_SLACK as DEPTH_SLACK;
use std::collections::HashSet;
use std::ops::Range;

/// The camera and screen a frame's text is laid out for.
#[derive(Debug, Clone, Copy)]
pub(super) struct TextView {
    /// Column-major view-projection (`m[col][row]`), wgpu clip space.
    pub view_proj: [[f32; 4]; 4],
    /// Camera position in world space.
    pub eye: [f32; 3],
    /// Screen size in logical points.
    pub screen: [f32; 2],
    /// Physical pixels per logical point.
    pub px_per_point: f32,
}

/// Text on a plane is rasterised at the size its em spans on screen, in
/// whole pixels, held to this range. Whole pixels keep the font atlas to a
/// few sizes as the camera moves.
const PLANE_EM_PX: (f32, f32) = (4.0, 128.0);

/// A size on a plane at least this many world units, whose em is longer
/// than its distance from the camera, is taken for points and warned of
/// (#1182):
/// `size: 15.0` with `facing` asks for a 15 m em, which a camera a few
/// metres off sees as a corner of one glyph, or not at all.
const POINTS_LIKE_SIZE: f32 = 4.0;

/// Where a label's layout, in points with its anchor at the origin and y
/// down, goes in the frame.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Place {
    /// Facing the screen: `origin` is the anchor in NDC, `per_point` NDC
    /// units per point, `depth` the anchor's NDC depth.
    Screen {
        origin: [f32; 2],
        per_point: [f32; 2],
        depth: f32,
    },
    /// In a plane: a point is `at + right·x·k − up·y·k`, projected.
    Plane {
        at: [f32; 3],
        right: [f32; 3],
        up: [f32; 3],
        k: f32,
    },
}

/// A label laid out, waiting for the tessellator.
pub(super) struct Laid {
    shapes: Vec<egui::Shape>,
    place: Place,
}

/// One vertex of a glyph quad. Layout must match `VsIn` in
/// `world_text_shader.wgsl`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable, PartialEq)]
pub(super) struct GlyphVertex {
    /// Clip-space position. A billboard's has `w = 1`; a plane's keeps its
    /// true `w`, so the glyphs are sampled in perspective.
    pub position: [f32; 4],
    /// Normalised font-atlas coordinates.
    pub uv: [f32; 2],
    /// Premultiplied sRGBA, packed as egui's `Color32`.
    pub color: u32,
}

impl GlyphVertex {
    const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x2, 2 => Uint32];

    fn desc() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBUTES,
        }
    }
}

/// A frame's text, ready to draw: one triangle list, in runs by texture.
#[derive(Default)]
pub(super) struct GlyphMesh {
    pub vertices: Vec<GlyphVertex>,
    pub indices: Vec<u32>,
    pub draws: Vec<(egui::TextureId, Range<u32>)>,
}

impl GlyphMesh {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
}

/// Lay out `texts` for `view`. Run inside the egui pass, so the glyphs this
/// asks for are uploaded with it. Labels behind the camera, past the far
/// plane or seen from behind their plane are dropped here.
pub(super) fn lay_out(
    ctx: &egui::Context,
    texts: &[WorldText],
    view: &TextView,
    fonts: &HashSet<String>,
    warned: &mut HashSet<String>,
    halos: &mut TextHalos,
) -> Vec<Laid> {
    let mut out = Vec::new();
    for t in texts {
        if t.text.is_empty() || t.color[3] <= 0.0 || !TextScale::drawable(t.size) {
            continue;
        }
        let Some((place, ts, per_unit)) = place(t, view, warned) else {
            continue;
        };
        let asked = resolve_font_id(ts.rung, t.font.as_deref(), fonts, warned);
        warn_missing_glyphs(ctx, "world text", &t.text, &asked, warned);
        // Off its rung, in the family's twin without subpixel binning, as
        // the HUD lays it out (#2229)
        let font_id = ctx.fonts(|f| ts.layout_font(&f.definitions().families, &asked));
        let spacing = ts.in_layout(t.spacing * per_unit);
        let layout = |color: egui::Color32| {
            ctx.fonts_mut(|f| {
                f.layout_job(text_layout_job(&t.text, font_id.clone(), color, spacing))
            })
        };
        let main = to_color32(&t.color);
        let laid = layout(main);
        let body = ts.apply(laid.clone());
        let size = body.size();
        let pos = egui::pos2(
            -size.x * f32::from(t.align.min(2)) * 0.5,
            -size.y * f32::from(t.valign.min(2)) * 0.5,
        );
        // The HUD's order: shadow, then the stroke (eight offsets, or a
        // picture with the glow), then the text itself.
        let mut shapes = Vec::new();
        if let Some((color, dx, dy)) = t.shadow {
            let c = to_color32(&color);
            shapes.push(egui::Shape::galley(
                pos + egui::vec2(dx, dy) * per_unit,
                ts.apply(layout(c)),
                c,
            ));
        }
        // Lengths in the label's own units, as points of its layout.
        let stroke = t.stroke.map(|(c, w)| (c, w * per_unit));
        let glow = t.glow.map(|(c, r)| (c, r * per_unit));
        if wants_halo(stroke, glow) {
            // Wide strokes and glows are one picture, as on the HUD (#626):
            // the rung's, drawn at the text's scale
            let key = (t.text.as_str(), &font_id, spacing.to_bits());
            let spec = HaloSpec { stroke, glow };
            if let Some(shape) = halos.shape_scaled(ctx, &laid, key, pos, spec, ts.scale) {
                shapes.push(shape);
            }
        } else if let Some((color, w)) = stroke {
            let c = to_color32(&color);
            let stroke = ts.apply(layout(c));
            for (dx, dy) in stamp_offsets(w) {
                shapes.push(egui::Shape::galley(
                    pos + egui::vec2(dx, dy),
                    stroke.clone(),
                    c,
                ));
            }
        }
        shapes.push(egui::Shape::galley(pos, body, main));
        out.push(Laid { shapes, place });
    }
    out
}

/// Where `t` goes, the size to lay it out at and draw it at, and how many
/// points one of its own length units is (1 for a billboard). A plane's
/// size that reads as points is warned of once a label (`warned`).
///
/// A billboard's size is points, so it takes the HUD's size ladder
/// (#2209): laid out at a rung and scaled, a size a script moves every
/// frame makes no new glyphs once its rungs are made, where laid out at
/// each size it grew egui's atlas until egui rebuilt every font in one
/// frame (#2191's 20-30 ms hitch). A whole size is its own rung and draws
/// as before. Text on a plane keeps its own rule: the projection already
/// sizes it smoothly, and its em is rasterised at whole pixels, which
/// bounds its sizes as the ladder would.
fn place(
    t: &WorldText,
    view: &TextView,
    warned: &mut HashSet<String>,
) -> Option<(Place, TextScale, f32)> {
    let [w, h] = view.screen;
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    match t.plane {
        None => {
            let c = project(&view.view_proj, toward(t.at, view.eye));
            if c[3] <= 0.0 || c[2] < 0.0 || c[2] > c[3] {
                return None;
            }
            let ndc = [c[0] / c[3], c[1] / c[3], c[2] / c[3]];
            // Snap the anchor to a whole pixel, so the glyphs land on the
            // grid as HUD text does.
            let px = [w * view.px_per_point, h * view.px_per_point];
            let snap = |n: f32, size: f32| ((n * 0.5 + 0.5) * size).round() / size * 2.0 - 1.0;
            Some((
                Place::Screen {
                    origin: [snap(ndc[0], px[0]), snap(ndc[1], px[1])],
                    per_point: [2.0 / w, -2.0 / h],
                    depth: ndc[2],
                },
                TextScale::of(t.size),
                1.0,
            ))
        }
        Some(plane) => {
            if !plane.faces(t.at, view.eye) {
                return None;
            }
            let (right, up) = plane.basis()?;
            warn_if_points(t, view.eye, warned);
            let em_px = em_on_screen(t, right, up, view)?;
            let em_px = em_px.round().clamp(PLANE_EM_PX.0, PLANE_EM_PX.1);
            let points = em_px / view.px_per_point;
            Some((
                Place::Plane {
                    at: t.at,
                    right,
                    up,
                    k: t.size / points,
                },
                TextScale::exact(points),
                points / t.size,
            ))
        }
    }
}

/// The key `warned` holds for a label warned of as sized in points.
fn points_key(text: &str) -> String {
    format!("draw_world_text size: {text}")
}

/// Warn, once a label, when text on a plane is sized as if in points: at
/// least [`POINTS_LIKE_SIZE`] world units and an em longer than the way
/// from `eye` to it, so it spans about the screen's height or more and its
/// corners often reach behind the camera. Nothing else says why such a
/// label draws nothing (#1182). Asked before the em is projected, which
/// fails when a corner is behind the camera.
fn warn_if_points(t: &WorldText, eye: [f32; 3], warned: &mut HashSet<String>) {
    let away = [t.at[0] - eye[0], t.at[1] - eye[1], t.at[2] - eye[2]];
    let distance = (away[0] * away[0] + away[1] * away[1] + away[2] * away[2]).sqrt();
    if t.size < POINTS_LIKE_SIZE || t.size <= distance || !warned.insert(points_key(&t.text)) {
        return;
    }
    let [x, y, z] = t.at;
    tracing::warn!(
        target: "script",
        "draw_world_text `{}` at ({x:.2}, {y:.2}, {z:.2}) has `facing`, so its size {} is the \
         em in world units: letters {} m tall, {distance:.1} m from the camera. A billboard's \
         size is points. For text painted on a surface give the em in metres (0.03 is a line \
         on a screen, 0.3 a shop sign), or leave out `facing`",
        t.text,
        t.size,
        t.size,
    );
}

/// How many pixels `t`'s em spans on screen at its anchor, along whichever
/// of its plane's axes is longer there.
fn em_on_screen(t: &WorldText, right: [f32; 3], up: [f32; 3], view: &TextView) -> Option<f32> {
    let px = |p: [f32; 3]| -> Option<[f32; 2]> {
        let c = project(&view.view_proj, p);
        (c[3] > 0.0).then(|| {
            [
                c[0] / c[3] * 0.5 * view.screen[0] * view.px_per_point,
                c[1] / c[3] * 0.5 * view.screen[1] * view.px_per_point,
            ]
        })
    };
    let a = px(t.at)?;
    let span = |d: [f32; 3]| -> Option<f32> {
        let b = px(add(t.at, d, t.size))?;
        Some(((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt())
    };
    Some(span(up)?.max(span(right)?))
}

/// Tessellate each label on its own and move its vertices into the frame.
/// Run after the egui pass, so texture coordinates are normalised against
/// the font atlas as it's uploaded. A label on a plane that reaches behind
/// the camera is dropped whole.
pub(super) fn tessellate(ctx: &egui::Context, laid: Vec<Laid>, view: &TextView) -> GlyphMesh {
    let mut mesh = GlyphMesh::default();
    let clip_rect = egui::Rect::from_min_max(egui::pos2(-1e7, -1e7), egui::pos2(1e7, 1e7));
    for label in laid {
        let shapes = label
            .shapes
            .into_iter()
            .map(|shape| egui::epaint::ClippedShape { clip_rect, shape })
            .collect();
        let start_v = mesh.vertices.len();
        let start_i = mesh.indices.len();
        let start_d = mesh.draws.len();
        let mut behind = false;
        for prim in ctx.tessellate(shapes, view.px_per_point) {
            let egui::epaint::Primitive::Mesh(m) = prim.primitive else {
                continue;
            };
            let base = mesh.vertices.len() as u32;
            for v in &m.vertices {
                let position = frame_position(&label.place, [v.pos.x, v.pos.y], view);
                behind |= position[3] <= 0.0 || position[2] < 0.0;
                mesh.vertices.push(GlyphVertex {
                    position,
                    uv: [v.uv.x, v.uv.y],
                    color: u32::from_le_bytes(v.color.to_array()),
                });
            }
            let first = mesh.indices.len() as u32;
            mesh.indices.extend(m.indices.iter().map(|i| base + i));
            let last = mesh.indices.len() as u32;
            match mesh.draws.last_mut() {
                Some((id, run)) if *id == m.texture_id && run.end == first => run.end = last,
                _ => mesh.draws.push((m.texture_id, first..last)),
            }
        }
        if behind {
            mesh.vertices.truncate(start_v);
            mesh.indices.truncate(start_i);
            mesh.draws.truncate(start_d);
            if let Some((_, run)) = mesh.draws.last_mut() {
                run.end = run.end.min(start_i as u32);
            }
        }
    }
    mesh
}

/// A layout point (points, anchor at the origin, y down) in clip space.
fn frame_position(place: &Place, p: [f32; 2], view: &TextView) -> [f32; 4] {
    match *place {
        Place::Screen {
            origin,
            per_point,
            depth,
        } => [
            origin[0] + p[0] * per_point[0],
            origin[1] + p[1] * per_point[1],
            depth,
            1.0,
        ],
        Place::Plane { at, right, up, k } => {
            let world = add(add(at, right, p[0] * k), up, -p[1] * k);
            project(&view.view_proj, toward(world, view.eye))
        }
    }
}

fn add(a: [f32; 3], d: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] + d[0] * s, a[1] + d[1] * s, a[2] + d[2] * s]
}

/// `p` moved toward `eye` by the world lines' slack, so text painted on a
/// surface doesn't fight it for depth.
fn toward(p: [f32; 3], eye: [f32; 3]) -> [f32; 3] {
    add(
        p,
        [eye[0] - p[0], eye[1] - p[1], eye[2] - p[2]],
        DEPTH_SLACK,
    )
}

/// World point to clip space with a column-major view-projection.
fn project(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 4] {
    let mut out = [0.0f32; 4];
    for (row, o) in out.iter_mut().enumerate() {
        *o = m[0][row] * p[0] + m[1][row] * p[1] + m[2][row] * p[2] + m[3][row];
    }
    out
}

/// The pipeline and buffers that grow to the busiest frame.
pub(super) struct WorldTextPipeline {
    pipeline: wgpu::RenderPipeline,
    vertex_buffer: Option<(wgpu::Buffer, usize)>,
    index_buffer: Option<(wgpu::Buffer, usize)>,
}

impl WorldTextPipeline {
    /// `format` is the HUD's (non-sRGB) view of the surface; the pass is
    /// single sample against a `Depth32Float` depth view.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("World Text Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("world_text_shader.wgsl").into()),
        });
        // The same entries as egui-wgpu's texture layout. wgpu pools layouts
        // by their entries, so egui's own bind groups fit this pipeline.
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("World Text Texture Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("World Text Pipeline Layout"),
            bind_group_layouts: &[Some(&texture_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("World Text Pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_world_text"),
                buffers: &[Some(GlyphVertex::desc())],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_world_text"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    // egui's blend: premultiplied colour.
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::OneMinusDstAlpha,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            pipeline,
            vertex_buffer: None,
            index_buffer: None,
        }
    }

    /// Record `mesh` onto `target`, tested against `depth`, with egui's
    /// textures from `egui_renderer`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        mesh: &GlyphMesh,
        egui_renderer: &egui_wgpu::Renderer,
    ) {
        if mesh.is_empty() {
            return;
        }
        let vertices = upload(
            device,
            queue,
            &mut self.vertex_buffer,
            bytemuck::cast_slice(&mesh.vertices),
            wgpu::BufferUsages::VERTEX,
        );
        let indices = upload(
            device,
            queue,
            &mut self.index_buffer,
            bytemuck::cast_slice(&mesh.indices),
            wgpu::BufferUsages::INDEX,
        );
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("World Text"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
        for (id, run) in &mesh.draws {
            let Some(texture) = egui_renderer.texture(id) else {
                continue;
            };
            pass.set_bind_group(0, &texture.bind_group, &[]);
            pass.draw_indexed(run.clone(), 0, 0..1);
        }
    }
}

/// Write `bytes` to the buffer in `slot`, growing it to the next power of
/// two when it's too small.
fn upload<'a>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    slot: &'a mut Option<(wgpu::Buffer, usize)>,
    bytes: &[u8],
    usage: wgpu::BufferUsages,
) -> &'a wgpu::Buffer {
    if slot
        .as_ref()
        .is_none_or(|(_, capacity)| *capacity < bytes.len())
    {
        let capacity = bytes.len().next_power_of_two();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("World Text Buffer"),
            size: capacity as u64,
            usage: usage | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        *slot = Some((buffer, capacity));
    }
    let (buffer, _) = slot.as_ref().expect("allocated above");
    queue.write_buffer(buffer, 0, bytes);
    buffer
}

#[cfg(test)]
mod tests {
    use super::super::fonts::{default_definitions, install_fonts};
    use super::*;
    use flint_core::world_text::TextPlane;
    use flint_debug_ui::run_headless_frame;

    /// A camera at the origin looking down -z: 90° vertical fov, square
    /// 200-point screen, near 1, far 100. Column-major.
    fn view() -> TextView {
        let (n, f) = (1.0f32, 100.0f32);
        TextView {
            view_proj: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, f / (n - f), -1.0],
                [0.0, 0.0, n * f / (n - f), 0.0],
            ],
            eye: [0.0; 3],
            screen: [200.0, 200.0],
            px_per_point: 1.0,
        }
    }

    fn text(at: [f32; 3], size: f32, plane: Option<TextPlane>) -> WorldText {
        WorldText {
            at,
            text: "Ada's Planks".into(),
            size,
            color: [1.0, 0.9, 0.8, 1.0],
            align: 1,
            valign: 1,
            stroke: None,
            font: None,
            spacing: 0.0,
            shadow: None,
            glow: None,
            plane,
        }
    }

    fn facing_camera() -> Option<TextPlane> {
        Some(TextPlane {
            normal: [0.0, 0.0, 1.0],
            up: [0.0, 1.0, 0.0],
        })
    }

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        let _ = run_headless_frame(&ctx, Default::default(), |_| {});
        ctx
    }

    fn build(texts: &[WorldText], v: &TextView) -> GlyphMesh {
        let ctx = context();
        let mut laid = Vec::new();
        let _ = run_headless_frame(&ctx, Default::default(), |ui| {
            let ctx = &ui.ctx().clone();
            laid = lay_out(
                ctx,
                texts,
                v,
                &HashSet::new(),
                &mut HashSet::new(),
                &mut TextHalos::default(),
            );
        });
        tessellate(&ctx, laid, v)
    }

    fn bounds(mesh: &GlyphMesh) -> ([f32; 2], [f32; 2]) {
        let mut lo = [f32::MAX; 2];
        let mut hi = [f32::MIN; 2];
        for v in &mesh.vertices {
            for i in 0..2 {
                let n = v.position[i] / v.position[3];
                lo[i] = lo[i].min(n);
                hi[i] = hi[i].max(n);
            }
        }
        (lo, hi)
    }

    #[test]
    fn a_billboard_is_centred_on_its_point_at_its_depth() {
        let v = view();
        let mesh = build(&[text([0.0, 0.0, -10.0], 14.0, None)], &v);
        assert!(!mesh.is_empty());
        let (lo, hi) = bounds(&mesh);
        // Centred within a pixel (0.01 NDC on a 200 px screen).
        assert!((lo[0] + hi[0]).abs() < 0.02, "{lo:?} {hi:?}");
        assert!((lo[1] + hi[1]).abs() < 0.02, "{lo:?} {hi:?}");
        // About 14 points tall: 0.14 NDC.
        assert!((hi[1] - lo[1] - 0.14).abs() < 0.05, "{lo:?} {hi:?}");
        let c = project(&v.view_proj, toward([0.0, 0.0, -10.0], v.eye));
        for g in &mesh.vertices {
            assert_eq!(g.position[3], 1.0);
            assert_eq!(g.position[2], c[2] / c[3]);
        }
        assert_eq!(mesh.draws.len(), 1);
        assert_eq!(mesh.draws[0].0, egui::TextureId::default());
        assert_eq!(mesh.draws[0].1, 0..mesh.indices.len() as u32);
    }

    #[test]
    fn behind_the_camera_or_past_the_far_plane_draws_nothing() {
        let v = view();
        assert!(build(&[text([0.0, 0.0, 10.0], 14.0, None)], &v).is_empty());
        assert!(build(&[text([0.0, 0.0, -500.0], 14.0, None)], &v).is_empty());
        assert!(build(&[text([0.0, 0.0, 10.0], 0.5, facing_camera())], &v).is_empty());
    }

    #[test]
    fn text_on_a_plane_is_as_big_as_asked_in_world_units() {
        // An em of 1 m at 4 m: 25 px, about a quarter of the half-screen.
        // (At a few pixels the glyphs' whole-pixel padding shows.)
        let v = view();
        let mesh = build(&[text([0.0, 0.0, -4.0], 1.0, facing_camera())], &v);
        assert!(!mesh.is_empty());
        let (lo, hi) = bounds(&mesh);
        let tall = hi[1] - lo[1];
        // 0.21 on egui 0.30, 0.19 on 0.36, whose rasteriser (skrifa and
        // vello_cpu) bounds each glyph's quad more tightly (#945)
        assert!((0.15..0.6).contains(&tall), "{tall}");
        // Twice as far, half as big, give or take the glyphs' pixel of
        // empty padding and the em's rounding to whole pixels.
        let far = build(&[text([0.0, 0.0, -8.0], 1.0, facing_camera())], &v);
        let (lo2, hi2) = bounds(&far);
        let half = hi2[1] - lo2[1];
        assert!((half * 2.0 - tall).abs() < 0.15 * tall, "{tall} vs {half}");
        // Each corner keeps its own depth.
        assert!(mesh.vertices.iter().all(|g| g.position[3] > 0.0));
    }

    #[test]
    fn text_on_a_plane_is_unseen_from_behind() {
        let away = Some(TextPlane {
            normal: [0.0, 0.0, -1.0],
            up: [0.0, 1.0, 0.0],
        });
        assert!(build(&[text([0.0, 0.0, -10.0], 1.0, away)], &view()).is_empty());
    }

    #[test]
    fn text_on_a_plane_reaching_behind_the_camera_is_dropped_whole() {
        // A long name on a wall running past the camera's side.
        let wall = Some(TextPlane {
            normal: [1.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
        });
        let mut t = text([-2.0, 0.0, -1.5], 1.0, wall);
        t.text = "A very long name painted along the wall".into();
        assert!(build(&[t], &view()).is_empty());
    }

    /// A camera at `eye` looking at `target`, world up, 60° vertical fov on
    /// a 320x180-point screen, near 0.1, far 100. Column-major, wgpu depth.
    fn look_at(eye: [f32; 3], target: [f32; 3]) -> TextView {
        let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let cross = |a: [f32; 3], b: [f32; 3]| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let unit = |a: [f32; 3]| {
            let l = dot(a, a).sqrt();
            [a[0] / l, a[1] / l, a[2] / l]
        };
        let f = unit(sub(target, eye));
        let s = unit(cross(f, [0.0, 1.0, 0.0]));
        let u = cross(s, f);
        // Row-major view, then projection, then their product.
        let view = [
            [s[0], s[1], s[2], -dot(s, eye)],
            [u[0], u[1], u[2], -dot(u, eye)],
            [-f[0], -f[1], -f[2], dot(f, eye)],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let (w, h, near, far) = (320.0f32, 180.0f32, 0.1f32, 100.0f32);
        let t = 1.0 / (30.0f32.to_radians()).tan();
        let proj = [
            [t * h / w, 0.0, 0.0, 0.0],
            [0.0, t, 0.0, 0.0],
            [0.0, 0.0, far / (near - far), near * far / (near - far)],
            [0.0, 0.0, -1.0, 0.0],
        ];
        let mut view_proj = [[0.0f32; 4]; 4];
        for (col, out) in view_proj.iter_mut().enumerate() {
            for (row, o) in out.iter_mut().enumerate() {
                *o = (0..4).map(|k| proj[row][k] * view[k][col]).sum();
            }
        }
        TextView {
            view_proj,
            eye,
            screen: [w, h],
            px_per_point: 1.0,
        }
    }

    /// #1182's prompt: on a terminal's glass at x = 0, facing +x, a little
    /// off its middle, left-aligned, the camera 1 to 5 m off on the +x side.
    fn prompt(size: f32) -> WorldText {
        let mut t = text(
            [0.06, 1.06, 0.12],
            size,
            Some(TextPlane {
                normal: [1.0, 0.0, 0.0],
                up: [0.0, 1.0, 0.0],
            }),
        );
        t.text = "> _".into();
        t.color = [0.02, 0.2, 0.08, 0.95];
        t.align = 0;
        t
    }

    fn lay_out_warned(texts: &[WorldText], v: &TextView) -> HashSet<String> {
        let ctx = context();
        let mut warned = HashSet::new();
        let _ = run_headless_frame(&ctx, Default::default(), |ui| {
            let ctx = &ui.ctx().clone();
            lay_out(
                ctx,
                texts,
                v,
                &HashSet::new(),
                &mut warned,
                &mut TextHalos::default(),
            );
        });
        warned
    }

    /// The cameras #1182 drew from: 1 to 5 m off the glass, some square
    /// on, some from the side and above.
    fn prompt_cameras() -> Vec<TextView> {
        let glass = [0.0, 1.0, 0.0];
        [
            [1.0, 1.0, 0.0],
            [2.0, 1.3, 0.6],
            [3.5, 1.8, -1.2],
            [5.0, 1.0, 0.2],
        ]
        .into_iter()
        .map(|eye| look_at(eye, glass))
        .collect()
    }

    #[test]
    fn a_prompt_sized_in_points_on_a_plane_is_warned_of() {
        // `size: 15.0` with `facing` is a 15 m em: the issue's call. It's
        // warned of from every one of its cameras, once a label.
        for v in prompt_cameras() {
            let warned = lay_out_warned(&[prompt(15.0), prompt(15.0)], &v);
            assert_eq!(warned.len(), 1, "{warned:?}");
            assert!(warned.contains(&points_key("> _")), "{warned:?}");
        }
        // A billboard's 15 is points, and a plane's 0.03 is metres: neither.
        let v = &prompt_cameras()[1];
        let mut billboard = prompt(15.0);
        billboard.plane = None;
        assert!(lay_out_warned(&[billboard, prompt(0.03)], v).is_empty());
        // A big sign seen whole isn't taken for points.
        let mut sign = prompt(6.0);
        sign.at = [0.0, 3.0, -40.0];
        sign.plane = facing_camera();
        assert!(lay_out_warned(&[sign], &look_at([0.0, 3.0, 10.0], [0.0, 3.0, 0.0])).is_empty());
    }

    #[test]
    fn a_prompt_in_metres_lies_on_the_glass_and_reads_from_plus_x() {
        for v in prompt_cameras() {
            let mesh = build(&[prompt(0.03)], &v);
            assert!(!mesh.is_empty(), "nothing drawn from {:?}", v.eye);
            assert!(mesh.vertices.iter().all(|g| g.position[3] > 0.0));
            // On screen, near the anchor: a few percent of the screen.
            let (lo, hi) = bounds(&mesh);
            assert!(hi[0] - lo[0] < 0.5 && hi[1] - lo[1] < 0.3, "{lo:?} {hi:?}");
            let anchor = project(&v.view_proj, [0.06, 1.06, 0.12]);
            let ax = anchor[0] / anchor[3];
            // Left-aligned and read left to right: it starts at the anchor
            // and runs to its right, `>` before `_`, not mirrored.
            assert!((lo[0] - ax).abs() < 0.05, "starts at {} not {ax}", lo[0]);
            let x = |g: &GlyphVertex| g.position[0] / g.position[3];
            let n = mesh.vertices.len();
            let first = mesh.vertices[..4].iter().map(x).sum::<f32>() / 4.0;
            let last = mesh.vertices[n - 4..].iter().map(x).sum::<f32>() / 4.0;
            assert!(first < last, "`>` at {first}, `_` at {last}");
        }
        // From behind the glass, nothing.
        let behind = look_at([-3.0, 1.2, 0.5], [0.0, 1.0, 0.0]);
        assert!(build(&[prompt(0.03)], &behind).is_empty());
    }

    #[test]
    fn plane_lengths_are_world_units_too() {
        // A 0.1 m shadow on a 1 m em moves with the text's scale.
        let v = view();
        let mut t = text([0.0, 0.0, -3.0], 1.0, facing_camera());
        t.shadow = Some(([0.0, 0.0, 0.0, 1.0], 0.1, 0.1));
        let near = build(std::slice::from_ref(&t), &v);
        t.at = [0.0, 0.0, -6.0];
        let far = build(&[t], &v);
        // Same layout either way, so the shadow's offset is the same share
        // of the text's height.
        let first_x = |m: &GlyphMesh| {
            let (lo, hi) = bounds(m);
            (m.vertices[0].position[0] / m.vertices[0].position[3] - lo[0]) / (hi[1] - lo[1])
        };
        assert!((first_x(&near) - first_x(&far)).abs() < 0.05);
    }

    #[test]
    fn several_labels_share_one_draw() {
        let mesh = build(
            &[
                text([0.0, 0.0, -10.0], 14.0, None),
                text([1.0, 1.0, -12.0], 1.0, facing_camera()),
            ],
            &view(),
        );
        assert_eq!(mesh.draws.len(), 1);
        assert_eq!(mesh.draws[0].1.end as usize, mesh.indices.len());
    }

    /// One egui pass laying `texts` out as the player does, and whether it
    /// uploaded any of the font atlas: whether a glyph was made. egui's own
    /// `run_ui`, since `run_headless_frame` drops the updates this reads;
    /// they are cleared here, as it clears them.
    fn makes_glyphs(
        ctx: &egui::Context,
        texts: &[WorldText],
        v: &TextView,
        halos: &mut TextHalos,
    ) -> bool {
        #[allow(clippy::disallowed_methods)] // to read the font texture's updates
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let ctx = &ui.ctx().clone();
            let _ = lay_out(ctx, texts, v, &HashSet::new(), &mut HashSet::new(), halos);
        });
        let font = out
            .textures_delta
            .set
            .iter()
            .any(|(id, _)| *id == egui::TextureId::default());
        out.textures_delta.clear();
        font
    }

    /// The issue's pulsing marker (#2209): 20 billboards whose size follows
    /// `10 + 20 sin(t)` points, drawn for 10 s at 60 fps. After the first
    /// period has passed through every size they reach, no frame makes a
    /// glyph: each size is laid out at a rung of the HUD's ladder and
    /// scaled. Laid out at each size, as before, every frame of the rise
    /// made a new set, which grew egui's atlas until it rebuilt every font.
    #[test]
    fn a_pulsing_billboard_makes_no_new_glyphs_after_its_first_period() {
        let v = view();
        let ctx = egui::Context::default();
        install_fonts(&ctx, default_definitions()); // the twins, as the player's
        let mut halos = TextHalos::default();
        let period = (std::f32::consts::TAU * 60.0).ceil() as usize;
        let mut late = Vec::new();
        for frame in 0..600 {
            let size = 10.0 + 20.0 * (frame as f32 / 60.0).sin();
            let texts: Vec<WorldText> = (0..20)
                .map(|i| {
                    let at = [
                        (i % 5) as f32 * 3.0 - 6.0,
                        (i / 5) as f32 * 2.0 - 3.0,
                        -10.0,
                    ];
                    let mut t = text(at, size, None);
                    t.text = format!("marker {i}");
                    t
                })
                .collect();
            if makes_glyphs(&ctx, &texts, &v, &mut halos) && frame > period {
                late.push((frame, size));
            }
        }
        assert!(
            late.is_empty(),
            "{} frames after the first period made glyphs, the first (frame, size) {:?}",
            late.len(),
            late.first()
        );
    }

    /// A billboard between rungs is drawn at the size asked, not its
    /// rung's. From 24 points up a rung is the eighth of an octave at or
    /// above, up to 8% bigger: at every quarter point from 26 to 32 the
    /// width lies between the whole sizes' either side (each its own rung,
    /// laid out exactly), within a pixel and a half: the glyphs are put
    /// back on whole pixels, which moves an edge by up to one (#2191).
    #[test]
    fn a_billboard_between_rungs_is_as_wide_as_its_size() {
        let v = view();
        // 2 NDC across 200 points
        let width = |size: f32| {
            let (lo, hi) = bounds(&build(&[text([0.0, 0.0, -10.0], size, None)], &v));
            (hi[0] - lo[0]) * 100.0
        };
        let whole: Vec<f32> = (26..=32).map(|s| width(s as f32)).collect();
        for k in 1..24 {
            let size = 26.0 + k as f32 * 0.25;
            let ts = TextScale::of(size);
            if ts.is_exact() {
                continue;
            }
            let (i, f) = ((k / 4) as usize, (k % 4) as f32 / 4.0);
            let want = whole[i] + (whole[i + 1] - whole[i]) * f;
            let (got, rung) = (width(size), width(ts.rung));
            assert!(
                (got - want).abs() <= 1.5,
                "{size} pt drew {got} points wide, {want} asked (its rung {} is {rung})",
                ts.rung
            );
        }
    }

    #[test]
    fn vertex_layout_matches_the_shader() {
        assert_eq!(std::mem::size_of::<GlyphVertex>(), 28);
    }

    /// A texel of an egui texture reaches the HUD's view as egui-wgpu's own
    /// shader would put it there: egui 0.31+'s textures are Rgba8Unorm, so
    /// the sample is already gamma. The shader used to decode it once more,
    /// as 0.30's sRGB textures needed, which paled glows and strokes on world
    /// text (#949).
    #[test]
    fn a_texel_draws_as_egui_draws_it() {
        let Some(gpu) = super::super::scene_entry_tests::gpu() else {
            flint_render::gpu_select::skip_without_gpu("world text texel test");
            return;
        };
        let (device, queue) = (&gpu.device, &gpu.queue);
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let texel = [200u8, 100, 50, 255];
        let mut egui_renderer =
            egui_wgpu::Renderer::new(device, format, egui_wgpu::RendererOptions::default());
        let id = egui::TextureId::User(949);
        egui_renderer.update_texture(
            device,
            queue,
            id,
            &egui::epaint::ImageDelta::full(
                egui::ColorImage::new(
                    [1, 1],
                    vec![egui::Color32::from_rgba_premultiplied(
                        texel[0], texel[1], texel[2], texel[3],
                    )],
                ),
                egui::TextureOptions::NEAREST,
            ),
        );
        // One quad over the whole target, white, sampling the one texel
        let white = u32::from_le_bytes([255; 4]);
        let corner = |x: f32, y: f32| GlyphVertex {
            position: [x, y, 0.5, 1.0],
            uv: [0.5, 0.5],
            color: white,
        };
        let mesh = GlyphMesh {
            vertices: vec![
                corner(-1.0, -1.0),
                corner(1.0, -1.0),
                corner(1.0, 1.0),
                corner(-1.0, 1.0),
            ],
            indices: vec![0, 1, 2, 0, 2, 3],
            draws: vec![(id, 0..6)],
        };
        let size = wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        };
        let texture = |label, format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let target = texture(
            "world text texel test",
            format,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let depth = texture(
            "world text texel test depth",
            wgpu::TextureFormat::Depth32Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let target_view = target.create_view(&Default::default());
        let depth_view = depth.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        // Clear both: the text pass loads what's there
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target_view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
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
        let mut pipeline = WorldTextPipeline::new(device, format);
        pipeline.draw(
            device,
            queue,
            &mut encoder,
            &target_view,
            &depth_view,
            &mesh,
            &egui_renderer,
        );
        let row = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("world text texel test readback"),
            size: u64::from(row) * 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(4),
                },
            },
            size,
        );
        queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = flint_render::wait_for_gpu(device);
        rx.recv().unwrap().unwrap();
        let data = slice.get_mapped_range().expect("mapped");
        let got = [data[0], data[1], data[2], data[3]];
        drop(data);
        let off = (0..4).map(|k| got[k].abs_diff(texel[k])).max().unwrap();
        assert!(off <= 1, "drew {got:?} for the texel {texel:?}");
    }
}
