//! Handles to what the engine plays, wherever it is mixed (#136).
//!
//! On the desktop they wrap kira's handles. In the browser the mix runs in
//! an `AudioWorklet`, and the same calls become commands to it
//! ([`crate::remote`]). Either way a handle behaves like kira's: dropping a
//! [`SoundHandle`] lets the sound play on, dropping a [`SpatialTrack`]
//! removes the track and what plays on it.

use kira::sound::static_sound::StaticSoundHandle;
use kira::sound::PlaybackState;
use kira::track::SpatialTrackHandle;
use kira::{Decibels, Panning, PlaybackRate, Tween};

use crate::level::{Level, LevelCell};
use crate::remote::{Command, RemoteTrack, RemoteVoice};
use std::sync::Arc;

/// A sound that was played. Mixed here, with its meter (#2068): kira
/// measures every sound it plays.
pub enum SoundHandle {
    Local(StaticSoundHandle, Arc<LevelCell>),
    Remote(RemoteVoice),
}

impl SoundHandle {
    pub fn set_volume(&mut self, volume: Decibels, tween: Tween) {
        match self {
            Self::Local(h, _) => h.set_volume(volume, tween),
            Self::Remote(v) => v.link.send(Command::VoiceVolume {
                voice: v.id,
                db: volume.0,
                tween: tween.duration.as_secs_f32(),
            }),
        }
    }

    pub fn set_playback_rate(&mut self, rate: PlaybackRate, tween: Tween) {
        match self {
            Self::Local(h, _) => h.set_playback_rate(rate, tween),
            Self::Remote(v) => v.link.send(Command::VoiceRate {
                voice: v.id,
                rate: rate.0 as f32,
                tween: tween.duration.as_secs_f32(),
            }),
        }
    }

    pub fn stop(&mut self, tween: Tween) {
        match self {
            Self::Local(h, _) => h.stop(tween),
            Self::Remote(v) => v.link.send(Command::VoiceStop {
                voice: v.id,
                tween: tween.duration.as_secs_f32(),
            }),
        }
    }

    /// kira's `Panning`: -1 left, 1 right, at constant power (#138).
    pub fn set_panning(&mut self, panning: Panning, tween: Tween) {
        match self {
            Self::Local(h, _) => h.set_panning(panning, tween),
            Self::Remote(v) => v.link.send(Command::VoicePanning {
                voice: v.id,
                pan: panning.0,
                tween: tween.duration.as_secs_f32(),
            }),
        }
    }

    /// Pause, fading out over `tween`; [`resume`](Self::resume) picks up
    /// where it stopped (#138).
    pub fn pause(&mut self, tween: Tween) {
        match self {
            Self::Local(h, _) => h.pause(tween),
            Self::Remote(v) => v.link.send(Command::VoicePause {
                voice: v.id,
                tween: tween.duration.as_secs_f32(),
            }),
        }
    }

    pub fn resume(&mut self, tween: Tween) {
        match self {
            Self::Local(h, _) => h.resume(tween),
            Self::Remote(v) => v.link.send(Command::VoiceResume {
                voice: v.id,
                tween: tween.duration.as_secs_f32(),
            }),
        }
    }

    /// Ask the mixer to say where this sound is (#658). Here, kira's handle
    /// always can; a remote mixer reports only the voices it is asked to.
    pub fn watch(&mut self) {
        if let Self::Remote(v) = self {
            v.link.send(Command::VoiceWatch { voice: v.id });
        }
    }

    /// Where the sound is: seconds into it (wrapped, for a loop), its
    /// playback state (kira's, as a number: `protocol::state`), and for a
    /// remote mixer the audio time it was there. A local sound is there
    /// now. `None` from a remote mixer until it has reported this voice,
    /// which needs a [`watch`](Self::watch).
    pub fn observe(&self) -> Option<(f64, u8, Option<f64>)> {
        match self {
            Self::Local(h, _) => Some((h.position(), h.state() as u8, None)),
            Self::Remote(v) => v
                .link
                .voice_report(v.id)
                .map(|(r, at)| (r.position, r.state, Some(at))),
        }
    }

    /// Ask the mixer to say how loud this sound is (#2068). Here every
    /// sound is measured; a remote mixer reports only the voices it is
    /// asked to.
    pub fn meter(&mut self) {
        if let Self::Remote(v) = self {
            v.link.send(Command::VoiceMeter { voice: v.id });
        }
    }

    /// How loud the sound has been since this was last asked (here) or
    /// over the mixer's last report (remote, after a [`meter`](Self::meter));
    /// `None` when nothing was mixed since, so the caller keeps the last.
    pub fn take_level(&self) -> Option<Level> {
        match self {
            Self::Local(_, cell) => cell.take(),
            Self::Remote(v) => Some(v.link.voice_level(v.id)),
        }
    }

    /// How a local sound is playing. A remote mixer reports only the voices
    /// it watches, through [`observe`](Self::observe), so `None` there.
    pub fn local_state(&self) -> Option<PlaybackState> {
        match self {
            Self::Local(h, _) => Some(h.state()),
            Self::Remote(_) => None,
        }
    }
}

/// A track whose sounds are placed in the world.
pub enum SpatialTrack {
    /// Boxed: kira's handle is about 300 bytes, a remote one 16.
    Local(Box<SpatialTrackHandle>),
    Remote(RemoteTrack),
}

impl SpatialTrack {
    pub fn set_position(&mut self, position: glam::Vec3, tween: Tween) {
        match self {
            Self::Local(h) => h.set_position(position, tween),
            Self::Remote(t) => t.link.send(Command::TrackPosition {
                track: t.id,
                pos: position.to_array(),
            }),
        }
    }
}
