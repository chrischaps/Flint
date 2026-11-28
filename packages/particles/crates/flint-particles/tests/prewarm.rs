//! Prewarm (#1728): an effect placed already `prewarm` seconds old.
//!
//! What a prewarm promises is that the instance's first frame is the frame
//! that many seconds of fixed-step play would have drawn, with the same
//! seed, and that the caps and sub-emitters bind during it as in play. So
//! each test here runs the same scene twice, one prewarmed and one played,
//! and compares what they hand the renderer.

use flint_core::components::PARTICLE_EFFECT;
use flint_ecs::FlintWorld;
use flint_particles::sync::{prewarm_plan, PREWARM_DT};
use flint_particles::{
    EmitterConfig, ParticleEffect, ParticleInstance, ParticleSync, ParticleSystem, PrewarmDef,
};
use flint_scene::load_scene_string;
use flint_schema::SchemaRegistry;
use std::sync::Arc;

/// A flock in small: motes that live 1.5 to 2.5 s, stirred by a noise field
/// (which reads the clock, so a prewarm that ran on the wrong clock shows),
/// each dying into two sparks.
const FLOCK: &str = r#"
name = "flock"
[[emitters]]
name = "motes"
emission_rate = 90.0
lifetime = [1.5, 2.5]
max_particles = 1000
speed = [0.5, 1.5]
spread = 180.0
gravity = [0.0, 0.0, 0.0]
forces = [
  { kind = "noise", strength = 3.0, frequency = 0.6, speed = 0.8 },
  { kind = "vortex", strength = 0.7 },
]
on_death = { emitter = "sparks", count = 2 }

[[emitters]]
name = "sparks"
emission_rate = 0.0
lifetime = 0.4
max_particles = 1000
speed = 2.0
"#;

fn effect(text: &str) -> Arc<ParticleEffect> {
    Arc::new(ParticleEffect::from_toml_str(text, "flock.particles.toml").unwrap())
}

/// A world with the effect on an entity named `flock`, the component's
/// keys being `extra`.
fn world(extra: &str) -> FlintWorld {
    let mut world = FlintWorld::new();
    let id = world.spawn("flock").unwrap();
    let table: toml::Value = toml::from_str(&format!("effect = \"flock\"\n{extra}")).unwrap();
    world.set_component(id, PARTICLE_EFFECT, table).unwrap();
    world
}

fn system(text: &str) -> ParticleSystem {
    let mut system = ParticleSystem::new();
    system.sync.register_effect(effect(text));
    system
}

/// What the renderer is handed, unsorted (so the order is the pools').
fn drawn(system: &mut ParticleSystem) -> Vec<ParticleInstance> {
    system.pack(None);
    system.sync.instance_data().to_vec()
}

fn steps(seconds: f32) -> u32 {
    (seconds / PREWARM_DT).round() as u32
}

#[test]
fn a_prewarmed_first_frame_is_the_frame_that_much_play_draws() {
    let warm_world = world("prewarm = 3.0");
    let mut warm = system(FLOCK);
    // Placed: the load's sync. No step has run, yet it is three seconds in
    warm.sync.sync_from_world(&warm_world);
    let first = drawn(&mut warm);
    assert!(first.len() > 200, "{} alive", first.len());

    let played_world = world("");
    let mut played = system(FLOCK);
    for _ in 0..steps(3.0) {
        played.step(&played_world, PREWARM_DT);
    }
    assert_eq!(
        first,
        drawn(&mut played),
        "the prewarmed frame is three seconds of play, bit for bit"
    );

    // And it goes on as that instance would: its clock runs three seconds
    // ahead, so the noise it samples is the one play samples
    for _ in 0..30 {
        warm.step(&warm_world, PREWARM_DT);
        played.step(&played_world, PREWARM_DT);
    }
    let (a, b) = (drawn(&mut warm), drawn(&mut played));
    assert_eq!(a.len(), b.len());
    let worst = a
        .iter()
        .zip(&b)
        .flat_map(|(a, b)| (0..3).map(move |i| (a.pos_size[i] - b.pos_size[i]).abs()))
        .fold(0.0, f32::max);
    assert!(worst < 1e-3, "drifted {worst} m in half a second");
}

#[test]
fn sub_emitters_fire_during_the_prewarm() {
    let mut warm = system(FLOCK);
    warm.sync.sync_from_world(&world("prewarm = 3.0"));
    let inst = warm.sync.instances().next().unwrap().1;
    // Motes live at most 2.5 s, so by 3 s some have died into sparks
    assert!(inst.emitters[1].pool.alive_count() > 0, "no sparks");
    assert_eq!(inst.prewarm_seconds(), &[3.0, 3.0]);
}

#[test]
fn the_budgets_bind_during_the_prewarm_as_in_play() {
    // The effect's own cap
    let capped = FLOCK.replace("name = \"flock\"", "name = \"flock\"\nbudget = 60");
    let mut warm = system(&capped);
    warm.sync.sync_from_world(&world("prewarm = 3.0"));
    assert_eq!(warm.sync.total_alive(), 60);

    let mut played = system(&capped);
    let w = world("");
    for _ in 0..steps(3.0) {
        played.step(&w, PREWARM_DT);
    }
    assert_eq!(drawn(&mut warm), drawn(&mut played));

    // The system's
    let mut warm = system(FLOCK);
    warm.sync.set_budget(45);
    warm.sync.sync_from_world(&world("prewarm = 3.0"));
    assert_eq!(warm.sync.total_alive(), 45);
}

#[test]
fn true_is_the_longest_lifetime() {
    let mut warm = system(FLOCK);
    warm.sync.sync_from_world(&world("prewarm = true"));
    let inst = warm.sync.instances().next().unwrap().1;
    assert_eq!(inst.prewarm_seconds(), &[2.5, 2.5]);
    assert!((inst.time_offset() - 2.5).abs() < 1e-3);
}

#[test]
fn an_effect_and_its_emitters_say_their_own_prewarm() {
    // An intro burst beside the ambience: the effect warms every emitter
    // naming none, and the intro says 0, so it fires on the first frame
    let text = r#"
name = "flock"
prewarm = 2.0
[[emitters]]
name = "motes"
emission_rate = 50.0
lifetime = 1.0
[[emitters]]
name = "intro"
emission_rate = 0.0
burst_count = 12
lifetime = 0.5
looping = false
duration = 0.1
prewarm = 0
"#;
    let mut warm = system(text);
    let w = world("");
    warm.sync.sync_from_world(&w);
    let alive = |s: &ParticleSystem, i: usize| {
        s.sync.instances().next().unwrap().1.emitters[i]
            .pool
            .alive_count()
    };
    assert!(alive(&warm, 0) > 30, "the motes are warm");
    assert_eq!(alive(&warm, 1), 0, "the intro has not fired");
    warm.step(&w, PREWARM_DT);
    assert_eq!(alive(&warm, 1), 12, "the intro fires on the first frame");

    // The component's prewarm stands in for the effect's
    let mut over = system(text);
    over.sync.sync_from_world(&world("prewarm = false"));
    assert_eq!(over.sync.total_alive(), 0);
}

#[test]
fn a_sub_emitter_runs_as_long_as_its_parent() {
    let configs: Vec<EmitterConfig> = effect(FLOCK).resolve_all().unwrap();
    // Only the motes ask; the sparks they die into must run with them
    let mut configs = configs;
    configs[0].prewarm = Some(PrewarmDef::Seconds(4.0));
    assert_eq!(prewarm_plan(&configs, None), vec![4.0, 4.0]);
}

#[test]
fn play_effect_places_a_detached_effect_warm() {
    let mut sync = ParticleSync::new();
    sync.register_effect(effect(FLOCK));
    assert!(sync.spawn_effect_prewarmed(1, "flock", [0.0; 3], Some(PrewarmDef::Seconds(2.0))));
    assert!(sync.total_alive() > 100);
    // Without the argument the effect's own key (none) holds
    assert!(sync.spawn_effect(2, "flock", [5.0, 0.0, 0.0]));
    assert_eq!(
        sync.total_alive(),
        sync.instances().next().unwrap().1.alive()
    );
    // The effect's own key is honoured too
    let mut sync = ParticleSync::new();
    sync.register_effect(effect(
        &FLOCK.replace("name = \"flock\"", "name = \"flock\"\nprewarm = 2.0"),
    ));
    assert!(sync.spawn_effect(1, "flock", [0.0; 3]));
    assert!(sync.total_alive() > 100);
}

#[test]
fn a_restart_warms_again_and_a_stopped_effect_does_not() {
    let w = world("prewarm = 2.0");
    let mut warm = system(FLOCK);
    warm.sync.sync_from_world(&w);
    let first = drawn(&mut warm);
    for _ in 0..40 {
        warm.step(&w, PREWARM_DT);
    }
    warm.sync.restart_all();
    assert_eq!(drawn(&mut warm), first, "a restart is the same warm start");

    let mut stopped = system(FLOCK);
    stopped
        .sync
        .sync_from_world(&world("prewarm = 2.0\nautoplay = false"));
    assert_eq!(stopped.sync.total_alive(), 0);
}

#[test]
fn a_prewarm_that_is_not_one_is_said_at_its_key() {
    let bad = FLOCK.replace("name = \"sparks\"", "name = \"sparks\"\nprewarm = -1.0");
    let err = ParticleEffect::from_toml_str(&bad, "flock.particles.toml").unwrap_err();
    assert!(
        err.contains("emitter \"sparks\"") && err.contains("prewarm"),
        "{err}"
    );
    let bad = FLOCK.replace("name = \"flock\"", "name = \"flock\"\nprewarm = 500");
    let err = ParticleEffect::from_toml_str(&bad, "flock.particles.toml").unwrap_err();
    assert!(err.contains("prewarm"), "{err}");
    let bad = FLOCK.replace("name = \"flock\"", "name = \"flock\"\nprewarm = \"long\"");
    assert!(ParticleEffect::from_toml_str(&bad, "flock.particles.toml").is_err());
}

/// Through the real scene load, with the schemas: `prewarm` is a key both
/// components declare, so a scene that writes it loads without a word and
/// opens warm.
#[test]
fn a_scene_opens_warm() {
    let schemas =
        SchemaRegistry::load_from_directories(&["../../../../schemas", "../../schemas"]).unwrap();
    let scene = "[scene]\nname = \"t\"\n\n\
        [entities.flock.particle_effect]\neffect = \"flock\"\nprewarm = 3\n\n\
        [entities.fire.particle_emitter]\nemission_rate = 40.0\nlifetime = 1.0\nprewarm = true\n";
    let (world, _) = load_scene_string(scene, &schemas).unwrap();
    let mut system = system(FLOCK);
    system.sync.sync_from_world(&world);
    let warm: Vec<f32> = system
        .sync
        .instances()
        .map(|(_, i)| i.time_offset())
        .collect();
    assert_eq!(warm.len(), 2);
    assert!(warm.iter().all(|t| *t > 0.9), "{warm:?}");
}
