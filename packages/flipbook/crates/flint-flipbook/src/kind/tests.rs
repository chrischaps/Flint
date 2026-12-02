//! The flipbook kind against `sprite_sync`'s `advance_frame`, whose tests
//! are the spec (ADR 0139 section 6): a loop wraps, a one-shot stops on its
//! last frame and says so, a ping-pong turns at its ends; and every frame
//! lands on the step it landed on before #1620, at the frame rates games
//! run at.

use super::*;
use crate::clip::SpriteAnimFrame;
use flint_animation::animator::Animator;
use flint_animation::clip::AnimationClip;
use flint_animation::{AnimLayer, AnimationSystem, ClipEnd, PROPERTY};
use flint_runtime::RuntimeSystem;

fn clip(name: &str, loop_mode: LoopMode, durations: &[u32]) -> SpriteAnimClip {
    SpriteAnimClip {
        name: name.to_string(),
        texture: Some("sheet.png".to_string()),
        frame_width: 32,
        frame_height: 32,
        frames: durations
            .iter()
            .enumerate()
            .map(|(col, &duration_ms)| SpriteAnimFrame {
                col: col as u32,
                row: 0,
                duration_ms,
                event: None,
            })
            .collect(),
        loop_mode,
    }
}

/// A sprite whose animator plays `clip`.
fn sprite(world: &mut FlintWorld, clip: &str) -> EntityId {
    let id = world.spawn("hero").unwrap();
    let sprite: toml::Value = toml::from_str("mode = \"sprite2d\"").unwrap();
    world.set_component(id, comp::SPRITE, sprite).unwrap();
    let mut comps = world.get_components_mut(id).unwrap();
    animator::write(&mut comps).clip(clip).playing(true);
    id
}

/// The column the sprite shows (its frame's index: `col` is the frame's).
fn shown(world: &FlintWorld, id: EntityId) -> Option<usize> {
    let rect = world.view(id, comp::SPRITE).vec4("source_rect", [-1.0; 4]);
    (rect[0] >= 0.0).then_some(rect[0] as usize / 32)
}

fn system_with(clips: Vec<SpriteAnimClip>) -> AnimationSystem {
    let mut kind = FlipbookKind::new();
    for c in clips {
        kind.add_clip(c);
    }
    let mut system = AnimationSystem::new();
    system.add_kind(Box::new(kind));
    system
}

/// `sprite_sync`'s stepping before #1620, as it was: `f32` milliseconds a
/// frame, a frame's duration taken off as it advances. The spec the kind's
/// timing is held to.
fn old_frames(durations: &[u32], mode: LoopMode, dt: f64, steps: usize) -> Vec<usize> {
    let n = durations.len();
    let dt_ms = (dt * 1000.0) as f32;
    let (mut elapsed, mut index, mut direction, mut playing) = (0.0f32, 0usize, 1i64, true);
    let mut out = Vec::new();
    for _ in 0..steps {
        if playing {
            elapsed += dt_ms;
            while playing && elapsed >= durations[index] as f32 {
                elapsed -= durations[index] as f32;
                let next = index as i64 + direction;
                match mode {
                    LoopMode::Loop => index = if next >= n as i64 { 0 } else { next as usize },
                    LoopMode::PingPong => {
                        if next >= n as i64 {
                            direction = -1;
                            index = n - 2;
                        } else if next < 0 {
                            direction = 1;
                            index = 1;
                        } else {
                            index = next as usize;
                        }
                    }
                    LoopMode::Once => {
                        if next >= n as i64 {
                            playing = false;
                        } else {
                            index = next as usize;
                        }
                    }
                }
            }
        }
        out.push(index);
    }
    out
}

#[test]
fn a_loop_wraps_to_its_first_frame() {
    let mut world = FlintWorld::new();
    let id = sprite(&mut world, "walk");
    let mut system = system_with(vec![clip("walk", LoopMode::Loop, &[100; 4])]);
    system.initialize(&mut world).unwrap();
    let mut seen = Vec::new();
    for _ in 0..5 {
        system.update(&mut world, 0.1).unwrap();
        seen.push(shown(&world, id).unwrap());
    }
    assert_eq!(seen, [1, 2, 3, 0, 1]);
    assert!(Animator::of(&world, id).playing);
    assert!(system.drain_clip_ends().is_empty());
}

#[test]
fn a_one_shot_stops_on_its_last_frame_and_says_so() {
    let mut world = FlintWorld::new();
    let id = sprite(&mut world, "jump");
    let mut system = system_with(vec![clip("jump", LoopMode::Once, &[100; 4])]);
    system.initialize(&mut world).unwrap();
    for _ in 0..3 {
        system.update(&mut world, 0.1).unwrap();
    }
    assert_eq!(shown(&world, id), Some(3));
    assert!(system.drain_clip_ends().is_empty());
    system.update(&mut world, 0.1).unwrap();
    assert_eq!(shown(&world, id), Some(3), "it holds the last frame");
    let ends = system.drain_clip_ends();
    assert_eq!(
        ends,
        [ClipEnd {
            entity_id: id,
            clip_name: "jump".into()
        }]
    );
    assert!(!Animator::of(&world, id).playing, "the animator is told");
    system.update(&mut world, 0.1).unwrap();
    assert!(system.drain_clip_ends().is_empty(), "it ends once");

    // Played again, a finished one-shot replays from its start
    let mut comps = world.get_components_mut(id).unwrap();
    animator::write(&mut comps).playing(true);
    drop(comps);
    system.update(&mut world, 0.05).unwrap();
    assert_eq!(shown(&world, id), Some(0));
}

#[test]
fn a_ping_pong_turns_at_its_ends_without_showing_them_twice() {
    let mut world = FlintWorld::new();
    let id = sprite(&mut world, "sway");
    let mut system = system_with(vec![clip("sway", LoopMode::PingPong, &[100; 4])]);
    system.initialize(&mut world).unwrap();
    let mut seen = Vec::new();
    for _ in 0..8 {
        system.update(&mut world, 0.1).unwrap();
        seen.push(shown(&world, id).unwrap());
    }
    assert_eq!(seen, [1, 2, 3, 2, 1, 0, 1, 2]);
}

/// A pause holds its frame and resumes where it stood (it restarted before
/// #1620); the animator's `loop = false` plays any flipbook once.
#[test]
fn a_pause_resumes_and_loop_false_plays_once() {
    let mut world = FlintWorld::new();
    let id = sprite(&mut world, "walk");
    let mut system = system_with(vec![clip("walk", LoopMode::Loop, &[100; 4])]);
    system.initialize(&mut world).unwrap();
    system.update(&mut world, 0.25).unwrap();
    assert_eq!(shown(&world, id), Some(2));
    let set = |world: &mut FlintWorld, playing: bool| {
        let mut comps = world.get_components_mut(id).unwrap();
        animator::write(&mut comps).playing(playing);
    };
    set(&mut world, false);
    system.update(&mut world, 1.0).unwrap();
    assert_eq!(shown(&world, id), Some(2), "paused");
    set(&mut world, true);
    system.update(&mut world, 0.1).unwrap();
    assert_eq!(shown(&world, id), Some(3), "resumed, not restarted");

    let mut comps = world.get_components_mut(id).unwrap();
    animator::write(&mut comps).looping(false);
    drop(comps);
    system.update(&mut world, 0.1).unwrap();
    assert_eq!(shown(&world, id), Some(3));
    assert_eq!(system.drain_clip_ends().len(), 1);
}

/// Every frame lands on the step `advance_frame` put it on, at the steps
/// games run at, over a minute: the cursor's `f64` seconds would land some
/// a step apart (ADR 0139's risk), so the kind steps frames in `f32`
/// milliseconds as before.
#[test]
fn every_frame_lands_on_the_step_it_did_before() {
    let cases: &[(&[u32], LoopMode)] = &[
        (&[500, 500], LoopMode::Loop),
        (&[100, 100, 100, 100], LoopMode::Loop),
        (&[150, 200, 300], LoopMode::Once),
        (&[150, 200, 300], LoopMode::Loop),
        (&[120, 120, 120, 120], LoopMode::PingPong),
        (&[100, 100, 100], LoopMode::PingPong),
        (&[16, 33, 50, 67], LoopMode::Loop),
    ];
    for &fps in &[24.0, 30.0, 50.0, 60.0, 144.0] {
        let dt = 1.0 / fps;
        let steps = (60.0 * fps) as usize;
        for (durations, mode) in cases {
            let mut world = FlintWorld::new();
            let id = sprite(&mut world, "c");
            let mut system = system_with(vec![clip("c", mode.clone(), durations)]);
            system.initialize(&mut world).unwrap();
            let mut new = Vec::new();
            for _ in 0..steps {
                system.update(&mut world, dt).unwrap();
                new.push(shown(&world, id).unwrap());
            }
            let old = old_frames(durations, mode.clone(), dt, steps);
            let first = old.iter().zip(&new).position(|(a, b)| a != b);
            assert_eq!(first, None, "{fps} fps, {durations:?} {mode:?}");
        }
    }
}

/// The kind's clips by name, and a clip no kind knows plays nowhere.
#[test]
fn the_kind_knows_its_clips() {
    let mut kind = FlipbookKind::new();
    assert_eq!(kind.clip_count(), 0);
    kind.add_clip(clip("walk", LoopMode::Loop, &[100, 100]));
    assert_eq!(kind.clip_count(), 1);
    assert!(kind.has_clip("walk"));
    assert!(!kind.has_clip("run"));

    let mut world = FlintWorld::new();
    let id = sprite(&mut world, "run");
    let mut system = AnimationSystem::new();
    system.add_kind(Box::new(kind));
    system.follow(&world);
    assert!(system.state(&id).is_none());
}

/// A property clip of `name`, two seconds of nothing but its clock.
fn property(name: &str) -> AnimationClip {
    AnimationClip {
        name: name.into(),
        duration: 2.0,
        tracks: vec![],
        events: vec![],
    }
}

fn said(world: &FlintWorld) -> Vec<String> {
    let reports = world.read_reports().snapshot();
    reports.iter().map(|d| d.one_line()).collect()
}

/// A clip a flipbook and a property clip share plays once on a sprite, as
/// the flipbook (the sprite's shape says), and that is said once (#1671:
/// both played before). An entity with no sprite plays the property clip.
#[test]
fn a_clip_two_kinds_know_plays_as_one_and_is_reported_once() {
    let mut world = FlintWorld::new();
    let hero = sprite(&mut world, "walk");
    let lamp = world.spawn("lamp").unwrap();
    let mut comps = world.get_components_mut(lamp).unwrap();
    animator::write(&mut comps).clip("walk").playing(true);
    drop(comps);
    let mut system = system_with(vec![
        clip("walk", LoopMode::Loop, &[100; 4]),
        clip("jump", LoopMode::Loop, &[100; 4]),
    ]);
    system.add_property_clip(property("walk"));
    system.initialize(&mut world).unwrap();
    for _ in 0..5 {
        system.update(&mut world, 0.1).unwrap();
    }
    assert_eq!(system.playing_kind(&hero), Some(KIND));
    assert_eq!(shown(&world, hero), Some(1));
    assert_eq!(system.playing_kind(&lamp), Some(PROPERTY));
    assert_eq!(
        (system.playing_count(KIND), system.playing_count(PROPERTY)),
        (1, 1),
        "one playback an entity"
    );
    assert_eq!(
        said(&world),
        [
            "warning[shared-clip] entity 'hero' animator.clip: \"walk\" is a flipbook clip and a \
             property clip on this entity; the flipbook clip plays (an entity plays one clip at a \
             time: rename one of them)"
        ]
    );

    // Once: away and back says it no more, and a clip of one kind says nothing
    for clip in ["jump", "walk"] {
        let mut comps = world.get_components_mut(hero).unwrap();
        animator::write(&mut comps).clip(clip);
        drop(comps);
        system.update(&mut world, 0.1).unwrap();
    }
    assert_eq!(said(&world).len(), 1);
}

/// A flipbook composes no layers, so one written on its sprite is said once,
/// naming the field (#1671: it was carried in silence); an inactive slot
/// asks for nothing.
#[test]
fn a_layer_a_flipbook_cant_compose_is_reported_once() {
    let mut world = FlintWorld::new();
    let id = sprite(&mut world, "walk");
    let mut system = system_with(vec![clip("walk", LoopMode::Loop, &[100; 4])]);
    let layers = |world: &mut FlintWorld, clip: &str| {
        let mut comps = world.get_components_mut(id).unwrap();
        animator::write(&mut comps).layers(&[AnimLayer::new(clip, 1.0)]);
    };
    layers(&mut world, "");
    system.initialize(&mut world).unwrap();
    system.update(&mut world, 0.1).unwrap();
    assert!(said(&world).is_empty(), "an inactive slot");

    layers(&mut world, "wave");
    for _ in 0..3 {
        system.update(&mut world, 0.1).unwrap();
    }
    assert_eq!(
        said(&world),
        [
            "warning[layers-not-composed] entity 'hero' animator.layers: a flipbook clip composes \
             no layers; only \"walk\" plays (layers compose on a skeleton's clips; empty the list \
             to play the clip alone)"
        ]
    );
    assert_eq!(shown(&world, id), Some(0), "and the base clip plays on");
    assert!(system.state(&id).unwrap().layers.is_empty());
}

/// The one state moves between kinds with the clip: a property clip and a
/// flipbook on one sprite take turns, and the one that left is let go of,
/// so neither holds nor ends behind the other's back.
#[test]
fn a_new_clip_of_another_kind_takes_the_state_over() {
    let mut world = FlintWorld::new();
    let id = sprite(&mut world, "bob");
    let mut system = system_with(vec![clip("walk", LoopMode::Loop, &[100; 4])]);
    system.add_property_clip(property("bob"));
    system.initialize(&mut world).unwrap();
    let mut comps = world.get_components_mut(id).unwrap();
    animator::write(&mut comps).looping(false);
    drop(comps);
    system.update(&mut world, 1.95).unwrap();
    assert_eq!(system.property_state(&id).unwrap().time, 1.95);

    // Half a step from the property clip's end: cut to the flipbook, it
    // never gets there, so it neither ends nor writes itself back
    let play = |world: &mut FlintWorld, clip: &str| {
        let mut comps = world.get_components_mut(id).unwrap();
        animator::write(&mut comps).clip(clip).looping(true);
    };
    play(&mut world, "walk");
    system.update(&mut world, 0.1).unwrap();
    assert_eq!(system.playing_kind(&id), Some(KIND));
    assert_eq!(shown(&world, id), Some(1), "from its start");
    assert!(system.drain_clip_ends().is_empty());
    assert_eq!(Animator::of(&world, id).clip, "walk");

    play(&mut world, "bob");
    system.update(&mut world, 0.25).unwrap();
    assert_eq!(system.property_state(&id).unwrap().time, 0.25);
    system.update(&mut world, 0.25).unwrap();
    assert_eq!(shown(&world, id), Some(1), "the flipbook holds its frame");

    play(&mut world, "walk");
    system.update(&mut world, 0.05).unwrap();
    assert_eq!(
        shown(&world, id),
        Some(0),
        "and starts again when it's back"
    );

    // A clip no kind knows leaves what plays playing
    play(&mut world, "nowhere");
    system.update(&mut world, 0.1).unwrap();
    assert_eq!(system.playing_kind(&id), Some(KIND));
    assert_eq!(shown(&world, id), Some(1));

    // An entity that is gone keeps no playback
    world.despawn(id).unwrap();
    system.update(&mut world, 0.1).unwrap();
    assert!(system.state(&id).is_none());
}

/// An old scene's `sprite_animator`, which the animator reads for one
/// release, still plays, and is the component told when a one-shot ends.
#[test]
fn a_retired_sprite_animator_still_plays() {
    let mut world = FlintWorld::new();
    let id = world.spawn("hero").unwrap();
    let sprite: toml::Value = toml::from_str("mode = \"sprite2d\"").unwrap();
    world.set_component(id, comp::SPRITE, sprite).unwrap();
    let old: toml::Value = toml::from_str("clip = \"jump\"\nplaying = true\nspeed = 2.0").unwrap();
    world.set_component(id, comp::SPRITE_ANIMATOR, old).unwrap();
    let mut system = system_with(vec![clip("jump", LoopMode::Once, &[100; 3])]);
    system.initialize(&mut world).unwrap();
    system.update(&mut world, 0.1).unwrap();
    assert_eq!(shown(&world, id), Some(2), "at speed 2");
    system.update(&mut world, 0.1).unwrap();
    assert_eq!(system.drain_clip_ends().len(), 1);
    assert!(world
        .get_components(id)
        .unwrap()
        .get(comp::ANIMATOR)
        .is_none());
    assert_eq!(
        world.view(id, comp::SPRITE_ANIMATOR).bool("playing", true),
        false
    );
}

/// A clip on `sheet`, or on the sprite's own sheet with `None`.
fn clip_on(name: &str, sheet: Option<&str>) -> SpriteAnimClip {
    SpriteAnimClip {
        texture: sheet.map(str::to_string),
        ..clip(name, LoopMode::Loop, &[100, 100])
    }
}

/// The sheet the sprite draws from.
fn worn(world: &FlintWorld, id: EntityId) -> String {
    world.view(id, comp::SPRITE).str("texture", "").to_string()
}

/// A clip on a second sheet draws from it (#1657): its sheet goes on the
/// sprite when it starts and again when the sprite switches back to it; a
/// clip that names no sheet leaves the sprite's own, a palette swap
/// included, and so does a clip whose sheet the sprite already wears.
#[test]
fn a_clip_on_a_second_sheet_puts_it_on_the_sprite_when_it_starts() {
    let mut world = FlintWorld::new();
    let id = sprite(&mut world, "walk");
    world
        .get_components_mut(id)
        .unwrap()
        .set_field(comp::SPRITE, "texture", "walk.png".into());
    let mut system = system_with(vec![
        clip_on("walk", Some("walk.png")),
        clip_on("attack", Some("attack.png")),
        clip_on("wave", None),
    ]);
    system.initialize(&mut world).unwrap();
    let mark = world.write_mark();
    system.update(&mut world, 0.0).unwrap();
    assert_eq!(worn(&world, id), "walk.png", "the sheet it wore already");
    // The first frame wrote the rectangle, and no texture it had
    assert_eq!(world.written_since(mark).unwrap().count(), 1);

    let play = |world: &mut FlintWorld, clip: &str| {
        let mut comps = world.get_components_mut(id).unwrap();
        animator::write(&mut comps).clip(clip);
    };
    play(&mut world, "attack");
    system.update(&mut world, 0.05).unwrap();
    assert_eq!(worn(&world, id), "attack.png", "the attack's own sheet");
    assert_eq!(shown(&world, id), Some(0), "from its first frame");

    // A palette swap mid-clip holds: the clip has started already
    world.get_components_mut(id).unwrap().set_field(
        comp::SPRITE,
        "texture",
        "attack_red.png".into(),
    );
    system.update(&mut world, 0.1).unwrap();
    assert_eq!(shown(&world, id), Some(1));
    assert_eq!(worn(&world, id), "attack_red.png");

    // A clip with no sheet of its own draws on what the sprite wears
    play(&mut world, "wave");
    system.update(&mut world, 0.05).unwrap();
    assert_eq!(worn(&world, id), "attack_red.png");

    play(&mut world, "walk");
    system.update(&mut world, 0.05).unwrap();
    assert_eq!(worn(&world, id), "walk.png", "back to the walk's sheet");
}

/// The sheets the clips name are the kind's textures, each once, which
/// the animation package loads with the scene's.
#[test]
fn the_kinds_textures_are_its_clips_sheets() {
    let system = system_with(vec![
        clip_on("walk", Some("hero.png")),
        clip_on("run", Some("hero.png")),
        clip_on("attack", Some("attack.png")),
        clip_on("wave", None),
    ]);
    assert_eq!(system.textures(), ["attack.png", "hero.png"]);
    assert!(FlipbookKind::new().textures().is_empty());
}

/// `clip` with `event` on the frames at `at`.
fn saying(mut clip: SpriteAnimClip, event: &str, at: &[usize]) -> SpriteAnimClip {
    for &i in at {
        clip.frames[i].event = Some(event.to_string());
    }
    clip
}

/// The events each update said, update by update.
fn heard_over(
    world: &mut FlintWorld,
    system: &mut AnimationSystem,
    dt: f64,
    steps: usize,
) -> Vec<Vec<String>> {
    (0..steps)
        .map(|_| {
            system.update(world, dt).unwrap();
            system
                .drain_clip_events()
                .into_iter()
                .map(|e| format!("{}:{}", e.clip_name, e.event))
                .collect()
        })
        .collect()
}

/// #1656: a frame's event is said on the update that shows the frame, once
/// however long it shows, and again the next time round.
#[test]
fn a_frames_event_is_said_when_it_shows_and_once_while_it_does() {
    let mut world = FlintWorld::new();
    let id = sprite(&mut world, "walk");
    let walk = saying(clip("walk", LoopMode::Loop, &[100; 4]), "footstep", &[1]);
    let mut system = system_with(vec![walk]);
    system.initialize(&mut world).unwrap();
    // 50 ms updates: frame 1 shows on the 2nd and 3rd, and on the 10th
    let steps = heard_over(&mut world, &mut system, 0.05, 11);
    let said: Vec<usize> = (0..steps.len()).filter(|&i| !steps[i].is_empty()).collect();
    assert_eq!(said, [1, 9], "{steps:?}");
    assert_eq!(steps[1], ["walk:footstep"]);
    assert_eq!(shown(&world, id), Some(1));
}

#[test]
fn a_first_frames_event_is_said_as_it_starts_and_each_loop() {
    let mut world = FlintWorld::new();
    sprite(&mut world, "walk");
    let walk = saying(clip("walk", LoopMode::Loop, &[100; 2]), "start", &[0]);
    let mut system = system_with(vec![walk]);
    system.initialize(&mut world).unwrap();
    let steps = heard_over(&mut world, &mut system, 0.1, 4);
    // Frame 0 shows from the start, then again at 0.2 s and 0.4 s
    assert_eq!(steps.concat().len(), 3, "{steps:?}");
    assert_eq!(steps[0], ["walk:start"]);
}

#[test]
fn an_update_that_passes_several_frames_says_each_ones_event() {
    let mut world = FlintWorld::new();
    sprite(&mut world, "walk");
    let walk = saying(clip("walk", LoopMode::Loop, &[100; 4]), "step", &[1, 2]);
    let mut system = system_with(vec![walk]);
    system.initialize(&mut world).unwrap();
    let steps = heard_over(&mut world, &mut system, 0.35, 1);
    assert_eq!(
        steps,
        [vec!["walk:step".to_string(), "walk:step".to_string()]]
    );
}

#[test]
fn a_ping_pongs_middle_frame_speaks_both_ways() {
    let mut world = FlintWorld::new();
    sprite(&mut world, "sway");
    let sway = saying(clip("sway", LoopMode::PingPong, &[100; 3]), "creak", &[1]);
    let mut system = system_with(vec![sway]);
    system.initialize(&mut world).unwrap();
    // 0 1 2 1 | 0 1 2 1: frame 1 shows at 0.1, 0.3, 0.5, 0.7 s
    let all = heard_over(&mut world, &mut system, 0.1, 8).concat();
    assert_eq!(all.len(), 4, "{all:?}");
}

#[test]
fn a_paused_sprite_says_nothing_and_speaks_when_it_plays() {
    let mut world = FlintWorld::new();
    let id = sprite(&mut world, "walk");
    {
        let mut comps = world.get_components_mut(id).unwrap();
        animator::write(&mut comps).playing(false);
    }
    let walk = saying(clip("walk", LoopMode::Loop, &[100; 2]), "start", &[0]);
    let mut system = system_with(vec![walk]);
    system.initialize(&mut world).unwrap();
    assert!(heard_over(&mut world, &mut system, 0.1, 3)
        .concat()
        .is_empty());
    {
        let mut comps = world.get_components_mut(id).unwrap();
        animator::write(&mut comps).playing(true);
    }
    let steps = heard_over(&mut world, &mut system, 0.05, 1);
    assert_eq!(
        steps,
        [vec!["walk:start".to_string()]],
        "the frame it stood on"
    );
}

#[test]
fn a_replayed_one_shot_says_its_first_frame_again() {
    let mut world = FlintWorld::new();
    let id = sprite(&mut world, "jump");
    let jump = saying(clip("jump", LoopMode::Once, &[100; 2]), "push", &[0]);
    let mut system = system_with(vec![jump]);
    system.initialize(&mut world).unwrap();
    let first = heard_over(&mut world, &mut system, 0.1, 4).concat();
    assert_eq!(first, ["jump:push"]);
    assert_eq!(system.drain_clip_ends().len(), 1);
    {
        let mut comps = world.get_components_mut(id).unwrap();
        animator::write(&mut comps).playing(true);
    }
    let again = heard_over(&mut world, &mut system, 0.05, 1).concat();
    assert_eq!(again, ["jump:push"]);
}
