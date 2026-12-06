//! The account (#2076): each thing that can become of a sound is counted,
//! by name, and the copies say what plays and how the buses stand.

use super::super::{KeyedPlay, MAX_ONESHOTS_PER_SOUND};
use super::*;
use crate::bus::Buses;
use crate::remote::Link;
use crate::AudioSystem;
use flint_ecs::FlintWorld;
use std::time::Duration;

const MANIFEST: &str = "[audio.buses.world]\nvolume = 0.5\n\
     [audio.buses.bells]\nparent = \"world\"\nvolume = 0.8\n\
     [audio.buses.signal]\n\
     [audio.buses.music]\nduck = { under = \"signal\", by_db = -12.0, attack = 0.0, release = 0.4 }\n";

/// A second of tone under `name`.
fn load(engine: &mut AudioEngine, name: &str) {
    let tone: Vec<f32> = (0..44_100)
        .map(|i| (i as f32 * 0.0627).sin() * 0.5)
        .collect();
    engine
        .load_sound_from_samples(name, 44_100, &[&tone])
        .unwrap();
}

/// Mixed through a bare link: available, and nothing is heard.
fn system() -> AudioSystem {
    let mut system = AudioSystem::silent();
    let engine = &mut system.engine;
    engine.set_buses(&Buses::from_manifest(&MANIFEST.parse().unwrap(), "flint.toml").unwrap());
    load(engine, "bell");
    load(engine, "voice");
    engine.start_remote(Link::default());
    engine.create_listener(Vec3::new(0.0, 0.0, 0.0)).unwrap();
    system
}

fn bell_at(engine: &mut AudioEngine, x: f32) {
    let bells = engine.bus("bells").unwrap();
    let at = Vec3::new(x, 0.0, 0.0);
    engine
        .play_oneshot_at("bell", at, 0.7, 1.0, (1.0, 20.0), 2.0, bells)
        .unwrap();
}

#[test]
fn a_refused_one_shot_and_a_stolen_one_are_counted_and_marked() {
    let mut system = system();
    let engine = &mut system.engine;
    bell_at(engine, 30.0);
    for i in 0..=MAX_ONESHOTS_PER_SOUND {
        bell_at(engine, 2.0 + i as f32);
    }
    let r = engine.account();
    assert_eq!((r.started, r.refused, r.stolen), (5, 1, 1));
    assert_eq!(
        r.sounds["bell"],
        SoundCounts {
            started: 5,
            refused: 1,
            stolen: 1,
            ..Default::default()
        }
    );
    let marks: Vec<&Mark> = engine.marks().collect();
    let of = |kind| marks.iter().filter(move |m| m.kind == kind);
    assert_eq!(of(MarkKind::Played).count(), 5);
    let refused = of(MarkKind::Refused).next().unwrap();
    assert_eq!(refused.position, Vec3::new(30.0, 0.0, 0.0));
    assert_eq!(refused.distance, Some(30.0));
    let stolen = of(MarkKind::Stolen).next().unwrap();
    assert_eq!(stolen.position, Vec3::new(2.0, 0.0, 0.0), "the oldest");
    // The perf readout's counts are the account's
    let counts = engine.mix_counts().unwrap();
    assert_eq!((counts.skipped_oneshots, counts.stolen_oneshots), (1, 1));
}

#[test]
fn the_marks_are_bounded_and_go_with_the_scene() {
    let mut system = system();
    for _ in 0..MARKS_KEPT * 2 {
        bell_at(&mut system.engine, 40.0);
    }
    assert_eq!(system.engine.marks().count(), MARKS_KEPT);
    assert_eq!(system.engine.account().refused, MARKS_KEPT as u64 * 2);
    system.clear();
    assert_eq!(system.engine.marks().count(), 0);
    assert_eq!(system.engine.account().refused, MARKS_KEPT as u64 * 2);
}

#[test]
fn names_that_are_no_sound_or_bus_are_counted() {
    let mut system = system();
    let engine = &mut system.engine;
    let play = KeyedPlay::default();
    assert!(engine.play_keyed(1, "bel", play).is_err());
    assert!(engine.play_keyed(2, "bel", play).is_err());
    assert_eq!(engine.bus_or_sfx("muzic"), Bus::SFX);
    assert!(engine.set_bus_volume_named("muzic", 0.5).is_err());
    assert!(engine.set_bus_lowpass_named("wrld", 500.0).is_err());
    let r = engine.account();
    assert_eq!(r.unknown_sounds["bel"], 2);
    assert_eq!(r.unknown_buses["muzic"], 2);
    assert_eq!(r.unknown_buses["wrld"], 1);
    assert_eq!(r.started, 0);
}

#[test]
fn a_run_with_no_mixer_counts_what_it_is_asked() {
    let mut system = AudioSystem::silent();
    let engine = &mut system.engine;
    load(engine, "bell");
    engine.play_unheard("bell", "sfx");
    engine.play_unheard("bell", "muzic");
    engine.play_unheard("bel", "sfx");
    let r = system.report();
    assert_eq!((r.started, r.unheard), (0, 2));
    assert_eq!(r.sounds["bell"].unheard, 2);
    assert_eq!(r.unknown_sounds["bel"], 1);
    assert_eq!(r.unknown_buses["muzic"], 1);
    assert_eq!(
        r.lines(),
        [
            "[sound] 2 plays asked with no mixer to hear them",
            "[sound] unknown sounds: \"bel\" x1",
            "[sound] unknown buses: \"muzic\" x1",
        ]
    );
}

#[test]
fn an_audio_source_is_listed_and_one_with_no_sound_is_reported() {
    let mut system = system();
    let mut world = FlintWorld::new();
    let mut spawn = |name: &str, text: &str| {
        let id = world.spawn(name).unwrap();
        let table: toml::Table = toml::from_str(text).unwrap();
        for (component, data) in table {
            world.set_component(id, &component, data).unwrap();
        }
        id
    };
    let beacon = spawn(
        "beacon",
        "[transform]\nposition = [3, 0, 0]\n[audio_source]\nfile = \"bell\"\nloop = true\n\
         volume = 0.6\nmax_distance = 9.0\nbus = \"bels\"\n",
    );
    spawn(
        "mute",
        "[transform]\nposition = [0, 0, 0]\n[audio_source]\nfile = \"gone.wav\"\n",
    );
    system.sync.sync_new_sources(&world, &mut system.engine);
    let playing = system.playing();
    assert_eq!(playing.len(), 1);
    let p = &playing[0];
    assert_eq!((p.sound.as_str(), p.entity), ("bell", Some(beacon)));
    assert_eq!((p.asker, p.looping, p.culled), (Asker::Source, true, false));
    let placed = p.placed.unwrap();
    assert_eq!(placed.distance, 3.0);
    assert_eq!(placed.falloff.max, 9.0);
    let r = system.report();
    assert_eq!(r.unknown_sounds["gone.wav"], 1);
    assert_eq!(r.unknown_buses["bels"], 1);
    // Out of earshot it is paused, and listed so
    system.sync.cull_inaudible(Some(Vec3::new(50.0, 0.0, 0.0)));
    assert!(system.playing()[0].culled);
    assert!(system.sync.is_culled(beacon));
}

#[test]
fn a_scripts_sound_is_listed_at_the_volume_it_fades_to() {
    let mut system = system();
    let engine = &mut system.engine;
    let play = KeyedPlay {
        volume: 0.8,
        pitch: 1.5,
        looping: true,
        bus: Bus::MUSIC,
        send: None,
        max_same: None,
    };
    engine.play_keyed(7, "voice", play).unwrap();
    engine
        .play_keyed_at(8, "bell", Vec3::new(0.0, 0.0, 5.0), (1.0, 20.0), 2.0, play)
        .unwrap();
    let playing = engine.playing();
    assert_eq!(playing.len(), 2);
    assert_eq!((playing[0].volume, playing[0].pitch), (0.8, 1.5));
    assert!(playing[0].placed.is_none());
    assert!(playing.iter().all(|p| p.asker == Asker::Script));
    assert_eq!(playing[1].placed.unwrap().distance, 5.0);
    assert!(engine.set_keyed_volume(7, 0.2, Duration::from_millis(10)));
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(engine.playing()[0].volume, 0.2);
    engine.stop_keyed(7, Duration::ZERO);
    assert_eq!(engine.playing().len(), 1);
}

#[test]
fn a_flat_one_shot_is_listed_to_its_end_by_who_played_it() {
    let mut system = system();
    let engine = &mut system.engine;
    engine
        .play_non_spatial("bell", 0.5, 1.0, false, Bus::SFX)
        .unwrap();
    engine.set_asker(Asker::Trigger);
    engine
        .play_non_spatial("bell", 0.5, 1.0, false, Bus::SFX)
        .unwrap();
    let askers: Vec<Asker> = engine.playing().iter().map(|p| p.asker).collect();
    assert_eq!(askers, [Asker::Game, Asker::Trigger]);
}

#[test]
fn the_buses_are_a_tree_and_the_duck_moves() {
    let mut system = system();
    let engine = &mut system.engine;
    engine.set_user_bus_volume("world", 0.5).unwrap();
    let lines = engine.bus_lines();
    let tree: Vec<(&str, usize)> = lines.iter().map(|l| (l.name.as_str(), l.depth)).collect();
    assert_eq!(
        tree,
        [
            ("sfx", 0),
            ("music", 0),
            ("world", 0),
            ("bells", 1),
            ("signal", 0)
        ]
    );
    let of = |lines: &[BusLine], name: &str| lines.iter().find(|l| l.name == name).unwrap().clone();
    let world = of(&lines, "world");
    assert_eq!((world.game, world.player, world.own), (0.5, 0.5, 0.25));
    let bells = of(&lines, "bells");
    assert!((bells.total - 0.2).abs() < 1e-9, "{}", bells.total);
    let duck = of(&lines, "music").duck.unwrap();
    assert_eq!((duck.under.as_str(), duck.by_db), ("signal", -12.0));
    assert!(!duck.down);
    assert_eq!(duck.now_db, 0.0);

    // The signal sounds: music is 12 dB down (the attack is 0 s)
    let signal = engine.bus("signal").unwrap();
    let play = KeyedPlay {
        looping: true,
        bus: signal,
        ..Default::default()
    };
    engine.play_keyed(1, "voice", play).unwrap();
    engine.update_ducks([]);
    let music = of(&engine.bus_lines(), "music");
    let duck = music.duck.unwrap();
    assert!(duck.down);
    assert!((duck.now_db + 12.0).abs() < 1e-6, "{}", duck.now_db);
    assert!((music.own - 10f64.powf(-12.0 / 20.0)).abs() < 1e-6);

    // It stops: music comes back over 0.4 s
    engine.stop_keyed(1, Duration::ZERO);
    engine.update_ducks([]);
    let on_its_way = of(&engine.bus_lines(), "music").duck.unwrap();
    assert!(!on_its_way.down);
    assert!(
        (-12.1..-4.0).contains(&on_its_way.now_db),
        "{}",
        on_its_way.now_db
    );
    std::thread::sleep(Duration::from_millis(450));
    let back = of(&engine.bus_lines(), "music").duck.unwrap();
    assert!(back.now_db.abs() < 1e-9, "{}", back.now_db);
}
