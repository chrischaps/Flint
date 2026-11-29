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
    assert!(err.contains("only gamepad_stick"), "{err}");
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
