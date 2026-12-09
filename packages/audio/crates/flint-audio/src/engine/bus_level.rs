//! A bus's level as two ramps that multiply (#2074).
//!
//! What a bus is given is the game's volume (`set_bus_volume`, which can
//! fade) times the rest: the player's own volume, a duck's dip and the
//! page's hold, which move on their own tweens. Each is a [`Ramp`], linear
//! in decibels as kira tweens a volume, so their product is their sum in
//! decibels, and that is linear wherever neither ramp ends. The mixer
//! takes one target and one tween at a time, so the engine sends the
//! level at the next place a ramp ends, over the time until then, and the
//! next stretch once that has passed ([`BusLevel::due`], at
//! [`AudioEngine::follow_bus_levels`] once a frame). A fade with nothing
//! else moving is one command; a duck turning during a fade is two (or
//! three if it turns back), and between them the level holds for at most
//! a frame. Before #2074 the level was one target: a duck turning in a
//! fade would have cut the fade short.

use super::{amplitude_to_db, AudioEngine, Bus};
use flint_core::{FlintError, Result};
use web_time::Instant;

/// Silence, in decibels, as [`amplitude_to_db`] gives it.
const SILENT_DB: f64 = -60.0;

/// The shortest change of a bus's level, seconds: one frame's, as every
/// change was before fades.
pub(crate) const MIN_TWEEN: f64 = 0.016;

/// A level moving linearly in decibels from `from` to `to` over `secs`
/// from `start`, and holding `to` after.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Ramp {
    from: f64,
    to: f64,
    start: Instant,
    secs: f64,
}

impl Ramp {
    fn still(db: f64, now: Instant) -> Self {
        Self {
            from: db,
            to: db,
            start: now,
            secs: 0.0,
        }
    }

    /// The level at `t`.
    fn at(&self, t: Instant) -> f64 {
        let gone = t.saturating_duration_since(self.start).as_secs_f64();
        if self.secs <= 0.0 || gone >= self.secs {
            self.to
        } else {
            self.from + (self.to - self.from) * gone / self.secs
        }
    }

    /// Seconds from `now` until it ends; 0 once it has.
    fn left(&self, now: Instant) -> f64 {
        let gone = now.saturating_duration_since(self.start).as_secs_f64();
        (self.secs - gone).max(0.0)
    }

    /// From where it is at `now` to `db` over `secs`. A change of a frame
    /// or less is there at once: the mixer still takes a frame over it,
    /// but nothing waits on it.
    fn toward(&self, db: f64, secs: f64, now: Instant) -> Self {
        if secs <= MIN_TWEEN {
            return Self::still(db, now);
        }
        Self {
            from: self.at(now),
            to: db,
            start: now,
            secs,
        }
    }
}

/// One bus's level: the game's ramp, the rest's, and when the stretch
/// sent last ends with a ramp still running past it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BusLevel {
    game: Ramp,
    rest: Ramp,
    /// When to send the next stretch.
    next: Option<Instant>,
}

impl BusLevel {
    /// A bus at `game` x `rest` decibels, still.
    pub(crate) fn new(game: f64, rest: f64, now: Instant) -> Self {
        Self {
            game: Ramp::still(game, now),
            rest: Ramp::still(rest, now),
            next: None,
        }
    }

    /// The game's volume moves to `db` over `secs`.
    pub(crate) fn move_game(&mut self, db: f64, secs: f64, now: Instant) {
        self.game = self.game.toward(db, secs, now);
    }

    /// The rest (the player's volume, a duck, a hold) moves to `db` over
    /// `secs`.
    pub(crate) fn move_rest(&mut self, db: f64, secs: f64, now: Instant) {
        self.rest = self.rest.toward(db, secs, now);
    }

    /// Whether either ramp is still moving at `now`.
    pub(crate) fn moving(&self, now: Instant) -> bool {
        self.game.left(now) > 0.0 || self.rest.left(now) > 0.0
    }

    /// What the mixer is given at `t`: the two multiplied, never below
    /// silence.
    fn level(&self, t: Instant) -> f64 {
        (self.game.at(t) + self.rest.at(t)).max(SILENT_DB)
    }

    /// The stretch to send at `now`: the level at the next place a ramp
    /// ends, and the seconds until then (at least [`MIN_TWEEN`]). If the
    /// other ramp runs on past it, the next stretch is due then.
    pub(crate) fn stretch(&mut self, now: Instant) -> (f64, f64) {
        let mut ends: Vec<f64> = [self.game.left(now), self.rest.left(now)]
            .into_iter()
            .filter(|&s| s > 0.0)
            .collect();
        ends.sort_by(f64::total_cmp);
        // Two ends within a frame of each other are one: the level between
        // them is near enough a line, and a frame's change (two of which
        // often land together) is then one command.
        if ends.len() > 1 && ends[1] - ends[0] < MIN_TWEEN {
            ends.remove(0);
        }
        let Some(&first) = ends.first() else {
            self.next = None;
            return (self.level(now), MIN_TWEEN);
        };
        let at = now + std::time::Duration::from_secs_f64(first);
        self.next = (ends.len() > 1).then_some(at);
        (self.level(at), first.max(MIN_TWEEN))
    }

    /// Whether the stretch sent last has ended with a ramp running on.
    pub(crate) fn due(&self, now: Instant) -> bool {
        self.next.is_some_and(|at| now >= at)
    }
}

impl AudioEngine {
    /// Fade a mixer bus's volume to `volume` (linear amplitude, 0 mutes,
    /// 1 is unity) over `secs` seconds, evenly in decibels, as a sound's
    /// fade goes (#2074). One command reaches the mixer, which runs the
    /// fade itself, so it never steps at the frame rate or waits for a
    /// slow frame. It multiplies with the player's own volume and a duck's
    /// dip, as [`set_bus_volume`](Self::set_bus_volume) does; `secs` under
    /// a frame is a frame.
    pub fn fade_bus_volume(&mut self, bus: Bus, volume: f64, secs: f64) {
        let Some(slot) = self.bus_volumes.get_mut(bus.index()) else {
            tracing::warn!("[flint-audio] set_bus_volume: no bus {}", bus.index());
            return;
        };
        *slot = volume;
        let secs = fade_secs(secs);
        let now = self.now();
        self.bus_levels[bus.index()].move_game(amplitude_to_db(volume).0 as f64, secs, now);
        self.push_bus_level(bus, now);
    }

    /// [`fade_bus_volume`](Self::fade_bus_volume) by name (a script's
    /// `set_bus_volume("music", 0.0, 2.0)`); `master` is the main track
    /// ([`fade_main_volume`](Self::fade_main_volume)). A name that is no
    /// bus changes nothing, is warned about the first time, and is an error
    /// naming the buses there are.
    pub fn fade_bus_volume_named(&mut self, name: &str, volume: f64, secs: f64) -> Result<()> {
        if name == crate::bus::MAIN {
            self.fade_main_volume(volume, secs);
            return Ok(());
        }
        let bus = self.named_bus(name, "set_bus_volume")?;
        self.fade_bus_volume(bus, volume, secs);
        Ok(())
    }

    /// The bus called `name`, or an error naming the buses there are,
    /// warned about the first time under `function`'s name.
    pub(crate) fn named_bus(&mut self, name: &str, function: &str) -> Result<Bus> {
        if let Some(bus) = self.buses.get(name) {
            return Ok(bus);
        }
        let names: Vec<&str> = self.buses.names().collect();
        let message = format!("no bus '{name}' (the buses are {})", names.join(", "));
        if self.account.unknown_bus(name) {
            tracing::warn!("[flint-audio] {function}: {message}");
        }
        Err(FlintError::AudioError(message))
    }

    /// Move the rest of a bus's level (the player's volume, its duck, the
    /// hold) to where they are now asked to be, over `tween` seconds.
    pub(super) fn send_bus_volume(&mut self, bus: Bus, tween: f64) {
        let now = self.now();
        // The Audio panel's duck line glides as the mixer does (#2076).
        let duck = match self.buses.decl(bus).and_then(|d| d.duck) {
            Some(d) if self.ducked[bus.index()] => d.gain(),
            _ => 1.0,
        };
        self.account.duck(bus, 20.0 * duck.log10(), tween, now);
        let rest = self.rest_db(bus);
        self.bus_levels[bus.index()].move_rest(rest, tween, now);
        self.push_bus_level(bus, now);
    }

    /// A bus's level, sent at once rather than over a frame: the player's
    /// saved volumes at a run's start (FlintKart#78). A frame's ramp from
    /// unity let that frame's sounds through at full volume, a click with
    /// the player's effects at 0. The game's ramp, if one runs, is kept.
    pub(super) fn snap_bus_volume(&mut self, bus: Bus) {
        let now = self.now();
        let rest = self.rest_db(bus);
        self.bus_levels[bus.index()].move_rest(rest, 0.0, now);
        let (db, tween) = self.bus_levels[bus.index()].stretch(now);
        let moving = self.bus_levels[bus.index()].moving(now);
        self.mixer.set_bus_volume(
            bus,
            kira::Decibels(db as f32),
            if moving { tween } else { 0.0 },
        );
    }

    /// The rest of a bus's level, decibels: the player's volume times the
    /// run's scale (#2071) and its duck's gain while ducked, or silence
    /// while held (a child bus is held through its parent).
    pub(super) fn rest_db(&self, bus: Bus) -> f64 {
        let decl = self.buses.decl(bus);
        let top = decl.is_some_and(|d| d.parent.is_none());
        if self.held && top {
            // Silent under any game volume, a boost's included.
            return 2.0 * SILENT_DB;
        }
        let duck = match decl.and_then(|d| d.duck) {
            Some(d) if self.ducked[bus.index()] => d.gain(),
            _ => 1.0,
        };
        let user = decl
            .and_then(|d| self.user_volumes.get(&d.name))
            .copied()
            .unwrap_or(1.0);
        let run = self.run_scales.get(bus.index()).copied().unwrap_or(1.0);
        amplitude_to_db(user * run).0 as f64 + amplitude_to_db(duck).0 as f64
    }

    /// A bus's level at `now` as an amplitude, as the mixer has it: the
    /// game's volume along its fade times the rest (the player's volume, a
    /// duck, a hold). Silence is 0. What a send follows (#2077).
    pub(super) fn bus_amplitude(&self, bus: Bus, now: Instant) -> f64 {
        let db = self.bus_levels[bus.index()].level(now);
        if db <= SILENT_DB {
            0.0
        } else {
            10f64.powf(db / 20.0)
        }
    }

    /// Send the mixer the bus's next stretch.
    pub(super) fn push_bus_level(&mut self, bus: Bus, now: Instant) {
        let (db, tween) = self.bus_levels[bus.index()].stretch(now);
        self.mixer
            .set_bus_volume(bus, kira::Decibels(db as f32), tween);
    }

    /// Once a frame: send each bus whose stretch has ended with a ramp
    /// still running its next one.
    pub(crate) fn follow_bus_levels(&mut self, now: Instant) {
        let due: Vec<Bus> = self
            .buses
            .iter()
            .map(|(bus, _)| bus)
            .filter(|bus| self.bus_levels[bus.index()].due(now))
            .collect();
        for bus in due {
            self.push_bus_level(bus, now);
        }
    }
}

/// A fade's length as asked (seconds; NaN and below a frame are a frame).
pub(crate) fn fade_secs(secs: f64) -> f64 {
    if secs.is_nan() {
        MIN_TWEEN
    } else {
        secs.max(MIN_TWEEN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn after(t0: Instant, secs: f64) -> Instant {
        t0 + Duration::from_secs_f64(secs)
    }

    #[test]
    fn a_fade_alone_is_one_stretch_to_its_end() {
        let t0 = Instant::now();
        let mut level = BusLevel::new(0.0, 0.0, t0);
        level.move_game(-60.0, 2.0, t0);
        let (db, tween) = level.stretch(t0);
        assert_eq!((db, tween), (-60.0, 2.0));
        assert!(!level.due(after(t0, 5.0)), "nothing more to send");
        let half = level.level(after(t0, 1.0));
        assert!((half - -30.0).abs() < 1e-6, "half-way in decibels: {half}");
    }

    /// A duck turning in a fade: the fade keeps its end, and the duck its
    /// attack, because the two stretches between them are exact.
    #[test]
    fn a_duck_in_a_fade_multiplies_with_it_and_neither_is_cut_short() {
        let t0 = Instant::now();
        let mut level = BusLevel::new(0.0, 0.0, t0);
        level.move_game(-40.0, 2.0, t0);
        assert_eq!(level.stretch(t0), (-40.0, 2.0));

        // Half a second in, a duck of 10 dB over 0.1 s.
        let t1 = after(t0, 0.5);
        level.move_rest(-10.0, 0.1, t1);
        let (db, tween) = level.stretch(t1);
        // The fade is at -12 at 0.6 s, the duck all the way down.
        assert!(
            (db - -22.0).abs() < 1e-9 && (tween - 0.1).abs() < 1e-9,
            "{db} {tween}"
        );
        assert!(!level.due(after(t0, 0.59)));
        assert!(level.due(after(t0, 0.6)));
        let (db, tween) = level.stretch(after(t0, 0.61));
        assert!((db - -50.0).abs() < 1e-9, "the fade's end, ducked: {db}");
        assert!(
            (tween - 1.39).abs() < 1e-9,
            "on the fade's own clock: {tween}"
        );
        assert!(!level.due(after(t0, 3.0)));
    }

    #[test]
    fn a_fade_starting_in_a_ducks_attack_waits_for_the_attack_to_end() {
        let t0 = Instant::now();
        let mut level = BusLevel::new(0.0, 0.0, t0);
        level.move_rest(-12.0, 0.2, t0);
        level.stretch(t0);
        let t1 = after(t0, 0.1);
        level.move_game(-60.0, 1.0, t1);
        let (db, tween) = level.stretch(t1);
        // At 0.2 s: the duck down, the fade a tenth of the way.
        assert!(
            (db - -18.0).abs() < 1e-9 && (tween - 0.1).abs() < 1e-9,
            "{db} {tween}"
        );
        let (db, _) = level.stretch(after(t0, 0.2));
        assert_eq!(db, SILENT_DB, "never below silence");
    }

    #[test]
    fn a_short_or_unreadable_fade_is_a_frame() {
        assert_eq!(fade_secs(0.0), MIN_TWEEN);
        assert_eq!(fade_secs(-1.0), MIN_TWEEN);
        assert_eq!(fade_secs(f64::NAN), MIN_TWEEN);
        assert_eq!(fade_secs(2.0), 2.0);
    }
}
