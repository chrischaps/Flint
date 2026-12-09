//! How many placed one-shots of one sound play at once (#2073): four by
//! default, the oldest faded out over [`STEAL_FADE`] to make room; a call's
//! `max_same` or the project's `[audio] oneshots_per_sound` asks for
//! another number. Heard through the worklet's mixer, so they run without
//! a sound card: what the engine sends is what the browser's audio thread
//! (and, by the same commands, kira here) would play.

use super::{AudioEngine, KeyedPlay, MAX_ONESHOTS_PER_SOUND, STEAL_FADE};
use crate::bus::Buses;
use crate::remote::Link;
use flint_core::Vec3;

const RATE: usize = 48_000;
const QUANTUM: usize = 128;

/// A bell: a struck partial and an inharmonic one above it (2.76 times,
/// so no note of the scale lands on another's partial), ringing 2.6 s as
/// Soundings' does, dying away and faded out over its last 50 ms.
fn bell() -> Vec<f32> {
    const SECS: f32 = 2.6;
    (0..(44_100.0 * SECS) as usize)
        .map(|i| {
            let t = i as f32 / 44_100.0;
            let ring = (t * 523.25 * std::f32::consts::TAU).sin()
                + 0.4 * (t * 523.25 * 2.76 * std::f32::consts::TAU).sin();
            let end = ((SECS - t) / 0.05).min(1.0);
            0.04 * ring * (-t * 0.8).exp() * end
        })
        .collect()
}

/// A tone that holds its level, for counting voices by loudness.
fn hold() -> Vec<f32> {
    (0..88_200)
        .map(|i| (i as f32 * 0.0627).sin() * 0.05)
        .collect()
}

struct Worklet {
    link: Link,
    mixer: flint_audio_worklet::Mixer,
}

impl Worklet {
    /// Deliver what the engine wrote.
    fn deliver(&mut self) {
        let out = self.link.take();
        for l in &out.loads {
            self.mixer
                .load_sound(l.id, l.sample_rate, l.channels, &l.samples);
        }
        self.mixer.apply(&out.batch);
    }

    /// Render `quanta` blocks: each block's RMS over both channels.
    fn render(&mut self, quanta: usize) -> Vec<f32> {
        (0..quanta)
            .map(|_| {
                let block = self.mixer.render(QUANTUM);
                (block.iter().map(|s| s * s).sum::<f32>() / block.len() as f32).sqrt()
            })
            .collect()
    }

    /// Deliver, then the peak over `quanta` blocks rendered after the steal
    /// fade has run out.
    fn peak_after_fade(&mut self, quanta: usize) -> f32 {
        self.deliver();
        let fade = STEAL_FADE.as_secs_f64() * RATE as f64 / QUANTUM as f64;
        for _ in 0..(fade.ceil() as usize + 4) {
            self.mixer.render(QUANTUM);
        }
        let mut peak = 0.0f32;
        for _ in 0..quanta {
            let block = self.mixer.render(QUANTUM);
            peak = block.iter().fold(peak, |a, s| a.max(s.abs()));
        }
        peak
    }
}

fn remote_engine(sound: &str, samples: &[f32]) -> (AudioEngine, Worklet) {
    let mut engine = AudioEngine::silent();
    engine
        .load_sound_from_samples(sound, 44_100, &[samples])
        .unwrap();
    let link = Link::default();
    engine.start_remote(link.clone());
    engine.create_listener(Vec3::new(0.0, 0.0, 0.0)).unwrap();
    let mixer = flint_audio_worklet::Mixer::new(RATE as u32).unwrap();
    (engine, Worklet { link, mixer })
}

/// A major scale up from the sample's own note.
const SCALE: [f64; 8] = [1.0, 1.122, 1.26, 1.335, 1.498, 1.682, 1.888, 2.0];

const HERE: Vec3 = Vec3 {
    x: 0.0,
    y: 0.0,
    z: 2.0,
};

/// Place `sound` under `key` at [`HERE`], with `max_same`.
fn ring(engine: &mut AudioEngine, key: u64, sound: &str, max_same: Option<usize>) {
    ring_at_pitch(engine, key, sound, 1.0, max_same);
}

fn ring_at_pitch(
    engine: &mut AudioEngine,
    key: u64,
    sound: &str,
    pitch: f64,
    max_same: Option<usize>,
) {
    let play = KeyedPlay {
        pitch,
        max_same,
        ..KeyedPlay::default()
    };
    engine
        .play_keyed_at(key, sound, HERE, (1.0, 25.0), 2.0, play)
        .unwrap();
}

fn playing(engine: &AudioEngine) -> Vec<u64> {
    let mut keys: Vec<u64> = engine.playing_keys().collect();
    keys.sort();
    keys
}

/// The issue's done-when: eight placed one-shots of one sound started with
/// `max_same: 8` all play; without it the first four are faded, as before.
/// Counted by the engine's keys and heard by the mixer: eight voices of a
/// held tone in phase are eight times one voice's peak, four are four.
#[test]
fn eight_placed_one_shots_with_max_same_eight_all_play_and_without_it_four_fade() {
    let one = {
        let (mut engine, mut worklet) = remote_engine("hum", &hold());
        ring(&mut engine, 1, "hum", None);
        worklet.peak_after_fade(40)
    };
    assert!(one > 0.0);

    for (max_same, kept) in [(Some(8), 8usize), (None, MAX_ONESHOTS_PER_SOUND)] {
        let (mut engine, mut worklet) = remote_engine("hum", &hold());
        for key in 1..=8 {
            ring(&mut engine, key, "hum", max_same);
        }
        let first_kept = 8 - kept as u64 + 1;
        assert_eq!(
            playing(&engine),
            (first_kept..=8).collect::<Vec<_>>(),
            "max_same {max_same:?}: the newest {kept} play"
        );
        let stolen = engine.mix_counts().unwrap().stolen_oneshots;
        assert_eq!(stolen, 8 - kept as u64, "max_same {max_same:?}");
        let peak = worklet.peak_after_fade(40);
        let voices = peak / one;
        eprintln!("max_same {max_same:?}: {voices:.4} voices heard");
        assert!(
            (voices - kept as f32).abs() < 0.1,
            "max_same {max_same:?}: heard {voices:.2} voices, want {kept}"
        );
        assert_eq!(worklet.mixer.errors, 0);
    }
}

/// The project's `[audio] oneshots_per_sound` is the default a call with no
/// `max_same` gets, and a call's own number is the cap it plays under: a
/// later call that asks for fewer thins what's playing to its number.
#[test]
fn the_projects_number_is_the_default_and_a_calls_own_wins() {
    let manifest: toml::Table = "[audio]\noneshots_per_sound = 6\n".parse().unwrap();
    let table = Buses::from_manifest(&manifest, "flint.toml").unwrap();
    assert_eq!(table.oneshots_per_sound(), 6);

    let (mut engine, _worklet) = remote_engine("hum", &hold());
    assert_eq!(engine.oneshots_per_sound(), MAX_ONESHOTS_PER_SOUND);
    engine.set_buses(&table);
    assert_eq!(engine.oneshots_per_sound(), 6);
    for key in 1..=8 {
        ring(&mut engine, key, "hum", None);
    }
    assert_eq!(playing(&engine), (3..=8).collect::<Vec<_>>());

    // Asking for 2 leaves this one and the newest before it.
    ring(&mut engine, 9, "hum", Some(2));
    assert_eq!(playing(&engine), vec![8, 9]);

    // A loop is never counted nor stolen, nor is `play_sound` (not placed).
    let looping = KeyedPlay {
        looping: true,
        ..KeyedPlay::default()
    };
    engine
        .play_keyed_at(10, "hum", HERE, (1.0, 25.0), 2.0, looping)
        .unwrap();
    engine.play_keyed(11, "hum", KeyedPlay::default()).unwrap();
    ring(&mut engine, 12, "hum", Some(1));
    assert_eq!(playing(&engine), vec![10, 11, 12]);
}

/// A manifest's `oneshots_per_sound` is a whole number, 1 or more; the
/// error names the file and the key.
#[test]
fn a_bad_oneshots_per_sound_names_its_file_and_key() {
    for text in [
        "[audio]\noneshots_per_sound = 0\n",
        "[audio]\noneshots_per_sound = 2.5\n",
        "[audio]\noneshots_per_sound = \"many\"\n",
    ] {
        let err = Buses::from_manifest(&text.parse().unwrap(), "flint.toml")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("flint.toml: [audio] oneshots_per_sound: should be a whole number"),
            "{text}: {err}"
        );
    }
    let err = Buses::from_manifest(&"[audio]\noneshots = 8\n".parse().unwrap(), "flint.toml")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("oneshots_per_sound"),
        "the keys are named: {err}"
    );
}

/// Soundings' carillon (#2073): a row of eight bells 0.2 s apart, a major
/// scale up from one sample at one place (another pitch is still the same
/// sound to the cap). Capped at four, the fifth stroke cuts the first
/// bell's tail, the sixth the second's, and so on; with `max_same: 8` every
/// bell rings on. Each bell is rendered alone too: after the last stroke
/// the capped row's energy is the last four bells' and the full row's is
/// all eight's (different notes, so their energies add). `--nocapture`
/// prints the envelopes, one RMS a 20 ms, for the change's presentation.
#[test]
fn a_row_of_eight_bells_keeps_its_tails_with_max_same() {
    let stroke = (0.2 * RATE as f64 / QUANTUM as f64).round() as usize;
    let length = stroke * 20;
    // Each block's energy (mean square) of the row; `only` strikes that
    // bell alone, at its time.
    let row = |max_same: Option<usize>, only: Option<u64>| {
        let (mut engine, mut worklet) = remote_engine("bell", &bell());
        let mut energy = Vec::new();
        for (key, pitch) in (1..=8).zip(SCALE) {
            if only.is_none_or(|k| k == key) {
                ring_at_pitch(&mut engine, key, "bell", pitch, max_same);
            }
            worklet.deliver();
            energy.extend(worklet.render(stroke));
        }
        energy.extend(worklet.render(length - energy.len()));
        let stolen = engine.mix_counts().unwrap().stolen_oneshots;
        (energy.iter().map(|r| r * r).collect::<Vec<f32>>(), stolen)
    };
    let (capped, stolen_capped) = row(None, None);
    let (all, stolen_all) = row(Some(8), None);
    assert_eq!((stolen_capped, stolen_all), (4, 0));
    let alone: Vec<Vec<f32>> = (1..=8).map(|k| row(None, Some(k)).0).collect();

    let block_at = |secs: f64| (secs * RATE as f64 / QUANTUM as f64) as usize;
    let (from, to) = (block_at(1.6), block_at(2.0));
    let sum = |v: &[f32]| v[from..to].iter().sum::<f32>();
    let bells =
        |keys: std::ops::RangeInclusive<usize>| -> f32 { keys.map(|k| sum(&alone[k - 1])).sum() };
    let (last_four, first_four) = (bells(5..=8), bells(1..=4));
    let near = |got: f32, want: f32| (got / want - 1.0).abs() < 0.05;
    assert!(
        near(sum(&capped), last_four),
        "capped: {} against bells 5-8 alone {last_four}",
        sum(&capped)
    );
    assert!(
        near(sum(&all), last_four + first_four),
        "max_same 8: {} against all eight alone {}",
        sum(&all),
        last_four + first_four
    );
    eprintln!(
        "energy 1.6-2.0 s: capped {} bells 5-8 alone {last_four}; max_same 8 {} all eight alone {}",
        sum(&capped),
        sum(&all),
        last_four + first_four
    );
    // And the first four are no whisper: the cap cut what is still heard.
    assert!(
        first_four > 0.25 * last_four,
        "{first_four} against {last_four}"
    );
    // Until the fifth stroke the two rows are one mix.
    let five = block_at(0.8);
    assert_eq!(capped[..five], all[..five]);

    let per = block_at(0.02);
    let line = |v: &[f32]| {
        v.chunks(per)
            .map(|c| format!("{:.6}", (c.iter().sum::<f32>() / c.len() as f32).sqrt()))
            .collect::<Vec<_>>()
            .join(",")
    };
    eprintln!("capped:{}", line(&capped));
    eprintln!("max_same_8:{}", line(&all));
    for (k, a) in alone.iter().enumerate() {
        eprintln!("bell_{}:{}", k + 1, line(a));
    }
}
