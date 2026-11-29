//! The walker pushes dynamic bodies (#1766): the issue's repro, stepped by
//! hand.

use super::tests::{spawn_from_toml, step};
use super::*;

/// The issue's repro: a player at the origin and a 1 m box 3 m ahead, on a
/// flat floor, with W held for `seconds`. `crate_body` is the box's
/// `rigidbody`, `controller` the player's `character_controller`. Returns
/// where the player and the box ended, along z, and the box's height.
fn walk_into_crate(crate_body: &str, controller: &str, seconds: f64) -> (f32, f32, f32) {
    let mut world = FlintWorld::new();
    spawn_from_toml(
        &mut world,
        "floor",
        "[transform]\nposition = [0, -0.5, 0]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [200, 1, 200]",
    );
    let player = spawn_from_toml(
        &mut world,
        "player",
        &format!(
            "[transform]\nposition = [0, 1, 0]\n[rigidbody]\nbody_type = \"kinematic\"\n\
             [collider]\nshape = \"capsule\"\nsize = [0.6, 1.8, 0.6]\n\
             [character_controller]\n{controller}"
        ),
    );
    let block = spawn_from_toml(
        &mut world,
        "crate",
        &format!(
            "[transform]\nposition = [0, 0.5, 3]\n[rigidbody]\n{crate_body}\n\
             [collider]\nshape = \"box\"\nsize = [1, 1, 1]"
        ),
    );
    let mut sys = PhysicsSystem::new();
    sys.initialize(&mut world).unwrap();
    let mut cc = CharacterController::new();
    cc.enter(&world, &mut sys);
    let mut input = InputState::new();
    let dt = 1.0 / 60.0;
    for _ in 0..30 {
        cc.update(&input, &mut world, &mut sys, dt);
        step(&mut sys, &mut world, dt);
    }
    input.process_key_down(flint_runtime::parse_key_code("KeyW").unwrap());
    for _ in 0..(seconds / dt).round() as usize {
        cc.frame_input(&input, &world);
        cc.update(&input, &mut world, &mut sys, dt);
        step(&mut sys, &mut world, dt);
    }
    let p = world.get_transform(player).unwrap().position;
    let c = world.get_transform(block).unwrap().position;
    (p.z, c.z, c.y)
}

const DYNAMIC: &str = "body_type = \"dynamic\"";

#[test]
fn the_walker_pushes_a_crate_ahead_of_it() {
    // It stopped at 2.19 with the crate at 3.0 before #1766. Three seconds
    // at 5 m/s is 15 m, with the crate ahead all the way. (Held longer, the
    // round capsule slowly steers the box aside, as a ball would, and the
    // walker passes it at about 4 s.)
    let (player, block, height) = walk_into_crate(DYNAMIC, "", 3.0);
    assert!(block > 13.0, "the crate went ahead: z = {block}");
    assert!(
        player > 12.0,
        "the player walked on behind it: z = {player}"
    );
    assert!(block > player, "ahead of the player: {block} > {player}");
    assert!(height > 0.0, "and stayed on the floor: y = {height}");
}

#[test]
fn a_heavy_body_gives_way_less_than_a_light_one() {
    let (_, light, _) = walk_into_crate(DYNAMIC, "", 2.0);
    let (_, heavy, _) = walk_into_crate(&format!("{DYNAMIC}\nmass = 60.0"), "", 2.0);
    let (_, immovable, _) = walk_into_crate(&format!("{DYNAMIC}\nmass = 500.0"), "", 2.0);
    assert!(
        light > heavy + 1.0,
        "a 2 kg crate went further than a 61 kg one: {light} against {heavy}"
    );
    assert!(heavy > 3.2, "the 61 kg one still moved: z = {heavy}");
    // Its friction on the floor (0.5 x 501 kg x 9.81 = 2457 N) is more than
    // the walker's 400 N, so it holds like a wall
    assert!(
        (immovable - 3.0).abs() < 0.05,
        "a 501 kg block doesn't move: z = {immovable}"
    );
}

#[test]
fn push_force_zero_keeps_the_crate_a_wall() {
    let (player, block, _) = walk_into_crate(DYNAMIC, "push_force = 0", 4.0);
    assert!(
        (block - 3.0).abs() < 0.01,
        "the crate stays where it was: z = {block}"
    );
    assert!(
        player < 2.3,
        "and the player stops at its face: z = {player}"
    );
}

#[test]
fn static_and_kinematic_bodies_stay_walls() {
    for body in ["body_type = \"static\"", "body_type = \"kinematic\""] {
        let (player, block, _) = walk_into_crate(body, "", 2.0);
        assert!((block - 3.0).abs() < 1e-4, "{body}: z = {block}");
        assert!(player < 2.3, "{body}: the player stops at z = {player}");
    }
}

/// Two crates side by side, both in the walker's way: both move. Rapier
/// 0.22's own impulse solve clears its contacts per body and would push
/// only one.
#[test]
fn two_crates_side_by_side_both_give_way() {
    let mut world = FlintWorld::new();
    spawn_from_toml(
        &mut world,
        "floor",
        "[transform]\nposition = [0, -0.5, 0]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [200, 1, 200]",
    );
    spawn_from_toml(
        &mut world,
        "player",
        "[transform]\nposition = [0, 1, 0]\n[rigidbody]\nbody_type = \"kinematic\"\n\
         [collider]\nshape = \"capsule\"\nsize = [1.2, 1.8, 1.2]\n[character_controller]\n",
    );
    let crates: Vec<EntityId> = [-0.26, 0.26]
        .iter()
        .enumerate()
        .map(|(i, x)| {
            spawn_from_toml(
                &mut world,
                &format!("crate_{i}"),
                &format!(
                    "[transform]\nposition = [{x}, 0.25, 2]\n[rigidbody]\n{DYNAMIC}\n\
                     [collider]\nshape = \"box\"\nsize = [0.5, 0.5, 0.5]"
                ),
            )
        })
        .collect();
    let mut sys = PhysicsSystem::new();
    sys.initialize(&mut world).unwrap();
    let mut cc = CharacterController::new();
    cc.enter(&world, &mut sys);
    let mut input = InputState::new();
    let dt = 1.0 / 60.0;
    input.process_key_down(flint_runtime::parse_key_code("KeyW").unwrap());
    for _ in 0..60 {
        cc.update(&input, &mut world, &mut sys, dt);
        step(&mut sys, &mut world, dt);
    }
    for id in crates {
        let z = world.get_transform(id).unwrap().position.z;
        assert!(z > 2.5, "{}: z = {z}", world.get_name(id).unwrap_or("?"));
    }
}
