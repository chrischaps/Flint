//! The `screen_ui` module: the screen-space UI components on entities
//! (`ui_fill`, `ui_text`, `screen_anchor`), set from a script (ADR 0116).
//! The sprite package's since #1665, with the components: it was
//! flint-script's.

use crate::components::{SCREEN_ANCHOR, UI_FILL};
use flint_core::components::UI_TEXT;
use flint_script::api::builder::kind::{Entity, Num, Str};
use flint_script::api::Module;
use flint_script::ScriptModule;

/// The module's name.
pub const MODULE: &str = "screen_ui";

/// The `screen_ui` module, declared by the package and enabled in every
/// scene.
pub struct ScreenUiModule;

pub static SCREEN_UI_MODULE: ScreenUiModule = ScreenUiModule;

impl ScriptModule for ScreenUiModule {
    fn name(&self) -> &'static str {
        MODULE
    }

    fn enabled_when(&self) -> &'static str {
        "the sprite package is in the build (every scene)"
    }

    fn declare(&self, m: &mut Module<'_>) {
        declare(m);
    }
}

fn declare(m: &mut Module<'_>) {
    // `ui_` is the data-driven UI's family (#731): the entity's fill
    // setter was renamed, the old name kept for one release
    for (name, old) in [("set_fill", None), ("ui_set_value", Some("use set_fill"))] {
        m.func(name, "Set an entity's ui_fill value (a bar's fill, 0..1).")
            .deprecated(old)
            .arg("id", Entity)
            .arg("value", Num)
            .run(|call, (id, value)| {
                if let Some(mut comps) = call.world_mut()?.get_components_mut(id) {
                    comps.set_field(UI_FILL, "value", toml::Value::Float(value));
                }
                Ok(())
            });
    }

    m.func("set_text", "Set an entity's ui_text text.")
        .arg("id", Entity)
        .arg("text", Str)
        .run(|call, (id, text)| {
            if let Some(mut comps) = call.world_mut()?.get_components_mut(id) {
                comps.set_field(UI_TEXT, "text", toml::Value::String(text.to_string()));
            }
            Ok(())
        });

    m.func("set_text_color", "Set an entity's ui_text colour, 0..1.")
        .arg("id", Entity)
        .arg("r", Num)
        .arg("g", Num)
        .arg("b", Num)
        .arg("a", Num)
        .run(|call, (id, r, g, b, a)| {
            if let Some(mut comps) = call.world_mut()?.get_components_mut(id) {
                let color =
                    toml::Value::Array([r, g, b, a].into_iter().map(toml::Value::Float).collect());
                comps.set_field(UI_TEXT, "color", color);
            }
            Ok(())
        });

    m.func(
        "set_anchor",
        "Set an entity's screen_anchor anchor (\"top-left\", \"center\", \"bottom-right\", ...).",
    )
    .arg("id", Entity)
    .arg("anchor", Str)
    .run(|call, (id, anchor)| {
        if let Some(mut comps) = call.world_mut()?.get_components_mut(id) {
            comps.set_field(
                SCREEN_ANCHOR,
                "anchor",
                toml::Value::String(anchor.to_string()),
            );
        }
        Ok(())
    });

    m.func(
        "set_anchor_offset",
        "Set an entity's screen_anchor offset from its anchor, in world units.",
    )
    .arg("id", Entity)
    .arg("x", Num)
    .arg("y", Num)
    .run(|call, (id, x, y)| {
        if let Some(mut comps) = call.world_mut()?.get_components_mut(id) {
            comps.set_field(SCREEN_ANCHOR, "offset_x", toml::Value::Float(x));
            comps.set_field(SCREEN_ANCHOR, "offset_y", toml::Value::Float(y));
        }
        Ok(())
    });
}
