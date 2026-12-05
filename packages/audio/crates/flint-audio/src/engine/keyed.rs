//! Sounds a caller keeps a key for (#699): a script's `play_sound` handle,
//! which `stop_sound`, `set_sound_volume` and `set_sound_pitch` name later.
//!
//! The engine holds each one's handle until it ends, so the caller holds
//! only a number. A sound on a bus is a [`Keyed`]; a placed one is a
//! [`OneShot`](super::OneShot) with its key, steered with the rest. The
//! same calls reach kira here and the worklet's mixer (`VoiceStop`,
//! `VoiceVolume`, `VoiceRate`) through [`SoundHandle`].

use super::readout::{volume_db, Glide};
use super::send::{SendTo, Sent};
use super::{amplitude_to_db, AudioEngine, Bus};
use crate::handle::SoundHandle;
use crate::level::Level;
use crate::pan::Falloff;
use flint_core::{Result, Vec3};
use kira::{Easing, PlaybackRate, Tween};
use std::time::Duration;
use web_time::Instant;

/// The shortest fade a stop or a volume change takes, so a cut never
/// clicks.
pub const MIN_FADE: Duration = Duration::from_millis(10);

/// The playback rates [`set_keyed_pitch`](AudioEngine::set_keyed_pitch)
/// takes, four octaves either way of the sound as recorded (#1899).
pub const PITCH_RANGE: std::ops::RangeInclusive<f64> = (1.0 / 16.0)..=16.0;

/// How a keyed sound plays: its volume (0..1), pitch multiplier, whether it
/// loops until stopped, its bus, the bus it is sent to as well (#2077),
/// and for a placed one-shot how many of its sound may play at once.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyedPlay {
    pub volume: f64,
    pub pitch: f64,
    pub looping: bool,
    pub bus: Bus,
    pub send: Option<SendTo>,
    /// A placed one-shot only (`play_keyed_at`, `play_sound_at`'s
    /// `max_same`, #2073): how many of its sound may play at once, this one
    /// included, before the oldest is faded out. `None` is the engine's
    /// [`oneshots_per_sound`](AudioEngine::oneshots_per_sound). A sound on a
    /// bus and a loop have no cap, so they ignore it.
    pub max_same: Option<usize>,
}

impl Default for KeyedPlay {
    fn default() -> Self {
        Self {
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            bus: Bus::SFX,
            send: None,
            max_same: None,
        }
    }
}

/// A sound on a bus, kept by its key until it ends.
pub(crate) struct Keyed {
    pub(super) key: u64,
    pub(super) sound: String,
    /// Its volume over time, for who looks (#2076): the handle's own tween
    /// is what plays it.
    pub(super) volume: Ramp,
    /// Its bus, which it counts as sounding on (#1218).
    pub(crate) bus: Bus,
    pub(super) handle: SoundHandle,
    /// When a remote one has played out, or will have faded once stopped:
    /// the worklet reports no voice it isn't asked to watch.
    ends_at: Option<Instant>,
    /// Its playback rate over time, which moves `ends_at` (#1899).
    pub(super) pace: Pace,
    /// Its volume over time, dB, as kira's tween moves it (#2068): what a
    /// script reads back, linear in dB where `volume` is linear in
    /// amplitude.
    pub(super) volume_db: Glide,
    /// How loud it was at the last `update_levels` (#2068).
    pub(super) level: Level,
    pub(super) looping: bool,
    pub(super) stopped: bool,
    /// What it sends to another bus (#2077).
    pub(crate) send: Option<Sent>,
}

impl Keyed {
    /// Its volume now: along its fade, if it has one.
    pub(crate) fn volume_now(&self, now: Instant) -> f64 {
        self.volume.at(now).0
    }

    /// By kira's word or its known end, whichever comes first (a remote
    /// one's, or one on the game clock: `AudioEngine::remote_end`).
    pub(crate) fn is_finished(&self, now: Instant) -> bool {
        self.ends_at.is_some_and(|t| now >= t)
            || self
                .handle
                .local_state()
                .is_some_and(|state| state == kira::sound::PlaybackState::Stopped)
    }

    /// Heard, or about to be: not stopped and not played out (#1218).
    pub(crate) fn is_sounding(&self, now: Instant) -> bool {
        !self.stopped && !self.is_finished(now)
    }

    fn stop(&mut self, fade: Duration, now: Instant) {
        self.handle.stop(tween(fade));
        if let Some(send) = &mut self.send {
            send.handle.stop(tween(fade));
        }
        self.stopped = true;
        let faded = now + fade;
        self.ends_at = Some(self.ends_at.map_or(faded, |t| t.min(faded)));
    }
}

/// A placed sound's fade to a new volume, followed once a frame.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ramp {
    from: f64,
    to: f64,
    start: Instant,
    secs: f64,
}

impl Ramp {
    /// `volume` from `now` on.
    fn steady(volume: f64, now: Instant) -> Self {
        Self {
            from: volume,
            to: volume,
            start: now,
            secs: 0.0,
        }
    }

    /// The volume at `now`, and whether the ramp is done.
    pub(crate) fn at(&self, now: Instant) -> (f64, bool) {
        let t = now.saturating_duration_since(self.start).as_secs_f64() / self.secs.max(1e-6);
        if t >= 1.0 {
            (self.to, true)
        } else {
            (self.from + (self.to - self.from) * t, false)
        }
    }
}

/// A sound's playback rate over time (#1899): `from` at `start`, gliding
/// to `to` over `secs` and held there, as kira's linear tween moves it.
/// It says how much of a sound plays in a while, so a remote one-shot's end
/// moves with a change of pitch: the worklet doesn't report one-shots.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Pace {
    from: f64,
    to: f64,
    start: Instant,
    secs: f64,
}

impl Pace {
    /// One rate from `now` on.
    pub(crate) fn steady(rate: f64, now: Instant) -> Self {
        Self::glide(rate, rate, now, Duration::ZERO)
    }

    /// From `from` at `now` to `to` over `fade`. The rates are the ones
    /// [`play_ends`](super::backend::MixerBackend::play_ends) divides by.
    pub(crate) fn glide(from: f64, to: f64, now: Instant, fade: Duration) -> Self {
        Self {
            from: from.abs().max(1e-3),
            to: to.abs().max(1e-3),
            start: now,
            secs: fade.as_secs_f64(),
        }
    }

    fn since_start(&self, t: Instant) -> f64 {
        t.saturating_duration_since(self.start).as_secs_f64()
    }

    /// Whether it is still gliding at `t`.
    pub(crate) fn gliding(&self, t: Instant) -> bool {
        self.since_start(t) < self.secs
    }

    /// The rate at `t`.
    pub(crate) fn at(&self, t: Instant) -> f64 {
        let x = self.since_start(t);
        if x >= self.secs {
            self.to
        } else {
            self.from + (self.to - self.from) * x / self.secs
        }
    }

    /// Seconds of the sound played from `start` to `x` seconds after it.
    fn played_by(&self, x: f64) -> f64 {
        let f = self.secs;
        if x <= f && f > 0.0 {
            self.from * x + (self.to - self.from) * x * x / (2.0 * f)
        } else {
            (self.from + self.to) * f / 2.0 + self.to * (x - f)
        }
    }

    /// Seconds of the sound played between `a` and `b`.
    pub(crate) fn played(&self, a: Instant, b: Instant) -> f64 {
        (self.played_by(self.since_start(b)) - self.played_by(self.since_start(a))).max(0.0)
    }

    /// When `sound_secs` more of the sound will have played, from `a`.
    pub(crate) fn until(&self, a: Instant, sound_secs: f64) -> Instant {
        let target = self.played_by(self.since_start(a)) + sound_secs.max(0.0);
        let f = self.secs;
        let glided = (self.from + self.to) * f / 2.0;
        let x = if f > 0.0 && target <= glided {
            // from*x + k*x^2 = target, k = (to - from) / 2f
            let k = (self.to - self.from) / (2.0 * f);
            if k.abs() < 1e-12 {
                target / self.from
            } else {
                (-self.from + (self.from * self.from + 4.0 * k * target).max(0.0).sqrt())
                    / (2.0 * k)
            }
        } else {
            f + (target - glided) / self.to
        };
        self.start + Duration::from_secs_f64(x.max(0.0))
    }
}

/// A playing sound's new rate: its pace from `now`, and where a remote
/// one-shot's end moves to (#1899). `None` stays `None`: a loop, or a sound
/// the mixer here reports itself.
pub(crate) fn repace(
    pace: Pace,
    ends_at: Option<Instant>,
    to: f64,
    fade: Duration,
    now: Instant,
) -> (Pace, Option<Instant>) {
    let next = Pace::glide(pace.at(now), to, now, fade);
    let ends_at = ends_at.map(|end| next.until(now, pace.played(now, end)));
    (next, ends_at)
}

fn tween(fade: Duration) -> Tween {
    Tween {
        duration: fade.max(MIN_FADE),
        easing: Easing::Linear,
        ..Default::default()
    }
}

impl AudioEngine {
    /// Play a sound on its bus under `key`, the caller's name for it, to
    /// stop or fade later. A key already playing is stopped first, so one
    /// key is one sound.
    pub fn play_keyed(&mut self, key: u64, sound_name: &str, play: KeyedPlay) -> Result<()> {
        self.stop_keyed(key, Duration::ZERO);
        let mut handle = self.start_panned(
            sound_name,
            play.volume,
            0.0,
            play.pitch,
            play.looping,
            play.bus,
        )?;
        // A caller's sound can be read back (#2068): how loud, and where.
        handle.meter();
        handle.watch();
        let send = play.send.and_then(|to| {
            self.start_send(
                sound_name,
                play.volume,
                play.pitch,
                play.looping,
                play.bus,
                to,
            )
        });
        let sound = self.resolve_sound(sound_name).into_owned();
        let now = self.now();
        let ends_at = self.remote_end(&sound, play.pitch, play.looping, now);
        self.keyed.push(Keyed {
            key,
            sound,
            volume: Ramp::steady(play.volume, now),
            bus: play.bus,
            handle,
            ends_at,
            pace: Pace::steady(play.pitch, now),
            volume_db: Glide::still(volume_db(play.volume), now),
            level: Level::SILENCE,
            looping: play.looping,
            stopped: false,
            send,
        });
        Ok(())
    }

    /// Play a sound at a point under `key`: a panned voice on its bus,
    /// steered to the listener each frame like a one-shot, `distances`
    /// `(min, max)` metres and `rolloff` as for
    /// [`play_oneshot_at`](Self::play_oneshot_at). A one-shot out of
    /// earshot isn't started (stopping its key then does nothing); a loop
    /// always is.
    pub fn play_keyed_at(
        &mut self,
        key: u64,
        sound_name: &str,
        position: Vec3,
        distances: (f32, f32),
        rolloff: f32,
        play: KeyedPlay,
    ) -> Result<()> {
        self.stop_keyed(key, Duration::ZERO);
        let falloff = Falloff {
            min: distances.0,
            max: distances.1,
            rolloff,
        };
        self.place(sound_name, position, falloff, play, Some(key))
    }

    /// Stop the sound playing under `key`, fading over `fade` (at least
    /// [`MIN_FADE`]). Whether one was playing: a key that ended, was never
    /// started or is unknown does nothing.
    pub fn stop_keyed(&mut self, key: u64, fade: Duration) -> bool {
        let now = self.now();
        let fade = fade.max(MIN_FADE);
        if let Some(k) = self.keyed.iter_mut().find(|k| k.key == key && !k.stopped) {
            k.stop(fade, now);
            return true;
        }
        if let Some(o) = self
            .oneshots
            .iter_mut()
            .find(|o| o.key == Some(key) && !o.stolen)
        {
            o.stop(tween(fade));
            o.stolen = true;
            let faded = now + fade;
            o.ends_at = Some(o.ends_at.map_or(faded, |t| t.min(faded)));
            return true;
        }
        false
    }

    /// Stop every keyed sound playing `sound_name` (as named to
    /// [`play_keyed`](Self::play_keyed): a bare stem finds its file the
    /// same way), fading over `fade`. How many were stopped. Sounds played
    /// with no key (`audio_source`s, triggers, one-shots) are left alone.
    pub fn stop_keyed_named(&mut self, sound_name: &str, fade: Duration) -> usize {
        let sound = self.resolve_sound(sound_name).into_owned();
        let keys: Vec<u64> = self
            .keyed
            .iter()
            .filter(|k| k.sound == sound && !k.stopped)
            .map(|k| k.key)
            .chain(
                self.oneshots
                    .iter()
                    .filter(|o| o.sound == sound && !o.stolen)
                    .filter_map(|o| o.key),
            )
            .collect();
        keys.into_iter()
            .filter(|&key| self.stop_keyed(key, fade))
            .count()
    }

    /// Fade the sound playing under `key` to `volume` (0..1) over `fade`
    /// (at least [`MIN_FADE`]). Whether one was playing.
    pub fn set_keyed_volume(&mut self, key: u64, volume: f64, fade: Duration) -> bool {
        let fade = fade.max(MIN_FADE);
        let master = self.master_volume;
        let now = self.now();
        if let Some(k) = self.keyed.iter_mut().find(|k| k.key == key && !k.stopped) {
            k.handle
                .set_volume(amplitude_to_db(volume * master), tween(fade));
            k.volume_db.retarget(volume_db(volume), now, fade);
            k.volume = Ramp {
                from: k.volume.at(now).0,
                to: volume,
                start: now,
                secs: fade.as_secs_f64(),
            };
            return true;
        }
        if let Some(o) = self
            .oneshots
            .iter_mut()
            .find(|o| o.key == Some(key) && !o.stolen)
        {
            let from = o.volume_now(now);
            o.ramp = Some(Ramp {
                from,
                to: volume,
                start: now,
                secs: fade.as_secs_f64(),
            });
            return true;
        }
        false
    }

    /// Glide the sound playing under `key` to `pitch`, a playback-rate
    /// multiplier as [`KeyedPlay::pitch`] is, over `fade` (at least
    /// [`MIN_FADE`]), held to [`PITCH_RANGE`] (#1899). A remote one-shot's
    /// end moves with it, so [`is_keyed_playing`](Self::is_keyed_playing)
    /// stays true for as long as it plays. Whether one was playing.
    pub fn set_keyed_pitch(&mut self, key: u64, pitch: f64, fade: Duration) -> bool {
        let pitch = if pitch.is_finite() {
            pitch.clamp(*PITCH_RANGE.start(), *PITCH_RANGE.end())
        } else {
            1.0
        };
        let fade = fade.max(MIN_FADE);
        let now = self.now();
        // A placed sound is heard at its pitch times its Doppler shift
        // (#2075), its send too (#2077)
        let (handle, send, pace, ends_at, shift) =
            if let Some(k) = self.keyed.iter_mut().find(|k| k.key == key && !k.stopped) {
                (&mut k.handle, &mut k.send, &mut k.pace, &mut k.ends_at, 1.0)
            } else if let Some(o) = self
                .oneshots
                .iter_mut()
                .find(|o| o.key == Some(key) && !o.stolen)
            {
                (
                    &mut o.handle,
                    &mut o.send,
                    &mut o.pace,
                    &mut o.ends_at,
                    o.shift,
                )
            } else {
                return false;
            };
        handle.set_playback_rate(PlaybackRate(pitch * shift), tween(fade));
        if let Some(send) = send {
            send.handle
                .set_playback_rate(PlaybackRate(pitch * shift), tween(fade));
        }
        (*pace, *ends_at) = repace(*pace, *ends_at, pitch, fade, now);
        true
    }

    /// Whether a sound is playing under `key`: started, not stopped, not
    /// yet ended (a remote one by its length, which the worklet doesn't
    /// report).
    pub fn is_keyed_playing(&self, key: u64) -> bool {
        self.playing_keys().any(|k| k == key)
    }

    /// The key of every sound playing now, as
    /// [`is_keyed_playing`](Self::is_keyed_playing) says each one, for a
    /// host to hand its scripts once a frame (`is_sound_playing`, #1000).
    pub fn playing_keys(&self) -> impl Iterator<Item = u64> + '_ {
        let now = self.now();
        let on_a_bus = self
            .keyed
            .iter()
            .filter(move |k| !k.stopped && !k.is_finished(now))
            .map(|k| k.key);
        let placed = self
            .oneshots
            .iter()
            .filter(move |o| o.is_sounding(now))
            .filter_map(|o| o.key);
        on_a_bus.chain(placed)
    }

    /// How long `sound_name` plays at `pitch`, seconds, found and decoded
    /// as a play would find it, for a run with no mixer that keeps account
    /// of what would be playing (#2080). `None` for a sound there is none
    /// of, or one still decoding, which a play would skip.
    pub(crate) fn length_at(&mut self, sound_name: &str, pitch: f64) -> Option<f64> {
        let sound = self.resolve_sound(sound_name).into_owned();
        self.ensure_decoded(&sound).ok()?;
        Some(self.sound_length(&sound)? / pitch.abs().max(1e-3))
    }

    /// Stop the keyed loops on a bus (for a scene transition): a placed
    /// one goes with [`clear_oneshots`](Self::clear_oneshots), and a keyed
    /// sound that ends by itself plays on, as a one-shot does.
    pub fn stop_keyed_loops(&mut self) {
        let now = self.now();
        for k in self.keyed.iter_mut().filter(|k| k.looping && !k.stopped) {
            k.stop(MIN_FADE, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::Link;

    /// A steady tone, long enough to outlast every check.
    fn tone() -> Vec<f32> {
        (0..44_100)
            .map(|i| (i as f32 * 0.0627).sin() * 0.5)
            .collect()
    }

    /// The worklet's mixer, fed what the engine wrote.
    struct Worklet {
        link: Link,
        mixer: flint_audio_worklet::Mixer,
    }

    impl Worklet {
        /// Deliver what the engine wrote, then the peak over the last half
        /// of the next `quanta` 128-frame blocks.
        fn loudness(&mut self, quanta: usize) -> f32 {
            let out = self.link.take();
            for l in &out.loads {
                self.mixer
                    .load_sound(l.id, l.sample_rate, l.channels, &l.samples);
            }
            self.mixer.apply(&out.batch);
            let mut peak = 0.0f32;
            for q in 0..quanta {
                let block = self.mixer.render(128);
                if q >= quanta / 2 {
                    peak = block.iter().fold(peak, |a, s| a.max(s.abs()));
                }
            }
            peak
        }

        /// Deliver what the engine wrote, render `quanta` blocks, and the
        /// left channel's pitch over the last `measured` of them, in Hz,
        /// from its rising zero crossings.
        fn pitch(&mut self, quanta: usize, measured: usize) -> f64 {
            let out = self.link.take();
            for l in &out.loads {
                self.mixer
                    .load_sound(l.id, l.sample_rate, l.channels, &l.samples);
            }
            self.mixer.apply(&out.batch);
            let mut left = Vec::new();
            for q in 0..quanta {
                // Planar: the left channel's 128 frames, then the right's
                let block = self.mixer.render(128);
                if q >= quanta - measured {
                    left.extend_from_slice(&block[..128]);
                }
            }
            let rises: Vec<usize> = (1..left.len())
                .filter(|&i| left[i - 1] < 0.0 && left[i] >= 0.0)
                .collect();
            let (first, last) = (rises[0], *rises.last().unwrap());
            (rises.len() - 1) as f64 * 48_000.0 / (last - first) as f64
        }
    }

    fn remote_engine() -> (AudioEngine, Worklet) {
        let mut engine = AudioEngine::silent();
        engine
            .load_sound_from_samples("audio/hum.ogg", 44_100, &[&tone()])
            .unwrap();
        let link = Link::default();
        engine.start_remote(link.clone());
        engine.create_listener(Vec3::new(0.0, 0.0, 0.0)).unwrap();
        let mixer = flint_audio_worklet::Mixer::new(48_000).unwrap();
        (engine, Worklet { link, mixer })
    }

    const LOOP: KeyedPlay = KeyedPlay {
        volume: 1.0,
        pitch: 1.0,
        looping: true,
        bus: Bus::SFX,
        send: None,
        max_same: None,
    };

    /// `tone()`'s pitch: 0.0627 radians a sample at 44.1 kHz.
    const TONE_HZ: f64 = 0.0627 * 44_100.0 / std::f64::consts::TAU;

    /// #1899 through the web's mixer: a loop set to pitch 2 sounds an octave
    /// up, and a glide back down passes through the pitches between.
    #[test]
    fn a_keyed_loop_changes_pitch_in_the_worklet() {
        let (mut engine, mut w) = remote_engine();
        engine.play_keyed(1, "hum", LOOP).unwrap();
        let as_recorded = w.pitch(60, 40);
        assert!(
            (as_recorded / TONE_HZ - 1.0).abs() < 0.03,
            "{as_recorded} Hz, not {TONE_HZ}"
        );

        assert!(engine.set_keyed_pitch(1, 2.0, Duration::ZERO));
        let octave = w.pitch(60, 40) / as_recorded;
        assert!((octave - 2.0).abs() < 0.05, "an octave up: x{octave}");

        // Back to 1 over half a second: a quarter in, about halfway there.
        // 94 quanta of 128 frames at 48 kHz is 0.25 s.
        assert!(engine.set_keyed_pitch(1, 1.0, Duration::from_millis(500)));
        let midway = w.pitch(94 + 5, 10) / as_recorded;
        assert!((1.35..1.65).contains(&midway), "gliding: x{midway}");
        let landed = w.pitch(120, 40) / as_recorded;
        assert!((landed - 1.0).abs() < 0.03, "landed: x{landed}");

        // Held to its range; an unknown key does nothing.
        assert!(engine.set_keyed_pitch(1, 1000.0, Duration::ZERO));
        let top = w.pitch(60, 40) / as_recorded;
        assert!((top - 16.0).abs() < 0.8, "held to 16: x{top}");
        assert!(!engine.set_keyed_pitch(99, 2.0, Duration::ZERO));
        assert_eq!(w.mixer.errors, 0);
    }

    /// #1899: a remote one-shot pitched up mid-play ends sooner, by its
    /// rate, on a bus and placed alike, so `is_keyed_playing` says false
    /// when it has played out and not a second later.
    #[test]
    fn a_one_shot_pitched_up_ends_sooner() {
        let (mut engine, _w) = remote_engine();
        engine.play_keyed(1, "hum", KeyedPlay::default()).unwrap();
        let near = Vec3::new(0.0, 0.0, -0.5);
        engine
            .play_keyed_at(2, "hum", near, (1.0, 25.0), 2.0, KeyedPlay::default())
            .unwrap();
        let now = Instant::now();
        let left = |e: &AudioEngine, key: u64| -> f64 {
            let end = e
                .keyed
                .iter()
                .find(|k| k.key == key)
                .map(|k| k.ends_at)
                .or_else(|| {
                    e.oneshots
                        .iter()
                        .find(|o| o.key == Some(key))
                        .map(|o| o.ends_at)
                })
                .flatten()
                .expect("a remote one-shot's end");
            end.saturating_duration_since(now).as_secs_f64()
        };
        // A second of tone at 44.1 kHz
        assert!((left(&engine, 1) - 1.0).abs() < 0.02);
        assert!((left(&engine, 2) - 1.0).abs() < 0.02);
        assert!(engine.set_keyed_pitch(1, 2.0, Duration::ZERO));
        assert!(engine.set_keyed_pitch(2, 4.0, Duration::ZERO));
        // MIN_FADE's glide plays a few ms more slowly first
        let (on_bus, placed) = (left(&engine, 1), left(&engine, 2));
        assert!((0.49..0.52).contains(&on_bus), "half: {on_bus}");
        assert!((0.24..0.27).contains(&placed), "a quarter: {placed}");
    }

    /// The pace's arithmetic: a glide from 1 to 3 over a second plays two
    /// seconds of the sound, and the rest at 3.
    #[test]
    fn a_pace_says_how_much_plays() {
        let t0 = Instant::now();
        let secs = Duration::from_secs_f64;
        let p = Pace::glide(1.0, 3.0, t0, secs(1.0));
        assert!((p.at(t0 + secs(0.5)) - 2.0).abs() < 1e-9);
        assert!((p.played(t0, t0 + secs(1.0)) - 2.0).abs() < 1e-9);
        assert!((p.played(t0, t0 + secs(2.0)) - 5.0).abs() < 1e-9);
        let close = |a: Instant, b: Instant| (a.max(b) - a.min(b)) < Duration::from_micros(5);
        assert!(close(p.until(t0, 2.0), t0 + secs(1.0)));
        assert!(close(p.until(t0, 4.0), t0 + secs(1.0 + 2.0 / 3.0)));
        // Within the glide: 1.5 s of sound by x where x + x^2 = 1.5
        let x = (-1.0 + (1.0f64 + 6.0).sqrt()) / 2.0;
        assert!(close(p.until(t0, 1.5), t0 + secs(x)));
        // Down: 3 to 1, the same sound in the same time
        let d = Pace::glide(3.0, 1.0, t0, secs(1.0));
        assert!(close(d.until(t0, 2.0), t0 + secs(1.0)));
        // And a repace keeps what's left of the sound: 0.8 s at 1, then 2
        let s = Pace::steady(1.0, t0);
        let (next, end) = repace(s, Some(t0 + secs(1.0)), 2.0, Duration::ZERO, t0 + secs(0.2));
        assert!((next.at(t0 + secs(0.3)) - 2.0).abs() < 1e-9);
        assert!(close(end.unwrap(), t0 + secs(0.6)));
        assert_eq!(
            repace(s, None, 2.0, Duration::ZERO, t0).1,
            None,
            "a loop has no end"
        );
    }

    /// #699 through the web's mixer: what a script starts, it can stop,
    /// fade and stop by name, and the worklet goes quiet.
    #[test]
    fn a_keyed_sound_stops_and_fades_in_the_worklet() {
        let (mut engine, mut w) = remote_engine();
        engine.play_keyed(1, "hum", LOOP).unwrap();
        let on = w.loudness(40);
        assert!((on - 0.5).abs() < 0.05, "full volume: {on}");
        assert!(engine.is_keyed_playing(1));

        // Faded to a fifth over 50 ms.
        assert!(engine.set_keyed_volume(1, 0.2, Duration::from_millis(50)));
        let faded = w.loudness(60);
        assert!((faded - 0.1).abs() < 0.02, "a fifth: {faded}");

        assert!(engine.stop_keyed(1, Duration::ZERO));
        assert_eq!(w.loudness(20), 0.0, "stopped");
        assert!(!engine.is_keyed_playing(1));
        assert!(!engine.stop_keyed(1, Duration::ZERO), "once");
        assert!(!engine.stop_keyed(99, Duration::ZERO), "unknown");

        // Two by name, one of them placed; another sound plays on.
        engine.play_keyed(2, "audio/hum.ogg", LOOP).unwrap();
        let ahead = Vec3::new(0.0, 0.0, -0.5);
        engine
            .play_keyed_at(3, "hum", ahead, (1.0, 25.0), 2.0, LOOP)
            .unwrap();
        engine
            .load_sound_from_samples("other", 44_100, &[&tone()])
            .unwrap();
        engine.play_keyed(4, "other", LOOP).unwrap();
        assert!(w.loudness(40) > 0.9, "three at once");
        assert_eq!(engine.stop_keyed_named("hum", Duration::ZERO), 2);
        let left = w.loudness(40);
        assert!((left - 0.5).abs() < 0.05, "only 'other' left: {left}");
        assert!(engine.is_keyed_playing(4) && !engine.is_keyed_playing(3));
        assert_eq!(w.mixer.errors, 0);
    }

    /// A placed keyed sound fades along its ramp, which pan_oneshots
    /// follows each frame, and a placed loop far away still starts.
    #[test]
    fn a_placed_keyed_sound_ramps_and_a_far_loop_still_plays() {
        let (mut engine, mut w) = remote_engine();
        let ahead = Vec3::new(0.0, 0.0, -0.5);
        engine
            .play_keyed_at(7, "hum", ahead, (1.0, 25.0), 2.0, LOOP)
            .unwrap();
        let on = w.loudness(40);
        assert!(on > 0.3, "close by: {on}");
        assert!(engine.set_keyed_volume(7, 0.0, Duration::from_millis(10)));
        std::thread::sleep(Duration::from_millis(20));
        engine.pan_oneshots();
        assert!(w.loudness(40) < 1e-3, "faded out");
        assert!(engine.is_keyed_playing(7), "and still playing");

        let far = Vec3::new(100.0, 0.0, 0.0);
        engine
            .play_keyed_at(8, "hum", far, (1.0, 25.0), 2.0, LOOP)
            .unwrap();
        assert!(engine.is_keyed_playing(8), "a loop out of earshot is kept");
        engine
            .play_keyed_at(9, "hum", far, (1.0, 25.0), 2.0, KeyedPlay::default())
            .unwrap();
        assert!(
            !engine.is_keyed_playing(9),
            "a one-shot out of earshot isn't"
        );

        // A transition stops every loop: placed ones with the one-shots.
        engine.play_keyed(10, "hum", LOOP).unwrap();
        engine.clear_oneshots();
        engine.stop_keyed_loops();
        assert!(!engine.is_keyed_playing(7) && !engine.is_keyed_playing(10));
        assert_eq!(w.loudness(20), 0.0);
        assert_eq!(w.mixer.errors, 0);
    }

    /// A remote one-shot is forgotten once its length has passed; a loop
    /// only once stopped and faded.
    #[test]
    fn keyed_sounds_are_swept_when_they_end() {
        let (mut engine, _w) = remote_engine();
        engine.play_keyed(1, "hum", KeyedPlay::default()).unwrap();
        engine.play_keyed(2, "hum", LOOP).unwrap();
        assert!(engine.keyed[0].ends_at.is_some() && engine.keyed[1].ends_at.is_none());
        engine.keyed[0].ends_at = Some(Instant::now() - Duration::from_secs(1));
        engine.cleanup_finished_oneshots();
        assert_eq!(engine.keyed.len(), 1);
        engine.stop_keyed(2, Duration::ZERO);
        engine.keyed[0].ends_at = Some(Instant::now() - Duration::from_secs(1));
        engine.cleanup_finished_oneshots();
        assert!(engine.keyed.is_empty());
    }

    /// #699 on the desktop: kira itself, on the sound card. Skipped with no
    /// device.
    #[test]
    fn a_keyed_sound_stops_on_the_device() {
        use kira::sound::PlaybackState;
        let mut engine = AudioEngine::new();
        if !engine.is_available() {
            eprintln!("no audio device: keyed stop test skipped");
            return;
        }
        engine
            .load_sound_from_samples("hum", 44_100, &[&tone()])
            .unwrap();
        engine.create_listener(Vec3::new(0.0, 0.0, 0.0)).unwrap();
        let quiet = KeyedPlay {
            volume: 0.05,
            ..LOOP
        };
        engine.play_keyed(1, "hum", quiet).unwrap();
        engine
            .play_keyed_at(2, "hum", Vec3::new(1.0, 0.0, 0.0), (1.0, 25.0), 2.0, quiet)
            .unwrap();
        let state = |e: &AudioEngine, key: u64| {
            e.keyed
                .iter()
                .map(|k| (k.key, &k.handle))
                .chain(e.oneshots.iter().filter_map(|o| Some((o.key?, &o.handle))))
                .find(|(k, _)| *k == key)
                .and_then(|(_, h)| h.local_state())
        };
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(state(&engine, 1), Some(PlaybackState::Playing));
        assert_eq!(state(&engine, 2), Some(PlaybackState::Playing));
        assert_eq!(engine.stop_keyed_named("hum", Duration::ZERO), 2);
        let start = Instant::now();
        let both_stopped = Some(PlaybackState::Stopped);
        while state(&engine, 1) != both_stopped || state(&engine, 2) != both_stopped {
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "kira never stopped them"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        engine.cleanup_finished_oneshots();
        assert!(engine.keyed.is_empty() && engine.oneshots.is_empty());
    }

    /// The presentation's timeline (#1000): every 20 ms over 1.2 s, the
    /// worklet's loudness of a loop and a 0.4 s one-shot beside what
    /// `playing_keys` says of each; the loop is stopped at 0.6 s. Prints CSV.
    #[test]
    #[ignore]
    fn playing_keys_timeline() {
        let (mut engine, mut w) = remote_engine();
        let ding: Vec<f32> = tone().into_iter().take(17_640).collect();
        engine
            .load_sound_from_samples("ding", 44_100, &[&ding])
            .unwrap();
        engine.play_keyed(1, "hum", LOOP).unwrap();
        engine.play_keyed(2, "ding", KeyedPlay::default()).unwrap();
        println!("ms,mixer_peak,hum_playing,ding_playing");
        let start = Instant::now();
        // 20 ms of 48 kHz is 7.5 quanta; 8 renders keep the mixer near the clock
        for step in 0..60 {
            if step == 30 {
                engine.stop_keyed(1, Duration::ZERO);
            }
            let peak = w.loudness(8);
            let keys: Vec<u64> = engine.playing_keys().collect();
            println!(
                "{},{peak:.3},{},{}",
                start.elapsed().as_millis(),
                keys.contains(&1) as u8,
                keys.contains(&2) as u8
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// #1000 on the desktop: a keyed one-shot is among `playing_keys` while
    /// kira plays it and leaves once it has played out; a loop stays until
    /// stopped. Skipped with no device.
    #[test]
    fn a_keyed_one_shot_leaves_the_playing_keys_when_it_ends_on_the_device() {
        let mut engine = AudioEngine::new();
        if !engine.is_available() {
            eprintln!("no audio device: keyed one-shot test skipped");
            return;
        }
        let blip: Vec<f32> = tone().into_iter().take(4_410).collect();
        engine
            .load_sound_from_samples("blip", 44_100, &[&blip])
            .unwrap();
        engine
            .load_sound_from_samples("hum", 44_100, &[&tone()])
            .unwrap();
        engine.create_listener(Vec3::new(0.0, 0.0, 0.0)).unwrap();
        let quiet = KeyedPlay {
            volume: 0.05,
            ..KeyedPlay::default()
        };
        engine.play_keyed(1, "blip", quiet).unwrap();
        engine
            .play_keyed(
                2,
                "hum",
                KeyedPlay {
                    looping: true,
                    ..quiet
                },
            )
            .unwrap();
        let keys = |e: &AudioEngine| {
            let mut k: Vec<u64> = e.playing_keys().collect();
            k.sort();
            k
        };
        assert_eq!(keys(&engine), [1, 2], "both, as soon as they're played");
        let start = Instant::now();
        while engine.is_keyed_playing(1) {
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "a 0.1 s blip never ended"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let took = start.elapsed();
        assert!(took >= Duration::from_millis(50), "it played: {took:?}");
        assert_eq!(keys(&engine), [2], "the loop plays on");
        engine.stop_keyed(2, Duration::ZERO);
        assert!(keys(&engine).is_empty(), "stopped, from the call on");
    }
}
