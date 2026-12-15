//! A collider made between steps meets a ray before the next step (#2269):
//! Rapier updates its query pipeline only inside a step, so physics
//! catches it up itself after a streamed tile's ground, a chunk's bodies
//! or the scene's own come in. Nothing new costs two length checks.

use super::*;
use flint_runtime::EventBus;

fn spawn(world: &mut FlintWorld, name: &str, text: &str) -> EntityId {
    let id = world.spawn(name).unwrap();
    let table: toml::Table = toml::from_str(text).unwrap();
    for (component, data) in table {
        world.set_component(id, &component, data).unwrap();
    }
    id
}

/// A static 1 m box standing on the ground at (x, z), its top 1 m up.
fn post(world: &mut FlintWorld, name: &str, x: f32, z: f32) -> EntityId {
    let text = format!(
        "[transform]\nposition = [{x:?}, 0.5, {z:?}]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [1.0, 1.0, 1.0]\n"
    );
    spawn(world, name, &text)
}

fn step(physics: &mut PhysicsSystem, world: &mut FlintWorld) {
    physics
        .fixed_update(world, 1.0 / 60.0, &mut EventBus::new())
        .unwrap();
}

/// A flat 40 m square of ground at `height`, centred on the origin: what a
/// streamed tile's grid hands physics.
fn ground(height: f32) -> StaticHeightfield {
    StaticHeightfield {
        columns: 5,
        rows: 5,
        heights: vec![height; 25],
        width: 40.0,
        depth: 40.0,
        origin: [-20.0, 0.0, -20.0],
    }
}

/// Where a ray straight down from 50 m over (x, z) meets something.
fn down(physics: &PhysicsSystem, x: f32, z: f32) -> Option<(EntityId, f32)> {
    physics
        .raycast([x, 50.0, z], [0.0, -1.0, 0.0], 100.0, None)
        .map(|hit| (hit.entity_id, 50.0 - hit.distance))
}

/// The issue's case: a tile's ground registered after the last step (the
/// frame `terrain_ready` is heard, with no step since). Rapier alone leaves
/// it out of rays until a step; caught up, the ray meets it where the step
/// would have put it, to the bit.
#[test]
fn ground_made_between_steps_meets_a_ray_before_the_next_step() {
    let mut world = FlintWorld::new();
    post(&mut world, "post", 15.0, 15.0);
    let tile = world.spawn("tile").unwrap();
    let mut physics = PhysicsSystem::new();
    physics.initialize(&mut world).unwrap();
    step(&mut physics, &mut world);
    assert_eq!(down(&physics, 0.0, 0.0), None, "no ground yet");

    physics.register_static_heightfield(tile, &ground(2.0), 0.5, 0.0);
    assert_eq!(
        down(&physics, 0.0, 0.0),
        None,
        "Rapier's pipeline holds the new ground back until a step"
    );
    assert!(physics.catch_up_queries(), "something to catch up on");
    let caught = down(&physics, 0.0, 0.0);
    assert_eq!(caught.map(|(e, _)| e), Some(tile));
    let y = caught.unwrap().1;
    assert!((y - 2.0).abs() < 1e-5, "met at {y}");

    step(&mut physics, &mut world);
    assert_eq!(
        down(&physics, 0.0, 0.0),
        caught,
        "the step agrees to the bit"
    );
}

/// A scene's colliders meet a ray in its first frame, before any step:
/// `initialize` catches the pipeline up. Before #2269 a ray then met
/// nothing (`nav_tests::ready` stepped once for it).
#[test]
fn a_scene_meets_a_ray_before_its_first_step() {
    let mut world = FlintWorld::new();
    let a = post(&mut world, "a", 0.0, 0.0);
    let mut physics = PhysicsSystem::new();
    physics.initialize(&mut world).unwrap();
    let hit = down(&physics, 0.0, 0.0);
    assert_eq!(hit.map(|(e, _)| e), Some(a));
    assert!((hit.unwrap().1 - 1.0).abs() < 1e-5, "{hit:?}");
    assert!(!physics.catch_up_queries(), "initialize caught up already");
}

/// A frame that adds nothing catches up on nothing, after a step and
/// after a catch-up alike.
#[test]
fn with_nothing_new_a_catch_up_does_nothing() {
    let mut world = FlintWorld::new();
    post(&mut world, "a", 0.0, 0.0);
    let mut physics = PhysicsSystem::new();
    physics.initialize(&mut world).unwrap();
    assert!(!physics.catch_up_queries());
    step(&mut physics, &mut world);
    assert!(!physics.catch_up_queries(), "the step caught up");
    let tile = world.spawn("tile").unwrap();
    physics.register_static_heightfield(tile, &ground(0.0), 0.5, 0.0);
    // A body made at a sync is in the step's own update
    step(&mut physics, &mut world);
    assert!(!physics.catch_up_queries(), "the step took the tile too");
}

/// What `refresh_surfaces` does to a rebaked tile, many times over among
/// many posts: the old ground removed, the new registered (Rapier reuses
/// the freed slot, so the old handle's index is the new one's), posts
/// taken away beside it. The catch-up takes the removed out before it
/// refits a leaf they shared, meets only what is there, and the next step
/// agrees with it ray for ray.
#[test]
fn ground_remade_and_posts_removed_between_steps_meet_rays_as_a_step_would() {
    let mut world = FlintWorld::new();
    let mut posts = Vec::new();
    for i in 0..48 {
        let (x, z) = ((i % 8) as f32 * 4.0 - 14.0, (i / 8) as f32 * 4.0 - 10.0);
        posts.push((post(&mut world, &format!("post{i}"), x, z), x, z));
    }
    let tile = world.spawn("tile").unwrap();
    let mut physics = PhysicsSystem::new();
    physics.register_static_heightfield(tile, &ground(0.0), 0.5, 0.0);
    physics.initialize(&mut world).unwrap();
    step(&mut physics, &mut world);

    let gone: Vec<_> = posts.iter().step_by(3).copied().collect();
    for round in 1..=3 {
        // The tile rebaked a metre lower each time, under the posts
        physics.remove_entity(tile);
        physics.register_static_heightfield(tile, &ground(-(round as f32)), 0.5, 0.0);
        if round == 1 {
            // As a chunk's unload: the entities go, then their bodies
            for &(id, _, _) in &gone {
                world.despawn(id).unwrap();
                physics.remove_entity(id);
            }
        }
        physics.catch_up_queries();

        let rays: Vec<_> = posts
            .iter()
            .map(|&(_, x, z)| down(&physics, x, z))
            .chain([down(&physics, 0.0, 0.0)])
            .collect();
        for (&(id, _, _), hit) in posts.iter().zip(&rays) {
            let (met, y) = hit.expect("a post or the ground under every ray");
            if gone.iter().any(|&(g, _, _)| g == id) {
                assert_eq!(met, tile, "a removed post is gone");
                assert!((y + round as f32).abs() < 1e-5, "the new ground, {y}");
            } else {
                assert_eq!(met, id);
            }
        }
        // Between the posts: the ground alone
        let open = rays.last().unwrap().unwrap();
        assert_eq!(open.0, tile);
        assert!((open.1 + round as f32).abs() < 1e-5, "{open:?}");

        step(&mut physics, &mut world);
        let stepped: Vec<_> = posts
            .iter()
            .map(|&(_, x, z)| down(&physics, x, z))
            .chain([down(&physics, 0.0, 0.0)])
            .collect();
        assert_eq!(stepped, rays, "round {round}: the step agrees");
    }
}

/// Cost (`--ignored --release`): 5,000 static posts and a tile's ground.
/// A catch-up with nothing new, a million times; then a tile remade and
/// caught up, against a step that would have caught up the same.
#[test]
#[ignore]
fn catch_up_cost() {
    let mut world = FlintWorld::new();
    for i in 0..5000 {
        let (x, z) = ((i % 100) as f32 * 0.4 - 20.0, (i / 100) as f32 * 0.8 - 20.0);
        post(&mut world, &format!("post{i}"), x, z);
    }
    let tile = world.spawn("tile").unwrap();
    let mut physics = PhysicsSystem::new();
    physics.register_static_heightfield(tile, &ground(0.0), 0.5, 0.0);
    physics.initialize(&mut world).unwrap();
    step(&mut physics, &mut world);

    let n = 1_000_000;
    let t = web_time::Instant::now();
    let mut any = false;
    for _ in 0..n {
        any |= std::hint::black_box(&mut physics).catch_up_queries();
    }
    let idle_ns = t.elapsed().as_nanos() as f64 / n as f64;
    assert!(!any);

    let mut remade = Vec::new();
    let mut steps = Vec::new();
    for round in 0..50 {
        physics.remove_entity(tile);
        physics.register_static_heightfield(tile, &ground(round as f32 * 0.01), 0.5, 0.0);
        let t = web_time::Instant::now();
        physics.catch_up_queries();
        remade.push(t.elapsed().as_secs_f64() * 1e6);
        let t = web_time::Instant::now();
        step(&mut physics, &mut world);
        steps.push(t.elapsed().as_secs_f64() * 1e6);
    }
    remade.sort_by(f64::total_cmp);
    steps.sort_by(f64::total_cmp);
    eprintln!(
        "nothing new: {idle_ns:.2} ns a catch-up; a tile remade among 5,000 posts: \
         catch-up median {:.1} us (min {:.1}), the step after {:.1} us",
        remade[25], remade[0], steps[25]
    );
}
