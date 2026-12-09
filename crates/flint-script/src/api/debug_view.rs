//! The `debug_view` module (#1859): a package's debug view (the physics
//! package's `physics`: every collider by body type, the joints' anchors and
//! axes, the contacts) shown from a script, as `--debug-mode <view>` and
//! the package's F3 panel show it. A tour turns the view on as its camera
//! arrives at a station and off as it leaves.
//!
//! The names are the host's: the player hands over its registry's views
//! (`ScriptSystem::set_debug_views`), and a name that is none of them is a
//! script error listing them, as `--debug-mode`'s is. Showing is a command
//! (`ScriptCommand::ShowDebugView`), drawn once the host applies it (the
//! same frame from `on_update`, the next from `on_draw_ui`); reading
//! sees the run's `ShownViews` with this frame's calls laid over it, so a
//! script reads back what it just asked.

use super::builder::kind::{Bool, Str};
use super::builder::{Call, CallResult, ScriptApi};
use crate::context::ScriptCommand;
use flint_core::debug_view::ShownViews;

pub(crate) fn register(api: &mut ScriptApi) {
    let mut m = api.module("debug_view");

    m.func(
        "show_debug_view",
        "Show a package's debug view (\"physics\": colliders, joints, contacts), or stop showing it.",
    )
    .arg("name", Str)
    .arg("on", Bool)
    .run(|call, (name, on)| -> CallResult<()> {
        let view = registered(call, &name)?;
        call.ctx()
            .commands
            .push(ScriptCommand::ShowDebugView { view, on });
        Ok(())
    });

    m.func(
        "debug_view_shown",
        "Whether a package's debug view is shown: by --debug-mode, its F3 panel or a script.",
    )
    .arg("name", Str)
    .returns(
        Bool,
        "true while shown, counting this frame's show_debug_view calls",
    )
    .run(|call, (name,)| -> CallResult<bool> {
        let view = registered(call, &name)?;
        let asked = call.ctx_ref().commands.iter().rev().find_map(|c| match c {
            ScriptCommand::ShowDebugView { view: v, on } if *v == view => Some(*on),
            _ => None,
        });
        Ok(asked.unwrap_or_else(|| {
            call.resource::<ShownViews>()
                .is_some_and(|shown| shown.shows(view))
        }))
    });
}

/// The registered view `name` is, or a script error listing those there
/// are.
fn registered(call: &Call, name: &str) -> CallResult<&'static str> {
    let views = &call.ctx_ref().debug_views;
    if let Some(view) = views.iter().find(|v| v.name == name) {
        return Ok(view.name);
    }
    Err(call.error(unknown_view(name, views)))
}

/// What a name no package's view has is told: every view this run has,
/// with its package, or that it has none.
pub(crate) fn unknown_view(name: &str, views: &[flint_core::debug_view::ViewName]) -> String {
    if views.is_empty() {
        return format!(
            "no debug view '{name}': this run has none (a package registers one: \
             the physics package's is \"physics\")"
        );
    }
    let listed: Vec<String> = views.iter().map(|v| v.described()).collect();
    format!(
        "no debug view '{name}'; the views this run has: {}",
        listed.join(", ")
    )
}
