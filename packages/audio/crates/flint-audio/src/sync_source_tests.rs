//! An `audio_source`'s rolloff, and a script starting and stopping one
//! (#2069), heard through the web's mixer: the worklet's own `Mixer`, fed
//! what the engine wrote down a [`Link`], as the browser's processor is.

use super::*;
use crate::engine::KeyedPlay;
use crate::remote::Link;
use flint_audio_worklet::Mixer;
use std::sync::{Arc, Mutex};

const RATE: u32 = 48_000;

/// A second of a 0.5-amplitude sine at 44.1 kHz.
fn tone() -> Vec<f32> {
    (0..44_100)
        .map(|i| (i as f32 * 0.0627).sin() * 0.5)
        .collect()
}

/// The engine mixing into a worklet `Mixer`, with the audio time the
/// processor would stamp its reports with.
struct Ear {
    engine: AudioEngine,
    link: Link,
    mixer: Mixer,
    audio_time: Arc<Mutex<f64>>,
    rendered: usize,
}

impl Ear {
    /// `sounds` loaded before the mixer opens; the listener at the origin.
    fn new(sounds: &[(&str, &[f32], u32)]) -> Self {
        let audio_time = Arc::new(Mutex::new(0.0f64));
        let link = Link::default();
        {
            let t = audio_time.clone();
            link.set_clock(Box::new(move || [*t.lock().unwrap(), 0.0]));
        }
        let mut engine = AudioEngine::silent();
        for (name, samples, rate) in sounds {
            engine
                .load_sound_from_samples(name, *rate, &[samples])
                .unwrap();
        }
        engine.start_remote(link.clone());
        engine.create_listener(Vec3::new(0.0, 0.0, 0.0)).unwrap();
        Self {
            engine,
            link,
            mixer: Mixer::new(RATE).unwrap(),
            audio_time,
            rendered: 0,
        }
    }

    /// One frame: deliver what the engine wrote, render 1024 frames in
    /// quanta, report as the processor does (stamped with the last
    /// quantum's start), and the peak of the frame's last half.
    fn frame(&mut self) -> f32 {
        let out = self.link.take();
        for l in &out.loads {
            self.mixer
                .load_sound(l.id, l.sample_rate, l.channels, &l.samples);
        }
        self.mixer.apply(&out.batch);
        let mut peak = 0.0f32;
        for q in 0..8 {
            let block = self.mixer.render(128);
            if q >= 4 {
                peak = block.iter().fold(peak, |a, s| a.max(s.abs()));
            }
        }
        self.rendered += 1024;
        let at = (self.rendered - 128) as f64 / RATE as f64;
        self.link.receive_report(at, self.mixer.report());
        *self.audio_time.lock().unwrap() = self.rendered as f64 / RATE as f64;
        peak
    }

    /// A few frames, for a level to settle past its tweens; the last one's
    /// peak.
    fn settle(&mut self) -> f32 {
        (0..6).map(|_| self.frame()).last().unwrap()
    }
}

/// An entity named `name` with an `audio_source` of `fields`, at `at`.
fn source(world: &mut FlintWorld, name: &str, at: [f32; 3], fields: &str) -> EntityId {
    let id = world.spawn(name).unwrap();
    let position = at.iter().map(|&v| toml::Value::Float(v as f64)).collect();
    world
        .set_field(id, "transform", "position", toml::Value::Array(position))
        .unwrap();
    let data: toml::Value = toml::from_str(fields).unwrap();
    world.set_component(id, "audio_source", data).unwrap();
    id
}

/// What the audio system does with sources each frame, in its order.
fn step(sync: &mut AudioSync, world: &FlintWorld, engine: &mut AudioEngine) {
    sync.sync_new_sources(world, engine);
    sync.update_positions(world);
    sync.update_parameters(world);
    sync.cull_inaudible(engine.listener_position());
    sync.pan_sources(&engine.ears());
}

/// Halfway from `min_distance` to `max_distance`, straight ahead.
const HALFWAY: [f32; 3] = [0.0, 0.0, -13.0];

/// A looping placed `audio_source` at [`HALFWAY`] with `rolloff`, as the
/// worklet hears it.
fn source_level(rolloff: f32) -> f32 {
    let hum = tone();
    let mut ear = Ear::new(&[("hum", &hum, 44_100)]);
    let mut world = FlintWorld::new();
    let fields = format!(
        "file = \"hum\"\nloop = true\nmin_distance = 1.0\nmax_distance = 25.0\nrolloff = {rolloff:?}"
    );
    source(&mut world, "horn", HALFWAY, &fields);
    let mut sync = AudioSync::new();
    for _ in 0..6 {
        step(&mut sync, &world, &mut ear.engine);
        ear.frame();
    }
    ear.settle()
}

/// The same loop from a script's `play_sound_at` with the same falloff.
fn placed_level(rolloff: f32) -> f32 {
    let hum = tone();
    let mut ear = Ear::new(&[("hum", &hum, 44_100)]);
    let at = Vec3::new(HALFWAY[0], HALFWAY[1], HALFWAY[2]);
    let play = KeyedPlay {
        looping: true,
        ..KeyedPlay::default()
    };
    ear.engine
        .play_keyed_at(1, "hum", at, (1.0, 25.0), rolloff, play)
        .unwrap();
    for _ in 0..6 {
        ear.engine.pan_oneshots();
        ear.frame();
    }
    ear.settle()
}

fn db(amplitude: f32) -> f32 {
    20.0 * amplitude.log10()
}

/// #2069's first "done when": two looping sources with the same distances
/// and rolloffs 0.6 and 2 measure apart halfway out, each as loud as
/// `play_sound_at`'s loop with that rolloff. The curve says -39.6 dB and
/// -15 dB from full volume there.
#[test]
fn two_rolloffs_measure_apart_halfway_as_play_sound_at_does() {
    let full = 0.5f32;
    let mut said = Vec::new();
    for rolloff in [0.6f32, 2.0] {
        let (heard, placed) = (source_level(rolloff), placed_level(rolloff));
        assert!(heard > 0.0, "rolloff {rolloff}: silent");
        assert!(
            (db(heard) - db(placed)).abs() < 0.5,
            "rolloff {rolloff}: source {:.1} dB, play_sound_at {:.1} dB",
            db(heard),
            db(placed)
        );
        said.push(db(heard / full));
    }
    let (open_ground, room) = (said[0], said[1]);
    assert!(
        room - open_ground > 20.0,
        "0.6 is {open_ground:.1} dB, 2 is {room:.1} dB"
    );
}

/// The rolloff is read every frame, as volume is: a source made at 2 and
/// set to 0.6 sounds as one made at 0.6.
#[test]
fn a_sources_rolloff_is_read_live() {
    let hum = tone();
    let mut ear = Ear::new(&[("hum", &hum, 44_100)]);
    let mut world = FlintWorld::new();
    let horn = source(
        &mut world,
        "horn",
        HALFWAY,
        "file = \"hum\"\nloop = true\nmin_distance = 1.0\nmax_distance = 25.0",
    );
    let mut sync = AudioSync::new();
    for _ in 0..6 {
        step(&mut sync, &world, &mut ear.engine);
        ear.frame();
    }
    let room = ear.settle();
    world
        .set_field(horn, "audio_source", "rolloff", toml::Value::Float(0.6))
        .unwrap();
    for _ in 0..6 {
        step(&mut sync, &world, &mut ear.engine);
        ear.frame();
    }
    let open_ground = ear.settle();
    let made_so = source_level(0.6);
    assert!(
        (db(open_ground) - db(made_so)).abs() < 0.5,
        "set live {:.1} dB, made so {:.1} dB",
        db(open_ground),
        db(made_so)
    );
    assert!(db(room) - db(open_ground) > 20.0);
}

/// Seconds `p` is from `heard` on a loop of `length` seconds, either way.
fn off(p: f64, heard: f64, length: f64) -> f64 {
    (p - heard.rem_euclid(length) + length / 2.0).rem_euclid(length) - length / 2.0
}

/// #2069's second "done when": a script starts a loop that doesn't
/// autoplay, and `audio_position` reads 0 and counts up from that frame.
/// Starting it again mid-loop starts it over; stopping it silences it and
/// its position, until it is started once more.
#[test]
fn a_cued_loop_counts_up_from_zero_and_starts_over() {
    // A 0.5 s loop
    let click = vec![0.1f32; 24_000];
    let mut ear = Ear::new(&[("click", &click, RATE)]);
    let mut world = FlintWorld::new();
    let id = source(
        &mut world,
        "click_track",
        [0.0; 3],
        "file = \"click\"\nloop = true\nspatial = false\nautoplay = false",
    );
    let mut sync = AudioSync::new();
    for _ in 0..10 {
        step(&mut sync, &world, &mut ear.engine);
        let peak = ear.frame();
        sync.sample_positions(&ear.engine);
        assert_eq!(sync.position(id), None, "not asked to play");
        assert_eq!(peak, 0.0);
    }

    // Counts from the frame it was asked, through a wrap
    let follow = |ear: &mut Ear, sync: &mut AudioSync, frames: usize| {
        let started = ear.rendered;
        for n in 0..frames {
            step(sync, &world, &mut ear.engine);
            let peak = ear.frame();
            sync.sample_positions(&ear.engine);
            let heard = (ear.rendered - started) as f64 / RATE as f64;
            let p = sync.position(id).expect("mixed, so placed");
            assert!(off(p, heard, 0.5).abs() < 1e-3, "frame {n}: {p} vs {heard}");
            if n == 0 {
                // One frame mixed since it was asked: counted from 0
                assert!(p < 1025.0 / RATE as f64, "the first reading is from 0: {p}");
            }
            assert!(peak > 0.09, "heard: {peak}");
        }
    };
    sync.play(id, &world, &mut ear.engine);
    follow(&mut ear, &mut sync, 40);
    // 40 frames is 0.853 s: 0.353 s into its second time round
    let before = sync.position(id).unwrap();
    assert!(before > 0.3, "{before}");
    sync.play(id, &world, &mut ear.engine);
    follow(&mut ear, &mut sync, 10);

    sync.stop(id, Duration::ZERO);
    ear.frame();
    for _ in 0..5 {
        step(&mut sync, &world, &mut ear.engine);
        let peak = ear.frame();
        sync.sample_positions(&ear.engine);
        assert_eq!(sync.position(id), None, "stopped");
        assert!(peak < 1e-4, "silent once stopped: {peak}");
    }
    sync.play(id, &world, &mut ear.engine);
    follow(&mut ear, &mut sync, 5);
    assert_eq!(ear.mixer.errors, 0);
}

/// A source asked to play before there is a mixer (the web before Begin)
/// starts when the mixer opens, and a stop before then takes the cue back.
#[test]
fn a_play_before_the_mixer_opens_starts_with_it() {
    let click = vec![0.1f32; 24_000];
    let mut engine = AudioEngine::silent();
    engine
        .load_sound_from_samples("click", RATE, &[&click])
        .unwrap();
    let mut world = FlintWorld::new();
    let fields = "file = \"click\"\nloop = true\nspatial = false\nautoplay = false";
    let cued = source(&mut world, "cued", [0.0; 3], fields);
    let taken_back = source(&mut world, "taken_back", [0.0; 3], fields);
    let mut sync = AudioSync::new();
    sync.play(cued, &world, &mut engine);
    sync.play(taken_back, &world, &mut engine);
    sync.stop(taken_back, Duration::ZERO);
    assert!(!sync.is_synced(cued), "no mixer: cued");

    engine.start_remote(Link::default());
    sync.sync_new_sources(&world, &mut engine);
    let playing = |sync: &AudioSync, id| sync.non_spatial_map[&id].handles.len();
    assert_eq!(playing(&sync, cued), 1, "started with the mixer");
    assert_eq!(playing(&sync, taken_back), 0, "stopped before it began");
}

/// A bare bus to send to: no room, so a peak adds up plainly.
fn with_shore(ear: &mut Ear) {
    let table = "[audio.buses.shore]\n".parse().unwrap();
    ear.engine
        .set_buses(&crate::Buses::from_manifest(&table, "flint.toml").unwrap());
}

/// A looping source at [`HALFWAY`] with `extra` fields, as the worklet
/// hears it: the ear, the world and the sync, settled.
fn horn(extra: &str) -> (Ear, FlintWorld, AudioSync, EntityId) {
    let hum = tone();
    let mut ear = Ear::new(&[("hum", &hum, 44_100)]);
    with_shore(&mut ear);
    let mut world = FlintWorld::new();
    let fields =
        format!("file = \"hum\"\nloop = true\nmin_distance = 1.0\nmax_distance = 25.0\n{extra}");
    let id = source(&mut world, "horn", HALFWAY, &fields);
    let mut sync = AudioSync::new();
    for _ in 0..6 {
        step(&mut sync, &world, &mut ear.engine);
        sync.steer_sends(&ear.engine);
        ear.frame();
    }
    (ear, world, sync, id)
}

/// #2102: an `audio_source` sends as a script's sound does. The horn with
/// `send = "shore"` is as loud through the mix as `play_sound_at`'s loop
/// with the same send, and louder than the horn unsent by its send's
/// share: halfway out at rolloff 2 the sound is -15 dB and its send -7.5.
#[test]
fn a_sources_send_is_heard_as_a_scripts_send_is() {
    let (mut ear, _, sync, id) = horn("send = \"shore\"\nsend_volume = 0.8");
    let sent = ear.settle();
    assert!(sync.spatial_map[&id].send.is_some(), "a send voice");
    let (mut dry_ear, ..) = horn("");
    let dry = dry_ear.settle();

    let hum = tone();
    let mut script = Ear::new(&[("hum", &hum, 44_100)]);
    with_shore(&mut script);
    let shore = script.engine.bus("shore").unwrap();
    let to = crate::engine::SendTo {
        bus: shore,
        volume: 0.8,
    };
    let play = KeyedPlay {
        looping: true,
        send: Some(to),
        ..KeyedPlay::default()
    };
    let at = Vec3::new(HALFWAY[0], HALFWAY[1], HALFWAY[2]);
    script
        .engine
        .play_keyed_at(1, "hum", at, (1.0, 25.0), 2.0, play)
        .unwrap();
    for _ in 0..6 {
        script.engine.pan_oneshots();
        script.engine.steer_sends();
        script.frame();
    }
    let scripts = script.settle();
    println!(
        "dry {dry:.4} ({:.2} dB), sent {sent:.4} ({:.2} dB), play_sound_at sent {scripts:.4} ({:.2} dB)",
        db(dry),
        db(sent),
        db(scripts)
    );
    assert!(
        (db(sent) - db(scripts)).abs() < 0.2,
        "source {:.2} dB, play_sound_at {:.2} dB",
        db(sent),
        db(scripts)
    );
    assert!(sent > 2.0 * dry, "the send adds its share: {sent} vs {dry}");
    assert_eq!(ear.mixer.errors, 0);
}

/// A stopped source's send stops with it, and `play_audio` starts both
/// again; a source whose `send` names no bus plays unsent.
#[test]
fn a_sources_send_stops_and_starts_with_it() {
    let (mut ear, world, mut sync, id) = horn("send = \"shore\"");
    assert!(ear.settle() > 0.1);
    sync.stop(id, Duration::ZERO);
    for _ in 0..4 {
        step(&mut sync, &world, &mut ear.engine);
        sync.steer_sends(&ear.engine);
        ear.frame();
    }
    assert!(ear.frame() < 1e-4, "the sound and its send stopped");
    assert!(sync.spatial_map[&id].send.is_none());
    sync.play(id, &world, &mut ear.engine);
    assert!(sync.spatial_map[&id].send.is_some(), "started again, sent");
    assert!(ear.settle() > 0.1);

    let (_, _, sync, id) = horn("send = \"nowhere\"");
    assert!(sync.spatial_map[&id].send.is_none(), "no such bus: unsent");
}
