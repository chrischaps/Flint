//! A general rumble any game can ask for (#748): a pad's motors for a while,
//! the script function `rumble(pad, strength, seconds)` at one strength, or
//! `rumble(pad, low, high, seconds)` with each its own (#1900). A pad has a
//! heavy low motor (gilrs's `Strong`: a thump) and a light high one
//! (`Weak`: a buzz or a chatter), and they feel different, not just
//! stronger or weaker.
//!
//! It goes through gilrs's force-feedback server, which ticks every 50 ms, so
//! a buzz is rounded up to whole ticks and lasts at least one. That is fine
//! for a hit or a pickup and too coarse for a beat: a music session's
//! rumble is flint-input-capture's engine, stamped on the audio clock and
//! written to the motors directly (ADR 0025). While a session runs the player
//! has handed its pads to that engine's thread, so a host has no [`Gilrs`]
//! to rumble through and [`PadRumble::rumble`] isn't called.
//!
//! An effect stops the moment its handle drops, so [`PadRumble`] keeps each
//! one until its time is up; the host calls [`PadRumble::update`] once a
//! frame to let the finished ones go. With no pad, no force-feedback pad, no
//! backend (a headless build, the browser, Android) it rumbles nothing and
//! says so with `Ok(0)`.

use crate::pad::Gilrs;
use web_time::{Duration, Instant};

/// The longest rumble one call asks for; a longer one is cut to this.
pub const MAX_RUMBLE_SECONDS: f64 = 10.0;

/// gilrs's force-feedback tick (`gilrs::ff`'s `TICK_DURATION`, not public).
const TICK_MS: u64 = 50;

/// Which pads a rumble is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadTarget {
    /// Every connected pad that can rumble.
    Every,
    /// One pad, by the index an input config's `gamepad = n` names.
    Index(u32),
}

impl PadTarget {
    /// A script's `pad`: negative is every pad, else that pad's index.
    pub fn from_script(pad: i64) -> Self {
        if pad < 0 {
            PadTarget::Every
        } else {
            PadTarget::Index(pad.min(u32::MAX as i64) as u32)
        }
    }

    pub fn matches(self, index: u32) -> bool {
        match self {
            PadTarget::Every => true,
            PadTarget::Index(i) => i == index,
        }
    }
}

/// One rumble, as asked for and made safe: each motor's strength in 0..=1
/// as a magnitude, the length cut to [`MAX_RUMBLE_SECONDS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RumbleRequest {
    pub target: PadTarget,
    /// The low, heavy motor's magnitude (gilrs's `Strong`), 0..=`u16::MAX`.
    pub low: u16,
    /// The high, light motor's magnitude (gilrs's `Weak`), 0..=`u16::MAX`.
    pub high: u16,
    pub duration: Duration,
}

/// A strength 0..=1 as a motor magnitude; NaN reads as 0.
fn magnitude(strength: f64) -> u16 {
    let strength = if strength.is_nan() {
        0.0
    } else {
        strength.clamp(0.0, 1.0)
    };
    (strength * u16::MAX as f64).round() as u16
}

impl RumbleRequest {
    /// Both motors at one strength. A NaN strength or length reads as 0,
    /// which stops.
    pub fn new(target: PadTarget, strength: f64, seconds: f64) -> Self {
        Self::motors(target, strength, strength, seconds)
    }

    /// The low motor at `low` and the high one at `high` (#1900), each
    /// clamped and rounded on its own; a NaN reads as 0.
    pub fn motors(target: PadTarget, low: f64, high: f64, seconds: f64) -> Self {
        let seconds = if seconds.is_nan() {
            0.0
        } else {
            seconds.clamp(0.0, MAX_RUMBLE_SECONDS)
        };
        RumbleRequest {
            target,
            low: magnitude(low),
            high: magnitude(high),
            duration: Duration::from_secs_f64(seconds),
        }
    }

    /// No strength on either motor, or no length: stop what plays on the
    /// target's pads.
    pub fn is_stop(&self) -> bool {
        (self.low == 0 && self.high == 0) || self.duration.is_zero()
    }

    /// How long the motors run: the length rounded up to whole 50 ms ticks.
    pub fn ticks(&self) -> u32 {
        let ms = self.duration.as_millis() as u64;
        ms.div_ceil(TICK_MS).max(1) as u32
    }

    /// When a handle for this rumble may drop without cutting it short: the
    /// ticks it runs plus one, for the server's next tick to stop it.
    pub fn hold_until(&self, now: Instant) -> Instant {
        now + Duration::from_millis((self.ticks() as u64 + 1) * TICK_MS)
    }
}

/// Why a rumble didn't start on a pad that should have taken it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RumbleError(pub String);

impl std::fmt::Display for RumbleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RumbleError {}

struct Playing {
    pad: u32,
    until: Instant,
    /// Dropping it stops the motors.
    #[cfg(feature = "gamepad")]
    _effect: gilrs::ff::Effect,
}

/// The rumbles playing now, one per pad: a new one on a pad replaces the
/// one it had.
#[derive(Default)]
pub struct PadRumble {
    playing: Vec<Playing>,
}

impl PadRumble {
    pub fn new() -> Self {
        Self::default()
    }

    /// Start `request` on its pads, replacing what they were playing. A stop
    /// request ([`RumbleRequest::is_stop`]) only stops. Returns how many pads
    /// it started on: 0 with no force-feedback pad that matches.
    pub fn rumble(
        &mut self,
        gilrs: &mut Gilrs,
        request: RumbleRequest,
        now: Instant,
    ) -> Result<usize, RumbleError> {
        self.playing.retain(|p| !request.target.matches(p.pad));
        if request.is_stop() {
            return Ok(0);
        }
        #[cfg(feature = "gamepad")]
        {
            use gilrs::ff::{BaseEffect, BaseEffectType, EffectBuilder, Repeat, Replay, Ticks};
            let ticks = Ticks::from_ms(request.ticks() * TICK_MS as u32);
            let scheduling = Replay {
                play_for: ticks,
                ..Default::default()
            };
            let motor = |kind| BaseEffect {
                kind,
                scheduling,
                envelope: Default::default(),
            };
            // A motor at 0 is left out, so a high buzz doesn't also thump
            let mut motors = Vec::with_capacity(2);
            if request.low > 0 {
                motors.push(motor(BaseEffectType::Strong {
                    magnitude: request.low,
                }));
            }
            if request.high > 0 {
                motors.push(motor(BaseEffectType::Weak {
                    magnitude: request.high,
                }));
            }
            let pads: Vec<_> = gilrs
                .gamepads()
                .filter(|(id, pad)| {
                    pad.is_ff_supported() && request.target.matches(usize::from(*id) as u32)
                })
                .map(|(id, _)| id)
                .collect();
            let mut started = 0;
            let mut failed = None;
            for id in pads {
                let mut builder = EffectBuilder::new();
                for &m in &motors {
                    builder.add_effect(m);
                }
                let effect = builder
                    .repeat(Repeat::For(ticks))
                    .gamepads(&[id])
                    .finish(gilrs)
                    .and_then(|effect| effect.play().map(|()| effect));
                match effect {
                    Ok(effect) => {
                        self.playing.push(Playing {
                            pad: usize::from(id) as u32,
                            until: request.hold_until(now),
                            _effect: effect,
                        });
                        started += 1;
                    }
                    Err(e) => failed = Some(format!("pad {}: {e}", usize::from(id))),
                }
            }
            match failed {
                Some(e) if started == 0 => Err(RumbleError(e)),
                _ => Ok(started),
            }
        }
        #[cfg(not(feature = "gamepad"))]
        {
            let _ = now;
            match *gilrs {}
        }
    }

    /// Let go of the rumbles whose time is up. Once a frame.
    pub fn update(&mut self, now: Instant) {
        self.playing.retain(|p| p.until > now);
    }

    /// Stop every pad now (the pads are going to another owner, or away).
    pub fn stop_all(&mut self) {
        self.playing.clear();
    }

    /// How many pads are rumbling.
    pub fn playing(&self) -> usize {
        self.playing.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_negative_pad_is_every_pad() {
        assert_eq!(PadTarget::from_script(-1), PadTarget::Every);
        assert_eq!(PadTarget::from_script(0), PadTarget::Index(0));
        assert_eq!(PadTarget::from_script(3), PadTarget::Index(3));
        assert!(PadTarget::Every.matches(7));
        assert!(PadTarget::Index(2).matches(2));
        assert!(!PadTarget::Index(2).matches(1));
    }

    #[test]
    fn strength_and_length_are_clamped() {
        let full = RumbleRequest::new(PadTarget::Every, 4.0, 60.0);
        assert_eq!((full.low, full.high), (u16::MAX, u16::MAX));
        assert_eq!(full.duration, Duration::from_secs(10));
        let half = RumbleRequest::new(PadTarget::Every, 0.5, 0.25);
        assert_eq!((half.low, half.high), (32768, 32768));
        assert_eq!(half.duration, Duration::from_millis(250));
        assert!(!half.is_stop());
    }

    /// #1900: each motor clamps and rounds on its own; one at 0 still
    /// rumbles on the other, and the one-strength form is both at it.
    #[test]
    fn each_motor_has_its_own_strength() {
        let thump = RumbleRequest::motors(PadTarget::Every, 0.8, 0.0, 0.3);
        assert_eq!((thump.low, thump.high), (52428, 0));
        assert!(!thump.is_stop(), "the low motor alone");
        let buzz = RumbleRequest::motors(PadTarget::Index(1), -3.0, 0.25, 0.5);
        assert_eq!((buzz.low, buzz.high), (0, 16384));
        assert!(!buzz.is_stop(), "the high motor alone");
        let wild = RumbleRequest::motors(PadTarget::Every, 7.0, f64::NAN, 1.0);
        assert_eq!((wild.low, wild.high), (u16::MAX, 0));
        assert!(RumbleRequest::motors(PadTarget::Every, 0.0, 0.0, 1.0).is_stop());
        assert!(RumbleRequest::motors(PadTarget::Every, 1.0, 1.0, 0.0).is_stop());
        assert_eq!(
            RumbleRequest::new(PadTarget::Every, 0.6, 0.2),
            RumbleRequest::motors(PadTarget::Every, 0.6, 0.6, 0.2)
        );
    }

    #[test]
    fn nothing_negative_or_nan_rumbles() {
        for (strength, seconds) in [
            (0.0, 1.0),
            (1.0, 0.0),
            (-1.0, 1.0),
            (1.0, -2.0),
            (f64::NAN, 1.0),
            (1.0, f64::NAN),
        ] {
            let r = RumbleRequest::new(PadTarget::Every, strength, seconds);
            assert!(r.is_stop(), "{strength} for {seconds}s should stop");
        }
    }

    #[test]
    fn a_rumble_runs_whole_ticks_and_is_held_one_more() {
        let blip = RumbleRequest::new(PadTarget::Every, 1.0, 0.01);
        assert_eq!(blip.ticks(), 1, "a blip still runs one tick");
        let r = RumbleRequest::new(PadTarget::Every, 1.0, 0.12);
        assert_eq!(r.ticks(), 3, "120 ms rounds up to 150");
        let now = Instant::now();
        assert_eq!(r.hold_until(now) - now, Duration::from_millis(200));
    }

    #[test]
    fn nothing_plays_until_a_pad_takes_it() {
        let mut rumble = PadRumble::new();
        assert_eq!(rumble.playing(), 0);
        rumble.update(Instant::now());
        rumble.stop_all();
        assert_eq!(rumble.playing(), 0);
    }

    /// With a backend and no pad (CI, most machines here), a rumble starts
    /// nowhere and isn't an error; with no backend there's no `Gilrs` to
    /// call it with, which is the host's `Option`.
    #[cfg(feature = "gamepad")]
    #[test]
    fn a_rumble_with_no_pad_starts_nowhere() {
        let Ok(mut gilrs) = Gilrs::new() else {
            return;
        };
        if gilrs.gamepads().next().is_some() {
            return; // a real pad: the hardware test is `rumble_a_connected_pad`
        }
        let mut rumble = PadRumble::new();
        let request = RumbleRequest::new(PadTarget::Every, 0.8, 0.2);
        assert_eq!(rumble.rumble(&mut gilrs, request, Instant::now()), Ok(0));
        assert_eq!(rumble.playing(), 0);
    }

    /// On a machine with a pad: `cargo test -p flint-runtime --features
    /// gamepad -- --ignored rumble_a_connected_pad --nocapture`. You should
    /// feel half a second at 60%.
    #[cfg(feature = "gamepad")]
    #[test]
    #[ignore = "needs a force-feedback gamepad"]
    fn rumble_a_connected_pad() {
        let mut gilrs = Gilrs::new().expect("a gamepad backend");
        for _ in 0..20 {
            while gilrs.next_event().is_some() {}
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut rumble = PadRumble::new();
        let request = RumbleRequest::new(PadTarget::Every, 0.6, 0.5);
        let started = rumble
            .rumble(&mut gilrs, request, Instant::now())
            .expect("rumble");
        println!("rumbling on {started} pad(s)");
        assert!(started > 0, "no force-feedback pad connected");
        assert_eq!(rumble.playing(), started);
        std::thread::sleep(std::time::Duration::from_millis(700));
        rumble.update(Instant::now());
        assert_eq!(rumble.playing(), 0, "the finished rumble is let go");
    }
}
