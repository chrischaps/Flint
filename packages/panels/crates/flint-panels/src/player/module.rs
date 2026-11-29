//! The `panels` module (#880, ADR 0120): lay the frame out as comic panels,
//! each with its own camera and look, and cut between layouts. ADR 0116.
//! The panels package's since #1739: it was flint-script's, applied by the
//! player's core.
//!
//! A layout is the scene's `[panels]` table as a map; a panel is one of its
//! `[panels.panel.<name>]` tables. Each call queues a [`PanelEdit`] (a
//! `ScriptCommand::Module`), which the package's subsystem lays on the
//! renderer's composer: the next frame is drawn as the new page.

use crate::composer::PanelEdit;
use flint_script::api::builder::kind::{Map, Str};
use flint_script::api::{map_to_toml, Call, Module};
use flint_script::context::ScriptCommand;
use flint_script::{ModuleCommand, ScriptModule};

/// The module's name.
pub const MODULE: &str = "panels";

/// The `panels` module, declared by the package and enabled by its
/// subsystem, which every scene has.
pub struct PanelsModule;

pub static PANELS_MODULE: PanelsModule = PanelsModule;

/// Queue `edit` as the function being called.
fn queue(call: &mut Call<'_>, edit: PanelEdit) {
    let function = call.name();
    call.ctx()
        .commands
        .push(ScriptCommand::Module(ModuleCommand::new(function, edit)));
}

impl ScriptModule for PanelsModule {
    fn name(&self) -> &'static str {
        MODULE
    }

    fn enabled_when(&self) -> &'static str {
        "the panels package is in the build (every scene)"
    }

    fn declare(&self, m: &mut Module<'_>) {
        m.func(
            "set_panels",
            "Lay the frame out as comic panels: a map shaped like the scene's [panels] table (gutter, border, and panel: a map of panels by name).",
        )
        .arg("layout", Map)
        .run(|call, (layout,)| {
            if let toml::Value::Table(layout) = map_to_toml(&layout) {
                queue(call, PanelEdit::SetPanels { layout });
            }
        });

        m.func(
            "set_panel",
            "Set one panel's keys (rect, position, target, fov, follow, look, post_process, order); a new name adds a panel.",
        )
        .arg("name", Str)
        .arg("keys", Map)
        .run(|call, (name, keys)| {
            if let toml::Value::Table(keys) = map_to_toml(&keys) {
                queue(
                    call,
                    PanelEdit::SetPanel {
                        name: name.to_string(),
                        keys,
                    },
                );
            }
        });

        m.func(
            "remove_panel",
            "Take one panel off the page; with the last gone the frame is one view again.",
        )
        .arg("name", Str)
        .run(|call, (name,)| {
            queue(
                call,
                PanelEdit::RemovePanel {
                    name: name.to_string(),
                },
            );
        });

        m.func(
            "clear_panels",
            "Draw the frame as one view again, with no panels.",
        )
        .run(|call, ()| {
            queue(call, PanelEdit::ClearPanels);
        });
    }
}
