//! What a caller can read back from the mixer (#2068): how loud the mix,
//! each bus and each keyed sound is, a duck's dip as it glides, a keyed
//! sound's volume, pitch and place in its file, and how many sounds play.
//!
//! The levels are measured in the mixer (`crate::level`): kira here meters
//! every bus where it leaves for its parent, the main track after the
//! master low-pass and every sound it plays; the worklet does the same and
//! puts them in its report. [`update_levels`](AudioEngine::update_levels)
//! reads them once a frame. The rest is what the engine asked for and
//! when, followed along the curve kira's tween takes (linear in dB for a
//! volume, linear in rate for a pitch), since neither mixer reports a
//! parameter's value.

use super::keyed::{Keyed, Pace};
use super::{AudioEngine, Bus, OneShot};
use crate::envelope::scaled;
use crate::handle::SoundHandle;
use crate::level::Level;
use flint_core::EntityId;
use std::time::Duration;
use web_time::Instant;

/// The levels the mixer measured last (#2068).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MixLevels {
    /// The main track's, after the master low-pass: what leaves for the
    /// device.
    pub main: Level,
    /// Each bus's by number, after its volume, duck and low-pass.
    pub buses: Vec<Level>,
}

/// The stretch a level at the source covers before the levels have been
/// taken twice: a frame at 60 Hz.
pub(crate) const DEFAULT_WINDOW: f64 = 1.0 / 60.0;

/// The stretch a level at the source covers is held to this much: a hitch
/// doesn't read a second of the sound as one frame's.
const MOST_WINDOW: f64 = 0.25;

/// And to at least this much, so a run at hundreds of frames a second
/// still reads whole cycles of a low note: a meter's least smoothing.
const LEAST_WINDOW: f64 = 1.0 / 120.0;

/// One sound as a caller reads it back (#2068, #2101): a script's by its
/// key, an `audio_source`'s or an `audio_trigger`'s by its entity.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reading {
    /// The mixer's measure of its output, after its volume, pitch and
    /// panning (a placed one's distance and ears), before its bus.
    pub level: Level,
    /// How loud it is where it is made: its file over the stretch the last
    /// frame mixed, up to its playhead, times its volume; before distance,
    /// ears and bus ([`crate::envelope`]).
    pub source: Level,
    /// Its volume (0..1) as set, before distance.
    pub volume: f64,
    /// Its pitch as set: the rate a Doppler shift multiplies.
    pub pitch: f64,
    /// The rate the mixer plays it at: its pitch times its Doppler shift,
    /// as last sent (the mixer is there within a frame).
    pub heard_pitch: f64,
    /// Seconds into its file, wrapped for a loop; `None` until the mixer
    /// has said (the web).
    pub position: Option<f64>,
}

/// Two sounds' levels together: each side's peak the louder, its RMS the
/// two powers summed (sounds that aren't one another's copies).
pub fn combined(a: Level, b: Level) -> Level {
    let rms = |x: f32, y: f32| (x * x + y * y).sqrt();
    Level {
        peak: [a.peak[0].max(b.peak[0]), a.peak[1].max(b.peak[1])],
        rms: [rms(a.rms[0], b.rms[0]), rms(a.rms[1], b.rms[1])],
    }
}

/// A value moving from `from` to `to` over `secs` from `start`, in a
/// straight line in its own unit, and held there: how kira's linear tween
/// moves a parameter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Glide {
    from: f64,
    to: f64,
    start: Instant,
    secs: f64,
}

impl Glide {
    pub(crate) fn still(value: f64, now: Instant) -> Self {
        Self::to(value, value, now, Duration::ZERO)
    }

    pub(crate) fn to(from: f64, to: f64, now: Instant, over: Duration) -> Self {
        Self {
            from,
            to,
            start: now,
            secs: over.as_secs_f64(),
        }
    }

    pub(crate) fn at(&self, now: Instant) -> f64 {
        let x = now.saturating_duration_since(self.start).as_secs_f64();
        if x >= self.secs || self.secs <= 0.0 {
            self.to
        } else {
            self.from + (self.to - self.from) * x / self.secs
        }
    }

    /// From wherever it is at `now` on to `to` over `over`.
    pub(crate) fn retarget(&mut self, to: f64, now: Instant, over: Duration) {
        *self = Self::to(self.at(now), to, now, over);
    }
}

/// kira's silence: a volume at or below it is none.
const SILENT_DB: f64 = -60.0;

/// A volume (amplitude) as a glide in dB, as kira tweens one.
pub(crate) fn volume_db(volume: f64) -> f64 {
    super::amplitude_to_db(volume).0 as f64
}

/// The amplitude of a glide's dB, 0 at kira's silence.
fn db_volume(db: f64) -> f64 {
    if db <= SILENT_DB {
        0.0
    } else {
        10f64.powf(db / 20.0)
    }
}

/// A new level for a sound: what was mixed of it since the last read, or
/// silence once it has ended, else the last one.
fn follow(level: &mut Level, handle: &SoundHandle, ended: bool) {
    match handle.take_level() {
        Some(l) => *level = l,
        None if ended => *level = Level::SILENCE,
        None => {}
    }
}

impl AudioEngine {
    /// Once a frame, before the scripts read them: take the levels the
    /// mixer measured since the last read (#2068), the main track's, every
    /// bus's and each keyed sound's. With no mixer, all is silence.
    pub fn update_levels(&mut self) {
        self.levels.buses.resize(self.buses.len(), Level::SILENCE);
        self.mixer.read_levels(&mut self.levels);
        let now = self.now();
        if let Some(last) = self.levels_at {
            let secs = now.saturating_duration_since(last).as_secs_f64();
            if secs > 0.0 {
                self.level_window = secs.clamp(LEAST_WINDOW, MOST_WINDOW);
            }
        }
        self.levels_at = Some(now);
        for k in &mut self.keyed {
            let ended = k.is_finished(now);
            follow(&mut k.level, &k.handle, ended);
        }
        // A script's and a trigger's (#2101)
        for o in self
            .oneshots
            .iter_mut()
            .filter(|o| o.key.is_some() || o.entity.is_some())
        {
            let ended = o.is_finished(now);
            follow(&mut o.level, &o.handle, ended);
        }
    }

    /// The main track's level as of the last
    /// [`update_levels`](Self::update_levels): everything heard, after the
    /// master low-pass.
    pub fn main_level(&self) -> Level {
        self.levels.main
    }

    /// A bus's level as of the last [`update_levels`](Self::update_levels):
    /// what it sends its parent, after its own volume (the player's, a duck
    /// and a hold included) and effects (low-pass, echo, reverb), its child
    /// buses in it.
    pub fn bus_level(&self, bus: Bus) -> Level {
        self.levels
            .buses
            .get(bus.index())
            .copied()
            .unwrap_or_default()
    }

    /// How far a bus's duck has it down now, dB (0 or less): along the
    /// duck's attack or release, as the mixer moves it (#1218, #2068); 0
    /// for a bus that isn't ducked or has no duck. The account's glide,
    /// which the Audio panel draws (#2076).
    pub fn bus_duck_db(&self, bus: Bus) -> f64 {
        self.account.duck_db(bus, self.now())
    }

    /// The keyed sound playing under `key`: on a bus, or placed.
    fn find_keyed(&self, key: u64) -> Option<KeyedRef<'_>> {
        if let Some(k) = self.keyed.iter().find(|k| k.key == key && !k.stopped) {
            return Some(KeyedRef::Bus(k));
        }
        self.oneshots
            .iter()
            .find(|o| o.key == Some(key) && !o.stolen)
            .map(KeyedRef::Placed)
    }

    /// How loud the sound playing under `key` is (#2068), as of the last
    /// [`update_levels`](Self::update_levels): its own output, after its
    /// volume, pitch and panning (a placed one's distance and ears), before
    /// its bus. `None` for a key that isn't playing.
    pub fn keyed_level(&self, key: u64) -> Option<Level> {
        Some(match self.find_keyed(key)? {
            KeyedRef::Bus(k) => k.level,
            KeyedRef::Placed(o) => o.level,
        })
    }

    /// The volume (0..1) of the sound playing under `key` now, along a
    /// fade [`set_keyed_volume`](Self::set_keyed_volume) started: the one
    /// the caller set, before distance and the master volume.
    pub fn keyed_volume(&self, key: u64) -> Option<f64> {
        let now = self.now();
        Some(match self.find_keyed(key)? {
            KeyedRef::Bus(k) => db_volume(k.volume_db.at(now)),
            KeyedRef::Placed(o) => o.ramp.map_or(o.volume, |r| r.at(now).0),
        })
    }

    /// The pitch (a playback-rate multiplier) of the sound playing under
    /// `key` now, along a glide [`set_keyed_pitch`](Self::set_keyed_pitch)
    /// started.
    pub fn keyed_pitch(&self, key: u64) -> Option<f64> {
        let now = self.now();
        Some(match self.find_keyed(key)? {
            KeyedRef::Bus(k) => k.pace.at(now),
            KeyedRef::Placed(o) => o.pace.at(now),
        })
    }

    /// The rate the mixer plays the sound under `key` at (#2101): its
    /// pitch, times a placed one's Doppler shift as last sent.
    pub fn keyed_heard_pitch(&self, key: u64) -> Option<f64> {
        let now = self.now();
        Some(match self.find_keyed(key)? {
            KeyedRef::Bus(k) => k.pace.at(now),
            KeyedRef::Placed(o) => o.pace.at(now) * o.shift,
        })
    }

    /// Seconds into its file the sound playing under `key` is now, wrapped
    /// for a loop: kira's own position here; in the browser, the worklet's
    /// last report run on to now at the rate it plays at. `None` for a key
    /// that isn't playing, and remote until the worklet has reported it.
    pub fn keyed_playhead(&self, key: u64) -> Option<f64> {
        match self.find_keyed(key)? {
            KeyedRef::Bus(k) => self.playhead(&k.handle, k.pace, 1.0, &k.sound, k.looping),
            KeyedRef::Placed(o) => self.playhead(&o.handle, o.pace, o.shift, &o.sound, o.looping),
        }
    }

    /// Everything a caller reads of the sound under `key`, as of the last
    /// [`update_levels`](Self::update_levels); `None` for a key that isn't
    /// playing.
    pub fn keyed_reading(&self, key: u64) -> Option<Reading> {
        let level = self.keyed_level(key)?;
        let volume = self.keyed_volume(key).unwrap_or(0.0);
        let heard_pitch = self.keyed_heard_pitch(key).unwrap_or(1.0);
        let position = self.keyed_playhead(key);
        let (sound, looping) = match self.find_keyed(key)? {
            KeyedRef::Bus(k) => (&k.sound, k.looping),
            KeyedRef::Placed(o) => (&o.sound, o.looping),
        };
        Some(Reading {
            level,
            source: self.source_level(sound, position, heard_pitch, looping, volume),
            volume,
            pitch: self.keyed_pitch(key).unwrap_or(1.0),
            heard_pitch,
            position,
        })
    }

    /// What an `audio_trigger` plays now, by its entity (#2101): its
    /// placed one-shots still sounding, their levels together, the
    /// newest's volume, pitch and place. `None` when none is.
    pub fn trigger_reading(&self, entity: EntityId) -> Option<Reading> {
        let now = self.now();
        let mut read: Option<Reading> = None;
        for o in self
            .oneshots
            .iter()
            .filter(|o| o.entity == Some(entity) && o.key.is_none() && o.is_sounding(now))
        {
            let heard_pitch = o.pace.at(now) * o.shift;
            let position = self.playhead(&o.handle, o.pace, o.shift, &o.sound, o.looping);
            let volume = o.ramp.map_or(o.volume, |r| r.at(now).0);
            let source = self.source_level(&o.sound, position, heard_pitch, o.looping, volume);
            let (level, source) = match &read {
                Some(r) => (combined(r.level, o.level), combined(r.source, source)),
                None => (o.level, source),
            };
            read = Some(Reading {
                level,
                source,
                volume,
                pitch: o.pace.at(now),
                heard_pitch,
                position,
            });
        }
        read
    }

    /// The entities whose `audio_trigger` plays a sound now (#2101).
    pub fn sounding_triggers(&self) -> Vec<EntityId> {
        let now = self.now();
        let mut ids: Vec<EntityId> = self
            .oneshots
            .iter()
            .filter(|o| o.key.is_none() && o.is_sounding(now))
            .filter_map(|o| o.entity)
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// How loud `sound` is where it is made (#2101), at `volume`: its own
    /// frames over the stretch the last frame mixed (the time between the
    /// last two [`update_levels`](Self::update_levels), at `rate`), up to
    /// `playhead` seconds into it. Silence with no playhead or no sound of
    /// that name.
    pub fn source_level(
        &self,
        sound: &str,
        playhead: Option<f64>,
        rate: f64,
        looping: bool,
        volume: f64,
    ) -> Level {
        let Some(at) = playhead else {
            return Level::SILENCE;
        };
        let Some(env) = self.envelopes.get(&*self.resolve_sound(sound)) else {
            return Level::SILENCE;
        };
        let window = self.level_window * rate.abs();
        env.level_before(at, window, looping)
            .map_or(Level::SILENCE, |l| scaled(l, volume))
    }

    /// Seconds into its file a sound is now, wrapped for a loop: kira's
    /// own position here; in the browser, the worklet's last report run on
    /// to now at its pitch times its Doppler shift.
    fn playhead(
        &self,
        handle: &SoundHandle,
        pace: Pace,
        shift: f64,
        sound: &str,
        looping: bool,
    ) -> Option<f64> {
        let now = self.now();
        let (position, state, at) = handle.observe()?;
        let Some(at) = at else {
            return Some(position);
        };
        let moving = crate::remote::protocol::state::moving(state);
        let since = match self.mixer.clock_now(self.epoch) {
            Some(audio_now) if moving => (audio_now - at).max(0.0),
            _ => 0.0,
        };
        let position = position + since * pace.at(now) * shift;
        Some(match self.sound_length(sound) {
            Some(len) if looping && len > 0.0 => position % len,
            Some(len) => position.min(len),
            None => position,
        })
    }

    /// How many sounds play now (#2068), counted as a duck counts them
    /// ([`sounding_buses`](Self::sounding_buses)): keyed sounds, placed and
    /// bus one-shots, and `also`, the buses of sounds the engine doesn't
    /// hold (an `audio_source`'s), one for each. In all, and on each bus
    /// by number, a sound on a child bus counting for its parents too.
    pub fn sounds_playing(&self, also: impl IntoIterator<Item = Bus>) -> (usize, Vec<usize>) {
        let mut on = vec![0; self.buses.len()];
        let mut all = 0;
        for bus in self.sounding(self.now(), also) {
            all += 1;
            for up in self.buses.with_parents(bus) {
                on[up.index()] += 1;
            }
        }
        (all, on)
    }

    /// The bus of each sound sounding at `now`, one entry a sound.
    pub(super) fn sounding(
        &self,
        now: Instant,
        also: impl IntoIterator<Item = Bus>,
    ) -> impl Iterator<Item = Bus> {
        let held: Vec<Bus> = self
            .keyed
            .iter()
            .filter(|k| k.is_sounding(now))
            .map(|k| k.bus)
            .chain(
                self.oneshots
                    .iter()
                    .filter(|o| o.is_sounding(now))
                    .map(|o| o.bus),
            )
            .chain(self.tails.iter().filter(|t| now < t.ends_at).map(|t| t.bus))
            .collect();
        also.into_iter().chain(held)
    }
}

enum KeyedRef<'a> {
    Bus(&'a Keyed),
    Placed(&'a OneShot),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glide_moves_in_a_straight_line_and_holds_and_turns_from_where_it_is() {
        let t0 = Instant::now();
        let at = |s: f64| t0 + Duration::from_secs_f64(s);
        let mut g = Glide::to(0.0, -12.0, t0, Duration::from_millis(100));
        assert_eq!(g.at(t0), 0.0);
        assert!((g.at(at(0.05)) + 6.0).abs() < 1e-9);
        assert_eq!(g.at(at(1.0)), -12.0);
        g.retarget(0.0, at(0.025), Duration::from_millis(600));
        assert!((g.at(at(0.025)) + 3.0).abs() < 1e-9, "turns where it was");
        assert!((g.at(at(0.325)) + 1.5).abs() < 1e-9);
        assert_eq!(Glide::still(4.0, t0).at(t0), 4.0);
    }

    #[test]
    fn a_volume_glides_in_db_and_silence_reads_zero() {
        assert_eq!(db_volume(volume_db(0.0)), 0.0);
        assert!((db_volume(volume_db(0.5)) - 0.5).abs() < 1e-6);
        assert!((db_volume(-6.0) - 0.501).abs() < 1e-3);
    }
}
