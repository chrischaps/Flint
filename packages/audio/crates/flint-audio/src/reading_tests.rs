//! #2101 on #2070's game-clock mixer (kira, as a playtest mixes): a
//! source and a trigger are read back by their entity, a level at the
//! source holds whatever the distance, and through a Doppler pass the
//! heard pitch is the formula's and the mixer's playhead moves at it.

use super::*;
use crate::doppler::SPEED_OF_SOUND;
use crate::engine::KeyedPlay;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_runtime::{GameEvent, RuntimeSystem};

const STEP: f64 = 1.0 / 60.0;
const RATE: u32 = 48_000;
/// The tone's amplitude: its peak, and its RMS over a whole cycle.
const AMP: f32 = 0.5;

/// A second of 480 Hz at 48 kHz, exactly 100 samples a cycle, so it loops
/// without a seam and every frame's stretch holds whole cycles near enough.
fn tone() -> Vec<f32> {
    (0..RATE as usize)
        .map(|i| (i as f32 * std::f32::consts::TAU / 100.0).sin() * AMP)
        .collect()
}

fn frames(secs: f64) -> usize {
    (secs / STEP).round() as usize
}

fn put(world: &mut FlintWorld, name: &str, at: [f64; 3], parts: &[(&str, &str)]) -> EntityId {
    let id = world.spawn(name).unwrap();
    let place: toml::Value =
        toml::from_str(&format!("position = [{}, {}, {}]", at[0], at[1], at[2])).unwrap();
    world.set_component(id, "transform", place).unwrap();
    for (component, text) in parts {
        let data: toml::Value = toml::from_str(text).unwrap();
        world.set_component(id, component, data).unwrap();
    }
    id
}

fn move_to(world: &mut FlintWorld, id: EntityId, at: [f64; 3]) {
    let place: toml::Value =
        toml::from_str(&format!("position = [{}, {}, {}]", at[0], at[1], at[2])).unwrap();
    world.set_component(id, "transform", place).unwrap();
}

/// A stepped system with the tone loaded, the world's sources started and
/// the listener at the origin.
fn system(world: &mut FlintWorld) -> AudioSystem {
    let mut system = AudioSystem::stepped();
    system
        .engine
        .load_sound_from_samples("audio/tone.ogg", RATE, &[&tone()])
        .unwrap();
    system.initialize(world).unwrap();
    system.update_listener(Vec3::new(0.0, 0.0, 0.0), 0.0, 0.0);
    system
}

/// One frame as the player runs it: the sound stage, then the next
/// frame's mix on the game clock and the readers' refresh.
fn frame(system: &mut AudioSystem, world: &mut FlintWorld) {
    system.update(world, STEP).unwrap();
    system.advance(STEP);
    system.sample_positions();
    system.update_levels();
}

fn near(a: f32, b: f32, share: f32) -> bool {
    (a - b).abs() <= b.abs() * share
}

/// The issue's first done-when on the engine: an `audio_source` is read
/// by its entity. The mixer's level falls with distance; the level at the
/// source is the file's, times its volume, near or far.
#[test]
fn a_source_is_read_by_its_entity_and_its_level_at_the_source_holds_at_any_distance() {
    let mut world = FlintWorld::new();
    let source = |volume: f64| {
        format!(
            "file = \"audio/tone.ogg\"\nloop = true\nvolume = {volume}\nmin_distance = 1.0\nmax_distance = 40.0"
        )
    };
    let close = put(
        &mut world,
        "close",
        [0.0, 0.0, -2.0],
        &[("audio_source", &source(1.0))],
    );
    let far = put(
        &mut world,
        "far",
        [0.0, 0.0, -20.0],
        &[("audio_source", &source(1.0))],
    );
    let flat = put(
        &mut world,
        "flat",
        [0.0, 0.0, 0.0],
        &[(
            "audio_source",
            "file = \"audio/tone.ogg\"\nloop = true\nvolume = 0.5\nspatial = false",
        )],
    );
    let mut system = system(&mut world);
    for _ in 0..frames(0.5) {
        frame(&mut system, &mut world);
    }
    let read = |id| system.sync.reading(id, &system.engine).expect("started");
    let (c, f, flat_read) = (read(close), read(far), read(flat));
    let rms = AMP / 2f32.sqrt();

    assert!(!c.level.is_silent() && !f.level.is_silent(), "both heard");
    assert!(
        c.level.rms() > 4.0 * f.level.rms(),
        "the mixer hears the far one quieter: {} vs {}",
        c.level.rms(),
        f.level.rms()
    );
    for (name, r) in [("close", c), ("far", f)] {
        assert!(near(r.source.peak(), AMP, 0.01), "{name}: {:?}", r.source);
        assert!(near(r.source.rms(), rms, 0.02), "{name}: {:?}", r.source);
        assert_eq!((r.volume, r.pitch, r.heard_pitch), (1.0, 1.0, 1.0));
        assert!(r.position.is_some());
    }
    assert!(
        near(flat_read.source.peak(), AMP * 0.5, 0.01),
        "at its volume"
    );
    // Unplaced and centred, nothing between the file and the mixer's meter
    // but its volume: the two agree
    assert!(
        near(flat_read.level.rms(), flat_read.source.rms(), 0.05),
        "mixer {} against source {}",
        flat_read.level.rms(),
        flat_read.source.rms()
    );
    assert_eq!(system.sync.started(), {
        let mut ids = vec![close, far, flat];
        ids.sort();
        ids
    });

    // Stopped, it reads nothing
    system
        .sync
        .stop(close, std::time::Duration::from_millis(10));
    for _ in 0..3 {
        frame(&mut system, &mut world);
    }
    assert!(system.sync.reading(close, &system.engine).is_none());
}

/// What a pass read, a frame at a time: where the car was, the source's
/// heard pitch, the formula's, the source's playhead, and the same of the
/// script's sound riding beside it.
type Seen = (f64, f64, f64, Option<f64>, f64, Option<f64>);

fn drive(speed: f64, doppler: f64) -> Vec<Seen> {
    let mut world = FlintWorld::new();
    let start = [-120.0, 0.0, -3.0];
    let source = format!(
        "file = \"audio/tone.ogg\"\nloop = true\nmin_distance = 1.0\nmax_distance = 400.0\ndoppler = {doppler}"
    );
    let car = put(&mut world, "car", start, &[("audio_source", &source)]);
    let mut system = system(&mut world);
    // A script's placed loop riding along beside it
    let along = KeyedPlay {
        looping: true,
        ..KeyedPlay::default()
    };
    let at = |x: f64| Vec3::new(x as f32, 0.0, start[2] as f32);
    system
        .engine
        .play_keyed_at(7, "audio/tone.ogg", at(start[0]), (1.0, 400.0), 2.0, along)
        .unwrap();
    system.engine.set_keyed_doppler(7, doppler);
    let c = SPEED_OF_SOUND as f64;
    let mut seen = Vec::new();
    for f in 1..=((240.0 / speed / STEP) as usize) {
        let x = start[0] + speed * f as f64 * STEP;
        move_to(&mut world, car, [x, start[1], start[2]]);
        system.engine.set_keyed_position(7, at(x));
        frame(&mut system, &mut world);
        // The closing speed along the line to the listener
        let to_ear = glam::DVec2::new(-x, -start[2]).normalize();
        let closing = speed * to_ear.x * doppler;
        let formula = c / (c - closing);
        let source = system.sync.reading(car, &system.engine).unwrap();
        let keyed = system.engine.keyed_reading(7).unwrap();
        seen.push((
            x,
            source.heard_pitch,
            formula,
            source.position,
            keyed.heard_pitch,
            keyed.position,
        ));
    }
    seen
}

/// The issue's second done-when: through a pass at 24 m/s with
/// `doppler = 1`, the heard pitch rises above the set pitch coming and
/// falls below it going, within a percent of `c / (c - closing speed)` at
/// a steady speed, for a source and for a script's placed sound alike; and
/// the mixer's own playhead moves at that rate. With `doppler = 0` it is
/// the set pitch throughout.
#[test]
fn through_a_doppler_pass_the_heard_pitch_is_the_formulas_and_the_mixers() {
    let speed = 24.0;
    let seen = drive(speed, 1.0);
    let steady = |range: std::ops::Range<f64>| {
        seen.iter()
            .filter(move |s| range.contains(&s.0))
            .collect::<Vec<_>>()
    };
    let (coming, going) = (steady(-100.0..-60.0), steady(60.0..100.0));
    for &&(x, source, formula, _, keyed, _) in coming.iter().chain(&going) {
        assert!(
            (source / formula - 1.0).abs() < 0.01,
            "source at x {x:.1}: {source:.4} against {formula:.4}"
        );
        assert!(
            (keyed / formula - 1.0).abs() < 0.01,
            "script's at x {x:.1}: {keyed:.4} against {formula:.4}"
        );
    }
    assert!(coming.iter().all(|s| s.1 > 1.05), "higher coming");
    assert!(going.iter().all(|s| s.1 < 0.95), "lower going");

    // The mixer's playhead, a second's loop unwrapped, moves at the heard
    // pitch over each stretch
    let rate = |stretch: &[&Seen], keyed: bool| {
        let mut total = 0.0;
        let mut last: Option<f64> = None;
        for s in stretch {
            let p = if keyed { s.5 } else { s.3 }.unwrap();
            if let Some(l) = last {
                total += (p - l).rem_euclid(1.0);
            }
            last = Some(p);
        }
        total / ((stretch.len() - 1) as f64 * STEP)
    };
    let mean = |stretch: &[&Seen]| stretch.iter().map(|s| s.1).sum::<f64>() / stretch.len() as f64;
    for (name, stretch) in [("coming", &coming), ("going", &going)] {
        let heard = mean(stretch);
        for keyed in [false, true] {
            let moved = rate(stretch, keyed);
            assert!(
                (moved / heard - 1.0).abs() < 0.005,
                "{name}, keyed {keyed}: the playhead moves x{moved:.4}, the reader says x{heard:.4}"
            );
        }
    }

    let flat = drive(speed, 0.0);
    assert!(flat.iter().all(|s| s.1 == 1.0 && s.4 == 1.0), "no Doppler");
}

/// A trigger's one-shot is read by the trigger's entity, and listed as
/// the trigger's.
#[test]
fn a_triggers_sound_is_read_by_its_entity() {
    ring_a_trigger("");
}

/// A trigger in a group plays its sound keyed, for a group stop (#2102):
/// it is read by its entity all the same, and listed as the trigger's.
#[test]
fn a_grouped_triggers_keyed_sound_is_read_by_its_entity() {
    ring_a_trigger("\ngroup = \"dock\"");
}

/// Ring a bell's `audio_trigger` (its component's lines and `extra`) and
/// read it back by its entity while it rings and after.
fn ring_a_trigger(extra: &str) {
    let mut world = FlintWorld::new();
    let trigger = format!("on_collision = \"audio/tone.ogg\"\nvolume = 0.5{extra}");
    let bell = put(
        &mut world,
        "bell",
        [0.0, 0.0, -2.0],
        &[("audio_trigger", trigger.as_str())],
    );
    let ball = put(&mut world, "ball", [0.0, 0.0, -2.0], &[]);
    let mut system = system(&mut world);
    frame(&mut system, &mut world);
    let hit = GameEvent::CollisionStarted {
        entity_a: ball,
        entity_b: bell,
        contact: None,
    };
    system.process_events(
        &[hit],
        &world,
        Moment {
            now: 0.0,
            player: None,
        },
    );
    for _ in 0..frames(0.25) {
        frame(&mut system, &mut world);
    }
    let grouped = !extra.is_empty();
    assert_eq!(
        system.trigger_sounds().len(),
        usize::from(grouped),
        "kept for its group only when it has one"
    );
    assert_eq!(system.engine.sounding_triggers(), [bell]);
    let r = system.engine.trigger_reading(bell).expect("ringing");
    assert!(!r.level.is_silent(), "the mixer hears it");
    assert!(near(r.source.peak(), AMP * 0.5, 0.01), "{:?}", r.source);
    assert_eq!((r.volume, r.heard_pitch), (0.5, 1.0));
    assert!(system.engine.trigger_reading(ball).is_none());
    let listed: Vec<_> = system
        .playing()
        .into_iter()
        .filter(|p| p.asker == engine::account::Asker::Trigger)
        .map(|p| p.entity)
        .collect();
    assert_eq!(listed, [Some(bell)]);

    // Played out, nothing
    for _ in 0..frames(1.0) {
        frame(&mut system, &mut world);
    }
    assert!(system.engine.trigger_reading(bell).is_none());
    assert!(system.engine.sounding_triggers().is_empty());
}

/// The pass and a walk away from a source as CSV, for a plot: run with
/// `--ignored --nocapture`.
#[test]
#[ignore]
fn reading_timeline() {
    println!("pass,x,heard_pitch,formula,keyed_heard_pitch");
    for (x, heard, formula, _, keyed, _) in drive(24.0, 1.0) {
        println!("pass,{x:.2},{heard:.5},{formula:.5},{keyed:.5}");
    }
    let mut world = FlintWorld::new();
    let buoy = put(
        &mut world,
        "buoy",
        [0.0, 0.0, -1.0],
        &[(
            "audio_source",
            "file = \"audio/tone.ogg\"\nloop = true\nmin_distance = 1.0\nmax_distance = 40.0",
        )],
    );
    let mut system = system(&mut world);
    println!("walk,distance,mixer_rms,source_rms");
    for f in 0..frames(10.0) {
        let d = 1.0 + 4.5 * f as f64 * STEP;
        move_to(&mut world, buoy, [0.0, 0.0, -d]);
        frame(&mut system, &mut world);
        if let Some(r) = system.sync.reading(buoy, &system.engine) {
            println!("walk,{d:.2},{:.5},{:.5}", r.level.rms(), r.source.rms());
        }
    }
}
