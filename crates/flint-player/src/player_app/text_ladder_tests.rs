//! Text drawn at a size that moves (#2191): laid out at a rung of the size
//! ladder and scaled, so a zoom makes no new glyphs once its rungs are
//! made, `measure_text` is the drawn width at every size, and the text
//! grows without steps. Off its rung, in a family's twin without subpixel
//! bins, so a deep zoom's glyphs keep the atlas small (#2229).

use super::fonts::{
    default_definitions, install_fonts, ladder_family, text_layout_job, text_measurer, TextScale,
    LADDER_FINE_BELOW,
};
use super::hud_render::render_draw_commands;
use super::text_halo::TextHalos;
use flint_debug_ui::run_headless_frame;
use flint_script::context::{DrawCommand, DrawItem};
use std::collections::{HashMap, HashSet};

fn input() -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 720.0),
        )),
        ..Default::default()
    }
}

fn label(x: f32, y: f32, text: &str, size: f32, letter_spacing: f32) -> DrawItem {
    DrawItem {
        cmd: DrawCommand::Text {
            x,
            y,
            text: text.to_string(),
            size,
            color: [1.0, 1.0, 1.0, 1.0],
            layer: 0,
            align: 0,
            stroke: None,
            font: None,
            letter_spacing,
            shadow: None,
            glow: None,
        },
        clip: None,
        over_ui: false,
    }
}

/// One HUD frame of `items`, as the player paints it.
fn paint(ctx: &egui::Context, items: &[DrawItem]) -> egui::FullOutput {
    run_headless_frame(ctx, input(), |ui| {
        render_draw_commands(
            &ui.ctx().clone(),
            items,
            &HashMap::new(),
            &HashSet::new(),
            &mut HashSet::new(),
            &mut TextHalos::default(),
        );
    })
}

/// What a frame uploaded of the font atlas: nothing, new glyphs' texels,
/// or the whole atlas (grown or rebuilt).
#[derive(Debug, PartialEq)]
enum AtlasUpload {
    None,
    Glyphs,
    Whole,
}

/// One frame of `ui` and what it uploaded of the font atlas. egui's own
/// `run_ui`, since `run_headless_frame` drops the texture updates this
/// reads; they are cleared here, as it clears them.
fn atlas_upload(ctx: &egui::Context, ui: impl FnMut(&mut egui::Ui)) -> AtlasUpload {
    atlas_upload_of(ctx, input(), ui)
}

/// [`atlas_upload`] of a frame given `raw` input.
fn atlas_upload_of(
    ctx: &egui::Context,
    raw: egui::RawInput,
    ui: impl FnMut(&mut egui::Ui),
) -> AtlasUpload {
    #[allow(clippy::disallowed_methods)] // to read the font texture's updates
    let mut out = ctx.run_ui(raw, ui);
    let font = out
        .textures_delta
        .set
        .iter()
        .filter(|(id, _)| **id == egui::TextureId::default())
        .flat_map(|(_, deltas)| deltas.iter().map(|d| d.pos.is_none()))
        .fold(AtlasUpload::None, |seen, whole| match (seen, whole) {
            (AtlasUpload::Whole, _) | (_, true) => AtlasUpload::Whole,
            _ => AtlasUpload::Glyphs,
        });
    out.textures_delta.clear();
    font
}

/// The issue's zoom, held above 0: `10 + 20 sin(t)` points.
fn zoom(t: f32) -> f32 {
    (10.0 + 20.0 * t.sin()).max(0.5)
}

/// A whole size is its own rung (such text draws as it always has), and so
/// is a quarter point below 24; a size between is laid out at the nearest
/// quarter point below 24, drawn within an eighth of a point of it, and
/// from 24 up at the eighth of an octave at or above it (#2229), so drawn
/// smaller than its glyphs, by at most 8.3%, never larger.
#[test]
fn the_ladder_keeps_whole_sizes_and_bounds_the_scale_between() {
    for whole in [1.0, 10.0, 10.25, 18.5, 23.75, 24.0, 30.0, 64.0, 200.0] {
        let ts = TextScale::of(whole);
        assert_eq!((ts.rung, ts.scale), (whole, 1.0), "{whole}");
        assert!(ts.is_exact());
    }
    assert_eq!(TextScale::of(10.3).rung, 10.25);
    assert_eq!(TextScale::of(10.4).rung, 10.5);
    assert!((TextScale::of(10.3).scale - 10.3 / 10.25).abs() < 1e-6);

    // From 24 up, the rung at or above: 24.1 and 56.5 are drawn smaller
    assert_eq!(TextScale::of(24.1).rung, 24.0 * (1.0f32 / 8.0).exp2());
    assert_eq!(TextScale::of(56.5).rung, 24.0 * (10.0f32 / 8.0).exp2());

    let mut rungs = Vec::<f32>::new();
    let mut size = 1.0f32;
    while size < 200.0 {
        let ts = TextScale::of(size);
        let held = if size < LADDER_FINE_BELOW {
            (ts.scale - 1.0).abs() <= 0.125 / ts.rung + 1e-5
        } else {
            ts.scale <= 1.0 && ts.scale >= 2f32.powf(-1.0 / 8.0) - 1e-5
        };
        assert!(held, "{size} pt: rung {} scale {}", ts.rung, ts.scale);
        assert!((ts.rung * ts.scale - size).abs() < 1e-3 * size, "{size}");
        if !rungs.contains(&ts.rung) {
            rungs.push(ts.rung);
        }
        size += 0.013;
    }
    // 92 quarter-point rungs below 24 and 8 an octave to 200 (25), not a
    // size for every one of the sweep's 15 000 steps
    assert!(rungs.len() < 125, "{} rungs", rungs.len());

    for none in [0.0, -3.5, f32::NAN, f32::INFINITY] {
        assert!(!TextScale::drawable(none), "{none}");
    }
}

/// The issue's reproduction headless: 100 labels whose size follows
/// `10 + 20 sin(t)`. Once the zoom has passed through every size it
/// reaches (one period), drawing it again makes no glyph: the atlas is
/// neither grown, re-uploaded nor rebuilt. Laid out at the exact sizes, as
/// before #2191, every frame of the second period still adds glyphs, which
/// is what filled egui's atlas until it rebuilt every font in one frame.
#[test]
fn a_smooth_zoom_makes_no_new_glyphs_once_its_rungs_are_made() {
    let period = std::f32::consts::TAU;
    let frames = (period * 60.0).ceil() as usize;
    let texts: Vec<String> = (0..100).map(|i| format!("n{i}")).collect();
    let items = |size: f32| -> Vec<DrawItem> {
        texts
            .iter()
            .enumerate()
            .map(|(i, s)| {
                label(
                    (i % 10) as f32 * 120.0,
                    (i / 10) as f32 * 70.0,
                    s,
                    size,
                    0.0,
                )
            })
            .collect()
    };

    let ctx = egui::Context::default();
    let mut uploads = Vec::new();
    for frame in 0..frames * 2 {
        let size = zoom(frame as f32 / 60.0);
        let items = items(size);
        let upload = atlas_upload(&ctx, |ui| {
            render_draw_commands(
                &ui.ctx().clone(),
                &items,
                &HashMap::new(),
                &HashSet::new(),
                &mut HashSet::new(),
                &mut TextHalos::default(),
            );
        });
        if frame > frames {
            uploads.push((frame, size, upload));
        }
    }
    let late: Vec<_> = uploads
        .iter()
        .filter(|(_, _, u)| *u != AtlasUpload::None)
        .collect();
    assert!(
        late.is_empty(),
        "{} frames of the second period uploaded glyphs, the first {:?}",
        late.len(),
        late.first()
    );

    // As before #2191: each frame's exact size, laid out as the HUD did
    let old = egui::Context::default();
    let mut glyphs = 0;
    let mut whole = 0;
    for frame in 0..frames * 2 {
        let size = zoom(frame as f32 / 60.0);
        let upload = atlas_upload(&old, |ui| {
            ui.ctx().fonts_mut(|f| {
                for s in &texts {
                    let id = egui::FontId::proportional(size);
                    f.layout_job(text_layout_job(s, id, egui::Color32::WHITE, 0.0));
                }
            });
        });
        if frame > frames {
            glyphs += usize::from(upload != AtlasUpload::None);
            whole += usize::from(upload == AtlasUpload::Whole);
        }
    }
    assert!(
        // a third of the period is held at 0.5 pt, which makes nothing new
        glyphs > frames / 2 && whole > 0,
        "exact sizes uploaded glyphs on {glyphs} of {frames} frames, the whole atlas on {whole}"
    );
}

/// A glow between rungs is its rung's picture, scaled about the text's
/// corner as the text is: at 20.6 pt (rung 20.5) it is 20.6/20.5 of 20.5 pt's.
#[test]
fn a_halo_between_rungs_is_its_rungs_picture_scaled_with_the_text() {
    let ctx = egui::Context::default();
    let mut halos = TextHalos::default();
    let mut halo_rect = |size: f32| {
        let mut item = label(100.0, 50.0, "GLOW 42", size, 0.0);
        if let DrawCommand::Text { glow, .. } = &mut item.cmd {
            *glow = Some(([0.2, 0.9, 1.0, 1.0], 6.0));
        }
        let out = run_headless_frame(&ctx, input(), |ui| {
            render_draw_commands(
                &ui.ctx().clone(),
                std::slice::from_ref(&item),
                &HashMap::new(),
                &HashSet::new(),
                &mut HashSet::new(),
                &mut halos,
            );
        });
        out.shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Mesh(m) if m.texture_id != egui::TextureId::default() => Some(
                    egui::Rect::from_points(&m.vertices.iter().map(|v| v.pos).collect::<Vec<_>>()),
                ),
                _ => None,
            })
            .expect("the glow is painted")
    };
    let rung = halo_rect(20.5);
    let between = halo_rect(20.6);
    let s = 20.6 / 20.5;
    let corner = egui::pos2(100.0, 50.0);
    for (got, want) in [
        (between.width(), rung.width() * s),
        (between.height(), rung.height() * s),
        (between.min.x - corner.x, (rung.min.x - corner.x) * s),
        (between.min.y - corner.y, (rung.min.y - corner.y) * s),
    ] {
        assert!(
            (got - want).abs() < 1e-3,
            "{between:?} against {rung:?} x {s}"
        );
    }
    assert_eq!(halos.len(), 1, "one picture for both: the rung's");
}

/// `measure_text(text, size).width` is the width the HUD draws, between
/// rungs as on them, with letter spacing; and text whose size moves a
/// tenth of a point a frame grows by about a tenth of a point's worth each
/// frame, with no jump where its rung changes.
#[test]
fn measure_text_is_the_drawn_width_and_text_grows_without_steps() {
    let ctx = egui::Context::default();
    install_fonts(&ctx, default_definitions()); // the twins, as the player's
    let _ = paint(&ctx, &[]); // fonts built
    let measure = text_measurer(ctx.clone(), None);
    let text = "Measure me: 1234";
    let drawn = |size: f32, spacing: f32| {
        let out = paint(&ctx, &[label(40.0, 40.0, text, size, spacing)]);
        let widths: Vec<egui::Vec2> = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => Some(t.galley.size()),
                _ => None,
            })
            .collect();
        assert_eq!(widths.len(), 1, "{size} pt");
        widths[0]
    };

    for size in [
        10.0, 10.25, 10.5, 10.75, 13.37, 23.9, 24.0, 24.5, 37.3, 61.0, 61.7,
    ] {
        for spacing in [0.0, 1.5] {
            let d = drawn(size, spacing);
            let (w, h) = measure(text, size, None, spacing);
            assert!(
                (d.x - w).abs() < 1e-3 && (d.y - h).abs() < 1e-3,
                "{size} pt, spacing {spacing}: drawn {d:?}, measured ({w}, {h})"
            );
        }
    }

    let mut last = drawn(10.0, 0.0).x;
    let mut worst = 0.0f32;
    for step in 1..=60 {
        let size = 10.0 + step as f32 * 0.1;
        let w = drawn(size, 0.0).x;
        // what the step should add: a tenth of a point over the size
        let growth = w / last - 1.0;
        let want = 0.1 / (size - 0.1);
        worst = worst.max((growth - want).abs());
        assert!(w > last, "{size} pt: {w} after {last}");
        last = w;
    }
    assert!(
        worst < 0.012,
        "a 0.1 pt step grew the width {worst} off its share"
    );

    assert_eq!(measure(text, 0.0, None, 0.0), (0.0, 0.0));
    assert_eq!(measure(text, -4.0, None, 0.0), (0.0, 0.0));
    let out = paint(&ctx, &[label(40.0, 40.0, text, -4.0, 0.0)]);
    assert!(out.shapes.is_empty(), "text of no size draws nothing");
}

/// The glyph pictures a line of `text` at `size` points is drawn from, as
/// the HUD lays it out in `ctx`: each distinct place in the atlas once.
fn pictures(ctx: &egui::Context, text: &str, size: f32) -> usize {
    let ts = TextScale::of(size);
    ctx.fonts_mut(|f| {
        let id = ts.layout_font(
            &f.definitions().families,
            &egui::FontId::proportional(ts.rung),
        );
        let galley = f.layout_job(text_layout_job(text, id, egui::Color32::WHITE, 0.0));
        let mut seen: Vec<egui::Pos2> = Vec::new();
        for g in galley.rows.iter().flat_map(|r| r.glyphs.iter()) {
            let at = g.uv_rect.min.map(f32::from);
            if !seen.contains(&egui::pos2(at[0], at[1])) {
                seen.push(egui::pos2(at[0], at[1]));
            }
        }
        seen.len()
    })
}

/// Off its rung, text is laid out in its family's ladder twin, whose faces
/// have egui's subpixel binning off (#2229): a row of `i`s starting at
/// every quarter pixel is one picture of `i`, where on its rung, in egui's
/// own faces, it is up to four (one a quarter pixel). Text the HUD scales
/// puts each glyph back on a whole pixel, so the four were never used; at a
/// deep zoom's sizes they cost the atlas megabytes a rung.
#[test]
fn text_off_its_rung_has_one_picture_of_each_glyph() {
    let ctx = egui::Context::default();
    install_fonts(&ctx, default_definitions());
    let _ = paint(&ctx, &[]); // fonts built
    let line = "iiiiiiiiiiiiiiii";
    for exact in [12.0, 30.0, 57.0] {
        assert!(
            pictures(&ctx, line, exact) > 1,
            "{exact} pt is its own rung, in egui's binned faces"
        );
    }
    for between in [12.3, 30.3, 56.5] {
        assert_eq!(pictures(&ctx, line, between), 1, "{between} pt");
    }
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        assert!(
            ctx.fonts(|f| f
                .definitions()
                .families
                .contains_key(&ladder_family(&family))),
            "{family:?} has a twin"
        );
    }

    // A context whose fonts were set without them (an extension's own
    // `set_fonts`) draws off its rung in the binned faces, as before
    let plain = egui::Context::default();
    plain.set_fonts(default_definitions());
    let _ = paint(&plain, &[]);
    assert!(pictures(&plain, line, 30.3) > 1);
}

/// flint-viz's tiles (#2229): 30 package names in monospace and four lines
/// each in the proportional face, sized by its zoom as it sizes them.
fn viz_tiles(z: f32) -> Vec<DrawItem> {
    const NAMES: [&str; 30] = [
        "ai",
        "animation",
        "ascii",
        "audio",
        "contour",
        "debug-hud",
        "display-bloom",
        "engine",
        "first-person",
        "flipbook",
        "grass",
        "invert",
        "kuwahara",
        "living",
        "music",
        "ocean",
        "palette-style",
        "panels",
        "particles",
        "pencil",
        "physics",
        "procgen",
        "reality",
        "rhythm",
        "rig",
        "rig-2d",
        "sprite",
        "terrain",
        "user-styles",
        "vehicle",
    ];
    let name_size = (22.0 * z).clamp(7.0, 40.0);
    let small = 11.5 * z;
    // the tiles on screen: all of them zoomed out, a few zoomed in
    let shown = ((30.0 / (z * z)).ceil() as usize).clamp(3, 30);
    let mut items = Vec::new();
    for (i, name) in NAMES.iter().enumerate().take(shown) {
        let (x, y) = ((i % 6) as f32 * 200.0, (i / 6) as f32 * 140.0);
        let mut text = |dy: f32, s: String, size: f32, mono: bool| {
            let mut item = label(x, y + dy, &s, size, 0.0);
            if let DrawCommand::Text { font, .. } = &mut item.cmd {
                *font = mono.then(|| "monospace".to_string());
            }
            items.push(item);
        };
        text(0.0, name.to_string(), name_size, true);
        text(30.0, format!("feature · left out ({name})"), small, false);
        let counts = format!(
            "{} components · {} tables · {} modules",
            i % 7,
            i % 4,
            i % 5
        );
        text(74.0, counts, small, false);
        let without = format!("without it: the scene's {name} stand still");
        text(96.0, without, small, false);
        let writes = format!("FlintKart writes {} tables", i * 3 % 17);
        text(110.0, writes, small * 0.9, false);
    }
    items
}

/// The font atlas `ctx` holds after flint-viz's tour of zooms: in to 5x
/// (its text to 57 pt), out to 0.6, in again and out, eased as the viz
/// eases them, on a device that allows 16384-texel textures as the
/// player's does. Its size, in texels.
fn atlas_after_a_tour(ctx: &egui::Context) -> [usize; 2] {
    let mut zoom = 0.4f32;
    for frame in 0..1400 {
        let t = frame as f32 / 120.0;
        let to = match t {
            t if t < 1.0 => 0.4,
            t if t < 3.0 => 5.0,
            t if t < 5.0 => 0.6,
            t if t < 8.0 => 5.0,
            _ => 0.4,
        };
        zoom += (to - zoom) * 0.08;
        let items = viz_tiles(zoom);
        let mut raw = input();
        raw.max_texture_side = Some(16384);
        let _ = atlas_upload_of(ctx, raw, |ui| {
            render_draw_commands(
                &ui.ctx().clone(),
                &items,
                &HashMap::new(),
                &HashSet::new(),
                &mut HashSet::new(),
                &mut TextHalos::default(),
            );
        });
    }
    ctx.fonts(|f| f.font_image_size())
}

/// The viz's deep zooms (#2229): with the ladder's twins and its rungs at
/// or above from 24 pt, its text from 4 to 57 pt leaves egui's font atlas
/// at 16384 x 128 texels (8 MB) or under. egui grows its atlas by doubling
/// it, copying and uploading the whole image in one frame: before #2229
/// this tour reached 256 rows, a 16 MB doubling as it zoomed out, and the
/// viz's own text 512, the 15-26 ms HUD frame #2229 measured. In egui's
/// binned faces (fonts set without the twins) the same tour fills more.
#[test]
fn a_deep_zoom_keeps_the_font_atlas_small() {
    let ctx = egui::Context::default();
    install_fonts(&ctx, default_definitions());
    let twins = atlas_after_a_tour(&ctx);

    let plain = egui::Context::default();
    plain.set_fonts(default_definitions());
    let binned = atlas_after_a_tour(&plain);

    assert_eq!(twins[0], 16384, "as wide as the device allows");
    assert!(
        twins[1] <= 128,
        "{twins:?} with the twins, {binned:?} binned"
    );
    assert!(twins[1] < binned[1], "{twins:?} against {binned:?}");
}
