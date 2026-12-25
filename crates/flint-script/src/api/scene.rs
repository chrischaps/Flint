//! The `scene` module: changing scene, quitting, and the transition
//! between scenes (ADR 0116). The changes are commands the host runs after
//! the batch; a transition's progress is the host's, read back.

use super::builder::kind::{Bool, Map as MapKind, Num, Str};
use super::builder::{Call, CallResult, ScriptApi};
use crate::context::ScriptCommand;
use flint_core::events::TRANSITION_COMPLETE;

/// The keys `save_screenshot`'s opts map takes.
const SCREENSHOT_OPTS: [&str; 2] = ["ui", "scale"];

/// `save_screenshot(name[, opts])`: a bad name is a script error at the
/// call; an opts key it doesn't take, or a value of the wrong shape, warns
/// once and is ignored, and a `scale` outside 1 to 4 warns once and is held
/// to it (#2353).
fn save_screenshot(call: &mut Call, name: &str, opts: Option<&rhai::Map>) -> CallResult<()> {
    use flint_runtime::picture::{MAX_PICTURE_SCALE, MIN_PICTURE_SCALE};
    let name = flint_runtime::picture::picture_name(name).map_err(|e| call.error(e))?;
    let mut ui = true;
    let mut scale = MIN_PICTURE_SCALE;
    for (key, value) in opts.into_iter().flatten() {
        let problem = match key.as_str() {
            "ui" => match value.as_bool() {
                Ok(v) => {
                    ui = v;
                    None
                }
                Err(_) => Some("opts key \"ui\" should be true or false; ignored".to_string()),
            },
            "scale" => {
                let asked = value
                    .as_float()
                    .ok()
                    .or_else(|| value.as_int().ok().map(|i| i as rhai::FLOAT))
                    .filter(|s| s.is_finite());
                match asked {
                    Some(s) => {
                        let (min, max) = (
                            rhai::FLOAT::from(MIN_PICTURE_SCALE),
                            rhai::FLOAT::from(MAX_PICTURE_SCALE),
                        );
                        let held = s.clamp(min, max);
                        scale = held as f32;
                        (held != s).then(|| {
                            format!(
                                "opts key \"scale\" is {MIN_PICTURE_SCALE} to {MAX_PICTURE_SCALE} \
                                 (the window's size to {MAX_PICTURE_SCALE} times it); {s} is drawn at {held}"
                            )
                        })
                    }
                    None => Some(format!(
                        "opts key \"scale\" should be a number, {MIN_PICTURE_SCALE} to {MAX_PICTURE_SCALE}; ignored"
                    )),
                }
            }
            other => Some(format!(
                "opts key \"{other}\" is not one it takes ({}); ignored",
                SCREENSHOT_OPTS.join(", ")
            )),
        };
        if let Some(message) = problem {
            if call
                .ctx()
                .opts_warned
                .insert(("save_screenshot", key.to_string()))
            {
                tracing::warn!("save_screenshot: {message}. Warned once for this function and key");
            }
        }
    }
    call.ctx()
        .commands
        .push(ScriptCommand::SaveScreenshot { name, ui, scale });
    Ok(())
}

/// The keys `capture_to_sprite`'s opts map takes.
const SPRITE_OPTS: [&str; 3] = ["ui", "width", "height"];

/// The widest or tallest sprite a capture asks for; the host holds it to
/// the device's own limit too.
const MAX_SPRITE_SIDE: f64 = 16384.0;

/// A captured sprite's name: what `draw_sprite` is given, never a path.
fn sprite_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("a sprite's name can't be empty".into());
    }
    if name.chars().count() > 128 {
        return Err(format!("'{name}' is longer than 128 characters"));
    }
    Ok(name.to_string())
}

/// `capture_to_sprite(name[, opts])` (#2354): a bad name is a script error
/// at the call; a key it doesn't take, or a size that isn't a number from 1
/// up, warns once and is ignored.
fn capture_to_sprite(call: &mut Call, name: &str, opts: Option<&rhai::Map>) -> CallResult<()> {
    let name = sprite_name(name).map_err(|e| call.error(e))?;
    let (mut ui, mut width, mut height) = (true, None, None);
    for (key, value) in opts.into_iter().flatten() {
        let side = || {
            let v = value
                .as_float()
                .ok()
                .or_else(|| value.as_int().ok().map(|i| i as f64))?;
            (v.is_finite() && (1.0..=MAX_SPRITE_SIDE).contains(&v)).then(|| v.round() as u32)
        };
        let problem = match key.as_str() {
            "ui" => match value.as_bool() {
                Ok(v) => {
                    ui = v;
                    None
                }
                Err(_) => Some("opts key \"ui\" should be true or false".to_string()),
            },
            "width" | "height" => match side() {
                Some(v) => {
                    *(if key.as_str() == "width" {
                        &mut width
                    } else {
                        &mut height
                    }) = Some(v);
                    None
                }
                None => Some(format!(
                    "opts key \"{key}\" should be a number of pixels from 1 to {MAX_SPRITE_SIDE}"
                )),
            },
            other => Some(format!(
                "opts key \"{other}\" is not one it takes ({})",
                SPRITE_OPTS.join(", ")
            )),
        };
        if let Some(message) = problem {
            if call
                .ctx()
                .opts_warned
                .insert(("capture_to_sprite", key.to_string()))
            {
                tracing::warn!(
                    "capture_to_sprite: {message}; ignored. Warned once for this function and key"
                );
            }
        }
    }
    call.ctx().commands.push(ScriptCommand::CaptureToSprite {
        name,
        ui,
        width,
        height,
    });
    Ok(())
}

pub(crate) fn register(api: &mut ScriptApi) {
    let mut m = api.module("scene");

    m.func(
        "load_scene",
        "Leave this scene for another, by its path, after the frame.",
    )
    .arg("path", Str)
    .run(|call, (path,)| {
        call.ctx().commands.push(ScriptCommand::LoadScene {
            path: path.to_string(),
        });
    });

    m.func(
        "reload_scene",
        "Load this scene again from its file, after the frame.",
    )
    .run(|call, ()| call.ctx().commands.push(ScriptCommand::ReloadScene));

    m.func(
        "quit_game",
        "End the run as closing the window does: saves flushed, exit 0 (on the web, back to the game list).",
    )
    .run(|call, ()| call.ctx().commands.push(ScriptCommand::QuitGame));

    // A picture the player keeps (#2349): the folder is the player's, the
    // name the script's
    m.func(
        "save_screenshot",
        "Save the next frame, HUD in, as a PNG of that name in the player's pictures folder (a download in a browser); on_event then hears screenshot_saved (or screenshot_failed).",
    )
    .arg("name", Str)
    .run(|call, (name,)| save_screenshot(call, &name, None));

    m.func(
        "save_screenshot",
        "Save the next frame as a PNG of that name in the player's pictures folder (a download in a browser); opts: ui (false leaves the HUD and UI documents out), scale (1 to 4: the frame drawn again that many times the window's size; a browser's is the canvas's).",
    )
    .arg("name", Str)
    .arg("opts", MapKind)
    .run(|call, (name, opts)| save_screenshot(call, &name, Some(&opts)));

    // A picture kept on the GPU as a sprite (#2354), the frame after it's
    // asked for: a save slot's thumbnail, a photo mode's last shot
    m.func(
        "capture_to_sprite",
        "Copy the next frame, HUD in, into a sprite of that name, which draw_sprite draws from the frame after; on_event hears sprite_captured (name, width, height), or sprite_capture_failed. A second capture to the name replaces it; it outlasts the scene.",
    )
    .arg("name", Str)
    .run(|call, (name,)| capture_to_sprite(call, &name, None));

    m.func(
        "capture_to_sprite",
        "Copy the next frame into a sprite of that name; opts: width and height in pixels (one alone keeps the frame's shape; the frame's size by default, scaled on the GPU), ui (false leaves the HUD and UI documents out).",
    )
    .arg("name", Str)
    .arg("opts", MapKind)
    .run(|call, (name, opts)| capture_to_sprite(call, &name, Some(&opts)));

    m.func(
        "forget_sprite",
        "Let a sprite's texture go: a captured one is gone, one read from a file is read again when next drawn.",
    )
    .arg("name", Str)
    .run(|call, (name,)| {
        call.ctx().commands.push(ScriptCommand::ForgetSprite {
            name: name.trim().to_string(),
        });
    });

    for (name, old) in [
        ("get_current_scene", None),
        ("current_scene", Some("use get_current_scene")),
    ] {
        m.func(name, "The path of the scene loaded now.")
            .returns(Str, "the path as the host loaded it")
            .deprecated(old)
            .run(|call, ()| call.ctx_ref().current_scene_path.clone());
    }

    m.func(
        "module_enabled",
        "Whether a module an optional feature owns (living, wooze, debug, conducted) can be called in this scene, to ask before calling it.",
    )
    .arg("module", Str)
    .returns(Bool, "true where the module's functions run")
    .run(|call, (module,)| call.ctx_ref().module_enabled(&module));

    m.func(
        "complete_transition",
        "Advance the scene transition to its next phase (the script's fade is done).",
    )
    .run(|call, ()| {
        call.ctx().commands.push(ScriptCommand::FireEvent {
            name: TRANSITION_COMPLETE.to_string(),
            data: toml::Value::Table(toml::map::Map::new()),
        });
    });

    m.func(
        "transition_progress",
        "How far through its current phase a scene transition is.",
    )
    .returns(Num, "0..1 during a transition; -1.0 when none is running")
    .run(|call, ()| call.ctx_ref().transition_progress);

    m.func("is_transitioning", "Whether a scene transition is running.")
        .returns(Bool, "")
        .run(|call, ()| call.ctx_ref().transition_progress >= 0.0);

    m.func(
        "transition_phase",
        "The phase of the scene transition running.",
    )
    .returns(Str, "\"idle\", \"exiting\", \"loading\" or \"entering\"")
    .run(|call, ()| call.ctx_ref().transition_phase.clone());
}
