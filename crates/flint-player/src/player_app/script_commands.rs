//! The player as a script host (`impl ScriptHost for PlayerApp`, #697), and
//! the start of sound and quitting.

use super::PlayerApp;
use super::TransitionPhase;
use flint_core::events::TRANSITION_COMPLETE;
use flint_core::quality::QualitySettings;
use flint_core::Vec3 as FlintVec3;
use flint_script::{CameraOverrides, ScriptHost};

impl PlayerApp {
    /// A script's `quit_game()` (#659): the run ends as closing the window
    /// ends it. Natively the event loop exits after this frame's redraw, and
    /// `exiting` flushes the persistent store, so the code is 0; a run with
    /// `--exit-after` prints its report first, as it would at its time. A
    /// page has no window to close: it lets go of the pointer and full
    /// screen and goes back to its doorway (`web_page::quit`).
    pub(super) fn quit_game(&mut self) {
        if self.outcome.exit_requested {
            return;
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.release_cursor();
            super::web_page::quit();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            tracing::info!(target: "script", "a script asked to quit");
            self.outcome.exit_requested = true;
            if self.capture.exit_after.is_some() {
                self.print_exit_report();
            }
        }
    }

    /// Begin sound, from the user gesture that begins the game (#101). A
    /// browser gives no sound before one, so the web player runs silent
    /// until this is called from its Begin click; on the desktop the device
    /// opened at start and this does nothing new. Loops already in the
    /// scene start, and a subsystem that waited for a device (the scene's
    /// music) starts at the next frame's first stage, in the browser's
    /// worklet like every other sound (#1216). Says whether there is sound.
    pub fn start_audio(&mut self) -> bool {
        let world = &self.core.world;
        flint_package::sound::of_mut(&mut self.core.resources)
            .is_some_and(|sound| sound.start(world))
    }
}

/// The player's part of the script commands (#697): the presentation's
/// (`game_core::for_the_host`), which `game_core::dispatch` hands here.
/// Every other command is the game core's, the same for every host.
impl ScriptHost for PlayerApp {
    fn host_name(&self) -> &'static str {
        "the player"
    }

    // A script's sounds and buses are the audio package's subsystem's
    // (`script_command`, #1619), its commands the package's own (#1705).
    // The one it leaves here is the player's own volume, apart from the
    // game's and saved (#1217, user_audio.rs); `game_core::for_the_host`
    // hands only that module command to the host.
    fn module_command(&mut self, command: flint_script::ModuleCommand) {
        match command.payload::<flint_package::sound::UserVolume>() {
            Some(set) => PlayerApp::set_user_bus_volume(self, &set.bus, set.volume),
            None => self.unsupported(command.function()),
        }
    }

    fn fire_event(&mut self, name: String, data: toml::Value) {
        // The core hands on only a transition's script saying it's done
        // (`game_core::for_the_host`); any other event called here goes on
        // the frame's bus, as the core's dispatcher puts it
        if name != TRANSITION_COMPLETE {
            self.core
                .events
                .push(flint_runtime::GameEvent::Custom { name, data });
            return;
        }
        match &self.transition_phase {
            TransitionPhase::Exiting { target_scene, .. } => {
                let target = target_scene.clone();
                // The script says its cover is drawn (#1125)
                self.transition_phase = TransitionPhase::Loading {
                    target_scene: target,
                    covered: true,
                };
            }
            TransitionPhase::Entering { .. } => {
                self.transition_phase = TransitionPhase::Idle;
                tracing::info!(target: "script", "Transition complete");
            }
            _ => {}
        }
    }

    fn reset_post_style(&mut self, style: String) {
        // The scene's own settings, read only for a reset
        let authored = self.scene_post_config();
        super::game_core::reset_post_style(
            &mut self.core,
            self.scene_renderer.as_mut(),
            &authored,
            &style,
        );
    }

    fn set_camera_cut_detection(&mut self, enabled: bool) {
        self.style.camera_cut.enabled = enabled;
    }

    fn rumble(&mut self, pad: i64, low: f64, high: f64, seconds: f64) {
        // No backend (headless build, a failed `Gilrs::new()`), or a
        // subsystem holds the pads (the rhythm session's capture): nothing
        // to rumble, as with no pad (#748).
        let Some(gilrs) = &mut self.gilrs else {
            return;
        };
        let target = flint_runtime::PadTarget::from_script(pad);
        let request = flint_runtime::RumbleRequest::motors(target, low, high, seconds);
        if let Err(e) = self
            .pad_rumble
            .rumble(gilrs, request, web_time::Instant::now())
        {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| tracing::warn!("rumble: {e} (said once)"));
        }
    }

    fn set_look(&mut self, name: Option<String>, seconds: f64) {
        if let Err(e) = PlayerApp::fade_to_look(self, name.as_deref(), seconds) {
            tracing::warn!("set_look: {e}");
        }
    }

    fn prepare_look(&mut self, name: String) {
        if let Err(e) = PlayerApp::prepare_look(self, &name) {
            tracing::warn!("prepare_look: {e}");
        }
    }

    /// A package's view from a script (#1859): in the run's `ShownViews`,
    /// as `--debug-mode` and the package's panel put it, drawn by
    /// `add_debug_view_lines` when the frame gathers its lines.
    fn show_debug_view(&mut self, view: &'static str, on: bool) {
        tracing::debug!(target: "player", "debug view {view}: {}", if on { "on" } else { "off" });
        self.core
            .resources
            .get_or_insert_with(flint_package::debug_view::ShownViews::default)
            .set(view, on);
    }

    fn set_quality(&mut self, settings: QualitySettings) {
        self.quality.script_request = Some(settings);
    }

    fn load_scene(&mut self, path: String) {
        if self.transition_phase.is_idle() {
            tracing::info!(target: "script", "Starting exit transition → {}", path);
            self.transition_phase = TransitionPhase::Exiting {
                target_scene: path,
                elapsed: 0.0,
            };
        }
    }

    fn reload_scene(&mut self) {
        if self.transition_phase.is_idle() {
            let path = self.core.scene_path.clone();
            tracing::info!(target: "script", "Reloading current scene");
            self.transition_phase = TransitionPhase::Exiting {
                target_scene: path,
                elapsed: 0.0,
            };
        }
    }

    fn quit_game(&mut self) {
        PlayerApp::quit_game(self);
    }

    fn save_screenshot(&mut self, name: String, ui: bool, scale: f32) {
        self.ask_picture(super::pictures::Named::Script(name), ui, scale);
    }

    fn capture_to_sprite(
        &mut self,
        name: String,
        ui: bool,
        width: Option<u32>,
        height: Option<u32>,
    ) {
        self.ask_sprite(super::captured_sprites::SpriteAsk {
            name,
            ui,
            width,
            height,
        });
    }

    fn forget_sprite(&mut self, name: String) {
        self.forget_sprite(&name);
    }

    fn load_chunk(&mut self, path: String, offset_x: f64, offset_y: f64, chunk_id: String) {
        PlayerApp::load_chunk(self, &path, offset_x as f32, offset_y as f32, &chunk_id);
    }

    fn unload_chunk(&mut self, chunk_id: String) {
        PlayerApp::unload_chunk(self, &chunk_id);
    }

    fn preload_prefab(&mut self, name: String, prefab: std::sync::Arc<flint_scene::PrefabFile>) {
        PlayerApp::preload_prefab(self, &name, &prefab);
    }
}

/// Put the camera where a script's `set_camera_*` calls asked (#697), as the
/// player's frame and a headless capture both do: each field asked for, and
/// the roll, which rebuilds the up vector from the view basis each frame it
/// is asked for, about world up or the up a script named (`set_camera_up`:
/// a camera that looks straight up or flies inverted, where world up is no
/// reference). With neither asked the up vector is world up again (the
/// requests last a frame: without the reset a roll would stick after a
/// script stops asking, e.g. hot-reload into a compile error).
pub fn apply_camera_overrides(camera: &mut flint_render::Camera, cam: &CameraOverrides) {
    if let Some(pos) = cam.position {
        camera.position = FlintVec3::new(pos[0], pos[1], pos[2]);
    }
    if let Some(target) = cam.target {
        camera.target = FlintVec3::new(target[0], target[1], target[2]);
    }
    if let Some(fov) = cam.fov {
        camera.fov = fov;
    }
    if let Some(ortho) = cam.orthographic {
        camera.orthographic = ortho;
    }
    if let Some(height) = cam.ortho_height {
        camera.ortho_height = height;
    }
    // The direction the roll is measured from: the up a script named
    // (`set_camera_up`), else the world's. With neither asked the up vector
    // is the world's again.
    let reference = cam
        .up
        .map(|u| FlintVec3::new(u[0], u[1], u[2]).normalized());
    if cam.roll.is_none() && reference.is_none() {
        camera.up = FlintVec3::UP;
        return;
    }
    let roll = cam.roll.unwrap_or(0.0);
    let reference = reference.unwrap_or(FlintVec3::UP);
    let forward = FlintVec3::new(
        camera.target.x - camera.position.x,
        camera.target.y - camera.position.y,
        camera.target.z - camera.position.z,
    )
    .normalized();
    let right = forward.cross(&reference);
    let right_len = (right.dot(&right)).sqrt();
    if right_len > 1e-4 {
        let right = FlintVec3::new(
            right.x / right_len,
            right.y / right_len,
            right.z / right_len,
        );
        let base_up = right.cross(&forward);
        let (sin_r, cos_r) = roll.sin_cos();
        camera.up = FlintVec3::new(
            base_up.x * cos_r + right.x * sin_r,
            base_up.y * cos_r + right.y * sin_r,
            base_up.z * cos_r + right.z * sin_r,
        );
    }
    // Degenerate (looking along the reference up): keep the previous up.
}

/// A script's `rumble()` in the player, with the pads its own (#748).
#[cfg(test)]
mod rumble_tests {
    use super::PlayerApp;
    use flint_ecs::FlintWorld;
    use flint_runtime::pad::Gilrs;
    use flint_script::context::ScriptCommand;

    fn buzz() -> ScriptCommand {
        ScriptCommand::Rumble {
            pad: -1,
            low: 0.7,
            high: 0.4,
            seconds: 0.3,
        }
    }

    #[test]
    fn a_rumble_with_no_backend_or_no_pad_does_nothing() {
        let mut app = PlayerApp::new(
            FlintWorld::new(),
            "rumble_test.scene.toml".into(),
            false,
            None,
            None,
        );
        // Before the window (or in a build without `gamepad`) there's no
        // backend: the command lands and nothing rumbles.
        assert!(app.gilrs.is_none());
        flint_script::host::apply(&mut app, buzz());
        assert_eq!(app.pad_rumble.playing(), 0);

        // A backend with no pad (CI, this machine without a controller).
        app.gilrs = Gilrs::new().ok();
        let no_pad = app
            .gilrs
            .as_ref()
            .is_some_and(|g| g.gamepads().next().is_none());
        flint_script::host::apply(&mut app, buzz());
        if no_pad {
            assert_eq!(app.pad_rumble.playing(), 0);
        }
        app.poll_gamepad_events();
    }
}

/// A script's `set_camera_up` (a cockpit's or a chase camera's own up).
#[cfg(test)]
mod camera_up_tests {
    use super::apply_camera_overrides;
    use flint_core::Vec3 as FlintVec3;
    use flint_script::context::CameraOverrides;

    fn camera_looking(target: [f32; 3]) -> flint_render::Camera {
        let mut camera = flint_render::Camera::default();
        camera.position = FlintVec3::new(0.0, 0.0, 0.0);
        camera.target = FlintVec3::new(target[0], target[1], target[2]);
        camera
    }

    fn close(a: FlintVec3, b: [f32; 3]) -> bool {
        (a.x - b[0]).abs() < 1e-5 && (a.y - b[1]).abs() < 1e-5 && (a.z - b[2]).abs() < 1e-5
    }

    /// Looking straight up, world up is no reference (a roll there kept
    /// whatever up the camera last had); the up a script names is.
    #[test]
    fn a_named_up_holds_the_frame_looking_straight_up() {
        let mut camera = camera_looking([0.0, 10.0, 0.0]);
        let cam = CameraOverrides {
            up: Some([0.0, 0.0, 2.0]),
            ..Default::default()
        };
        apply_camera_overrides(&mut camera, &cam);
        assert!(close(camera.up, [0.0, 0.0, 1.0]), "{:?}", camera.up);
    }

    /// Inverted flight: the top of the frame points at the ground.
    #[test]
    fn a_named_up_may_point_down() {
        let mut camera = camera_looking([0.0, 0.0, -10.0]);
        let cam = CameraOverrides {
            up: Some([0.0, -1.0, 0.0]),
            ..Default::default()
        };
        apply_camera_overrides(&mut camera, &cam);
        assert!(close(camera.up, [0.0, -1.0, 0.0]), "{:?}", camera.up);
    }

    /// A named up that leans along the view is squared to it, and a roll is
    /// measured from it.
    #[test]
    fn a_roll_is_measured_from_the_named_up() {
        let mut camera = camera_looking([0.0, 0.0, -10.0]);
        let leaning = CameraOverrides {
            up: Some([1.0, 0.0, -1.0]),
            ..Default::default()
        };
        apply_camera_overrides(&mut camera, &leaning);
        assert!(close(camera.up, [1.0, 0.0, 0.0]), "{:?}", camera.up);

        // Up is +X, so the frame's right is +Y... no: right is forward
        // cross up, (0, 0, -1) x (1, 0, 0) = (0, -1, 0); a quarter roll
        // turns the top of the frame onto it
        let rolled = CameraOverrides {
            up: Some([1.0, 0.0, 0.0]),
            roll: Some(std::f32::consts::FRAC_PI_2),
            ..Default::default()
        };
        apply_camera_overrides(&mut camera, &rolled);
        assert!(close(camera.up, [0.0, -1.0, 0.0]), "{:?}", camera.up);
    }

    /// With neither asked the camera is level again, and a roll alone is
    /// about world up, as it was before a script could name an up.
    #[test]
    fn no_up_and_no_roll_is_world_up_again() {
        let mut camera = camera_looking([0.0, 0.0, -10.0]);
        camera.up = FlintVec3::new(1.0, 0.0, 0.0);
        apply_camera_overrides(&mut camera, &CameraOverrides::default());
        assert!(close(camera.up, [0.0, 1.0, 0.0]));

        let rolled = CameraOverrides {
            roll: Some(std::f32::consts::FRAC_PI_2),
            ..Default::default()
        };
        apply_camera_overrides(&mut camera, &rolled);
        // Right is forward cross world up, (0, 0, -1) x (0, 1, 0) = (1, 0, 0)
        assert!(close(camera.up, [1.0, 0.0, 0.0]), "{:?}", camera.up);
    }
}
