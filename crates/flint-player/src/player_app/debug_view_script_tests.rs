//! #1859: a script shows a package's debug view and stops showing it, as a
//! tour's station does when its camera arrives and leaves. The physics
//! view's lines are in the frame's world lines from the frame its call is
//! applied, and gone once it is turned off; `debug_view_shown` reads back
//! what was asked, the same call; a name that is no view is a script error
//! listing the views. Headless: no window, no GPU.

use super::scene_entry::SceneEntry;
use super::PlayerApp;
use flint_core::debug_view::ShownViews;
use flint_core::project::{SchemaDirs, SchemaSource};
use flint_core::vfs::{self, MemorySource};
use std::sync::Arc;

/// A floor and a ball: two bodies for the view to draw.
const SCENE: &str = r#"[scene]
name = "A station"

[entities.floor.transform]
position = [0, -0.25, 0]
[entities.floor.rigidbody]
body_type = "static"
[entities.floor.collider]
shape = "box"
size = [6, 0.5, 4]

[entities.ball.transform]
position = [0, 0.5, 0]
[entities.ball.rigidbody]
body_type = "dynamic"
[entities.ball.collider]
shape = "sphere"
size = [1, 1, 1]

[entities.director.script]
source = "director.rhai"
"#;

/// The view on as the camera arrives (frame 2), off as it leaves (frame 5),
/// each read back before and after the call.
const DIRECTOR: &str = r#"
let frame = 0;
fn on_update() {
    if frame == 2 {
        test_log("before_on", debug_view_shown("physics"));
        show_debug_view("physics", true);
        test_log("after_on", debug_view_shown("physics"));
    }
    if frame == 4 { test_log("held", debug_view_shown("physics")); }
    if frame == 5 {
        show_debug_view("physics", false);
        test_log("after_off", debug_view_shown("physics"));
    }
    frame += 1;
}
"#;

/// A script that names a view the run doesn't have.
const WRONG: &str = r#"
fn on_update() { show_debug_view("phyiscs", true); }
"#;

fn started(script: &str) -> PlayerApp {
    let path = "game/scenes/station.scene.toml";
    let mut files = MemorySource::new();
    files.insert("game/flint.toml", "[project]\nid = \"station\"\n");
    files.insert(path, SCENE);
    files.insert("game/scripts/director.rhai", script);
    vfs::scoped(Arc::new(files), || {
        let registry = flint_schema::SchemaRegistry::new();
        let (world, file) = flint_scene::load_scene(path, &registry).expect("the scene loads");
        let mut app = PlayerApp::new(world, path.into(), false, None, None);
        app.apply_scene_settings(&file);
        app.set_schemas(
            registry,
            SchemaDirs {
                dirs: Vec::new(),
                source: SchemaSource::Flags,
                dropped: Vec::new(),
                packages: None,
            },
        );
        app.core.clock.frame_step = Some(1.0 / 60.0);
        app.enter_scene(SceneEntry::Start)
            .expect("the scene starts");
        app
    })
}

#[test]
fn a_script_turns_the_physics_view_on_and_off_and_reads_it_back() {
    if crate::packages::lacks("physics") {
        eprintln!("skipped: this launcher has no physics package");
        return;
    }
    let mut app = started(DIRECTOR);
    let mut lines = Vec::new();
    for _ in 0..8 {
        app.tick();
        lines.push(app.hud.world_lines.len());
    }
    let shown = |app: &PlayerApp| {
        app.core
            .resources
            .get::<ShownViews>()
            .is_some_and(|s| s.shows("physics"))
    };
    assert!(!shown(&app), "off at the end");

    // Ticks 0 and 1 run frames 0 and 1 (the first tick starts the clock
    // and runs the scripts too): nothing shown. Frame 2's on_update asks,
    // and the drain after the steps applies it before the frame's lines
    // are gathered, so tick 2 draws the view; frame 5 turns it off.
    assert_eq!(
        &lines[..2],
        &[0, 0],
        "nothing drawn before the call: {lines:?}"
    );
    for (tick, n) in lines.iter().enumerate().take(5).skip(2) {
        assert!(*n > 0, "tick {tick} draws the view: {lines:?}");
    }
    assert_eq!(
        &lines[5..],
        &[0, 0, 0],
        "nothing drawn after it's off: {lines:?}"
    );

    let record = app.core.script.test_record();
    let read = |key: &str| record.logged.get(key).cloned();
    assert_eq!(read("before_on"), Some(false.into()));
    assert_eq!(
        read("after_on"),
        Some(true.into()),
        "the call reads back what it asked"
    );
    assert_eq!(read("held"), Some(true.into()));
    assert_eq!(read("after_off"), Some(false.into()));
    assert!(
        app.core.script.errors().is_empty(),
        "{:?}",
        app.core.script.errors().summary()
    );
}

#[test]
fn a_name_that_is_no_view_is_a_script_error_listing_the_views() {
    if crate::packages::lacks("physics") {
        eprintln!("skipped: this launcher has no physics package");
        return;
    }
    let mut app = started(WRONG);
    app.tick();
    let errors = app.core.script.errors();
    let error = errors.all().first().expect("the call is an error");
    assert!(
        error.message.contains("no debug view 'phyiscs'")
            && error.message.contains("physics (the physics package:"),
        "{}",
        error.message
    );
    assert!(app
        .core
        .resources
        .get::<ShownViews>()
        .is_none_or(|s| s.0.is_empty()));
}
