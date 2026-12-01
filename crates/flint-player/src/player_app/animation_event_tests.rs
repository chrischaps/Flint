//! A clip's events reach the entity's script, through the player (#1656,
//! ADR 0139 section 8): a property clip's `events` once a loop, and a
//! flipbook frame's `event` each time the frame is shown. Before #1656
//! `player::advance` found a property clip's events and `sync.rs` dropped
//! them, and a flipbook frame had no event to say.

use crate::player_app::scene_entry::SceneEntry;
use crate::player_app::PlayerApp;
use flint_core::project::{SchemaDirs, SchemaSource};
use flint_core::vfs::{self, MemorySource};
use std::sync::Arc;

/// A lantern that bobs once every half second and creaks a little past
/// halfway (0.27 s, off the 0.05 s steps' grid, so no boundary decides it).
const BOB: &str = r#"
name = "bob"
duration = 0.5

[[tracks]]
interpolation = "Linear"

[tracks.target]
type = "Position"

[[tracks.keyframes]]
time = 0.0
value = [0.0, 0.0, 0.0]

[[tracks.keyframes]]
time = 0.5
value = [0.0, 1.0, 0.0]

[[events]]
time = 0.27
event_name = "creak"
"#;

/// A four-frame walk whose second and fourth frames put a foot down.
const SHEET: &str = r#"
[animation.walk]
texture = "hero.png"
frame_size = [32, 32]
frames = [
    { col = 0, row = 0, duration_ms = 100 },
    { col = 1, row = 0, duration_ms = 100, event = "footstep" },
    { col = 2, row = 0, duration_ms = 100 },
    { col = 3, row = 0, duration_ms = 100, event = "footstep" },
]
"#;

const SCENE: &str = r#"
[scene]
name = "Lantern walk"

[entities.lantern.transform]
position = [0.0, 0.0, 0.0]

[entities.lantern.animator]
clip = "bob"
playing = true

[entities.lantern.probe]
heard = 0.0
last = ""

[entities.lantern.script]
source = "listen.rhai"

[entities.hero.transform]
position = [2.0, 0.0, 0.0]

[entities.hero.sprite]
mode = "sprite2d"
texture = "hero.png"

[entities.hero.animator]
clip = "walk"
playing = true

[entities.hero.probe]
heard = 0.0
last = ""
column = -1.0

[entities.hero.script]
source = "listen.rhai"
"#;

/// Counts what it hears and keeps the last, with the sheet's column the
/// sprite shows then (a hero only).
const LISTEN: &str = r#"
fn on_animation_event(clip, event) {
    let me = self_entity();
    set_field(me, "probe", "heard", get_field(me, "probe", "heard") + 1.0);
    set_field(me, "probe", "last", clip + ":" + event);
    if has_component(me, "sprite") {
        let rect = get_field(me, "sprite", "source_rect");
        set_field(me, "probe", "column", rect[0] / 32.0);
    }
}
"#;

fn app_in(scene: &str) -> PlayerApp {
    let registry = flint_schema::SchemaRegistry::new();
    let (world, file) = flint_scene::load_scene(scene, &registry).expect("the scene loads");
    let mut app = PlayerApp::new(world, scene.into(), false, None, None);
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
    app.core.clock.frame_step = Some(0.05);
    app.enter_scene(SceneEntry::Start)
        .expect("the scene starts");
    app
}

fn probe(app: &PlayerApp, entity: &str, field: &str) -> toml::Value {
    let id = app.core.world.get_id(entity).expect("the entity");
    app.core
        .world
        .get_components(id)
        .and_then(|c| c.get_field("probe", field))
        .cloned()
        .expect("the probe")
}

fn heard(app: &PlayerApp, entity: &str) -> f64 {
    flint_core::toml_util::toml_f64(&probe(app, entity, "heard")).expect("a count")
}

/// The issue's two tests: a property clip's event reaches the script once a
/// loop, and a flipbook frame's event reaches it each time the frame shows,
/// on the frame it shows.
#[test]
fn a_clips_events_reach_its_entitys_script() {
    let mut files = MemorySource::new();
    files.insert("game/flint.toml", "");
    files.insert("game/scenes/walk.scene.toml", SCENE);
    files.insert("game/scenes/animations/bob.anim.toml", BOB);
    files.insert("game/scenes/animations/hero.sprite.toml", SHEET);
    files.insert("game/scripts/listen.rhai", LISTEN);
    vfs::scoped(Arc::new(files), || {
        let mut app = app_in("game/scenes/walk.scene.toml");
        // A stepped clock's first tick is 0 s: 31 ticks are 30 steps, 1.5 s,
        // three loops of the lantern, passing 0.27, 0.77 and 1.27
        for _ in 0..31 {
            app.tick();
        }
        assert_eq!(heard(&app, "lantern"), 3.0, "once a loop");
        assert_eq!(probe(&app, "lantern", "last").as_str(), Some("bob:creak"));

        let hero = flint_player_has_flipbook();
        if hero {
            // Feet down at 0.1, 0.3, 0.5, 0.7, 0.9, 1.1, 1.3 and 1.5 s: the
            // last on this very tick, as the fourth frame (column 3) shows
            assert_eq!(heard(&app, "hero"), 8.0, "each time a foot goes down");
            assert_eq!(probe(&app, "hero", "last").as_str(), Some("walk:footstep"));
            assert_eq!(
                flint_core::toml_util::toml_f64(&probe(&app, "hero", "column")),
                Some(3.0),
                "heard while the frame that says it shows"
            );
        }
        let errors = app.core.script.errors().all();
        assert!(errors.is_empty(), "{errors:?}");
    });
}

/// Whether the run's launcher plays flipbooks (a build may leave them out).
fn flint_player_has_flipbook() -> bool {
    crate::packages::registry().has("flipbook")
}
