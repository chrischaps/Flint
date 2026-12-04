//! A skeletal or node one-shot that reaches its end says so through the one
//! news stream (ADR 0139 section 8, #1685), held through `AnimationSystem`
//! as the player steps it and drains it: `drain_clip_ends` is what the
//! subsystem turns into `on_animation_end(clip)`. Before, both kinds dropped
//! what the clock said, so only property and flipbook one-shots were heard.
//!
//! A loop that wraps and a crossfade that settles say nothing, and a one-shot
//! a crossfade is already leaving says nothing either: the script chose what
//! plays next before it ended.

use flint_animation::animator;
use flint_animation::clip::Interpolation;
use flint_animation::track::{Key, Track};
use flint_animation::AnimationSystem;
use flint_core::components as comp;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_rig::node_clip::{NodeClip, NodeTrack};
use flint_rig::skeletal_clip::{JointCurve, JointTrack, SkeletalClip};
use flint_rig::skeleton::{JointPose, Skeleton};
use flint_rig::Rig;
use flint_runtime::RuntimeSystem;
use std::collections::HashMap;

const DT: f64 = 1.0 / 60.0;

const IDENT: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

fn one_joint() -> Skeleton {
    Skeleton {
        joint_names: vec!["root".into()],
        parents: vec![None],
        inverse_bind_matrices: vec![IDENT],
        parent_offsets: vec![None],
        local_poses: vec![JointPose::default()],
        posed: Vec::new(),
        rest_poses: vec![JointPose::default()],
        bone_matrices: vec![IDENT],
        global_matrices: vec![IDENT],
        posed: Vec::new(),
    }
}

fn skeletal(name: &str, duration: f64) -> SkeletalClip {
    SkeletalClip {
        name: name.into(),
        duration,
        joint_tracks: vec![JointTrack::translation(
            0,
            Interpolation::Linear,
            &[(0.0, [0.0; 3]), (duration, [1.0, 0.0, 0.0])],
        )],
    }
}

fn node(name: &str, duration: f64) -> NodeClip {
    NodeClip {
        name: name.into(),
        duration,
        node_tracks: vec![NodeTrack {
            node_name: "sail".into(),
            curve: JointCurve::Translation(Track::new(
                Interpolation::Linear,
                vec![Key::new(0.0, [0.0; 3]), Key::new(duration, [1.0, 0.0, 0.0])],
            )),
        }],
    }
}

/// A world with a skinned `hero` and a node-animated `mill` (whose `sail`
/// child its clips move), each with the animator given as TOML.
struct Stage {
    world: FlintWorld,
    system: AnimationSystem,
    hero: EntityId,
    mill: EntityId,
}

impl Stage {
    fn new(hero: &str, mill: &str) -> Self {
        let mut world = FlintWorld::new();
        let hero_id = world.spawn("hero").unwrap();
        world
            .set_component(hero_id, comp::ANIMATOR, toml::from_str(hero).unwrap())
            .unwrap();
        world
            .set_component(hero_id, comp::SKELETON, toml::from_str("").unwrap())
            .unwrap();
        let mill_id = world.spawn("mill").unwrap();
        let sail = world.spawn("sail").unwrap();
        world.set_parent(sail, mill_id).unwrap();
        world
            .set_component(mill_id, comp::ANIMATOR, toml::from_str(mill).unwrap())
            .unwrap();

        let mut system = AnimationSystem::new();
        system.add_skeletal_clip(skeletal("idle", 1.0));
        system.add_skeletal_clip(skeletal("attack", 0.5));
        system.add_skeleton(hero_id, one_joint());
        system.add_node_clip(node("turn", 1.0));
        system.add_node_clip(node("nod", 0.5));
        system.register_node_entity(mill_id, HashMap::from([("sail".to_string(), sail)]));
        system.initialize(&mut world).unwrap();
        Stage {
            world,
            system,
            hero: hero_id,
            mill: mill_id,
        }
    }

    /// `n` frames as the player steps them, and each end the subsystem
    /// would hand scripts: (frame, entity name, clip).
    fn frames(&mut self, n: usize) -> Vec<(usize, String, String)> {
        let mut heard = Vec::new();
        for frame in 0..n {
            self.system.update(&mut self.world, DT).unwrap();
            for end in self.system.drain_clip_ends() {
                let who = self.world.get_name(end.entity_id).unwrap().to_string();
                heard.push((frame, who, end.clip_name));
            }
        }
        heard
    }

    /// What `play_clip` writes.
    fn play_clip(&mut self, entity: EntityId, clip: &str) {
        let mut comps = self.world.get_components_mut(entity).unwrap();
        animator::write(&mut comps)
            .clip(clip)
            .playing(true)
            .no_blend();
    }

    /// What `crossfade` writes.
    fn crossfade(&mut self, entity: EntityId, clip: &str, seconds: f64) {
        let mut comps = self.world.get_components_mut(entity).unwrap();
        animator::write(&mut comps).blend(clip, seconds);
    }
}

fn names(heard: &[(usize, String, String)]) -> Vec<(&str, &str)> {
    heard
        .iter()
        .map(|(_, who, clip)| (who.as_str(), clip.as_str()))
        .collect()
}

const IDLE_LOOP: &str = "clip = \"idle\"\nplaying = true\nloop = true";
const TURN_LOOP: &str = "clip = \"turn\"\nplaying = true\nloop = true";

#[test]
fn a_skeletal_and_a_node_one_shot_each_end_once() {
    let mut stage = Stage::new(
        "clip = \"attack\"\nplaying = true\nloop = false",
        "clip = \"nod\"\nplaying = true\nloop = false",
    );
    // 1.5 s of two 0.5 s one-shots: 30 frames reach the end
    let heard = stage.frames(90);
    assert_eq!(
        names(&heard),
        [("hero", "attack"), ("mill", "nod")],
        "each ends once, in slot order: {heard:?}"
    );
    assert!(
        heard.iter().all(|h| (29..=30).contains(&h.0)),
        "as the clock reaches 0.5 s (float sums land on either side): {heard:?}"
    );

    // Replayed, each ends again
    stage.play_clip(stage.hero, "attack");
    stage.play_clip(stage.mill, "nod");
    let heard = stage.frames(90);
    assert_eq!(
        names(&heard),
        [("hero", "attack"), ("mill", "nod")],
        "{heard:?}"
    );
}

#[test]
fn a_loop_that_wraps_says_nothing() {
    let mut stage = Stage::new(IDLE_LOOP, TURN_LOOP);
    // 3.5 s of two 1 s loops: three wraps each
    let heard = stage.frames(210);
    assert!(heard.is_empty(), "{heard:?}");
}

#[test]
fn a_crossfade_that_settles_says_nothing() {
    let mut stage = Stage::new(IDLE_LOOP, TURN_LOOP);
    stage.frames(10);
    stage.crossfade(stage.hero, "attack", 0.2);
    // Before the 0.5 s attack can end: the 0.2 s fade settles alone
    let heard = stage.frames(20);
    assert!(heard.is_empty(), "the settle is not an end: {heard:?}");
    assert_eq!(
        stage
            .system
            .skeletal_playback_state(&stage.hero)
            .unwrap()
            .clip_name,
        "attack",
        "the fade settled"
    );
}

#[test]
fn a_skeletal_one_shot_ends_after_a_crossfade_into_it() {
    let mut stage = Stage::new(IDLE_LOOP, TURN_LOOP);
    {
        let mut comps = stage.world.get_components_mut(stage.hero).unwrap();
        animator::write(&mut comps).looping(false);
    }
    stage.crossfade(stage.hero, "attack", 0.2);
    let heard = stage.frames(90);
    assert_eq!(names(&heard), [("hero", "attack")], "{heard:?}");
}

#[test]
fn a_one_shot_a_crossfade_is_leaving_says_nothing() {
    let mut stage = Stage::new("clip = \"attack\"\nplaying = true\nloop = false", TURN_LOOP);
    stage.frames(20); // a third of a second into the 0.5 s attack
                      // A 0.5 s fade to idle: the attack reaches its end mid-fade
    stage.crossfade(stage.hero, "idle", 0.5);
    let heard = stage.frames(60);
    assert!(heard.is_empty(), "the script already chose idle: {heard:?}");
}
