//! The `screenshot` module (#2349): a game keeps a picture of itself for
//! its player. A debrief worth sharing, a photo mode, a "your run" card.
//!
//! `save_screenshot(name)` asks for the next frame as it is shown, written
//! as a PNG in the folder the host keeps the player's pictures in (the
//! desktop player: the OS pictures folder under the game's `id`). A script
//! names a file, never a path, and a name already there is never written
//! over: the picture takes `name-2.png`, `name-3.png` and on. The frame
//! doesn't wait for it. When the file is on the disk the host fires
//! `screenshot_saved` with `#{path, name, width, height}`, which a script
//! hears in `on_event`; one that couldn't be written is `screenshot_failed`
//! with `#{name, reason}`. A run that draws no frames (a playtest without
//! `--render`) warns once and saves nothing.

use super::builder::kind::{Map as MapKind, Str};
use super::builder::{Call, CallResult, ScriptApi};
use crate::context::ScriptCommand;

/// Queue the screenshot, the name checked here so a path is an error at
/// the script's line.
fn ask(call: &mut Call, name: &str, ui: bool) -> CallResult<()> {
    let file = flint_runtime::picture_file_name(name).map_err(|why| call.error(why))?;
    call.ctx()
        .commands
        .push(ScriptCommand::SaveScreenshot { file, ui });
    Ok(())
}

pub(crate) fn register(api: &mut ScriptApi) {
    let mut m = api.module("screenshot");

    m.func(
        "save_screenshot",
        "Save the next frame shown, scene and HUD, as a PNG in the player's pictures folder: `name` is a plain file name (`.png` added; a name taken gets `-2`, `-3`). The frame doesn't wait; `on_event` hears `screenshot_saved` with `#{path, name, width, height}` once it is written, or `screenshot_failed` with `#{name, reason}`.",
    )
    .arg("name", Str)
    .run(|call, (name,)| ask(call, &name, true));

    m.func(
        "save_screenshot",
        "Save the next frame shown as a PNG in the player's pictures folder, with options: `#{ui: false}` leaves out everything the HUD pass draws (the script's draw calls, UI documents, world text, debug panels).",
    )
    .arg("name", Str)
    .arg("opts", MapKind)
    .run(|call, (name, opts)| {
        let mut ui = true;
        for (key, value) in opts.iter() {
            match key.as_str() {
                "ui" => {
                    ui = value.as_bool().map_err(|kind| {
                        call.error(format!("`ui` is true or false, not a {kind}"))
                    })?;
                }
                other => {
                    return Err(call.error(format!(
                        "`{other}` is not a screenshot option: there is `ui`"
                    )))
                }
            }
        }
        ask(call, &name, ui)
    });
}
