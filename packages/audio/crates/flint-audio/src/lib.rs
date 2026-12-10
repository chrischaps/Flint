//! Flint Audio — Spatial audio system (Kira backend)
//!
//! Provides audio playback for the Flint engine:
//! - `AudioEngine` — wraps Kira AudioManager, sound loading, listener management
//! - `AudioSync` — bridges TOML `audio_source` components to Kira spatial tracks
//! - `AudioTrigger` — maps GameEvents to sound playback (collision, interaction)
//! - `AudioSystem` — implements `RuntimeSystem` for game loop integration
//!
//! In the browser the mix runs in an `AudioWorklet`, off the main thread
//! (#136): `remote` writes the engine's calls for it, `worklet` opens it,
//! and `web` is the main-thread stream it falls back to. `page` suspends
//! both while the page is hidden (#162).

pub mod bus;
/// Each bus's own low-pass (#1218), the worklet's file, so both mixers
/// filter alike.
#[path = "../../flint-audio-worklet/src/bus_filter.rs"]
pub(crate) mod bus_filter;
/// Each bus's own echo and reverb (#2077), the worklet's file too.
#[path = "../../flint-audio-worklet/src/bus_space.rs"]
pub(crate) mod bus_space;
/// The package's part of the `flint` command line (#2078): a scene's buses,
/// as `flint check` holds them.
#[cfg(feature = "cli")]
pub mod cli;
pub mod clock;
pub mod clocked;
pub mod decode;
pub mod doppler;
pub mod engine;
pub mod envelope;
pub mod handle;
/// How loud a bus, a voice or the mix is (#2068), measured in the mixer:
/// the worklet's file, so both mixers measure alike.
#[path = "../../flint-audio-worklet/src/level.rs"]
pub mod level;
pub mod meter;
pub mod page;
pub mod pan;
/// The package's player part (`player::PACKAGE`, #1619): the scene's
/// subsystem, the `audio` script module and the host's view of the sound.
#[cfg(feature = "player")]
pub mod player;
pub mod remote;
pub mod sync;
pub mod trigger;
#[cfg(target_arch = "wasm32")]
pub mod web;
#[cfg(target_arch = "wasm32")]
pub mod worklet;

pub use bus::{Bus, BusDecl, Buses, SceneBuses};
use engine::account::Asker;
use engine::AudioEngine;
pub use engine::{MixCounts, Unhosted};
use flint_core::{Result, Vec3};
use flint_ecs::FlintWorld;
use flint_runtime::{GameEvent, RuntimeSystem};
use sync::AudioSync;
pub use trigger::Moment;
use trigger::{AudioCommand, AudioTrigger};

/// A followed sound whose entity is gone: a loop fades out over this, and
/// a one-shot plays out where the entity last was (#2075).
pub const FOLLOW_GONE_FADE: std::time::Duration = std::time::Duration::from_millis(100);

/// The first key a grouped trigger's sound plays under (#2102): far past
/// any handle a script will be given, which count up from 1.
const TRIGGER_KEYS: u64 = 1 << 62;

/// A sound a trigger with a `group` played, still playing (#2102): keyed,
/// so `stop_sound_group` can stop it as it does a script's.
#[derive(Debug, Clone)]
pub struct TriggerSound {
    pub key: u64,
    /// The trigger that played it.
    pub entity: flint_core::EntityId,
    pub sound: String,
    pub bus: Bus,
    pub group: String,
    pub placed: bool,
}

/// Top-level audio system integrating engine, sync, and triggers
pub struct AudioSystem {
    pub engine: AudioEngine,
    pub sync: AudioSync,
    pub triggers: AudioTrigger,
    /// Script sounds that follow an entity (`play_sound_on`, #2075): each
    /// key moved to its entity's world position every frame.
    followers: Vec<(u64, flint_core::EntityId)>,
    /// What grouped triggers play, until it ends (#2102).
    trigger_sounds: Vec<TriggerSound>,
    next_trigger_key: u64,
    /// Silent on purpose ([`AudioSystem::silent`]): a run with no sound to
    /// play doesn't warn that it has none.
    meant_silent: bool,
    /// The sounds scripts started that still play (#2080), the run's.
    #[cfg(feature = "player")]
    pub(crate) scripts: player::account::ScriptSounds,
}

impl Default for AudioSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSystem {
    pub fn new() -> Self {
        Self {
            engine: AudioEngine::new(),
            sync: AudioSync::new(),
            triggers: AudioTrigger::new(),
            followers: Vec::new(),
            trigger_sounds: Vec::new(),
            next_trigger_key: TRIGGER_KEYS,
            meant_silent: false,
            #[cfg(feature = "player")]
            scripts: Default::default(),
        }
    }

    /// A system that opens no device and plays nothing, saying nothing of
    /// it: sounds still load (so a missing file still warns), nothing is
    /// heard.
    pub fn silent() -> Self {
        Self {
            engine: AudioEngine::silent(),
            sync: AudioSync::new(),
            triggers: AudioTrigger::new(),
            followers: Vec::new(),
            trigger_sounds: Vec::new(),
            next_trigger_key: TRIGGER_KEYS,
            meant_silent: true,
            #[cfg(feature = "player")]
            scripts: Default::default(),
        }
    }

    /// A system with no device that mixes on the game clock (#2070): every
    /// sound plays, nothing is heard, and [`advance`](Self::advance) moves
    /// the mix a frame's game time at a time. A headless playtest's, so a
    /// script that waits on a sound does what it does in the game.
    pub fn stepped() -> Self {
        let mut system = Self::silent();
        system.engine.start_stepped();
        system
    }

    /// Whether it was opened silent on purpose ([`silent`](Self::silent)):
    /// with no mixer, the scripts' sounds are kept account of without being
    /// played (#2080). A playtest's is [`stepped`](Self::stepped), which
    /// has a mixer, so its account goes by the mixer's word (#2070).
    pub fn is_meant_silent(&self) -> bool {
        self.meant_silent
    }

    /// Open the audio device if it isn't open, and pick up what
    /// [`initialize`](RuntimeSystem::initialize) skipped while silent: the
    /// listener, the trigger rules and every `audio_source` already in the
    /// world, so looping sources begin from the click. In the browser, call
    /// it from the user gesture that begins the game; until then the game
    /// runs silent. Says whether there is sound.
    pub fn start(&mut self, world: &FlintWorld) -> bool {
        if !self.engine.start() {
            return false;
        }
        if !self.engine.has_listener() {
            if let Err(e) = self.engine.create_listener(Vec3::new(0.0, 1.0, 0.0)) {
                tracing::warn!("{e:?}");
            }
            self.triggers.load_rules(world, self.engine.buses());
            self.sync.sync_new_sources(world, &mut self.engine);
        }
        true
    }

    /// Clear sync and trigger state for a scene transition.
    /// Preserves the AudioEngine and its sound_cache (reusable across scenes).
    pub fn clear(&mut self) {
        self.sync.clear();
        self.triggers = AudioTrigger::new();
        self.engine.clear_oneshots();
        self.engine.stop_keyed_loops();
        self.followers.clear();
        self.trigger_sounds.clear();
        #[cfg(feature = "player")]
        self.scripts.forget_loops();
    }

    /// The sounds grouped triggers played that still play (#2102).
    pub fn trigger_sounds(&self) -> &[TriggerSound] {
        &self.trigger_sounds
    }

    /// Stop and forget every grouped trigger's sound `hit` picks, fading
    /// over `fade`. How many it stopped.
    pub fn stop_trigger_sounds(
        &mut self,
        hit: impl Fn(&TriggerSound) -> bool,
        fade: std::time::Duration,
    ) -> usize {
        let mut stopped = 0;
        let engine = &mut self.engine;
        self.trigger_sounds.retain(|t| {
            if !hit(t) {
                return true;
            }
            engine.stop_keyed(t.key, fade);
            stopped += 1;
            false
        });
        stopped
    }

    /// Keep the placed sound under `key` on `entity`, moved to its world
    /// position each [`update`](RuntimeSystem::update) until the sound ends
    /// (`play_sound_on`, #2075). When the entity is gone a loop fades out
    /// over [`FOLLOW_GONE_FADE`] and a one-shot plays out where it last was.
    /// A key already following moves to the new entity.
    pub fn follow(&mut self, key: u64, entity: flint_core::EntityId) {
        self.unfollow(key);
        self.followers.push((key, entity));
    }

    /// Stop moving `key` with its entity: it stays where it is, for a
    /// script to place (`set_sound_position`).
    pub fn unfollow(&mut self, key: u64) {
        self.followers.retain(|&(k, _)| k != key);
    }

    /// The entity `key` follows, if it does.
    pub fn followed(&self, key: u64) -> Option<flint_core::EntityId> {
        self.followers
            .iter()
            .find(|&&(k, _)| k == key)
            .map(|&(_, e)| e)
    }

    /// Forget how everything moved, so no Doppler shift is heard across a
    /// camera cut (`reset_style_history`'s signal, #2075).
    pub fn reset_motion(&mut self) {
        self.engine.reset_motion();
        self.sync.reset_motion();
    }

    /// Move each followed sound to its entity.
    fn follow_entities(&mut self, world: &FlintWorld) {
        let engine = &mut self.engine;
        self.followers.retain(|&(key, entity)| {
            if !world.contains(entity) {
                if engine.keyed_loops(key) {
                    engine.stop_keyed(key, FOLLOW_GONE_FADE);
                }
                return false;
            }
            match world.get_world_position(entity) {
                Some(at) => engine.set_keyed_position(key, at),
                // No transform (yet): it stays where it is
                None => engine.keyed_position(key).is_some(),
            }
        });
    }

    /// Update the listener position (called from PlayerApp after camera update)
    pub fn update_listener(&mut self, position: Vec3, yaw: f32, pitch: f32) {
        self.engine.update_listener(position, yaw, pitch);
    }

    /// Read where each `audio_source`'s sound is, once a frame before
    /// scripts run, paused or not (#658). See [`AudioSync::sample_positions`].
    pub fn sample_positions(&mut self) {
        self.sync.sample_positions(&self.engine);
    }

    /// Seconds into `entity`'s playing sound, wrapped for a loop; `None`
    /// before it has started. See [`AudioSync::position`].
    pub fn source_position(&self, entity: flint_core::EntityId) -> Option<f64> {
        self.sync.position(entity)
    }

    /// How long after it is mixed a sound is heard, seconds, where that is
    /// known (the browser). See [`AudioEngine::output_latency`].
    pub fn output_latency(&self) -> Option<f64> {
        self.engine.output_latency()
    }

    /// A stepped run's frame (#2070): mix `secs` more of game time on a
    /// mixer on the game clock ([`AudioEngine::start_stepped`]), then count
    /// what sounds. Nothing to mix on any other mixer; it counts anyway.
    pub fn advance(&mut self, secs: f64) {
        self.engine.advance(secs);
        self.count_sounding();
    }

    /// Count the sounds sounding now into the account's `playing`
    /// (#2070): the engine's and the sources'.
    pub fn count_sounding(&mut self) {
        let now = self.engine.sound_now();
        let n = self.engine.sounding_count() + self.sync.sounding_count(now);
        self.engine.note_sounding(n);
    }

    /// Set the low-pass filter cutoff frequency on the master bus (Hz)
    pub fn set_filter_cutoff(&mut self, hz: f32) {
        self.engine.set_filter_cutoff(hz);
    }

    /// The voices and spatial tracks kira is mixing, and how many of each
    /// are paused because nobody can hear them (#138). `None` without a
    /// device.
    pub fn mix_counts(&self) -> Option<MixCounts> {
        let mut counts = self.engine.mix_counts()?;
        self.sync
            .add_mix_counts(&mut counts, self.engine.is_remote());
        Some(counts)
    }

    /// What became of the sounds the run asked for (#2076): the engine's
    /// account, with each autoplay source whose sound never came.
    pub fn report(&self) -> flint_core::sound::SoundReport {
        let mut report = self.engine.account().clone();
        for name in self.sync.waiting_for() {
            if !self.engine.is_queued(name) {
                *report.unknown_sounds.entry(name.to_string()).or_default() += 1;
            }
        }
        report
    }

    /// Every sound playing now (#2076): the sources, then what scripts,
    /// triggers and a game's Rust play
    /// ([`AudioEngine::playing`](engine::AudioEngine::playing)).
    /// Once a frame, before the scripts read them: take what the mixer
    /// measured since the last call, of the mix, its buses and every sound
    /// a caller reads back (#2068, #2101).
    pub fn update_levels(&mut self) {
        self.engine.update_levels();
        let now = self.engine.now();
        self.sync.update_levels(now);
    }

    pub fn playing(&self) -> Vec<engine::account::Playing> {
        let mut playing = self.sync.playing(&self.engine);
        playing.extend(self.engine.playing());
        playing
    }

    /// Mix as before #138, to compare against (the web's `?mix=old`):
    /// placed sounds on kira spatial tracks, and every sound mixed whether
    /// anyone can hear it or not. Off by default, which is the lean mix:
    /// placed sounds as panned voices, loops out of earshot or at volume 0
    /// paused, one-shots out of earshot skipped and a sound's fifth
    /// one-shot stealing its oldest. Set it before the scene's sounds start.
    pub fn set_old_mix(&mut self, old: bool) {
        self.engine.set_old_mix(old);
        self.sync.set_old_mix(old);
    }

    /// Set a mixer bus volume (linear amplitude; 0.0 mutes the bus)
    pub fn set_bus_volume(&mut self, bus: Bus, volume: f64) {
        self.engine.set_bus_volume(bus, volume);
    }

    /// Set a mixer bus's own low-pass cutoff, Hz (20000 is open, #1218)
    pub fn set_bus_lowpass(&mut self, bus: Bus, hz: f64) {
        self.engine.set_bus_lowpass(bus, hz);
    }

    /// Turn a mixer bus's reverb to `mix` (0..1) over `fade` (#2077)
    pub fn set_bus_reverb(&mut self, bus: Bus, mix: f64, fade: std::time::Duration) {
        self.engine.set_bus_reverb(bus, mix, fade);
    }

    /// Turn a mixer bus's echo to `mix` (0..1) over `fade` (#2077)
    pub fn set_bus_echo(&mut self, bus: Bus, mix: f64, fade: std::time::Duration) {
        self.engine.set_bus_echo(bus, mix, fade);
    }

    /// Play the `audio_trigger` sounds the frame's events call for, each
    /// with its trigger's voice (#2072). `moment` is the game time and
    /// who the player is.
    pub fn process_events(&mut self, events: &[GameEvent], world: &FlintWorld, moment: Moment) {
        if !self.engine.is_available() {
            return;
        }
        flint_core::scope!("audio::triggers", events.len());
        let commands = self.triggers.process_events(events, world, moment);
        self.engine.set_asker(Asker::Trigger);
        for cmd in commands {
            // Its sound is read back by the trigger's entity (#2101)
            let AudioCommand::Play { entity, .. } = &cmd;
            self.engine.set_asker_entity(Some(*entity));
            if let Err(e) = self.play_trigger_sound(cmd) {
                tracing::warn!("{e:?}");
            }
        }
        self.engine.set_asker(Asker::Game);
        self.engine.set_asker_entity(None);
    }

    /// Play one trigger's sound with its voice: placed where the trigger
    /// is, else on its bus, sent and capped as it asks (#2102). A grouped
    /// trigger's sound plays under a key of its own and is kept in
    /// [`trigger_sounds`](Self::trigger_sounds) while it plays, so a group
    /// stop reaches it.
    fn play_trigger_sound(&mut self, cmd: AudioCommand) -> Result<()> {
        let AudioCommand::Play {
            entity,
            sound,
            position,
            volume,
            pitch,
            bus,
            distances,
            rolloff,
            send,
            max_same,
            group,
        } = cmd;
        let play = engine::KeyedPlay {
            volume,
            pitch,
            looping: false,
            bus,
            send,
            max_same,
        };
        let key = group.is_some().then(|| {
            self.next_trigger_key += 1;
            self.next_trigger_key
        });
        match (position, key) {
            (Some(pos), Some(key)) => self
                .engine
                .play_keyed_at(key, &sound, pos, distances, rolloff, play)?,
            (Some(pos), None) => {
                let falloff = pan::Falloff {
                    min: distances.0,
                    max: distances.1,
                    rolloff,
                };
                self.engine.place(&sound, pos, falloff, play, None)?
            }
            (None, Some(key)) => self.engine.play_keyed(key, &sound, play)?,
            // A one-shot: no handle needed
            (None, None) if send.is_none() => drop(
                self.engine
                    .play_non_spatial(&sound, volume, pitch, false, bus)?,
            ),
            // Keyed for its send, which a bus one-shot hasn't
            (None, None) => {
                self.next_trigger_key += 1;
                self.engine
                    .play_keyed(self.next_trigger_key, &sound, play)?
            }
        }
        // A one-shot out of earshot never started: nothing to keep
        if let (Some(key), Some(group)) = (key, group) {
            if self.engine.is_keyed_playing(key) {
                self.trigger_sounds.push(TriggerSound {
                    key,
                    entity,
                    sound,
                    bus,
                    group,
                    placed: position.is_some(),
                });
            }
        }
        Ok(())
    }

    /// Forget the grouped triggers' sounds that have ended.
    fn settle_trigger_sounds(&mut self) {
        if self.trigger_sounds.is_empty() {
            return;
        }
        let playing: std::collections::HashSet<u64> = self.engine.playing_keys().collect();
        self.trigger_sounds.retain(|t| playing.contains(&t.key));
    }
}

impl RuntimeSystem for AudioSystem {
    fn initialize(&mut self, world: &mut FlintWorld) -> Result<()> {
        if !self.engine.is_available() {
            // No device, or (in the browser) no click yet: `start` picks up
            // the rest.
            if !self.meant_silent {
                tracing::warn!("No sound yet, running silent");
            }
            return Ok(());
        }

        // Create listener at origin (will be repositioned by PlayerApp)
        self.engine.create_listener(Vec3::new(0.0, 1.0, 0.0))?;

        // Load trigger rules
        self.triggers.load_rules(world, self.engine.buses());

        // Initial sync of audio sources
        self.sync.sync_new_sources(world, &mut self.engine);

        Ok(())
    }

    fn update(&mut self, world: &mut FlintWorld, dt: f64) -> Result<()> {
        if !self.engine.is_available() {
            return Ok(());
        }
        flint_core::scope!("audio::update");

        // The browser's worklet failed after it started and the main thread
        // took over (#136): what played there is gone, so start it again.
        self.engine.poll();
        if self.engine.take_restarted() {
            tracing::warn!("Audio mix restarted on the main thread; replaying sources");
            self.sync.clear();
            if let Err(e) = self.engine.create_listener(Vec3::new(0.0, 1.0, 0.0)) {
                tracing::warn!("{e:?}");
            }
        }

        // Sync any new audio source entities
        {
            flint_core::scope!("audio::sync_sources", self.sync.spatial_track_count());
            self.sync.sync_new_sources(world, &mut self.engine);

            // Update spatial positions for moving sources
            self.sync.update_positions(world);

            // Propagate per-frame pitch/volume changes from ECS to Kira handles
            self.sync.update_parameters(world);

            // Script sounds that follow an entity (#2075)
            self.follow_entities(world);
        }

        // Pause loops nobody can hear: out of earshot, or at volume 0
        self.sync.cull_inaudible(self.engine.listener_position());

        // Steer placed sounds to the listener, once a frame (#138)
        {
            flint_core::scope!("audio::pan");
            let ears = self.engine.ears();
            self.sync.pan_sources(&ears);
            self.engine.pan_oneshots();
            self.engine.steer_sends();
            self.sync.steer_sends(&self.engine);
        }

        // Each placed sound's Doppler shift from how it and the listener
        // moved since the last frame (#2075)
        {
            flint_core::scope!("audio::doppler");
            self.engine.move_sounds(dt);
            let ear = self.engine.ears().position;
            let ear_v = self.engine.listener_velocity();
            let ear_v = glam::Vec3::new(ear_v.x, ear_v.y, ear_v.z);
            self.sync.move_sources(dt, ear, ear_v);
        }

        // Read the rules of any trigger new since the last frame
        {
            flint_core::scope!("audio::trigger_rules");
            self.triggers.load_rules(world, self.engine.buses());
        }

        // Clean up finished one-shot spatial sounds
        self.engine.cleanup_finished_oneshots();
        self.settle_trigger_sounds();

        // Duck each bus whose `under` bus has something sounding (#1218)
        let now = self.engine.sound_now();
        self.engine.update_ducks(self.sync.sounding_buses(now));
        self.count_sounding();

        // The run's most voices at once (#2076)
        if let Some(counts) = self.mix_counts() {
            self.engine.note_voices(counts.live_voices());
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_audio_system_graceful_degradation() {
        // AudioSystem should work even without an audio device
        // (CI environments typically have no audio)
        let mut system = AudioSystem::new();
        let mut world = FlintWorld::new();

        // Initialize should not error
        let result = system.initialize(&mut world);
        assert!(result.is_ok());

        // Update should not error
        let result = system.update(&mut world, 0.016);
        assert!(result.is_ok());
    }

    #[test]
    fn test_process_events_no_crash() {
        let mut system = AudioSystem::new();
        let world = FlintWorld::new();

        let events = vec![
            GameEvent::ActionPressed("jump".into()),
            GameEvent::CollisionStarted {
                entity_a: flint_core::EntityId::from_raw(1),
                entity_b: flint_core::EntityId::from_raw(2),
                contact: None,
            },
        ];

        // Should not crash even with no loaded sounds
        let commands = system
            .triggers
            .process_events(&events, &world, Moment::default());
        assert!(commands.is_empty());
    }
}

#[cfg(test)]
#[path = "reading_tests.rs"]
mod reading_tests;
