//! The `ocean` module through a script: the flat sea without an ocean, a
//! moving one with, and the cached spectrum the same from call to call.

use super::{MODULE, OCEAN_MODULE};
use flint_ecs::FlintWorld;
use flint_runtime::InputState;
use flint_script::ScriptSystem;

fn system() -> ScriptSystem {
    let mut system = ScriptSystem::new();
    system.declare_module(&OCEAN_MODULE);
    system.set_enabled_modules(vec![MODULE]);
    system
}

fn eval(system: &mut ScriptSystem, world: &mut FlintWorld, src: &str) -> rhai::Map {
    system
        .with_world(world, |rhai| rhai.eval::<rhai::Map>(src))
        .unwrap()
}

#[test]
fn without_an_ocean_the_sea_is_flat_and_with_one_it_moves() {
    let mut system = system();
    let mut world = FlintWorld::new();
    let flat = eval(
        &mut system,
        &mut world,
        "#{ h: ocean_height(3, 4), v: ocean_velocity_y(3.0, 4), n: ocean_normal(3, 4.0) }",
    );
    assert_eq!(flat["h"].as_float().unwrap(), 0.0);
    assert_eq!(flat["v"].as_float().unwrap(), 0.0);
    let n = flat["n"].clone().cast::<rhai::Map>();
    assert_eq!(n["y"].as_float().unwrap(), 1.0);

    let sea = world.spawn("sea").unwrap();
    world
        .set_field(sea, "ocean", "amplitude", toml::Value::Float(1.0))
        .unwrap();
    system.provide_context(&InputState::default(), &[], 2.5, 1.0 / 60.0);
    let heights: Vec<f64> = (0..8)
        .map(|i| {
            eval(
                &mut system,
                &mut world,
                &format!("#{{ h: ocean_height({}, 0) }}", i * 7),
            )["h"]
                .as_float()
                .unwrap()
        })
        .collect();
    assert!(
        heights.iter().any(|h| h.abs() > 1e-4),
        "a sea with waves: {heights:?}"
    );
    // The same point at the same time is the same height: the cached
    // spectrum is the one made from these parameters
    let again = eval(&mut system, &mut world, "#{ h: ocean_height(14, 0) }")["h"]
        .as_float()
        .unwrap();
    assert_eq!(again, heights[2]);
}

#[test]
fn a_build_that_never_enables_it_refuses_the_call() {
    let mut system = ScriptSystem::new();
    system.declare_module(&OCEAN_MODULE);
    let mut world = FlintWorld::new();
    let refused = system.with_world(&mut world, |rhai| rhai.eval::<f64>("ocean_height(0, 0)"));
    assert!(refused.is_err(), "{refused:?}");
}
