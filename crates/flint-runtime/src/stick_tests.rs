//! Sticks in two dimensions and response curves on `InputState` (#1820).

use super::*;

fn input_from(toml: &str) -> InputState {
    let mut input = InputState::new();
    input
        .load_bindings(InputConfig::from_toml_str(toml).unwrap())
        .unwrap();
    input
}

const LEAN: &str = r#"
version = 1
[actions.lean]
kind = "axis2d"
bindings = [{ type = "gamepad_stick", stick = "LeftStick", deadzone = 0.15, outer = 1.0 }]
"#;

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

/// The ticket's first box: halfway past the dead zone at 30 degrees reads
/// 30 degrees and 0.5.
#[test]
fn a_stick_pushed_halfway_at_30_degrees_reads_that_angle_and_half() {
    let mut input = input_from(LEAN);
    // Half of the way from the dead zone (0.15) to the rim (1.0).
    let raw = 0.15 + 0.5 * 0.85;
    let a = 30f32.to_radians();
    input.process_gamepad_axis(0, "LeftStickX", raw * a.cos());
    input.process_gamepad_axis(0, "LeftStickY", raw * a.sin());

    let (x, y) = input.action_vec2("lean");
    assert!(
        near(y.atan2(x).to_degrees(), 30.0),
        "angle {}",
        y.atan2(x).to_degrees()
    );
    assert!(near((x * x + y * y).sqrt(), 0.5));
    assert!(near(input.action_value("lean"), 0.5));
    assert!(input.is_action_pressed("lean"));
    assert!(input.is_action_just_pressed("lean"));
}

#[test]
fn inside_the_round_zone_reads_still_whatever_the_angle() {
    let mut input = input_from(LEAN);
    input.process_gamepad_axis(0, "LeftStickX", 0.1);
    input.process_gamepad_axis(0, "LeftStickY", 0.1);
    assert_eq!(input.action_vec2("lean"), (0.0, 0.0));
    assert!(!input.is_action_pressed("lean"));
}

#[test]
fn a_small_push_off_an_axis_keeps_its_angle() {
    // 0.2 at 20 degrees: per-axis zones of 0.15 drop y (0.068) and read
    // the push as straight along x. The round zone keeps the 20.
    let mut input = input_from(LEAN);
    let a = 20f32.to_radians();
    input.process_gamepad_axis(0, "LeftStickX", 0.2 * a.cos());
    input.process_gamepad_axis(0, "LeftStickY", 0.2 * a.sin());
    let (x, y) = input.action_vec2("lean");
    assert!(near(y.atan2(x), a));
}

#[test]
fn the_outer_edge_reads_one_and_a_curve_shapes_the_length() {
    let mut input = input_from(
        r#"
version = 1
[actions.carve]
kind = "axis2d"
bindings = [{ type = "gamepad_stick", x = "RightStickX", y = "RightStickY", invert_y = true, curve = 2.0 }]
"#,
    );
    // Default outer 0.95: past it is full.
    input.process_gamepad_axis(3, "RightStickX", 0.0);
    input.process_gamepad_axis(3, "RightStickY", 0.97);
    let (x, y) = input.action_vec2("carve");
    assert!(near(x, 0.0) && near(y, -1.0), "({x}, {y})");
    // Halfway past the zone, squared: 0.25, the angle kept.
    let raw = 0.15 + 0.5 * 0.8;
    input.process_gamepad_axis(3, "RightStickY", raw);
    let (_, y) = input.action_vec2("carve");
    assert!(near(y, -0.25), "{y}");
}

#[test]
fn a_held_pad_reads_still_and_two_pads_take_the_further_push() {
    let mut input = input_from(LEAN);
    input.process_gamepad_axis(0, "LeftStickX", 0.3);
    input.process_gamepad_axis(1, "LeftStickY", 0.9);
    let (x, y) = input.action_vec2("lean");
    assert!(
        x == 0.0 && y > 0.8,
        "pad 1's push, both its axes: ({x}, {y})"
    );
    input.hold_gamepads(true);
    assert_eq!(input.action_vec2("lean"), (0.0, 0.0));
}

#[test]
fn other_actions_read_their_value_along_x() {
    let mut input = InputState::new();
    input.process_key_down(KeyCode::KeyW);
    assert_eq!(input.action_vec2("move_forward"), (1.0, 0.0));
    assert_eq!(input.action_vec2("nothing"), (0.0, 0.0));
}

/// The ticket's second box: a trigger with a curve reads the curved value.
#[test]
fn a_trigger_with_a_curve_reads_the_curved_value() {
    let mut input = input_from(
        r#"
version = 1
[actions.edge]
kind = "axis1d"
bindings = [{ type = "gamepad_button", button = "RightTrigger2", curve = { points = [[0.5, 0.2]] } }]
[actions.brake]
kind = "axis1d"
bindings = [{ type = "gamepad_button", button = "LeftTrigger2", deadzone = 0.1, curve = 2.0 }]
[actions.plain]
kind = "axis1d"
bindings = [{ type = "gamepad_button", button = "LeftTrigger2" }]
"#,
    );
    input.process_gamepad_button_changed(0, "RightTrigger2", 0.75);
    assert!(near(input.action_value("edge"), 0.6));
    // Past a 0.1 dead zone 0.55 is halfway; squared, a quarter.
    input.process_gamepad_button_changed(0, "LeftTrigger2", 0.55);
    assert!(near(input.action_value("brake"), 0.25));
    // No curve and no dead zone: the travel, as before.
    assert!(near(input.action_value("plain"), 0.55));
}

#[test]
fn a_curve_on_a_stick_axis_shapes_its_value_and_its_threshold() {
    let mut input = input_from(
        r#"
version = 1
[actions.steer]
kind = "axis1d"
bindings = [{ type = "gamepad_axis", axis = "LeftStickX", deadzone = 0.0, curve = { expo = 1.0 } }]
"#,
    );
    input.process_gamepad_axis(0, "LeftStickX", -0.5);
    assert!(near(input.action_value("steer"), -0.125));
}

#[test]
fn an_axis2d_action_takes_sticks_and_a_stick_wants_axis2d() {
    let refused = |toml: &str| InputConfig::from_toml_str(toml).unwrap_err().to_string();
    let err = refused(
        "version = 1\n[actions.lean]\nkind = \"axis2d\"\n\
         bindings = [{ type = \"key\", code = \"KeyW\" }]\n",
    );
    assert!(err.contains("vector = [x, y]"), "{err}");
    let err = refused(
        "version = 1\n[actions.lean]\n\
         bindings = [{ type = \"gamepad_stick\", stick = \"LeftStick\" }]\n",
    );
    assert!(err.contains("axis2d"), "{err}");
    let err = refused(
        "version = 1\n[actions.lean]\nkind = \"axis2d\"\n\
         bindings = [{ type = \"gamepad_stick\", stick = \"LeftStick\", x = \"LeftZ\" }]\n",
    );
    assert!(err.contains("neither a stick"), "{err}");
    let err = refused(
        "version = 1\n[actions.lean]\nkind = \"axis2d\"\n\
         bindings = [{ type = \"gamepad_stick\", stick = \"LeftStick\", deadzone = 0.5, outer = 0.4 }]\n",
    );
    assert!(err.contains("outer"), "{err}");
    let err = refused(
        "version = 1\n[actions.edge]\nkind = \"axis1d\"\n\
         bindings = [{ type = \"gamepad_button\", button = \"RightTrigger2\", curve = { expo = 2.0 } }]\n",
    );
    assert!(err.contains("expo"), "{err}");
}

#[test]
fn a_rebind_keeps_the_kinds_apart() {
    // Over the built-in actions, so move_forward is a button.
    let mut input = InputState::new();
    input
        .merge_bindings(InputConfig::from_toml_str(LEAN).unwrap())
        .unwrap();
    let key = Binding::Key {
        code: "KeyW".into(),
        scale: 1.0,
        vector: None,
    };
    assert!(input.rebind_action("lean", key, RebindMode::Add).is_err());
    let stick = Binding::GamepadStick {
        stick: Some("RightStick".into()),
        x: None,
        y: None,
        gamepad: GamepadSelector::Any,
        deadzone: 0.1,
        outer: 0.9,
        scale: 1.0,
        invert_x: false,
        invert_y: false,
        curve: ResponseCurve::LINEAR,
    };
    input
        .rebind_action("look", stick.clone(), RebindMode::Replace)
        .unwrap();
    assert_eq!(
        input.action_config("look").unwrap().kind,
        ActionKind::Axis2d
    );
    assert!(input
        .rebind_action("move_forward", stick, RebindMode::Add)
        .is_err());
    assert_eq!(
        binding_label(&input.action_config("look").unwrap().bindings[0]),
        "Pad:RightStick"
    );
}

#[test]
fn a_config_with_sticks_and_curves_writes_back_as_it_reads() {
    let config = InputConfig::from_toml_str(
        r#"
version = 1
[actions.lean]
kind = "axis2d"
bindings = [{ type = "gamepad_stick", stick = "LeftStick", outer = 0.9, curve = { expo = 0.3 } }]
[actions.edge]
kind = "axis1d"
bindings = [{ type = "gamepad_button", button = "RightTrigger2", curve = 1.5 }]
[actions.jump]
bindings = [{ type = "gamepad_button", button = "South" }]
"#,
    )
    .unwrap();
    let text = toml::to_string(&config).unwrap();
    // A plain button writes no dead zone or curve.
    assert!(!text.contains("deadzone = 0.0"), "{text}");
    let again = InputConfig::from_toml_str(&text).unwrap();
    assert_eq!(
        again.actions["lean"].bindings,
        config.actions["lean"].bindings
    );
    assert_eq!(
        again.actions["edge"].bindings,
        config.actions["edge"].bindings
    );
}

// Keys and touch sticks on an axis2d action (#1828).

const WALK: &str = r#"
version = 1
[actions.walk]
kind = "axis2d"
bindings = [
    { type = "key", code = "KeyW", vector = [0, 1] },
    { type = "key", code = "KeyA", vector = [-1, 0] },
    { type = "key", code = "KeyS", vector = [0, -1] },
    { type = "key", code = "KeyD", vector = [1, 0] },
    { type = "gamepad_stick", stick = "LeftStick", deadzone = 0.0, outer = 1.0 },
]
"#;

/// The ticket's first box: W and D together read the diagonal at length 1,
/// (0.707, 0.707), no faster than W alone.
#[test]
fn wasd_on_an_axis2d_action_reads_the_diagonal_at_length_one() {
    use winit::keyboard::KeyCode;
    let mut input = input_from(WALK);
    input.process_key_down(KeyCode::KeyW);
    assert_eq!(input.action_vec2("walk"), (0.0, 1.0));
    assert!(input.is_action_just_pressed("walk"));
    input.process_key_down(KeyCode::KeyD);
    let (x, y) = input.action_vec2("walk");
    let h = std::f32::consts::FRAC_1_SQRT_2;
    assert!(near(x, h) && near(y, h), "W+D: ({x}, {y})");
    assert!((x - 0.707).abs() < 1e-3);
    assert!(near(input.action_value("walk"), 1.0));
    // Opposites cancel; letting go of everything is still.
    input.process_key_down(KeyCode::KeyS);
    let (x, y) = input.action_vec2("walk");
    assert!(near(x, 1.0) && near(y, 0.0), "W+S+D: ({x}, {y})");
    for key in [KeyCode::KeyW, KeyCode::KeyS, KeyCode::KeyD] {
        input.process_key_up(key);
    }
    assert_eq!(input.action_vec2("walk"), (0.0, 0.0));
    assert!(!input.is_action_pressed("walk"));
}

#[test]
fn keys_and_a_stick_on_one_action_add() {
    use winit::keyboard::KeyCode;
    let mut input = input_from(WALK);
    input.process_key_down(KeyCode::KeyA);
    input.process_gamepad_axis(0, "LeftStickY", 0.5);
    let (x, y) = input.action_vec2("walk");
    assert!(near(x, -1.0) && near(y, 0.5), "({x}, {y})");
}

#[test]
fn a_keys_vector_belongs_to_an_axis2d_action_alone() {
    let refused = |toml: &str| InputConfig::from_toml_str(toml).unwrap_err().to_string();
    let err = refused(
        "version = 1\n[actions.jump]\n\
         bindings = [{ type = \"key\", code = \"Space\", vector = [0, 1] }]\n",
    );
    assert!(err.contains("axis2d"), "{err}");
    let err = refused(
        "version = 1\n[actions.walk]\nkind = \"axis2d\"\n\
         bindings = [{ type = \"key\", code = \"KeyW\", vector = [0, nan] }]\n",
    );
    assert!(err.contains("non-finite"), "{err}");
    let err = refused(
        "version = 1\n[actions.walk]\nkind = \"axis2d\"\n\
         bindings = [{ type = \"gamepad_axis\", axis = \"LeftStickX\" }]\n",
    );
    assert!(err.contains("keys with a vector"), "{err}");
    // A key with a vector makes a new action axis2d, as a stick does.
    let mut input = InputState::new();
    let key = Binding::Key {
        code: "KeyQ".into(),
        scale: 1.0,
        vector: Some([-1.0, 0.0]),
    };
    input.rebind_action("drift", key, RebindMode::Add).unwrap();
    assert_eq!(
        input.action_config("drift").unwrap().kind,
        ActionKind::Axis2d
    );
}

#[test]
fn a_keys_vector_writes_back_as_it_reads() {
    let config = InputConfig::from_toml_str(WALK).unwrap();
    let text = toml::to_string(&config).unwrap();
    assert!(text.contains("vector"), "{text}");
    let again = InputConfig::from_toml_str(&text).unwrap();
    assert_eq!(
        again.actions["walk"].bindings,
        config.actions["walk"].bindings
    );
    // A key without one writes none.
    let plain = InputConfig::from_toml_str(
        "version = 1\n[actions.jump]\nbindings = [{ type = \"key\", code = \"Space\" }]\n",
    )
    .unwrap();
    assert!(!toml::to_string(&plain).unwrap().contains("vector"));
}

#[test]
fn a_touch_sticks_action_drives_an_axis2d_action_through_input_state() {
    let mut input = InputState::new();
    input.set_screen_size(1000.0, 500.0);
    let config = InputConfig::from_toml_str(
        r#"
version = 1
[actions.walk]
kind = "axis2d"
bindings = [{ type = "key", code = "KeyW", vector = [0, 1] }]
[touch_controls]
[[touch_controls.sticks]]
action = "walk"
radius = 50
deadzone = 0.0
"#,
    )
    .unwrap();
    input.load_bindings(config).unwrap();
    let screen = input.screen_size();
    input
        .touch_controls_mut()
        .set_metrics(screen, 1.0, [0.0; 4]);
    // A thumb lands bottom-left and pushes right, past the rim.
    input.process_touch_start(1, 150.0, 400.0);
    input.process_touch_move(1, 220.0, 400.0);
    let (x, y) = input.action_vec2("walk");
    assert!(near(x, 1.0) && near(y, 0.0), "({x}, {y})");
    assert!(input.is_action_pressed("walk"));
    input.process_touch_end(1);
    assert_eq!(input.action_vec2("walk"), (0.0, 0.0));
}

#[test]
fn a_rebind_capture_takes_the_stick_an_axis_is_one_of() {
    let stick = |axis| captured_axis_binding(ActionKind::Axis2d, axis, 0.8);
    assert!(matches!(
        stick("LeftStickY"),
        Some(Binding::GamepadStick { stick: Some(s), .. }) if s == "LeftStick"
    ));
    assert!(matches!(
        stick("RightStickX"),
        Some(Binding::GamepadStick { stick: Some(s), .. }) if s == "RightStick"
    ));
    assert!(stick("LeftZ").is_none(), "a trigger is no stick");
    assert!(stick("DPadX").is_none());
    assert!(matches!(
        captured_axis_binding(ActionKind::Button, "LeftStickX", -0.8),
        Some(Binding::GamepadAxis {
            direction: Some(AxisDirection::Negative),
            ..
        })
    ));
}
