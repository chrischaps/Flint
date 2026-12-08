//! "Press the control to bind": a pad axis moved during a capture binds
//! what the action can take (#1828). An `axis2d` action takes the whole
//! stick the axis is one of; any other the side of the axis it went.
//! Headless: the capture is the same call `poll_gamepad_events` makes.

use super::PlayerApp;
use flint_ecs::FlintWorld;
use flint_runtime::{ActionKind, AxisDirection, Binding, InputConfig, RebindMode};

const CONFIG: &str = r#"
version = 1
[actions.steer]
kind = "axis2d"
bindings = [
    { type = "gamepad_stick", stick = "LeftStick" },
    { type = "key", code = "KeyW", vector = [0, 1] },
]
[actions.tuck]
bindings = [{ type = "key", code = "Space" }]
"#;

fn app() -> PlayerApp {
    let mut app = PlayerApp::new(
        FlintWorld::new(),
        "rebind_test.scene.toml".into(),
        false,
        None,
        None,
    );
    app.input
        .merge_bindings(InputConfig::from_toml_str(CONFIG).unwrap())
        .unwrap();
    app
}

fn bindings(app: &PlayerApp, action: &str) -> Vec<Binding> {
    app.input.action_config(action).unwrap().bindings
}

/// #1828's third box.
#[test]
fn a_moved_stick_rebinds_an_axis2d_action_to_the_whole_stick() {
    let mut app = app();
    app.begin_rebind_capture("steer", RebindMode::Replace);
    // A small wobble isn't a choice; the trigger can't steer: both pass by.
    assert!(!app.capture_axis_rebind("RightStickX", 0.2));
    assert!(!app.capture_axis_rebind("RightZ", 0.9));
    // The right stick pushed down, mostly along its Y.
    assert!(app.capture_axis_rebind("RightStickY", -0.8));

    let steer = bindings(&app, "steer");
    assert_eq!(steer.len(), 1, "{steer:?}");
    let Binding::GamepadStick { stick, x, y, .. } = &steer[0] else {
        panic!("a stick binding, got {steer:?}");
    };
    assert_eq!(stick.as_deref(), Some("RightStick"));
    assert!(x.is_none() && y.is_none());
    assert_eq!(
        app.input.action_config("steer").unwrap().kind,
        ActionKind::Axis2d
    );
    // The capture is spent: the next push is the game's.
    assert!(!app.capture_axis_rebind("LeftStickX", 1.0));

    // The rebound action reads the new stick, the old one no more.
    app.input.process_gamepad_axis(0, "LeftStickX", 1.0);
    assert_eq!(app.input.action_vec2("steer"), (0.0, 0.0));
    app.input.process_gamepad_axis(0, "RightStickX", 1.0);
    let (x, _) = app.input.action_vec2("steer");
    assert!(x > 0.99, "{x}");
}

#[test]
fn a_button_action_still_captures_one_side_of_the_axis() {
    let mut app = app();
    app.begin_rebind_capture("tuck", RebindMode::Add);
    assert!(app.capture_axis_rebind("LeftZ", 0.9));
    let tuck = bindings(&app, "tuck");
    assert!(
        matches!(
            tuck.last(),
            Some(Binding::GamepadAxis {
                axis,
                direction: Some(AxisDirection::Positive),
                threshold: Some(_),
                ..
            }) if axis == "LeftZ"
        ),
        "{tuck:?}"
    );
}
