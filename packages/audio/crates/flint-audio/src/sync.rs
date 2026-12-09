//! Synchronization between FlintWorld audio_source components and Kira sounds
//!
//! Follows the same pattern as PhysicsSync: discovers entities with audio components,
//! starts their sounds, and steers placed ones to the listener each frame.
//! Also propagates per-frame pitch/volume changes from ECS to Kira sound handles.
//! A source with a `send` plays a second voice on that bus (#2102), as a
//! script's sound does (#2077): paused, stopped and pitched with it, and
//! steered each frame by [`AudioSync::steer_sends`].

use crate::clock::{Observation, PlayClock};
use crate::engine::account::{Asker, Playing};
use crate::engine::Reading;
use crate::engine::{
    amplitude_to_db, AudioEngine, Bus, SendTo, Sent, SoundHandle, SpatialTrack, DEFAULT_ROLLOFF,
    FRAME_TWEEN, MIN_FADE,
};
use crate::level::Level;
use crate::pan::{volume_and_pan, Ears, Falloff};
use crate::remote::protocol::state;
use flint_core::components as comp;
use flint_core::{EntityId, Vec3};
use flint_ecs::FlintWorld;
use kira::Tween;
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use web_time::Instant;

/// Per-entity audio state for a placed sound: its sound handles, cached
/// parameters and where it is
struct SpatialEntry {
    /// Its own kira spatial track (`?mix=old`). Without one, its sounds are
    /// panned voices on the bus that [`AudioSync::pan_sources`] steers.
    track: Option<SpatialTrack>,
    /// The sound it plays (#2076)
    file: String,
    handles: Vec<SoundHandle>,
    last_volume: f64,
    last_pitch: f64,
    looping: bool,
    /// Where it was last put, and how it falls off with distance
    position: Vec3,
    falloff: Falloff,
    /// The amplitude and pan last sent to a panned voice
    sent: (f32, f32),
    /// Paused because nobody can hear it (#138)
    culled: bool,
    /// Where its sound is (#658)
    clock: PlayClock,
    /// Its bus, and when a one-shot will have played out (#1218)
    sounding: Sounding,
    /// Its Doppler factor (#2075): `audio_source.doppler`, else the
    /// project's default
    doppler: f64,
    /// How it moves, for its Doppler shift
    motion: crate::doppler::Motion,
    /// The Doppler shift its rate was last sent with: 1 is none
    shift: f64,
    /// How loud the mixer heard it over the last frame (#2101)
    level: Level,
    /// Its send's voice (#2102)
    send: Option<Sent>,
}

/// Non-spatial entry: sound handles + cached parameters
struct NonSpatialEntry {
    /// The sound it plays (#2076)
    file: String,
    handles: Vec<SoundHandle>,
    last_volume: f64,
    last_pitch: f64,
    looping: bool,
    /// Paused because it's at volume 0 (#138)
    culled: bool,
    /// Where its sound is (#658)
    clock: PlayClock,
    /// Its bus, and when a one-shot will have played out (#1218)
    sounding: Sounding,
    /// How loud the mixer heard it over the last frame (#2101)
    level: Level,
    /// Its send's voice (#2102)
    send: Option<Sent>,
}

/// Every voice an entry plays: its own, then its send's. What is done to
/// the sound (pause, resume, stop, a new rate) is done to both; its volume
/// and pan are the sound's alone.
fn voices<'a>(
    handles: &'a mut [SoundHandle],
    send: &'a mut Option<Sent>,
) -> impl Iterator<Item = &'a mut SoundHandle> {
    handles
        .iter_mut()
        .chain(send.iter_mut().map(|s| &mut s.handle))
}

/// The send `audio_source.send` names, `None` for none or a name that is no
/// bus (reported once by the view, played unsent as a script's is).
fn read_send(source: &flint_ecs::ComponentView<'_>, engine: &AudioEngine) -> Option<SendTo> {
    let names: Vec<&str> = engine.buses().names().collect();
    let bus = engine.bus(source.opt_choice("send", &names)?)?;
    let volume = source.f64("send_volume", 1.0).max(0.0);
    (volume > 0.0).then_some(SendTo { bus, volume })
}

/// What a source needs to say whether it is sounding on its bus (#1218):
/// the bus, and when a one-shot ends by its length, for a remote mixer
/// that hasn't reported it yet. A loop has no end.
#[derive(Clone, Copy)]
struct Sounding {
    bus: Bus,
    ends_at: Option<Instant>,
}

impl Sounding {
    /// Whether a source playing `handles` is heard now: started, not
    /// paused (culled) and not stopped, by the mixer's word when it has
    /// given one, else by the sound's length.
    fn now(&self, handles: &[SoundHandle], culled: bool, now: Instant) -> bool {
        let Some(handle) = handles.first() else {
            return false;
        };
        if culled {
            return false;
        }
        match handle.observe() {
            Some((_, playback, _)) => !matches!(playback, state::STOPPED | state::PAUSED),
            None => self.ends_at.is_none_or(|t| now < t),
        }
    }
}

/// At or below this `audio_source.volume` a loop is paused: `amplitude_to_db`
/// makes it -60 dB, which kira would still mix sample by sample.
pub const SILENT_VOLUME: f64 = 0.001;

/// A spatial loop pauses once the listener is this share past its
/// `max_distance`, and resumes inside [`RESUME_REACH`] of it, so walking
/// along the edge doesn't flutter it on and off. At `max` it's silent, so it
/// is back before it can be heard.
pub const CULL_REACH: f32 = 1.1;
pub const RESUME_REACH: f32 = 1.05;

/// Culled loops fade out and back in over this, so neither end clicks. A
/// paused loop picks up where it stopped, not from its start.
pub const CULL_FADE: Duration = Duration::from_millis(100);

const CULL_TWEEN: Tween = Tween {
    duration: CULL_FADE,
    easing: kira::Easing::Linear,
    start_time: kira::StartTime::Immediate,
};

/// A panned voice's amplitude or pan has to move this much to be sent again.
const PAN_EPSILON: f32 = 1e-3;

/// A Doppler shift has to move this much to be sent again: about a sixth
/// of a cent (#2075).
const SHIFT_STEP: f64 = 1e-4;

/// Tracks which entities have been synced to Kira and holds their sound handles
#[derive(Default)]
pub struct AudioSync {
    /// EntityId → spatial audio entry for 3D-positioned sounds
    spatial_map: HashMap<EntityId, SpatialEntry>,
    /// EntityId → non-spatial audio entry (ambient/UI sounds)
    non_spatial_map: HashMap<EntityId, NonSpatialEntry>,
    /// Entities that have already been discovered and synced
    synced_entities: HashSet<EntityId>,
    /// Autoplay sources that found their sound not yet loaded (a late
    /// bundle, a decode queue) and are waiting for it.
    waiting: HashMap<EntityId, String>,
    /// Mix as before #138 (the web's `?mix=old`): every loop on, heard or
    /// not, and new placed sources on kira spatial tracks
    old_mix: bool,
    /// Seconds into its sound for each source whose sound is playing, as
    /// of the last [`sample_positions`](Self::sample_positions) (#658).
    positions: HashMap<EntityId, f64>,
    /// Sources a script's `play_audio` asked to start that haven't yet
    /// (#2069): no sound until the web's Begin, a sound still loading, an
    /// entity spawned this frame. Each starts as `autoplay` would.
    cued: HashSet<EntityId>,
}

/// How far a desktop source's clock follows each new kira position: those
/// are stamped when a frame first sees them, up to a frame late.
const LOCAL_CLOCK_GAIN: f64 = 0.15;

/// Smooth tween duration for parameter changes (avoids clicks)
const PARAM_TWEEN: Tween = Tween {
    duration: Duration::from_millis(16),
    easing: kira::Easing::Linear,
    start_time: kira::StartTime::Immediate,
};

impl AudioSync {
    pub fn new() -> Self {
        Self {
            spatial_map: HashMap::new(),
            non_spatial_map: HashMap::new(),
            synced_entities: HashSet::new(),
            waiting: HashMap::new(),
            old_mix: false,
            positions: HashMap::new(),
            cued: HashSet::new(),
        }
    }

    /// Mix as before #138, for comparing: [`cull_inaudible`](Self::cull_inaudible)
    /// resumes what it paused and pauses nothing more, and sources synced
    /// from now on get kira spatial tracks.
    pub fn set_old_mix(&mut self, old: bool) {
        self.old_mix = old;
    }

    /// Clear all sync state for a scene transition.
    /// Stops all playing sounds before dropping handles, since Kira sounds
    /// continue playing even after their handles are dropped.
    pub fn clear(&mut self) {
        let stop_tween = Tween {
            duration: Duration::from_millis(16),
            ..Default::default()
        };
        for entry in self.spatial_map.values_mut() {
            for handle in voices(&mut entry.handles, &mut entry.send) {
                handle.stop(stop_tween);
            }
        }
        for entry in self.non_spatial_map.values_mut() {
            for handle in voices(&mut entry.handles, &mut entry.send) {
                handle.stop(stop_tween);
            }
        }
        self.spatial_map.clear();
        self.non_spatial_map.clear();
        self.synced_entities.clear();
        self.waiting.clear();
        self.positions.clear();
        self.cued.clear();
    }

    /// Discover entities with `audio_source` components and start their sounds
    pub fn sync_new_sources(&mut self, world: &FlintWorld, engine: &mut AudioEngine) {
        if !engine.is_available() {
            return;
        }

        for &entity_id in world.entities_with_component(comp::AUDIO_SOURCE) {
            if !self.synced_entities.contains(&entity_id) {
                self.sync_source(world, engine, entity_id);
            }
        }
    }

    /// Start `entity_id`'s source: read it, start its sound if it plays
    /// now (`autoplay`, or cued by [`play`](Self::play)) and keep its
    /// entry. A source whose sound hasn't loaded waits, unsynced.
    fn sync_source(&mut self, world: &FlintWorld, engine: &mut AudioEngine, entity_id: EntityId) {
        // Read audio_source fields through the typed view (ADR 0115): a
        // wrong type or an unknown bus is reported once and reads as the
        // default (an unknown bus used to be sfx in silence)
        let source = world.view(entity_id, comp::AUDIO_SOURCE);
        if !source.exists() {
            return;
        }

        let spatial = source.bool("spatial", true);
        // A script's `play_audio` cues a source as if it played on load
        let autoplay = source.bool("autoplay", true) || self.cued.contains(&entity_id);
        let looping = source.bool("loop", false);
        let volume = source.f64("volume", 1.0);
        let pitch = source.f64("pitch", 1.0);
        let file = source.str("file", "");
        // One of the engine's buses: the built-in two and the game's (#730)
        let bus = {
            let names: Vec<&str> = engine.buses().names().collect();
            let name = source.choice("bus", &names, "sfx");
            engine.bus(name).unwrap_or(Bus::SFX)
        };
        let send = read_send(&source, engine);
        let no_bus = source
            .raw("bus")
            .and_then(|v| v.as_str())
            .filter(|name| engine.bus(name).is_none());

        if file.is_empty() {
            self.cued.remove(&entity_id);
            self.synced_entities.insert(entity_id);
            return;
        }

        // An autoplay source whose sound isn't loaded yet waits, unsynced,
        // and starts once it is: on the web the audio arrives in a late
        // bundle after the first frame (#98).
        if autoplay && !engine.has_sound(file) {
            self.waiting
                .entry(entity_id)
                .or_insert_with(|| file.to_string());
            return;
        }
        if let Some(name) = no_bus {
            engine.count_unknown_bus(name);
        }
        if self.waiting.remove(&entity_id).is_some() {
            tracing::info!("audio_source {file} starts: its sound has loaded");
        }
        let sounding = Sounding {
            bus,
            ends_at: (!looping)
                .then(|| engine.sound_length(file))
                .flatten()
                .map(|secs| engine.now() + Duration::from_secs_f64(secs / pitch.abs().max(1e-3))),
        };
        let clock = PlayClock::new(
            if looping {
                engine.sound_length(file).unwrap_or(0.0)
            } else {
                0.0
            },
            if engine.is_remote() {
                1.0
            } else {
                LOCAL_CLOCK_GAIN
            },
        );

        if spatial {
            let doppler = source
                .opt_f64("doppler")
                .map(crate::doppler::factor)
                .unwrap_or(engine.default_doppler());
            let position = world
                .get_world_position(entity_id)
                .unwrap_or_else(|| world.get_transform(entity_id).unwrap_or_default().position);

            let min_distance = source.f32("min_distance", 1.0);
            let max_distance = source.f32("max_distance", 25.0);

            // The curve between them, as `play_sound_at`'s (#2069)
            let falloff = Falloff {
                min: min_distance,
                max: max_distance,
                rolloff: source.f32("rolloff", DEFAULT_ROLLOFF),
            };
            let mut entry = SpatialEntry {
                track: None,
                file: file.to_string(),
                handles: Vec::new(),
                last_volume: volume,
                last_pitch: pitch,
                looping,
                position,
                falloff,
                sent: (0.0, 0.0),
                culled: false,
                clock,
                sounding,
                doppler,
                motion: Default::default(),
                shift: 1.0,
                level: Level::SILENCE,
                send: None,
            };
            if self.old_mix {
                match engine.create_spatial_track_with(
                    position,
                    (min_distance, max_distance),
                    falloff.rolloff,
                    bus,
                ) {
                    Ok(mut track) => {
                        if autoplay {
                            match engine
                                .play_on_spatial_track(file, &mut track, volume, pitch, looping)
                            {
                                Ok(mut handle) => {
                                    handle.watch();
                                    handle.meter();
                                    entry.handles.push(handle);
                                }
                                Err(e) => tracing::warn!("Failed to play '{}': {:?}", file, e),
                            }
                        }
                        entry.track = Some(track);
                        if !entry.handles.is_empty() {
                            let there = volume * engine.send_falloff(position, &falloff);
                            entry.send = send.and_then(|to| {
                                engine.start_send(file, there, pitch, looping, bus, to)
                            });
                        }
                    }
                    Err(e) => {
                        tracing::warn!("Failed to create spatial track: {:?}", e);
                        return;
                    }
                }
            } else if autoplay {
                let (gain, pan) =
                    volume_and_pan(engine.ears().gains(to_glam_vec3(position), &falloff));
                let amplitude = volume as f32 * gain;
                match engine.start_panned(file, amplitude as f64, pan, pitch, looping, bus) {
                    Ok(mut handle) => {
                        handle.watch();
                        handle.meter();
                        entry.handles.push(handle);
                        entry.sent = (amplitude, pan);
                        // Heard from everywhere, at half the falloff's dB
                        let there = volume * engine.send_falloff(position, &falloff);
                        entry.send = send
                            .and_then(|to| engine.start_send(file, there, pitch, looping, bus, to));
                    }
                    Err(e) => tracing::warn!("Failed to play '{}': {:?}", file, e),
                }
            }
            self.spatial_map.insert(entity_id, entry);
        } else {
            // Non-spatial: play directly on the main track
            let mut handles = Vec::new();
            let mut sent = None;
            if autoplay && engine.has_sound(file) {
                match engine.start_panned(file, volume, 0.0, pitch, looping, bus) {
                    Ok(mut handle) => {
                        handle.watch();
                        handle.meter();
                        handles.push(handle);
                        sent = send.and_then(|to| {
                            engine.start_send(file, volume, pitch, looping, bus, to)
                        });
                    }
                    Err(e) => {
                        tracing::warn!("Failed to play non-spatial '{}': {:?}", file, e)
                    }
                }
            }
            self.non_spatial_map.insert(
                entity_id,
                NonSpatialEntry {
                    file: file.to_string(),
                    handles,
                    last_volume: volume,
                    last_pitch: pitch,
                    looping,
                    culled: false,
                    clock,
                    sounding,
                    level: Level::SILENCE,
                    send: sent,
                },
            );
        }

        self.cued.remove(&entity_id);
        self.synced_entities.insert(entity_id);
    }

    /// Start `entity`'s `audio_source` from its beginning (#2069), a loop
    /// or a one-shot, `autoplay` or not: one already playing fades out
    /// over [`MIN_FADE`] and a new sound starts at 0, so
    /// [`position`](Self::position) counts up from there. The source is read
    /// afresh, as when the scene loaded. One not started yet (no sound
    /// device until the web's Begin, a sound still loading, an entity
    /// spawned this frame) is cued and starts when it can. Under `?mix=old`
    /// its spatial track is made again, which cuts the old sound's fade.
    pub fn play(&mut self, entity: EntityId, world: &FlintWorld, engine: &mut AudioEngine) {
        self.stop_handles(entity, MIN_FADE);
        self.spatial_map.remove(&entity);
        self.non_spatial_map.remove(&entity);
        self.synced_entities.remove(&entity);
        self.positions.remove(&entity);
        self.cued.insert(entity);
        if engine.is_available() {
            self.sync_source(world, engine, entity);
        }
    }

    /// Stop `entity`'s `audio_source`, fading over `fade` (at least
    /// [`MIN_FADE`]), until [`play`](Self::play) starts it again (#2069).
    /// Its entry stays, so a later `play` starts it at once; a cue not yet
    /// started is dropped. An `autoplay` source still waiting for its sound
    /// to load starts once it has.
    pub fn stop(&mut self, entity: EntityId, fade: Duration) {
        self.cued.remove(&entity);
        self.stop_handles(entity, fade.max(MIN_FADE));
        self.positions.remove(&entity);
    }

    /// Stop and let go of `entity`'s sounds, fading over `fade`. kira (and
    /// the worklet) play a stop's fade out after the handle is gone.
    fn stop_handles(&mut self, entity: EntityId, fade: Duration) {
        let tween = Tween {
            duration: fade,
            ..Default::default()
        };
        let (handles, send, culled) = if let Some(e) = self.spatial_map.get_mut(&entity) {
            (&mut e.handles, &mut e.send, &mut e.culled)
        } else if let Some(e) = self.non_spatial_map.get_mut(&entity) {
            (&mut e.handles, &mut e.send, &mut e.culled)
        } else {
            return;
        };
        for handle in voices(handles, send) {
            handle.stop(tween);
        }
        handles.clear();
        *send = None;
        *culled = false;
    }

    /// Update spatial positions for entities that have moved
    pub fn update_positions(&mut self, world: &FlintWorld) {
        let tween = Tween {
            duration: Duration::ZERO,
            ..Default::default()
        };

        for (entity_id, entry) in &mut self.spatial_map {
            // Use world position to account for transform hierarchy (e.g. sounds parented to kart)
            let position = match world.get_world_position(*entity_id) {
                Some(p) => p,
                None => continue,
            };

            entry.position = position;
            if let Some(track) = &mut entry.track {
                track.set_position(to_glam_vec3(position), tween);
            }
        }
    }

    /// Step each placed source's motion by `dt` seconds of game time, from
    /// where [`update_positions`](Self::update_positions) last put it, and
    /// send each with a Doppler factor the pitch its motion and the
    /// listener's (`ear`, moving at `ear_v`) make (#2075): `audio_source.pitch`
    /// times the shift. A culled loop's shift waits until it is heard again.
    pub fn move_sources(&mut self, dt: f64, ear: glam::Vec3, ear_v: glam::Vec3) {
        for entry in self.spatial_map.values_mut() {
            let at = to_glam_vec3(entry.position);
            entry.motion.step(at, dt as f32);
            if entry.handles.is_empty() || entry.culled {
                continue;
            }
            let shift =
                crate::doppler::ratio(entry.doppler, at, entry.motion.velocity(), ear, ear_v);
            if (shift - entry.shift).abs() < SHIFT_STEP {
                continue;
            }
            let rate = kira::PlaybackRate(entry.last_pitch * shift);
            for handle in voices(&mut entry.handles, &mut entry.send) {
                handle.set_playback_rate(rate, FRAME_TWEEN);
            }
            entry.shift = shift;
        }
    }

    /// Forget how every source moved: across a camera cut (#2075).
    pub fn reset_motion(&mut self) {
        for entry in self.spatial_map.values_mut() {
            entry.motion.reset();
        }
    }

    /// Steer placed sources' panned voices to the listener: each one's
    /// volume and pan from its distance and side, as kira's spatial track
    /// would work them out per sample (#138, [`crate::pan`]). Call after
    /// [`update_parameters`](Self::update_parameters) and
    /// [`cull_inaudible`](Self::cull_inaudible).
    pub fn pan_sources(&mut self, ears: &Ears) {
        for entry in self.spatial_map.values_mut() {
            if entry.track.is_some() || entry.culled || entry.handles.is_empty() {
                continue;
            }
            let (gain, pan) =
                volume_and_pan(ears.gains(to_glam_vec3(entry.position), &entry.falloff));
            let amplitude = entry.last_volume as f32 * gain;
            if (amplitude - entry.sent.0).abs() < PAN_EPSILON
                && (pan - entry.sent.1).abs() < PAN_EPSILON
            {
                continue;
            }
            for handle in &mut entry.handles {
                handle.set_volume(amplitude_to_db(amplitude as f64), FRAME_TWEEN);
                handle.set_panning(kira::Panning(pan), FRAME_TWEEN);
            }
            entry.sent = (amplitude, pan);
        }
    }

    /// Steer each source's send to what it should play at now (#2102): its
    /// volume, a placed one's falloff at half the decibels, under the buses
    /// its sound goes through and its send doesn't, as a script's send is
    /// steered ([`AudioEngine::steer_sends`]). A culled source's send is
    /// paused with it. Call once a frame, after
    /// [`pan_sources`](Self::pan_sources).
    pub fn steer_sends(&mut self, engine: &AudioEngine) {
        let now = engine.now();
        for e in self.spatial_map.values_mut() {
            let Some(send) = e.send.as_mut().filter(|_| !e.culled) else {
                continue;
            };
            let off = engine.send_falloff(e.position, &e.falloff);
            engine.steer_send(send, e.last_volume * off, e.sounding.bus, now);
        }
        for e in self.non_spatial_map.values_mut() {
            let Some(send) = e.send.as_mut().filter(|_| !e.culled) else {
                continue;
            };
            engine.steer_send(send, e.last_volume, e.sounding.bus, now);
        }
    }

    /// Pause looping sources nobody can hear, and resume them when someone
    /// can (#138): a spatial loop past its `max_distance` from `listener`,
    /// and any loop at volume 0 (Float starts its songs, weather beds and
    /// wash loops that way and only ever fades them). kira skips a paused
    /// sound's resampling, and a paused track's sounds and spatialisation.
    /// Call after [`update_positions`](Self::update_positions) and
    /// [`update_parameters`](Self::update_parameters).
    pub fn cull_inaudible(&mut self, listener: Option<Vec3>) {
        for entry in self.spatial_map.values_mut() {
            if !entry.looping || entry.handles.is_empty() {
                continue;
            }
            let reach = if entry.culled {
                RESUME_REACH
            } else {
                CULL_REACH
            };
            let far =
                listener.is_some_and(|l| (l - entry.position).length() > entry.falloff.max * reach);
            let cull = !self.old_mix && (far || entry.last_volume <= SILENT_VOLUME);
            if cull != entry.culled {
                for handle in voices(&mut entry.handles, &mut entry.send) {
                    if cull {
                        handle.pause(CULL_TWEEN);
                    } else {
                        handle.resume(CULL_TWEEN);
                    }
                }
                entry.culled = cull;
            }
        }
        for entry in self.non_spatial_map.values_mut() {
            if !entry.looping || entry.handles.is_empty() {
                continue;
            }
            let cull = !self.old_mix && entry.last_volume <= SILENT_VOLUME;
            if cull != entry.culled {
                for handle in voices(&mut entry.handles, &mut entry.send) {
                    if cull {
                        handle.pause(CULL_TWEEN);
                    } else {
                        handle.resume(CULL_TWEEN);
                    }
                }
                entry.culled = cull;
            }
        }
    }

    /// Add the `audio_source`s' share to `counts`, which
    /// [`AudioEngine::mix_counts`] filled: the voices on their own spatial
    /// tracks (`?mix=old`), which a bus doesn't count as its sounds, and
    /// which voices are paused. A `remote` mixer (the browser's worklet)
    /// reports only watched voices, so there every voice held here is counted.
    pub fn add_mix_counts(&self, counts: &mut crate::engine::MixCounts, remote: bool) {
        for entry in self.spatial_map.values() {
            if remote || entry.track.is_some() {
                counts.voices += entry.handles.len();
            }
            // A send is a voice on a bus, which the engine doesn't hold
            counts.voices += usize::from(entry.send.is_some());
            if remote {
                counts.tracks += usize::from(entry.track.is_some());
            }
            if entry.culled {
                counts.paused_voices += entry.handles.len();
            }
        }
        for entry in self.non_spatial_map.values() {
            if remote {
                counts.voices += entry.handles.len();
            }
            counts.voices += usize::from(entry.send.is_some());
            if entry.culled {
                counts.paused_voices += entry.handles.len();
            }
        }
    }

    /// How many sources are paused because nobody can hear them (#138).
    pub fn culled_count(&self) -> usize {
        self.spatial_map.values().filter(|e| e.culled).count()
            + self.non_spatial_map.values().filter(|e| e.culled).count()
    }

    /// Read audio_source pitch/volume from ECS and push changes to Kira sound
    /// handles. A panned source's volume goes out with its pan, from
    /// [`pan_sources`](Self::pan_sources).
    pub fn update_parameters(&mut self, world: &FlintWorld) {
        // Update spatial entries
        for (entity_id, entry) in &mut self.spatial_map {
            let (volume, pitch, rolloff) = read_audio_params(world, *entity_id);
            // Read live as volume is (#2069); `pan_sources` sends it. A
            // kira spatial track (`?mix=old`) keeps the curve it was made with.
            entry.falloff.rolloff = rolloff;
            // A Doppler factor a script sets takes from the next frame (#2075)
            if let Some(d) = world
                .view(*entity_id, comp::AUDIO_SOURCE)
                .opt_f64("doppler")
            {
                entry.doppler = crate::doppler::factor(d);
            }

            let vol_changed = entry.track.is_some() && (volume - entry.last_volume).abs() > 0.001;
            let pitch_changed = (pitch - entry.last_pitch).abs() > 0.001;

            if vol_changed {
                for handle in &mut entry.handles {
                    handle.set_volume(amplitude_to_db(volume), PARAM_TWEEN);
                }
            }
            if pitch_changed {
                // Heard times its Doppler shift (#2075)
                let rate = kira::PlaybackRate(pitch * entry.shift);
                for handle in voices(&mut entry.handles, &mut entry.send) {
                    handle.set_playback_rate(rate, PARAM_TWEEN);
                }
            }
            entry.last_volume = volume;
            entry.last_pitch = pitch;
        }

        // Update non-spatial entries
        for (entity_id, entry) in &mut self.non_spatial_map {
            let (volume, pitch, _) = read_audio_params(world, *entity_id);

            let vol_changed = (volume - entry.last_volume).abs() > 0.001;
            let pitch_changed = (pitch - entry.last_pitch).abs() > 0.001;

            if vol_changed || pitch_changed {
                if vol_changed {
                    for handle in &mut entry.handles {
                        handle.set_volume(amplitude_to_db(volume), PARAM_TWEEN);
                    }
                }
                if pitch_changed {
                    for handle in voices(&mut entry.handles, &mut entry.send) {
                        handle.set_playback_rate(kira::PlaybackRate(pitch), PARAM_TWEEN);
                    }
                }
                entry.last_volume = volume;
                entry.last_pitch = pitch;
            }
        }
    }

    /// Read where each source's sound is (#658): once a frame, before
    /// anything asks [`position`](Self::position). Reads only, so call it
    /// whether or not the game is paused: a loop plays on under a pause
    /// menu, and its clock has to keep up with it.
    pub fn sample_positions(&mut self, engine: &AudioEngine) {
        let now = engine.clock_now();
        self.positions.clear();
        let entries = self
            .spatial_map
            .iter_mut()
            // Played at its pitch times its Doppler shift (#2075)
            .map(|(id, e)| (*id, &e.handles, &mut e.clock, e.last_pitch * e.shift))
            .chain(
                self.non_spatial_map
                    .iter_mut()
                    .map(|(id, e)| (*id, &e.handles, &mut e.clock, e.last_pitch)),
            );
        for (id, handles, clock, pitch) in entries {
            let Some((position, playback, at)) = handles.first().and_then(|h| h.observe()) else {
                continue;
            };
            if playback == state::STOPPED {
                continue;
            }
            // kira's handle reads 0 until its first callback has mixed it:
            // that sound hasn't started yet. (The worklet reports a voice
            // only once it has.)
            if at.is_none() && !clock.started() && position == 0.0 {
                continue;
            }
            let Some(at) = at.or(now) else { continue };
            clock.observe(
                Observation {
                    position,
                    moving: state::moving(playback),
                    at,
                },
                pitch,
            );
            if let Some(p) = clock.position(now.unwrap_or(at)) {
                self.positions.insert(id, p);
            }
        }
    }

    /// Once a frame, after [`AudioEngine::update_levels`]: take what the
    /// mixer measured of each source's sound since the last call (#2101);
    /// a source that isn't sounding (culled, stopped, played out) is
    /// silence.
    pub fn update_levels(&mut self, now: Instant) {
        let entries = self
            .spatial_map
            .values_mut()
            .map(|e| (&e.handles, &mut e.level, e.sounding, e.culled))
            .chain(
                self.non_spatial_map
                    .values_mut()
                    .map(|e| (&e.handles, &mut e.level, e.sounding, e.culled)),
            );
        for (handles, level, sounding, culled) in entries {
            let taken = handles.first().and_then(|h| h.take_level());
            if !sounding.now(handles, culled, now) {
                *level = Level::SILENCE;
            } else if let Some(l) = taken {
                *level = l;
            }
        }
    }

    /// The entities whose `audio_source` has a sound started (#2101), in id
    /// order.
    pub fn started(&self) -> Vec<EntityId> {
        let mut ids: Vec<EntityId> = self
            .spatial_map
            .iter()
            .filter(|(_, e)| !e.handles.is_empty())
            .map(|(id, _)| *id)
            .chain(
                self.non_spatial_map
                    .iter()
                    .filter(|(_, e)| !e.handles.is_empty())
                    .map(|(id, _)| *id),
            )
            .collect();
        ids.sort();
        ids
    }

    /// What a script reads back of `entity`'s `audio_source` (#2101), as of
    /// the last [`update_levels`](Self::update_levels) and
    /// [`sample_positions`](Self::sample_positions): the mixer's level of
    /// its sound, its level at the source, its volume and pitch as set, the
    /// rate it is heard at (its Doppler shift in it) and where it is. `None`
    /// for an entity with no sound started.
    pub fn reading(&self, entity: EntityId, engine: &AudioEngine) -> Option<Reading> {
        let now = engine.now();
        let (file, handles, level, volume, pitch, shift, looping, sounding, culled) = match (
            self.spatial_map.get(&entity),
            self.non_spatial_map.get(&entity),
        ) {
            (Some(e), _) => (
                &e.file,
                &e.handles,
                e.level,
                e.last_volume,
                e.last_pitch,
                e.shift,
                e.looping,
                e.sounding,
                e.culled,
            ),
            (None, Some(e)) => (
                &e.file,
                &e.handles,
                e.level,
                e.last_volume,
                e.last_pitch,
                1.0,
                e.looping,
                e.sounding,
                e.culled,
            ),
            (None, None) => return None,
        };
        if handles.is_empty() {
            return None;
        }
        let heard_pitch = pitch * shift;
        let position = self.position(entity);
        let source = if sounding.now(handles, culled, now) {
            engine.source_level(file, position, heard_pitch, looping, volume)
        } else {
            Level::SILENCE
        };
        Some(Reading {
            level,
            source,
            volume,
            pitch,
            heard_pitch,
            position,
        })
    }

    /// Seconds into the sound `entity`'s `audio_source` is playing (wrapped,
    /// for a loop), as of the last [`sample_positions`](Self::sample_positions);
    /// `None` until that sound has started (on the web, until the late
    /// bundle's sound has arrived and been mixed), and once it has ended.
    pub fn position(&self, entity: EntityId) -> Option<f64> {
        self.positions.get(&entity).copied()
    }

    /// The bus of every source sounding now (#1218): started, not paused
    /// for being out of earshot or at volume 0, not played out. A bus
    /// appears once a source. [`AudioEngine::update_ducks`] takes them
    /// beside the sounds it holds itself. `now` on the engine's clock
    /// ([`AudioEngine::sound_now`]).
    pub fn sounding_buses(&self, now: Instant) -> Vec<Bus> {
        self.spatial_map
            .values()
            .filter(|e| e.sounding.now(&e.handles, e.culled, now))
            .map(|e| e.sounding.bus)
            .chain(
                self.non_spatial_map
                    .values()
                    .filter(|e| e.sounding.now(&e.handles, e.culled, now))
                    .map(|e| e.sounding.bus),
            )
            .collect()
    }

    /// How many sources are sounding now, by the rule of
    /// [`sounding_buses`](Self::sounding_buses) (#2070).
    pub fn sounding_count(&self, now: Instant) -> usize {
        self.spatial_map
            .values()
            .filter(|e| e.sounding.now(&e.handles, e.culled, now))
            .count()
            + self
                .non_spatial_map
                .values()
                .filter(|e| e.sounding.now(&e.handles, e.culled, now))
                .count()
    }

    /// Every source playing now (#2076), by entity: started and not played
    /// out, the culled ones said so.
    pub fn playing(&self, engine: &AudioEngine) -> Vec<Playing> {
        let now = engine.now();
        let heard = |s: &Sounding, handles: &[SoundHandle], culled: bool| {
            !handles.is_empty() && (culled || s.now(handles, culled, now))
        };
        let placed = self
            .spatial_map
            .iter()
            .filter(|(_, e)| heard(&e.sounding, &e.handles, e.culled))
            .map(|(id, e)| Playing {
                sound: e.file.clone(),
                bus: e.sounding.bus,
                volume: e.last_volume,
                pitch: e.last_pitch,
                placed: Some(engine.placed(e.position, e.falloff)),
                asker: Asker::Source,
                entity: Some(*id),
                looping: e.looping,
                culled: e.culled,
            });
        let flat = self
            .non_spatial_map
            .iter()
            .filter(|(_, e)| heard(&e.sounding, &e.handles, e.culled))
            .map(|(id, e)| Playing {
                sound: e.file.clone(),
                bus: e.sounding.bus,
                volume: e.last_volume,
                pitch: e.last_pitch,
                placed: None,
                asker: Asker::Source,
                entity: Some(*id),
                looping: e.looping,
                culled: e.culled,
            });
        let mut playing: Vec<Playing> = placed.chain(flat).collect();
        playing.sort_by_key(|p| p.entity);
        playing
    }

    /// The sound of each autoplay source still waiting for it.
    pub fn waiting_for(&self) -> impl Iterator<Item = &str> {
        self.waiting.values().map(String::as_str)
    }

    /// Whether `entity`'s sound is paused because nobody can hear it.
    pub fn is_culled(&self, entity: EntityId) -> bool {
        self.spatial_map.get(&entity).is_some_and(|e| e.culled)
            || self.non_spatial_map.get(&entity).is_some_and(|e| e.culled)
    }

    /// Every source [`position`](Self::position) knows.
    pub fn positions(&self) -> &HashMap<EntityId, f64> {
        &self.positions
    }

    /// Check if an entity has been synced
    pub fn is_synced(&self, entity_id: EntityId) -> bool {
        self.synced_entities.contains(&entity_id)
    }

    /// Number of placed (spatial) sources synced
    pub fn spatial_track_count(&self) -> usize {
        self.spatial_map.len()
    }
}

/// Read volume, pitch and rolloff from an entity's audio_source component
fn read_audio_params(world: &FlintWorld, entity_id: EntityId) -> (f64, f64, f32) {
    let source = world.view(entity_id, comp::AUDIO_SOURCE);
    (
        source.f64("volume", 1.0),
        source.f64("pitch", 1.0),
        source.f32("rolloff", DEFAULT_ROLLOFF),
    )
}

/// Convert Flint Vec3 to glam Vec3
fn to_glam_vec3(v: Vec3) -> glam::Vec3 {
    glam::Vec3::new(v.x, v.y, v.z)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_audio_sync_discovers_entities() {
        let mut world = FlintWorld::new();
        let id = world.spawn("fireplace").unwrap();

        // Add transform
        let transform = toml::Value::Table({
            let mut t = toml::map::Map::new();
            t.insert(
                "position".into(),
                toml::Value::Array(vec![
                    toml::Value::Float(-5.0),
                    toml::Value::Float(1.0),
                    toml::Value::Float(-3.0),
                ]),
            );
            t
        });
        world.set_component(id, "transform", transform).unwrap();

        // Add audio_source
        let audio = toml::Value::Table({
            let mut t = toml::map::Map::new();
            t.insert(
                "file".into(),
                toml::Value::String("fire_crackle.ogg".into()),
            );
            t.insert("spatial".into(), toml::Value::Boolean(true));
            t.insert("loop".into(), toml::Value::Boolean(true));
            t.insert("volume".into(), toml::Value::Float(0.8));
            t
        });
        world.set_component(id, "audio_source", audio).unwrap();

        let sync = AudioSync::new();
        // Without an engine, we can't sync, but we can verify the sync tracks state
        assert!(!sync.is_synced(id));
        assert_eq!(sync.spatial_track_count(), 0);
    }

    #[test]
    fn test_audio_sync_skips_entities_without_audio() {
        let mut world = FlintWorld::new();
        let id = world.spawn("wall").unwrap();

        let transform = toml::Value::Table({
            let mut t = toml::map::Map::new();
            t.insert(
                "position".into(),
                toml::Value::Array(vec![
                    toml::Value::Float(0.0),
                    toml::Value::Float(0.0),
                    toml::Value::Float(0.0),
                ]),
            );
            t
        });
        world.set_component(id, "transform", transform).unwrap();

        let mut sync = AudioSync::new();
        let mut engine = AudioEngine::new();
        sync.sync_new_sources(&world, &mut engine);

        // Entity without audio_source should not be synced
        assert!(!sync.is_synced(id));
    }

    /// A world with a far spatial loop, a near one at volume 0, a near
    /// audible one and a silent non-spatial bed, synced on a real device.
    /// `None` where there's no audio device (CI). `old` mixes as before #138.
    fn culling_scene(old: bool) -> Option<(FlintWorld, AudioSync, AudioEngine, [EntityId; 4])> {
        let mut engine = AudioEngine::new();
        if !engine.is_available() {
            eprintln!("no audio device: culling test skipped");
            return None;
        }
        let tone: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.05).sin() * 0.1).collect();
        engine
            .load_sound_from_samples("hum", 44_100, &[&tone])
            .ok()?;
        engine.create_listener(Vec3::new(0.0, 0.0, 0.0)).ok()?;

        let mut world = FlintWorld::new();
        let mut spawn = |name: &str, at: [f32; 3], volume: f64, spatial: bool| {
            let id = world.spawn(name).unwrap();
            let position = at.iter().map(|&v| toml::Value::Float(v as f64)).collect();
            world
                .set_field(id, "transform", "position", toml::Value::Array(position))
                .unwrap();
            for (field, value) in [
                ("file", toml::Value::String("hum".into())),
                ("loop", toml::Value::Boolean(true)),
                ("spatial", toml::Value::Boolean(spatial)),
                ("volume", toml::Value::Float(volume)),
                ("max_distance", toml::Value::Float(12.0)),
            ] {
                world.set_field(id, "audio_source", field, value).unwrap();
            }
            id
        };
        let far = spawn("far", [40.0, 0.0, 0.0], 0.8, true);
        let quiet = spawn("quiet", [2.0, 0.0, 0.0], 0.0, true);
        let near = spawn("near", [3.0, 0.0, 0.0], 0.8, true);
        let bed = spawn("bed", [0.0, 0.0, 0.0], 0.0, false);
        let mut sync = AudioSync::new();
        engine.set_old_mix(old);
        sync.set_old_mix(old);
        sync.sync_new_sources(&world, &mut engine);
        sync.update_positions(&world);
        Some((world, sync, engine, [far, quiet, near, bed]))
    }

    #[test]
    fn loops_nobody_can_hear_pause_and_come_back() {
        let Some((mut world, mut sync, engine, [far, quiet, near, _bed])) = culling_scene(false)
        else {
            return;
        };
        let culled = |s: &AudioSync, id| {
            s.spatial_map
                .get(&id)
                .map(|e| e.culled)
                .or_else(|| s.non_spatial_map.get(&id).map(|e| e.culled))
                .unwrap()
        };
        sync.cull_inaudible(engine.listener_position());
        // Out of earshot, at volume 0 and the silent bed pause; the one you
        // can hear plays on.
        assert!(culled(&sync, far) && culled(&sync, quiet) && !culled(&sync, near));
        assert_eq!(sync.culled_count(), 3);
        let mut counts = engine.mix_counts().unwrap();
        sync.add_mix_counts(&mut counts, false);
        // Placed sources are panned voices now, not tracks.
        assert_eq!((counts.tracks, counts.paused_tracks), (0, 0));
        assert_eq!((counts.voices, counts.paused_voices), (4, 3));

        // The near one, 3 m to the listener's right, is steered right.
        sync.pan_sources(&engine.ears());
        let (amplitude, pan) = sync.spatial_map[&near].sent;
        assert!(amplitude > 0.3 && pan > 0.5, "{amplitude} {pan}");

        // Fading the quiet one up brings it back...
        world
            .set_field(quiet, "audio_source", "volume", toml::Value::Float(0.4))
            .unwrap();
        sync.update_parameters(&world);
        sync.cull_inaudible(engine.listener_position());
        assert!(!culled(&sync, quiet));

        // ...and the far one resumes only once well inside reach, not at
        // the edge it was culled past.
        let listener = |x: f32| Some(Vec3::new(x, 0.0, 0.0));
        sync.cull_inaudible(listener(40.0 - 12.0 * 1.08));
        assert!(
            culled(&sync, far),
            "between resume and cull reach: stays paused"
        );
        sync.cull_inaudible(listener(40.0 - 12.0));
        assert!(!culled(&sync, far));
        sync.cull_inaudible(listener(40.0 - 12.0 * 1.08));
        assert!(
            !culled(&sync, far),
            "and stays playing until past cull reach"
        );
        sync.cull_inaudible(listener(40.0 - 12.0 * 1.2));
        assert!(culled(&sync, far));
    }

    #[test]
    fn the_old_mix_puts_placed_sources_on_tracks_and_pauses_nothing() {
        let Some((_world, mut sync, engine, _)) = culling_scene(true) else {
            return;
        };
        sync.cull_inaudible(engine.listener_position());
        assert_eq!(sync.culled_count(), 0);
        let mut counts = engine.mix_counts().unwrap();
        sync.add_mix_counts(&mut counts, false);
        assert_eq!(
            (counts.tracks, counts.voices, counts.paused_voices),
            (3, 4, 0)
        );
    }

    /// The web's path end to end (#658): a looping `audio_source` whose
    /// sound arrives late, mixed by the worklet's own mixer, which reports
    /// back through the link with the audio time of each report.
    #[test]
    fn a_remote_source_reports_its_place_only_once_its_late_sound_is_mixed() {
        use crate::remote::Link;
        use flint_audio_worklet::Mixer;
        use std::sync::{Arc, Mutex};

        const RATE: u32 = 48_000;
        let audio_time = Arc::new(Mutex::new(0.0f64));
        let link = Link::default();
        {
            let t = audio_time.clone();
            link.set_clock(Box::new(move || [*t.lock().unwrap(), 0.04]));
        }
        let mut engine = AudioEngine::silent();
        engine.start_remote(link.clone());
        engine.create_listener(Vec3::new(0.0, 0.0, 0.0)).unwrap();
        let mut mixer = Mixer::new(RATE).unwrap();
        let mut rendered = 0usize;
        // A frame: what the page posted reaches the processor, which
        // renders 1024 frames in quanta and reports at the end of them.
        let frame = |mixer: &mut Mixer, rendered: &mut usize| {
            let out = link.take();
            for l in &out.loads {
                mixer.load_sound(l.id, l.sample_rate, l.channels, &l.samples);
            }
            mixer.apply(&out.batch);
            for _ in 0..8 {
                mixer.render(128);
            }
            *rendered += 1024;
            // kira's position is where its last 128-frame chunk began, so a
            // report is stamped with that quantum's start, as the processor
            // stamps it with `currentTime`.
            let at = (*rendered - 128) as f64 / RATE as f64;
            link.receive_report(at, mixer.report());
            *audio_time.lock().unwrap() = *rendered as f64 / RATE as f64;
        };

        let mut world = FlintWorld::new();
        let id = world.spawn("click_track").unwrap();
        for (field, value) in [
            ("file", toml::Value::String("click".into())),
            ("loop", toml::Value::Boolean(true)),
            ("spatial", toml::Value::Boolean(false)),
        ] {
            world.set_field(id, "audio_source", field, value).unwrap();
        }
        let mut sync = AudioSync::new();
        // The sound isn't in yet: the source waits, and has no place.
        for _ in 0..5 {
            sync.sync_new_sources(&world, &mut engine);
            frame(&mut mixer, &mut rendered);
            sync.sample_positions(&engine);
            assert_eq!(sync.position(id), None);
        }
        // The late bundle lands: a 0.5 s loop.
        let click = vec![0.1f32; 24_000];
        engine
            .load_sound_from_samples("click", RATE, &[&click])
            .unwrap();
        sync.sync_new_sources(&world, &mut engine);
        sync.sample_positions(&engine);
        assert_eq!(sync.position(id), None, "not mixed yet");
        let started = rendered;
        for _ in 0..200 {
            frame(&mut mixer, &mut rendered);
            sync.sample_positions(&engine);
            let heard = (rendered - started) as f64 / RATE as f64;
            let p = sync.position(id).expect("reported once mixed");
            let off = (p - heard.rem_euclid(0.5) + 0.25).rem_euclid(0.5) - 0.25;
            assert!(off.abs() < 1e-3, "{p} vs {heard}");
        }
        assert_eq!(mixer.errors, 0);
        // Between reports the clock runs on at the sound's rate.
        *audio_time.lock().unwrap() += 0.01;
        sync.sample_positions(&engine);
        let heard = (rendered - started) as f64 / RATE as f64 + 0.01;
        let p = sync.position(id).unwrap();
        assert!(((p - heard.rem_euclid(0.5)).abs()) < 1e-3, "{p} vs {heard}");
        assert_eq!(engine.output_latency(), Some(0.04));
    }

    #[test]
    fn test_read_audio_params_defaults() {
        let world = FlintWorld::new();
        let (vol, pitch, rolloff) = read_audio_params(&world, EntityId::from_raw(1));
        assert_eq!(vol, 1.0);
        assert_eq!(pitch, 1.0);
        assert_eq!(rolloff, DEFAULT_ROLLOFF);
    }

    /// #685: an unknown bus was sfx in silence, and a wrong-typed volume 1.0.
    /// Both still are, and now say so, once, naming the entity. No device:
    /// the engine mixes "elsewhere" into a link nobody reads.
    #[test]
    fn an_unknown_bus_and_a_wrong_volume_are_reported_once() {
        let mut engine = AudioEngine::silent();
        engine.start_remote(crate::remote::Link::default());

        let mut world = FlintWorld::new();
        let spawn = |world: &mut FlintWorld, name: &str, text: &str| {
            let id = world.spawn(name).unwrap();
            let data: toml::Value = toml::from_str(text).unwrap();
            world.set_component(id, "audio_source", data).unwrap();
            id
        };
        // Neither sound is loaded, so both sources wait and are read again
        // on every pass, as a late bundle's are on the web
        spawn(
            &mut world,
            "radio",
            "file = \"hum\"\nbus = \"musik\"\nvolume = \"loud\"",
        );
        spawn(
            &mut world,
            "bell",
            "file = \"ding\"\nbus = \"music\"\nvolume = 1\nmax_distance = 40",
        );
        let mut sync = AudioSync::new();
        for _ in 0..5 {
            sync.sync_new_sources(&world, &mut engine);
        }

        let mut said: Vec<String> = world
            .read_reports()
            .snapshot()
            .iter()
            .map(|d| d.one_line())
            .collect();
        said.sort();
        assert_eq!(
            said,
            [
                "error[bad-enum-value] entity 'radio' audio_source.bus: \"musik\" is not a value \
                 of `bus` (did you mean `music`? allowed values: sfx, music; the default \"sfx\" \
                 is used)",
                "error[bad-type] entity 'radio' audio_source.volume: expected a number, got \
                 string \"loud\" (the default 1 is used)",
            ]
        );
    }
}

/// rolloff, play_audio and stop_audio through the worklet (#2069)
#[cfg(test)]
#[path = "sync_source_tests.rs"]
mod source_tests;
