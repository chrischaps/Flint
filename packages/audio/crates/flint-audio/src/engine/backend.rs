//! Where the mix runs, as one trait (#730).
//!
//! [`AudioEngine`](super::AudioEngine) keeps what is the same everywhere
//! (the sound cache, the decode queue, placed one-shots and keyed sounds,
//! the listener's place, the bus table and volumes) and hands everything a
//! mixer does differently to its [`MixerBackend`]: [`Silent`] before there
//! is a device, [`Local`](super::local::Local) (kira on this thread: the
//! desktop, the browser's fallback) and [`Remote`](super::remote_mix::Remote)
//! (kira in the browser's `AudioWorklet`, reached by commands).
//!
//! No method has a default body, so a new one is written for all three or
//! nothing compiles: a call that works on the desktop can't be silently a
//! no-op in the browser. The worklet's side is held the same way by the
//! protocol (`Command::encode` and `Mixer::command` match every command,
//! and `every_op_reads_back` checks the reader).

use crate::bus::{Bus, Echo, Reverb};
use crate::clocked::ClockedMixer;
use crate::handle::{SoundHandle, SpatialTrack};
use crate::pan::Falloff;
use flint_core::Result;
use kira::sound::static_sound::StaticSoundData;
use kira::Decibels;
use web_time::Instant;

use super::{MixCounts, MixLevels};

/// One sound to start: the engine's decoded copy of it when it keeps one,
/// and how it plays. `db` already has the master volume in it.
pub(crate) struct Voice<'a> {
    pub name: &'a str,
    pub data: Option<&'a StaticSoundData>,
    pub db: Decibels,
    pub rate: f64,
    pub pan: f32,
    pub looping: bool,
}

/// Where a voice plays.
pub(crate) enum On<'a> {
    Bus(Bus),
    Track(&'a mut SpatialTrack),
}

/// What the engine holds that a mixer may count as its own voices.
pub(crate) struct Held {
    /// Placed one-shots on spatial tracks of their own (the old mix).
    pub on_tracks: usize,
    /// Every placed one-shot, and every keyed sound on a bus.
    pub placed: usize,
    pub keyed: usize,
}

/// Why a mixer can't host clocked content (a music suite, ADR 0017). Every
/// mixer with a device hosts it since #1216, the browser's worklet too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unhosted {
    /// No device yet (or none at all).
    Silent,
}

impl std::fmt::Display for Unhosted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Unhosted::Silent => "no audio device",
        })
    }
}

/// Everything a mixer does that another does differently. See the module
/// docs; no method has a default.
pub(crate) trait MixerBackend {
    /// "silent", "main thread" or "worklet".
    fn name(&self) -> &'static str;
    /// Whether it plays sound at all.
    fn is_available(&self) -> bool;
    /// Whether it runs elsewhere and says nothing back unless asked
    /// (`SoundHandle::watch`).
    fn is_remote(&self) -> bool;
    /// Whether it gave up after it started (the worklet failing), so the
    /// engine moves the mix.
    fn failed(&self) -> bool;

    /// Whether the engine must keep its own decoded copy of each sound:
    /// everywhere but a remote mixer known to be running.
    fn needs_cache(&self) -> bool;
    /// A sound was decoded, or replaced: a mixer that holds its own copies
    /// takes one.
    fn sound_cached(&mut self, name: &str, data: &StaticSoundData);
    /// Whether it holds a sound of its own under `name`.
    fn holds_sound(&self, name: &str) -> bool;
    /// The sounds it holds of its own, for an error's hint.
    fn sound_names(&self) -> Vec<&str>;
    /// How long a sound it holds plays at its own rate, seconds.
    fn sound_length(&self, name: &str) -> Option<f64>;

    /// Make a bus the engine's table declares, under `parent` (`None`: the
    /// main track), its low-pass at `lowpass` Hz (#1218). The built-in two
    /// exist from the start, open; this comes for each other bus, in
    /// number order.
    fn add_bus(&mut self, bus: Bus, parent: Option<Bus>, db: Decibels, lowpass: f32) -> Result<()>;
    /// Let go of the bus made last (#2078: a scene's, as it goes): what
    /// still plays on it plays to its end, and its number is free.
    fn drop_bus(&mut self, bus: Bus);
    fn set_bus_volume(&mut self, bus: Bus, db: Decibels, tween_secs: f64);
    /// The main track's volume, over every bus and stem bus (#2071: a
    /// script's `set_bus_volume("master", ..)`, and a run's mute).
    fn set_main_volume(&mut self, db: Decibels, tween_secs: f64);
    /// A bus's own low-pass cutoff, Hz (#1218).
    fn set_bus_lowpass(&mut self, bus: Bus, hz: f32, tween_secs: f64);
    /// A bus's own reverb and echo (#2077): their mix moves over
    /// `tween_secs`, the rest changes at once. Every bus has both, at a mix
    /// of 0 until this.
    fn set_bus_reverb(&mut self, bus: Bus, reverb: Reverb, tween_secs: f64);
    fn set_bus_echo(&mut self, bus: Bus, echo: Echo, tween_secs: f64);
    fn set_filter_cutoff(&mut self, hz: f32, tween_secs: f64);
    /// Where the mixer is in taking what is sent, for
    /// [`taken`](Self::taken) (#2158).
    fn mark(&self) -> u64;
    /// Whether all that was sent before `mark` was read has been taken, so
    /// a level sent now moves from where the last one put it. kira keeps a
    /// level's latest command only: two in one chunk are the second alone.
    /// The worklet keeps the order itself (a level's second command waits
    /// for a render), so it has always taken it.
    fn taken(&self, mark: u64) -> bool;

    fn create_listener(&mut self, pos: glam::Vec3, orientation: glam::Quat) -> Result<()>;
    fn has_listener(&self) -> bool;
    fn move_listener(&mut self, pos: glam::Vec3, orientation: glam::Quat);

    fn create_spatial_track(
        &mut self,
        pos: glam::Vec3,
        falloff: Falloff,
        bus: Bus,
    ) -> Result<SpatialTrack>;
    fn play(&mut self, voice: Voice<'_>, on: On<'_>) -> Result<SoundHandle>;
    /// A one-shot on a spatial track of its own (`?mix=old`): the handle
    /// and track to keep when the engine must, `None` when the mixer keeps
    /// them itself.
    fn play_on_own_track(
        &mut self,
        voice: Voice<'_>,
        pos: glam::Vec3,
        falloff: Falloff,
        bus: Bus,
    ) -> Result<Option<(SoundHandle, SpatialTrack)>>;
    /// When a sound started now will have played out, for a mixer whose
    /// handles can't say; `None` where they can.
    fn play_ends(&self, name: &str, rate: f64, looping: bool, now: Instant) -> Option<Instant>;
    /// Stop the placed one-shots the mixer keeps itself.
    fn clear_oneshots(&mut self);

    /// Add what it mixes to `counts`; `None` when it mixes nothing.
    fn add_counts(&self, counts: &mut MixCounts, held: &Held) -> Option<()>;
    /// Now, on the clock sounds' positions are stamped with (#658).
    fn clock_now(&self, epoch: Instant) -> Option<f64>;
    /// How long after it is mixed a sound is heard, seconds, if known.
    fn output_latency(&self) -> Option<f64>;
    /// How loud the main track and each bus have been lately (#2068): what
    /// was mixed since the last read here, the last report remote. A meter
    /// with nothing new keeps its level; with no mixer, all is silence.
    fn read_levels(&mut self, levels: &mut MixLevels);

    /// Mix `secs` more of game time: a mixer on the game clock (a stepped
    /// run's, #2070) renders it now; one with a device runs itself.
    fn advance(&mut self, secs: f64);
    /// Take every level sent so far, by mixing a frame no one hears and the
    /// game clock doesn't count: only a mixer on the game clock, and only
    /// before it has mixed or played anything (#2153). One with a device
    /// takes them as it runs.
    fn settle(&mut self);
    /// The game seconds a mixer on the game clock has mixed; `None` for one
    /// on the wall clock (a device, the browser's) and for none.
    fn game_clock(&self) -> Option<f64>;
    /// Keep every sample mixed from now on, for [`take_mix`](Self::take_mix)
    /// (#2067): only a mixer on the game clock can, since only its samples
    /// are the same every run. Says whether it does.
    fn keep_mix(&mut self) -> bool;
    /// The samples kept since [`keep_mix`](Self::keep_mix), handed over.
    fn take_mix(&mut self) -> Option<flint_core::sound::Mix>;

    /// The mixer content with its own clock and stem buses starts on (a
    /// music suite, #1216), or why there is none here.
    fn host(&mut self) -> std::result::Result<&mut dyn ClockedMixer, Unhosted>;
}

/// No mixer: before the device opens (the web's Begin), or with none.
pub(crate) struct Silent;

fn no_device() -> flint_core::FlintError {
    flint_core::FlintError::AudioError("No audio device".into())
}

impl MixerBackend for Silent {
    fn name(&self) -> &'static str {
        "silent"
    }
    fn is_available(&self) -> bool {
        false
    }
    fn is_remote(&self) -> bool {
        false
    }
    fn failed(&self) -> bool {
        false
    }
    fn needs_cache(&self) -> bool {
        true
    }
    fn sound_cached(&mut self, _: &str, _: &StaticSoundData) {}
    fn holds_sound(&self, _: &str) -> bool {
        false
    }
    fn sound_names(&self) -> Vec<&str> {
        Vec::new()
    }
    fn sound_length(&self, _: &str) -> Option<f64> {
        None
    }
    // The engine remembers the table and the volumes for the mixer to come.
    fn add_bus(&mut self, _: Bus, _: Option<Bus>, _: Decibels, _: f32) -> Result<()> {
        Ok(())
    }
    fn drop_bus(&mut self, _: Bus) {}
    fn set_bus_volume(&mut self, _: Bus, _: Decibels, _: f64) {}
    fn set_main_volume(&mut self, _: Decibels, _: f64) {}
    fn set_bus_lowpass(&mut self, _: Bus, _: f32, _: f64) {}
    fn set_bus_reverb(&mut self, _: Bus, _: Reverb, _: f64) {}
    fn set_bus_echo(&mut self, _: Bus, _: Echo, _: f64) {}
    fn set_filter_cutoff(&mut self, _: f32, _: f64) {}
    fn mark(&self) -> u64 {
        0
    }
    fn taken(&self, _: u64) -> bool {
        true
    }
    fn create_listener(&mut self, _: glam::Vec3, _: glam::Quat) -> Result<()> {
        Ok(())
    }
    fn has_listener(&self) -> bool {
        false
    }
    fn move_listener(&mut self, _: glam::Vec3, _: glam::Quat) {}
    fn create_spatial_track(&mut self, _: glam::Vec3, _: Falloff, _: Bus) -> Result<SpatialTrack> {
        Err(no_device())
    }
    fn play(&mut self, _: Voice<'_>, _: On<'_>) -> Result<SoundHandle> {
        Err(no_device())
    }
    fn play_on_own_track(
        &mut self,
        _: Voice<'_>,
        _: glam::Vec3,
        _: Falloff,
        _: Bus,
    ) -> Result<Option<(SoundHandle, SpatialTrack)>> {
        Err(no_device())
    }
    fn play_ends(&self, _: &str, _: f64, _: bool, _: Instant) -> Option<Instant> {
        None
    }
    fn clear_oneshots(&mut self) {}
    fn add_counts(&self, _: &mut MixCounts, _: &Held) -> Option<()> {
        None
    }
    fn clock_now(&self, epoch: Instant) -> Option<f64> {
        Some(epoch.elapsed().as_secs_f64())
    }
    fn output_latency(&self) -> Option<f64> {
        None
    }
    fn read_levels(&mut self, levels: &mut MixLevels) {
        levels.main = Default::default();
        levels.buses.fill(Default::default());
    }
    fn advance(&mut self, _: f64) {}
    fn settle(&mut self) {}
    fn game_clock(&self) -> Option<f64> {
        None
    }
    fn keep_mix(&mut self) -> bool {
        false
    }
    fn take_mix(&mut self) -> Option<flint_core::sound::Mix> {
        None
    }
    fn host(&mut self) -> std::result::Result<&mut dyn ClockedMixer, Unhosted> {
        Err(Unhosted::Silent)
    }
}
