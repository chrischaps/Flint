//! A script's callbacks against the one table (#700): a misspelt callback
//! is a load warning naming the one it was nearest, and a callback at a
//! count the engine doesn't call with is left out, never called.

use super::*;
use flint_core::callbacks::Callback;
use flint_ecs::FlintWorld;
use flint_runtime::GameEvent;
use std::sync::{Arc, Mutex};
use test_support::{probe_float, scripted};

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Load `source` as `cb.rhai` on an entity of `world`, returning its id and
/// what the load logged.
fn load(engine: &mut ScriptEngine, world: &mut FlintWorld, source: &str) -> (EntityId, String) {
    let id = scripted(world, "subject", "cb.rhai");
    let ast = engine.compile(source).unwrap();
    let log = Captured::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        engine.add_script(id, ast, "cb.rhai".into());
    });
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    (id, text)
}

#[test]
fn a_misspelt_callback_is_a_load_warning_naming_the_nearest() {
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let (id, log) = load(
        &mut engine,
        &mut world,
        "fn on_updte() {}\nfn on_colision(other) {}\nfn onInit() {}",
    );
    assert!(
        log.contains("cb.rhai): `fn on_updte` is not a callback, and nothing in this script calls it (did you mean `on_update`?)"),
        "{log}"
    );
    assert!(log.contains("(did you mean `on_collision`?)"), "{log}");
    assert!(
        log.contains("`fn onInit`") && log.contains("(did you mean `on_init`?)"),
        "{log}"
    );
    assert!(Callback::ALL
        .into_iter()
        .all(|c| !engine.scripts[&id].defines(c)));
}

#[test]
fn a_helper_named_like_a_callback_is_left_alone() {
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    // Called, called by name, a function pointer: each a helper, not a typo.
    // `on_spawn` is no callback's typo at all.
    let (_, log) = load(
        &mut engine,
        &mut world,
        r#"
        fn on_inits() {}
        fn on_updat() {}
        fn on_actions(a) {}
        fn on_spawn() {}
        fn on_init() { on_inits(); call("on_updat"); let f = Fn("on_actions"); f.call("x"); }
        "#,
    );
    assert!(!log.contains("not a callback"), "{log}");
}

#[test]
fn a_cue_callback_at_the_wrong_count_warns_and_is_never_called() {
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let (id, log) = load(
        &mut engine,
        &mut world,
        r#"fn on_sequence_cue(seq) { set_field(self_entity(), "probe", "lx", 1.0); }"#,
    );
    assert!(
        log.contains("`fn on_sequence_cue` has 1 parameter; the engine calls it with 2, so it never runs (`fn on_sequence_cue(sequence, cue)`)"),
        "{log}"
    );
    assert!(!engine.scripts[&id].defines(Callback::SequenceCue));
    let cue = (id, "door".to_string(), "open".to_string());
    engine.call_sequence_cues(&mut world, std::slice::from_ref(&cue));
    assert_eq!(probe_float(&world, id, "lx"), -1.0, "not called");

    // At the right count it is called, with both arguments
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let (id, log) = load(
        &mut engine,
        &mut world,
        r#"fn on_sequence_cue(seq, cue) {
            if seq == "door" && cue == "open" { set_field(self_entity(), "probe", "lx", 2.0); }
        }"#,
    );
    assert!(!log.contains("warning"), "{log}");
    let cue = (id, cue.1, cue.2);
    engine.call_sequence_cues(&mut world, std::slice::from_ref(&cue));
    assert_eq!(probe_float(&world, id, "lx"), 2.0);
}

/// A one-shot's end reaches the entity's own script as
/// `on_animation_end(clip)`, whichever kind of clip ended (the animation
/// package hands the kernel plain `(entity, clip)` pairs since #1620), and
/// never another entity's.
#[test]
fn an_animation_end_reaches_its_entitys_script_with_the_clip() {
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let (id, log) = load(
        &mut engine,
        &mut world,
        r#"fn on_animation_end(clip) {
            if clip == "jump" { set_field(self_entity(), "probe", "lx", 3.0); }
        }"#,
    );
    assert!(!log.contains("warning"), "{log}");
    let other = world.spawn("bystander").unwrap();
    engine.call_animation_ends(&mut world, &[(other, "jump".to_string())]);
    assert_eq!(probe_float(&world, id, "lx"), -1.0, "not another entity's");
    engine.call_animation_ends(&mut world, &[(id, "jump".to_string())]);
    assert_eq!(probe_float(&world, id, "lx"), 3.0);
}

/// A clip's event reaches the entity's own script as
/// `on_animation_event(clip, event)` (#1656), and never another entity's.
#[test]
fn an_animation_event_reaches_its_entitys_script_with_clip_and_event() {
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let (id, log) = load(
        &mut engine,
        &mut world,
        r#"fn on_animation_event(clip, event) {
            if clip == "walk" && event == "footstep" { set_field(self_entity(), "probe", "lx", 4.0); }
        }"#,
    );
    assert!(!log.contains("warning"), "{log}");
    assert!(engine.scripts[&id].defines(Callback::AnimationEvent));
    let other = world.spawn("bystander").unwrap();
    let heard = |e| (e, "walk".to_string(), "footstep".to_string());
    engine.call_animation_events(&mut world, &[heard(other)]);
    assert_eq!(probe_float(&world, id, "lx"), -1.0, "not another entity's");
    engine.call_animation_events(&mut world, &[heard(id)]);
    assert_eq!(probe_float(&world, id, "lx"), 4.0);
}

#[test]
fn an_update_with_a_parameter_is_not_called_every_frame() {
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let (id, log) = load(
        &mut engine,
        &mut world,
        r#"fn on_update(dt) { set_field(self_entity(), "probe", "ty", 1.0); }"#,
    );
    assert!(log.contains("delta_time() is the frame's step"), "{log}");
    engine.call_updates(&mut world);
    assert_eq!(probe_float(&world, id, "ty"), -1.0);
}

#[test]
fn an_overload_at_the_right_count_is_the_callback() {
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let (id, log) = load(
        &mut engine,
        &mut world,
        r#"
        fn on_update(dt) { set_field(self_entity(), "probe", "ty", dt); }
        fn on_update() { on_update(3.0); }
        "#,
    );
    assert!(!log.contains("warning"), "{log}");
    engine.call_updates(&mut world);
    assert_eq!(probe_float(&world, id, "ty"), 3.0);
}

#[test]
fn a_reload_fixes_or_breaks_a_callback() {
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let (id, _) = load(&mut engine, &mut world, "fn on_updte() {}");
    assert!(!engine.scripts[&id].defines(Callback::Update));
    let fixed = engine.compile("fn on_update() {}").unwrap();
    engine.scripts.get_mut(&id).unwrap().hot_reload(fixed);
    assert!(engine.scripts[&id].defines(Callback::Update));
    let broken = engine.compile("fn on_update(dt) {}").unwrap();
    engine.scripts.get_mut(&id).unwrap().hot_reload(broken);
    assert!(!engine.scripts[&id].defines(Callback::Update));
}

/// `on_collision(other, contact)` (#1772): a script that takes the contact
/// reads where and how hard, its normal pushing it away from the other; one
/// that takes only `other` is called as it always was; three parameters is
/// no count the engine calls with.
#[test]
fn a_collision_callback_takes_the_contact_when_it_asks_for_it() {
    let mut engine = ScriptEngine::new();
    let mut world = FlintWorld::new();
    let (ball, log) = load(
        &mut engine,
        &mut world,
        r#"fn on_collision(other, contact) {
            let me = self_entity();
            set_field(me, "probe", "lx", contact.impulse);
            set_field(me, "probe", "ty", contact.ny);
            set_field(me, "probe", "coh", contact.x);
        }"#,
    );
    assert!(!log.contains("warning"), "{log}");
    assert_eq!(engine.scripts[&ball].takes(Callback::Collision), Some(2));

    let bar = scripted(&mut world, "bar", "bar.rhai");
    let ast = engine
        .compile(r#"fn on_collision(other) { set_field(self_entity(), "probe", "npulses", 1.0); }"#)
        .unwrap();
    engine.add_script(bar, ast, "bar.rhai".into());
    assert_eq!(engine.scripts[&bar].takes(Callback::Collision), Some(1));

    // The physics side: the ball (a) landed on the bar (b), the normal from
    // a towards b pointing down
    let contact = flint_runtime::Contact {
        point: [1.5, 0.0, -2.0],
        normal: [0.0, -1.0, 0.0],
        impulse: 3.25,
    };
    let events = [GameEvent::CollisionStarted {
        entity_a: ball,
        entity_b: bar,
        contact: Some(contact),
    }];
    engine.process_events(&events, &mut world);
    assert_eq!(probe_float(&world, ball, "lx"), 3.25);
    assert_eq!(
        probe_float(&world, ball, "ty"),
        1.0,
        "pushed up, off the bar"
    );
    assert_eq!(probe_float(&world, ball, "coh"), 1.5);
    assert_eq!(
        probe_float(&world, bar, "npulses"),
        1.0,
        "the old form still runs"
    );

    // An event nothing measured reads as a contact of zeros
    let events = [GameEvent::CollisionStarted {
        entity_a: bar,
        entity_b: ball,
        contact: None,
    }];
    engine.process_events(&events, &mut world);
    assert_eq!(probe_float(&world, ball, "lx"), 0.0);

    let (mut engine, mut world) = (ScriptEngine::new(), FlintWorld::new());
    let (id, log) = load(&mut engine, &mut world, "fn on_collision(a, b, c) {}");
    assert!(
        log.contains("`fn on_collision` has 3 parameters; the engine calls it with 1 or 2, so it never runs (`fn on_collision(other_id, contact)`)"),
        "{log}"
    );
    assert!(!engine.scripts[&id].defines(Callback::Collision));
}
