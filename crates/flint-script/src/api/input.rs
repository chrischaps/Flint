//! The `input` module: actions, the mouse, gamepads, touch, the safe area
//! and cursor capture, read from the frame's input snapshot (ADR 0116).

use super::builder::kind::{Bool, Int, Map, Num, Str};
use super::builder::ScriptApi;
use crate::context::ScriptCommand;

pub(crate) fn register(api: &mut ScriptApi) {
    let mut m = api.module("input");

    // ── Actions ──
    m.func("is_action_pressed", "Whether the action is held.")
        .arg("action", Str)
        .returns(Bool, "false for an action nothing binds")
        .run(|call, (action,)| {
            call.ctx_ref()
                .input
                .actions_pressed
                .contains(action.as_str())
        });

    m.func(
        "is_action_just_pressed",
        "Whether the action was pressed this frame.",
    )
    .arg("action", Str)
    .returns(Bool, "")
    .run(|call, (action,)| {
        call.ctx_ref()
            .input
            .actions_just_pressed
            .contains(action.as_str())
    });

    m.func(
        "is_action_just_released",
        "Whether the action was released this frame.",
    )
    .arg("action", Str)
    .returns(Bool, "")
    .run(|call, (action,)| {
        call.ctx_ref()
            .input
            .actions_just_released
            .contains(action.as_str())
    });

    m.func("action_value", "The analog value of an axis action.")
        .arg("action", Str)
        .returns(Num, "0.0 when nothing binds it")
        .run(|call, (action,)| {
            call.ctx_ref()
                .input
                .action_values
                .get(action.as_str())
                .copied()
                .unwrap_or(0.0)
        });

    m.func(
        "action_vec2",
        "An axis2d action's push: a stick through its round dead zone and curve.",
    )
    .arg("action", Str)
    .returns(
        Map,
        "#{x, y}, length 0 to 1; #{x: action_value, y: 0} for another action",
    )
    .run(|call, (action,)| {
        let input = &call.ctx_ref().input;
        let (x, y) = input
            .action_vec2s
            .get(action.as_str())
            .copied()
            .unwrap_or_else(|| {
                (
                    input
                        .action_values
                        .get(action.as_str())
                        .copied()
                        .unwrap_or(0.0),
                    0.0,
                )
            });
        let mut map = rhai::Map::new();
        map.insert("x".into(), x.into());
        map.insert("y".into(), y.into());
        map
    });

    // ── Devices ──
    m.func(
        "any_input_just_pressed",
        "Whether any key, mouse or pad button was pressed, or a finger landed, this frame; bound or not.",
    )
    .returns(Bool, "")
    .run(|call, ()| call.ctx_ref().input.any_just_pressed);

    m.func(
        "last_input_device",
        "The device of the most recent deliberate input (a press, a stick past the noise floor, a touch).",
    )
    .returns(Str, "\"keyboard\", \"mouse\", \"gamepad\" or \"touch\"; \"keyboard\" before any input")
    .run(|call, ()| {
        let device = &call.ctx_ref().input.last_device;
        if device.is_empty() {
            "keyboard".to_string()
        } else {
            device.clone()
        }
    });

    m.func(
        "gamepad_connected",
        "Whether at least one gamepad is attached.",
    )
    .returns(Bool, "")
    .run(|call, ()| call.ctx_ref().input.gamepad_connected);

    m.func(
        "rumble",
        "Buzz a pad's motors at strength 0..1 for seconds (up to 10, in 50 ms steps); pad -1 is every pad, 0 of either stops it.",
    )
    .arg("pad", Int)
    .arg("strength", Num)
    .arg("seconds", Num)
    .run(|call, (pad, strength, seconds)| {
        call.ctx().commands.push(ScriptCommand::Rumble {
            pad,
            low: strength,
            high: strength,
            seconds,
        });
    });

    m.func(
        "rumble",
        "Buzz a pad's two motors each at its own strength 0..1 for seconds (up to 10, in 50 ms steps): low is the heavy motor (a thump), high the light one (a buzz); pad -1 is every pad, 0 on both or 0 seconds stops it.",
    )
    .arg("pad", Int)
    .arg("low", Num)
    .arg("high", Num)
    .arg("seconds", Num)
    .run(|call, (pad, low, high, seconds)| {
        call.ctx().commands.push(ScriptCommand::Rumble {
            pad,
            low,
            high,
            seconds,
        });
    });

    // ── Touch ──
    m.func(
        "touch_controls_visible",
        "Whether the engine is drawing the input config's on-screen sticks and buttons now.",
    )
    .returns(Bool, "")
    .run(|call, ()| call.ctx_ref().input.touch_controls_visible);

    m.func(
        "is_touch_device",
        "Whether this is a touch-first device (a pointer: coarse page, Android), from the first frame.",
    )
    .returns(Bool, "")
    .run(|call, ()| call.ctx_ref().input.touch_device);

    // ── Tilt (#2404) ──
    m.func(
        "tilt_available",
        "Whether the device gives its tilt: a phone that allows motion (an iPhone asks on Begin), or a --tilt stand-in. False on a desktop.",
    )
    .returns(Bool, "")
    .run(|call, ()| call.ctx_ref().input.tilt_available);

    m.func(
        "tilt_roll",
        "Degrees the device is turned like a steering wheel from its rest, clockwise positive; 0 without tilt.",
    )
    .returns(Num, "")
    .run(|call, ()| call.ctx_ref().input.tilt.0);

    m.func(
        "tilt_pitch",
        "Degrees the device's top is tipped away from the player from its rest (toward is negative); 0 without tilt.",
    )
    .returns(Num, "")
    .run(|call, ()| call.ctx_ref().input.tilt.1);

    m.func(
        "tilt_recenter",
        "Make the device as it is held now its rest, from the end of this frame: tilt_roll(), tilt_pitch() and tilt bindings read 0 there.",
    )
    .run(|call, ()| {
        call.ctx().requests.tilt_recenter = true;
    });

    m.func(
        "safe_area",
        "The safe-area insets in points (a notch, a rounded corner, a home bar).",
    )
    .returns(
        Map,
        "#{left, top, right, bottom}; zeros where there are none",
    )
    .run(|call, ()| {
        let [left, top, right, bottom] = call.ctx_ref().input.safe_area;
        let mut map = rhai::Map::new();
        map.insert("left".into(), left.into());
        map.insert("top".into(), top.into());
        map.insert("right".into(), right.into());
        map.insert("bottom".into(), bottom.into());
        map
    });

    m.func(
        "set_touch_controls",
        "Put the on-screen controls away (false) or bring them back (true), from the end of this frame.",
    )
    .arg("enabled", Bool)
    .run(|call, (enabled,)| {
        call.ctx().requests.touch_controls = Some(enabled);
    });

    // ── Mouse ──
    m.func("mouse_delta_x", "Horizontal mouse movement this frame.")
        .returns(Num, "")
        .run(|call, ()| call.ctx_ref().input.mouse_delta.0);

    m.func("mouse_delta_y", "Vertical mouse movement this frame.")
        .returns(Num, "")
        .run(|call, ()| call.ctx_ref().input.mouse_delta.1);

    m.func(
        "mouse_wheel_x",
        "Horizontal wheel lines this frame, right positive; zero over egui.",
    )
    .returns(Num, "")
    .run(|call, ()| call.ctx_ref().input.mouse_wheel.0);

    m.func(
        "mouse_wheel_y",
        "Vertical wheel lines (notches) this frame, up positive; zero over egui.",
    )
    .returns(Num, "")
    .run(|call, ()| call.ctx_ref().input.mouse_wheel.1);

    m.func(
        "mouse_x",
        "The cursor's x in logical points (the screen_width() and draw_* space).",
    )
    .returns(Num, "")
    .run(|call, ()| call.ctx_ref().mouse_pos_logical.0 as f64);

    m.func(
        "mouse_y",
        "The cursor's y in logical points (the screen_height() and draw_* space).",
    )
    .returns(Num, "")
    .run(|call, ()| call.ctx_ref().mouse_pos_logical.1 as f64);

    m.func(
        "is_mouse_pressed",
        "Whether a mouse button is held: 0 left, 1 right, 2 middle.",
    )
    .arg("button", Int)
    .returns(Bool, "")
    .run(|call, (button,)| call.ctx_ref().input.mouse_buttons_down.contains(&button));

    m.func(
        "is_mouse_just_pressed",
        "Whether a mouse button went down this frame: 0 left, 1 right, 2 middle.",
    )
    .arg("button", Int)
    .returns(Bool, "")
    .run(|call, (button,)| {
        call.ctx_ref()
            .input
            .mouse_buttons_just_pressed
            .contains(&button)
    });

    m.func(
        "is_mouse_just_released",
        "Whether a mouse button came up this frame: 0 left, 1 right, 2 middle.",
    )
    .arg("button", Int)
    .returns(Bool, "")
    .run(|call, (button,)| {
        call.ctx_ref()
            .input
            .mouse_buttons_just_released
            .contains(&button)
    });

    // ── Cursor ──
    m.func(
        "set_cursor_captured",
        "Capture (hide and lock) or release the mouse cursor, at the end of this frame.",
    )
    .arg("captured", Bool)
    .run(|call, (captured,)| {
        call.ctx().requests.cursor_captured = Some(captured);
    });

    m.func(
        "is_cursor_captured",
        "Whether the cursor is captured now; a request shows from the next frame.",
    )
    .returns(Bool, "")
    .run(|call, ()| call.ctx_ref().cursor_captured);
}
