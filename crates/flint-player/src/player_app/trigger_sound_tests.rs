//! #2072: `audio_trigger` through the player, mixing for the worklet's link
//! (no window, GPU or sound card): a ball dropped on a plate is heard
//! quieter each bounce, and `on_interact` plays when the player interacts.

use super::script_sound_tests::{in_scene, sent};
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
