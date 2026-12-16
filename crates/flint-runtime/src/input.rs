//! Input state management

use flint_core::{FlintError, Result};
use serde::de;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use web_time::Instant;

use crate::debug_keys::DebugKeysConfig;
use crate::response::{radial_deadzone, ResponseCurve};
use crate::tilt::{TiltAxis, TiltState, DEFAULT_TILT_DEADZONE, DEFAULT_TILT_RANGE};
use crate::touch_controls::{TouchControls, TouchControlsConfig};
use winit::keyboard::KeyCode;

#[derive(Debug, Clone)]
pub struct TouchPoint {
    pub id: u64,
    pub position: (f64, f64),
    pub start_position: (f64, f64),
    pub phase: TouchPhase,
    pub start_time: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchPhase {
    Started,
    Moved,
    Ended,
    Cancelled,
}

/// The kind of device that most recently produced a deliberate input:
/// a key press, a mouse button press, a gamepad button or a stick pushed
/// past the noise floor, or a touch beginning. Mouse *motion* never counts,
/// so a nudged mouse does not flip prompt glyphs away from the gamepad.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputDevice {
    #[default]
    Keyboard,
    Mouse,
    Gamepad,
    Touch,
}

impl InputDevice {
    /// Lowercase name as exposed to scripts (`last_input_device()`).
    pub fn as_str(self) -> &'static str {
        match self {
            InputDevice::Keyboard => "keyboard",
            InputDevice::Mouse => "mouse",
            InputDevice::Gamepad => "gamepad",
            InputDevice::Touch => "touch",
        }
    }
}

/// Stick deflection below which an axis event does not count as the player
/// picking up the gamepad (idle stick noise sits well under this).
pub const DEVICE_AXIS_DEADZONE: f32 = 0.3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SwipeDirection {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputConfig {
    #[serde(default = "default_config_version")]
    pub version: u32,
    #[serde(default)]
    pub game_id: String,
    #[serde(default)]
    pub actions: BTreeMap<String, ActionConfig>,
    /// On-screen sticks and buttons for touch play (#133). A layer that
    /// has the block replaces the whole of an earlier one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touch_controls: Option<TouchControlsConfig>,
    /// The debug keys' rebinds and switch (#717): `[debug_keys]`. A later
    /// layer's `enabled` and each action it names win.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debug_keys: Option<DebugKeysConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionConfig {
    #[serde(default)]
    pub kind: ActionKind,
    #[serde(default)]
    pub bindings: Vec<Binding>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ActionKind {
    #[default]
    Button,
    Axis1d,
    /// A direction and how far: a stick's push (#1820), read with
    /// [`InputState::action_vec2`]. Its bindings are `gamepad_stick`s and
    /// keys that each give a direction (`vector`, #1828); a touch stick's
    /// `action` drives one too.
    Axis2d,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GamepadSelector {
    #[default]
    Any,
    Index(u32),
}

impl Serialize for GamepadSelector {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            GamepadSelector::Any => serializer.serialize_str("any"),
            GamepadSelector::Index(index) => serializer.serialize_u32(*index),
        }
    }
}

impl<'de> Deserialize<'de> for GamepadSelector {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Name(String),
            Index(u32),
        }

        match Repr::deserialize(deserializer)? {
            Repr::Name(name) if name.eq_ignore_ascii_case("any") => Ok(GamepadSelector::Any),
            Repr::Name(name) => Err(de::Error::custom(format!(
                "invalid gamepad selector '{name}', expected 'any' or index"
            ))),
            Repr::Index(index) => Ok(GamepadSelector::Index(index)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AxisDirection {
    Positive,
    Negative,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Binding {
    Key {
        code: String,
        #[serde(default = "default_scale")]
        scale: f32,
        /// The direction the key pushes an `axis2d` action, `[x, y]`
        /// (#1828): WASD is four keys with `[0, 1]`, `[-1, 0]`, `[0, -1]`
        /// and `[1, 0]`. Only an axis2d action's keys have one, and they
        /// must.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vector: Option<[f32; 2]>,
    },
    MouseButton {
        button: String,
    },
    MouseDelta {
        axis: String,
        #[serde(default = "default_scale")]
        scale: f32,
    },
    MouseWheel {
        axis: String,
        #[serde(default = "default_scale")]
        scale: f32,
    },
    /// A pad button; an analog one (a trigger) reads its travel, past
    /// `deadzone` (default 0) and shaped by `curve` (#1820).
    GamepadButton {
        button: String,
        #[serde(default)]
        gamepad: GamepadSelector,
        #[serde(default, skip_serializing_if = "is_zero")]
        deadzone: f32,
        #[serde(default, skip_serializing_if = "ResponseCurve::is_linear")]
        curve: ResponseCurve,
    },
    GamepadAxis {
        axis: String,
        #[serde(default)]
        gamepad: GamepadSelector,
        #[serde(default = "default_deadzone")]
        deadzone: f32,
        #[serde(default = "default_scale")]
        scale: f32,
        #[serde(default)]
        invert: bool,
        #[serde(default)]
        threshold: Option<f32>,
        #[serde(default)]
        direction: Option<AxisDirection>,
        /// After the dead zone, before `invert`, `direction` and `threshold`.
        #[serde(default, skip_serializing_if = "ResponseCurve::is_linear")]
        curve: ResponseCurve,
    },
    /// A stick as one push for an `axis2d` action (#1820): `stick =
    /// "LeftStick"` (its `X` and `Y` axes) or two axes, `x` and `y`. The dead
    /// zone is round: 0 within `deadzone` of the centre, 1 at `outer`, the
    /// length between shaped by `curve`, along the push's own angle.
    GamepadStick {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stick: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        y: Option<String>,
        #[serde(default)]
        gamepad: GamepadSelector,
        #[serde(default = "default_deadzone")]
        deadzone: f32,
        #[serde(default = "default_outer_deadzone")]
        outer: f32,
        #[serde(default = "default_scale")]
        scale: f32,
        #[serde(default)]
        invert_x: bool,
        #[serde(default)]
        invert_y: bool,
        #[serde(default, skip_serializing_if = "ResponseCurve::is_linear")]
        curve: ResponseCurve,
    },
    TouchZone {
        zone: String,
        #[serde(default = "default_scale")]
        scale: f32,
    },
    Swipe {
        direction: SwipeDirection,
    },
    /// The device's tilt (#2404, [`crate::tilt`]): a phone leaned in the
    /// hands. `axis = "roll"` (turned like a steering wheel, clockwise
    /// positive) or `"pitch"` (the top tipped away, positive) for an
    /// `axis1d` action, `"both"` (roll on x, pitch on y) for an `axis2d`
    /// one. Degrees from the last recenter: 0 within `deadzone` of
    /// `neutral_roll` / `neutral_pitch`, 1 at `range`, shaped by `curve`
    /// (round for `both`, as a stick's).
    Tilt {
        axis: TiltAxis,
        #[serde(default = "default_tilt_deadzone")]
        deadzone: f32,
        #[serde(default = "default_tilt_range")]
        range: f32,
        #[serde(default, skip_serializing_if = "is_zero")]
        neutral_roll: f32,
        #[serde(default, skip_serializing_if = "is_zero")]
        neutral_pitch: f32,
        #[serde(default, skip_serializing_if = "is_false")]
        invert_roll: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        invert_pitch: bool,
        #[serde(default, skip_serializing_if = "ResponseCurve::is_linear")]
        curve: ResponseCurve,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebindMode {
    Replace,
    Add,
    Swap,
}

impl Default for ActionConfig {
    fn default() -> Self {
        Self {
            kind: ActionKind::Button,
            bindings: Vec::new(),
        }
    }
}

impl Default for InputConfig {
    fn default() -> Self {
        Self::built_in_defaults()
    }
}

fn default_config_version() -> u32 {
    1
}

/// The actions a UI document's focus reads (#731, flint-script's
/// `ui::focus`), in every game unless its config binds them otherwise: the
/// arrows, a pad's d-pad and left stick move focus; Enter, Space and a pad's
/// south button activate; Backspace and the east button go back. Escape is
/// left out: a game that binds Escape keeps the window open on it (#639),
/// so binding it here would change every game's Escape; a game that wants
/// it binds `ui_back` to it itself.
fn ui_actions() -> Vec<(&'static str, Vec<Binding>)> {
    let key = |code: &str| Binding::Key {
        code: code.into(),
        scale: 1.0,
        vector: None,
    };
    let pad = |button: &str| Binding::GamepadButton {
        button: button.into(),
        gamepad: GamepadSelector::Any,
        deadzone: 0.0,
        curve: ResponseCurve::LINEAR,
    };
    let stick = |axis: &str, direction: AxisDirection| Binding::GamepadAxis {
        axis: axis.into(),
        gamepad: GamepadSelector::Any,
        deadzone: default_deadzone(),
        scale: 1.0,
        invert: false,
        threshold: Some(0.5),
        direction: Some(direction),
        curve: ResponseCurve::LINEAR,
    };
    use AxisDirection::{Negative, Positive};
    vec![
        (
            "ui_up",
            vec![key("ArrowUp"), pad("DPadUp"), stick("LeftStickY", Positive)],
        ),
        (
            "ui_down",
            vec![
                key("ArrowDown"),
                pad("DPadDown"),
                stick("LeftStickY", Negative),
            ],
        ),
        (
            "ui_left",
            vec![
                key("ArrowLeft"),
                pad("DPadLeft"),
                stick("LeftStickX", Negative),
            ],
        ),
        (
            "ui_right",
            vec![
                key("ArrowRight"),
                pad("DPadRight"),
                stick("LeftStickX", Positive),
            ],
        ),
        (
            "ui_accept",
            vec![key("Enter"), key("NumpadEnter"), key("Space"), pad("South")],
        ),
        ("ui_back", vec![key("Backspace"), pad("East")]),
    ]
}

fn default_scale() -> f32 {
    1.0
}

fn default_deadzone() -> f32 {
    0.15
}

/// Where a stick's push reads 1: a little in from the rim, which a worn
/// stick or a round gate may never quite reach.
fn default_outer_deadzone() -> f32 {
    0.95
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn default_tilt_deadzone() -> f32 {
    DEFAULT_TILT_DEADZONE
}

fn default_tilt_range() -> f32 {
    DEFAULT_TILT_RANGE
}

impl InputConfig {
    pub fn built_in_defaults() -> Self {
        let mut actions = BTreeMap::new();
        for (action, key) in [
            ("move_forward", "KeyW"),
            ("move_backward", "KeyS"),
            ("move_left", "KeyA"),
            ("move_right", "KeyD"),
            ("jump", "Space"),
            ("interact", "KeyE"),
            ("sprint", "ShiftLeft"),
            ("weapon_1", "Digit1"),
            ("weapon_2", "Digit2"),
            ("reload", "KeyR"),
            // Every game can keep a picture of itself (#2349): the player
            // saves one with the HUD in on this action's press
            (
                crate::picture::SCREENSHOT_ACTION,
                crate::picture::SCREENSHOT_KEY,
            ),
        ] {
            actions.insert(
                action.into(),
                ActionConfig {
                    kind: ActionKind::Button,
                    bindings: vec![Binding::Key {
                        code: key.into(),
                        scale: 1.0,
                        vector: None,
                    }],
                },
            );
        }
        actions.insert(
            "fire".into(),
            ActionConfig {
                kind: ActionKind::Button,
                bindings: vec![Binding::MouseButton {
                    button: "Left".into(),
                }],
            },
        );
        for (action, binding) in ui_actions() {
            actions.insert(
                action.into(),
                ActionConfig {
                    kind: ActionKind::Button,
                    bindings: binding,
                },
            );
        }
        Self {
            version: default_config_version(),
            game_id: "flint".into(),
            actions,
            touch_controls: None,
            debug_keys: None,
        }
    }

    /// Whether any action binds `key`. The player asks this of Escape: a
    /// game that binds it gets it, and the window doesn't close (#639).
    pub fn binds_key(&self, key: KeyCode) -> bool {
        self.action_binding_key(key).is_some()
    }

    /// The first action (by name) that binds `key`, if any. A debug key
    /// on it stands aside for the game (#717).
    pub fn action_binding_key(&self, key: KeyCode) -> Option<&str> {
        self.actions
            .iter()
            .find(|(_, action)| {
                action.bindings.iter().any(
                    |b| matches!(b, Binding::Key { code, .. } if parse_key_code(code) == Some(key)),
                )
            })
            .map(|(name, _)| name.as_str())
    }

    pub fn from_toml_str(content: &str) -> Result<Self> {
        let config: InputConfig = toml::from_str(content)
            .map_err(|e| FlintError::RuntimeError(format!("invalid input config: {e}")))?;
        config.validate()?;
        Ok(config)
    }

    pub fn load_from_file(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let content = flint_core::vfs::read_to_string(path).map_err(|e| {
            FlintError::RuntimeError(format!(
                "failed to read input config '{}': {e}",
                path.display()
            ))
        })?;
        Self::from_toml_str(&content)
    }

    pub fn validate(&self) -> Result<()> {
        if self.version == 0 {
            return Err(FlintError::RuntimeError(
                "input config version must be >= 1".into(),
            ));
        }

        for (action, cfg) in &self.actions {
            if action.trim().is_empty() {
                return Err(FlintError::RuntimeError(
                    "action name cannot be empty".into(),
                ));
            }
            for binding in &cfg.bindings {
                validate_binding(binding, action)?;
                validate_binding_kind(cfg.kind, binding, action)?;
            }
        }
        if let Some(touch) = &self.touch_controls {
            touch.validate().map_err(FlintError::RuntimeError)?;
        }
        if let Some(debug_keys) = &self.debug_keys {
            debug_keys.validate().map_err(FlintError::RuntimeError)?;
        }
        Ok(())
    }
}

/// Tracks keyboard, mouse, and gamepad input state per frame.
pub struct InputState {
    keys_down: HashSet<KeyCode>,
    keys_just_pressed: HashSet<KeyCode>,
    keys_just_released: HashSet<KeyCode>,

    mouse_buttons_down: HashSet<u32>,
    mouse_buttons_just_pressed: HashSet<u32>,
    mouse_buttons_just_released: HashSet<u32>,

    gamepad_buttons_down: HashSet<(u32, String)>,
    gamepad_buttons_just_pressed: HashSet<(u32, String)>,
    gamepad_buttons_just_released: HashSet<(u32, String)>,
    gamepad_button_values: HashMap<(u32, String), f32>,
    gamepad_axes: HashMap<(u32, String), f32>,
    last_frame_gamepad_axes: HashMap<(u32, String), f32>,

    pub mouse_position: (f64, f64),
    mouse_delta: (f64, f64),
    raw_mouse_delta: (f64, f64),
    mouse_wheel_delta: (f32, f32),
    /// What was typed this frame, in order (#1229).
    text_edits: Vec<crate::TextEdit>,

    touches: HashMap<u64, TouchPoint>,
    touches_just_started: HashSet<u64>,
    touches_just_ended: HashSet<u64>,
    touch_tap_just_fired: Vec<(f64, f64)>,
    touch_swipe_just_fired: Vec<(SwipeDirection, f64, f64)>,
    screen_size: (f64, f64),
    emulate_touch_from_mouse: bool,
    mouse_touch_active: bool,
    touch_controls: TouchControls,

    config: InputConfig,
    last_frame_pressed_actions: HashSet<String>,

    last_device: InputDevice,
    gamepad_connected: bool,
    /// The host says the device is touch-first (#660).
    touch_device: bool,
    /// The device's tilt and its neutral (#2404).
    tilt: TiltState,

    /// While set, every pad reads as idle ([`InputState::hold_gamepads`]).
    gamepads_held: bool,
    /// Pad buttons held down when the hold began, or pressed during it: they
    /// read as up until they're released.
    gamepad_buttons_swallowed: HashSet<(u32, String)>,
}

impl Default for InputState {
    fn default() -> Self {
        Self::new()
    }
}

impl InputState {
    pub fn new() -> Self {
        Self {
            keys_down: HashSet::new(),
            keys_just_pressed: HashSet::new(),
            keys_just_released: HashSet::new(),
            mouse_buttons_down: HashSet::new(),
            mouse_buttons_just_pressed: HashSet::new(),
            mouse_buttons_just_released: HashSet::new(),
            gamepad_buttons_down: HashSet::new(),
            gamepad_buttons_just_pressed: HashSet::new(),
            gamepad_buttons_just_released: HashSet::new(),
            gamepad_button_values: HashMap::new(),
            gamepad_axes: HashMap::new(),
            last_frame_gamepad_axes: HashMap::new(),
            mouse_position: (0.0, 0.0),
            mouse_delta: (0.0, 0.0),
            raw_mouse_delta: (0.0, 0.0),
            mouse_wheel_delta: (0.0, 0.0),
            text_edits: Vec::new(),
            touches: HashMap::new(),
            touches_just_started: HashSet::new(),
            touches_just_ended: HashSet::new(),
            touch_tap_just_fired: Vec::new(),
            touch_swipe_just_fired: Vec::new(),
            screen_size: (1280.0, 720.0),
            emulate_touch_from_mouse: true,
            mouse_touch_active: false,
            touch_controls: TouchControls::new(),
            config: InputConfig::built_in_defaults(),
            last_frame_pressed_actions: HashSet::new(),
            last_device: InputDevice::Keyboard,
            gamepad_connected: false,
            touch_device: false,
            tilt: TiltState::default(),
            gamepads_held: false,
            gamepad_buttons_swallowed: HashSet::new(),
        }
    }

    /// The device that most recently produced a deliberate input.
    pub fn last_device(&self) -> InputDevice {
        self.last_device
    }

    /// True while at least one gamepad is attached. The host sets this each
    /// frame from its gamepad backend; the state itself never infers it.
    pub fn gamepad_connected(&self) -> bool {
        self.gamepad_connected
    }

    pub fn set_gamepad_connected(&mut self, connected: bool) {
        self.gamepad_connected = connected;
    }

    /// True on a touch-first device: a web page whose main pointer is a
    /// finger (`pointer: coarse`), or Android. A fact about the device, not
    /// about the last input, so it holds from the first frame, before any
    /// finger lands (#660). The host sets it; the state never infers it.
    pub fn touch_device(&self) -> bool {
        self.touch_device
    }

    pub fn set_touch_device(&mut self, touch_first: bool) {
        self.touch_device = touch_first;
    }

    /// A reading of the device's orientation (#2404): gravity in the
    /// screen's frame, as [`crate::tilt::screen_gravity`] makes it from a
    /// browser's `deviceorientation`. The host calls it as readings come.
    pub fn process_device_gravity(&mut self, gravity: [f32; 3]) {
        self.tilt.set_gravity(gravity);
    }

    /// A stand-in for the device (an input script's `tilt`, `--tilt`): it
    /// reads `roll` and `pitch` degrees from its neutral from now on.
    pub fn set_tilt_angles(&mut self, roll: f32, pitch: f32) {
        self.tilt.set_angles(roll, pitch);
    }

    /// The device as it is held now is rest (a script's `tilt_recenter()`,
    /// the web page's Begin). Before any reading, the first one is.
    pub fn tilt_recenter(&mut self) {
        self.tilt.recenter();
    }

    /// The device has given its tilt: a phone that allows it, or a
    /// stand-in. False on a desktop and after a refused permission.
    pub fn tilt_available(&self) -> bool {
        self.tilt.available()
    }

    /// `(roll, pitch)`, degrees from the neutral; `(0, 0)` with no device.
    pub fn tilt_angles(&self) -> (f32, f32) {
        self.tilt.angles()
    }

    /// The tilt as it is held, readings and neutral.
    pub fn tilt(&self) -> &TiltState {
        &self.tilt
    }

    pub fn config(&self) -> &InputConfig {
        &self.config
    }

    pub fn all_action_names(&self) -> Vec<String> {
        self.config.actions.keys().cloned().collect()
    }

    pub fn action_config(&self, action: &str) -> Option<ActionConfig> {
        self.config.actions.get(action).cloned()
    }

    pub fn load_bindings(&mut self, config: InputConfig) -> Result<()> {
        config.validate()?;
        self.touch_controls
            .set_config(config.touch_controls.clone());
        self.config = config;
        self.last_frame_pressed_actions.clear();
        Ok(())
    }

    pub fn merge_bindings(&mut self, overlay: InputConfig) -> Result<()> {
        overlay.validate()?;
        self.config.version = overlay.version;
        if !overlay.game_id.trim().is_empty() {
            self.config.game_id = overlay.game_id;
        }
        for (action, cfg) in overlay.actions {
            self.config.actions.insert(action, cfg);
        }
        if let Some(touch) = overlay.touch_controls {
            self.touch_controls.set_config(Some(touch.clone()));
            self.config.touch_controls = Some(touch);
        }
        if let Some(debug_keys) = overlay.debug_keys {
            self.config
                .debug_keys
                .get_or_insert_with(Default::default)
                .merge(debug_keys);
        }
        self.last_frame_pressed_actions
            .retain(|action| self.config.actions.contains_key(action));
        Ok(())
    }

    pub fn rebind_action(
        &mut self,
        action: &str,
        binding: Binding,
        mode: RebindMode,
    ) -> Result<()> {
        validate_binding(&binding, action)?;
        let kind = self
            .config
            .actions
            .get(action)
            .map(|cfg| cfg.kind)
            .unwrap_or_else(|| infer_action_kind_for_new_action(&binding));
        validate_binding_kind(kind, &binding, action)?;

        match mode {
            RebindMode::Replace => {
                let entry =
                    self.config
                        .actions
                        .entry(action.into())
                        .or_insert_with(|| ActionConfig {
                            kind: infer_action_kind_for_new_action(&binding),
                            bindings: Vec::new(),
                        });
                entry.bindings = vec![binding];
            }
            RebindMode::Add => {
                let entry =
                    self.config
                        .actions
                        .entry(action.into())
                        .or_insert_with(|| ActionConfig {
                            kind: infer_action_kind_for_new_action(&binding),
                            bindings: Vec::new(),
                        });
                if !entry.bindings.contains(&binding) {
                    entry.bindings.push(binding);
                }
            }
            RebindMode::Swap => {
                for cfg in self.config.actions.values_mut() {
                    cfg.bindings.retain(|b| b != &binding);
                }
                let entry =
                    self.config
                        .actions
                        .entry(action.into())
                        .or_insert_with(|| ActionConfig {
                            kind: infer_action_kind_for_new_action(&binding),
                            bindings: Vec::new(),
                        });
                entry.bindings.clear();
                entry.bindings.push(binding);
            }
        }

        Ok(())
    }

    pub fn clear_action_bindings(&mut self, action: &str) -> bool {
        if let Some(cfg) = self.config.actions.get_mut(action) {
            let had = !cfg.bindings.is_empty();
            cfg.bindings.clear();
            return had;
        }
        false
    }

    pub fn bind_action(&mut self, action: impl Into<String>, keys: Vec<KeyCode>) {
        self.config.actions.insert(
            action.into(),
            ActionConfig {
                kind: ActionKind::Button,
                bindings: keys
                    .into_iter()
                    .map(|key| Binding::Key {
                        code: format!("{key:?}"),
                        scale: 1.0,
                        vector: None,
                    })
                    .collect(),
            },
        );
    }

    pub fn primary_binding_label(&self, action: &str) -> Option<String> {
        self.config
            .actions
            .get(action)?
            .bindings
            .first()
            .map(binding_label)
    }

    pub fn process_key_down(&mut self, key: KeyCode) {
        self.last_device = InputDevice::Keyboard;
        self.touch_controls.note_other_device();
        if !self.keys_down.contains(&key) {
            self.keys_just_pressed.insert(key);
        }
        self.keys_down.insert(key);
    }

    /// Something typed this frame: a character, an IME's string or an
    /// editing key, which a UI document's `text_input` reads (#1229).
    pub fn process_text_edit(&mut self, edit: crate::TextEdit) {
        self.text_edits.push(edit);
    }

    /// What was typed this frame, oldest first.
    pub fn text_edits(&self) -> &[crate::TextEdit] {
        &self.text_edits
    }

    pub fn process_key_up(&mut self, key: KeyCode) {
        self.keys_down.remove(&key);
        self.keys_just_released.insert(key);
    }

    pub fn process_mouse_button_down(&mut self, button: u32) {
        if !self.mouse_buttons_down.contains(&button) {
            self.mouse_buttons_just_pressed.insert(button);
        }
        self.mouse_buttons_down.insert(button);

        // Mouse-as-touch emulation: left click starts touch finger 0
        if self.emulate_touch_from_mouse && button == 0 {
            self.mouse_touch_active = true;
            self.touch_start(0, self.mouse_position.0, self.mouse_position.1);
        }
        // After the emulated touch start, so the device reads as the mouse
        // it really was.
        self.last_device = InputDevice::Mouse;
    }

    pub fn process_mouse_button_up(&mut self, button: u32) {
        self.mouse_buttons_down.remove(&button);
        self.mouse_buttons_just_released.insert(button);

        // Mouse-as-touch emulation: left release ends touch finger 0
        if self.emulate_touch_from_mouse && button == 0 && self.mouse_touch_active {
            self.mouse_touch_active = false;
            self.process_touch_end(0);
        }
    }

    pub fn process_mouse_move(&mut self, x: f64, y: f64) {
        self.mouse_delta.0 += x - self.mouse_position.0;
        self.mouse_delta.1 += y - self.mouse_position.1;
        self.mouse_position = (x, y);

        // Mouse-as-touch emulation: cursor move updates touch finger 0 if active
        if self.emulate_touch_from_mouse && self.mouse_touch_active {
            self.process_touch_move(0, x, y);
        }
    }

    pub fn process_mouse_raw_delta(&mut self, dx: f64, dy: f64) {
        self.raw_mouse_delta.0 += dx;
        self.raw_mouse_delta.1 += dy;
    }

    pub fn process_mouse_wheel(&mut self, dx: f32, dy: f32) {
        self.mouse_wheel_delta.0 += dx;
        self.mouse_wheel_delta.1 += dy;
    }

    // ─── Touch input ──────────────────────────────────────────

    pub fn set_screen_size(&mut self, w: f64, h: f64) {
        self.screen_size = (w.max(1.0), h.max(1.0));
    }

    pub fn screen_size(&self) -> (f64, f64) {
        self.screen_size
    }

    /// Disable mouse-as-touch emulation (called when a real touch event arrives)
    pub fn disable_touch_emulation(&mut self) {
        self.emulate_touch_from_mouse = false;
    }

    pub fn touch_emulation_active(&self) -> bool {
        self.emulate_touch_from_mouse
    }

    fn normalize_touch(&self, x: f64, y: f64) -> (f64, f64) {
        (x / self.screen_size.0, y / self.screen_size.1)
    }

    /// A real finger landed at (x, y) surface pixels. It brings the
    /// on-screen controls up, and one of them may take it.
    pub fn process_touch_start(&mut self, id: u64, x: f64, y: f64) {
        self.touch_controls.note_touch();
        self.touch_start(id, x, y);
    }

    /// A finger landed, real or the mouse's emulated one (which drives the
    /// controls only while they're up, but never brings them up).
    fn touch_start(&mut self, id: u64, x: f64, y: f64) {
        self.last_device = InputDevice::Touch;
        if self.touch_controls.touch_start(id, (x, y)) {
            return;
        }
        let norm = self.normalize_touch(x, y);
        self.touches.insert(
            id,
            TouchPoint {
                id,
                position: norm,
                start_position: norm,
                phase: TouchPhase::Started,
                start_time: Instant::now(),
            },
        );
        self.touches_just_started.insert(id);
    }

    pub fn process_touch_move(&mut self, id: u64, x: f64, y: f64) {
        let (held, look) = self.touch_controls.touch_move(id, (x, y));
        self.raw_mouse_delta.0 += look.0;
        self.raw_mouse_delta.1 += look.1;
        if held {
            return;
        }
        let norm = self.normalize_touch(x, y);
        if let Some(touch) = self.touches.get_mut(&id) {
            touch.position = norm;
            touch.phase = TouchPhase::Moved;
        }
    }

    pub fn process_touch_end(&mut self, id: u64) {
        if self.touch_controls.touch_end(id) {
            return;
        }
        if let Some(touch) = self.touches.remove(&id) {
            let elapsed = touch.start_time.elapsed().as_millis();
            let dx = (touch.position.0 - touch.start_position.0) * self.screen_size.0;
            let dy = (touch.position.1 - touch.start_position.1) * self.screen_size.1;
            let dist_sq = dx * dx + dy * dy;

            if elapsed < 300 && dist_sq < 20.0 * 20.0 {
                // Tap: short duration + small movement
                self.touch_tap_just_fired.push(touch.position);
            } else if elapsed < 500 && dist_sq >= 40.0 * 40.0 {
                // Swipe: fast enough + large enough movement
                let direction = if dx.abs() > dy.abs() {
                    if dx > 0.0 {
                        SwipeDirection::Right
                    } else {
                        SwipeDirection::Left
                    }
                } else if dy > 0.0 {
                    SwipeDirection::Down
                } else {
                    SwipeDirection::Up
                };
                self.touch_swipe_just_fired.push((
                    direction,
                    touch.start_position.0,
                    touch.start_position.1,
                ));
            }
        }
        self.touches_just_ended.insert(id);
    }

    pub fn process_touch_cancel(&mut self, id: u64) {
        if self.touch_controls.touch_end(id) {
            return;
        }
        self.touches.remove(&id);
        self.touches_just_ended.insert(id);
    }

    pub fn touch_count(&self) -> usize {
        self.touches.len()
    }

    pub fn touch_position(&self, id: u64) -> Option<(f64, f64)> {
        self.touches.get(&id).map(|t| t.position)
    }

    pub fn touch_active(&self, id: u64) -> bool {
        self.touches.contains_key(&id)
    }

    pub fn touch_just_started(&self, id: u64) -> bool {
        self.touches_just_started.contains(&id)
    }

    pub fn touch_just_ended(&self, id: u64) -> bool {
        self.touches_just_ended.contains(&id)
    }

    pub fn touch_taps(&self) -> &[(f64, f64)] {
        &self.touch_tap_just_fired
    }

    pub fn touch_swipes(&self) -> &[(SwipeDirection, f64, f64)] {
        &self.touch_swipe_just_fired
    }

    pub fn active_touches(&self) -> &HashMap<u64, TouchPoint> {
        &self.touches
    }

    /// Check if a touch ID is currently being tracked (has had a Started event).
    pub fn has_active_touch(&self, id: u64) -> bool {
        self.touches.contains_key(&id)
    }

    pub fn touches_just_started_set(&self) -> &HashSet<u64> {
        &self.touches_just_started
    }

    pub fn touches_just_ended_set(&self) -> &HashSet<u64> {
        &self.touches_just_ended
    }

    /// The on-screen touch controls (#133): what to draw, and the
    /// layout metrics and mode the host sets.
    pub fn touch_controls(&self) -> &TouchControls {
        &self.touch_controls
    }

    pub fn touch_controls_mut(&mut self) -> &mut TouchControls {
        &mut self.touch_controls
    }

    /// Whether the on-screen touch controls are up.
    pub fn touch_controls_visible(&self) -> bool {
        self.touch_controls.visible()
    }

    /// Hold every pad, or let them go (ADR 0110). While held, sticks and
    /// triggers read 0 and buttons read up, so actions bound to a pad
    /// release. The host holds them while a text field has keyboard focus.
    ///
    /// The pads' state is still tracked underneath: a stick held through
    /// the hold reads again the frame it ends. A button doesn't. One held
    /// down when the hold began, or pressed during it, reads as up until
    /// it's released, so it never fires a press nobody made.
    pub fn hold_gamepads(&mut self, held: bool) {
        if held && !self.gamepads_held {
            for key in self.gamepad_buttons_down.drain() {
                self.gamepad_buttons_just_released.insert(key.clone());
                self.gamepad_buttons_swallowed.insert(key);
            }
            self.gamepad_buttons_just_pressed.clear();
            self.gamepad_button_values.clear();
        }
        self.gamepads_held = held;
    }

    /// Whether [`InputState::hold_gamepads`] is holding the pads.
    pub fn gamepads_held(&self) -> bool {
        self.gamepads_held
    }

    pub fn process_gamepad_button_down(&mut self, gamepad: u32, button: impl Into<String>) {
        let key = (gamepad, button.into());
        if self.gamepads_held || self.gamepad_buttons_swallowed.contains(&key) {
            self.gamepad_buttons_swallowed.insert(key);
            return;
        }
        self.last_device = InputDevice::Gamepad;
        self.touch_controls.note_other_device();
        if !self.gamepad_buttons_down.contains(&key) {
            self.gamepad_buttons_just_pressed.insert(key.clone());
        }
        self.gamepad_buttons_down.insert(key);
    }

    pub fn process_gamepad_button_up(&mut self, gamepad: u32, button: impl Into<String>) {
        let key = (gamepad, button.into());
        if self.gamepad_buttons_swallowed.remove(&key) {
            return;
        }
        self.gamepad_buttons_down.remove(&key);
        self.gamepad_button_values.remove(&key);
        self.gamepad_buttons_just_released.insert(key);
    }

    /// Store the analog value for a gamepad button (e.g. trigger pressure).
    /// gilrs fires ButtonChanged events with a 0.0–1.0 value for analog buttons.
    pub fn process_gamepad_button_changed(
        &mut self,
        gamepad: u32,
        button: impl Into<String>,
        value: f32,
    ) {
        let key = (gamepad, button.into());
        if self.gamepads_held || self.gamepad_buttons_swallowed.contains(&key) {
            return;
        }
        if value > DEVICE_AXIS_DEADZONE {
            self.last_device = InputDevice::Gamepad;
            self.touch_controls.note_other_device();
        }
        self.gamepad_button_values
            .insert(key, value.clamp(0.0, 1.0));
    }

    pub fn process_gamepad_axis(&mut self, gamepad: u32, axis: impl Into<String>, value: f32) {
        if !self.gamepads_held && value.abs() > DEVICE_AXIS_DEADZONE {
            self.last_device = InputDevice::Gamepad;
            self.touch_controls.note_other_device();
        }
        self.gamepad_axes
            .insert((gamepad, axis.into()), value.clamp(-1.0, 1.0));
    }

    pub fn clear_gamepad(&mut self, gamepad: u32) {
        self.gamepad_buttons_down.retain(|(id, _)| *id != gamepad);
        self.gamepad_buttons_just_pressed
            .retain(|(id, _)| *id != gamepad);
        self.gamepad_buttons_just_released
            .retain(|(id, _)| *id != gamepad);
        self.gamepad_button_values
            .retain(|(id, _), _| *id != gamepad);
        self.gamepad_axes.retain(|(id, _), _| *id != gamepad);
        self.last_frame_gamepad_axes
            .retain(|(id, _), _| *id != gamepad);
        self.gamepad_buttons_swallowed
            .retain(|(id, _)| *id != gamepad);
    }

    pub fn end_frame(&mut self) {
        self.last_frame_pressed_actions = self.actions_pressed().into_iter().collect();
        self.last_frame_gamepad_axes = self.gamepad_axes.clone();

        self.keys_just_pressed.clear();
        self.keys_just_released.clear();
        self.mouse_buttons_just_pressed.clear();
        self.mouse_buttons_just_released.clear();
        self.gamepad_buttons_just_pressed.clear();
        self.gamepad_buttons_just_released.clear();
        self.mouse_delta = (0.0, 0.0);
        self.raw_mouse_delta = (0.0, 0.0);
        self.mouse_wheel_delta = (0.0, 0.0);
        self.text_edits.clear();
        self.touches_just_started.clear();
        self.touches_just_ended.clear();
        self.touch_tap_just_fired.clear();
        self.touch_swipe_just_fired.clear();
    }

    pub fn is_key_down(&self, key: KeyCode) -> bool {
        self.keys_down.contains(&key)
    }

    pub fn is_key_just_pressed(&self, key: KeyCode) -> bool {
        self.keys_just_pressed.contains(&key)
    }

    /// True if ANY keyboard key, mouse button, or gamepad button was pressed,
    /// or a finger landed, this frame, regardless of action bindings ("press
    /// any key" screens, which a phone must be able to lift: #134).
    pub fn any_just_pressed(&self) -> bool {
        !self.keys_just_pressed.is_empty()
            || !self.mouse_buttons_just_pressed.is_empty()
            || !self.gamepad_buttons_just_pressed.is_empty()
            || !self.touches_just_started.is_empty()
    }

    pub fn is_action_pressed(&self, action: &str) -> bool {
        self.evaluate_action(action).pressed
    }

    pub fn is_action_just_pressed(&self, action: &str) -> bool {
        self.evaluate_action(action).just_pressed
    }

    pub fn is_action_just_released(&self, action: &str) -> bool {
        self.evaluate_action(action).just_released
    }

    pub fn actions_pressed(&self) -> Vec<String> {
        self.config
            .actions
            .keys()
            .filter(|action| self.is_action_pressed(action))
            .cloned()
            .collect()
    }

    pub fn actions_just_pressed(&self) -> Vec<String> {
        self.config
            .actions
            .keys()
            .filter(|action| self.is_action_just_pressed(action))
            .cloned()
            .collect()
    }

    pub fn actions_just_released(&self) -> Vec<String> {
        self.config
            .actions
            .keys()
            .filter(|action| self.is_action_just_released(action))
            .cloned()
            .collect()
    }

    /// An action's value: an `axis2d` action's is how far it's pushed,
    /// the length of [`InputState::action_vec2`].
    pub fn action_value(&self, action: &str) -> f32 {
        self.evaluate_action(action).value
    }

    /// An `axis2d` action's push, `(x, y)` (#1820): its sticks' pushes
    /// summed, each through its round dead zone and curve. Any other
    /// action reads `(action_value, 0)`; an unbound one `(0, 0)`.
    pub fn action_vec2(&self, action: &str) -> (f32, f32) {
        self.evaluate_action(action).vec
    }

    /// Get all registered action names (alias for `all_action_names`)
    pub fn action_names(&self) -> Vec<String> {
        self.all_action_names()
    }

    pub fn mouse_delta(&self) -> (f64, f64) {
        self.mouse_delta
    }

    pub fn raw_mouse_delta(&self) -> (f64, f64) {
        self.raw_mouse_delta
    }

    /// Wheel lines (notches) this frame, (x, y); up and right are positive.
    pub fn mouse_wheel_delta(&self) -> (f32, f32) {
        self.mouse_wheel_delta
    }

    pub fn is_mouse_button_down(&self, button: u32) -> bool {
        self.mouse_buttons_down.contains(&button)
    }

    /// True on the frame `button` (0 left, 1 right, 2 middle) went down.
    pub fn is_mouse_button_just_pressed(&self, button: u32) -> bool {
        self.mouse_buttons_just_pressed.contains(&button)
    }

    /// True on the frame `button` (0 left, 1 right, 2 middle) came up.
    pub fn is_mouse_button_just_released(&self, button: u32) -> bool {
        self.mouse_buttons_just_released.contains(&button)
    }
}

impl InputState {
    fn evaluate_action(&self, action: &str) -> EvaluatedAction {
        let Some(cfg) = self.config.actions.get(action) else {
            return EvaluatedAction::default();
        };

        let mut value: f32 = 0.0;
        let mut vec = (0.0_f32, 0.0_f32);
        // An axis2d action's keys, apart: their sum is held to length 1, so
        // W and D together push no further than W alone (#1828).
        let mut keys = (0.0_f32, 0.0_f32);
        let mut just_pressed = false;
        let mut just_released = false;

        for binding in &cfg.bindings {
            match cfg.kind {
                ActionKind::Button => {
                    value = value.max(self.binding_value(binding).abs());
                }
                ActionKind::Axis1d => {
                    value += self.binding_value(binding);
                }
                ActionKind::Axis2d => {
                    let (x, y) = self.binding_vec2(binding);
                    let sum = if matches!(binding, Binding::Key { .. }) {
                        &mut keys
                    } else {
                        &mut vec
                    };
                    *sum = (sum.0 + x, sum.1 + y);
                }
            }

            if self.binding_just_pressed(binding) {
                just_pressed = true;
            }
            if self.binding_just_released(binding) {
                just_released = true;
            }
        }

        // On-screen sticks and buttons (#133) count as one more binding; a
        // stick's `action` is an axis2d action's one push (#1828).
        match cfg.kind {
            ActionKind::Axis2d => {
                let length = (keys.0 * keys.0 + keys.1 * keys.1).sqrt();
                if length > 1.0 {
                    keys = (keys.0 / length, keys.1 / length);
                }
                let [tx, ty] = self.touch_controls.action_vec2(action).unwrap_or([0.0; 2]);
                vec = (vec.0 + keys.0 + tx, vec.1 + keys.1 + ty);
            }
            kind => {
                if let Some(touch) = self.touch_controls.action_value(action) {
                    match kind {
                        ActionKind::Button => value = value.max(touch.abs()),
                        _ => value += touch,
                    }
                }
            }
        }

        match cfg.kind {
            ActionKind::Axis2d => value = (vec.0 * vec.0 + vec.1 * vec.1).sqrt(),
            _ => vec = (value, 0.0),
        }
        let pressed = match cfg.kind {
            ActionKind::Button => value >= 0.5,
            ActionKind::Axis1d | ActionKind::Axis2d => value.abs() > 0.001,
        };

        // Fallback for non-discrete analog sources.
        let was_pressed = self.last_frame_pressed_actions.contains(action);
        if pressed && !was_pressed {
            just_pressed = true;
        }
        if !pressed && was_pressed {
            just_released = true;
        }

        EvaluatedAction {
            value,
            vec,
            pressed,
            just_pressed,
            just_released,
        }
    }

    fn binding_value(&self, binding: &Binding) -> f32 {
        match binding {
            Binding::Key { code, scale, .. } => {
                parse_key_code(code)
                    .map(|key| self.keys_down.contains(&key))
                    .unwrap_or(false) as i32 as f32
                    * *scale
            }
            Binding::MouseButton { button } => parse_mouse_button(button)
                .map(|btn| self.mouse_buttons_down.contains(&btn))
                .unwrap_or(false) as i32 as f32,
            Binding::MouseDelta { axis, scale } => match normalize_axis_name(axis).as_deref() {
                Some("x") => self.raw_mouse_delta.0 as f32 * *scale,
                Some("y") => self.raw_mouse_delta.1 as f32 * *scale,
                _ => 0.0,
            },
            Binding::MouseWheel { axis, scale } => match normalize_axis_name(axis).as_deref() {
                Some("x") => self.mouse_wheel_delta.0 * *scale,
                Some("y") => self.mouse_wheel_delta.1 * *scale,
                _ => 0.0,
            },
            Binding::GamepadButton {
                button,
                gamepad,
                deadzone,
                curve,
            } => {
                // Return analog value if available (e.g. trigger pressure),
                // otherwise fall back to digital 0/1 from button_down state.
                let analog = self
                    .gamepad_button_values
                    .iter()
                    .filter(|((id, name), _)| selector_matches(*gamepad, *id) && name == button)
                    .map(|(_, v)| *v)
                    .reduce(f32::max);
                let raw = if let Some(val) = analog {
                    val
                } else {
                    self.gamepad_buttons_down
                        .iter()
                        .any(|(id, pressed_button)| {
                            selector_matches(*gamepad, *id) && pressed_button == button
                        }) as i32 as f32
                };
                curve.signed(apply_deadzone(raw, *deadzone))
            }
            Binding::GamepadAxis {
                axis,
                gamepad,
                deadzone,
                scale,
                invert,
                threshold,
                direction,
                curve,
            } => {
                let filtered = self.filtered_gamepad_axis_value(
                    &self.gamepad_axes,
                    *gamepad,
                    axis,
                    (*deadzone, curve),
                    *invert,
                    *direction,
                );
                if let Some(threshold) = threshold {
                    if filtered.abs() >= *threshold {
                        1.0
                    } else {
                        0.0
                    }
                } else {
                    filtered * *scale
                }
            }
            Binding::GamepadStick { .. } => {
                let (x, y) = self.binding_vec2(binding);
                (x * x + y * y).sqrt()
            }
            Binding::Tilt { axis, .. } => {
                let (x, y) = self.tilt_push(binding);
                match axis {
                    TiltAxis::Roll => x,
                    TiltAxis::Pitch => y,
                    TiltAxis::Both => (x * x + y * y).sqrt(),
                }
            }
            Binding::TouchZone { zone, scale } => {
                let any_in_zone = self
                    .touches
                    .values()
                    .any(|t| point_in_zone(t.position.0, t.position.1, zone));
                if any_in_zone {
                    *scale
                } else {
                    0.0
                }
            }
            Binding::Swipe { direction } => {
                if self
                    .touch_swipe_just_fired
                    .iter()
                    .any(|(d, _, _)| d == direction)
                {
                    1.0
                } else {
                    0.0
                }
            }
        }
    }

    fn binding_just_pressed(&self, binding: &Binding) -> bool {
        match binding {
            Binding::Key { code, .. } => parse_key_code(code)
                .map(|key| self.keys_just_pressed.contains(&key))
                .unwrap_or(false),
            Binding::MouseButton { button } => parse_mouse_button(button)
                .map(|btn| self.mouse_buttons_just_pressed.contains(&btn))
                .unwrap_or(false),
            Binding::GamepadButton {
                button, gamepad, ..
            } => self
                .gamepad_buttons_just_pressed
                .iter()
                .any(|(id, pressed_button)| {
                    selector_matches(*gamepad, *id) && pressed_button == button
                }),
            Binding::GamepadAxis {
                axis,
                gamepad,
                deadzone,
                invert,
                threshold,
                direction,
                curve,
                ..
            } => {
                let Some(threshold) = threshold else {
                    return false;
                };
                let current = self.filtered_gamepad_axis_value(
                    &self.gamepad_axes,
                    *gamepad,
                    axis,
                    (*deadzone, curve),
                    *invert,
                    *direction,
                );
                let previous = self.filtered_gamepad_axis_value(
                    &self.last_frame_gamepad_axes,
                    *gamepad,
                    axis,
                    (*deadzone, curve),
                    *invert,
                    *direction,
                );
                current.abs() >= *threshold && previous.abs() < *threshold
            }
            Binding::TouchZone { zone, .. } => self.touches_just_started.iter().any(|id| {
                self.touches
                    .get(id)
                    .map(|t| point_in_zone(t.position.0, t.position.1, zone))
                    .unwrap_or(false)
            }),
            Binding::Swipe { direction } => self
                .touch_swipe_just_fired
                .iter()
                .any(|(d, _, _)| d == direction),
            _ => false,
        }
    }

    fn binding_just_released(&self, binding: &Binding) -> bool {
        match binding {
            Binding::Key { code, .. } => parse_key_code(code)
                .map(|key| self.keys_just_released.contains(&key))
                .unwrap_or(false),
            Binding::MouseButton { button } => parse_mouse_button(button)
                .map(|btn| self.mouse_buttons_just_released.contains(&btn))
                .unwrap_or(false),
            Binding::GamepadButton {
                button, gamepad, ..
            } => self
                .gamepad_buttons_just_released
                .iter()
                .any(|(id, released_button)| {
                    selector_matches(*gamepad, *id) && released_button == button
                }),
            Binding::GamepadAxis {
                axis,
                gamepad,
                deadzone,
                invert,
                threshold,
                direction,
                curve,
                ..
            } => {
                let Some(threshold) = threshold else {
                    return false;
                };
                let current = self.filtered_gamepad_axis_value(
                    &self.gamepad_axes,
                    *gamepad,
                    axis,
                    (*deadzone, curve),
                    *invert,
                    *direction,
                );
                let previous = self.filtered_gamepad_axis_value(
                    &self.last_frame_gamepad_axes,
                    *gamepad,
                    axis,
                    (*deadzone, curve),
                    *invert,
                    *direction,
                );
                current.abs() < *threshold && previous.abs() >= *threshold
            }
            Binding::TouchZone { zone: _, .. } => {
                // Touch zone "just released" is detected by the evaluate_action
                // fallback: was pressed last frame, not pressed this frame.
                false
            }
            Binding::Swipe { .. } => false,
            _ => false,
        }
    }

    fn filtered_gamepad_axis_value(
        &self,
        axis_map: &HashMap<(u32, String), f32>,
        selector: GamepadSelector,
        axis: &str,
        (deadzone, curve): (f32, &ResponseCurve),
        invert: bool,
        direction: Option<AxisDirection>,
    ) -> f32 {
        if self.gamepads_held {
            return 0.0;
        }
        let mut selected: Option<f32> = None;
        for ((id, axis_name), value) in axis_map {
            if axis_name != axis || !selector_matches(selector, *id) {
                continue;
            }
            selected = match selected {
                Some(best) if best.abs() >= value.abs() => Some(best),
                _ => Some(*value),
            };
        }

        let Some(mut value) = selected else {
            return 0.0;
        };
        value = curve.signed(apply_deadzone(value, deadzone));
        if invert {
            value = -value;
        }
        match direction {
            Some(AxisDirection::Positive) => value.max(0.0),
            Some(AxisDirection::Negative) => (-value).max(0.0),
            None => value,
        }
    }

    /// A binding's push for an `axis2d` action: a stick's, or a held key's
    /// `vector`.
    fn binding_vec2(&self, binding: &Binding) -> (f32, f32) {
        if let Binding::Key {
            vector: Some([x, y]),
            scale,
            ..
        } = binding
        {
            let held = self.binding_value(binding) != 0.0;
            return if held {
                (x * scale, y * scale)
            } else {
                (0.0, 0.0)
            };
        }
        if let Binding::Tilt { .. } = binding {
            return self.tilt_push(binding);
        }
        let Binding::GamepadStick {
            gamepad,
            deadzone,
            outer,
            scale,
            invert_x,
            invert_y,
            curve,
            ..
        } = binding
        else {
            return (0.0, 0.0);
        };
        let Some((x_axis, y_axis)) = binding.stick_axes() else {
            return (0.0, 0.0);
        };
        let (x, y) = self.stick_push(*gamepad, &x_axis, &y_axis);
        let (x, y) = radial_deadzone(x, y, *deadzone, *outer, curve);
        let sign = |inverted: bool| if inverted { -1.0 } else { 1.0 };
        (x * sign(*invert_x) * scale, y * sign(*invert_y) * scale)
    }

    /// A tilt binding's push, `(roll, pitch)` each -1 to 1 (#2404): a
    /// `roll` or `pitch` binding's other half is 0, and `both` is round,
    /// as a stick's push.
    fn tilt_push(&self, binding: &Binding) -> (f32, f32) {
        let Binding::Tilt {
            axis,
            deadzone,
            range,
            neutral_roll,
            neutral_pitch,
            invert_roll,
            invert_pitch,
            curve,
        } = binding
        else {
            return (0.0, 0.0);
        };
        let (roll, pitch) = self.tilt.angles();
        let sign = |inverted: bool| if inverted { -1.0 } else { 1.0 };
        let (x, y) = match axis {
            TiltAxis::Roll => (
                curve.signed(crate::tilt::tilt_axis_value(
                    roll,
                    *neutral_roll,
                    *deadzone,
                    *range,
                )),
                0.0,
            ),
            TiltAxis::Pitch => (
                0.0,
                curve.signed(crate::tilt::tilt_axis_value(
                    pitch,
                    *neutral_pitch,
                    *deadzone,
                    *range,
                )),
            ),
            TiltAxis::Both => radial_deadzone(
                (roll - neutral_roll) / range,
                (pitch - neutral_pitch) / range,
                deadzone / range,
                1.0,
                curve,
            ),
        };
        (x * sign(*invert_roll), y * sign(*invert_pitch))
    }

    /// A stick's raw push, both axes from one pad: the pad pushed furthest
    /// when the selector takes any.
    fn stick_push(&self, selector: GamepadSelector, x_axis: &str, y_axis: &str) -> (f32, f32) {
        if self.gamepads_held {
            return (0.0, 0.0);
        }
        let mut pads: Vec<u32> = self
            .gamepad_axes
            .keys()
            .filter(|(id, name)| {
                selector_matches(selector, *id) && (name == x_axis || name == y_axis)
            })
            .map(|(id, _)| *id)
            .collect();
        // In pad order, so two pads pushed equally read the same every run.
        pads.sort_unstable();
        pads.dedup();
        let mut best = (0.0_f32, 0.0_f32);
        let mut best_length = -1.0_f32;
        for id in pads {
            let read = |axis: &str| {
                self.gamepad_axes
                    .iter()
                    .find(|((pad, name), _)| *pad == id && name == axis)
                    .map(|(_, v)| *v)
                    .unwrap_or(0.0)
            };
            let push = (read(x_axis), read(y_axis));
            let length = push.0 * push.0 + push.1 * push.1;
            if length > best_length {
                best = push;
                best_length = length;
            }
        }
        best
    }
}

impl Binding {
    /// A stick binding's two axes: `stick`'s `X` and `Y`, else `x` and `y`.
    pub fn stick_axes(&self) -> Option<(Cow<'_, str>, Cow<'_, str>)> {
        let Binding::GamepadStick { stick, x, y, .. } = self else {
            return None;
        };
        match (stick, x, y) {
            (Some(stick), None, None) => Some(match stick.as_str() {
                "LeftStick" => (Cow::Borrowed("LeftStickX"), Cow::Borrowed("LeftStickY")),
                "RightStick" => (Cow::Borrowed("RightStickX"), Cow::Borrowed("RightStickY")),
                other => (
                    Cow::Owned(format!("{other}X")),
                    Cow::Owned(format!("{other}Y")),
                ),
            }),
            (None, Some(x), Some(y)) => {
                Some((Cow::Borrowed(x.as_str()), Cow::Borrowed(y.as_str())))
            }
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
struct EvaluatedAction {
    value: f32,
    /// An `axis2d` action's push; `(value, 0)` for the others.
    vec: (f32, f32),
    pressed: bool,
    just_pressed: bool,
    just_released: bool,
}

/// Returns the normalized rect (x, y, w, h) for a named touch zone.
fn touch_zone_rect(zone: &str) -> Option<(f64, f64, f64, f64)> {
    match zone {
        "full_screen" => Some((0.0, 0.0, 1.0, 1.0)),
        "left_half" => Some((0.0, 0.0, 0.5, 1.0)),
        "right_half" => Some((0.5, 0.0, 0.5, 1.0)),
        "top_half" => Some((0.0, 0.0, 1.0, 0.5)),
        "bottom_half" => Some((0.0, 0.5, 1.0, 0.5)),
        _ => None,
    }
}

fn point_in_zone(px: f64, py: f64, zone: &str) -> bool {
    if let Some((zx, zy, zw, zh)) = touch_zone_rect(zone) {
        px >= zx && px < zx + zw && py >= zy && py < zy + zh
    } else {
        false
    }
}

/// What a rebind captures from a pad's `axis` moved to `value` (#1828): for
/// an `axis2d` action the whole stick the axis is one of (`LeftStickY`
/// gives `stick = "LeftStick"`), for any other the side of the axis it went,
/// as a press. `None` when the axis can't drive the action: one that is no
/// stick's, a trigger's, for an axis2d action.
pub fn captured_axis_binding(kind: ActionKind, axis: &str, value: f32) -> Option<Binding> {
    if kind == ActionKind::Axis2d {
        let stick = axis.strip_suffix(['X', 'Y'])?;
        return stick.ends_with("Stick").then(|| Binding::GamepadStick {
            stick: Some(stick.into()),
            x: None,
            y: None,
            gamepad: GamepadSelector::Any,
            deadzone: default_deadzone(),
            outer: default_outer_deadzone(),
            scale: 1.0,
            invert_x: false,
            invert_y: false,
            curve: ResponseCurve::LINEAR,
        });
    }
    let direction = if value < 0.0 {
        AxisDirection::Negative
    } else {
        AxisDirection::Positive
    };
    Some(Binding::GamepadAxis {
        axis: axis.into(),
        gamepad: GamepadSelector::Any,
        deadzone: default_deadzone(),
        scale: 1.0,
        invert: false,
        threshold: Some(0.35),
        direction: Some(direction),
        curve: ResponseCurve::LINEAR,
    })
}

fn infer_action_kind_for_new_action(binding: &Binding) -> ActionKind {
    match binding {
        Binding::MouseDelta { .. } | Binding::MouseWheel { .. } => ActionKind::Axis1d,
        Binding::GamepadAxis { threshold, .. } if threshold.is_none() => ActionKind::Axis1d,
        Binding::GamepadStick { .. } => ActionKind::Axis2d,
        Binding::Tilt {
            axis: TiltAxis::Both,
            ..
        } => ActionKind::Axis2d,
        Binding::Tilt { .. } => ActionKind::Axis1d,
        Binding::Key {
            vector: Some(_), ..
        } => ActionKind::Axis2d,
        _ => ActionKind::Button,
    }
}

fn apply_deadzone(value: f32, deadzone: f32) -> f32 {
    let abs = value.abs();
    if abs <= deadzone {
        return 0.0;
    }
    let denom = (1.0 - deadzone).max(f32::EPSILON);
    let normalized = (abs - deadzone) / denom;
    normalized.copysign(value)
}

fn selector_matches(selector: GamepadSelector, gamepad_id: u32) -> bool {
    match selector {
        GamepadSelector::Any => true,
        GamepadSelector::Index(index) => index == gamepad_id,
    }
}

fn validate_binding(binding: &Binding, action_name: &str) -> Result<()> {
    match binding {
        Binding::Key { code, vector, .. } => {
            if parse_key_code(code).is_none() {
                return Err(FlintError::RuntimeError(format!(
                    "action '{action_name}' has invalid key code '{code}'"
                )));
            }
            if vector.is_some_and(|v| !v.iter().all(|c| c.is_finite())) {
                return Err(FlintError::RuntimeError(format!(
                    "action '{action_name}' has a non-finite vector on key '{code}'"
                )));
            }
        }
        Binding::MouseButton { button } => {
            if parse_mouse_button(button).is_none() {
                return Err(FlintError::RuntimeError(format!(
                    "action '{action_name}' has invalid mouse button '{button}'"
                )));
            }
        }
        Binding::MouseDelta { axis, .. } | Binding::MouseWheel { axis, .. } => {
            if normalize_axis_name(axis).is_none() {
                return Err(FlintError::RuntimeError(format!(
                    "action '{action_name}' has invalid axis '{axis}', expected x or y"
                )));
            }
        }
        Binding::GamepadButton {
            button,
            deadzone,
            curve,
            ..
        } => {
            if button.trim().is_empty() {
                return Err(FlintError::RuntimeError(format!(
                    "action '{action_name}' has empty gamepad button binding"
                )));
            }
            check_deadzone(*deadzone, action_name)?;
            check_curve(curve, action_name)?;
        }
        Binding::GamepadStick {
            deadzone,
            outer,
            scale,
            curve,
            ..
        } => {
            if binding.stick_axes().is_none() {
                return Err(FlintError::RuntimeError(format!(
                    "action '{action_name}' has a gamepad_stick binding that names neither a stick (stick = \"LeftStick\") nor its two axes (x and y), or names both"
                )));
            }
            check_deadzone(*deadzone, action_name)?;
            if !outer.is_finite() || *outer <= *deadzone || *outer > 1.0 {
                return Err(FlintError::RuntimeError(format!(
                    "action '{action_name}' has invalid outer deadzone {outer}, expected ({deadzone}, 1]"
                )));
            }
            if !scale.is_finite() {
                return Err(FlintError::RuntimeError(format!(
                    "action '{action_name}' has non-finite scale"
                )));
            }
            check_curve(curve, action_name)?;
        }
        Binding::GamepadAxis {
            axis,
            deadzone,
            scale,
            threshold,
            curve,
            ..
        } => {
            if axis.trim().is_empty() {
                return Err(FlintError::RuntimeError(format!(
                    "action '{action_name}' has empty gamepad axis binding"
                )));
            }
            check_deadzone(*deadzone, action_name)?;
            check_curve(curve, action_name)?;
            if !scale.is_finite() {
                return Err(FlintError::RuntimeError(format!(
                    "action '{action_name}' has non-finite scale"
                )));
            }
            if let Some(threshold) = threshold {
                if !threshold.is_finite() || *threshold <= 0.0 || *threshold > 1.0 {
                    return Err(FlintError::RuntimeError(format!(
                        "action '{action_name}' has invalid threshold {threshold}, expected (0, 1]"
                    )));
                }
            }
        }
        Binding::TouchZone { zone, scale } => {
            if touch_zone_rect(zone).is_none() {
                return Err(FlintError::RuntimeError(format!(
                    "action '{action_name}' has unknown touch zone '{zone}', expected one of: full_screen, left_half, right_half, top_half, bottom_half"
                )));
            }
            if !scale.is_finite() {
                return Err(FlintError::RuntimeError(format!(
                    "action '{action_name}' has non-finite touch zone scale"
                )));
            }
        }
        Binding::Swipe { .. } => {
            // SwipeDirection is validated by serde deserialization
        }
        Binding::Tilt {
            deadzone,
            range,
            neutral_roll,
            neutral_pitch,
            curve,
            ..
        } => {
            if !deadzone.is_finite() || *deadzone < 0.0 {
                return Err(FlintError::RuntimeError(format!(
                    "action '{action_name}' has a tilt deadzone of {deadzone} degrees, expected 0 or more"
                )));
            }
            if !range.is_finite() || *range <= *deadzone || *range > 180.0 {
                return Err(FlintError::RuntimeError(format!(
                    "action '{action_name}' has a tilt range of {range} degrees, expected more than its deadzone ({deadzone}) and at most 180"
                )));
            }
            if !neutral_roll.is_finite() || !neutral_pitch.is_finite() {
                return Err(FlintError::RuntimeError(format!(
                    "action '{action_name}' has a non-finite tilt neutral"
                )));
            }
            check_curve(curve, action_name)?;
        }
    }
    Ok(())
}

fn check_deadzone(deadzone: f32, action_name: &str) -> Result<()> {
    if !deadzone.is_finite() || !(0.0..1.0).contains(&deadzone) {
        return Err(FlintError::RuntimeError(format!(
            "action '{action_name}' has invalid deadzone {deadzone}, expected [0, 1)"
        )));
    }
    Ok(())
}

fn check_curve(curve: &ResponseCurve, action_name: &str) -> Result<()> {
    curve
        .check()
        .map_err(|why| FlintError::RuntimeError(format!("action '{action_name}': {why}")))
}

/// What gives a direction drives an `axis2d` action, and nothing else
/// does (#1820, #1828): a stick, or a key with a `vector`. A key without
/// one, or one axis, has no direction; a stick or a key's vector on a
/// one-dimensional action would lose one.
fn validate_binding_kind(kind: ActionKind, binding: &Binding, action_name: &str) -> Result<()> {
    let directed = match binding {
        Binding::GamepadStick { .. } => true,
        Binding::Tilt { axis, .. } => *axis == TiltAxis::Both,
        Binding::Key { vector, .. } => vector.is_some(),
        _ => false,
    };
    let key = matches!(binding, Binding::Key { .. });
    let label = binding_label(binding);
    let why = match (kind, directed, key) {
        (ActionKind::Axis2d, false, true) => format!(
            "action '{action_name}' is axis2d: key {label} needs the direction it pushes, vector = [x, y]"
        ),
        (ActionKind::Axis2d, false, false) => format!(
            "action '{action_name}' is axis2d, which gamepad_stick bindings, tilt with axis = \"both\" and keys with a vector drive; got {label}"
        ),
        (ActionKind::Button | ActionKind::Axis1d, true, true) => format!(
            "action '{action_name}' gives key {label} a vector; give the action kind = \"axis2d\" and read it with action_vec2"
        ),
        (ActionKind::Button | ActionKind::Axis1d, true, false) => format!(
            "action '{action_name}' binds a stick ({label}); give it kind = \"axis2d\" and read it with action_vec2, or bind one axis (tilt's \"roll\" or \"pitch\")"
        ),
        _ => return Ok(()),
    };
    Err(FlintError::RuntimeError(why))
}

/// How a binding reads to a player: `W`, `LShift`, `Mouse1`, `Pad:South`,
/// `Pad:LeftStickX-` (what `primary_binding_label` and the controls line
/// say, #716)
pub fn binding_label(binding: &Binding) -> String {
    match binding {
        Binding::Key { code, .. } => key_code_label(code),
        Binding::MouseButton { button } => match button.as_str() {
            "Left" => "Mouse1".into(),
            "Right" => "Mouse2".into(),
            "Middle" => "Mouse3".into(),
            _ => format!("Mouse:{button}"),
        },
        Binding::MouseDelta { axis, .. } => format!("Mouse {}", axis.to_uppercase()),
        Binding::MouseWheel { axis, .. } => format!("Wheel {}", axis.to_uppercase()),
        Binding::GamepadButton { button, .. } => format!("Pad:{button}"),
        Binding::GamepadStick { stick, x, y, .. } => match (stick, x, y) {
            (Some(stick), _, _) => format!("Pad:{stick}"),
            (None, Some(x), Some(y)) => format!("Pad:{x}/{y}"),
            _ => "Pad:stick".into(),
        },
        Binding::GamepadAxis {
            axis,
            direction,
            threshold,
            ..
        } => {
            let dir = match direction {
                Some(AxisDirection::Positive) => "+",
                Some(AxisDirection::Negative) => "-",
                None => "",
            };
            if let Some(threshold) = threshold {
                format!("Pad:{axis}{dir}@{threshold:.2}")
            } else {
                format!("Pad:{axis}{dir}")
            }
        }
        Binding::TouchZone { zone, .. } => format!("Touch:{zone}"),
        Binding::Swipe { direction } => format!("Swipe:{direction:?}"),
        Binding::Tilt { axis, .. } => match axis {
            TiltAxis::Both => "Tilt".into(),
            TiltAxis::Roll => "Tilt:roll".into(),
            TiltAxis::Pitch => "Tilt:pitch".into(),
        },
    }
}

fn key_code_label(code: &str) -> String {
    if let Some(suffix) = code.strip_prefix("Key") {
        return suffix.to_string();
    }
    if let Some(suffix) = code.strip_prefix("Digit") {
        return suffix.to_string();
    }
    match code {
        "ShiftLeft" => "LShift".into(),
        "ShiftRight" => "RShift".into(),
        "ControlLeft" => "LCtrl".into(),
        "ControlRight" => "RCtrl".into(),
        "AltLeft" => "LAlt".into(),
        "AltRight" => "RAlt".into(),
        _ => code.into(),
    }
}

fn normalize_axis_name(axis: &str) -> Option<String> {
    if axis.eq_ignore_ascii_case("x") {
        Some("x".into())
    } else if axis.eq_ignore_ascii_case("y") {
        Some("y".into())
    } else {
        None
    }
}

fn parse_mouse_button(button: &str) -> Option<u32> {
    match button {
        "Left" => Some(0),
        "Right" => Some(1),
        "Middle" => Some(2),
        "Back" => Some(3),
        "Forward" => Some(4),
        _ => None,
    }
}

/// Declares [`KEY_CODES`] from a list of `KeyCode` variant names, so each
/// name is written once and can't drift from the variant it names.
macro_rules! key_codes {
    ($($name:ident),* $(,)?) => {
        /// Every winit `KeyCode` variant (winit 0.30) except `Unidentified`,
        /// paired with its name. The name is the variant's `Debug` output,
        /// which is what a rebind writes back (`format!("{key:?}")`), so
        /// configs round-trip.
        pub const KEY_CODES: &[(&str, KeyCode)] = &[$((stringify!($name), KeyCode::$name)),*];
    };
}

#[rustfmt::skip]
key_codes!(
    Backquote, Backslash, BracketLeft, BracketRight, Comma, Digit0, Digit1, Digit2, Digit3,
    Digit4, Digit5, Digit6, Digit7, Digit8, Digit9, Equal, IntlBackslash, IntlRo, IntlYen,
    KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN,
    KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ, Minus, Period,
    Quote, Semicolon, Slash, AltLeft, AltRight, Backspace, CapsLock, ContextMenu,
    ControlLeft, ControlRight, Enter, SuperLeft, SuperRight, ShiftLeft, ShiftRight, Space,
    Tab, Convert, KanaMode, Lang1, Lang2, Lang3, Lang4, Lang5, NonConvert, Delete, End,
    Help, Home, Insert, PageDown, PageUp, ArrowDown, ArrowLeft, ArrowRight, ArrowUp,
    NumLock, Numpad0, Numpad1, Numpad2, Numpad3, Numpad4, Numpad5, Numpad6, Numpad7,
    Numpad8, Numpad9, NumpadAdd, NumpadBackspace, NumpadClear, NumpadClearEntry,
    NumpadComma, NumpadDecimal, NumpadDivide, NumpadEnter, NumpadEqual, NumpadHash,
    NumpadMemoryAdd, NumpadMemoryClear, NumpadMemoryRecall, NumpadMemoryStore,
    NumpadMemorySubtract, NumpadMultiply, NumpadParenLeft, NumpadParenRight, NumpadStar,
    NumpadSubtract, Escape, Fn, FnLock, PrintScreen, ScrollLock, Pause, BrowserBack,
    BrowserFavorites, BrowserForward, BrowserHome, BrowserRefresh, BrowserSearch,
    BrowserStop, Eject, LaunchApp1, LaunchApp2, LaunchMail, MediaPlayPause, MediaSelect,
    MediaStop, MediaTrackNext, MediaTrackPrevious, Power, Sleep, AudioVolumeDown,
    AudioVolumeMute, AudioVolumeUp, WakeUp, Meta, Hyper, Turbo, Abort, Resume, Suspend,
    Again, Copy, Cut, Find, Open, Paste, Props, Select, Undo, Hiragana, Katakana, F1, F2,
    F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20, F21,
    F22, F23, F24, F25, F26, F27, F28, F29, F30, F31, F32, F33, F34, F35,
);

/// Parse a winit key code name as written in input configs (`KeyW`, `ArrowUp`,
/// `ShiftLeft`, `PageUp`, `NumpadAdd`). Accepts every name in [`KEY_CODES`],
/// spelled exactly as the `KeyCode` variant.
pub fn parse_key_code(code: &str) -> Option<KeyCode> {
    // Bindings are parsed every frame, so look names up in a map, not the list.
    static BY_NAME: std::sync::OnceLock<HashMap<&'static str, KeyCode>> =
        std::sync::OnceLock::new();
    BY_NAME
        .get_or_init(|| KEY_CODES.iter().copied().collect())
        .get(code)
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every game has the UI's actions (#731) from the keys, the d-pad,
    /// the stick and the face buttons, and none of them takes Escape.
    #[test]
    fn the_ui_actions_come_from_keys_and_a_pad() {
        let mut input = InputState::new();
        input.process_gamepad_button_down(0, "DPadDown");
        assert!(input.is_action_just_pressed("ui_down"));
        input.process_gamepad_button_down(0, "South");
        assert!(input.is_action_just_pressed("ui_accept"));
        input.process_gamepad_button_down(0, "East");
        assert!(input.is_action_just_pressed("ui_back"));
        input.process_key_down(KeyCode::ArrowUp);
        assert!(input.is_action_just_pressed("ui_up"));
        input.process_key_down(KeyCode::Enter);
        assert!(input.is_action_just_pressed("ui_accept"));
        input.end_frame();
        input.process_gamepad_axis(0, "LeftStickX", 0.9);
        assert!(input.is_action_just_pressed("ui_right"));
        assert!(!input.is_action_pressed("ui_left"));
        assert!(!InputConfig::built_in_defaults().binds_key(KeyCode::Escape));
    }

    #[test]
    fn binds_key_sees_a_games_escape() {
        let built_in = InputConfig::built_in_defaults();
        assert!(!built_in.binds_key(KeyCode::Escape));
        assert!(built_in.binds_key(KeyCode::KeyW));
        let game = InputConfig::from_toml_str(
            r#"
version = 1
game_id = "menus"
[actions.back]
kind = "button"
[[actions.back.bindings]]
type = "key"
code = "Escape"
"#,
        )
        .unwrap();
        assert!(game.binds_key(KeyCode::Escape));
        let mut state = InputState::new();
        state.merge_bindings(game).unwrap();
        assert!(state.config().binds_key(KeyCode::Escape));
    }

    #[test]
    fn every_key_code_name_round_trips() {
        for &(name, key) in KEY_CODES {
            assert_eq!(parse_key_code(name), Some(key), "{name} doesn't parse");
            // A rebind writes the name back with Debug; it must parse again.
            assert_eq!(format!("{key:?}"), name, "{name} isn't its variant's name");
        }
        let unique: HashSet<_> = KEY_CODES.iter().map(|&(_, key)| key).collect();
        assert_eq!(unique.len(), KEY_CODES.len(), "a key is listed twice");
        for name in [
            "Home",
            "PageUp",
            "Equal",
            "Minus",
            "Slash",
            "NumpadAdd",
            "F24",
        ] {
            assert!(parse_key_code(name).is_some(), "{name}");
        }
        for name in [
            "",
            "home",
            "Key",
            "KeyAA",
            "Digit10",
            "Unidentified",
            "Plus",
        ] {
            assert_eq!(parse_key_code(name), None, "{name:?}");
        }
    }

    #[test]
    fn test_key_transitions() {
        let mut input = InputState::new();

        input.process_key_down(KeyCode::KeyW);
        assert!(input.is_key_down(KeyCode::KeyW));
        assert!(input.is_key_just_pressed(KeyCode::KeyW));

        input.end_frame();
        assert!(input.is_key_down(KeyCode::KeyW));
        assert!(!input.is_key_just_pressed(KeyCode::KeyW));

        input.process_key_up(KeyCode::KeyW);
        assert!(!input.is_key_down(KeyCode::KeyW));
    }

    #[test]
    fn last_device_follows_deliberate_input() {
        let mut input = InputState::new();

        input.process_key_down(KeyCode::KeyW);

        input.process_gamepad_button_down(0, "South");
        assert_eq!(input.last_device(), InputDevice::Gamepad);

        // Survives the frame boundary — it is a latch, not a per-frame flag.
        input.end_frame();
        assert_eq!(input.last_device(), InputDevice::Gamepad);

        input.process_mouse_button_down(0);
        assert_eq!(input.last_device(), InputDevice::Mouse);

        // Mouse motion alone never flips it back.
        input.process_gamepad_button_down(0, "East");
        input.process_mouse_move(400.0, 300.0);
        input.process_mouse_raw_delta(3.0, -2.0);
        assert_eq!(input.last_device(), InputDevice::Gamepad);

        input.process_touch_start(7, 100.0, 100.0);
        assert_eq!(input.last_device(), InputDevice::Touch);
        assert_eq!(input.last_device().as_str(), "touch");
    }

    #[test]
    fn last_device_ignores_stick_noise() {
        let mut input = InputState::new();
        input.process_key_down(KeyCode::Space);

        // Idle drift on a stick or a resting trigger: not a device switch.
        input.process_gamepad_axis(0, "LeftStickX", 0.12);
        input.process_gamepad_axis(0, "LeftStickY", -0.29);
        input.process_gamepad_button_changed(0, "RightTrigger2", 0.05);

        // A real push does switch it.
        input.process_gamepad_axis(0, "LeftStickX", -0.8);
        assert_eq!(input.last_device(), InputDevice::Gamepad);
    }

    #[test]
    fn gamepad_connected_is_host_driven() {
        let mut input = InputState::new();
        assert!(!input.gamepad_connected());
        input.set_gamepad_connected(true);
        assert!(input.gamepad_connected());
        input.end_frame();
        assert!(input.gamepad_connected());
    }

    #[test]
    fn test_default_action_map() {
        let mut input = InputState::new();
        assert!(!input.is_action_pressed("move_forward"));

        input.process_key_down(KeyCode::KeyW);
        assert!(input.is_action_pressed("move_forward"));
        assert!(input.is_action_just_pressed("move_forward"));

        input.end_frame();
        assert!(input.is_action_pressed("move_forward"));
        assert!(!input.is_action_just_pressed("move_forward"));
    }

    #[test]
    fn test_actions_just_released() {
        let mut input = InputState::new();
        input.process_key_down(KeyCode::KeyW);
        input.end_frame();

        input.process_key_up(KeyCode::KeyW);
        assert!(input.is_action_just_released("move_forward"));
    }

    #[test]
    fn test_custom_binding_compat_api() {
        let mut input = InputState::new();
        input.bind_action("fire", vec![KeyCode::KeyF, KeyCode::ControlLeft]);

        input.process_key_down(KeyCode::KeyF);
        assert!(input.is_action_pressed("fire"));

        input.process_key_up(KeyCode::KeyF);
        input.end_frame();
        input.process_key_down(KeyCode::ControlLeft);
        assert!(input.is_action_pressed("fire"));
    }

    #[test]
    fn test_parse_input_config() {
        let config = InputConfig::from_toml_str(
            r#"
version = 1
game_id = "doom_fps"

[actions.fire]
kind = "button"
[[actions.fire.bindings]]
type = "mouse_button"
button = "Left"
"#,
        )
        .unwrap();

        assert_eq!(config.game_id, "doom_fps");
        assert!(config.actions.contains_key("fire"));
    }

    #[test]
    fn test_invalid_key_rejected() {
        let config = InputConfig::from_toml_str(
            r#"
version = 1

[actions.fire]
kind = "button"
[[actions.fire.bindings]]
type = "key"
code = "NotARealKey"
"#,
        );
        assert!(config.is_err());
    }

    #[test]
    fn test_gamepad_button_binding() {
        let mut input = InputState::new();
        input
            .load_bindings(
                InputConfig::from_toml_str(
                    r#"
version = 1
[actions.fire]
kind = "button"
[[actions.fire.bindings]]
type = "gamepad_button"
button = "RightTrigger"
gamepad = "any"
"#,
                )
                .unwrap(),
            )
            .unwrap();

        input.process_gamepad_button_down(0, "RightTrigger");
        assert!(input.is_action_pressed("fire"));
        assert!(input.is_action_just_pressed("fire"));
        input.process_gamepad_button_up(0, "RightTrigger");
        assert!(input.is_action_just_released("fire"));
    }

    /// A stick and a button, bound as a game's pad controls would be.
    fn pad_input() -> InputState {
        let mut input = InputState::new();
        input
            .load_bindings(
                InputConfig::from_toml_str(
                    r#"
version = 1
[actions.walk]
kind = "axis1d"
[[actions.walk.bindings]]
type = "gamepad_axis"
axis = "LeftStickY"
gamepad = "any"
[actions.act]
kind = "button"
[[actions.act.bindings]]
type = "gamepad_button"
button = "South"
gamepad = "any"
"#,
                )
                .unwrap(),
            )
            .unwrap();
        input
    }

    #[test]
    fn held_pads_read_idle_and_a_stick_comes_back() {
        let mut input = pad_input();
        input.process_gamepad_axis(0, "LeftStickY", 0.8);
        assert!(input.action_value("walk") > 0.7);
        input.end_frame();

        input.hold_gamepads(true);
        assert_eq!(input.action_value("walk"), 0.0);
        assert!(input.is_action_just_released("walk"));
        // Moves during the hold are tracked, not read.
        input.process_gamepad_axis(0, "LeftStickY", 0.5);
        assert_eq!(input.action_value("walk"), 0.0);
        input.end_frame();

        input.hold_gamepads(false);
        assert!((input.action_value("walk") - 0.5).abs() < 0.1);
    }

    #[test]
    fn a_button_held_through_a_hold_reads_up_until_released() {
        let mut input = pad_input();
        input.process_gamepad_button_down(0, "South");
        input.end_frame();
        assert!(input.is_action_pressed("act"));

        input.hold_gamepads(true);
        assert!(!input.is_action_pressed("act"));
        assert!(input.is_action_just_released("act"));
        input.end_frame();
        // Pressed during the hold: swallowed too.
        input.process_gamepad_button_down(0, "North");
        input.hold_gamepads(false);
        assert!(!input.is_action_pressed("act"), "no press nobody made");
        assert!(!input.is_action_just_pressed("act"));

        // Its release ends the swallow; the next press is a real one.
        input.process_gamepad_button_up(0, "South");
        assert!(!input.is_action_just_released("act"));
        input.end_frame();
        input.process_gamepad_button_down(0, "South");
        assert!(input.is_action_just_pressed("act"));
    }

    #[test]
    fn test_axis_value_mouse_delta() {
        let mut input = InputState::new();
        input
            .load_bindings(
                InputConfig::from_toml_str(
                    r#"
version = 1
[actions.look_x]
kind = "axis1d"
[[actions.look_x.bindings]]
type = "mouse_delta"
axis = "x"
scale = 2.0
"#,
                )
                .unwrap(),
            )
            .unwrap();

        input.process_mouse_raw_delta(3.0, 0.0);
        assert!((input.action_value("look_x") - 6.0).abs() < 1e-10);
    }

    #[test]
    fn test_touch_start_end() {
        let mut input = InputState::new();
        input.set_screen_size(1000.0, 1000.0);

        assert!(!input.any_just_pressed());
        input.process_touch_start(1, 500.0, 500.0);
        assert!(input.touch_active(1));
        assert!(input.touch_just_started(1));
        assert!(
            input.any_just_pressed(),
            "a finger lifts a press-any-key screen"
        );
        assert_eq!(input.touch_count(), 1);

        let pos = input.touch_position(1).unwrap();
        assert!((pos.0 - 0.5).abs() < 1e-10);
        assert!((pos.1 - 0.5).abs() < 1e-10);

        input.end_frame();
        assert!(input.touch_active(1));
        assert!(!input.touch_just_started(1));

        input.process_touch_end(1);
        assert!(!input.touch_active(1));
        assert!(input.touch_just_ended(1));

        input.end_frame();
        assert!(!input.touch_just_ended(1));
    }

    #[test]
    fn test_touch_zone_binding() {
        let mut input = InputState::new();
        input.set_screen_size(1000.0, 1000.0);
        input
            .load_bindings(
                InputConfig::from_toml_str(
                    r#"
version = 1
[actions.go_left]
kind = "button"
[[actions.go_left.bindings]]
type = "touch_zone"
zone = "left_half"
"#,
                )
                .unwrap(),
            )
            .unwrap();

        // Touch in the left half (x=200 → 0.2 normalized)
        input.process_touch_start(1, 200.0, 500.0);
        assert!(input.is_action_pressed("go_left"));
        assert!(input.is_action_just_pressed("go_left"));

        input.end_frame();
        assert!(input.is_action_pressed("go_left"));
        assert!(!input.is_action_just_pressed("go_left"));

        // Touch in the right half should NOT trigger left action
        input.process_touch_end(1);
        input.end_frame();
        input.process_touch_start(2, 800.0, 500.0);
        assert!(!input.is_action_pressed("go_left"));
    }

    #[test]
    fn test_touch_tap_detection() {
        let mut input = InputState::new();
        input.set_screen_size(1000.0, 1000.0);

        // Quick tap: start + end with no movement
        input.process_touch_start(1, 500.0, 500.0);
        input.process_touch_end(1);

        assert_eq!(input.touch_taps().len(), 1);
        let tap = input.touch_taps()[0];
        assert!((tap.0 - 0.5).abs() < 1e-10);
        assert!((tap.1 - 0.5).abs() < 1e-10);

        input.end_frame();
        assert!(input.touch_taps().is_empty());
    }

    #[test]
    fn test_touch_tap_no_fire_on_drag() {
        let mut input = InputState::new();
        input.set_screen_size(1000.0, 1000.0);

        // Drag: start, move far, end
        input.process_touch_start(1, 100.0, 500.0);
        input.process_touch_move(1, 500.0, 500.0); // 400px movement
        input.process_touch_end(1);

        assert!(input.touch_taps().is_empty(), "drag should not fire tap");
    }

    #[test]
    fn a_mouse_release_lasts_one_frame() {
        let mut input = InputState::new();
        input.process_mouse_button_down(1);
        assert!(input.is_mouse_button_just_pressed(1));
        assert!(!input.is_mouse_button_just_released(1));
        input.end_frame();

        input.process_mouse_button_up(1);
        assert!(input.is_mouse_button_just_released(1));
        assert!(!input.is_mouse_button_down(1));
        assert!(!input.is_mouse_button_just_released(0));
        input.end_frame();
        assert!(!input.is_mouse_button_just_released(1));
    }

    #[test]
    fn test_mouse_touch_emulation() {
        let mut input = InputState::new();
        input.set_screen_size(1000.0, 1000.0);
        assert!(input.touch_emulation_active());

        // Move mouse to position first
        input.process_mouse_move(300.0, 500.0);

        // Mouse left click should create touch finger 0
        input.process_mouse_button_down(0);
        assert!(input.touch_active(0));
        assert!(input.touch_just_started(0));

        let pos = input.touch_position(0).unwrap();
        assert!((pos.0 - 0.3).abs() < 1e-10);

        // Mouse move updates touch
        input.process_mouse_move(600.0, 500.0);
        let pos2 = input.touch_position(0).unwrap();
        assert!((pos2.0 - 0.6).abs() < 1e-10);

        // Mouse release ends touch
        input.process_mouse_button_up(0);
        assert!(!input.touch_active(0));
        assert!(input.touch_just_ended(0));
    }

    #[test]
    fn test_multi_touch() {
        let mut input = InputState::new();
        input.set_screen_size(1000.0, 1000.0);

        input.process_touch_start(1, 100.0, 100.0);
        input.process_touch_start(2, 900.0, 900.0);

        assert_eq!(input.touch_count(), 2);
        assert!(input.touch_active(1));
        assert!(input.touch_active(2));

        let p1 = input.touch_position(1).unwrap();
        let p2 = input.touch_position(2).unwrap();
        assert!((p1.0 - 0.1).abs() < 1e-10);
        assert!((p2.0 - 0.9).abs() < 1e-10);

        input.process_touch_end(1);
        assert_eq!(input.touch_count(), 1);
        assert!(!input.touch_active(1));
        assert!(input.touch_active(2));
    }

    #[test]
    fn test_touch_zone_validation() {
        // Valid zone
        let config = InputConfig::from_toml_str(
            r#"
version = 1
[actions.test]
kind = "button"
[[actions.test.bindings]]
type = "touch_zone"
zone = "left_half"
"#,
        );
        assert!(config.is_ok());

        // Invalid zone
        let config = InputConfig::from_toml_str(
            r#"
version = 1
[actions.test]
kind = "button"
[[actions.test.bindings]]
type = "touch_zone"
zone = "invalid_zone"
"#,
        );
        assert!(config.is_err());
    }

    #[test]
    fn test_swipe_up() {
        let mut input = InputState::new();
        input.set_screen_size(1000.0, 1000.0);

        // Swipe upward: start low, move up (lower Y in screen coords = upward)
        input.process_touch_start(1, 500.0, 600.0);
        input.process_touch_move(1, 500.0, 500.0); // 100px up
        input.process_touch_end(1);

        assert_eq!(input.touch_swipes().len(), 1);
        assert_eq!(input.touch_swipes()[0].0, SwipeDirection::Up);
        assert!(input.touch_taps().is_empty(), "swipe should not fire tap");

        input.end_frame();
        assert!(input.touch_swipes().is_empty());
    }

    #[test]
    fn test_swipe_down() {
        let mut input = InputState::new();
        input.set_screen_size(1000.0, 1000.0);

        input.process_touch_start(1, 500.0, 400.0);
        input.process_touch_move(1, 500.0, 500.0); // 100px down
        input.process_touch_end(1);

        assert_eq!(input.touch_swipes().len(), 1);
        assert_eq!(input.touch_swipes()[0].0, SwipeDirection::Down);
    }

    #[test]
    fn test_swipe_horizontal() {
        let mut input = InputState::new();
        input.set_screen_size(1000.0, 1000.0);

        // Swipe right
        input.process_touch_start(1, 400.0, 500.0);
        input.process_touch_move(1, 500.0, 500.0); // 100px right
        input.process_touch_end(1);

        assert_eq!(input.touch_swipes().len(), 1);
        assert_eq!(input.touch_swipes()[0].0, SwipeDirection::Right);

        input.end_frame();

        // Swipe left
        input.process_touch_start(2, 600.0, 500.0);
        input.process_touch_move(2, 500.0, 500.0); // 100px left
        input.process_touch_end(2);

        assert_eq!(input.touch_swipes().len(), 1);
        assert_eq!(input.touch_swipes()[0].0, SwipeDirection::Left);
    }

    #[test]
    fn test_short_movement_is_tap_not_swipe() {
        let mut input = InputState::new();
        input.set_screen_size(1000.0, 1000.0);

        // 10px movement = tap (< 20px threshold)
        input.process_touch_start(1, 500.0, 500.0);
        input.process_touch_move(1, 510.0, 500.0);
        input.process_touch_end(1);

        assert_eq!(input.touch_taps().len(), 1);
        assert!(input.touch_swipes().is_empty());
    }

    #[test]
    fn test_medium_movement_fires_neither() {
        let mut input = InputState::new();
        input.set_screen_size(1000.0, 1000.0);

        // 30px movement = dead zone (>= 20px for tap, < 40px for swipe)
        input.process_touch_start(1, 500.0, 500.0);
        input.process_touch_move(1, 530.0, 500.0);
        input.process_touch_end(1);

        assert!(
            input.touch_taps().is_empty(),
            "dead zone should not fire tap"
        );
        assert!(
            input.touch_swipes().is_empty(),
            "dead zone should not fire swipe"
        );
    }

    #[test]
    fn test_swipe_binding_triggers_action() {
        let mut input = InputState::new();
        input.set_screen_size(1000.0, 1000.0);
        input
            .load_bindings(
                InputConfig::from_toml_str(
                    r#"
version = 1
[actions.jump]
kind = "button"
[[actions.jump.bindings]]
type = "swipe"
direction = "up"
"#,
                )
                .unwrap(),
            )
            .unwrap();

        // No swipe yet
        assert!(!input.is_action_pressed("jump"));
        assert!(!input.is_action_just_pressed("jump"));

        // Perform a swipe up
        input.process_touch_start(1, 500.0, 600.0);
        input.process_touch_move(1, 500.0, 500.0);
        input.process_touch_end(1);

        assert!(input.is_action_pressed("jump"));
        assert!(input.is_action_just_pressed("jump"));

        input.end_frame();
        assert!(!input.is_action_pressed("jump"));
        assert!(!input.is_action_just_pressed("jump"));
    }

    /// Only keyboard bindings, plus a touch-controls block (#133).
    const KEYS_AND_TOUCH: &str = r#"
version = 1
game_id = "walk"
[actions.move_forward]
bindings = [{ type = "key", code = "KeyW" }]
[actions.move_right]
bindings = [{ type = "key", code = "KeyD" }]
[actions.jump]
bindings = [{ type = "key", code = "Space" }]

[touch_controls]
[[touch_controls.sticks]]
up = "move_forward"
right = "move_right"
radius = 50
[[touch_controls.buttons]]
action = "jump"
anchor = "bottom_right"
offset = [80, 80]
radius = 30
[touch_controls.look]
"#;

    fn walker() -> InputState {
        let mut input = InputState::new();
        input.set_screen_size(1000.0, 500.0);
        input
            .load_bindings(InputConfig::from_toml_str(KEYS_AND_TOUCH).unwrap())
            .unwrap();
        let screen = input.screen_size();
        input
            .touch_controls_mut()
            .set_metrics(screen, 1.0, [0.0; 4]);
        input
    }

    #[test]
    fn a_stick_and_a_button_walk_a_keyboard_only_config() {
        let mut input = walker();
        assert!(!input.touch_controls_visible());
        // Thumb on the stick, pushed up; the other on jump.
        input.process_touch_start(1, 150.0, 400.0);
        assert!(input.touch_controls_visible());
        input.process_touch_move(1, 150.0, 330.0);
        input.process_touch_start(2, 920.0, 420.0);
        assert!(input.is_action_pressed("move_forward"));
        assert!(input.is_action_just_pressed("move_forward"));
        assert!(input.is_action_pressed("jump"));
        assert!(!input.is_action_pressed("move_right"));
        // Held fingers stay out of the game's own touch list.
        assert_eq!(input.touch_count(), 0);
        input.end_frame();

        // Jump lets go, the stick keeps walking.
        input.process_touch_end(2);
        assert!(input.is_action_just_released("jump"));
        assert!(input.is_action_pressed("move_forward"));
        assert!(!input.is_action_just_pressed("move_forward"));
        assert!(input.touch_taps().is_empty(), "a button press is not a tap");
        input.end_frame();
        input.process_touch_end(1);
        assert!(input.is_action_just_released("move_forward"));
    }

    #[test]
    fn a_look_drag_turns_like_the_mouse_and_still_reaches_scripts() {
        let mut input = walker();
        input.process_touch_start(5, 700.0, 200.0);
        input.process_touch_move(5, 730.0, 190.0);
        assert_eq!(input.raw_mouse_delta(), (60.0, -20.0));
        assert_eq!(input.touch_count(), 1, "look shares its finger");
        input.end_frame();
        assert_eq!(input.raw_mouse_delta(), (0.0, 0.0));
    }

    #[test]
    fn keys_and_pads_hide_the_controls_and_a_finger_brings_them_back() {
        let mut input = walker();
        input.process_touch_start(1, 150.0, 400.0);
        input.process_touch_move(1, 150.0, 330.0);
        assert!(input.touch_controls_visible());
        input.process_key_down(KeyCode::KeyW);
        assert!(!input.touch_controls_visible());
        input.process_key_up(KeyCode::KeyW);
        input.end_frame();
        assert!(!input.is_action_pressed("move_forward"), "the stick let go");

        input.process_touch_start(3, 150.0, 400.0);
        assert!(input.touch_controls_visible());
        input.process_gamepad_axis(0, "LeftStickX", 0.1);
        assert!(
            input.touch_controls_visible(),
            "stick noise is not a takeover"
        );
        input.process_gamepad_button_down(0, "South");
        assert!(!input.touch_controls_visible());
        assert!(input.touch_controls().widgets().is_empty());

        // Mouse movement changes nothing either way.
        input.process_touch_start(4, 150.0, 400.0);
        input.process_mouse_move(10.0, 10.0);
        assert!(input.touch_controls_visible());
    }

    #[test]
    fn the_mouse_finger_never_brings_the_controls_up() {
        let mut input = walker();
        input.process_mouse_move(150.0, 400.0);
        input.process_mouse_button_down(0);
        assert!(!input.touch_controls_visible());
        assert_eq!(input.touch_count(), 1, "plain emulated touch");
        input.process_mouse_button_up(0);
        input.end_frame();

        // `--touch-controls always`: the mouse drives them for testing.
        input
            .touch_controls_mut()
            .set_mode(crate::TouchControlsMode::Always);
        input.process_mouse_button_down(0);
        input.process_mouse_move(150.0, 330.0);
        assert!(input.is_action_pressed("move_forward"));
        assert_eq!(input.last_device(), InputDevice::Mouse);
    }

    #[test]
    fn a_later_layer_replaces_the_touch_block() {
        let mut input = walker();
        input
            .merge_bindings(
                InputConfig::from_toml_str(
                    "version = 1\n[touch_controls]\nopacity = 0.5\n\
                     [[touch_controls.buttons]]\naction = \"jump\"\n",
                )
                .unwrap(),
            )
            .unwrap();
        let tc = input.config().touch_controls.as_ref().unwrap();
        assert!(tc.sticks.is_empty() && tc.look.is_none());
        assert_eq!(tc.buttons.len(), 1);
        // A layer without the block keeps it.
        input
            .merge_bindings(InputConfig::from_toml_str("version = 1\n").unwrap())
            .unwrap();
        assert!(input.config().touch_controls.is_some());
        assert_eq!(input.touch_controls().opacity(), 0.5);
    }
}

#[cfg(test)]
#[path = "stick_tests.rs"]
mod stick_tests;
