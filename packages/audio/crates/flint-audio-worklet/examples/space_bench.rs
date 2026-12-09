//! What a bus's reverb and echo cost, and how long the reverb's tail is
//! (#2077).
//!
//!     cargo run --release -p flint-audio-worklet --example space_bench
//!
//! Each effect alone on a track of kira's mock backend, fed noise (or
//! nothing), timed over 128-frame quanta at 48 kHz (one is 2667 us of
//! sound): Flint's (`bus_space`) beside kira's own of the same shape. The
//! figures are the cost over the same track without it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use flint_audio_worklet::bus_space::{BusEchoBuilder, BusReverbBuilder, Room};
use flint_audio_worklet::protocol::{Command, Target};
use flint_audio_worklet::Mixer;
use kira::backend::mock::{MockBackend, MockBackendSettings};
use kira::effect::delay::DelayBuilder;
use kira::effect::reverb::ReverbBuilder;
use kira::sound::static_sound::StaticSoundData;
use kira::track::TrackBuilder;
use kira::{AudioManager, AudioManagerSettings, Frame, Tween};

const RATE: u32 = 48_000;
const QUANTA: usize = 4000;

#[derive(Clone, Copy, PartialEq)]
enum Effect {
    None,
    Reverb { mix: f64 },
    KiraReverb,
    Echo { mix: f64 },
    KiraEcho,
}

/// White noise between -`level` and `level`.
fn noise(level: f32) -> impl Iterator<Item = f32> {
    let mut x = 2_463_534_242u32;
    std::iter::repeat_with(move || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        (x as f32 / u32::MAX as f32 * 2.0 - 1.0) * level
    })
}

fn sound() -> StaticSoundData {
    let frames: Arc<[Frame]> = noise(0.1)
        .take(RATE as usize)
        .map(Frame::from_mono)
        .collect();
    StaticSoundData {
        sample_rate: RATE,
        frames,
        settings: Default::default(),
        slice: None,
    }
}

/// Microseconds a quantum, the track's other cost and all.
fn time(effect: Effect, playing: bool) -> f64 {
    let mut manager = AudioManager::<MockBackend>::new(AudioManagerSettings {
        backend_settings: MockBackendSettings { sample_rate: RATE },
        ..Default::default()
    })
    .unwrap();
    let mut builder = TrackBuilder::new();
    let now = Tween {
        duration: Duration::ZERO,
        ..Default::default()
    };
    let (mut reverb, mut echo) = (None, None);
    match effect {
        Effect::None => {}
        Effect::Reverb { .. } => reverb = Some(builder.add_effect(BusReverbBuilder)),
        Effect::Echo { .. } => echo = Some(builder.add_effect(BusEchoBuilder)),
        Effect::KiraReverb => {
            builder.add_effect(ReverbBuilder::new());
        }
        Effect::KiraEcho => {
            builder.add_effect(DelayBuilder::new().delay_time(Duration::from_secs(1)));
        }
    }
    let mut track = manager.add_sub_track(builder).unwrap();
    if let (Some(r), Effect::Reverb { mix }) = (&mut reverb, effect) {
        let room = Room {
            feedback: 0.85,
            damping: 0.3,
        };
        r.set(room, mix, now);
    }
    if let (Some(e), Effect::Echo { mix }) = (&mut echo, effect) {
        e.set(1.0, 0.35, mix, now);
    }
    if playing {
        track.play(sound().loop_region(..)).unwrap();
    }
    let backend = manager.backend_mut();
    let mut run = |quanta: usize| {
        let start = Instant::now();
        for _ in 0..quanta {
            backend.on_start_processing();
            backend.process();
        }
        start.elapsed().as_secs_f64() * 1e6 / quanta as f64
    };
    // Past the second's echo line, so a quiet one is asleep.
    run(800);
    run(QUANTA)
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Seconds a sound's tail takes to fall 60 dB through a reverb (its decay
/// from 5 to 35 dB down, doubled: RT30).
fn tail(feedback: f32, damping: f32) -> f64 {
    let mut m = Mixer::new(RATE).unwrap();
    let burst: Vec<f32> = noise(0.25).take(4800).collect();
    m.load_sound(1, RATE, 1, &burst);
    let send = |m: &mut Mixer, command: Command| {
        let mut batch = Vec::new();
        command.encode(&mut batch);
        m.apply(&batch);
    };
    let room = Command::BusReverb {
        bus: 0,
        mix: 1.0,
        feedback,
        damping,
        tween: 0.0,
    };
    send(&mut m, room);
    m.render(128);
    let play = Command::Play {
        voice: 1,
        sound: 1,
        target: Target::Bus(0),
        db: 0.0,
        rate: 1.0,
        pan: 0.0,
        looping: false,
    };
    send(&mut m, play);
    for _ in 0..38 {
        m.render(128);
    }
    // The energy still to come, from each quantum after the burst.
    let mut energy: Vec<f64> = (0..RATE as usize / 128 * 30)
        .map(|_| m.render(128)[..128].iter().map(|s| (s * s) as f64).sum())
        .collect();
    for i in (0..energy.len() - 1).rev() {
        energy[i] += energy[i + 1];
    }
    let at = |down: f64| {
        let limit = energy[0] * 10f64.powf(-down / 10.0);
        let quantum = energy.iter().position(|&e| e < limit);
        quantum.unwrap_or(energy.len()) as f64 * 128.0 / RATE as f64
    };
    (at(35.0) - at(5.0)) * 2.0
}

fn main() {
    let cases = [
        ("reverb, playing", Effect::Reverb { mix: 0.5 }, true),
        ("reverb, its bus quiet", Effect::Reverb { mix: 0.5 }, false),
        ("reverb, mix 0", Effect::Reverb { mix: 0.0 }, true),
        ("kira's reverb", Effect::KiraReverb, true),
        ("echo 1 s, playing", Effect::Echo { mix: 0.5 }, true),
        ("echo 1 s, its bus quiet", Effect::Echo { mix: 0.5 }, false),
        ("echo 1 s, mix 0", Effect::Echo { mix: 0.0 }, true),
        ("kira's delay, 1 s", Effect::KiraEcho, true),
    ];
    let mut costs = vec![Vec::new(); cases.len()];
    let mut voice = Vec::new();
    // Interleaved, so the machine's moods fall on all alike.
    for _ in 0..9 {
        let quiet = time(Effect::None, false);
        let playing = time(Effect::None, true);
        voice.push(playing - quiet);
        for (cost, &(_, effect, plays)) in costs.iter_mut().zip(&cases) {
            cost.push(time(effect, plays) - if plays { playing } else { quiet });
        }
    }
    println!("us a 128-frame quantum at 48 kHz (median of 9 runs of {QUANTA}):");
    println!("  {:<26}{:6.2}", "a voice", median(voice));
    for (cost, (name, ..)) in costs.into_iter().zip(cases) {
        println!("  {name:<26}{:6.2}", median(cost));
    }
    println!("the reverb's tail, seconds to fall 60 dB, by feedback (damping 0, 0.3, 0.6):");
    for feedback in [0.5, 0.7, 0.8, 0.85, 0.9, 0.95, 0.98] {
        let [a, b, c] = [0.0, 0.3, 0.6].map(|d| tail(feedback, d));
        println!("  {feedback:<6}{a:6.2}{b:6.2}{c:6.2}");
    }
}
