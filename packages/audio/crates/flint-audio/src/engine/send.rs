//! A sound sent to another bus as well as its own (#2077).
//!
//! A send is a second voice of the sound, on the bus it is sent to, started
//! with it and steered with it: one reverb bus (`mix = 1`) then serves the
//! sounds of every bus, each as wet as it asks to be. A voice and not a
//! kira send track, which a whole track routes to when it is made: a sound
//! isn't a track here, and what it is sent to is a bus like any other, with
//! its own volume, duck, low-pass and parent.
//!
//! What a send's voice plays at is the sound's volume, times the send's,
//! times the volumes of the buses the sound is under and its send is not
//! (so `sfx` muted rings no hall), and for a placed sound its falloff at
//! half the decibels ([`Falloff::send_amplitude`]). It is heard from
//! everywhere: the room answers, not the source.

use super::{amplitude_to_db, to_glam_vec3, AudioEngine, Bus, FRAME_TWEEN};
use crate::handle::SoundHandle;
use crate::pan::Falloff;
use flint_core::Vec3;
use web_time::Instant;

/// Where a sound is sent, and how loud (1: as loud as the sound itself).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SendTo {
    pub bus: Bus,
    pub volume: f64,
}

/// A playing sound's send.
pub(crate) struct Sent {
    to: SendTo,
    pub(crate) handle: SoundHandle,
    /// The amplitude it plays at.
    level: f64,
}

impl Sent {
    /// Send to the bus `to` gives in place of the one it named, which a
    /// scene took away (#2078).
    pub(super) fn rebus(&mut self, to: impl Fn(Bus) -> Bus) {
        self.to.bus = to(self.to.bus);
    }

    #[cfg(test)]
    pub(crate) fn level(&self) -> f64 {
        self.level
    }

    /// Move to `level`, if it isn't there.
    fn steer(&mut self, level: f64, master: f64) {
        if (level - self.level).abs() > 1e-5 {
            self.level = level;
            self.handle
                .set_volume(amplitude_to_db(level * master), FRAME_TWEEN);
        }
    }
}

impl AudioEngine {
    /// A script's send by its bus's name: `None` for a volume that sends
    /// nothing, and for a name that is no bus, which is warned about once
    /// (the sound plays, unsent).
    pub fn send_to(&mut self, name: &str, volume: f64) -> Option<SendTo> {
        let bus = self.named_bus(name, "a sound's send").ok()?;
        (volume > 0.0).then_some(SendTo { bus, volume })
    }

    /// The levels a sound on `from` goes through at `now` that its send to
    /// `to` doesn't: its own bus's and those above, down to the first they
    /// share, each along its fade and duck as the mixer has it (#2074).
    fn send_gain(&self, from: Bus, to: Bus, now: Instant) -> f64 {
        self.buses
            .with_parents(from)
            .filter(|up| self.buses.with_parents(to).all(|shared| shared != *up))
            .map(|up| self.bus_amplitude(up, now))
            .product()
    }

    /// Steer `send` for a sound playing at `volume` (its falloff in it, for
    /// a placed one) on `from`: an `audio_source`'s (#2102).
    pub(crate) fn steer_send(&self, send: &mut Sent, volume: f64, from: Bus, now: Instant) {
        let level = volume * send.to.volume * self.send_gain(from, send.to.bus, now);
        send.steer(level, self.master_volume);
    }

    /// How much of a placed sound's send is heard from where the listener
    /// is.
    pub(crate) fn send_falloff(&self, position: Vec3, falloff: &Falloff) -> f64 {
        let off = (self.ears().position - to_glam_vec3(position)).length();
        falloff.send_amplitude(off) as f64
    }

    /// Start a sound's send: `volume` is the sound's own, with a placed
    /// one's falloff in it. A send the mixer refuses is warned about and
    /// the sound plays without.
    pub(crate) fn start_send(
        &mut self,
        name: &str,
        volume: f64,
        pitch: f64,
        looping: bool,
        from: Bus,
        to: SendTo,
    ) -> Option<Sent> {
        let level = volume * to.volume * self.send_gain(from, to.bus, self.now());
        match self.start_panned(name, level, 0.0, pitch, looping, to.bus) {
            Ok(handle) => Some(Sent { to, handle, level }),
            Err(e) => {
                tracing::warn!("[flint-audio] '{name}' plays unsent: {e}");
                None
            }
        }
    }

    /// Steer every send to what it should play at now: along its sound's
    /// fade, under its sound's buses, from where the listener is. Call once
    /// a frame, after [`pan_oneshots`](Self::pan_oneshots).
    pub fn steer_sends(&mut self) {
        let now = self.now();
        let master = self.master_volume;
        // Out of `self` while each one's gain is worked out.
        let mut keyed = std::mem::take(&mut self.keyed);
        for k in keyed.iter_mut().filter(|k| k.is_sounding(now)) {
            let volume = k.volume_now(now);
            if let Some(send) = &mut k.send {
                let level = volume * send.to.volume * self.send_gain(k.bus, send.to.bus, now);
                send.steer(level, master);
            }
        }
        self.keyed = keyed;
        let mut oneshots = std::mem::take(&mut self.oneshots);
        for o in oneshots.iter_mut().filter(|o| o.is_sounding(now)) {
            let volume = o.volume_now(now);
            let off = self.send_falloff(o.position, &o.falloff);
            if let Some(send) = &mut o.send {
                let level = volume * off * send.to.volume * self.send_gain(o.bus, send.to.bus, now);
                send.steer(level, master);
            }
        }
        self.oneshots = oneshots;
    }
}
