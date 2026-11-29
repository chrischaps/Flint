//! #1760: a scene that opens already running. Its first frame, after a
//! prewarm of N seconds, is the frame the same scene draws after N seconds
//! of play: what a script moved, what physics dropped, and the trail a
//! script-flown emitter leaves, and the frames after it too.
//!
//! The project is a `MemorySource`; no window, no GPU. The clock is stepped
//! (`--frame-step`), as a take's is.

use super::scene_entry::SceneEntry;
use super::PlayerApp;
use flint_core::project::{SchemaDirs, SchemaSource};
use flint_core::vfs::{self, MemorySource};
use std::sync::Arc;

/// Flies its entity round a circle by game time, and climbs by the frames'
/// steps: one reads `total_time()`, the other sums `delta_time()`.
const FLYER: &str = r#"
let climbed = 0.0;
fn on_update() {
    let t = total_time();
    climbed += delta_time() * 0.1;
    set_position(self_entity(), 4.0 * cos(t * 1.5), 1.0 + climbed, 4.0 * sin(t * 1.5));
}
"#;

const SCENE: &str = r#"[scene]
name = "Flight"
prewarm = PREWARM

[entities.floor.transform]
position = [0.0, -0.5, 0.0]
[entities.floor.rigidbody]
body_type = "static"
[entities.floor.collider]
shape = "box"
size = [20.0, 1.0, 20.0]

[entities.ball.transform]
position = [0.0, 6.0, 0.0]
[entities.ball.rigidbody]
body_type = "dynamic"
[entities.ball.collider]
shape = "sphere"
size = [1.0, 1.0, 1.0]

[entities.flyer.transform]
position = [4.0, 1.0, 0.0]
[entities.flyer.script]
source = "flyer.rhai"
[entities.flyer.particle_emitter]
emission_rate = 0.0
emission_per_meter = 8.0
lifetime_min = 3.0
lifetime_max = 3.0
speed_min = 0.0
speed_max = 0.2
gravity = [0.0, 0.0, 0.0]
max_particles = 2000
world_space = true
"#;

const STEP: f64 = 1.0 / 30.0;

fn game(prewarm: f64) -> MemorySource {
    let mut files = MemorySource::new();
    files.insert("game/flint.toml", "");
    files.insert(
        "game/scenes/flight.scene.toml",
        SCENE.replace("PREWARM", &format!("{prewarm:.1}")),
    );
    files.insert("game/scripts/flyer.rhai", FLYER);
    files
}

/// The scene started on a 1/30 s stepped clock, `flag` as `--prewarm`.
fn started(flag: Option<f64>) -> PlayerApp {
    let path = "game/scenes/flight.scene.toml";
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
    app.step_frames(Some(STEP), None);
    app.launch.prewarm = flag;
    app.enter_scene(SceneEntry::Start)
        .expect("the scene starts");
    app
}

/// What a frame shows of the game: each entity's position, and every
/// particle the emitters draw.
#[derive(Debug, PartialEq)]
struct Seen {
    at: f64,
    positions: Vec<(String, [f32; 3])>,
    particles: Vec<flint_particles::ParticleInstance>,
}

fn seen(app: &mut PlayerApp) -> Seen {
    let mut positions: Vec<(String, [f32; 3])> = ["ball", "flyer"]
        .iter()
        .map(|name| {
            let id = app.core.world.get_id(name).expect("the entity is there");
            let p = app
                .core
                .world
                .get_transform(id)
                .expect("it has a transform")
                .position;
            (name.to_string(), [p.x, p.y, p.z])
        })
        .collect();
    positions.sort_by(|a, b| a.0.cmp(&b.0));
    let particles = match super::frame::particles_mut(&mut app.core.resources) {
        Some(p) => {
            p.pack(None);
            p.as_any()
                .downcast_ref::<flint_particles::ParticleSystem>()
                .map(|s| s.sync.instance_data().to_vec())
                .unwrap_or_default()
        }
        None => Vec::new(),
    };
    Seen {
        at: app.core.clock.total_time,
        positions,
        particles,
    }
}

#[test]
fn a_prewarmed_scene_opens_on_the_frame_that_much_play_draws() {
    // Played: frame 1 at t = 0, frame 61 at t = 2 s
    let played: Vec<Seen> = vfs::scoped(Arc::new(game(0.0)), || {
        let mut app = started(None);
        let mut frames = Vec::new();
        for frame in 1..=66 {
            app.tick();
            if frame >= 61 {
                frames.push(seen(&mut app));
            }
        }
        frames
    });
    // Prewarmed 2 s: its frame 1 is the played run's frame 61
    let warmed: Vec<Seen> = vfs::scoped(Arc::new(game(2.0)), || {
        let mut app = started(None);
        let mut frames = Vec::new();
        for frame in 1..=6 {
            app.tick();
            if frame == 1 {
                assert!(
                    app.core.run_time().abs() < 1e-9,
                    "the run's clock reads 0 on the first frame drawn, not {}",
                    app.core.run_time()
                );
            }
            frames.push(seen(&mut app));
        }
        frames
    });
    let first = &warmed[0];
    assert!(
        (first.at - 2.0).abs() < 1e-9,
        "the game opens 2 s in, at {}",
        first.at
    );
    let ball = first.positions.iter().find(|(n, _)| n == "ball").unwrap().1;
    assert!(
        ball[1] < 1.0,
        "the ball fell to the floor in the prewarm: {ball:?}"
    );
    if super::super::packages::registry()
        .point::<flint_package::particles::Particles>()
        .is_some()
    {
        assert!(
            // 2 s at 6 m/s round the circle, 8 motes a metre: 96
            first.particles.len() >= 90,
            "the flyer's trail is drawn on frame 1: {} motes",
            first.particles.len()
        );
    }
    for (k, (w, p)) in warmed.iter().zip(&played).enumerate() {
        assert_eq!(
            w,
            p,
            "frame {} of the prewarmed run is frame {} of play",
            k + 1,
            k + 61
        );
    }
}

#[test]
fn the_flag_stands_in_for_the_scenes_prewarm_and_zero_turns_it_off() {
    vfs::scoped(Arc::new(game(2.0)), || {
        let mut off = started(Some(0.0));
        off.tick();
        assert_eq!(
            off.core.clock.total_time, 0.0,
            "--prewarm 0: the scene opens at its start"
        );

        let mut more = started(Some(1.0));
        more.tick();
        assert!((more.core.clock.total_time - 1.0).abs() < 1e-9);
        assert!(more.core.run_time().abs() < 1e-9);
    });
}

#[test]
fn a_scene_with_no_prewarm_opens_at_its_start() {
    vfs::scoped(Arc::new(game(0.0)), || {
        let mut app = started(None);
        app.tick();
        assert_eq!(app.core.clock.total_time, 0.0);
        assert_eq!(app.core.prewarmed, 0.0);
    });
}

#[test]
fn a_prewarm_drops_only_commands_a_capture_also_leaves_out() {
    // The headless host's list is held to every command by its own test, so
    // a name here that stopped being a command fails there
    for name in super::scene_prewarm::UNHEARD {
        assert!(
            super::headless_game::PRESENTATION_ONLY
                .iter()
                .any(|s| s.command == *name),
            "{name} is a command a capture leaves out too"
        );
    }
}
