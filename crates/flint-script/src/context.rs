//! Script execution context and command types
//!
//! ScriptCallContext is the shared state accessed by Rhai API functions during script execution.
//! ScriptCommand represents deferred actions (events, styles, logging, a module's own) collected during a script call,
//! which a [`crate::host::ScriptHost`] carries out.

use crate::ui::UiSystem;
use flint_core::resources::Resources;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_runtime::{GameStateMachine, PersistentStore};
use flint_schema::post_effects::{self, PostValue};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

/// Persistent state for camera follow (survives across frames, reset on scene transition)
pub struct CameraFollowState {
    pub current_x: f32,
    pub current_y: f32,
    pub initialized: bool,
}

impl Default for CameraFollowState {
    fn default() -> Self {
        Self {
            current_x: 0.0,
            current_y: 0.0,
            initialized: false,
        }
    }
}

/// Persistent state for screen shake effect
pub struct ShakeState {
    pub amplitude: f32,
    pub frequency: f32,
    pub decay: f32,
    pub phase: f32,
}

impl Default for ShakeState {
    fn default() -> Self {
        Self {
            amplitude: 0.0,
            frequency: 20.0,
            decay: 6.0,
            phase: 0.0,
        }
    }
}

/// Snapshot of input state for script access (no winit dependency needed)
#[derive(Clone, Default)]
pub struct InputSnapshot {
    pub actions_pressed: HashSet<String>,
    pub actions_just_pressed: HashSet<String>,
    pub actions_just_released: HashSet<String>,
    pub action_values: std::collections::HashMap<String, f64>,
    /// Each `axis2d` action pushed this frame, `(x, y)` (#1820).
    pub action_vec2s: std::collections::HashMap<String, (f64, f64)>,
    /// Any raw key/mouse/gamepad press this frame (unbound keys included)
    pub any_just_pressed: bool,
    /// Device of the most recent deliberate input: "keyboard" | "mouse" |
    /// "gamepad" | "touch" (empty only before the first snapshot).
    pub last_device: String,
    /// True while the host reports at least one gamepad attached.
    pub gamepad_connected: bool,
    /// True while the on-screen touch controls are drawn (#133).
    pub touch_controls_visible: bool,
    /// True on a touch-first device (`pointer: coarse` page, Android) from
    /// the first frame, whatever has been touched so far (#660).
    pub touch_device: bool,
    /// The device has given its tilt (#2404): a phone that allows it, or
    /// a stand-in.
    pub tilt_available: bool,
    /// The tilt, `(roll, pitch)` degrees from its rest (#2404).
    pub tilt: (f64, f64),
    /// Safe-area insets in points: left, top, right, bottom (#660).
    pub safe_area: [f64; 4],
    pub mouse_delta: (f64, f64),
    /// Wheel lines (notches) this frame, (x, y); up and right are positive.
    pub mouse_wheel: (f64, f64),
    /// Mouse buttons currently held (0 left, 1 right, 2 middle)
    pub mouse_buttons_down: Vec<i64>,
    /// Mouse buttons pressed this frame
    pub mouse_buttons_just_pressed: Vec<i64>,
    /// Mouse buttons released this frame (#2188)
    pub mouse_buttons_just_released: Vec<i64>,
    /// Active touches: (id, norm_x, norm_y)
    pub touches: Vec<(i64, f64, f64)>,
    /// Touches that just started this frame: (id, norm_x, norm_y)
    pub touch_just_started: Vec<(i64, f64, f64)>,
    /// Touch IDs that just ended this frame
    pub touch_just_ended: Vec<i64>,
    /// Tap positions detected this frame (norm_x, norm_y)
    pub touch_taps: Vec<(f64, f64)>,
    /// Swipe gestures detected this frame (direction_str, start_norm_x, start_norm_y)
    pub touch_swipes: Vec<(String, f64, f64)>,
    /// What was typed this frame, in order: what a focused `text_input`
    /// takes (#1229).
    pub text_edits: Vec<flint_runtime::TextEdit>,
}

/// Where a scene's music is this frame (#745): what `music_beat()`,
/// `music_bar()` and `music_section()` read. Set by the host's music
/// subsystem before scripts run; [`MusicClock::default`] (nothing playing)
/// with no music, so a script asks the same way in any scene.
#[derive(Clone, Debug, PartialEq)]
pub struct MusicClock {
    /// Whether a suite is playing (its clock is running).
    pub playing: bool,
    /// Beats from the suite's first beat, accumulated across tempo
    /// changes; negative in the count-in before it.
    pub beat: f64,
    /// The bar, counted from 0 at the suite's first beat.
    pub bar: i64,
    /// The section the music is in; "" before the first, or with none.
    pub section: String,
}

impl Default for MusicClock {
    fn default() -> Self {
        Self {
            playing: false,
            beat: -1.0,
            bar: -1,
            section: String::new(),
        }
    }
}

/// Log severity levels
#[derive(Debug, Clone)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

/// Deferred commands produced by scripts, processed by PlayerApp after script update
#[derive(Debug, Clone)]
pub enum ScriptCommand {
    FireEvent {
        name: String,
        data: toml::Value,
    },
    Log {
        level: LogLevel,
        message: String,
    },
    /// Draw an entity (and its descendants) in a per-entity style such as
    /// `ascii` (#269). The player adds the style's component. A live
    /// entity, as in every style command: the id was resolved before queuing.
    SetEntityStyle {
        entity: EntityId,
        style: String,
    },
    /// Change one setting of an entity's style: a parameter (number), an
    /// option (string), `enabled` (bool) or a 3-array such as `tint`.
    SetStyleParam {
        entity: EntityId,
        param: String,
        value: toml::Value,
    },
    /// Ease one setting of an entity's style (a number, `blend` or a
    /// colour) to `target` over `seconds` of game time (#370). The player
    /// writes the field each frame and fires `style_tween_done` at the end;
    /// a new tween of the same setting replaces the old one.
    TweenStyleParam {
        entity: EntityId,
        param: String,
        target: toml::Value,
        seconds: f64,
        /// `linear`, `smooth` (the default), `ease_in`, `ease_out` or
        /// `ease_in_out`
        easing: String,
    },
    /// Take an entity's own style off again.
    ClearEntityStyle {
        entity: EntityId,
    },
    /// Switch a style on or off for the whole frame (#369): its
    /// `[post_process.styles.<name>]` table, any registered style.
    SetPostStyle {
        style: String,
        enabled: bool,
    },
    /// Change one setting of a whole-frame style: a parameter (number), an
    /// option (string), a colour, `enabled`, `blend` (0..1), `order`.
    SetPostStyleParam {
        style: String,
        param: String,
        value: toml::Value,
    },
    /// `tween_post_style_param` (#406): ease a whole-frame style's number
    /// (`reveal`, `blend`, a `reveal_*` key or a parameter) to `target` over
    /// `seconds` of game time. The engine writes it each frame and fires
    /// `post_style_tween_done` at the end; a new tween of the same setting
    /// replaces the old one, a `set_post_style_param` of it stops it.
    TweenPostStyleParam {
        style: String,
        param: String,
        target: f64,
        seconds: f64,
        /// `linear`, `smooth` (the default), `ease_in`, `ease_out` or
        /// `ease_in_out`
        easing: String,
    },
    /// Put a whole-frame style back to what the scene authored.
    ResetPostStyle {
        style: String,
    },
    /// The picture no longer follows on from the last frame (a camera cut,
    /// #343): styles with frame-to-frame state (ASCII's cell history, #277)
    /// draw the next frame as if it were the first.
    ResetStyleHistory,
    /// Turn the player's own camera-cut detection on or off (#343). On by
    /// default: a jump or turn far past the camera's recent motion resets
    /// style history by itself.
    SetCameraCutDetection {
        enabled: bool,
    },
    /// `rumble(pad, strength, seconds)` (#748), or `rumble(pad, low, high,
    /// seconds)` (#1900): a pad's (`pad` negative: every pad) low, heavy
    /// motor at `low` and its high, light one at `high` (each 0..1; the
    /// three-argument form gives both its strength) for `seconds`; 0 on both
    /// or 0 seconds stops it. The host clamps them
    /// (`flint_runtime::RumbleRequest`).
    Rumble {
        pad: i64,
        low: f64,
        high: f64,
        seconds: f64,
    },
    /// Lay a look under the scene's `[post_process]` keys in place of the
    /// one it has (#356): a `styles/<name>.look.toml` or a built-in.
    /// `None` takes the look off (the scene's keys alone). `seconds` above
    /// 0 cross-fades from the look drawn now to the new one (#496);
    /// 0 is a cut.
    SetLook {
        name: Option<String>,
        seconds: f64,
    },
    /// `prepare_look(name)` (#1121): build a look's styles on worker
    /// threads now, so the frame that later sets it pays nothing.
    PrepareLook {
        name: String,
    },
    /// `show_debug_view(name, on)` (#1859): show a package's debug view
    /// (`physics`), or stop: drawn once the host applies it, the same frame
    /// from `on_update`, the next from `on_draw_ui`. The name is one the host
    /// registered ([`ScriptCallContext::debug_views`]), checked at the call.
    ShowDebugView {
        view: &'static str,
        on: bool,
    },
    /// A function of a module an optional feature owns (#698): Living
    /// Props' knobs, the wooze field, the A/B. The subsystem that declared
    /// the module takes it (`crate::module`); the core names none of them.
    Module(crate::module::ModuleCommand),
    LoadScene {
        path: String,
    },
    ReloadScene,
    /// End the run, as closing the window does (#659): natively the player
    /// flushes its saves and exits with code 0; on the web the page lets go
    /// of full screen and the pointer and goes back to its doorway, if any.
    QuitGame,
    /// `save_screenshot(name[, opts])` (#2349): the next frame presented,
    /// as a PNG in the player's pictures folder. `name` passed
    /// `flint_runtime::picture::picture_name` (no `.png`); `ui` false
    /// leaves the HUD and UI documents out; `scale` (1 to 4, #2353) draws
    /// the frame again that many times the window's size, its HUD at that
    /// many pixels a point. The host answers with a `screenshot_saved` or
    /// `screenshot_failed` event.
    SaveScreenshot {
        name: String,
        ui: bool,
        scale: f32,
    },
    /// `capture_to_sprite(name[, opts])` (#2354): the next frame presented,
    /// copied on the GPU into a sprite `draw_sprite(name, ..)` draws from
    /// the frame after. `width` and `height` are opts' (one left out keeps
    /// the frame's shape, both the frame's size); `ui` false copies before
    /// the HUD. The host answers with `sprite_captured` or
    /// `sprite_capture_failed`.
    CaptureToSprite {
        name: String,
        ui: bool,
        width: Option<u32>,
        height: Option<u32>,
    },
    /// `forget_sprite(name)` (#2354): let a sprite's texture go, captured
    /// or read from a file (a file's is read again when next drawn).
    ForgetSprite {
        name: String,
    },
    PushState {
        name: String,
    },
    PopState,
    ReplaceState {
        name: String,
    },
    /// `preload_prefab(name)`: load what the prefab's entities draw (its
    /// models) now, so its first `spawn_prefab` doesn't wait on the disk
    /// (#2347). The template is already read.
    PreloadPrefab {
        name: String,
        prefab: Arc<flint_scene::PrefabFile>,
    },
    LoadChunk {
        path: String,
        offset_x: f64,
        offset_y: f64,
        chunk_id: String,
    },
    UnloadChunk {
        chunk_id: String,
    },
    // What a frame keeps one value of (#697): made from `FrameRequests` when
    // the host drains, after the commands above, one each for those asked.
    /// `set_camera_position`, `_target`, `_fov`, `_orthographic`,
    /// `_ortho_height`, `_roll` and `camera_follow`: the camera this frame.
    /// A field left `None` is the rig's; no roll is level.
    SetCamera {
        camera: CameraOverrides,
    },
    /// `set_post(param, value)` and the deprecated setters it replaced
    /// (`set_vignette`, `set_fog_color`, ...; #853): `[post_process]` keys,
    /// each held, once set, until set again.
    SetPostProcess {
        post: PostProcessOverrides,
    },
    /// `set_render_mode` (mode, mix: shown only the frames it is called)
    /// and `set_render_mode_params` (held).
    SetRenderMode {
        mode: Option<(u32, f32)>,
        params: Option<[f32; 4]>,
    },
    /// `set_time_scale`, clamped to 0.05..4, from the next frame.
    SetTimeScale {
        scale: f64,
    },
    /// `set_touch_controls` (#134).
    SetTouchControls {
        enabled: bool,
    },
    /// `tilt_recenter` (#2404).
    TiltRecenter,
    /// `set_lod_scale` / `set_draw_distance_scale` (#56).
    SetLodScales {
        lod_scale: Option<f32>,
        draw_distance_scale: Option<f32>,
    },
    /// `set_cursor_captured`.
    SetCursorCaptured {
        captured: bool,
    },
    /// `set_quality`: the whole settings, the call's keys merged in
    /// (FlintKart#55).
    SetQuality {
        settings: flint_core::quality::QualitySettings,
    },
    /// `set_water(map)` and `clear_water()` (#2317): the water the scene
    /// is under from now on, every key filled in; `clear_water` is the
    /// default, none.
    SetWater {
        water: flint_scene::Water,
    },
    /// `set_ambient(sky, ground)` (#2317): the hemisphere ambient from now
    /// on, linear.
    SetAmbient {
        sky: [f32; 3],
        ground: [f32; 3],
    },
}

/// The scene's water and ambient as scripts see them (#2317): what its
/// `[environment]` says, then each `set_water`, `clear_water` and
/// `set_ambient` as it is called, so `get_water` and `get_ambient` read
/// back the last. The host sets it at each scene's entry
/// (`ScriptSystem::set_scene_environment`); the renderer is handed the
/// same through the commands.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SceneEnvironment {
    /// The water the scene is under; the default is none.
    pub water: flint_scene::Water,
    /// The hemisphere ambient `(sky, ground)` set; `None` is the
    /// renderer's own ([`flint_scene::DEFAULT_AMBIENT_SKY`] and
    /// `_GROUND`).
    pub ambient: Option<([f32; 3], [f32; 3])>,
}

impl SceneEnvironment {
    /// What a scene's `[environment]` says of both (none: no water, the
    /// renderer's ambient).
    pub fn of(env: Option<&flint_scene::EnvironmentDef>) -> Self {
        env.map(|env| Self {
            water: env.water(),
            ambient: env.ambient(),
        })
        .unwrap_or_default()
    }

    /// The ambient the scene is lit by: the one set, else the defaults.
    pub fn ambient_lit(&self) -> ([f32; 3], [f32; 3]) {
        self.ambient.unwrap_or((
            flint_scene::DEFAULT_AMBIENT_SKY,
            flint_scene::DEFAULT_AMBIENT_GROUND,
        ))
    }
}

/// The `[post_process]` values scripts set (`set_post`, #853): each key
/// only if it was set since the last drain, the last value a key was given
/// winning. Every key is a [`post_effects`] parameter and every value its
/// kind, checked when set, so a host writes them over its config with
/// `config.param_mut(key)` and [`PostParamMut::put`].
///
/// [`PostParamMut::put`]: flint_schema::post_effects::PostParamMut::put
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PostProcessOverrides {
    values: std::collections::BTreeMap<&'static str, PostValue>,
}

impl PostProcessOverrides {
    /// Set `key` to `value`, refused with why when `key` is no
    /// `[post_process]` key (the message lists them) or `value` is not its
    /// kind ("`fog_color` is three numbers: [r, g, b], not 0.5").
    pub fn set(&mut self, key: &str, value: &toml::Value) -> Result<(), String> {
        let param = post_effects::param(key).ok_or_else(|| post_effects::unknown_key(key))?;
        let value = param
            .value_of(value)
            .map_err(|why| format!("`{key}` {why}, not {value}"))?;
        self.values.insert(param.key, value);
        Ok(())
    }

    /// Set `key` to `value`, which the caller knows is the key's kind (a
    /// deprecated setter's body). Panics on a key that is no parameter or a
    /// value of another kind: a mistake in the engine, not a script's.
    pub fn put(&mut self, key: &'static str, value: PostValue) {
        let param = post_effects::param(key).unwrap_or_else(|| panic!("no post key {key}"));
        assert_eq!(
            std::mem::discriminant(&param.default),
            std::mem::discriminant(&value),
            "{key} is a {}",
            param.kind.name()
        );
        self.values.insert(param.key, value);
    }

    /// A number key's value, when it was set.
    pub fn f32(&self, key: &str) -> Option<f32> {
        match self.values.get(key)? {
            PostValue::F32(v) => Some(*v),
            _ => None,
        }
    }

    /// Set or clear a number key (the rhythm ladder's merge writes over
    /// what scripts asked of `radial_blur` and two more).
    pub fn set_f32(&mut self, key: &'static str, value: Option<f32>) {
        match value {
            Some(v) => self.put(key, PostValue::F32(v)),
            None => {
                self.values.remove(key);
            }
        }
    }

    /// The value `key` was set to.
    pub fn get(&self, key: &str) -> Option<PostValue> {
        self.values.get(key).copied()
    }

    /// Nothing set.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Each key set and its value, in key order.
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, PostValue)> + '_ {
        self.values.iter().map(|(k, v)| (*k, *v))
    }

    /// Lay `later` over these: what it sets wins, what it leaves stays.
    pub fn merge(&mut self, later: PostProcessOverrides) {
        self.values.extend(later.values);
    }
}

/// The camera overrides scripts set: each `Some` only if its
/// `set_camera_*` was called since the last drain.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CameraOverrides {
    pub position: Option<[f32; 3]>,
    pub target: Option<[f32; 3]>,
    pub fov: Option<f32>,
    pub orthographic: Option<bool>,
    pub ortho_height: Option<f32>,
    /// Roll about the view axis, radians. `None` means "no roll this frame" —
    /// the host resets the camera up vector to world up.
    pub roll: Option<f32>,
    /// The way the top of the frame points, a world direction
    /// (`set_camera_up`): a camera that may look straight up or fly upside
    /// down. It replaces world up as what `roll` is measured from. `None`
    /// is world up.
    pub up: Option<[f32; 3]>,
}

impl CameraOverrides {
    /// Lay `later` over these: what it sets wins, what it leaves stays.
    pub fn merge(&mut self, later: CameraOverrides) {
        self.position = later.position.or(self.position);
        self.target = later.target.or(self.target);
        self.fov = later.fov.or(self.fov);
        self.orthographic = later.orthographic.or(self.orthographic);
        self.ortho_height = later.ortho_height.or(self.ortho_height);
        self.roll = later.roll.or(self.roll);
        self.up = later.up.or(self.up);
    }
}

/// What scripts asked of this frame that the frame keeps one value of: the
/// last call wins, and some are read back before the host has them
/// (`apply_camera_shake` shakes the camera asked for, `get_lod_scale()` says
/// the scale asked for). [`ScriptCallContext::take_commands`] turns them
/// into commands.
#[derive(Debug, Clone, Default)]
pub struct FrameRequests {
    pub camera: CameraOverrides,
    pub post: PostProcessOverrides,
    /// Shown only the frames a script asks for it (a reality tear).
    pub render_mode: Option<(u32, f32)>,
    pub mode_params: Option<[f32; 4]>,
    pub time_scale: Option<f64>,
    pub cursor_captured: Option<bool>,
    pub touch_controls: Option<bool>,
    /// `tilt_recenter()` (#2404): the device as held is its rest.
    pub tilt_recenter: bool,
    pub lod_scale: Option<f32>,
    pub draw_distance_scale: Option<f32>,
    /// A `set_quality` call changed `ScriptCallContext::quality`.
    pub quality: bool,
}

/// What scripts said of who the game is played as (`set_player`,
/// `set_mouse_look`; #1667), for the host's `PlayerView`. Not one of
/// [`FrameRequests`], which wait for the frame's drain: the cursor and the
/// controls line at a scene's entry read the view before its first frame,
/// so a host takes this as soon as a batch of calls is done
/// ([`crate::ScriptSystem::take_player_request`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlayerRequest {
    /// The player asked for: `Some(None)` is `set_player(())`, no player.
    pub player: Option<Option<EntityId>>,
    /// Whether the player looks with the mouse.
    pub mouse_look: Option<bool>,
}

/// Host-installed text measurement: `(text, size, font family, letter spacing)`
/// → `(width, height)` in logical points.
pub type TextMeasurer = Arc<dyn Fn(&str, f32, Option<&str>, f32) -> (f32, f32) + Send + Sync>;

/// 2D draw command issued by scripts each frame (immediate mode)
#[derive(Debug, Clone)]
pub enum DrawCommand {
    Text {
        x: f32,
        y: f32,
        text: String,
        size: f32,
        color: [f32; 4],
        layer: i32,
        /// 0 = left (default), 1 = center, 2 = right
        align: u8,
        /// Optional stroke (outline): colour + width in points. Up to 2 pt it's
        /// the text at eight offsets; wider, a round band (#626)
        stroke: Option<([f32; 4], f32)>,
        /// Font family name (a file stem or manifest alias under `<project>/fonts/`);
        /// `None` or an unknown name falls back to the default proportional font.
        font: Option<String>,
        /// Extra spacing between glyphs, in logical points (0 = font default).
        letter_spacing: f32,
        /// Optional drop shadow: (colour, dx, dy) drawn once beneath the text.
        shadow: Option<([f32; 4], f32, f32)>,
        /// Optional glow: colour + reach in points, a blur of the text and
        /// its stroke drawn beneath them (#626).
        glow: Option<([f32; 4], f32)>,
    },
    RectFilled {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [f32; 4],
        rounding: f32,
        layer: i32,
    },
    RectOutline {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [f32; 4],
        thickness: f32,
        rounding: f32,
        /// `[on, off]` in points when the stroke is dashed (#2192), else solid.
        dash: Option<[f32; 2]>,
        layer: i32,
    },
    /// Filled rectangle with per-corner rounding `[tl, tr, br, bl]`.
    RectRounded4 {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [f32; 4],
        rounding: [f32; 4],
        layer: i32,
    },
    /// Two-colour linear gradient fill: `color_a` → `color_b`, top→bottom
    /// when `vertical`, left→right otherwise.
    RectGradient {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color_a: [f32; 4],
        color_b: [f32; 4],
        vertical: bool,
        layer: i32,
    },
    /// Annular sector. Degrees from 12 o'clock, clockwise; `r_inner` may be 0.
    Ring {
        cx: f32,
        cy: f32,
        r_inner: f32,
        r_outer: f32,
        start_deg: f32,
        end_deg: f32,
        color: [f32; 4],
        layer: i32,
    },
    /// Convex filled polygon.
    Polygon {
        points: Vec<[f32; 2]>,
        color: [f32; 4],
        layer: i32,
    },
    /// Polyline, optionally closed.
    PolygonOutline {
        points: Vec<[f32; 2]>,
        color: [f32; 4],
        thickness: f32,
        closed: bool,
        /// `[on, off]` in points when the stroke is dashed (#2192), else solid.
        dash: Option<[f32; 2]>,
        layer: i32,
    },
    CircleFilled {
        x: f32,
        y: f32,
        radius: f32,
        color: [f32; 4],
        layer: i32,
    },
    CircleOutline {
        x: f32,
        y: f32,
        radius: f32,
        color: [f32; 4],
        thickness: f32,
        /// `[on, off]` in points when the stroke is dashed (#2192), else solid.
        dash: Option<[f32; 2]>,
        layer: i32,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        color: [f32; 4],
        thickness: f32,
        /// `[on, off]` in points when the stroke is dashed (#2192), else solid.
        dash: Option<[f32; 2]>,
        layer: i32,
    },
    Sprite {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        name: String,
        uv: [f32; 4],
        tint: [f32; 4],
        layer: i32,
    },
}

impl DrawCommand {
    pub fn layer(&self) -> i32 {
        match self {
            DrawCommand::Text { layer, .. } => *layer,
            DrawCommand::RectFilled { layer, .. } => *layer,
            DrawCommand::RectOutline { layer, .. } => *layer,
            DrawCommand::RectRounded4 { layer, .. } => *layer,
            DrawCommand::RectGradient { layer, .. } => *layer,
            DrawCommand::Ring { layer, .. } => *layer,
            DrawCommand::Polygon { layer, .. } => *layer,
            DrawCommand::PolygonOutline { layer, .. } => *layer,
            DrawCommand::CircleFilled { layer, .. } => *layer,
            DrawCommand::CircleOutline { layer, .. } => *layer,
            DrawCommand::Line { layer, .. } => *layer,
            DrawCommand::Sprite { layer, .. } => *layer,
        }
    }
}

/// A recorded draw command plus the clip rect (`[x, y, w, h]`, logical
/// points) that was active when it was issued — `None` = unclipped. The
/// clip is stamped per item so layer sorting stays a plain stable sort.
/// `over_ui` is stamped the same way: true when the item was issued inside
/// `push_over_ui` / `pop_over_ui`, and it then draws above the game's egui
/// (ADR 0085).
#[derive(Debug, Clone)]
pub struct DrawItem {
    pub cmd: DrawCommand,
    pub clip: Option<[f32; 4]>,
    pub over_ui: bool,
}

impl DrawItem {
    pub fn unclipped(cmd: DrawCommand) -> Self {
        Self {
            cmd,
            clip: None,
            over_ui: false,
        }
    }

    pub fn layer(&self) -> i32 {
        self.cmd.layer()
    }
}

/// Shared context set before each script call and read by registered Rhai functions.
///
/// Safety: the `world` pointer is only valid during the scope of `call_update` /
/// `process_events`. It is set to null immediately after each call batch.
pub struct ScriptCallContext {
    /// Raw pointer to the FlintWorld — valid only during call scope
    pub world: *mut FlintWorld,
    /// Raw pointer to the run's resources (ADR 0138 decision 3, #1617) —
    /// valid only during call scope. A package's module reads its state
    /// here by type (physics' `PhysicsSystem`), through `Call::resource`.
    pub resources: *const Resources,
    /// Who the game is played as (`flint_runtime::PlayerView::player`,
    /// ADR 0138): what `on_interact` and `find_nearest_interactable`
    /// measure from. The host sets it each frame (#1614), and a script's
    /// `set_player` as it is called, so the rest of the batch reads it
    /// (#1667).
    pub player: Option<EntityId>,
    /// What scripts said of the player since the host last took it
    pub player_request: PlayerRequest,
    /// Camera position and direction for weapon aiming
    pub camera_position: [f32; 3],
    pub camera_direction: [f32; 3],
    /// View-projection of the camera the last frame was rendered with
    /// (column-major, wgpu clip space). Backs `draw_line_3d` / `world_to_screen`.
    pub camera_view_proj: [[f32; 4]; 4],
    /// Entity currently being scripted
    pub current_entity: EntityId,
    /// Its script's file and entity name, for what it prints (#703)
    pub speaker: Arc<crate::engine::output::Speaker>,
    /// Accumulated commands to be drained after all scripts run
    pub commands: Vec<ScriptCommand>,
    /// Accumulated 2D draw commands for the current frame, each stamped
    /// with the clip rect active when it was issued
    pub draw_commands: Vec<DrawItem>,
    /// Depth-tested world lines queued this frame (`draw_world_line`,
    /// ADR 0083). The host hands them to the renderer.
    pub world_lines: Vec<flint_core::world_line::WorldLine>,
    /// Depth-tested world text queued this frame (`draw_world_text`,
    /// ADR 0104). The host lays it out and draws it before the HUD.
    pub world_texts: Vec<flint_core::world_text::WorldText>,
    /// The screen field scripts filled this frame (`field_disc`,
    /// `field_ring`, `field_cone`; #859). The host hands it to the
    /// renderer, where a style with `blend_source = "field"` follows it.
    pub style_field: flint_core::style_field::StyleField,
    /// Whether a frame asking for more field shapes than the field holds
    /// has been said (once a run).
    pub style_field_warned: bool,
    /// `push_clip` / `pop_clip` stack; each entry is already intersected
    /// with its parent. Cleared when the frame's draw commands are drained.
    pub clip_stack: Vec<[f32; 4]>,
    /// `push_over_ui` / `pop_over_ui` depth; above zero, draw items are
    /// stamped `over_ui`. Reset with the clip stack each frame.
    pub over_ui_depth: u32,
    /// Mouse cursor in logical points (same space as `screen_width`);
    /// written by the host each frame alongside the screen size.
    pub mouse_pos_logical: (f32, f32),
    /// Input snapshot for this frame
    pub input: InputSnapshot,
    /// Frame delta time
    pub delta_time: f64,
    /// Total elapsed game time
    pub total_time: f64,
    /// Screen dimensions in pixels (set before scripts run)
    pub screen_width: f32,
    pub screen_height: f32,
    /// What scripts asked of the frame since the host last drained: the
    /// camera, post-processing and the other one-value-a-frame settings
    /// (#697). The host gets them as commands, from the same drain as the
    /// rest ([`Self::take_commands`]).
    pub requests: FrameRequests,
    /// The renderer's scales now, for `get_lod_scale()` and
    /// `get_draw_distance_scale()`. The host sets them each frame.
    pub lod_scale: f32,
    pub draw_distance_scale: f32,
    /// The quality settings as scripts see them (FlintKart#55): what the
    /// host applied, with any `set_quality` this frame merged in.
    pub quality: flint_core::quality::QualitySettings,
    /// What the GPU is, for `gpu_info()`. The host sets it once.
    pub gpu_info: flint_core::quality::GpuInfo,
    /// The look the scene draws with now, for `get_look()` (#497): the one
    /// it names, or the one a script or F4 chose since; `""` for none. The
    /// host sets it whenever it changes and once a frame.
    pub look: String,
    /// Every look the scene can see, by name, for `list_looks()` (#497).
    /// The host sets it at each scene's entry.
    pub looks: Vec<String>,
    /// Whether the cursor is captured now, for `is_cursor_captured()`
    /// (ADR 0110). The host sets it each frame.
    pub cursor_captured: bool,
    /// Raw pointer to the GameStateMachine — valid only during call scope
    pub state_machine: *mut GameStateMachine,
    /// Raw pointer to the PersistentStore — valid only during call scope
    pub persistent_store: *mut PersistentStore,
    /// Transition progress (0.0-1.0 during transitions, -1.0 when idle)
    pub transition_progress: f64,
    /// Current transition phase name ("idle", "exiting", "entering")
    pub transition_phase: String,
    /// Path of the currently loaded scene
    pub current_scene_path: String,
    /// The project the current scene belongs to (ADR 0114), handed in with
    /// the scene path (`ScriptSystem::set_current_scene`). `None` until a
    /// host says: then it is found from the scene path when asked for.
    pub project: Option<flint_core::project::Project>,
    /// Data-driven UI system
    pub ui_system: UiSystem,
    /// Parsed data files (TOML or JSON) as the script values `load_data`
    /// hands back, keyed by resolved path
    pub data_cache: std::collections::HashMap<String, rhai::Dynamic>,
    /// The schemas the scene was loaded with: `spawn_prefab` lays each
    /// archetype's and component's defaults from them, as the load did
    /// (#2347). The host hands them over at each scene's entry
    /// (`ScriptSystem::set_schemas`); with none, a prefab gets only what
    /// its file writes.
    pub schemas: Option<Arc<flint_schema::SchemaRegistry>>,
    /// The prefab templates scripts read this scene, and the instance
    /// names handed out (#2347). Cleared with the scene.
    pub prefabs: crate::prefabs::Prefabs,
    /// The game's ground, for `screen_to_heightfield` and `ground_height`
    /// (ADR 0095). Set through `Projector::set_ground`; survives `clear()`.
    pub ground: Option<Arc<flint_geometry::ground::GroundField>>,
    /// The meshes drawn as ray targets, where the last frame drew them, for
    /// `raycast_meshes` and `screen_to_mesh` (ADR 0105). Set by the host
    /// after each render update (`ScriptSystem::set_ray_scene`).
    pub ray_scene: Arc<flint_geometry::ray_mesh::RayScene>,
    /// What `get_entity_style` and `get_style_param` ask (#372). Set by the
    /// host, which can see the renderer's style registry; survives `clear()`.
    pub style_reader: Option<Arc<dyn crate::style_reader::StyleReader>>,
    /// Real text measurement, installed by the host once a text backend
    /// exists: `(text, size, font family, letter spacing) -> (width, height)`
    /// in logical points. `measure_text` falls back to a glyph-count
    /// estimate when this is `None`.
    pub text_measurer: Option<TextMeasurer>,
    /// Persistent camera follow state (survives across frames)
    pub camera_follow: CameraFollowState,
    /// Persistent screen shake state
    pub shake: ShakeState,
    /// The 3D camera rig's shake, hand-held camera and shot lists (#1158),
    /// laid over the camera asked for when the requests are taken
    pub camera_rig: crate::rig::CameraRig,
    /// Set of currently loaded chunk IDs (synced from PlayerApp before scripts run)
    pub loaded_chunk_ids: HashSet<String>,
    /// The modules an optional feature owns that may run now (#698): what
    /// the host's subsystems for the scene are (`living`, `conducted`...).
    /// A gated module's function checks it before it runs.
    pub enabled_modules: Vec<&'static str>,
    /// What the host hands those modules' functions (a rhythm session's
    /// snapshot), one value of each type.
    pub module_state: crate::module::ModuleState,
    /// The packages' debug views this run has (#1859), as the host hands
    /// them over (`ScriptSystem::set_debug_views`): what `show_debug_view`
    /// takes and its error lists. Empty, no name is a view.
    pub debug_views: Vec<flint_core::debug_view::ViewName>,
    /// Where the scene's music is this frame (#745); nothing playing when
    /// the scene has none.
    pub music: MusicClock,
    /// The latest expression state from outside the process (Flint#518):
    /// a timeline or a localhost socket, as the host feeds it. Empty until
    /// the first one arrives. `expression()` reads it; it outlives scene
    /// changes, since it describes the world outside the game, not the scene.
    pub expression: rhai::Map,
    /// The (script, function) pairs that have already warned about a setter
    /// given an entity that isn't there (#635), so each warns once.
    pub bad_target_warned: HashSet<(String, &'static str)>,
    /// The (function, key) pairs whose opts map has already warned about a
    /// key it doesn't take or a value of the wrong shape (#702).
    pub opts_warned: HashSet<(&'static str, String)>,
    /// What `test_assert`, `test_fail`, `test_pass` and `test_log` said
    /// (#714), for the whole run: a scene change keeps it.
    pub test: crate::testing::TestRecord,
    /// The scene's water and ambient as scripts last left them (#2317),
    /// for `get_water` and `get_ambient`.
    pub environment: SceneEnvironment,
}

// SAFETY: ScriptCallContext is only accessed from the main thread within
// controlled call scopes. The world pointer is valid only during those scopes.
unsafe impl Send for ScriptCallContext {}
unsafe impl Sync for ScriptCallContext {}

impl Default for ScriptCallContext {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptCallContext {
    /// The directory a script's path "from the project root" (`load_ui`,
    /// `load_data`) is read under: the current scene's project's root
    /// (`Project::root_for`, ADR 0114). TEMPORARY, for one release: when
    /// `rel` is only where the root used to be guessed, that place, with a
    /// warning (`Project::root_holding`). With no scene yet, the working
    /// directory.
    pub fn project_root_holding(&self, what: &str, rel: &str) -> std::path::PathBuf {
        use std::path::{Path, PathBuf};
        if self.current_scene_path.is_empty() {
            return PathBuf::from(".");
        }
        let scene = Path::new(&self.current_scene_path);
        let scene_dir = scene
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        match &self.project {
            Some(project) => project.root_holding(what, rel, scene_dir),
            None => {
                flint_core::project::Project::for_scene(scene).root_holding(what, rel, scene_dir)
            }
        }
    }

    pub fn new() -> Self {
        Self {
            world: std::ptr::null_mut(),
            resources: std::ptr::null(),
            player: None,
            camera_position: [0.0; 3],
            camera_view_proj: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            camera_direction: [0.0, 0.0, 1.0],
            current_entity: EntityId::from_raw(0),
            speaker: crate::engine::output::Speaker::nobody(),
            commands: Vec::new(),
            draw_commands: Vec::new(),
            world_lines: Vec::new(),
            style_field: Default::default(),
            style_field_warned: false,
            world_texts: Vec::new(),
            clip_stack: Vec::new(),
            over_ui_depth: 0,
            mouse_pos_logical: (0.0, 0.0),
            input: InputSnapshot::default(),
            delta_time: 0.0,
            total_time: 0.0,
            screen_width: 1280.0,
            screen_height: 720.0,
            player_request: PlayerRequest::default(),
            requests: FrameRequests::default(),
            lod_scale: 1.0,
            draw_distance_scale: 1.0,
            quality: Default::default(),
            gpu_info: Default::default(),
            look: String::new(),
            looks: Vec::new(),
            cursor_captured: false,
            state_machine: std::ptr::null_mut(),
            persistent_store: std::ptr::null_mut(),
            transition_progress: -1.0,
            transition_phase: String::from("idle"),
            current_scene_path: String::new(),
            project: None,
            ui_system: UiSystem::new(),
            data_cache: std::collections::HashMap::new(),
            schemas: None,
            prefabs: Default::default(),
            ground: None,
            ray_scene: Arc::default(),
            style_reader: None,
            text_measurer: None,
            camera_follow: CameraFollowState::default(),
            shake: ShakeState::default(),
            camera_rig: crate::rig::CameraRig::default(),
            loaded_chunk_ids: HashSet::new(),
            enabled_modules: Vec::new(),
            module_state: Default::default(),
            debug_views: Vec::new(),
            music: MusicClock::default(),
            expression: rhai::Map::new(),
            bad_target_warned: HashSet::new(),
            opts_warned: HashSet::new(),
            test: Default::default(),
            environment: SceneEnvironment::default(),
        }
    }

    /// Whether the host has enabled `module`, one an optional feature owns
    /// (#698).
    pub fn module_enabled(&self, module: &str) -> bool {
        self.enabled_modules.contains(&module)
    }

    /// The entity a setter named in a script was given, or `None` when there
    /// is no such entity: `-1` from a `get_entity` that found nothing, or an
    /// id that was despawned (#635). The first time each script gives `func`
    /// such an id it warns, naming the script and the function, so a setter
    /// that would do nothing says so once instead of failing in silence.
    pub fn setter_target(&mut self, func: &'static str, id: i64) -> Option<EntityId> {
        self.entity_target(func, id, None)
    }

    /// [`Self::setter_target`] for every function the declared API builds
    /// (ADR 0116): an `Entity` argument resolves through here, `line` being
    /// where the script called it, when Rhai says.
    pub fn entity_target(
        &mut self,
        func: &'static str,
        id: i64,
        line: Option<usize>,
    ) -> Option<EntityId> {
        let world = self.try_world()?;
        let eid = EntityId::from_raw(id.max(0) as u64);
        if id >= 0 && world.contains(eid) {
            return Some(eid);
        }
        let caller = self.current_entity;
        let script = world
            .view(caller, flint_core::components::SCRIPT)
            .opt_str("source")
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| world.get_name(caller).map(|n| format!("entity '{n}'")))
            .unwrap_or_else(|| "a script".to_string());
        if self.bad_target_warned.insert((script.clone(), func)) {
            let why = if id < 0 {
                "(-1 is what get_entity returns for a name it can't find)"
            } else {
                "(no entity has that id; was it despawned?)"
            };
            let at = line.map(|l| format!(" line {l}:")).unwrap_or_default();
            tracing::warn!(
                "{script}:{at} {func}({id}, ...) did nothing: there is no entity {id} {why}. \
                 Warned once for this script and function"
            );
        }
        None
    }

    /// The world scripts are running against, or `None` outside a call
    /// scope (a script's top level runs once at load with no world).
    ///
    /// The one safe way to it (ADR 0116): the host sets `world` for the
    /// scope of a call batch (`WorldScope`) and nulls it after, and the
    /// borrow handed out here is tied to this context, which the registered
    /// function holds locked for the length of its call.
    pub fn try_world(&self) -> Option<&FlintWorld> {
        // SAFETY: non-null only inside a host's call scope, where it points
        // at the world the host lent for that scope and is not touching
        (!self.world.is_null()).then(|| unsafe { &*self.world })
    }

    /// [`Self::try_world`], mutably. Taking `&mut self` means a function
    /// holds at most one `&mut FlintWorld` at a time.
    pub fn try_world_mut(&mut self) -> Option<&mut FlintWorld> {
        // SAFETY: as `try_world`; the `&mut self` borrow keeps it unique
        (!self.world.is_null()).then(|| unsafe { &mut *self.world })
    }

    /// The run's resources, when the host has lent them for this scope.
    pub fn try_resources(&self) -> Option<&Resources> {
        // SAFETY: as `try_world`
        (!self.resources.is_null()).then(|| unsafe { &*self.resources })
    }

    /// The run's resource of type `T`, when the host has lent the
    /// resources and holds one (physics' state in a run with physics).
    pub fn try_resource<T: std::any::Any>(&self) -> Option<&T> {
        self.try_resources()?.get::<T>()
    }

    /// Record a draw command, stamping the clip rect currently on the stack
    /// and whether it was issued over the UI.
    pub fn push_draw(&mut self, cmd: DrawCommand) {
        let clip = self.clip_stack.last().copied();
        let over_ui = self.over_ui_depth > 0;
        self.draw_commands.push(DrawItem { cmd, clip, over_ui });
    }

    /// Push a clip rect (intersected with the enclosing one, if any).
    pub fn push_clip(&mut self, rect: [f32; 4]) {
        let rect = match self.clip_stack.last() {
            Some(parent) => crate::draw2d::intersect_rect(*parent, rect),
            None => rect,
        };
        self.clip_stack.push(rect);
    }

    /// Pop the innermost clip rect; an unbalanced pop is ignored.
    pub fn pop_clip(&mut self) {
        self.clip_stack.pop();
    }

    /// Start drawing over the game's egui. Pushes nest; each needs a pop.
    pub fn push_over_ui(&mut self) {
        self.over_ui_depth = self.over_ui_depth.saturating_add(1);
    }

    /// End the innermost `push_over_ui`; an unbalanced pop is ignored.
    pub fn pop_over_ui(&mut self) {
        self.over_ui_depth = self.over_ui_depth.saturating_sub(1);
    }

    /// Take this frame's draw items and reset the clip and over-UI stacks.
    pub fn take_draw_items(&mut self) -> Vec<DrawItem> {
        self.clip_stack.clear();
        self.over_ui_depth = 0;
        std::mem::take(&mut self.draw_commands)
    }

    /// Take what scripts asked of the host since the last call: the queued
    /// commands in the order they were made, then this frame's requests
    /// (camera, post-processing, time scale...), one command each, for
    /// those asked for. A distance scale asked for reads back from here on
    /// (`get_lod_scale()`) until the host says what it applied. A camera
    /// asked for takes the rig's shake and hand-held jitter here, after
    /// every script's own position and target (#1158).
    pub fn take_commands(&mut self) -> Vec<ScriptCommand> {
        let mut out = std::mem::take(&mut self.commands);
        let mut r = std::mem::take(&mut self.requests);
        self.camera_rig.shake_requested(
            self.total_time,
            &mut r.camera,
            self.camera_position,
            self.camera_direction,
        );
        if r.camera != CameraOverrides::default() {
            out.push(ScriptCommand::SetCamera { camera: r.camera });
        }
        if !r.post.is_empty() {
            out.push(ScriptCommand::SetPostProcess { post: r.post });
        }
        if r.render_mode.is_some() || r.mode_params.is_some() {
            out.push(ScriptCommand::SetRenderMode {
                mode: r.render_mode,
                params: r.mode_params,
            });
        }
        if let Some(scale) = r.time_scale {
            out.push(ScriptCommand::SetTimeScale { scale });
        }
        if let Some(enabled) = r.touch_controls {
            out.push(ScriptCommand::SetTouchControls { enabled });
        }
        if r.tilt_recenter {
            out.push(ScriptCommand::TiltRecenter);
        }
        if r.lod_scale.is_some() || r.draw_distance_scale.is_some() {
            self.lod_scale = r.lod_scale.unwrap_or(self.lod_scale);
            self.draw_distance_scale = r.draw_distance_scale.unwrap_or(self.draw_distance_scale);
            out.push(ScriptCommand::SetLodScales {
                lod_scale: r.lod_scale,
                draw_distance_scale: r.draw_distance_scale,
            });
        }
        if let Some(captured) = r.cursor_captured {
            out.push(ScriptCommand::SetCursorCaptured { captured });
        }
        if r.quality {
            out.push(ScriptCommand::SetQuality {
                settings: self.quality.clone(),
            });
        }
        out
    }

    /// The game state machine, when the host has lent one for this scope
    /// (`StateScope`).
    pub fn try_state_machine(&self) -> Option<&GameStateMachine> {
        // SAFETY: as `try_world`: set by `StateScope` for its scope, nulled
        // on drop
        (!self.state_machine.is_null()).then(|| unsafe { &*self.state_machine })
    }

    /// [`Self::try_state_machine`], mutably.
    pub fn try_state_machine_mut(&mut self) -> Option<&mut GameStateMachine> {
        // SAFETY: as `try_world_mut`
        (!self.state_machine.is_null()).then(|| unsafe { &mut *self.state_machine })
    }

    /// The persistent store, when the host has lent one for this scope
    /// (`StateScope`).
    pub fn try_persistent_store(&self) -> Option<&PersistentStore> {
        // SAFETY: as `try_state_machine`
        (!self.persistent_store.is_null()).then(|| unsafe { &*self.persistent_store })
    }

    /// [`Self::try_persistent_store`], mutably.
    pub fn try_persistent_store_mut(&mut self) -> Option<&mut PersistentStore> {
        // SAFETY: as `try_world_mut`
        (!self.persistent_store.is_null()).then(|| unsafe { &mut *self.persistent_store })
    }
}

/// RAII guard: sets world pointer on construction, clears on Drop.
///
/// Clones the `Arc<Mutex<ScriptCallContext>>` so the mutex is NOT held between
/// construction and drop — callers can re-lock freely (e.g. to set `current_entity`).
pub struct WorldScope {
    ctx: Arc<Mutex<ScriptCallContext>>,
}

impl WorldScope {
    pub fn new(ctx: &Arc<Mutex<ScriptCallContext>>, world: &mut FlintWorld) -> Self {
        {
            let mut c = crate::lock_or_recover(&ctx);
            c.world = world as *mut FlintWorld;
        }
        Self { ctx: ctx.clone() }
    }
}

impl Drop for WorldScope {
    fn drop(&mut self) {
        let mut c = crate::lock_or_recover(&self.ctx);
        c.world = std::ptr::null_mut();
    }
}

/// RAII guard: sets the state_machine, persistent_store and resources
/// pointers. Clears all three on Drop.
pub struct StateScope {
    ctx: Arc<Mutex<ScriptCallContext>>,
}

impl StateScope {
    pub fn new(
        ctx: &Arc<Mutex<ScriptCallContext>>,
        state_machine: &mut GameStateMachine,
        persistent_store: &mut PersistentStore,
        resources: &Resources,
    ) -> Self {
        {
            let mut c = crate::lock_or_recover(&ctx);
            c.state_machine = state_machine as *mut GameStateMachine;
            c.persistent_store = persistent_store as *mut PersistentStore;
            c.resources = resources as *const Resources;
        }
        Self { ctx: ctx.clone() }
    }
}

impl Drop for StateScope {
    fn drop(&mut self) {
        let mut c = crate::lock_or_recover(&self.ctx);
        c.state_machine = std::ptr::null_mut();
        c.persistent_store = std::ptr::null_mut();
        c.resources = std::ptr::null();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_scope_sets_and_clears_pointer() {
        let ctx = Arc::new(Mutex::new(ScriptCallContext::new()));
        let mut world = FlintWorld::new();

        // Pointer starts null
        assert!(ctx.lock().unwrap().world.is_null());

        {
            let _scope = WorldScope::new(&ctx, &mut world);
            // Pointer is set inside scope
            assert!(!ctx.lock().unwrap().world.is_null());
        }

        // Pointer cleared after scope drops
        assert!(ctx.lock().unwrap().world.is_null());
    }

    #[test]
    fn clip_stack_stamps_intersects_and_resets() {
        let mut c = ScriptCallContext::new();
        let line = || DrawCommand::Line {
            x1: 0.0,
            y1: 0.0,
            x2: 1.0,
            y2: 1.0,
            color: [1.0; 4],
            thickness: 1.0,
            dash: None,
            layer: 3,
        };
        c.push_draw(line());
        c.push_clip([0.0, 0.0, 100.0, 100.0]);
        c.push_draw(line());
        c.push_clip([50.0, 50.0, 100.0, 100.0]);
        c.push_draw(line());
        c.pop_clip();
        c.pop_clip();
        c.pop_clip(); // unbalanced: ignored
        c.push_draw(line());

        let items = c.take_draw_items();
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].clip, None);
        assert_eq!(items[1].clip, Some([0.0, 0.0, 100.0, 100.0]));
        assert_eq!(items[2].clip, Some([50.0, 50.0, 50.0, 50.0]));
        assert_eq!(items[3].clip, None);
        assert_eq!(items[2].layer(), 3);

        // A frame that never pops still starts the next one clean.
        c.push_clip([1.0, 1.0, 1.0, 1.0]);
        let _ = c.take_draw_items();
        assert!(c.clip_stack.is_empty());
        assert!(c.draw_commands.is_empty());
    }

    #[test]
    fn over_ui_stamps_nests_and_resets() {
        let mut c = ScriptCallContext::new();
        let dot = || DrawCommand::CircleFilled {
            x: 0.0,
            y: 0.0,
            radius: 1.0,
            color: [1.0; 4],
            layer: 0,
        };
        c.push_draw(dot());
        c.push_over_ui();
        c.push_clip([0.0, 0.0, 10.0, 10.0]);
        c.push_draw(dot());
        c.pop_clip();
        c.push_over_ui();
        c.pop_over_ui();
        c.push_draw(dot()); // still inside the outer push
        c.pop_over_ui();
        c.pop_over_ui(); // unbalanced: ignored
        c.push_draw(dot());

        let items = c.take_draw_items();
        let over: Vec<bool> = items.iter().map(|i| i.over_ui).collect();
        assert_eq!(over, [false, true, true, false]);
        // The two stamps are independent.
        assert_eq!(items[1].clip, Some([0.0, 0.0, 10.0, 10.0]));
        assert_eq!(items[2].clip, None);

        // A frame that never pops still starts the next one under the UI.
        c.push_over_ui();
        let _ = c.take_draw_items();
        c.push_draw(dot());
        assert!(!c.take_draw_items()[0].over_ui);
    }

    #[test]
    fn world_scope_clears_on_panic() {
        let ctx = Arc::new(Mutex::new(ScriptCallContext::new()));
        let mut world = FlintWorld::new();

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _scope = WorldScope::new(&ctx, &mut world);
            assert!(!ctx.lock().unwrap().world.is_null());
            panic!("intentional panic to test Drop");
        }));

        assert!(result.is_err());
        // Pointer still cleared despite panic
        assert!(ctx.lock().unwrap().world.is_null());
    }
}
