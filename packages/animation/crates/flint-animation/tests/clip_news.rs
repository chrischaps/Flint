//! What a property clip says through the one news stream (ADR 0139 section
//! 8, #1656), held through `AnimationSystem` as the player steps it: each
//! event once a loop, and a one-shot's last event, then its end.

use flint_animation::animator;
use flint_animation::clip::{
    AnimationClip, AnimationEvent, AnimationTrack, Interpolation, Keyframe, TrackTarget,
};
use flint_animation::AnimationSystem;
use flint_core::components as comp;
use flint_ecs::FlintWorld;
use flint_runtime::RuntimeSystem;

fn clip(name: &str, duration: f64, events: &[(f64, &str)]) -> AnimationClip {
    let key = |time, y| Keyframe {
        time,
        value: [0.0, y, 0.0],
        in_tangent: None,
        out_tangent: None,
    };
    AnimationClip {
        name: name.into(),
        duration,
        tracks: vec![AnimationTrack {
            target: TrackTarget::Position,
            interpolation: Interpolation::Linear,
            keyframes: vec![key(0.0, 0.0), key(duration, 1.0)],
        }],
        events: events
            .iter()
            .map(|&(time, n)| AnimationEvent {
                time,
                event_name: n.into(),
            })
            .collect(),
    }
}

fn playing(world: &mut FlintWorld, name: &str, clip: &str, looping: bool) {
    let id = world.spawn(name).unwrap();
    let transform: toml::Value = toml::from_str("position = [0.0, 0.0, 0.0]").unwrap();
    world.set_component(id, comp::TRANSFORM, transform).unwrap();
    let mut comps = world.get_components_mut(id).unwrap();
    animator::write(&mut comps)
        .clip(clip)
        .playing(true)
        .looping(looping);
}

#[test]
fn a_property_one_shot_says_its_last_event_then_ends_and_a_loop_never_ends() {
    let mut world = FlintWorld::new();
    playing(&mut world, "door", "shut", false);
    playing(&mut world, "lantern", "swing", true);
    let mut system = AnimationSystem::new();
    system.add_property_clip(clip("shut", 0.8, &[(0.0, "creak"), (0.8, "thud")]));
    system.add_property_clip(clip("swing", 1.0, &[(0.5, "top")]));
    system.initialize(&mut world).unwrap();

    let mut heard = Vec::new();
    for step in 0..150 {
        system.update(&mut world, 1.0 / 60.0).unwrap();
        for e in system.drain_clip_events() {
            heard.push((
                step,
                world.get_name(e.entity_id).unwrap().to_string(),
                e.event,
            ));
        }
        for e in system.drain_clip_ends() {
            heard.push((
                step,
                world.get_name(e.entity_id).unwrap().to_string(),
                "(end)".into(),
            ));
        }
    }
    let door: Vec<_> = heard.iter().filter(|h| h.1 == "door").collect();
    let words: Vec<&str> = door.iter().map(|h| h.2.as_str()).collect();
    assert_eq!(words, ["creak", "thud", "(end)"], "{heard:?}");
    assert_eq!(door[1].0, door[2].0, "the thud and the end on one step");
    let lantern: Vec<_> = heard.iter().filter(|h| h.1 == "lantern").collect();
    assert_eq!(
        lantern.len(),
        3,
        "150 steps are 2.5 s: three swings past 0.5 s, no end"
    );
    assert!(lantern.iter().all(|h| h.2 == "top"));
}
