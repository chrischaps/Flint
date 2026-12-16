//! The modules that read from the host or ask it for something: input
//! (keys, the wheel, touch and the safe area), animation,
//! the camera's requests, and persistence and states with nothing lent.
//! Physics' modules are the physics package's, and so are their tests
//! (`flint_physics::player`, #1617).

use crate::context::{InputSnapshot, ScriptCommand};
use crate::engine::test_support::*;
use crate::engine::ScriptEngine;
use flint_core::callbacks::Callback;
use flint_ecs::FlintWorld;

#[test]
fn test_mouse_wheel_reaches_scripts() {
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let id = world.spawn("wheel").unwrap();
    probe_component(&mut world, id);
    let ast = engine
        .compile(
            r#"
        fn on_update() {
            let me = self_entity();
            set_field(me, "probe", "wx", mouse_wheel_x());
            set_field(me, "probe", "wy", mouse_wheel_y());
        }
    "#,
        )
        .unwrap();
    engine.add_script(id, ast, "wheel.rhai".into());
    let input = InputSnapshot {
        mouse_wheel: (-0.5, 2.0),
        ..Default::default()
    };
    engine.provide_context(input, 0.016, 0.0);
    engine.call_updates(&mut world);
    assert_eq!(probe_float(&world, id, "wx"), -0.5);
    assert_eq!(probe_float(&world, id, "wy"), 2.0);
}

#[test]
fn safe_area_and_touch_device_reach_scripts() {
    // #660: a HUD keeps out of the notch, and knows a phone before the
    // first finger lands.
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let id = world.spawn("safe").unwrap();
    probe_component(&mut world, id);
    let ast = engine
        .compile(
            r#"
        fn on_update() {
            let me = self_entity();
            let s = safe_area();
            set_field(me, "probe", "l", s.left);
            set_field(me, "probe", "t", s.top);
            set_field(me, "probe", "r", s.right);
            set_field(me, "probe", "b", s.bottom);
            set_field(me, "probe", "touch", if is_touch_device() { 1.0 } else { 0.0 });
            set_field(me, "probe", "last", if last_input_device() == "touch" { 1.0 } else { 0.0 });
        }
    "#,
        )
        .unwrap();
    engine.add_script(id, ast, "safe.rhai".into());

    engine.provide_context(InputSnapshot::default(), 0.016, 0.0);
    engine.call_updates(&mut world);
    for k in ["l", "t", "r", "b", "touch"] {
        assert_eq!(probe_float(&world, id, k), 0.0, "{k} on a desktop");
    }

    let input = InputSnapshot {
        touch_device: true,
        safe_area: [47.0, 0.0, 47.0, 21.0],
        ..Default::default()
    };
    engine.provide_context(input, 0.016, 0.016);
    engine.call_updates(&mut world);
    assert_eq!(probe_float(&world, id, "l"), 47.0);
    assert_eq!(probe_float(&world, id, "t"), 0.0);
    assert_eq!(probe_float(&world, id, "r"), 47.0);
    assert_eq!(probe_float(&world, id, "b"), 21.0);
    assert_eq!(probe_float(&world, id, "touch"), 1.0);
    assert_eq!(probe_float(&world, id, "last"), 0.0, "nothing touched yet");
}

#[test]
fn test_camera_roll_override_round_trip() {
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let id = world.spawn("roller").unwrap();

    // Not set until a script calls the API.
    assert_eq!(engine.ctx.lock().unwrap().requests.camera.roll, None);

    let ast = engine
        .compile("fn on_update() { set_camera_roll(0.25); }")
        .unwrap();
    engine.add_script(id, ast, "roller.rhai".into());
    engine.provide_context(InputSnapshot::default(), 0.016, 0.0);
    engine.call_updates(&mut world);

    // Set after the frame, and take() clears it (one-frame override).
    assert_eq!(
        engine.ctx.lock().unwrap().requests.camera.roll.take(),
        Some(0.25)
    );
    assert_eq!(engine.ctx.lock().unwrap().requests.camera.roll, None);
}

#[test]
fn test_input_api() {
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let id = world.spawn("input_test").unwrap();

    world
        .set_component(
            id,
            "result",
            toml::Value::Table({
                let mut m = toml::map::Map::new();
                m.insert("jumped".into(), toml::Value::Boolean(false));
                m
            }),
        )
        .unwrap();

    let ast = engine
        .compile(
            r#"
        fn on_update() {
            let me = self_entity();
            if is_action_just_pressed("jump") {
                set_field(me, "result", "jumped", true);
            }
        }
    "#,
        )
        .unwrap();

    engine.add_script(id, ast, "test.rhai".into());

    let mut input = InputSnapshot::default();
    input.actions_just_pressed.insert("jump".into());
    engine.provide_context(input, 0.016, 0.0);
    engine.call_updates(&mut world);

    let jumped = world
        .get_components(id)
        .unwrap()
        .get_field("result", "jumped")
        .unwrap()
        .as_bool()
        .unwrap();
    assert!(jumped);
}

/// `save_screenshot`'s `scale` (#2353): 1 when unasked, the number asked
/// (an int too), held to 1..4 past either end, and a value that is no
/// number leaves the window's size.
#[test]
fn save_screenshot_carries_its_scale_held_to_one_to_four() {
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let id = world.spawn("shutter").unwrap();
    let ast = engine
        .compile(
            r#"
        fn on_init() {
            save_screenshot("plain");
            save_screenshot("two", #{ scale: 2 });
            save_screenshot("half_more", #{ scale: 1.5, ui: false });
            save_screenshot("past", #{ scale: 9 });
            save_screenshot("under", #{ scale: 0.25 });
            save_screenshot("word", #{ scale: "big" });
        }
    "#,
        )
        .unwrap();
    engine.add_script(id, ast, "shutter.rhai".into());
    engine.call_inits(&mut world);

    let asked: Vec<_> = engine
        .drain_commands()
        .into_iter()
        .filter_map(|c| match c {
            ScriptCommand::SaveScreenshot { name, ui, scale } => Some((name, ui, scale)),
            _ => None,
        })
        .collect();
    let s = |n: &str| n.to_string();
    assert_eq!(
        asked,
        vec![
            (s("plain"), true, 1.0),
            (s("two"), true, 2.0),
            (s("half_more"), false, 1.5),
            (s("past"), true, 4.0),
            (s("under"), true, 1.0),
            (s("word"), true, 1.0),
        ]
    );
}

/// `rumble()` asks the host for a buzz, with no music session anywhere
/// (#748): ints or floats, every pad or one, and a zero that stops; the
/// four-argument form gives each motor its own strength (#1900).
#[test]
fn rumble_queues_a_command_for_the_host() {
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let id = world.spawn("buzz").unwrap();
    let ast = engine
        .compile(
            r#"
        fn on_init() {
            rumble(-1, 0.6, 0.25);
            rumble(0, 1, 2);
            rumble(-1, 0, 0);
            rumble(-1, 0.0, 0.6, 0.5);
            rumble(1, 0.8, 0, 0.3);
        }
    "#,
        )
        .unwrap();
    engine.add_script(id, ast, "buzz.rhai".into());
    engine.call_inits(&mut world);

    let rumbles: Vec<_> = engine
        .drain_commands()
        .into_iter()
        .filter_map(|c| match c {
            ScriptCommand::Rumble {
                pad,
                low,
                high,
                seconds,
            } => Some((pad, low, high, seconds)),
            _ => None,
        })
        .collect();
    assert_eq!(
        rumbles,
        [
            (-1, 0.6, 0.6, 0.25),
            (0, 1.0, 1.0, 2.0),
            (-1, 0.0, 0.0, 0.0),
            (-1, 0.0, 0.6, 0.5),
            (1, 0.8, 0.0, 0.3),
        ]
    );
}

#[test]
fn test_persist_api_without_store() {
    // persist_set with null store should not crash, just silently fail
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let id = world.spawn("persist_test").unwrap();

    let ast = engine
        .compile(
            r#"
        fn on_init() {
            // persistent_store pointer is null — these should not crash
            persist_set("key", 42);
            let val = persist_get("key");
            let has = persist_has("key");
            // #726: slots, version and the corrupt report have answers
            // with no store too
            if persist_slot() != "default" { throw "slot"; }
            if persist_slot("b") { throw "switched with no store"; }
            if persist_slots().len() != 0 { throw "slots"; }
            if persist_version() != 0 { throw "version"; }
            persist_set_version(2);
            if persist_corrupt() != () { throw "corrupt"; }
            set_field(self_entity(), "probe", "age", 1.0);
        }
        fn on_persist_migrate(from) { throw "no store, nothing to migrate"; }
    "#,
        )
        .unwrap();

    probe_component(&mut world, id);
    engine.add_script(id, ast, "test.rhai".into());
    assert!(engine.scripts[&id].defines(Callback::PersistMigrate));
    // Should not panic, and with no store in scope migrates nothing
    engine.migrate_persistent_store(&mut world);
    engine.call_inits(&mut world);
    assert_eq!(probe_float(&world, id, "age"), 1.0, "on_init ran through");
}

#[test]
fn test_state_api_without_state_machine() {
    // current_state with null state_machine should return "playing" fallback
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let id = world.spawn("state_test").unwrap();

    world
        .set_component(
            id,
            "result",
            toml::Value::Table({
                let mut m = toml::map::Map::new();
                m.insert("state".into(), toml::Value::String(String::new()));
                m
            }),
        )
        .unwrap();

    let ast = engine
        .compile(
            r#"
        fn on_init() {
            let me = self_entity();
            let state = current_state();
            set_field(me, "result", "state", state);
        }
    "#,
        )
        .unwrap();

    engine.add_script(id, ast, "test.rhai".into());
    engine.call_inits(&mut world);

    let state = world
        .get_components(id)
        .unwrap()
        .get_field("result", "state")
        .unwrap()
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(state, "playing", "fallback state should be 'playing'");
}

#[test]
fn a_sticks_push_reaches_scripts_as_x_and_y() {
    // #1820: an axis2d action reads as #{x, y}; another action along x.
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let id = world.spawn("skier").unwrap();
    probe_component(&mut world, id);
    let ast = engine
        .compile(
            r#"
        fn on_update() {
            let me = self_entity();
            let lean = action_vec2("lean");
            set_field(me, "probe", "x", lean.x);
            set_field(me, "probe", "y", lean.y);
            set_field(me, "probe", "brake", action_vec2("brake").x);
            set_field(me, "probe", "none", action_vec2("none").y);
        }
    "#,
        )
        .unwrap();
    engine.add_script(id, ast, "skier.rhai".into());
    let mut input = InputSnapshot::default();
    input.action_vec2s.insert("lean".into(), (0.25, -0.5));
    input.action_values.insert("brake".into(), 0.75);
    engine.provide_context(input, 0.016, 0.0);
    engine.call_updates(&mut world);
    assert_eq!(probe_float(&world, id, "x"), 0.25);
    assert_eq!(probe_float(&world, id, "y"), -0.5);
    assert_eq!(probe_float(&world, id, "brake"), 0.75);
    assert_eq!(probe_float(&world, id, "none"), 0.0);
}
