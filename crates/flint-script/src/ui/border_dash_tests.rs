//! A UI document's dashed border (#2208): `border_dash = [on, off]` in a
//! `.style.toml` class (or its state table, or `ui_set_style`) cuts the
//! border of a panel, button, list, slider or text input, and a `rect`
//! element's outline, into dashes. Left out, or with no gap, the border is
//! solid; a misshapen value is the loader's problem, so `flint check`'s
//! `bad-ui`.

use super::element::StyleValue;
use super::focus::UiInput;
use super::UiSystem;
use crate::context::DrawCommand;
use flint_core::vfs::{self, MemorySource};
use std::path::Path;
use std::sync::Arc;

const SCREEN: (f32, f32) = (1280.0, 720.0);

const LAYOUT: &str = r#"
[ui]
style = "ui/a.style.toml"

[elements.card]
type = "panel"
class = "card"

[elements.ok]
type = "button"
parent = "card"
class = "button"
text = "OK"
autofocus = true

[elements.frame]
type = "rect"
class = "frame"
"#;

/// The dashes each outline is drawn with, by the order they are drawn.
fn outlines(ui: &mut UiSystem) -> Vec<Option<[f32; 2]>> {
    ui.generate_draw_commands(SCREEN.0, SCREEN.1)
        .into_iter()
        .filter_map(|item| match item.cmd {
            DrawCommand::RectOutline { dash, .. } => Some(dash),
            _ => None,
        })
        .collect()
}

/// `style` as `ui/a.style.toml` under [`LAYOUT`]: the load's result.
fn load(style: &str) -> Result<UiSystem, String> {
    let mut source = MemorySource::new();
    source.insert("ui/a.ui.toml", LAYOUT);
    source.insert("ui/a.style.toml", style);
    vfs::scoped(Arc::new(source), || {
        let mut ui = UiSystem::new();
        ui.load("ui/a.ui.toml", Path::new(""), None).map(|_| ui)
    })
}

fn with(style: &str, f: impl FnOnce(&mut UiSystem)) {
    let mut ui = load(style).unwrap_or_else(|e| panic!("{e}"));
    // A frame routed, so the autofocus button is focused
    ui.route(&UiInput::default(), SCREEN);
    f(&mut ui);
}

const STYLE: &str = r#"
[styles.card]
width = 300
height = 200
border_width = 2
border_dash = [6, 4]

[styles.button]
width = 200
height = 40
border_width = 1

[styles.button.focus]
border_dash = [3, 2.5]

[styles.frame]
y = 300
width = 100
height = 50
thickness = 2
border_dash = [8, 8]
"#;

#[test]
fn a_class_with_border_dash_draws_its_border_dashed() {
    with(STYLE, |ui| {
        // The panel, the focused button (its focus table's pattern) and
        // the rect's outline
        let want = vec![Some([6.0, 4.0]), Some([3.0, 2.5]), Some([8.0, 8.0])];
        assert_eq!(outlines(ui), want);
    });
}

#[test]
fn without_the_key_or_with_no_gap_a_border_is_solid() {
    let solid = STYLE.replace("border_dash = [6, 4]", "");
    let solid = solid.replace("border_dash = [3, 2.5]", "border_dash = [3, 0]");
    let solid = solid.replace("border_dash = [8, 8]\n", "");
    with(&solid, |ui| {
        assert_eq!(outlines(ui), vec![None, None, None])
    });
}

#[test]
fn a_script_dashes_a_border_and_a_misshapen_value_changes_nothing() {
    with(STYLE, |ui| {
        ui.set_style("ok", "border_dash", StyleValue::Pair([10.0, 5.0]));
        assert_eq!(outlines(ui)[1], Some([10.0, 5.0]));
        // A dash of nothing is no pattern: the override is ignored as a
        // wrongly-typed value is, so the class's own shows
        ui.set_style("card", "border_dash", StyleValue::Pair([0.0, 5.0]));
        ui.set_style("frame", "border_dash", StyleValue::Float(4.0));
        assert_eq!(outlines(ui)[0], Some([6.0, 4.0]));
        assert_eq!(outlines(ui)[2], Some([8.0, 8.0]));
    });
}

#[test]
fn a_misshapen_border_dash_is_a_problem_naming_its_class() {
    for bad in ["6", "[6]", "[6, 4, 2]", "[0, 4]", "[6, -1]", "\"dashed\""] {
        let style = STYLE.replace("border_dash = [6, 4]", &format!("border_dash = {bad}"));
        let err = match load(&style) {
            Ok(_) => panic!("border_dash = {bad} loaded"),
            Err(e) => e,
        };
        assert!(err.contains("ui/a.style.toml"), "{bad}: {err}");
        assert!(
            err.contains("class `card`: `border_dash` takes [on, off] in points"),
            "{bad}: {err}"
        );
    }
}
