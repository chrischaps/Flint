//! Script-driven UI rendering via egui layer painter.

use super::fonts::{resolve_font_id, text_layout_job, warn_missing_glyphs, TextScale};
use super::text_halo::{stamp_offsets, wants_halo, HaloSpec, TextHalos};
use flint_script::context::{DrawCommand, DrawItem};
use flint_script::draw2d::{
    circle_path, dash_path, ring_indices, ring_points, ring_steps, rounded_rect_path,
};
use std::collections::HashSet;

/// A script's unmultiplied sRGBA colour as egui premultiplies it: in display
/// values (egui 0.31 on), so a translucent colour blends as written (a 50%
/// white over black is 128). Script `draw_*` colours, text halos, world text
/// and HUD sprites all take it, as Flint's own egui UI does (#958).
pub(super) fn to_color32(c: &[f32; 4]) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(
        (c[0] * 255.0) as u8,
        (c[1] * 255.0) as u8,
        (c[2] * 255.0) as u8,
        (c[3] * 255.0) as u8,
    )
}

/// A HUD sprite's picture as egui takes it: premultiplied in display values
/// (#958), and no side past `max_side`, the context's `max_texture_side`,
/// which egui panics on (#1838). A bigger picture is scaled down to fit,
/// keeping its shape, with a warning: a sprite is drawn into the rect its
/// draw command names with UVs from 0 to 1, so it lands where it did, only
/// softer. The window and `flint render --scripts` both load through it.
pub(super) fn sprite_image(
    name: &str,
    rgba: image::RgbaImage,
    max_side: usize,
) -> egui::ColorImage {
    let (w, h) = rgba.dimensions();
    let longest = w.max(h) as usize;
    let rgba = if longest > max_side && max_side > 0 {
        let scale = max_side as f64 / longest as f64;
        let fit = |side: u32| ((side as f64 * scale).round() as u32).clamp(1, max_side as u32);
        let (fw, fh) = (fit(w), fit(h));
        tracing::warn!(
            "UI sprite '{name}' is {w}x{h}, past this GPU's {max_side} px texture side: \
             drawn from a {fw}x{fh} copy"
        );
        image::imageops::resize(&rgba, fw, fh, image::imageops::FilterType::Triangle)
    } else {
        rgba
    };
    let (w, h) = rgba.dimensions();
    egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw())
}

fn pos2(p: &[f32; 2]) -> egui::Pos2 {
    egui::Pos2::new(p[0], p[1])
}

/// A dashed stroke along `path` (#2192): each dash one open line, so a dash
/// round a corner bends there with egui's own join. `dash` is `[on, off]`
/// in points; the path's pattern is `draw2d::dash_path`'s.
fn paint_dashed(
    painter: &egui::Painter,
    path: &[[f32; 2]],
    closed: bool,
    [on, off]: [f32; 2],
    stroke: egui::Stroke,
) {
    for dash in dash_path(path, closed, on, off) {
        let pts: Vec<egui::Pos2> = dash.iter().map(pos2).collect();
        painter.add(egui::Shape::line(pts, stroke));
    }
}

/// The egui layer that `push_over_ui` items paint into (ADR 0085).
///
/// egui paints each `Order` back to front, and within one it paints the
/// areas (panels' windows, `egui::Window`s) in their stacking order first,
/// then any layer that isn't an area. This layer is never an area, and it's
/// the only non-area layer on `Middle`, so it lands above every game panel
/// (`Background`) and window (`Middle`) but below popups, debug panels
/// (`Foreground`) and tooltips.
pub(super) fn over_ui_layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Middle, egui::Id::new("flint_script_over_ui"))
}

/// The HUD's texture for a sprite name: a captured one (#2354), else one
/// read from a file.
pub(super) type SpriteLookup<'a> = &'a dyn Fn(&str) -> Option<egui::TextureId>;

/// Render script-issued 2D draw commands via egui layer painter.
/// Uses `ctx.layer_painter()` directly instead of `egui::Area` to avoid
/// zero-size clipping when only painter calls are used (no widgets).
pub(super) fn render_draw_commands(
    ctx: &egui::Context,
    commands: &[DrawItem],
    sprite_id: SpriteLookup<'_>,
    ui_fonts: &HashSet<String>,
    ui_fonts_warned: &mut HashSet<String>,
    halos: &mut TextHalos,
) {
    if commands.is_empty() {
        return;
    }

    // Sort by layer (stable sort preserves insertion order within same layer)
    let mut sorted: Vec<&DrawItem> = commands.iter().collect();
    sorted.sort_by_key(|item| item.layer());

    // Paint into the SAME layer egui panels use (`LayerId::background()`),
    // and rely on the caller issuing this before any panel `show()`: shapes
    // in one layer draw in insertion order, so debug panels land on top of
    // script UI (title card, HUD). Distinct layers within the same Order
    // composite in hash-map order — not deterministic — so don't split this
    // into its own layer. Items pushed over the UI go to `over_ui_layer`
    // instead, in the same layer order among themselves.
    let base_painter = ctx.layer_painter(egui::LayerId::background());
    let over_painter = ctx.layer_painter(over_ui_layer());
    let screen = ctx.content_rect();

    for item in &sorted {
        let layer_painter = if item.over_ui {
            &over_painter
        } else {
            &base_painter
        };
        // A clipped item paints through a painter whose clip rect is the
        // stamped rect intersected with the screen; everything else shares
        // its layer's painter. Clipping is per item, so it composes with the
        // layer sort.
        let clipped;
        let painter = match item.clip {
            Some([x, y, w, h]) => {
                let rect = egui::Rect::from_min_size(
                    egui::Pos2::new(x, y),
                    egui::Vec2::new(w.max(0.0), h.max(0.0)),
                )
                .intersect(screen);
                clipped = layer_painter.with_clip_rect(rect);
                &clipped
            }
            None => layer_painter,
        };
        let cmd = &item.cmd;
        match cmd {
            DrawCommand::Text {
                x,
                y,
                text,
                size,
                color,
                align,
                stroke,
                font,
                letter_spacing,
                shadow,
                glow,
                ..
            } => {
                let anchor = match align {
                    1 => egui::Align2::CENTER_TOP,
                    2 => egui::Align2::RIGHT_TOP,
                    _ => egui::Align2::LEFT_TOP,
                };
                // Text of no size draws nothing, where egui's debug build
                // panicked on it (a zoom passing 0, #2191)
                if !TextScale::drawable(*size) {
                    continue;
                }
                // Laid out at a rung of the size ladder and scaled to the
                // size asked for, so a size that moves makes no new glyphs
                // (#2191); a whole size is its own rung
                let ts = TextScale::of(*size);
                let spacing = ts.in_layout(*letter_spacing);
                let asked = resolve_font_id(ts.rung, font.as_deref(), ui_fonts, ui_fonts_warned);
                warn_missing_glyphs(ctx, "draw_text", text, &asked, ui_fonts_warned);
                // Off its rung, in the family's twin without subpixel
                // binning: a quarter of the glyphs (#2229)
                let font_id = ctx.fonts(|f| ts.layout_font(&f.definitions().families, &asked));
                let main = to_color32(color);
                // Galleys bake their section colour, so shadow / stroke /
                // main each get their own (the galley cache makes repeats
                // cheap). Position comes from the main galley's size.
                let layout = |c: egui::Color32| {
                    ctx.fonts_mut(|f| {
                        f.layout_job(text_layout_job(text, font_id.clone(), c, spacing))
                    })
                };
                let laid = layout(main);
                let galley = ts.apply(laid.clone());
                let rect = anchor.anchor_size(egui::Pos2::new(*x, *y), galley.size());
                let pos = rect.min;

                if let Some((shadow_color, dx, dy)) = shadow {
                    let sc = to_color32(shadow_color);
                    let shadow_galley = ts.apply(layout(sc));
                    painter.galley(egui::Pos2::new(pos.x + dx, pos.y + dy), shadow_galley, sc);
                }

                if wants_halo(*stroke, *glow) {
                    // A wide stroke and any glow: one picture under the
                    // text, round and even at any width (#626), made from
                    // the rung's layout and drawn at the text's scale
                    let key = (text.as_str(), &font_id, spacing.to_bits());
                    let spec = HaloSpec {
                        stroke: *stroke,
                        glow: *glow,
                    };
                    if let Some(shape) = halos.shape_scaled(ctx, &laid, key, pos, spec, ts.scale) {
                        painter.add(shape);
                    }
                } else if let Some((stroke_color, stroke_width)) = stroke {
                    // A thin stroke (outline): the text at 8 compass offsets
                    let sc = to_color32(stroke_color);
                    let stroke_galley = ts.apply(layout(sc));
                    for (dx, dy) in stamp_offsets(*stroke_width) {
                        painter.galley(
                            egui::Pos2::new(pos.x + dx, pos.y + dy),
                            stroke_galley.clone(),
                            sc,
                        );
                    }
                }

                painter.galley(pos, galley, main);
            }

            DrawCommand::RectFilled {
                x,
                y,
                w,
                h,
                color,
                rounding,
                ..
            } => {
                let rect =
                    egui::Rect::from_min_size(egui::Pos2::new(*x, *y), egui::Vec2::new(*w, *h));
                painter.rect_filled(rect, *rounding, to_color32(color));
            }

            DrawCommand::RectOutline {
                x,
                y,
                w,
                h,
                color,
                thickness,
                rounding,
                dash,
                ..
            } => {
                let stroke = egui::Stroke::new(*thickness, to_color32(color));
                if let Some(dash) = dash {
                    // Outside the rect too: the stroke's middle runs half a
                    // thickness out, round corners widened by as much, so
                    // the dashes lie where the solid outline would
                    let half = 0.5 * thickness;
                    let radius = if *rounding > 0.0 {
                        rounding + half
                    } else {
                        0.0
                    };
                    let (px, py, pw, ph) = (x - half, y - half, w + thickness, h + thickness);
                    let path = rounded_rect_path(px, py, pw, ph, radius);
                    paint_dashed(painter, &path, true, *dash, stroke);
                    continue;
                }
                let rect =
                    egui::Rect::from_min_size(egui::Pos2::new(*x, *y), egui::Vec2::new(*w, *h));
                // Outside the rect, where egui 0.30 drew it: a script's box
                // keeps its size whatever the thickness (#989)
                painter.rect_stroke(
                    rect,
                    *rounding,
                    egui::Stroke::new(*thickness, to_color32(color)),
                    egui::StrokeKind::Outside,
                );
            }

            DrawCommand::RectRounded4 {
                x,
                y,
                w,
                h,
                color,
                rounding,
                ..
            } => {
                let rect =
                    egui::Rect::from_min_size(egui::Pos2::new(*x, *y), egui::Vec2::new(*w, *h));
                // Script order is tl, tr, br, bl; egui names them by compass.
                // Whole points from 0 to 255 since egui 0.31 (#945)
                let px = |r: f32| r.clamp(0.0, 255.0).round() as u8;
                let r = egui::CornerRadius {
                    nw: px(rounding[0]),
                    ne: px(rounding[1]),
                    se: px(rounding[2]),
                    sw: px(rounding[3]),
                };
                painter.rect_filled(rect, r, to_color32(color));
            }

            DrawCommand::RectGradient {
                x,
                y,
                w,
                h,
                color_a,
                color_b,
                vertical,
                ..
            } => {
                // epaint `Vertex.color` is premultiplied sRGBA; to_color32
                // premultiplies.
                let ca = to_color32(color_a);
                let cb = to_color32(color_b);
                let (x0, y0, x1, y1) = (*x, *y, *x + *w, *y + *h);
                // Corners: top-left, top-right, bottom-right, bottom-left.
                let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
                let colors = if *vertical {
                    [ca, ca, cb, cb]
                } else {
                    [ca, cb, cb, ca]
                };
                let mut mesh = egui::Mesh::default();
                for ((px, py), col) in corners.iter().zip(colors) {
                    mesh.colored_vertex(egui::Pos2::new(*px, *py), col);
                }
                mesh.add_triangle(0, 1, 2);
                mesh.add_triangle(0, 2, 3);
                painter.add(egui::Shape::mesh(mesh));
            }

            DrawCommand::Ring {
                cx,
                cy,
                r_inner,
                r_outer,
                start_deg,
                end_deg,
                color,
                ..
            } => {
                let steps = ring_steps(*start_deg, *end_deg);
                if *end_deg <= *start_deg || *r_outer <= 0.0 {
                    continue;
                }
                let pts = ring_points(*cx, *cy, *r_inner, *r_outer, *start_deg, *end_deg, steps);
                let col = to_color32(color);
                let mut mesh = egui::Mesh::default();
                for (px, py) in pts {
                    mesh.colored_vertex(egui::Pos2::new(px, py), col);
                }
                mesh.indices = ring_indices(steps);
                painter.add(egui::Shape::mesh(mesh));
            }

            DrawCommand::Polygon { points, color, .. } => {
                let pts: Vec<egui::Pos2> = points.iter().map(pos2).collect();
                painter.add(egui::Shape::convex_polygon(
                    pts,
                    to_color32(color),
                    egui::Stroke::NONE,
                ));
            }

            DrawCommand::PolygonOutline {
                points,
                color,
                thickness,
                closed,
                dash,
                ..
            } => {
                let stroke = egui::Stroke::new(*thickness, to_color32(color));
                if let Some(dash) = dash {
                    paint_dashed(painter, points, *closed, *dash, stroke);
                    continue;
                }
                let pts: Vec<egui::Pos2> = points.iter().map(pos2).collect();
                if *closed {
                    painter.add(egui::Shape::closed_line(pts, stroke));
                } else {
                    painter.add(egui::Shape::line(pts, stroke));
                }
            }

            DrawCommand::CircleFilled {
                x,
                y,
                radius,
                color,
                ..
            } => {
                painter.circle_filled(egui::Pos2::new(*x, *y), *radius, to_color32(color));
            }

            DrawCommand::CircleOutline {
                x,
                y,
                radius,
                color,
                thickness,
                dash,
                ..
            } => {
                let stroke = egui::Stroke::new(*thickness, to_color32(color));
                match dash {
                    Some(dash) => {
                        let path = circle_path(*x, *y, *radius);
                        paint_dashed(painter, &path, true, *dash, stroke);
                    }
                    None => {
                        painter.circle_stroke(egui::Pos2::new(*x, *y), *radius, stroke);
                    }
                }
            }

            DrawCommand::Line {
                x1,
                y1,
                x2,
                y2,
                color,
                thickness,
                dash,
                ..
            } => {
                let stroke = egui::Stroke::new(*thickness, to_color32(color));
                match dash {
                    Some(dash) => {
                        let path = [[*x1, *y1], [*x2, *y2]];
                        paint_dashed(painter, &path, false, *dash, stroke);
                    }
                    None => {
                        let ends = [egui::Pos2::new(*x1, *y1), egui::Pos2::new(*x2, *y2)];
                        painter.line_segment(ends, stroke);
                    }
                }
            }

            DrawCommand::Sprite {
                x,
                y,
                w,
                h,
                name,
                uv,
                tint,
                ..
            } => {
                if let Some(texture) = sprite_id(name) {
                    let rect =
                        egui::Rect::from_min_size(egui::Pos2::new(*x, *y), egui::Vec2::new(*w, *h));
                    let uv_rect = egui::Rect::from_min_max(
                        egui::Pos2::new(uv[0], uv[1]),
                        egui::Pos2::new(uv[2], uv[3]),
                    );
                    painter.image(texture, rect, uv_rect, to_color32(tint));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_debug_ui::run_headless_frame;
    use flint_script::context::DrawCommand;

    const MARK: [f32; 4] = [1.0, 0.0, 1.0, 1.0];

    fn dot(over_ui: bool) -> DrawItem {
        DrawItem {
            cmd: DrawCommand::CircleFilled {
                x: 100.0,
                y: 20.0,
                radius: 6.0,
                color: MARK,
                layer: 0,
            },
            clip: None,
            over_ui,
        }
    }

    /// Runs one egui frame the way `render_hud` does (script UI first, then
    /// a game panel and window) and returns where the script's dot falls in
    /// the painted shapes, and how many shapes there are.
    fn dot_index(over_ui: bool) -> (usize, usize) {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640.0, 360.0),
            )),
            ..Default::default()
        };
        let items = [dot(over_ui)];
        let out = run_headless_frame(&ctx, input, |ui| {
            let ctx = &ui.ctx().clone();
            render_draw_commands(
                ctx,
                &items,
                &|_| None,
                &HashSet::new(),
                &mut HashSet::new(),
                &mut TextHalos::default(),
            );
            egui::Panel::top("header").show(ui, |ui| ui.label("header"));
            egui::Window::new("panel")
                .fixed_pos([60.0, 0.0])
                .show(ctx, |ui| ui.label("window"));
        });
        let mark = to_color32(&MARK);
        let at = out
            .shapes
            .iter()
            .position(|c| matches!(&c.shape, egui::Shape::Circle(s) if s.fill == mark))
            .expect("the dot is painted");
        (at, out.shapes.len())
    }

    #[test]
    fn script_ui_draws_under_the_games_egui() {
        let (at, _) = dot_index(false);
        assert_eq!(at, 0, "issued first on the background layer");
    }

    #[test]
    fn over_ui_items_draw_over_panels_and_windows() {
        let (at, len) = dot_index(true);
        assert_eq!(at, len - 1, "painted after the header and the window");
    }

    /// The vertices egui tessellates for one `RectOutline` drawn through the
    /// HUD path, with feathering off so each lies on a stroke edge.
    fn outline_vertices(rect: egui::Rect, thickness: f32, rounding: f32) -> Vec<egui::Pos2> {
        let cmd = DrawCommand::RectOutline {
            x: rect.min.x,
            y: rect.min.y,
            w: rect.width(),
            h: rect.height(),
            color: MARK,
            thickness,
            rounding,
            dash: None,
            layer: 0,
        };
        painted(cmd).1
    }

    /// The shapes one command paints through the HUD path, and the
    /// vertices egui tessellates for them, feathering off.
    fn painted(cmd: DrawCommand) -> (Vec<egui::Shape>, Vec<egui::Pos2>) {
        let ctx = egui::Context::default();
        ctx.tessellation_options_mut(|o| o.feathering = false);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640.0, 360.0),
            )),
            ..Default::default()
        };
        let items = [DrawItem {
            cmd,
            clip: None,
            over_ui: false,
        }];
        let out = run_headless_frame(&ctx, input, |ui| {
            render_draw_commands(
                &ui.ctx().clone(),
                &items,
                &|_| None,
                &HashSet::new(),
                &mut HashSet::new(),
                &mut TextHalos::default(),
            );
        });
        let mark = to_color32(&MARK);
        let shapes: Vec<egui::Shape> = out.shapes.iter().map(|c| c.shape.clone()).collect();
        let vertices = ctx
            .tessellate(out.shapes, 1.0)
            .into_iter()
            .filter_map(|p| match p.primitive {
                egui::epaint::Primitive::Mesh(m) => Some(m),
                _ => None,
            })
            .flat_map(|m| m.vertices)
            .filter(|v| v.color == mark)
            .map(|v| v.pos)
            .collect();
        (shapes, vertices)
    }

    /// How far `p` is outside a rounded rect (negative inside).
    fn outside_rounded(p: egui::Pos2, rect: egui::Rect, r: f32) -> f32 {
        let inner = rect.shrink(r);
        let q = egui::vec2(
            (p.x - inner.center().x).abs() - inner.width() * 0.5,
            (p.y - inner.center().y).abs() - inner.height() * 0.5,
        );
        let out = egui::vec2(q.x.max(0.0), q.y.max(0.0)).length();
        out + q.x.max(q.y).min(0.0) - r
    }

    /// A dashed rounded outline (#2192) lies where the solid one does: every
    /// vertex in the band from the rect's rounded edge to one thickness out,
    /// reaching as far out on each side, and cut into dashes with gaps.
    #[test]
    fn a_dashed_rounded_outline_lies_where_the_solid_one_does() {
        let rect = egui::Rect::from_min_size(egui::pos2(100.0, 60.0), egui::vec2(200.0, 120.0));
        let (t, r) = (2.0, 8.0);
        let (shapes, vertices) = painted(DrawCommand::RectOutline {
            x: rect.min.x,
            y: rect.min.y,
            w: rect.width(),
            h: rect.height(),
            color: MARK,
            thickness: t,
            rounding: r,
            dash: Some([6.0, 4.0]),
            layer: 0,
        });
        // About 626 round the stroke's middle at 10 a period: 63 dashes
        let lines = shapes
            .iter()
            .filter(|s| matches!(s, egui::Shape::Path(p) if !p.closed))
            .count();
        assert_eq!(lines, shapes.len(), "every dash is an open line");
        assert!((60..=65).contains(&lines), "{lines} dashes");
        for p in &vertices {
            let d = outside_rounded(*p, rect, r);
            // A miter at an arc's bend reaches a hair past the band
            assert!(d > -0.05 && d < t + 0.05, "{p:?} is {d} out of the rect");
        }
        let reach = egui::Rect::from_points(&vertices);
        let want = rect.expand(t);
        assert!(
            (reach.min - want.min).length() < 0.05 && (reach.max - want.max).length() < 0.05,
            "the dashes cover {reach:?}, the solid outline {want:?}"
        );
    }

    /// A stroke with no `dash` paints the one shape it painted before #2192,
    /// and a dashed line, circle and polygon paint dashes along their path.
    #[test]
    fn a_stroke_is_one_shape_and_a_dashed_one_many() {
        let line = |dash| DrawCommand::Line {
            x1: 10.0,
            y1: 10.0,
            x2: 110.0,
            y2: 10.0,
            color: MARK,
            thickness: 2.0,
            dash,
            layer: 0,
        };
        let circle = |dash| DrawCommand::CircleOutline {
            x: 200.0,
            y: 200.0,
            radius: 50.0,
            color: MARK,
            thickness: 2.0,
            dash,
            layer: 0,
        };
        let polygon = |dash| DrawCommand::PolygonOutline {
            points: vec![[10.0, 100.0], [110.0, 100.0], [110.0, 200.0]],
            color: MARK,
            thickness: 2.0,
            closed: false,
            dash,
            layer: 0,
        };
        let count = |c: DrawCommand| painted(c).0.len();
        assert_eq!(count(line(None)), 1);
        assert_eq!(count(circle(None)), 1);
        assert_eq!(count(polygon(None)), 1);
        // 100 at 10 a period; 314 round, a whole 31; 200 along an L
        assert_eq!(count(line(Some([6.0, 4.0]))), 10);
        assert_eq!(count(circle(Some([6.0, 4.0]))), 31);
        assert_eq!(count(polygon(Some([6.0, 4.0]))), 20);
        // The dashed circle keeps to its circle
        for p in painted(circle(Some([6.0, 4.0]))).1 {
            let d = (p - egui::pos2(200.0, 200.0)).length();
            assert!((d - 50.0).abs() < 1.05, "{p:?} at {d}");
        }
    }

    /// A script's outline is drawn outside its rect, as egui 0.30 drew it:
    /// the box keeps its size, and the stroke reaches one thickness out.
    /// egui 0.31 made the side a `StrokeKind`; the port passed `Middle`,
    /// which drew half of every stroke inside (#989). A later egui bump
    /// that moves the stroke fails here.
    #[test]
    fn a_rect_outline_strokes_outside_its_rect() {
        let rect = egui::Rect::from_min_size(egui::pos2(100.0, 60.0), egui::vec2(200.0, 120.0));
        for thickness in [1.0, 4.0, 8.0] {
            let vertices = outline_vertices(rect, thickness, 0.0);
            assert!(!vertices.is_empty(), "the outline is painted");
            let inside = rect.shrink(0.01);
            let stray: Vec<_> = vertices.iter().filter(|p| inside.contains(**p)).collect();
            assert!(
                stray.is_empty(),
                "{thickness} px: stroke vertices inside the rect: {stray:?}"
            );
            let reach = egui::Rect::from_points(&vertices);
            let want = rect.expand(thickness);
            assert!(
                (reach.min - want.min).length() < 0.01 && (reach.max - want.max).length() < 0.01,
                "{thickness} px: the stroke covers {reach:?}, egui 0.30 covered {want:?}"
            );
        }
    }

    /// A rounded outline reaches one thickness out too. (Its inner edge
    /// follows the rounded corners, which cut into the rect's bounding box,
    /// so only the reach is checked.)
    #[test]
    fn a_rounded_rect_outline_reaches_one_thickness_out() {
        let rect = egui::Rect::from_min_size(egui::pos2(100.0, 60.0), egui::vec2(200.0, 120.0));
        let reach = egui::Rect::from_points(&outline_vertices(rect, 6.0, 12.0));
        let want = rect.expand(6.0);
        assert!(
            (reach.min - want.min).length() < 0.01 && (reach.max - want.max).length() < 0.01,
            "the rounded stroke covers {reach:?}, egui 0.30 covered {want:?}"
        );
    }
}
