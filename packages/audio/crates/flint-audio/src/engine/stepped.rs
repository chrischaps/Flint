//! kira on the game clock (#2070): a mix with no device, rendered by hand a
//! frame's game time at a time, for a run whose frames are stepped (a
//! headless playtest).
//!
//! Its handles are kira's, so everything a script or a source asks of the
//! sound answers as it does in play: a one-shot plays for its length over
//! its pitch, a loop until it is stopped, a stop fades, a source's position
//! moves with game time and a bus ducks under another. Nothing is heard: the
//! samples are made and let go, unless the run asked for them kept
//! ([`SteppedClock::keep`], a filmed take's sound, #2067): then every one is
//! on the tape from the first, and the same every run.

use super::backend::Unhosted;
use super::local::Hosts;
use crate::clocked::ClockedMixer;
use kira::backend::{Backend, Renderer};
use kira::AudioManager;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The rate a stepped mix renders at: the device's, so a sound's length and
/// a tween's land on the samples they would in play.
pub const STEPPED_RATE: u32 = 48_000;

/// How far a [`Stepped`] mix has got: frames rendered, at its rate. kira
/// keeps its backend to itself, so the mixer reads the clock through this.
#[derive(Debug, Clone)]
pub(crate) struct SteppedClock {
    frames: Arc<AtomicU64>,
    sample_rate: u32,
    /// The samples rendered since [`keep`](Self::keep), interleaved stereo
    /// (#2067); `None` lets them go.
    tape: Arc<Mutex<Option<Vec<f32>>>>,
}

impl SteppedClock {
    pub(crate) fn new(sample_rate: u32) -> Self {
        Self {
            frames: Arc::default(),
            sample_rate: sample_rate.max(1),
            tape: Arc::default(),
        }
    }

    /// Game seconds rendered so far.
    pub(crate) fn secs(&self) -> f64 {
        self.frames.load(Ordering::Relaxed) as f64 / self.sample_rate as f64
    }

    /// Keep every sample rendered from now on (#2067). Asked before the
    /// first render, the tape is the whole run. Asked again, it keeps on.
    pub(crate) fn keep(&self) {
        let mut tape = self.tape.lock().unwrap_or_else(|e| e.into_inner());
        tape.get_or_insert_with(Vec::new);
    }

    /// The mix kept since [`keep`](Self::keep), handed over; the tape
    /// stops. `None` when nothing was kept.
    pub(crate) fn take(&self) -> Option<flint_core::sound::Mix> {
        let samples = self.tape.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        Some(flint_core::sound::Mix {
            sample_rate: self.sample_rate,
            channels: 2,
            samples,
        })
    }
}

impl Default for SteppedClock {
    fn default() -> Self {
        Self::new(STEPPED_RATE)
    }
}

/// A kira backend with no device: it keeps the renderer and runs it only
/// when [`advance`](Stepped::advance) says.
pub(crate) struct Stepped {
    renderer: Option<Renderer>,
    sample_rate: u32,
    /// Frames rendered since the start.
    clock: SteppedClock,
    /// Game time asked for and not yet a whole frame, in frames.
    owed: f64,
    /// One render's samples, interleaved stereo: made and let go.
    buf: Vec<f32>,
}

impl Stepped {
    /// Render `secs` of game time: every command sent since the last call
    /// is taken first, as a device callback takes them.
    pub(crate) fn advance(&mut self, secs: f64) {
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        if !secs.is_finite() || secs <= 0.0 {
            return;
        }
        self.owed += secs * self.sample_rate as f64;
        // A hair under a whole frame is that frame: 1/60 s at 48 kHz is
        // 800 frames, in floating point a little either side of it.
        let whole = (self.owed + 1e-6).floor();
        self.owed -= whole;
        let mut left = whole as u64;
        // One lock a frame, held over the frame's renders: nothing else
        // takes it while the game is stepping
        let mut tape = self.clock.tape.lock().unwrap_or_else(|e| e.into_inner());
        renderer.on_start_processing();
        while left > 0 {
            let n = left.min((self.buf.len() / 2) as u64) as usize;
            renderer.process(&mut self.buf[..n * 2], 2);
            if let Some(tape) = tape.as_mut() {
                tape.extend_from_slice(&self.buf[..n * 2]);
            }
            left -= n as u64;
            self.clock.frames.fetch_add(n as u64, Ordering::Relaxed);
        }
        drop(tape);
        // kira stores each sound's position as a render begins, so a
        // device's reads one callback behind. Here nothing runs between
        // two advances: begin the next render now, and a handle reads
        // where the mix stands, game time to the sample. What is sent
        // meanwhile is taken by the next call's.
        renderer.on_start_processing();
    }

    /// Take every command sent so far (#2153): one frame mixed, kept
    /// nowhere and not on the clock. kira moves a level to where it is
    /// sent over the chunk it lands in, and a chunk of one frame ends
    /// there, so the next render starts with every level in place. The
    /// engine asks only before anything has been mixed or played, when the
    /// frame moves nothing on.
    pub(crate) fn settle(&mut self) {
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        renderer.on_start_processing();
        let mut frame = [0.0f32; 2];
        renderer.process(&mut frame, 2);
        renderer.on_start_processing();
    }
}

impl Backend for Stepped {
    type Settings = SteppedClock;
    type Error = std::convert::Infallible;

    fn setup(clock: SteppedClock, internal_buffer_size: usize) -> Result<(Self, u32), Self::Error> {
        let sample_rate = clock.sample_rate;
        Ok((
            Self {
                renderer: None,
                sample_rate,
                clock,
                owed: 0.0,
                // A few of kira's chunks a render, so a frame is a handful
                buf: vec![0.0; internal_buffer_size.max(1) * 2 * 8],
            },
            sample_rate,
        ))
    }

    fn start(&mut self, renderer: Renderer) -> Result<(), Self::Error> {
        self.renderer = Some(renderer);
        Ok(())
    }
}

impl Hosts for Stepped {
    /// A music suite plays on it too, on the same clock.
    fn lend(manager: &mut AudioManager<Self>) -> Result<&mut dyn ClockedMixer, Unhosted> {
        Ok(manager)
    }

    fn advance(manager: &mut AudioManager<Self>, secs: f64) {
        manager.backend_mut().advance(secs);
    }

    fn settle(manager: &mut AudioManager<Self>) {
        manager.backend_mut().settle();
    }
}

#[cfg(test)]
mod tests {
    use super::super::{AudioEngine, KeyedPlay};
    use crate::{AudioSystem, Bus, Buses};
    use flint_ecs::FlintWorld;
    use flint_runtime::RuntimeSystem;

    const STEP: f64 = 1.0 / 60.0;
    const RATE: u32 = 44_100;

    /// `secs` of a quiet tone.
    fn tone(secs: f64) -> Vec<f32> {
        (0..(secs * RATE as f64) as usize)
            .map(|i| (i as f32 * 0.0627).sin() * 0.25)
            .collect()
    }

    fn stepped_with(sounds: &[(&str, f64)]) -> AudioEngine {
        let mut e = AudioEngine::silent();
        for &(name, secs) in sounds {
            e.load_sound_from_samples(name, RATE, &[&tone(secs)])
                .unwrap();
        }
        e.start_stepped();
        assert!(e.is_available());
        assert_eq!(e.game_clock(), Some(0.0));
        e
    }

    fn frames(secs: f64) -> usize {
        (secs / STEP).round() as usize
    }

    /// #2070's first done-when, on the engine: three calls queued on
    /// `is_keyed_playing` start one after another, each on the frame the
    /// last one ends, by game time alone.
    #[test]
    fn three_queued_one_shots_start_each_as_the_last_one_ends() {
        let mut e = stepped_with(&[("call", 0.5)]);
        let mut starts = Vec::new();
        let mut last = None;
        for frame in 0..frames(2.0) {
            let t = frame as f64 * STEP;
            if starts.len() < 3 && last.is_none_or(|k| !e.is_keyed_playing(k)) {
                let key = starts.len() as u64 + 1;
                e.play_keyed(key, "call", KeyedPlay::default()).unwrap();
                starts.push(t);
                last = Some(key);
            }
            e.cleanup_finished_oneshots();
            e.advance(STEP);
        }
        assert_eq!(starts.len(), 3, "{starts:?}");
        for (n, pair) in starts.windows(2).enumerate() {
            assert!(
                (pair[1] - pair[0] - 0.5).abs() < 1e-9,
                "call {} came {} s after call {}: {starts:?}",
                n + 2,
                pair[1] - pair[0],
                n + 1
            );
        }
        let account = e.account();
        assert_eq!(account.started, 3);
        assert_eq!(account.sounds.get("call").map(|c| c.started), Some(3));
        assert_eq!(account.by_bus.get("sfx"), Some(&3));
        assert!((e.game_clock().unwrap() - 2.0).abs() < 1e-3);
    }

    /// #2158 as FlintKart heard it: a race's `set_bus_volume("music", 0.0)`
    /// and its fade up to 0.3 over a second, on one frame of a stepped run
    /// (mixed at the next frame's start, followed at its end), rise from
    /// silence: -40.2 dB 0.4 s in, where they were heard at -4.2.
    #[test]
    fn a_set_and_a_fade_on_one_frame_rise_from_the_set() {
        let mut e = stepped_with(&[("hum", 2.0)]);
        let music = KeyedPlay {
            bus: Bus::MUSIC,
            looping: true,
            ..Default::default()
        };
        e.play_keyed(1, "hum", music).unwrap();
        assert!(e.keep_mix());
        let at = 7.0 * STEP;
        for frame in 0..frames(1.4) {
            e.advance(STEP);
            if frame == 6 {
                e.set_bus_volume(Bus::MUSIC, 0.0);
                e.fade_bus_volume(Bus::MUSIC, 0.3, 1.0);
            }
            e.update_ducks([]);
        }
        let mix = e.take_mix().unwrap();
        let rms = |from: f64, secs: f64| {
            let frame = |t: f64| (t * mix.sample_rate as f64) as usize;
            let left: Vec<f32> = mix.samples[frame(from) * 2..frame(from + secs) * 2]
                .iter()
                .step_by(2)
                .copied()
                .collect();
            (left.iter().map(|s| s * s).sum::<f32>() / left.len() as f32).sqrt()
        };
        let full = rms(0.0, 0.1);
        let db = |t: f64| 20.0 * (rms(t - 0.02, 0.04) / full).log10();
        for (secs, want) in [(0.4, -40.2), (0.8, -20.4), (1.2, -10.46)] {
            let heard = db(at + secs);
            assert!(
                (heard - want).abs() < 1.5,
                "{secs} s in: {heard} dB, not {want}"
            );
        }
    }

    /// The mixer's clock is game time: a run that steps 2 s of game time
    /// in no wall time at all has mixed 2 s, to the sample.
    #[test]
    fn the_mix_is_on_game_time_to_the_sample() {
        let mut e = stepped_with(&[]);
        for _ in 0..120 {
            e.advance(STEP);
        }
        assert_eq!(e.game_clock(), Some(2.0), "120 frames of 800 samples");
        e.advance(0.0);
        e.advance(-1.0);
        e.advance(f64::NAN);
        assert_eq!(e.game_clock(), Some(2.0), "nothing to mix");
    }

    /// A one-shot plays for its length over its pitch; a loop plays until
    /// it is stopped.
    #[test]
    fn a_one_shot_lasts_its_length_over_its_pitch_and_a_loop_until_stopped() {
        let mut e = stepped_with(&[("line", 1.0)]);
        let fast = KeyedPlay {
            pitch: 2.0,
            ..Default::default()
        };
        let looping = KeyedPlay {
            looping: true,
            ..Default::default()
        };
        e.play_keyed(1, "line", fast).unwrap();
        e.play_keyed(2, "line", looping).unwrap();
        let mut ended = None;
        for frame in 1..=frames(3.0) {
            e.advance(STEP);
            if ended.is_none() && !e.is_keyed_playing(1) {
                ended = Some(frame as f64 * STEP);
            }
        }
        let ended = ended.expect("the one-shot ended");
        assert!(
            (ended - 0.5).abs() < 1e-9,
            "at pitch 2, on its frame: {ended}"
        );
        assert!(e.is_keyed_playing(2), "a loop plays on, three laps in");
        e.stop_keyed(2, std::time::Duration::from_millis(100));
        assert!(!e.is_keyed_playing(2), "stopped is not playing");
        assert_eq!(e.sounding_count(), 0);
    }

    /// A source's position moves with game time, wrapped for its loop.
    #[test]
    fn a_looping_sources_position_is_game_time_round_its_loop() {
        let mut system = AudioSystem::stepped();
        system
            .engine
            .load_sound_from_samples("audio/hum.ogg", RATE, &[&tone(0.25)])
            .unwrap();
        let mut world = FlintWorld::new();
        let id = world.spawn("hum").unwrap();
        let source: toml::Value = toml::toml! {
            file = "audio/hum.ogg"
            spatial = false
            loop = true
        }
        .into();
        world.set_component(id, "audio_source", source).unwrap();
        system.initialize(&mut world).unwrap();
        // Started at 0; from here each frame mixes a step
        let mut seen = Vec::new();
        for frame in 1..=frames(1.1) {
            system.advance(STEP);
            system.sample_positions();
            seen.push((frame as f64 * STEP, system.source_position(id)));
        }
        for &(t, at) in &seen[frames(0.1)..] {
            let at = at.expect("playing");
            let want = t % 0.25;
            let off = (at - want).abs().min(0.25 - (at - want).abs());
            assert!(off < 1e-3, "at {t:.4} s: {at:.4}, not {want:.4}");
        }
        assert_eq!(system.engine.account().playing, 1);
    }

    /// #2067: a kept mix is the run's samples, game time long, the sound
    /// in it from the frame it started on, and the same every run.
    #[test]
    fn a_kept_mix_is_game_time_long_starts_on_its_frame_and_repeats() {
        let run = || {
            let mut e = stepped_with(&[("bell", 0.3)]);
            assert!(e.keep_mix(), "a stepped mix keeps its samples");
            for frame in 0..frames(1.0) {
                // The bell is asked for on frame 30: at t = 0.5 s
                if frame == 30 {
                    e.play_keyed(1, "bell", KeyedPlay::default()).unwrap();
                }
                e.advance(STEP);
            }
            e.take_mix().expect("kept")
        };
        let mix = run();
        assert_eq!(mix.sample_rate, super::STEPPED_RATE);
        assert_eq!(mix.channels, 2);
        assert_eq!(mix.samples.len(), 48_000 * 2, "one second, stereo");
        assert!((mix.secs() - 1.0).abs() < 1e-12);
        let frame_of = |i: usize| i / 2;
        let first = mix
            .samples
            .iter()
            .position(|s| s.abs() > 1e-6)
            .map(frame_of)
            .expect("the bell is heard");
        assert!(
            (24_000..24_000 + 128).contains(&first),
            "the bell starts at 0.5 s, within a kira chunk: frame {first}"
        );
        let last = mix
            .samples
            .iter()
            .rposition(|s| s.abs() > 1e-6)
            .map(frame_of)
            .unwrap();
        assert!(
            last < 24_000 + 14_400 + 256,
            "and ends 0.3 s later: frame {last}"
        );
        let again = run();
        assert!(
            mix.samples
                .iter()
                .zip(&again.samples)
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "two runs, the same samples"
        );
        let mut e = stepped_with(&[]);
        assert!(e.take_mix().is_none(), "nothing kept, nothing handed over");
        let mut silent = AudioEngine::silent();
        assert!(!silent.keep_mix(), "a mix off the game clock keeps nothing");
    }

    /// A duck happens on the game clock, and the account counts it.
    #[test]
    fn a_line_on_voice_ducks_the_music_and_is_counted() {
        let mut e = stepped_with(&[("line", 0.5), ("song", 4.0)]);
        let manifest = r#"
            [audio.buses.music]
            duck = { under = "voice", by_db = -12, attack = 0.08, release = 0.6 }
            [audio.buses.voice]
        "#;
        e.set_buses(&Buses::from_manifest(&manifest.parse().unwrap(), "flint.toml").unwrap());
        let voice = e.bus("voice").unwrap();
        let on = |bus: Bus| KeyedPlay {
            bus,
            ..Default::default()
        };
        e.play_keyed(1, "song", on(Bus::MUSIC)).unwrap();
        e.play_keyed(2, "line", on(voice)).unwrap();
        let mut ducked = Vec::new();
        for _ in 0..frames(1.0) {
            e.advance(STEP);
            e.cleanup_finished_oneshots();
            e.update_ducks([]);
            ducked.push(e.is_ducked(Bus::MUSIC));
        }
        let held = ducked.iter().take_while(|d| **d).count();
        assert!(
            (held as f64 * STEP - 0.5).abs() <= 2.0 * STEP,
            "ducked for the line's half second: {held} frames"
        );
        let account = e.account();
        assert_eq!(account.ducks.get("music"), Some(&1));
        assert_eq!(account.by_bus.get("voice"), Some(&1));
    }

    /// #2068 on #2070's mixer: a playtest reads the mixer back as a run
    /// with a device does, the meters filled by the game-clock mix.
    #[test]
    fn a_playtest_reads_the_mixer_back() {
        let mut e = stepped_with(&[("song", 4.0)]);
        let song = KeyedPlay {
            bus: Bus::MUSIC,
            looping: true,
            ..Default::default()
        };
        e.play_keyed(1, "song", song).unwrap();
        for _ in 0..frames(0.5) {
            e.advance(STEP);
        }
        e.update_levels();
        assert!(!e.main_level().is_silent(), "the main track hears it");
        assert!(!e.bus_level(Bus::MUSIC).is_silent(), "and its bus");
        assert!(e.bus_level(Bus::SFX).is_silent(), "and no other");
        assert!(!e.keyed_level(1).unwrap().is_silent(), "and the sound");
        let at = e.keyed_playhead(1).unwrap();
        assert!((at - 0.5).abs() < 0.01, "half a second in: {at}");
        assert_eq!(e.sounds_playing([]).0, 1);
    }

    /// #2153: a run's first frame under the player's saved volumes, in the
    /// order a stepped run sets them (the mixer open, the saved volumes,
    /// then the run's own scales at the scene's first build): a loop on
    /// sfx and one on music from the first frame, kept. Then, as a race
    /// starts, the game's own music and master set with no fade (a frame's
    /// tween each): FlintKart's `set_bus_volume("music", ..)` before its
    /// music fades in, Soundings' master.
    fn first_frames_under(saved: &[(&str, f64)]) -> Vec<f32> {
        let mut e = stepped_with(&[("hum", 1.0)]);
        assert!(e.keep_mix());
        e.load_user_bus_volumes(saved.iter().map(|&(n, v)| (n.to_string(), v)));
        e.set_run_scale(Bus::MUSIC, 1.0);
        e.set_run_scale(Bus::SFX, 1.0);
        for (key, bus) in [(1, Bus::SFX), (2, Bus::MUSIC)] {
            let play = KeyedPlay {
                bus,
                looping: true,
                ..Default::default()
            };
            e.play_keyed(key, "hum", play).unwrap();
        }
        e.set_bus_volume_named("music", 0.25).unwrap();
        e.set_bus_volume_named("master", 1.0).unwrap();
        for _ in 0..frames(0.25) {
            e.advance(STEP);
        }
        e.take_mix().expect("kept").samples
    }

    /// The first sample that isn't silence, and the loudest.
    fn heard(mix: &[f32]) -> (Option<usize>, f32) {
        let first = mix.iter().position(|s| *s != 0.0).map(|i| i / 2);
        (first, mix.iter().fold(0.0f32, |m, s| m.max(s.abs())))
    }

    /// #2153: the player's saved volumes hold from the run's first sample.
    /// kira keeps only a level's latest command and moves the level from
    /// where it is over the chunk it lands in, and before a stepped mix's
    /// first render every level is at unity: the run's scales sent each
    /// bus again over a frame, a game's own frame's fade did too, and even
    /// a snap alone was heard rising from unity over the first chunk.
    #[test]
    fn saved_volumes_are_silence_from_the_first_sample() {
        let unity = first_frames_under(&[]);
        let (first, peak) = heard(&unity);
        assert!(peak > 0.3, "the two loops are heard at unity: {peak}");
        assert!(
            first.is_some_and(|f| f < 4),
            "from the run's start: {first:?}"
        );
        let also_unity = first_frames_under(&[("music", 1.0), ("sfx", 1.0), ("master", 1.0)]);
        assert!(
            unity
                .iter()
                .zip(&also_unity)
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "volumes saved at 1 are the run with none"
        );
        for saved in [&[("master", 0.0)][..], &[("music", 0.0), ("sfx", 0.0)][..]] {
            let mix = first_frames_under(saved);
            assert_eq!(
                heard(&mix),
                (None, 0.0),
                "{saved:?}: digital silence from sample 0"
            );
        }
        // Half is half from the first sample, through the game's own fade
        // of the music too: each level starts from where it was sent, not
        // from unity.
        let half = first_frames_under(&[("music", 0.5), ("sfx", 0.5)]);
        let ratios: Vec<f32> = unity
            .iter()
            .zip(&half)
            .filter(|(u, _)| u.abs() > 0.05)
            .map(|(u, h)| h / u)
            .collect();
        assert!(!ratios.is_empty());
        assert!(
            ratios.iter().all(|r| (r - 0.5).abs() < 1e-3),
            "every sample at half: {:?}",
            ratios.iter().take(8).collect::<Vec<_>>()
        );
    }

    /// A name that finds no sound is counted, and so is a bus that is none.
    #[test]
    fn a_missing_sound_and_an_unknown_bus_are_counted() {
        let mut e = stepped_with(&[("line", 0.5)]);
        assert!(e
            .play_keyed(1, "nothing_here", KeyedPlay::default())
            .is_err());
        assert!(e
            .play_keyed(2, "nothing_here", KeyedPlay::default())
            .is_err());
        let bus = e.bus_or_sfx("chorus");
        let play = KeyedPlay {
            bus,
            ..Default::default()
        };
        e.play_keyed(3, "line", play).unwrap();
        let account = e.account();
        assert_eq!(account.unknown_sounds.get("nothing_here"), Some(&2));
        assert!(account.unknown_buses.contains_key("chorus"));
        assert_eq!(account.started, 1);
    }
}
