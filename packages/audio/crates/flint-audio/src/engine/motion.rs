//! Placed sounds that move, and their Doppler shift (#2075).
//!
//! A script's placed sound can be moved after it starts
//! ([`set_keyed_position`](AudioEngine::set_keyed_position): `set_sound_position`,
//! and `play_sound_on`'s following, which [`AudioSystem`](crate::AudioSystem)
//! does each frame), and every placed sound with a Doppler factor is heard
//! at the pitch its motion and the listener's make
//! ([`move_sounds`](AudioEngine::move_sounds), once a frame with the game's
//! `dt`). Panning stays [`pan_oneshots`](AudioEngine::pan_oneshots)'.

use super::{to_glam_vec3, AudioEngine, FRAME_TWEEN};
use crate::doppler;
use flint_core::Vec3;
use kira::PlaybackRate;
use web_time::Instant;

/// A Doppler shift has to move this much to be sent again: about a sixth
/// of a cent.
const SHIFT_STEP: f64 = 1e-4;

impl AudioEngine {
    /// The Doppler factor placed sounds start with when their caller names
    /// none (`flint.toml`'s `[audio] doppler`), held to
    /// [`doppler::FACTOR_RANGE`]. Sounds already playing keep theirs.
    pub fn set_default_doppler(&mut self, factor: f64) {
        self.default_doppler = doppler::factor(factor);
    }

    /// The factor placed sounds start with: 0 (none) unless the project says.
    pub fn default_doppler(&self) -> f64 {
        self.default_doppler
    }

    /// Set the Doppler factor of the placed sound playing under `key` (0
    /// none, 1 physical; held to [`doppler::FACTOR_RANGE`]). Whether one
    /// was playing: a sound on a bus has no place, so no Doppler.
    pub fn set_keyed_doppler(&mut self, key: u64, factor: f64) -> bool {
        let Some(o) = self.placed_mut(key) else {
            return false;
        };
        o.doppler = doppler::factor(factor);
        true
    }

    /// Move the placed sound playing under `key` to `position`: panned and
    /// faded from there at the next [`pan_oneshots`](Self::pan_oneshots),
    /// and moving for its Doppler shift. Whether one was playing (a sound
    /// on a bus, a one-shot placed out of earshot, an ended one: no).
    pub fn set_keyed_position(&mut self, key: u64, position: Vec3) -> bool {
        let Some(o) = self.placed_mut(key) else {
            return false;
        };
        if position.x.is_finite() && position.y.is_finite() && position.z.is_finite() {
            o.position = position;
        }
        true
    }

    /// Whether the placed sound playing under `key` is a loop.
    pub fn keyed_loops(&self, key: u64) -> bool {
        self.oneshots
            .iter()
            .any(|o| o.key == Some(key) && !o.stolen && o.looping)
    }

    /// Where the placed sound playing under `key` is.
    pub fn keyed_position(&self, key: u64) -> Option<Vec3> {
        self.oneshots
            .iter()
            .find(|o| o.key == Some(key) && !o.stolen)
            .map(|o| o.position)
    }

    /// The Doppler shift the placed sound under `key` was last sent with: a
    /// factor of its own pitch, 1 for none.
    pub fn keyed_shift(&self, key: u64) -> Option<f64> {
        self.oneshots
            .iter()
            .find(|o| o.key == Some(key) && !o.stolen)
            .map(|o| o.shift)
    }

    /// The listener's smoothed velocity, metres a second.
    pub fn listener_velocity(&self) -> Vec3 {
        let v = self.listener_motion.velocity();
        Vec3::new(v.x, v.y, v.z)
    }

    /// Step what moves by `dt` seconds of game time: the listener and every
    /// placed sound, each from where it was put since the last call, and
    /// send each placed sound with a Doppler factor its new pitch. Call once
    /// a frame, after the listener and the sounds are placed
    /// ([`AudioSystem::update`](crate::AudioSystem) does).
    pub fn move_sounds(&mut self, dt: f64) {
        let dt = dt as f32;
        if let Some(at) = self.listener_position {
            self.listener_motion.step(to_glam_vec3(at), dt);
        }
        let ear = self.ears().position;
        let ear_v = self.listener_motion.velocity();
        let now = Instant::now();
        for o in self
            .oneshots
            .iter_mut()
            .filter(|o| o.track.is_none() && !o.stolen)
        {
            let at = to_glam_vec3(o.position);
            o.motion.step(at, dt);
            let shift = doppler::ratio(o.doppler, at, o.motion.velocity(), ear, ear_v);
            // A pitch glide under a shift is followed frame by frame: the
            // mixer's own glide would end on the shift it began with
            let gliding = o.doppler > 0.0 && o.pace.gliding(now);
            if (shift - o.shift).abs() < SHIFT_STEP && !gliding {
                continue;
            }
            let rate = PlaybackRate(o.pace.at(now) * shift);
            o.handle.set_playback_rate(rate, FRAME_TWEEN);
            // Its send is the same sound, heard in the room: it shifts too
            if let Some(send) = &mut o.send {
                send.handle.set_playback_rate(rate, FRAME_TWEEN);
            }
            // A remote one-shot ends sooner heard higher, later lower
            if let Some(end) = o.ends_at {
                let left = end.saturating_duration_since(now);
                o.ends_at = Some(now + left.mul_f64(o.shift / shift));
            }
            o.shift = shift;
        }
    }

    /// Forget how everything moved (a camera cut, `reset_style_history`):
    /// no Doppler shift is heard across the jump. Each picks up again from
    /// where it is next.
    pub fn reset_motion(&mut self) {
        self.listener_motion.reset();
        for o in &mut self.oneshots {
            o.motion.reset();
        }
    }

    fn placed_mut(&mut self, key: u64) -> Option<&mut super::OneShot> {
        self.oneshots
            .iter_mut()
            .find(|o| o.key == Some(key) && !o.stolen && o.track.is_none())
    }
}
