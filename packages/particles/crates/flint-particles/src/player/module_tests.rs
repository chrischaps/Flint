//! The `particle` module's reads through a script (#1726): the counts an
//! entity and a handle have alive, held against the F3 Particles panel's
//! rows over a stepped system, and a handle's life from its `play_effect`
//! to the step that removes it.

use super::module::{MODULE, PARTICLE_MODULE};
use super::panel::rows;
use super::subsystem::Particles;
use super::Particle;
use crate::{load_effect_from_str, ParticleSystem};
use flint_core::components as comp;
use flint_core::resources::Resources;
use flint_ecs::FlintWorld;
use flint_runtime::{GameStateMachine, PersistentStore};
use flint_script::context::ScriptCommand;
use flint_script::ScriptSystem;
use std::sync::Arc;

const SPARKS: &str = r#"
name = "sparks"
seed = 3

[[emitters]]
name = "sparks"
emission_rate = 80.0
max_particles = 200
lifetime = [0.6, 1.0]
speed = [1.5, 2.5]
direction = [0, 1, 0]

[[emitters]]
name = "embers"
emission_rate = 30.0
max_particles = 100
lifetime = [0.4, 0.8]
"#;

const STEP: f32 = 1.0 / 60.0;

/// A fountain in the world, a run with the sparks effect registered, and a
/// script system with the module enabled.
struct Run {
    system: ScriptSystem,
    world: FlintWorld,
    resources: Resources,
}

impl Run {
    fn new() -> Self {
        let mut system = ScriptSystem::new();
        system.declare_module(&PARTICLE_MODULE);
        system.set_enabled_modules(vec![MODULE]);
        let mut world = FlintWorld::new();
        let fountain = world.spawn("fountain").unwrap();
        let emitter: toml::Value =
            toml::from_str("emission_rate = 120.0\nlifetime_min = 0.5\nlifetime_max = 1.0")
                .unwrap();
        world
            .set_component(fountain, comp::PARTICLE_EMITTER, emitter)
            .unwrap();
        let mut particles = ParticleSystem::with_seed(1);
        let sparks = load_effect_from_str(SPARKS, "sparks").unwrap();
        particles.sync.register_effect(Arc::new(sparks));
        let mut resources = Resources::new();
        resources.insert(particles);
        Self {
            system,
            world,
            resources,
        }
    }

    /// One script call with the particles lent, as the player's frame
    /// lends them; its commands carried out after, as the subsystem does.
    fn eval<T: Clone + Send + Sync + 'static>(&mut self, script: &str) -> T {
        let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
        let out = {
            let _scope = self
                .system
                .state_scope(&mut sm, &mut store, &self.resources);
            self.system
                .with_world(&mut self.world, |rhai| rhai.eval::<T>(script))
                .unwrap()
        };
        let commands = self.system.drain_commands();
        // A run with none lent drops them, as a run without the package would
        if let Some(particles) = self.resources.get_mut::<ParticleSystem>() {
            for command in commands {
                if let ScriptCommand::Module(command) = command {
                    Particles::apply(particles, command.payload::<Particle>().unwrap());
                }
            }
        }
        out
    }

    fn step(&mut self, seconds: f32) {
        let particles = self.resources.get_mut::<ParticleSystem>().unwrap();
        particles.simulate_to(&self.world, seconds, STEP);
    }

    fn particles(&self) -> &ParticleSystem {
        self.resources.get::<ParticleSystem>().unwrap()
    }

    /// The panel's `alive` for the fountain and for detached `handle`.
    fn panel(&self, handle: i64) -> (Option<usize>, Option<usize>) {
        let rows = rows(&self.particles().sync, &self.world);
        let fountain = rows.iter().find(|r| r.label == "fountain").map(|r| r.alive);
        let effect = rows
            .iter()
            .find(|r| r.entity_id.is_none() && r.handle as i64 == handle)
            .map(|r| r.alive);
        (fountain, effect)
    }

    /// `[particle_count(fountain), effect_count(handle), effect_alive(handle)]`.
    fn read(&mut self, handle: i64) -> (i64, i64, bool) {
        let out: rhai::Array = self.eval(&format!(
            "[particle_count(get_entity(\"fountain\")), effect_count({handle}), \
             effect_alive({handle})]"
        ));
        (
            out[0].as_int().unwrap(),
            out[1].as_int().unwrap(),
            out[2].as_bool().unwrap(),
        )
    }
}

/// Played, the handle is alive at once (its play still a command); a second
/// on, both counts are the panel's; stopped, it lives while its particles
/// do, and the step that spends the last removes it.
#[test]
fn a_script_reads_the_counts_the_panel_shows() {
    let mut run = Run::new();
    let played: rhai::Array = run.eval(
        "let fx = play_effect(\"sparks\", 0.0, 0.5, 0.0); \
         [fx, effect_alive(fx), effect_count(fx)]",
    );
    let fx = played[0].as_int().unwrap();
    assert!(played[1].as_bool().unwrap(), "alive from its play_effect");
    assert_eq!(played[2].as_int().unwrap(), 0, "no particles before a step");

    run.step(1.0);
    let (fountain, effect, alive) = run.read(fx);
    let (panel_fountain, panel_effect) = run.panel(fx);
    assert!(fountain > 0 && effect > 0, "{fountain} {effect}");
    assert_eq!(
        Some(fountain as usize),
        panel_fountain,
        "the fountain's row"
    );
    assert_eq!(Some(effect as usize), panel_effect, "the effect's row");
    assert!(alive);
    // Across both of the effect's emitters, as the row counts them
    let inst = run
        .particles()
        .sync
        .instance(crate::InstanceKey::Detached(fx as u64))
        .unwrap();
    assert_eq!(inst.emitters.len(), 2);
    assert_eq!(effect as usize, inst.alive());

    let _: () = run.eval(&format!("stop_effect({fx})"));
    run.step(0.2);
    let (_, effect, alive) = run.read(fx);
    assert!(effect > 0 && alive, "sparks in flight keep it alive");
    assert_eq!(run.panel(fx).1, Some(effect as usize));

    run.step(2.0);
    let (fountain, effect, alive) = run.read(fx);
    assert_eq!((effect, alive), (0, false), "removed once spent");
    assert_eq!(run.panel(fx).1, None, "the panel's row is gone too");
    assert_eq!(Some(fountain as usize), run.panel(fx).0);
}

/// An effect that isn't there never lives past its frame, an entity with no
/// emitter counts none, and a call with no particles lent reads nothing.
#[test]
fn what_isnt_there_counts_none() {
    let mut run = Run::new();
    let fx: i64 = run.eval("play_effect(\"no_such\", 0.0, 0.0, 0.0)");
    let none: rhai::Array = run.eval(&format!(
        "[effect_alive({fx}), effect_count({fx}), effect_alive(-3), \
         particle_count(get_entity(\"fountain\"))]"
    ));
    assert!(!none[0].as_bool().unwrap(), "an unknown effect isn't alive");
    assert_eq!(none[1].as_int().unwrap(), 0);
    assert!(!none[2].as_bool().unwrap());
    assert_eq!(none[3].as_int().unwrap(), 0, "no step, no particles");

    let mut bare = Run::new();
    bare.resources = Resources::new();
    let fx: i64 = bare.eval("play_effect(\"sparks\", 0.0, 0.0, 0.0)");
    let out: rhai::Array = bare.eval(&format!(
        "[particle_count(get_entity(\"fountain\")), effect_count({fx}), effect_alive({fx})]"
    ));
    assert_eq!(out[0].as_int().unwrap(), 0);
    assert_eq!(out[1].as_int().unwrap(), 0);
    assert!(!out[2].as_bool().unwrap());
}
