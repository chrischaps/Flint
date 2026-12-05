//! #2075 through the web's mixer: a placed sound moved after it starts pans
//! from where it is now, and a loop driven past a still listener at 20 m/s
//! with Doppler on is heard higher coming and lower going, by v/c each way.
//! The worklet's `Mixer` renders here, natively; what it hears is measured
//! from its samples, never from what the engine says it sent.

use super::*;
use crate::doppler::SPEED_OF_SOUND;
use crate::remote::Link;

/// 441 Hz at 44.1 kHz: exactly 100 samples a cycle, so a second's loop
/// wraps without a seam a zero-crossing count would trip on.
fn tone() -> Vec<f32> {
    (0..44_100)
        .map(|i| (i as f32 * std::f32::consts::TAU / 100.0).sin() * 0.5)
        .collect()
}

const RATE: usize = 48_000;
const FRAME: f64 = 1.0 / 60.0;

/// The worklet's mixer fed what the engine wrote, rendered a frame at a
/// time on the samples' own clock.
struct Worklet {
    link: Link,
    mixer: flint_audio_worklet::Mixer,
    rendered: usize,
}

impl Worklet {
    /// Deliver what the engine wrote and render up to `until` seconds: the
    /// left and right channels of what was rendered.
    fn render_to(&mut self, until: f64) -> (Vec<f32>, Vec<f32>) {
        let out = self.link.take();
        for l in &out.loads {
            self.mixer
                .load_sound(l.id, l.sample_rate, l.channels, &l.samples);
        }
        self.mixer.apply(&out.batch);
        let (mut left, mut right) = (Vec::new(), Vec::new());
        while self.rendered < (until * RATE as f64) as usize {
            // Planar: the left channel's 128 frames, then the right's
            let block = self.mixer.render(128);
            left.extend_from_slice(&block[..128]);
            right.extend_from_slice(&block[128..256]);
            self.rendered += 128;
        }
        (left, right)
    }
}

fn remote_engine() -> (AudioEngine, Worklet) {
    let mut engine = AudioEngine::silent();
    engine
        .load_sound_from_samples("hum", 44_100, &[&tone()])
        .unwrap();
    let link = Link::default();
    engine.start_remote(link.clone());
    engine.create_listener(Vec3::new(0.0, 0.0, 0.0)).unwrap();
    let mixer = flint_audio_worklet::Mixer::new(RATE as u32).unwrap();
    (
        engine,
        Worklet {
            link,
            mixer,
            rendered: 0,
        },
    )
}

/// Hz, from the rising zero crossings of `samples`.
fn pitch(samples: &[f32]) -> f64 {
    let rises: Vec<usize> = (1..samples.len())
        .filter(|&i| samples[i - 1] < 0.0 && samples[i] >= 0.0)
        .collect();
    let (first, last) = (rises[0], *rises.last().unwrap());
    (rises.len() - 1) as f64 * RATE as f64 / (last - first) as f64
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt()
}

const LOOP: KeyedPlay = KeyedPlay {
    volume: 1.0,
    pitch: 1.0,
    looping: true,
    bus: Bus::SFX,
    send: None,
    max_same: None,
};

/// What a pass heard: the pitch over the stretch coming and the stretch
/// going, and the pitch the engine was sending each frame.
struct Pass {
    coming: f64,
    going: f64,
    /// (seconds, x, the engine's Doppler shift) a frame
    shifts: Vec<(f64, f32, f64)>,
}

/// A loop driven along x at `speed` m/s, 3 m in front of a listener at the
/// origin, from x = -120 to 120, with Doppler `factor`. Coming is x from
/// -100 to -60, going from 60 to 100: the sound's line is within 3° of the
/// road there.
fn pass(speed: f32, factor: f64) -> Pass {
    let (mut engine, mut w) = remote_engine();
    let start = Vec3::new(-120.0, 0.0, -3.0);
    engine
        .play_keyed_at(1, "hum", start, (1.0, 400.0), 2.0, LOOP)
        .unwrap();
    assert!(engine.set_keyed_doppler(1, factor));
    let (mut coming, mut going) = (Vec::new(), Vec::new());
    let mut shifts = Vec::new();
    let frames = (240.0 / speed as f64 / FRAME) as usize;
    for f in 1..=frames {
        let t = f as f64 * FRAME;
        let at = Vec3::new(start.x + speed * t as f32, 0.0, start.z);
        assert!(engine.set_keyed_position(1, at));
        engine.move_sounds(FRAME);
        engine.pan_oneshots();
        shifts.push((t, at.x, engine.keyed_shift(1).unwrap()));
        let (left, _) = w.render_to(t);
        if (-100.0..-60.0).contains(&at.x) {
            coming.extend(left);
        } else if (60.0..100.0).contains(&at.x) {
            going.extend(left);
        }
    }
    assert_eq!(w.mixer.errors, 0);
    Pass {
        coming: pitch(&coming),
        going: pitch(&going),
        shifts,
    }
}

/// The issue's done-when: a looping source passing a still listener at
/// 20 m/s with `doppler = 1` measures above its pitch on the way in and
/// below on the way out, by v/c each way. Heard against the same pass with
/// Doppler off, so the mixer's resampling cancels.
#[test]
fn a_loop_passing_at_20_ms_is_higher_coming_and_lower_going_by_v_over_c() {
    let still = pass(20.0, 0.0);
    let heard = pass(20.0, 1.0);
    let v_over_c = 20.0 / SPEED_OF_SOUND as f64;
    let up = heard.coming / still.coming;
    let down = heard.going / still.going;
    // The line from the road to the ear, at the stretches' middle (80 m)
    let cos = 80.0 / (80.0f64 * 80.0 + 9.0).sqrt();
    let c = SPEED_OF_SOUND as f64;
    let (want_up, want_down) = (c / (c - 20.0 * cos), c / (c + 20.0 * cos));
    eprintln!(
        "still {:.2} / {:.2} Hz; coming x{up:.4} (physics {want_up:.4}), going x{down:.4} (physics {want_down:.4}); v/c {v_over_c:.4}",
        still.coming, still.going
    );
    assert!(
        (still.coming / still.going - 1.0).abs() < 1e-3,
        "off is off"
    );
    assert!((up - want_up).abs() < 2e-3, "coming: x{up}, not x{want_up}");
    assert!(
        (down - want_down).abs() < 2e-3,
        "going: x{down}, not x{want_down}"
    );
    // v/c each way, to first order: the shift up is (v/c)/(1 - v/c)
    assert!(((up - 1.0) / v_over_c - 1.0).abs() < 0.1, "up by v/c: {up}");
    assert!(
        ((1.0 - down) / v_over_c - 1.0).abs() < 0.1,
        "down by v/c: {down}"
    );
}

/// The shift swings from up to down as the loop passes, smoothly: no frame
/// moves it by more than its passing does over a frame, and it is 1 abreast.
#[test]
fn the_shift_swings_through_one_as_it_passes() {
    let heard = pass(20.0, 1.0);
    let abreast = heard
        .shifts
        .iter()
        .min_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
        .unwrap();
    assert!((abreast.2 - 1.0).abs() < 0.02, "abreast: {:?}", abreast);
    let worst_step = heard
        .shifts
        .windows(2)
        .skip(30)
        .map(|w| (w[1].2 - w[0].2).abs())
        .fold(0.0, f64::max);
    // Over 3 m of closest approach at 20 m/s it falls 0.12 in about 0.3 s
    assert!(worst_step < 0.01, "a frame's step: {worst_step}");
}

/// A cut: the source jumps 60 m in a frame. No shift is heard across it,
/// and a reset (a camera cut's signal) takes the listener's away at once.
#[test]
fn a_jump_is_no_swoop_and_a_reset_forgets_the_listeners_motion() {
    let (mut engine, _w) = remote_engine();
    let at = Vec3::new(-40.0, 0.0, -3.0);
    engine
        .play_keyed_at(1, "hum", at, (1.0, 400.0), 2.0, LOOP)
        .unwrap();
    engine.set_keyed_doppler(1, 1.0);
    for f in 0..60 {
        let x = at.x + 20.0 * (f as f32 * FRAME as f32);
        engine.set_keyed_position(1, Vec3::new(x, 0.0, at.z));
        engine.move_sounds(FRAME);
    }
    let coming = engine.keyed_shift(1).unwrap();
    assert!(coming > 1.05, "coming: {coming}");
    engine.set_keyed_position(1, Vec3::new(40.0, 0.0, at.z));
    engine.move_sounds(FRAME);
    assert_eq!(engine.keyed_shift(1), Some(1.0), "a jump stops it");

    // The listener runs at a still source, then the camera cuts
    for f in 0..60 {
        let z = -(f as f32) * 20.0 * FRAME as f32;
        engine.update_listener(Vec3::new(40.0, 0.0, 30.0 + z), 0.0, 0.0);
        engine.move_sounds(FRAME);
    }
    let running = engine.keyed_shift(1).unwrap();
    assert!(running > 1.04, "running at it: {running}");
    engine.reset_motion();
    engine.move_sounds(FRAME);
    assert_eq!(engine.keyed_shift(1), Some(1.0), "forgotten across the cut");
}

/// `set_sound_position`'s engine call: a one-shot started on the left and
/// moved to the right is heard on the right, and Doppler off sends no
/// rate at all.
#[test]
fn a_moved_sound_pans_from_where_it_is_now() {
    let (mut engine, mut w) = remote_engine();
    let left = Vec3::new(-4.0, 0.0, -1.0);
    engine
        .play_keyed_at(1, "hum", left, (1.0, 25.0), 2.0, KeyedPlay::default())
        .unwrap();
    engine.pan_oneshots();
    let (l, r) = w.render_to(0.1);
    let (l, r) = (rms(&l[2400..]), rms(&r[2400..]));
    assert!(l > 2.0 * r, "on the left: {l} / {r}");

    assert!(engine.set_keyed_position(1, Vec3::new(4.0, 0.0, -1.0)));
    assert_eq!(engine.keyed_position(1), Some(Vec3::new(4.0, 0.0, -1.0)));
    engine.move_sounds(FRAME);
    engine.pan_oneshots();
    let (l, r) = w.render_to(0.2);
    let (l, r) = (rms(&l[2400..]), rms(&r[2400..]));
    assert!(r > 2.0 * l, "moved to the right: {l} / {r}");
    assert_eq!(
        engine.keyed_shift(1),
        Some(1.0),
        "Doppler is off by default"
    );

    // A sound on a bus has no place; an unknown key is nothing
    engine.play_keyed(2, "hum", LOOP).unwrap();
    assert!(!engine.set_keyed_position(2, Vec3::ZERO));
    assert!(!engine.set_keyed_doppler(2, 1.0));
    assert!(!engine.set_keyed_position(99, Vec3::ZERO));
    assert_eq!(w.mixer.errors, 0);
}

/// A pitch set under a Doppler shift is heard times the shift, and a
/// project's default factor reaches a sound placed after it is set.
#[test]
fn a_pitch_under_a_shift_and_the_projects_default() {
    let (mut engine, w) = remote_engine();
    engine.set_default_doppler(1.0);
    assert_eq!(engine.default_doppler(), 1.0);
    let at = Vec3::new(-40.0, 0.0, -3.0);
    engine
        .play_keyed_at(1, "hum", at, (1.0, 400.0), 2.0, LOOP)
        .unwrap();
    for f in 0..60 {
        let x = at.x + 20.0 * (f as f32 * FRAME as f32);
        engine.set_keyed_position(1, Vec3::new(x, 0.0, at.z));
        engine.move_sounds(FRAME);
    }
    let shift = engine.keyed_shift(1).unwrap();
    assert!(shift > 1.05, "the default is on: {shift}");
    // The rate sent for pitch 2 is 2 times the shift
    use crate::remote::protocol::{Command, Reader};
    w.link.take();
    assert!(engine.set_keyed_pitch(1, 2.0, Duration::ZERO));
    let out = w.link.take();
    let rates: Vec<f32> = Reader::new(&out.batch)
        .filter_map(|c| match c {
            Command::VoiceRate { rate, .. } => Some(rate),
            _ => None,
        })
        .collect();
    assert_eq!(rates.len(), 1, "{rates:?}");
    assert!((rates[0] as f64 - 2.0 * shift).abs() < 1e-4, "{rates:?}");
    engine.set_default_doppler(f64::NAN);
    assert_eq!(engine.default_doppler(), 0.0);
}

/// A sound's send (#2077) is the same sound heard in the room, so it
/// shifts with it: every rate the sound is sent, its send is sent too, a
/// pitch change under a shift included.
#[test]
fn a_sends_voice_shifts_with_its_sound() {
    use crate::remote::protocol::{Command, Reader};
    let (mut engine, w) = remote_engine();
    let at = Vec3::new(-40.0, 0.0, -3.0);
    let sent = KeyedPlay {
        send: Some(SendTo {
            bus: Bus::MUSIC,
            volume: 0.5,
        }),
        ..LOOP
    };
    engine
        .play_keyed_at(1, "hum", at, (1.0, 400.0), 2.0, sent)
        .unwrap();
    assert!(engine.set_keyed_doppler(1, 1.0));
    w.link.take();
    // (voice, rate) of each rate sent
    let rates = |batch: &[u8]| -> Vec<(u32, f32)> {
        Reader::new(batch)
            .filter_map(|c| match c {
                Command::VoiceRate { voice, rate, .. } => Some((voice, rate)),
                _ => None,
            })
            .collect()
    };
    let mut voices = std::collections::BTreeSet::new();
    for f in 0..60 {
        let x = at.x + 20.0 * (f as f32 * FRAME as f32);
        engine.set_keyed_position(1, Vec3::new(x, 0.0, at.z));
        engine.move_sounds(FRAME);
        let frame = rates(&w.link.take().batch);
        // Two voices or none, at one rate
        assert!(frame.len() == 2 || frame.is_empty(), "{frame:?}");
        if let [a, b] = frame[..] {
            assert_eq!(a.1, b.1, "frame {f}: {frame:?}");
            voices.extend([a.0, b.0]);
        }
    }
    assert_eq!(voices.len(), 2, "the sound and its send: {voices:?}");
    let shift = engine.keyed_shift(1).unwrap();
    assert!(shift > 1.05, "{shift}");
    assert!(engine.set_keyed_pitch(1, 2.0, Duration::ZERO));
    let pitched = rates(&w.link.take().batch);
    assert_eq!(pitched.len(), 2, "{pitched:?}");
    for (_, rate) in pitched {
        assert!((rate as f64 - 2.0 * shift).abs() < 1e-4, "{rate}");
    }
}

/// The presentation's timeline: a loop passing 3 m in front at 20 m/s with
/// Doppler 1, every 0.1 s of mixer output: the time, where it is, the shift
/// the engine sent, the pitch the worklet's samples measure against the
/// tone's 441 Hz, and each ear's loudness. Prints CSV.
#[test]
#[ignore]
fn pass_timeline() {
    let (mut engine, mut w) = remote_engine();
    let start = Vec3::new(-60.0, 0.0, -3.0);
    engine
        .play_keyed_at(1, "hum", start, (1.0, 400.0), 2.0, LOOP)
        .unwrap();
    engine.set_keyed_doppler(1, 1.0);
    println!("t,x,shift_sent,heard_ratio,left_rms,right_rms");
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for f in 1..=360 {
        let t = f as f64 * FRAME;
        let at = Vec3::new(start.x + 20.0 * t as f32, 0.0, start.z);
        engine.set_keyed_position(1, at);
        engine.move_sounds(FRAME);
        engine.pan_oneshots();
        let (l, r) = w.render_to(t);
        left.extend(l);
        right.extend(r);
        if f % 6 == 0 {
            println!(
                "{t:.2},{:.2},{:.5},{:.5},{:.4},{:.4}",
                at.x,
                engine.keyed_shift(1).unwrap(),
                pitch(&left) / 441.0,
                rms(&left),
                rms(&right)
            );
            left.clear();
            right.clear();
        }
    }
}

/// The presentation's recording: an engine-like hum (110 Hz and its first
/// eleven harmonics) driven past 3 m in front at 20 m/s, through the
/// worklet's mixer, Doppler on and off, written as 16-bit stereo WAVs at
/// 24 kHz into the temp folder (paths printed). What the presentation plays.
#[test]
#[ignore]
fn pass_recording() {
    let hum: Vec<f32> = (0..44_100)
        .map(|i| {
            let t = i as f32 / 44_100.0;
            (1..=12)
                .map(|h| (std::f32::consts::TAU * 110.0 * h as f32 * t).sin() / h as f32)
                .sum::<f32>()
                * 0.25
        })
        .collect();
    for (factor, name) in [(1.0, "on"), (0.0, "off")] {
        let (mut engine, mut w) = remote_engine();
        engine
            .load_sound_from_samples("engine", 44_100, &[&hum])
            .unwrap();
        let start = Vec3::new(-60.0, 0.0, -3.0);
        engine
            .play_keyed_at(1, "engine", start, (1.0, 400.0), 2.0, LOOP)
            .unwrap();
        engine.set_keyed_doppler(1, factor);
        let (mut left, mut right) = (Vec::new(), Vec::new());
        for f in 1..=360 {
            let t = f as f64 * FRAME;
            let at = Vec3::new(start.x + 20.0 * t as f32, 0.0, start.z);
            engine.set_keyed_position(1, at);
            engine.move_sounds(FRAME);
            engine.pan_oneshots();
            let (l, r) = w.render_to(t);
            left.extend(l);
            right.extend(r);
        }
        let path = std::env::temp_dir().join(format!("flint-doppler-pass-{name}.wav"));
        write_wav(&path, &left, &right);
        println!("{}", path.display());
    }
}

/// 16-bit stereo PCM at half the mixer's rate (each two frames averaged).
fn write_wav(path: &std::path::Path, left: &[f32], right: &[f32]) {
    let rate = (RATE / 2) as u32;
    let frames = left.len() / 2;
    let mut data = Vec::with_capacity(frames * 4);
    for i in 0..frames {
        for ch in [left, right] {
            let s = (ch[2 * i] + ch[2 * i + 1]) * 0.5;
            data.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32_000.0) as i16).to_le_bytes());
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 4).to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&data);
    std::fs::write(path, out).unwrap();
}
