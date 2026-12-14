use super::*;
use crate::bus::Buses;
use crate::engine::test_mixers::{self, looping, tone};
use crate::engine::KeyedPlay;
use crate::remote::protocol::{Command, Reader, BUS_MAIN};
use crate::remote::Link;
use std::time::Duration;

const PROJECT: &str = r#"
    [audio.buses.voice]
    volume = 0.9
    [audio.buses.music]
    volume = 0.8
"#;

/// Soundings' shape: a tree of its own, and the built-in music ducking
/// under one of them.
const SCENE: &str = r#"
    [audio.buses.bells]
    parent = "world"
    [audio.buses.world]
    volume = 0.7
    [audio.buses.signal]
    [audio.buses.music]
    volume = 0.4
    lowpass = 900
    duck = { under = "signal", by_db = -12, attack = 0.1, release = 0.5 }
"#;

fn project(text: &str) -> Buses {
    Buses::from_manifest(&text.parse().unwrap(), "flint.toml").unwrap()
}

fn scene(over: &Buses, text: &str) -> SceneBuses {
    over.with_scene(&text.parse().unwrap(), "a.scene.toml")
        .unwrap()
        .expect("it declares buses")
}

fn names(e: &AudioEngine) -> Vec<&str> {
    e.buses().names().collect()
}

fn sent(link: &Link) -> Vec<Command> {
    let out = link.take();
    let mut reader = Reader::new(&out.batch);
    let commands = reader.by_ref().collect();
    assert_eq!(reader.error, None);
    commands
}

#[test]
fn a_scenes_buses_come_with_it_and_go_with_it() {
    let table = project(PROJECT);
    let mut e = AudioEngine::silent();
    e.set_buses(&table);
    let link = Link::default();
    e.start_remote(link.clone());
    // The game turned music down before the scene came.
    e.set_bus_volume(Bus::MUSIC, 0.6);
    sent(&link);

    e.set_scene_buses(Some(&scene(&table, SCENE)));
    assert_eq!(
        names(&e),
        ["sfx", "music", "voice", "world", "bells", "signal"]
    );
    let bells = e.bus("bells").unwrap();
    assert_eq!(e.buses().parent_name(bells), Some("world"));
    assert_eq!(e.bus_volume(e.bus("world").unwrap()), Some(0.7));
    assert_eq!(e.bus_volume(Bus::MUSIC), Some(0.4));
    assert_eq!(e.bus_lowpass(Bus::MUSIC), Some(900.0));
    let duck = e.buses().decl(Bus::MUSIC).unwrap().duck.unwrap();
    assert_eq!(Some(duck.under), e.bus("signal"));
    let made: Vec<(u8, u8)> = sent(&link)
        .iter()
        .filter_map(|c| match c {
            Command::BusNew { bus, parent, .. } => Some((*bus, *parent)),
            _ => None,
        })
        .collect();
    assert_eq!(made, [(3, BUS_MAIN), (4, 3), (5, BUS_MAIN)]);

    // The scene moves what it changed and what it didn't. Then it goes:
    // the first is put back, the second is the game's to keep.
    e.set_bus_volume(Bus::MUSIC, 0.1);
    e.set_bus_volume_named("voice", 0.2).unwrap();
    e.set_scene_buses(None);
    assert_eq!(names(&e), ["sfx", "music", "voice"]);
    assert_eq!(e.bus_volume(Bus::MUSIC), Some(0.6));
    assert_eq!(e.bus_lowpass(Bus::MUSIC), Some(20_000.0));
    assert_eq!(e.buses().decl(Bus::MUSIC).unwrap().duck, None);
    assert_eq!(e.bus_volume(e.bus("voice").unwrap()), Some(0.2));
    let dropped: Vec<u8> = sent(&link)
        .iter()
        .filter_map(|c| match c {
            Command::BusDrop { bus } => Some(*bus),
            _ => None,
        })
        .collect();
    assert_eq!(dropped, [5, 4, 3], "children first");

    // Nothing laid, nothing taken off.
    e.set_scene_buses(None);
    assert!(sent(&link).is_empty());
    assert!(e.set_bus_volume_named("bells", 1.0).is_err());
}

#[test]
fn two_scenes_each_have_their_own_voice_and_duck() {
    let table = project("");
    let mut e = AudioEngine::silent();
    e.set_buses(&table);
    let with = |by: i32| {
        format!(
            "[audio.buses.voice]\n[audio.buses.music]\nduck = {{ under = \"voice\", by_db = {by} }}\n"
        )
    };
    for by in [-6, -18] {
        e.set_scene_buses(Some(&scene(&table, &with(by))));
        let duck = e.buses().decl(Bus::MUSIC).unwrap().duck.unwrap();
        assert_eq!(duck.by_db, f64::from(by));
        assert_eq!(Some(duck.under), e.bus("voice"));
    }
    e.set_scene_buses(None);
    assert_eq!(names(&e), ["sfx", "music"]);
}

/// 60 scenes of 5 buses would be past the 255 a mixer has if a bus's
/// number were never used again.
#[test]
fn a_run_of_many_scenes_never_runs_out_of_buses() {
    let table = project(PROJECT);
    let mut e = AudioEngine::silent();
    e.set_buses(&table);
    e.start_remote(Link::default());
    for _ in 0..200 {
        e.set_scene_buses(Some(&scene(&table, SCENE)));
        assert_eq!(e.buses().len(), 6);
    }
}

/// What a scene says of a built-in's volume is under `--music-volume` too
/// (the run's scale, #2071), and a scene's own bus under the player's own.
#[test]
fn a_scenes_volume_is_under_the_runs_scale_and_the_players() {
    let table = project(PROJECT);
    let mut e = AudioEngine::silent();
    e.set_buses(&table);
    e.set_run_scale(Bus::MUSIC, 0.0);
    e.set_scene_buses(Some(&scene(&table, SCENE)));
    assert_eq!(
        e.bus_volume(Bus::MUSIC),
        Some(0.4),
        "the game's, as the scene says"
    );
    assert_eq!(e.mixed_volume(Bus::MUSIC), 0.0, "under the run's scale");
    e.set_run_scale(Bus::MUSIC, 0.5);
    assert!((e.mixed_volume(Bus::MUSIC) - 0.2).abs() < 1e-9);

    e.load_user_bus_volumes([("bells".to_string(), 0.5)]);
    let link = Link::default();
    e.start_remote(link.clone());
    let opened = sent(&link);
    assert!(
        opened.iter().any(|c| matches!(
            c,
            Command::BusNew { bus: 4, db, .. } if (*db - 20.0 * 0.5f32.log10()).abs() < 0.01
        )),
        "{opened:?}"
    );
    e.set_scene_buses(None);
    assert!(
        (e.mixed_volume(Bus::MUSIC) - 0.4).abs() < 1e-9,
        "the project's 0.8, halved"
    );
}

/// Music is down under the scene's `signal` when the scene goes: it comes
/// back up, at the volume it had before, on both mixers. A script's
/// one-shot plays on over the change and counts for no bus.
#[test]
fn a_duck_that_is_down_comes_up_with_its_scene_on_both_mixers() {
    for (mut e, mut ear, mixer) in
        test_mixers::both_mixers("[audio.buses.music]\nvolume = 0.5\n", &[("line", tone())])
    {
        let table = project("[audio.buses.music]\nvolume = 0.5\n");
        let says = "[audio.buses.signal]\n[audio.buses.music]\n\
                    duck = { under = \"signal\", by_db = -12, attack = 0.08, release = 0.1 }\n";
        e.set_scene_buses(Some(&scene(&table, says)));
        let signal = e.bus("signal").unwrap();
        e.play_keyed(1, "line", looping(Bus::MUSIC, 1.0)).unwrap();
        e.update_ducks([]);
        ear.loudness(8);
        let full = ear.loudness(40);
        assert!((full - 0.1768).abs() < 0.01, "{mixer}: {full}");

        let call = KeyedPlay {
            volume: 0.0,
            bus: signal,
            ..Default::default()
        };
        e.play_keyed(2, "line", call).unwrap();
        e.update_ducks([]);
        // A frame on: a duck a moment after the scene's level waits for
        // kira here to take it (#2158).
        ear.loudness(6);
        e.update_ducks([]);
        ear.loudness(34);
        let ducked = ear.loudness(40);
        assert!(
            (ducked / full - 0.2512).abs() < 0.02,
            "{mixer}: twelve decibels down: {ducked} vs {full}"
        );

        // The next scene: its sfx-ducking `lead` takes signal's number.
        let next = "[audio.buses.lead]\n[audio.buses.sfx]\nduck = { under = \"lead\" }\n";
        e.set_scene_buses(Some(&scene(&table, next)));
        assert_eq!(e.bus("lead"), Some(signal), "{mixer}: the number again");
        e.update_ducks([]);
        assert!(
            !e.is_ducked(Bus::SFX),
            "{mixer}: the call isn't the lead's to duck for"
        );
        ear.loudness(80);
        let back = ear.loudness(40);
        assert!(
            (back - full).abs() < 0.005,
            "{mixer}: back: {back} vs {full}"
        );
        e.stop_keyed(1, Duration::ZERO);
    }
}

/// What still plays on a bus that goes plays on, at the bus's volume, until
/// it is stopped, on both mixers.
#[test]
fn a_sound_outlives_its_scenes_bus_on_both_mixers() {
    for (mut e, mut ear, mixer) in test_mixers::both_mixers("", &[("line", tone())]) {
        let table = project("");
        let says = "[audio.buses.world]\nvolume = 0.5\n[audio.buses.bells]\nparent = \"world\"\n";
        e.set_scene_buses(Some(&scene(&table, says)));
        let bells = e.bus("bells").unwrap();
        e.play_keyed(1, "line", looping(bells, 1.0)).unwrap();
        ear.loudness(8);
        let before = ear.loudness(40);
        assert!((before - 0.1768).abs() < 0.01, "{mixer}: {before}");
        e.set_scene_buses(None);
        let after = ear.loudness(40);
        assert!((after - before).abs() < 0.005, "{mixer}: {after}");
        e.stop_keyed(1, Duration::ZERO);
        ear.loudness(8);
        assert!(ear.loudness(40) < 1e-3, "{mixer}: and it stops");
    }
}

/// A bus an extension declares while the scene is loaded isn't the
/// scene's: it stays, with what the game gave it.
#[test]
fn a_bus_declared_while_a_scene_is_loaded_stays_when_the_scene_goes() {
    let table = project("");
    let mut e = AudioEngine::silent();
    e.set_buses(&table);
    e.set_scene_buses(Some(&scene(&table, "[audio.buses.world]\n")));
    let late = project(
        "[audio.buses.ui]\nparent = \"sfx\"\n[audio.buses.click]\nparent = \"ui\"\n\
         [audio.buses.world]\nvolume = 0.3\n",
    );
    e.set_buses(&late);
    e.set_bus_volume_named("ui", 0.25).unwrap();
    e.set_scene_buses(None);
    // ...and the `world` the scene's stood in for is the project's now.
    assert_eq!(names(&e), ["sfx", "music", "ui", "click", "world"]);
    let ui = e.bus("ui").unwrap();
    assert_eq!(e.bus_volume(ui), Some(0.25));
    assert_eq!(e.buses().parent_name(e.bus("click").unwrap()), Some("ui"));
    assert_eq!(e.bus_volume(e.bus("world").unwrap()), Some(0.3));
}

#[test]
fn a_scenes_mistake_is_named_with_its_file_and_key() {
    let table = project("[audio.buses.line]\nparent = \"sfx\"\n");
    let err = |text: &str| {
        table
            .with_scene(&text.parse().unwrap(), "a.scene.toml")
            .unwrap_err()
            .to_string()
    };
    let has = |text: &str, part: &str| {
        let e = err(text);
        assert!(e.contains(part), "{e}");
        assert!(e.contains("a.scene.toml: [audio] buses."), "{e}");
    };
    has(
        "[audio.buses.line]\nparent = \"music\"",
        "buses.line.parent: the project's `line` hangs off `sfx`, and a scene can't move it",
    );
    has(
        "[audio.buses.music]\nparent = \"sfx\"",
        "a built-in bus hangs off the main track",
    );
    has(
        "[audio.buses.a]\nparent = \"nope\"",
        "no bus `nope` (the buses are line, music, sfx, and `master` is the main track)",
    );
    has("[audio.buses.a]\nvolumes = 1", "unknown key");
    // The project's own parent said again is no mistake, nor is a duck
    // under the project's bus.
    let fine = "[audio.buses.line]\nparent = \"sfx\"\n[audio.buses.music]\n\
                duck = { under = \"line\" }\n";
    assert!(table
        .with_scene(&fine.parse().unwrap(), "a.scene.toml")
        .is_ok());
    // A scene with no buses lays nothing.
    for none in ["", "[audio]", "[audio.buses]"] {
        assert_eq!(
            table
                .with_scene(&none.parse().unwrap(), "a.scene.toml")
                .unwrap(),
            None
        );
    }
}

/// A scene's room (#2077's reverb and echo, #2078): on a bus of its own the
/// mixer opens it as the bus is made; on the project's `sfx` it holds while
/// the scene does, and the dry `sfx` comes back with the next.
#[test]
fn a_scenes_reverb_and_echo_come_and_go_with_it() {
    let table = project(PROJECT);
    let mut e = AudioEngine::silent();
    e.set_buses(&table);
    let link = Link::default();
    e.start_remote(link.clone());
    sent(&link);
    let hall = scene(
        &table,
        r#"
        [audio.buses.hall]
        reverb = { mix = 1, feedback = 0.9 }
        [audio.buses.sfx]
        echo = { time = 0.25, mix = 0.4 }
    "#,
    );
    e.set_scene_buses(Some(&hall));
    let hall_bus = e.bus("hall").unwrap();
    assert_eq!(
        e.bus_reverb(hall_bus).map(|r| (r.mix, r.feedback)),
        Some((1.0, 0.9))
    );
    let echo = e.bus_echo(Bus::SFX).unwrap();
    assert_eq!((echo.time, echo.mix), (0.25, 0.4));
    let laid = sent(&link);
    assert!(
        laid.iter().any(|c| matches!(c,
            Command::BusReverb { bus, mix, .. } if *bus == hall_bus.code() && *mix == 1.0)),
        "the hall's room is opened as it is made: {laid:?}"
    );
    assert!(
        laid.iter().any(|c| matches!(c,
            Command::BusEcho { bus: 0, mix, time, .. } if *mix == 0.4 && *time == 0.25)),
        "{laid:?}"
    );

    e.set_scene_buses(None);
    assert_eq!(e.bus("hall"), None);
    assert_eq!(e.bus_echo(Bus::SFX), Some(crate::bus::Echo::default()));
    let gone = sent(&link);
    assert!(
        gone.iter()
            .any(|c| matches!(c, Command::BusEcho { bus: 0, mix, .. } if *mix == 0.0)),
        "sfx is dry again: {gone:?}"
    );
    // The next scene's bus at the hall's number starts dry
    let next = scene(&table, "[audio.buses.yard]\n");
    e.set_scene_buses(Some(&next));
    let yard = e.bus("yard").unwrap();
    assert_eq!(yard, hall_bus);
    assert_eq!(e.bus_reverb(yard).map(|r| r.mix), Some(0.0));
}

/// The one-shot cap and Doppler (#2073, #2075) are the project's: a scene's
/// `[audio]` saying either is told where it goes.
#[test]
fn a_scenes_audio_table_takes_buses_alone() {
    let table = project(PROJECT);
    for key in ["oneshots_per_sound = 2", "doppler = 1.0"] {
        let tables: toml::Table = format!("[audio]\n{key}\n").parse().unwrap();
        let (at, what) = table.scene_over(&tables).unwrap_err();
        assert_eq!(at, key.split(' ').next().unwrap());
        assert!(what.contains("flint.toml"), "{what}");
    }
    let tables: toml::Table = "[audio]\nbusses = {}\n".parse().unwrap();
    let (at, what) = table.scene_over(&tables).unwrap_err();
    assert_eq!(
        (at.as_str(), what.as_str()),
        ("busses", "unknown key (a scene's [audio] takes `buses`)")
    );
}
