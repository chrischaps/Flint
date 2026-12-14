//! The `dash` key of the stroked draws (#2192): `[on, off]` in points on
//! `draw_line`, `draw_rect_outline`, `draw_circle_outline` and
//! `draw_polygon_outline`, carried on the draw command; left out, or with
//! no gap, the stroke is solid, the command as it was before. `draw_arc`
//! takes it too (#2208): a dashed arc is its middle line as a polyline.

use crate::context::DrawCommand;
use crate::engine::ScriptEngine;

/// The draw commands a script makes.
fn draws(src: &str) -> Vec<DrawCommand> {
    let engine = ScriptEngine::new();
    engine.rhai_engine().run(src).unwrap();
    engine
        .drain_draw_commands()
        .into_iter()
        .map(|d| d.cmd)
        .collect()
}

fn dash_of(cmd: &DrawCommand) -> Option<[f32; 2]> {
    match cmd {
        DrawCommand::Line { dash, .. }
        | DrawCommand::RectOutline { dash, .. }
        | DrawCommand::CircleOutline { dash, .. }
        | DrawCommand::PolygonOutline { dash, .. } => *dash,
        other => panic!("not a stroke: {other:?}"),
    }
}

const CALLS: [&str; 4] = [
    "draw_line(1, 2, 30, 40, #{thickness: 2",
    "draw_rect_outline(1, 2, 30, 40, #{rounding: 8",
    "draw_circle_outline(10, 20, 30, #{thickness: 2",
    "draw_polygon_outline([0, 0, 10, 0, 10, 10], #{closed: true",
];

#[test]
fn each_stroke_carries_its_dash() {
    for call in CALLS {
        let cmds = draws(&format!("{call}, dash: [6, 4]}})"));
        assert_eq!(cmds.len(), 1, "{call}");
        assert_eq!(dash_of(&cmds[0]), Some([6.0, 4.0]), "{call}");
        let floats = draws(&format!("{call}, dash: [2.5, 1.5]}})"));
        assert_eq!(dash_of(&floats[0]), Some([2.5, 1.5]), "{call}");
    }
}

#[test]
fn no_dash_or_no_gap_draws_as_today() {
    for call in CALLS {
        let plain = draws(&format!("{call}}})"));
        assert_eq!(dash_of(&plain[0]), None, "{call}");
        let no_gap = draws(&format!("{call}, dash: [6, 0]}})"));
        assert_eq!(format!("{plain:?}"), format!("{no_gap:?}"), "{call}");
    }
}

#[test]
fn a_misshapen_dash_is_ignored_and_the_stroke_drawn_solid() {
    for call in CALLS {
        let plain = format!("{:?}", draws(&format!("{call}}})")));
        for bad in ["6", "[0, 4]", "[6, -1]", "[6, 4, 2]", "\"dashed\""] {
            let cmds = draws(&format!("{call}, dash: {bad}}})"));
            assert_eq!(format!("{cmds:?}"), plain, "{call} dash: {bad}");
        }
    }
}

#[test]
fn the_api_listing_names_the_key_on_each_stroke() {
    let engine = ScriptEngine::new();
    let reg = engine.api_registry();
    for name in [
        "draw_line",
        "draw_rect_outline",
        "draw_circle_outline",
        "draw_polygon_outline",
        "draw_arc",
    ] {
        let opts_form = reg
            .entries()
            .iter()
            .find(|e| e.name == name && e.params.last().map(|p| p.kind) == Some("map"))
            .unwrap_or_else(|| panic!("{name} has no opts form"));
        assert!(
            opts_form.doc.contains("dash ([on, off] in points"),
            "{name}: {}",
            opts_form.doc
        );
    }
}

const ARC: &str = "draw_arc(100, 100, 40, 0, 270, #{thickness: 3, color: [1, 0, 0]";

#[test]
fn a_dashed_arc_is_its_middle_line_cut_into_dashes() {
    let cmds = draws(&format!("{ARC}, dash: [6, 4]}})"));
    assert_eq!(cmds.len(), 1);
    let DrawCommand::PolygonOutline {
        points,
        color,
        thickness,
        closed,
        dash,
        ..
    } = &cmds[0]
    else {
        panic!("not a stroke: {:?}", cmds[0]);
    };
    assert_eq!((*thickness, *closed, *dash), (3.0, false, Some([6.0, 4.0])));
    assert_eq!(*color, [1.0, 0.0, 0.0, 1.0]);
    // From 12 o'clock round to 9, on the radius
    assert_eq!(points[0], [100.0, 60.0]);
    let end = points.last().unwrap();
    assert!(
        (end[0] - 60.0).abs() < 1e-3 && (end[1] - 100.0).abs() < 1e-3,
        "{end:?}"
    );
    // A whole turn closes its path
    let whole = draws("draw_arc(0, 0, 20, 0, 360, #{dash: [6, 4]})");
    assert!(matches!(
        whole[0],
        DrawCommand::PolygonOutline { closed: true, .. }
    ));
    // An arc of nothing draws nothing, dashed or not
    assert!(draws("draw_arc(0, 0, 20, 90, 90, #{dash: [6, 4]})").is_empty());
}

#[test]
fn an_arc_with_no_dash_no_gap_or_a_misshapen_one_is_the_ring_as_today() {
    let plain = draws(&format!("{ARC}}})"));
    assert!(matches!(plain[0], DrawCommand::Ring { .. }), "{plain:?}");
    let plain = format!("{plain:?}");
    for d in ["[6, 0]", "6", "[0, 4]", "[6, -1]", "[6, 4, 2]"] {
        let cmds = draws(&format!("{ARC}, dash: {d}}})"));
        assert_eq!(format!("{cmds:?}"), plain, "dash: {d}");
    }
}
