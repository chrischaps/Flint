//! #2072: `audio_trigger` through the player, mixing for the worklet's link
//! (no window, GPU or sound card): a ball dropped on a plate is heard
//! quieter each bounce, and `on_interact` plays when the player interacts.

use super::script_sound_tests::{in_scene, sent};
use crate::PlayerApp;
use flint_audio::engine::account::Asker;
use flint_audio::remote::protocol::Command;
use flint_runtime::GameEvent;

/// A lively ball dropped 2 m onto a plate whose knock follows the impact.
const DROP: &str = r#"[scene]
name = "Plate"

[entities.plate.transform]
position = [0.0, -0.5, 0.0]
[entities.plate.rigidbody]
body_type = "static"
[entities.plate.collider]
shape = "box"
size = [4.0, 1.0, 4.0]
[entities.plate.audio_trigger]
on_collision = "knock"
impulse_volume = [0.2, 20.0]
min_distance = 50.0
max_distance = 100.0

[entities.ball.transform]
position = [0.0, 2.0, 0.0]
[entities.ball.rigidbody]
body_type = "dynamic"
[entities.ball.collider]
shape = "sphere"
size = [0.5, 0.5, 0.5]
restitution = 0.7
restitution_combine = "max"
"#;

/// Each sound started, as its level in dB, in order.
fn plays(commands: &[Command]) -> Vec<f32> {
    commands
        .iter()
        .filter_map(|c| match c {
            Command::Play { db, .. } | Command::OneShot { db, .. } => Some(*db),
            _ => None,
        })
        .collect()
}

#[test]
fn a_ball_dropped_on_a_plate_is_heard_quieter_each_bounce() {
    in_scene(DROP, "", &[("knock", 0.2)], |app, link| {
        let mut knocks = Vec::new();
        for _ in 0..240 {
            app.tick();
            knocks.extend(plays(&sent(link)));
        }
        assert!(knocks.len() >= 4, "a drop and its bounces: {knocks:?} dB");
        for pair in knocks.windows(2) {
            assert!(pair[1] < pair[0] - 1.0, "each knock quieter: {knocks:?} dB");
        }
        // The first drop's impulse is under `high`, so even it is short of
        // full volume; the last is far quieter than the first
        assert!(knocks[0] < 0.0, "{knocks:?}");
        assert!(knocks[knocks.len() - 1] < knocks[0] - 10.0, "{knocks:?}");
    });
}

const LEVER: &str = r#"[scene]
name = "Lever"

[entities.player.transform]
position = [0.0, 1.0, 0.0]

[entities.lever.transform]
position = [1.5, 1.0, 0.0]
[entities.lever.audio_trigger]
on_interact = "clunk"

[entities.speaker.script]
source = "speaker.rhai"
"#;

#[test]
fn on_interact_plays_when_the_player_interacts_in_reach() {
    let script = r#"fn on_init() { set_player(get_entity("player")); }"#;
    in_scene(LEVER, script, &[("clunk", 0.2)], |app, link| {
        app.tick();
        assert!(plays(&sent(link)).is_empty(), "nothing before the press");
        app.core
            .events
            .push(GameEvent::ActionPressed("interact".into()));
        app.tick();
        assert_eq!(plays(&sent(link)).len(), 1, "the lever's clunk");
        app.core
            .events
            .push(GameEvent::ActionPressed("jump".into()));
        app.tick();
        assert!(
            plays(&sent(link)).is_empty(),
            "another action plays nothing"
        );
    });
}

/// #2102's Soundings shape: a glass plate whose last bounces come faster
/// than its 0.7 s plink asks for `max_same = 8` (a tin one beside it keeps
/// the project's 4), a bell is silent until the director switches it on,
/// and the station's sea and plinks share a `group` with what the director
/// plays, so one `stop_sound_group` leaves the station quiet.
const STATION: &str = r#"[scene]
name = "Station"

[entities.glass.transform]
position = [1.0, 0.0, 0.0]
[entities.glass.audio_trigger]
on_collision = "plink"
max_same = 8
group = "glass"

[entities.tin.transform]
position = [-1.0, 0.0, 0.0]
[entities.tin.audio_trigger]
on_collision = "tink"

[entities.bell.transform]
position = [0.0, 0.0, 1.0]
[entities.bell.audio_trigger]
on_collision = "ding"
enabled = false

[entities.sea.audio_source]
file = "sea"
loop = true
spatial = false
group = "glass"

[entities.beacon.audio_source]
file = "beacon"
loop = true
spatial = false

[entities.ball.transform]
position = [0.0, 0.0, 0.0]

[entities.speaker.script]
source = "speaker.rhai"
"#;

const DIRECTOR: &str = r#"
let frame = 0;
fn on_update() {
    if frame == 2 {
        stop_sound_group("glass", 0.0);
        set_field(get_entity("bell"), "audio_trigger", "enabled", true);
    }
    frame += 1;
}
"#;

#[test]
fn a_trigger_caps_its_own_sound_waits_to_be_switched_on_and_stops_with_its_group() {
    let sounds = [
        ("plink", 0.7),
        ("tink", 0.7),
        ("ding", 0.7),
        ("sea", 1.0),
        ("beacon", 1.0),
    ];
    in_scene(STATION, DIRECTOR, &sounds, |app, link| {
        app.tick();
        sent(link);
        let id = |app: &PlayerApp, name: &str| app.core.world.get_id(name).unwrap();
        let (glass, tin, bell, ball) = (
            id(app, "glass"),
            id(app, "tin"),
            id(app, "bell"),
            id(app, "ball"),
        );
        let hit = |plate| GameEvent::CollisionStarted {
            entity_a: ball,
            entity_b: plate,
            contact: None,
        };
        // Eight quick bounces on each plate, two on the silent bell
        for plate in [glass, tin, bell] {
            let n = if plate == bell { 2 } else { 8 };
            for _ in 0..n {
                app.core.events.push(hit(plate));
            }
        }
        app.tick();
        let report = app.test_audio().report();
        let counts = |name: &str| report.sounds.get(name).copied().unwrap_or_default();
        assert_eq!(
            (counts("plink").started, counts("plink").stolen),
            (8, 0),
            "max_same = 8: every plink plays"
        );
        assert_eq!(
            (counts("tink").started, counts("tink").stolen),
            (8, 4),
            "the project's cap of 4 takes the rest"
        );
        assert_eq!(counts("ding").started, 0, "switched off");
        assert_eq!(
            app.test_audio().trigger_sounds().len(),
            8,
            "the grouped plinks"
        );
        let sources = |app: &mut PlayerApp| -> Vec<String> {
            let mut s: Vec<String> = app
                .test_audio()
                .playing()
                .into_iter()
                .filter(|p| p.asker == Asker::Source)
                .map(|p| p.sound)
                .collect();
            s.sort();
            s
        };
        assert_eq!(sources(app), ["beacon", "sea"]);
        sent(link);

        // The director's frame: the group stops, the bell is switched on
        app.tick();
        let stops = sent(link)
            .iter()
            .filter(|c| matches!(c, Command::VoiceStop { .. }))
            .count();
        assert_eq!(stops, 9, "eight plinks and the sea");
        assert!(app.test_audio().trigger_sounds().is_empty());
        assert_eq!(
            sources(app),
            ["beacon"],
            "the sea stopped, the beacon plays on"
        );

        app.core.events.push(hit(bell));
        app.tick();
        let report = app.test_audio().report();
        assert_eq!(report.sounds["ding"].started, 1, "on from the next frame");
    });
}
