//! A set and a fade on one frame (#2158).
//!
//! kira keeps a level's latest command only and tweens from where the
//! level is when it reads one. So `set_bus_volume("music", 0.0)` and then
//! `set_bus_volume("music", 0.3, 1.0)` on one frame reached it as the fade
//! alone, heard from where the bus was (1.0) down to 0.3, while the engine
//! (and `bus_volume`, and every duck after) had it rising from silence.
//!
//! A set is there at once as far as the engine knows ([`MIN_TWEEN`]'s
//! frame is only to spare a click), so when a fade follows one that may
//! not be there yet, the set is sent again as a jump (no tween), and the
//! fade waits until the mixer has taken it
//! ([`MixerBackend::taken`](super::backend::MixerBackend::taken)), ending
//! when it was going to. A set sent as a jump already (a snap) is only
//! waited for. Every level a command moves goes through here: a bus's
//! volume, the main track's, a bus's low-pass and the master's.

use super::bus_level::MIN_TWEEN;
use super::{AudioEngine, Bus};
use std::time::Duration;
use web_time::Instant;

/// How long after it was sent a set may not yet be where it was going:
/// a callback or two before kira reads it (about 10 ms each on a desktop
/// device), then its frame's tween.
const SET_SETTLES: f64 = 0.05;

/// A level kira moves by tweens, which a command sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Knob {
    BusVolume(Bus),
    MainVolume,
    BusLowpass(Bus),
    Cutoff,
}

impl Knob {
    fn bus(self) -> Option<Bus> {
        match self {
            Knob::BusVolume(b) | Knob::BusLowpass(b) => Some(b),
            Knob::MainVolume | Knob::Cutoff => None,
        }
    }
}

/// A set sent lately.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Set {
    knob: Knob,
    to: f32,
    at: Instant,
    /// The mixer's mark as it went.
    mark: u64,
    /// Whether it went as a jump already.
    snap: bool,
}

/// A fade waiting for what went before it to be taken.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Waiting {
    knob: Knob,
    to: f32,
    ends: Instant,
    /// The mixer's mark when that went.
    mark: u64,
}

/// What to do with a level's command.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Route {
    Now,
    /// Jump to this first, then the fade once that is taken.
    Jump(f32),
    /// Wait for what was sent at this mark (a snap) to be taken.
    After(u64),
    /// A fade waits already: this waits in its place.
    Wait,
}

/// The sets sent lately and the fades waiting on one.
#[derive(Debug, Default)]
pub(crate) struct Jumps {
    sets: Vec<Set>,
    waiting: Vec<Waiting>,
}

impl Jumps {
    /// Where `to` over `secs` goes, sent at `now` with the mixer at `mark`,
    /// `taken` saying what it has taken.
    fn route(
        &mut self,
        knob: Knob,
        to: f32,
        secs: f64,
        (now, mark): (Instant, u64),
        taken: impl Fn(u64) -> bool,
    ) -> Route {
        let wait = self.waiting.iter().position(|w| w.knob == knob);
        if secs <= MIN_TWEEN {
            // A set goes now, over whatever waits: it is the latest word.
            if let Some(i) = wait {
                self.waiting.remove(i);
            }
            self.sets.retain(|s| s.knob != knob);
            self.sets.push(Set {
                knob,
                to,
                at: now,
                mark,
                snap: secs <= 0.0,
            });
            return Route::Now;
        }
        if let Some(i) = wait {
            let w = &mut self.waiting[i];
            w.to = to;
            w.ends = now + Duration::from_secs_f64(secs);
            return Route::Wait;
        }
        let Some(i) = self.sets.iter().position(|s| s.knob == knob) else {
            return Route::Now;
        };
        let set = self.sets.swap_remove(i);
        if set.snap {
            if taken(set.mark) {
                Route::Now
            } else {
                Route::After(set.mark)
            }
        } else if now.saturating_duration_since(set.at).as_secs_f64() < SET_SETTLES {
            Route::Jump(set.to)
        } else {
            Route::Now
        }
    }

    fn wait(&mut self, knob: Knob, to: f32, ends: Instant, mark: u64) {
        self.waiting.push(Waiting {
            knob,
            to,
            ends,
            mark,
        });
    }

    /// The fades whose wait `taken` says is over, out of the queue.
    fn landed(&mut self, taken: impl Fn(u64) -> bool) -> Vec<Waiting> {
        let (go, stay) = self.waiting.iter().partition(|w| taken(w.mark));
        self.waiting = stay;
        go
    }

    /// Forget the buses numbered `from` on (a scene's, as it goes).
    pub(crate) fn forget_buses_from(&mut self, from: usize) {
        let kept = |k: Knob| k.bus().is_none_or(|b| b.index() < from);
        self.sets.retain(|s| kept(s.knob));
        self.waiting.retain(|w| kept(w.knob));
    }
}

impl AudioEngine {
    /// Send a level's command: `to` (decibels for a volume, Hz for a
    /// low-pass) over `secs`, after a jump to a set that just went before
    /// it, or once a snap has been taken.
    pub(super) fn send_level(&mut self, knob: Knob, to: f32, secs: f64) {
        let now = self.now();
        let mixer = &self.mixer;
        let mark = mixer.mark();
        let ends = now + Duration::from_secs_f64(secs);
        match self
            .jumps
            .route(knob, to, secs, (now, mark), |m| mixer.taken(m))
        {
            Route::Now => self.send_to_mixer(knob, to, secs),
            Route::Wait => {}
            Route::After(mark) => self.jumps.wait(knob, to, ends, mark),
            Route::Jump(from) => {
                self.send_to_mixer(knob, from, 0.0);
                if self.mixer.taken(mark) {
                    self.send_to_mixer(knob, to, secs);
                } else {
                    self.jumps.wait(knob, to, ends, mark);
                }
            }
        }
    }

    /// Once a frame: send each fade the mixer is ready for, over what is
    /// left of it.
    pub(crate) fn follow_jumps(&mut self) {
        if self.jumps.waiting.is_empty() {
            return;
        }
        let mixer = &self.mixer;
        let landed = self.jumps.landed(|mark| mixer.taken(mark));
        let now = self.now();
        for w in landed {
            let left = w.ends.saturating_duration_since(now).as_secs_f64();
            self.send_to_mixer(w.knob, w.to, left.max(MIN_TWEEN));
        }
    }

    fn send_to_mixer(&mut self, knob: Knob, to: f32, secs: f64) {
        match knob {
            Knob::BusVolume(bus) => self.mixer.set_bus_volume(bus, kira::Decibels(to), secs),
            Knob::MainVolume => self.mixer.set_main_volume(kira::Decibels(to), secs),
            Knob::BusLowpass(bus) => self.mixer.set_bus_lowpass(bus, to, secs),
            Knob::Cutoff => self.mixer.set_filter_cutoff(to, secs),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(t0: Instant, secs: f64) -> Instant {
        t0 + Duration::from_secs_f64(secs)
    }

    const MUSIC: Knob = Knob::BusVolume(Bus::MUSIC);

    /// Routed at `t` with the mixer at mark 0, having taken nothing.
    fn route(j: &mut Jumps, knob: Knob, to: f32, secs: f64, t: Instant) -> Route {
        j.route(knob, to, secs, (t, 0), |_| false)
    }

    #[test]
    fn a_fade_right_after_a_set_jumps_to_it_first() {
        let t0 = Instant::now();
        let mut j = Jumps::default();
        assert_eq!(route(&mut j, MUSIC, -60.0, MIN_TWEEN, t0), Route::Now);
        assert_eq!(route(&mut j, MUSIC, -10.0, 1.0, t0), Route::Jump(-60.0));
        // Once: the next fade moves from where the first is.
        assert_eq!(route(&mut j, MUSIC, -20.0, 1.0, after(t0, 0.5)), Route::Now);
    }

    #[test]
    fn a_fade_long_after_a_set_or_on_another_level_goes_as_it_is() {
        let t0 = Instant::now();
        let mut j = Jumps::default();
        route(&mut j, MUSIC, -60.0, MIN_TWEEN, t0);
        let sfx = Knob::BusVolume(Bus::SFX);
        assert_eq!(route(&mut j, sfx, -10.0, 1.0, t0), Route::Now);
        assert_eq!(route(&mut j, Knob::MainVolume, -10.0, 1.0, t0), Route::Now);
        assert_eq!(route(&mut j, MUSIC, -10.0, 1.0, after(t0, 0.2)), Route::Now);
    }

    /// A snap is a jump already: a fade after it waits for it to be
    /// taken, and goes at once if it has been.
    #[test]
    fn a_fade_after_a_snap_waits_for_it_and_sends_no_jump() {
        let t0 = Instant::now();
        let mut j = Jumps::default();
        j.route(MUSIC, -6.0, 0.0, (t0, 4), |_| false);
        let route = j.route(MUSIC, -18.0, 0.08, (t0, 4), |_| false);
        assert_eq!(route, Route::After(4));
        j.route(MUSIC, -6.0, 0.0, (t0, 4), |_| false);
        let route = j.route(MUSIC, -18.0, 0.08, (t0, 6), |m| m <= 4);
        assert_eq!(route, Route::Now);
    }

    #[test]
    fn a_waiting_fade_takes_the_latest_word_and_a_set_cancels_it() {
        let t0 = Instant::now();
        let mut j = Jumps::default();
        route(&mut j, MUSIC, -60.0, MIN_TWEEN, t0);
        let Route::Jump(_) = route(&mut j, MUSIC, -10.0, 1.0, t0) else {
            panic!("a jump");
        };
        j.wait(MUSIC, -10.0, after(t0, 1.0), 7);
        // A duck's turn on the same frame: it waits in the fade's place.
        assert_eq!(route(&mut j, MUSIC, -22.0, 0.08, t0), Route::Wait);
        assert!(j.landed(|m| m < 7).is_empty(), "not taken yet");
        let go = j.landed(|m| m <= 7);
        assert_eq!(go.len(), 1);
        assert_eq!((go[0].to, go[0].ends), (-22.0, after(t0, 0.08)));

        route(&mut j, MUSIC, -60.0, MIN_TWEEN, t0);
        route(&mut j, MUSIC, -10.0, 1.0, t0);
        j.wait(MUSIC, -10.0, after(t0, 1.0), 9);
        assert_eq!(route(&mut j, MUSIC, -3.0, MIN_TWEEN, t0), Route::Now);
        assert!(j.waiting.is_empty(), "the set is the latest word");
    }
}
