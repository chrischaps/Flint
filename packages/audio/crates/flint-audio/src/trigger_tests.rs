//! `audio_trigger`'s rules: what each event plays, with the trigger's own
//! voice (#2072), an impact's share of its volume, the gap between plays
//! and `on_interact`'s reach.

use super::*;
use flint_runtime::Contact;

/// `name` with a transform at `x` on X and each `(component, toml)` given.
fn put(world: &mut FlintWorld, name: &str, x: f64, parts: &[(&str, &str)]) -> EntityId {
    let id = world.spawn(name).unwrap();
    let at: toml::Value = toml::from_str(&format!("position = [{x}, 0.0, 0.0]")).unwrap();
    world.set_component(id, "transform", at).unwrap();
    for (component, text) in parts {
        let data: toml::Value = toml::from_str(text).unwrap();
        world.set_component(id, component, data).unwrap();
    }
    id
}

fn rules_of(world: &FlintWorld) -> AudioTrigger {
    let mut trigger = AudioTrigger::new();
    trigger.load_rules(world, &Buses::default());
    trigger
}

fn hit(a: EntityId, b: EntityId, impulse: Option<f32>) -> GameEvent {
    GameEvent::CollisionStarted {
        entity_a: a,
        entity_b: b,
        contact: impulse.map(|impulse| Contact {
            impulse,
            ..Contact::default()
        }),
    }
}

fn at(now: f64) -> Moment {
    Moment { now, player: None }
}

/// Each command's (sound, volume, pitch).
fn heard(commands: &[AudioCommand]) -> Vec<(String, f64, f64)> {
    commands
        .iter()
        .map(
            |AudioCommand::Play {
                 sound,
                 volume,
                 pitch,
                 ..
             }| (sound.clone(), *volume, *pitch),
        )
        .collect()
}

#[test]
fn test_trigger_loads_rules() {
    let mut world = FlintWorld::new();
    let id = put(
        &mut world,
        "door",
        0.0,
        &[(
            "audio_trigger",
            "on_collision = \"door_bump.ogg\"\non_interact = \"door_open.ogg\"",
        )],
    );
    let trigger = rules_of(&world);
    let rules = &trigger.entity_rules[&id];
    assert_eq!(rules.on_collision.as_deref(), Some("door_bump.ogg"));
    assert_eq!(rules.on_interact.as_deref(), Some("door_open.ogg"));
    assert!(rules.on_enter.is_none());
}

#[test]
fn a_collision_plays_at_the_triggers_place_with_the_defaults_it_always_had() {
    let mut world = FlintWorld::new();
    let door = put(
        &mut world,
        "door",
        5.0,
        &[("audio_trigger", "on_collision = \"bump\"")],
    );
    let player = put(&mut world, "player", 0.0, &[]);

    let commands = rules_of(&world).process_events(&[hit(player, door, None)], &world, at(0.0));
    let [AudioCommand::Play {
        entity,
        sound,
        position,
        volume,
        pitch,
        bus,
        distances,
        rolloff,
        send,
        max_same,
        group,
    }] = commands.as_slice()
    else {
        panic!("one play: {commands:?}")
    };
    assert_eq!(
        *entity, door,
        "the trigger's entity, to read it back by (#2101)"
    );
    assert_eq!(sound, "bump");
    assert!((position.unwrap().x - 5.0).abs() < 0.01);
    assert_eq!((*volume, *pitch, *bus), (1.0, 1.0, Bus::SFX));
    assert_eq!((*distances, *rolloff), (DEFAULT_DISTANCES, DEFAULT_ROLLOFF));
    assert_eq!((*send, *max_same, group), (None, None, &None));
}

/// #2102: a trigger's `send`, `send_volume`, `max_same` and `group` go on
/// each of its plays, as `play_sound_at`'s options do.
#[test]
fn a_triggers_send_cap_and_group_go_on_each_play() {
    let mut world = FlintWorld::new();
    let plate = put(
        &mut world,
        "plate",
        0.0,
        &[(
            "audio_trigger",
            "on_collision = \"plink\"\nsend = \"shore\"\nsend_volume = 0.5\nmax_same = 8\n\
             group = \"glass\"",
        )],
    );
    let ball = put(&mut world, "ball", 0.0, &[]);
    let table = "[audio.buses.shore]\n".parse().unwrap();
    let buses = Buses::from_manifest(&table, "flint.toml").unwrap();
    let mut trigger = AudioTrigger::new();
    trigger.load_rules(&world, &buses);
    let commands = trigger.process_events(&[hit(ball, plate, None)], &world, at(0.0));
    let [AudioCommand::Play {
        send,
        max_same,
        group,
        ..
    }] = commands.as_slice()
    else {
        panic!("one play: {commands:?}")
    };
    let shore = buses.get("shore").unwrap();
    assert_eq!(
        *send,
        Some(SendTo {
            bus: shore,
            volume: 0.5
        })
    );
    assert_eq!((*max_same, group.as_deref()), (Some(8), Some("glass")));
    assert!(world.read_reports().snapshot().is_empty(), "nothing wrong");
}

/// A `send` that is no bus is reported once and the sound plays unsent; a
/// `max_same` under 1 is reported and the project's cap stands.
#[test]
fn a_send_to_no_bus_and_a_cap_under_one_are_reported() {
    let mut world = FlintWorld::new();
    let plate = put(
        &mut world,
        "plate",
        0.0,
        &[(
            "audio_trigger",
            "on_collision = \"plink\"\nsend = \"shroe\"\nmax_same = 0",
        )],
    );
    let ball = put(&mut world, "ball", 0.0, &[]);
    let mut trigger = rules_of(&world);
    let commands = trigger.process_events(&[hit(ball, plate, None)], &world, at(0.0));
    let [AudioCommand::Play { send, max_same, .. }] = commands.as_slice() else {
        panic!("one play: {commands:?}")
    };
    assert_eq!((*send, *max_same), (None, None));
    let said: Vec<String> = world
        .read_reports()
        .snapshot()
        .iter()
        .map(|d| d.one_line())
        .collect();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(
        said.iter().any(|s| s.contains("audio_trigger.send")),
        "{said:?}"
    );
    assert!(
        said.iter().any(|s| s.contains("audio_trigger.max_same")),
        "{said:?}"
    );
}

/// #2102: `enabled = false` silences a trigger from the next event, read
/// live as `set_field` writes it, and a hit while off doesn't start its
/// `min_gap`: the first hit once it is on again plays.
#[test]
fn a_trigger_switched_off_plays_nothing_until_switched_on() {
    let mut world = FlintWorld::new();
    let plate = put(
        &mut world,
        "plate",
        0.0,
        &[(
            "audio_trigger",
            "on_collision = \"plink\"\nenabled = false\nmin_gap = 1.0",
        )],
    );
    let ball = put(&mut world, "ball", 0.0, &[]);
    let mut trigger = rules_of(&world);
    let bounce = [hit(ball, plate, None)];
    assert!(trigger.process_events(&bounce, &world, at(0.0)).is_empty());
    assert!(trigger.process_events(&bounce, &world, at(0.5)).is_empty());
    world
        .set_field(
            plate,
            "audio_trigger",
            "enabled",
            toml::Value::Boolean(true),
        )
        .unwrap();
    assert_eq!(
        heard(&trigger.process_events(&bounce, &world, at(0.6))).len(),
        1,
        "on, and no gap left over from the hits while off"
    );
    world
        .set_field(
            plate,
            "audio_trigger",
            "enabled",
            toml::Value::Boolean(false),
        )
        .unwrap();
    assert!(trigger.process_events(&bounce, &world, at(5.0)).is_empty());
}

/// #1968: the rules are read from the component index every frame, so a
/// trigger that turns up mid-run (a new entity, or one that had none) plays
/// from the next frame, and one already read is never read again.
#[test]
fn a_trigger_added_mid_run_plays_from_the_next_frame() {
    let mut world = FlintWorld::new();
    let player = put(&mut world, "player", 0.0, &[]);
    let rock = put(&mut world, "rock", 2.0, &[]);
    let mut trigger = rules_of(&world);
    assert!(trigger.entity_rules.is_empty(), "no trigger, no rules");
    assert!(trigger
        .process_events(&[hit(player, rock, None)], &world, at(0.0))
        .is_empty());

    // A spawned bell and the rock given a trigger, between frames
    let bell = put(
        &mut world,
        "bell",
        4.0,
        &[("audio_trigger", "on_collision = \"ding\"")],
    );
    let knock: toml::Value = toml::from_str("on_collision = \"knock\"").unwrap();
    world.set_component(rock, "audio_trigger", knock).unwrap();
    trigger.load_rules(&world, &Buses::default());
    assert_eq!(
        trigger.entity_rules.keys().copied().collect::<Vec<_>>(),
        vec![rock, bell],
        "both read, in id order"
    );
    let played = |trigger: &mut AudioTrigger, world: &FlintWorld, with, now| {
        trigger
            .process_events(&[hit(player, with, None)], world, at(now))
            .into_iter()
            .map(|AudioCommand::Play { sound, .. }| sound)
            .collect::<Vec<_>>()
    };
    assert_eq!(played(&mut trigger, &world, rock, 1.0), ["knock"]);
    assert_eq!(played(&mut trigger, &world, bell, 1.0), ["ding"]);

    // Read once: a later frame keeps what it had (its play count too)
    let seed = trigger.entity_rules[&bell].seed;
    trigger.load_rules(&world, &Buses::default());
    assert_eq!(trigger.entity_rules[&bell].plays, 1);
    assert_eq!(seed, name_seed("bell"), "seeded from the entity's name");
}

#[test]
fn test_no_trigger_no_command() {
    let mut world = FlintWorld::new();
    let wall = put(&mut world, "wall", 0.0, &[]);
    let player = put(&mut world, "player", 0.0, &[]);
    let commands = rules_of(&world).process_events(&[hit(player, wall, None)], &world, at(0.0));
    assert!(commands.is_empty());
}

#[test]
fn a_trigger_sound_that_is_not_a_string_is_reported_and_off() {
    let mut world = FlintWorld::new();
    let door = put(
        &mut world,
        "door",
        0.0,
        &[(
            "audio_trigger",
            "on_collision = 3\non_interact = \"creak.ogg\"",
        )],
    );

    let mut trigger = rules_of(&world);
    trigger.load_rules(&world, &Buses::default());

    let rules = &trigger.entity_rules[&door];
    assert_eq!(rules.on_collision, None);
    assert_eq!(rules.on_interact.as_deref(), Some("creak.ogg"));
    let said = world.read_reports().snapshot();
    assert_eq!(said.len(), 1);
    assert_eq!(
        said[0].one_line(),
        "error[bad-type] entity 'door' audio_trigger.on_collision: expected a string, got \
         integer 3 (read as if it were not set)"
    );
}

#[test]
fn a_triggers_volume_pitch_bus_and_distances_reach_each_of_its_sounds() {
    let mut world = FlintWorld::new();
    let gate = put(
        &mut world,
        "gate",
        0.0,
        &[(
            "audio_trigger",
            "on_collision = \"knock\"\non_enter = \"in\"\non_exit = \"out\"\nvolume = 0.4\n\
             pitch = 1.5\nbus = \"music\"\nmin_distance = 2\nmax_distance = 8\nrolloff = 0.6",
        )],
    );
    let ball = put(&mut world, "ball", 0.0, &[]);
    let events = [
        hit(ball, gate, None),
        GameEvent::TriggerEntered {
            entity: ball,
            trigger: gate,
        },
        GameEvent::TriggerExited {
            entity: ball,
            trigger: gate,
        },
    ];
    let commands = rules_of(&world).process_events(&events, &world, at(0.0));
    assert_eq!(commands.len(), 3);
    for AudioCommand::Play {
        volume,
        pitch,
        bus,
        distances,
        rolloff,
        ..
    } in &commands
    {
        assert_eq!((*volume, *pitch), (0.4, 1.5));
        assert_eq!(*bus, Bus::MUSIC);
        assert_eq!((*distances, *rolloff), ((2.0, 8.0), 0.6));
    }
}

#[test]
fn an_unknown_bus_is_reported_once_and_plays_on_sfx() {
    let mut world = FlintWorld::new();
    let gate = put(
        &mut world,
        "gate",
        0.0,
        &[("audio_trigger", "on_enter = \"in\"\nbus = \"choir\"")],
    );
    let ball = put(&mut world, "ball", 0.0, &[]);
    let enter = GameEvent::TriggerEntered {
        entity: ball,
        trigger: gate,
    };
    let commands = rules_of(&world).process_events(&[enter], &world, at(0.0));
    assert!(matches!(&commands[0], AudioCommand::Play { bus, .. } if *bus == Bus::SFX));
    let said = world.read_reports().snapshot();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].one_line().contains("audio_trigger.bus"),
        "{}",
        said[0].one_line()
    );
}

#[test]
fn a_collision_is_as_loud_as_it_was_hard_between_the_two_impulses() {
    let mut world = FlintWorld::new();
    let plate = put(
        &mut world,
        "plate",
        0.0,
        &[(
            "audio_trigger",
            "on_collision = \"knock\"\nvolume = 0.8\nimpulse_volume = [0.1, 2.0]",
        )],
    );
    let ball = put(&mut world, "ball", 0.0, &[]);
    let events: Vec<GameEvent> = [Some(0.05), Some(0.1), Some(0.4), Some(1.0), Some(3.0), None]
        .into_iter()
        .map(|impulse| hit(ball, plate, impulse))
        .collect();
    let volumes: Vec<f64> = heard(&rules_of(&world).process_events(&events, &world, at(0.0)))
        .into_iter()
        .map(|(_, volume, _)| volume)
        .collect();
    // At and under 0.1 nothing; 0.4 and 1.0 a fifth and a half; 3.0 all of
    // it; an unmeasured contact (an extension's) all of it, as before
    let want = [0.8 * 0.2, 0.8 * 0.5, 0.8, 0.8];
    assert_eq!(volumes.len(), want.len(), "{volumes:?}");
    for (got, want) in volumes.iter().zip(want) {
        assert!((got - want).abs() < 1e-6, "{volumes:?}");
    }
}

#[test]
fn an_impulse_volume_that_is_not_low_then_high_is_reported_and_off() {
    for bad in ["[2.0, 0.5]", "[1.0]", "\"loud\"", "[-1.0, 2.0]"] {
        let mut world = FlintWorld::new();
        let plate = put(
            &mut world,
            "plate",
            0.0,
            &[(
                "audio_trigger",
                &format!("on_collision = \"knock\"\nimpulse_volume = {bad}"),
            )],
        );
        let ball = put(&mut world, "ball", 0.0, &[]);
        let commands =
            rules_of(&world).process_events(&[hit(ball, plate, Some(0.01))], &world, at(0.0));
        assert_eq!(
            heard(&commands)[0].1,
            1.0,
            "{bad} plays every collision at volume"
        );
        let said = world.read_reports().snapshot();
        assert_eq!(said.len(), 1, "{bad}: {said:?}");
        assert!(said[0].one_line().contains("impulse_volume"), "{bad}");
    }
}

#[test]
fn a_trigger_plays_again_only_after_its_min_gap() {
    let mut world = FlintWorld::new();
    let plate = put(
        &mut world,
        "plate",
        0.0,
        &[(
            "audio_trigger",
            "on_collision = \"knock\"\nmin_gap = 0.05\nimpulse_volume = [0.1, 1.0]",
        )],
    );
    let ball = put(&mut world, "ball", 0.0, &[]);
    let mut trigger = rules_of(&world);
    let mut plays_at = |now: f64, impulse: f32| {
        trigger
            .process_events(&[hit(ball, plate, Some(impulse))], &world, at(now))
            .len()
    };
    assert_eq!(plays_at(0.0, 0.5), 1);
    assert_eq!(
        plays_at(0.0, 0.5),
        0,
        "the same instant: one knock, not two"
    );
    assert_eq!(plays_at(0.03, 0.5), 0, "inside the gap");
    assert_eq!(plays_at(0.06, 0.05), 0, "too soft to play...");
    assert_eq!(plays_at(0.07, 0.5), 1, "...and so it held nothing quiet");
}

#[test]
fn pitch_spread_wanders_within_its_semitones_the_same_way_every_run() {
    let pitches = || {
        let mut world = FlintWorld::new();
        let chime = put(
            &mut world,
            "chime",
            0.0,
            &[(
                "audio_trigger",
                "on_enter = \"ting\"\npitch = 2.0\npitch_spread = 1.0",
            )],
        );
        let ball = put(&mut world, "ball", 0.0, &[]);
        let enters: Vec<GameEvent> = (0..32)
            .map(|_| GameEvent::TriggerEntered {
                entity: ball,
                trigger: chime,
            })
            .collect();
        heard(&rules_of(&world).process_events(&enters, &world, at(0.0)))
            .into_iter()
            .map(|(_, _, pitch)| pitch)
            .collect::<Vec<_>>()
    };
    let first = pitches();
    let semitone = 2f64.powf(1.0 / 12.0);
    assert!(
        first
            .iter()
            .all(|p| *p >= 2.0 / semitone && *p <= 2.0 * semitone),
        "{first:?}"
    );
    assert!(
        first.iter().any(|p| *p > 2.0) && first.iter().any(|p| *p < 2.0),
        "{first:?}"
    );
    assert_eq!(first, pitches(), "seeded by the trigger's name");
}

#[test]
fn on_interact_plays_when_the_player_interacts_within_reach() {
    let mut world = FlintWorld::new();
    put(
        &mut world,
        "lever",
        0.0,
        &[("audio_trigger", "on_interact = \"clunk\"")],
    );
    put(
        &mut world,
        "far_bell",
        6.0,
        &[
            ("audio_trigger", "on_interact = \"dong\""),
            ("interactable", "range = 8.0"),
        ],
    );
    put(
        &mut world,
        "shut",
        1.0,
        &[
            ("audio_trigger", "on_interact = \"creak\""),
            ("interactable", "enabled = false"),
        ],
    );
    let player = put(&mut world, "player", 2.0, &[]);
    let mut trigger = rules_of(&world);
    let mut press = |action: &str, player: Option<EntityId>, now: f64| {
        let mut sounds: Vec<String> = heard(&trigger.process_events(
            &[GameEvent::ActionPressed(action.into())],
            &world,
            Moment { now, player },
        ))
        .into_iter()
        .map(|(sound, ..)| sound)
        .collect();
        sounds.sort();
        sounds
    };
    // The lever 2 m away, in its default 3 m; the bell 4 m away in its 8 m;
    // the shut one is in reach but not enabled
    assert_eq!(press("interact", Some(player), 0.0), ["clunk", "dong"]);
    assert!(press("jump", Some(player), 1.0).is_empty());
    assert!(
        press("interact", None, 2.0).is_empty(),
        "no player, no one in reach"
    );
}

#[test]
fn on_interact_out_of_reach_plays_nothing() {
    let mut world = FlintWorld::new();
    put(
        &mut world,
        "lever",
        0.0,
        &[("audio_trigger", "on_interact = \"clunk\"")],
    );
    let player = put(&mut world, "player", 3.5, &[]);
    let commands = rules_of(&world).process_events(
        &[GameEvent::ActionPressed("interact".into())],
        &world,
        Moment {
            now: 0.0,
            player: Some(player),
        },
    );
    assert!(commands.is_empty(), "3.5 m is past the default 3 m reach");
}

/// #2079: a trigger under a parent moved 20 m plays at the parent's place
/// plus its own, for a collision, an enter and an exit alike.
#[test]
fn a_child_trigger_sounds_from_its_place_in_the_world() {
    let mut world = FlintWorld::new();
    let root = world.spawn("exhibit").unwrap();
    let plate = world.spawn("plate").unwrap();
    let walker = world.spawn("walker").unwrap();
    let place = |x: f64, z: f64| -> toml::Value {
        toml::from_str(&format!("position = [{x:.1}, 0.0, {z:.1}]")).unwrap()
    };
    world
        .set_component(root, "transform", place(20.0, 0.0))
        .unwrap();
    world
        .set_component(plate, "transform", place(1.5, -2.0))
        .unwrap();
    world.set_parent(plate, root).unwrap();
    let rules: toml::Value = toml::from_str(
        "on_collision = \"knock.ogg\"\non_enter = \"in.ogg\"\non_exit = \"out.ogg\"",
    )
    .unwrap();
    world.set_component(plate, "audio_trigger", rules).unwrap();

    let events = vec![
        hit(walker, plate, None),
        GameEvent::TriggerEntered {
            entity: walker,
            trigger: plate,
        },
        GameEvent::TriggerExited {
            entity: walker,
            trigger: plate,
        },
    ];

    let commands = rules_of(&world).process_events(&events, &world, at(0.0));
    let heard: Vec<(&str, Vec3)> = commands
        .iter()
        .map(
            |AudioCommand::Play {
                 sound, position, ..
             }| (sound.as_str(), position.expect("a placed sound")),
        )
        .collect();
    assert_eq!(
        heard.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
        ["knock.ogg", "in.ogg", "out.ogg"]
    );
    for (sound, pos) in heard {
        assert!(
            (pos.x - 21.5).abs() < 1e-4 && pos.y.abs() < 1e-4 && (pos.z + 2.0).abs() < 1e-4,
            "{sound} played at {pos:?}, not the plate's place in the world (21.5, 0, -2)"
        );
    }
}

/// #2099: a bell under a parent moved 20 m rings for a player beside where
/// it is drawn (21.5, 0, -2), and not for one beside its local place.
#[test]
fn a_child_bell_is_in_reach_where_it_is_drawn() {
    let mut world = FlintWorld::new();
    let exhibit = put(&mut world, "exhibit", 20.0, &[]);
    let bell = world.spawn("bell").unwrap();
    let parts = [
        ("transform", "position = [1.5, 0.0, -2.0]"),
        ("audio_trigger", "on_interact = \"bell\""),
        ("interactable", "range = 2.5"),
    ];
    for (component, text) in parts {
        let data: toml::Value = toml::from_str(text).unwrap();
        world.set_component(bell, component, data).unwrap();
    }
    world.set_parent(bell, exhibit).unwrap();
    // 2 m along Z from (1.5, 0, -2), its local place, and from (21.5, 0, -2)
    let by_local = put(&mut world, "by_local", 1.5, &[]);
    let beside = put(&mut world, "beside", 21.5, &[]);
    let mut trigger = rules_of(&world);
    let mut press = |player: EntityId, now: f64| {
        trigger.process_events(
            &[GameEvent::ActionPressed("interact".into())],
            &world,
            Moment {
                now,
                player: Some(player),
            },
        )
    };
    assert!(
        press(by_local, 0.0).is_empty(),
        "beside the bell's local place, 20 m from where it is"
    );
    let rung = press(beside, 1.0);
    assert_eq!(heard(&rung).len(), 1, "beside the bell as drawn");
    let AudioCommand::Play { position, .. } = &rung[0];
    let pos = position.expect("a placed bell");
    assert!(
        (pos.x - 21.5).abs() < 1e-4 && (pos.z + 2.0).abs() < 1e-4,
        "{pos:?}"
    );
}
