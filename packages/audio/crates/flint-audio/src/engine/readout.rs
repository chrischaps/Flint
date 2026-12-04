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

use super::keyed::Keyed;
use super::{AudioEngine, Bus, OneShot};
use crate::handle::SoundHandle;
use crate::level::Level;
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
        let now = Instant::now();
        for k in &mut self.keyed {
            let ended = k.is_finished(now);
            follow(&mut k.level, &k.handle, ended);
        }
        for o in self.oneshots.iter_mut().filter(|o| o.key.is_some()) {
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
    /// and a hold included) and low-pass, its child buses in it.
    pub fn bus_level(&self, bus: Bus) -> Level {
        self.levels
            .buses
            .get(bus.index())
            .copied()
            .unwrap_or_default()
    }

    /// How far a bus's duck has it down now, dB (0 or less): along the
    /// duck's attack or release, as the mixer moves it (#1218, #2068); 0
    /// for a bus that isn't ducked or has no duck.
    pub fn bus_duck_db(&self, bus: Bus) -> f64 {
        self.duck_glides
            .get(bus.index())
            .map_or(0.0, |g| g.at(Instant::now()))
    }

    /// Glide a bus's duck reading to `down` (ducked) or back, over `over`.
    pub(super) fn glide_duck(&mut self, bus: Bus, down: bool, over: f64) {
        let now = Instant::now();
        let i = bus.index();
        if self.duck_glides.len() <= i {
            self.duck_glides.resize(i + 1, Glide::still(0.0, now));
        }
        let by = self
            .buses
            .decl(bus)
            .and_then(|d| d.duck)
            .map_or(0.0, |d| d.by_db);
        let to = if down { by } else { 0.0 };
        self.duck_glides[i].retarget(to, now, Duration::from_secs_f64(over.max(0.0)));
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
        let now = Instant::now();
        Some(match self.find_keyed(key)? {
            KeyedRef::Bus(k) => db_volume(k.volume.at(now)),
            KeyedRef::Placed(o) => o.ramp.map_or(o.volume, |r| r.at(now).0),
        })
    }

    /// The pitch (a playback-rate multiplier) of the sound playing under
    /// `key` now, along a glide [`set_keyed_pitch`](Self::set_keyed_pitch)
    /// started.
    pub fn keyed_pitch(&self, key: u64) -> Option<f64> {
        let now = Instant::now();
        Some(match self.find_keyed(key)? {
            KeyedRef::Bus(k) => k.pace.at(now),
            KeyedRef::Placed(o) => o.pace.at(now),
        })
    }

    /// Seconds into its file the sound playing under `key` is now, wrapped
    /// for a loop: kira's own position here; in the browser, the worklet's
    /// last report run on to now at the sound's pitch. `None` for a key
    /// that isn't playing, and remote until the worklet has reported it.
    pub fn keyed_position(&self, key: u64) -> Option<f64> {
        let now = Instant::now();
        let (handle, pace, sound, looping) = match self.find_keyed(key)? {
            KeyedRef::Bus(k) => (&k.handle, k.pace, &k.sound, k.looping),
            KeyedRef::Placed(o) => (&o.handle, o.pace, &o.sound, o.looping),
        };
        let (position, state, at) = handle.observe()?;
        let Some(at) = at else {
            return Some(position);
        };
        let moving = crate::remote::protocol::state::moving(state);
        let since = match self.mixer.clock_now(self.epoch) {
            Some(audio_now) if moving => (audio_now - at).max(0.0),
            _ => 0.0,
        };
        let position = position + since * pace.at(now);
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
        for bus in self.sounding(Instant::now(), also) {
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
            .chain(
                self.tails
                    .iter()
                    .filter(|&&(_, end)| now < end)
                    .map(|&(bus, _)| bus),
            )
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
