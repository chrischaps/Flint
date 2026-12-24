//! One host interface for what scripts ask (ADR 0116 decision 4, #697).
//!
//! A script's effect on anything but the world it is lent (a style, a scene change, the camera...) is a [`ScriptCommand`] the call
//! queues. A host drains them ([`crate::ScriptSystem::drain_commands`]) and
//! hands them to [`apply`], which is the one `match` over `ScriptCommand`:
//! each variant becomes a call to its [`ScriptHost`] method. The player and
//! the headless runner (`flint render --scripts`) are both hosts, so they
//! read a command the same way and differ only in what they can do.
//!
//! Every method has a default that reports the command as not supported in
//! this host ([`ScriptHost::unsupported`]), so a host implements what it
//! can do and says so for the rest, rather than dropping it in silence.
//!
//! Adding a command (`crates/flint-script/CLAUDE.md` has the recipe): a
//! variant on `ScriptCommand`, the script function that queues it (in its
//! `api/` module), and a method here with its default, its arm in
//! [`apply`] and its name in [`command_name`], which the compiler insists
//! on. Then each host that can do it
//! overrides the method; a headless capture that can't names it on its
//! presentation-only list (`flint_player::PRESENTATION_ONLY`).

use crate::context::{CameraOverrides, LogLevel, PostProcessOverrides, ScriptCommand};
use flint_core::quality::QualitySettings;
use flint_core::EntityId;
use std::collections::BTreeSet;
use std::sync::Mutex;

/// What can carry out scripts' commands: the player, a headless capture, a
/// test. One method per [`ScriptCommand`] variant, named for the script
/// function that queues it; each default reports it unsupported.
#[allow(unused_variables)]
pub trait ScriptHost {
    /// How this host is named in what it says ("the player", "a headless
    /// capture").
    fn host_name(&self) -> &'static str {
        "this host"
    }

    /// A script asked for `command` (its script function), which this host
    /// doesn't do. The default warns once per command and host name in the
    /// process; a host with its own record (a capture's notes) overrides it.
    fn unsupported(&mut self, command: &'static str) {
        warn_once(self.host_name(), command);
    }

    // ── Events and the log ──
    /// A custom event for scripts' `on_event` (and the engine's own, such as
    /// `transition_complete`).
    fn fire_event(&mut self, name: String, data: toml::Value) {
        self.unsupported("fire_event");
    }
    /// A script's `log`, `log_warn` or `log_error`. Every host can: the
    /// default writes it to the log under the `script` target.
    fn log(&mut self, level: LogLevel, message: String) {
        match level {
            LogLevel::Info => tracing::info!(target: "script", "{}", message),
            LogLevel::Warn => tracing::warn!(target: "script", "{}", message),
            LogLevel::Error => tracing::error!(target: "script", "{}", message),
        }
    }

    // ── Particles ──

    // ── Styles ──
    fn set_entity_style(&mut self, entity: EntityId, style: String) {
        self.unsupported("set_entity_style");
    }
    fn set_style_param(&mut self, entity: EntityId, param: String, value: toml::Value) {
        self.unsupported("set_style_param");
    }
    fn tween_style_param(
        &mut self,
        entity: EntityId,
        param: String,
        target: toml::Value,
        seconds: f64,
        easing: String,
    ) {
        self.unsupported("tween_style_param");
    }
    fn clear_entity_style(&mut self, entity: EntityId) {
        self.unsupported("clear_entity_style");
    }
    fn set_post_style(&mut self, style: String, enabled: bool) {
        self.unsupported("set_post_style");
    }
    fn set_post_style_param(&mut self, style: String, param: String, value: toml::Value) {
        self.unsupported("set_post_style_param");
    }
    fn tween_post_style_param(
        &mut self,
        style: String,
        param: String,
        target: f64,
        seconds: f64,
        easing: String,
    ) {
        self.unsupported("tween_post_style_param");
    }
    fn reset_post_style(&mut self, style: String) {
        self.unsupported("reset_post_style");
    }
    fn reset_style_history(&mut self) {
        self.unsupported("reset_style_history");
    }
    /// `set_water` and `clear_water` (#2317): the scene's water from now on.
    fn set_water(&mut self, water: flint_scene::Water) {
        self.unsupported("set_water");
    }
    /// `set_ambient` (#2317): the hemisphere ambient from now on, linear.
    fn set_ambient(&mut self, sky: [f32; 3], ground: [f32; 3]) {
        self.unsupported("set_ambient");
    }
    fn set_camera_cut_detection(&mut self, enabled: bool) {
        self.unsupported("set_camera_cut_detection");
    }
    /// A pad's low (heavy) and high (light) motors, each 0..1 (#1900).
    fn rumble(&mut self, pad: i64, low: f64, high: f64, seconds: f64) {
        self.unsupported("rumble");
    }
    /// `set_look(name[, seconds])`, or `clear_look([seconds])` with `None`;
    /// `seconds` 0 is a cut, above it a cross-fade (#496).
    fn set_look(&mut self, name: Option<String>, seconds: f64) {
        self.unsupported("set_look");
    }
    /// `prepare_look(name)` (#1121): build the look's styles ahead.
    fn prepare_look(&mut self, name: String) {
        self.unsupported("prepare_look");
    }
    /// `show_debug_view(name, on)` (#1859): a package's view, by the name
    /// the host registered, shown from the frame it is applied or no longer.
    fn show_debug_view(&mut self, view: &'static str, on: bool) {
        self.unsupported("show_debug_view");
    }

    // ── The frame: camera, post-processing, render settings ──
    fn set_camera(&mut self, camera: CameraOverrides) {
        self.unsupported("set_camera_*");
    }
    fn set_post_process(&mut self, post: PostProcessOverrides) {
        self.unsupported("set_post");
    }
    fn set_render_mode(&mut self, mode: Option<(u32, f32)>, params: Option<[f32; 4]>) {
        self.unsupported("set_render_mode");
    }
    fn set_lod_scales(&mut self, lod_scale: Option<f32>, draw_distance_scale: Option<f32>) {
        self.unsupported("set_lod_scale");
    }
    fn set_quality(&mut self, settings: QualitySettings) {
        self.unsupported("set_quality");
    }
    fn set_time_scale(&mut self, scale: f64) {
        self.unsupported("set_time_scale");
    }

    // ── The window ──
    fn set_touch_controls(&mut self, enabled: bool) {
        self.unsupported("set_touch_controls");
    }
    fn tilt_recenter(&mut self) {
        self.unsupported("tilt_recenter");
    }
    fn set_cursor_captured(&mut self, captured: bool) {
        self.unsupported("set_cursor_captured");
    }

    // ── A module an optional feature owns (#698) ──
    /// A command of a module a subsystem owns (`living`, `wooze`, `debug`)
    /// that no subsystem took: the module's subsystem is gone (a command
    /// queued as its scene unloaded) or the host has none.
    fn module_command(&mut self, command: crate::module::ModuleCommand) {
        self.unsupported(command.function());
    }

    // ── Scenes, states, the run ──
    fn load_scene(&mut self, path: String) {
        self.unsupported("load_scene");
    }
    fn reload_scene(&mut self) {
        self.unsupported("reload_scene");
    }
    fn quit_game(&mut self) {
        self.unsupported("quit_game");
    }
    /// `save_screenshot` (#2349): the next frame as the player's picture,
    /// `scale` times the window's size (#2353).
    fn save_screenshot(&mut self, name: String, ui: bool, scale: f32) {
        self.unsupported("save_screenshot");
    }
    /// `capture_to_sprite` (#2354): the next frame as a sprite by `name`.
    fn capture_to_sprite(
        &mut self,
        name: String,
        ui: bool,
        width: Option<u32>,
        height: Option<u32>,
    ) {
        self.unsupported("capture_to_sprite");
    }
    /// `forget_sprite` (#2354): let the sprite `name` go.
    fn forget_sprite(&mut self, name: String) {
        self.unsupported("forget_sprite");
    }
    fn push_state(&mut self, name: String) {
        self.unsupported("push_state");
    }
    fn pop_state(&mut self) {
        self.unsupported("pop_state");
    }
    fn replace_state(&mut self, name: String) {
        self.unsupported("replace_state");
    }
    /// `preload_prefab`: load the models `prefab`'s entities draw (#2347).
    fn preload_prefab(&mut self, name: String, prefab: std::sync::Arc<flint_scene::PrefabFile>) {
        self.unsupported("preload_prefab");
    }
    fn load_chunk(&mut self, path: String, offset_x: f64, offset_y: f64, chunk_id: String) {
        self.unsupported("load_chunk");
    }
    fn unload_chunk(&mut self, chunk_id: String) {
        self.unsupported("unload_chunk");
    }
}

/// Carry out `cmd` on `host`: the one place a `ScriptCommand` is taken
/// apart.
pub fn apply<H: ScriptHost + ?Sized>(host: &mut H, cmd: ScriptCommand) {
    use ScriptCommand as C;
    match cmd {
        C::FireEvent { name, data } => host.fire_event(name, data),
        C::Log { level, message } => host.log(level, message),
        C::SetEntityStyle { entity, style } => host.set_entity_style(entity, style),
        C::SetStyleParam {
            entity,
            param,
            value,
        } => host.set_style_param(entity, param, value),
        C::TweenStyleParam {
            entity,
            param,
            target,
            seconds,
            easing,
        } => host.tween_style_param(entity, param, target, seconds, easing),
        C::ClearEntityStyle { entity } => host.clear_entity_style(entity),
        C::SetPostStyle { style, enabled } => host.set_post_style(style, enabled),
        C::SetPostStyleParam {
            style,
            param,
            value,
        } => host.set_post_style_param(style, param, value),
        C::TweenPostStyleParam {
            style,
            param,
            target,
            seconds,
            easing,
        } => host.tween_post_style_param(style, param, target, seconds, easing),
        C::ResetPostStyle { style } => host.reset_post_style(style),
        C::ResetStyleHistory => host.reset_style_history(),
        C::SetWater { water } => host.set_water(water),
        C::SetAmbient { sky, ground } => host.set_ambient(sky, ground),
        C::SetCameraCutDetection { enabled } => host.set_camera_cut_detection(enabled),
        C::Rumble {
            pad,
            low,
            high,
            seconds,
        } => host.rumble(pad, low, high, seconds),
        C::SetLook { name, seconds } => host.set_look(name, seconds),
        C::PrepareLook { name } => host.prepare_look(name),
        C::ShowDebugView { view, on } => host.show_debug_view(view, on),
        C::SetCamera { camera } => host.set_camera(camera),
        C::SetPostProcess { post } => host.set_post_process(post),
        C::SetRenderMode { mode, params } => host.set_render_mode(mode, params),
        C::SetLodScales {
            lod_scale,
            draw_distance_scale,
        } => host.set_lod_scales(lod_scale, draw_distance_scale),
        C::SetQuality { settings } => host.set_quality(settings),
        C::SetTimeScale { scale } => host.set_time_scale(scale),
        C::SetTouchControls { enabled } => host.set_touch_controls(enabled),
        C::TiltRecenter => host.tilt_recenter(),
        C::SetCursorCaptured { captured } => host.set_cursor_captured(captured),
        C::Module(command) => host.module_command(command),
        C::LoadScene { path } => host.load_scene(path),
        C::ReloadScene => host.reload_scene(),
        C::QuitGame => host.quit_game(),
        C::SaveScreenshot { name, ui, scale } => host.save_screenshot(name, ui, scale),
        C::CaptureToSprite {
            name,
            ui,
            width,
            height,
        } => host.capture_to_sprite(name, ui, width, height),
        C::ForgetSprite { name } => host.forget_sprite(name),
        C::PushState { name } => host.push_state(name),
        C::PopState => host.pop_state(),
        C::ReplaceState { name } => host.replace_state(name),
        C::LoadChunk {
            path,
            offset_x,
            offset_y,
            chunk_id,
        } => host.load_chunk(path, offset_x, offset_y, chunk_id),
        C::UnloadChunk { chunk_id } => host.unload_chunk(chunk_id),
        C::PreloadPrefab { name, prefab } => host.preload_prefab(name, prefab),
    }
}

/// The script function `cmd` is, as its [`ScriptHost`] default names it to
/// [`ScriptHost::unsupported`]; `None` for `log`, which every host does.
///
/// A table, so asking carries nothing out (#1013): a capture's refusal used
/// to find the name by applying a copy of the command to a probe host, whose
/// default `log` then wrote each script line a second time. A test in
/// flint-player (`headless_host_tests::the_name_table_is_what_each_default_reports`)
/// holds every variant's entry to what its default reports.
pub fn command_name(cmd: &ScriptCommand) -> Option<&'static str> {
    use ScriptCommand as C;
    Some(match cmd {
        C::FireEvent { .. } => "fire_event",
        C::Log { .. } => return None,
        C::SetEntityStyle { .. } => "set_entity_style",
        C::SetStyleParam { .. } => "set_style_param",
        C::TweenStyleParam { .. } => "tween_style_param",
        C::ClearEntityStyle { .. } => "clear_entity_style",
        C::SetPostStyle { .. } => "set_post_style",
        C::SetPostStyleParam { .. } => "set_post_style_param",
        C::TweenPostStyleParam { .. } => "tween_post_style_param",
        C::ResetPostStyle { .. } => "reset_post_style",
        C::ResetStyleHistory => "reset_style_history",
        C::SetWater { .. } => "set_water",
        C::SetAmbient { .. } => "set_ambient",
        C::SetCameraCutDetection { .. } => "set_camera_cut_detection",
        C::Rumble { .. } => "rumble",
        C::SetLook { .. } => "set_look",
        C::PrepareLook { .. } => "prepare_look",
        C::ShowDebugView { .. } => "show_debug_view",
        C::SetCamera { .. } => "set_camera_*",
        C::SetPostProcess { .. } => "set_post",
        C::SetRenderMode { .. } => "set_render_mode",
        C::SetLodScales { .. } => "set_lod_scale",
        C::SetQuality { .. } => "set_quality",
        C::SetTimeScale { .. } => "set_time_scale",
        C::SetTouchControls { .. } => "set_touch_controls",
        C::TiltRecenter => "tilt_recenter",
        C::SetCursorCaptured { .. } => "set_cursor_captured",
        C::Module(command) => command.function(),
        C::LoadScene { .. } => "load_scene",
        C::ReloadScene => "reload_scene",
        C::QuitGame => "quit_game",
        C::SaveScreenshot { .. } => "save_screenshot",
        C::CaptureToSprite { .. } => "capture_to_sprite",
        C::ForgetSprite { .. } => "forget_sprite",
        C::PushState { .. } => "push_state",
        C::PopState => "pop_state",
        C::ReplaceState { .. } => "replace_state",
        C::LoadChunk { .. } => "load_chunk",
        C::PreloadPrefab { .. } => "preload_prefab",
        C::UnloadChunk { .. } => "unload_chunk",
    })
}

/// [`apply`] each of `commands`, in order.
pub fn apply_all<H: ScriptHost + ?Sized>(
    host: &mut H,
    commands: impl IntoIterator<Item = ScriptCommand>,
) {
    for cmd in commands {
        apply(host, cmd);
    }
}

/// The (host, command) pairs that have warned, so each warns once.
static WARNED: Mutex<BTreeSet<(&'static str, &'static str)>> = Mutex::new(BTreeSet::new());

fn warn_once(host: &'static str, command: &'static str) {
    let first = crate::lock_or_recover(&WARNED).insert((host, command));
    if first {
        tracing::warn!(
            target: "script",
            "{command}: a script asked for it, and {host} doesn't do it (warned once)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host that does nothing but count what it was asked to do and what
    /// it said it couldn't.
    #[derive(Default)]
    struct Counting {
        events: Vec<String>,
        unsupported: Vec<&'static str>,
    }

    impl ScriptHost for Counting {
        fn unsupported(&mut self, command: &'static str) {
            self.unsupported.push(command);
        }
        fn fire_event(&mut self, name: String, _data: toml::Value) {
            self.events.push(name);
        }
    }

    #[test]
    fn a_command_reaches_its_method_and_the_rest_report_unsupported() {
        let mut host = Counting::default();
        apply_all(
            &mut host,
            [
                ScriptCommand::FireEvent {
                    name: "ding".into(),
                    data: toml::Value::Boolean(true),
                },
                ScriptCommand::QuitGame,
                ScriptCommand::SetTimeScale { scale: 0.5 },
                ScriptCommand::Log {
                    level: LogLevel::Info,
                    message: "logged by the default".into(),
                },
            ],
        );
        assert_eq!(host.events, ["ding"]);
        assert_eq!(host.unsupported, ["quit_game", "set_time_scale"]);
    }

    #[test]
    fn frame_requests_come_out_of_the_same_drain_after_the_queue() {
        use crate::context::ScriptCallContext;
        let mut c = ScriptCallContext::new();
        c.commands.push(ScriptCommand::QuitGame);
        c.requests.camera.fov = Some(50.0);
        c.requests
            .post
            .set("vignette_intensity", &0.3.into())
            .unwrap();
        c.requests.time_scale = Some(0.25);
        c.requests.lod_scale = Some(0.5);
        let cmds = c.take_commands();
        let names: Vec<String> = cmds
            .iter()
            .map(|c| {
                format!("{c:?}")
                    .split([' ', '{'])
                    .next()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(
            names,
            [
                "QuitGame",
                "SetCamera",
                "SetPostProcess",
                "SetTimeScale",
                "SetLodScales"
            ]
        );
        // `get_lod_scale()` reads the scale asked for until the host says
        assert_eq!(c.lod_scale, 0.5);
        // and nothing is asked twice
        assert!(c.take_commands().is_empty());
    }
}
