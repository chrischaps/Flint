//! kira on this thread (#136, #730): the desktop's mix, and the browser's
//! when its worklet can't run.

use super::backend::{Held, MixerBackend, On, Unhosted, Voice};
use super::{tween_ms, AudioBackend, MixCounts, MixLevels};
use crate::bus::{Bus, Echo, Reverb};
use crate::bus_filter::{BusFilterBuilder, BusFilterHandle, OPEN};
use crate::bus_space::{BusEchoBuilder, BusEchoHandle, BusReverbBuilder, BusReverbHandle, Room};
use crate::clocked::ClockedMixer;
use crate::handle::{SoundHandle, SpatialTrack};
use crate::level::{Level, LevelCell, LevelMeterBuilder, Metered};
use crate::pan::Falloff;
use flint_core::{FlintError, Result};
use kira::backend::Backend;
use kira::sound::static_sound::StaticSoundData;
use kira::track::{SpatialTrackBuilder, SpatialTrackDistances, TrackBuilder, TrackHandle};
use kira::{AudioManager, Decibels, Easing};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use web_time::Instant;

/// A kira backend a [`Local`] mix can run on: [`AudioBackend`], which lends
/// its manager to content with its own clock (a music suite plays on it as
/// a [`ClockedMixer`], #1216), or (in tests) one that hands back the
/// renderer, so what the mixer here makes can be heard (#1218).
pub(crate) trait Hosts: Backend + Sized {
    fn lend(
        manager: &mut AudioManager<Self>,
    ) -> std::result::Result<&mut dyn ClockedMixer, Unhosted>;

    /// Render `secs` of game time, for a backend on the game clock
    /// ([`Stepped`](super::stepped::Stepped), #2070); a device runs itself.
    fn advance(manager: &mut AudioManager<Self>, secs: f64) {
        let _ = (manager, secs);
    }

    /// Take the levels sent so far ([`MixerBackend::settle`]): a backend on
    /// the game clock; a device runs itself.
    fn settle(manager: &mut AudioManager<Self>) {
        let _ = manager;
    }
}

impl Hosts for AudioBackend {
    fn lend(
        manager: &mut AudioManager<Self>,
    ) -> std::result::Result<&mut dyn ClockedMixer, Unhosted> {
        Ok(manager)
    }
}

/// kira, here: its manager, the master filter and the buses, by number.
pub(crate) struct Local<B: Hosts = AudioBackend> {
    manager: AudioManager<B>,
    filter: BusFilterHandle,
    /// The main track's level, after the master low-pass (#2068).
    main_level: Arc<LevelCell>,
    /// How many times kira has read what was sent (#2158).
    ticks: Arc<AtomicU64>,
    /// Every bus, by number (`None`: kira refused to make it, and what
    /// would play on it says so). The built-in two hang off the main track,
    /// and so does every other bus without a parent.
    buses: Vec<Option<BusTrack>>,
    /// The buses that hang off another bus, by number: kira counts those
    /// among the parent's sub-tracks, beside the spatial tracks.
    child_buses: Vec<usize>,
    listener: Option<kira::listener::ListenerHandle>,
    /// How far it has mixed, when it mixes on the game clock (#2070):
    /// `None` on a device, which keeps the wall clock.
    game_clock: Option<super::stepped::SteppedClock>,
}

impl<B: Hosts> Local<B> {
    /// Open kira on `B` with the main track's low-pass at `cutoff` and the
    /// two built-in buses; `None` with no device.
    pub(crate) fn open(mut settings: kira::AudioManagerSettings<B>, cutoff: f64) -> Option<Self>
    where
        B::Error: std::fmt::Display,
    {
        // A bus filter, as the worklet's master is (#2074): it glides in
        // pitch, and open it isn't run. The main track's meter comes after
        // it (#2068).
        let filter = settings
            .main_track_builder
            .add_effect(BusFilterBuilder { cutoff });
        let main_level = settings.main_track_builder.add_effect(LevelMeterBuilder);
        let ticks = Arc::new(AtomicU64::new(0));
        settings.main_track_builder.add_effect(Ticks(ticks.clone()));
        let mut manager = AudioManager::<B>::new(settings)
            .map_err(|e| tracing::warn!("No audio device available ({e}), running silent"))
            .ok()?;
        let buses = Bus::BUILT_IN
            .iter()
            .map(|name| {
                BusTrack::new(Decibels::IDENTITY, OPEN as f32, |t| {
                    manager.add_sub_track(t)
                })
                .map_err(|e| tracing::warn!("Failed to create the {name} bus: {e}"))
                .ok()
            })
            .collect();
        Some(Self {
            manager,
            filter,
            main_level,
            ticks,
            buses,
            child_buses: Vec::new(),
            listener: None,
            game_clock: None,
        })
    }

    /// It mixes on the game clock that `clock` reads (#2070).
    pub(crate) fn on_game_clock(mut self, clock: super::stepped::SteppedClock) -> Self {
        self.game_clock = Some(clock);
        self
    }

    fn bus(&mut self, bus: Bus) -> Result<&mut TrackHandle> {
        self.bus_track(bus).map(|b| &mut b.track)
    }

    fn bus_track(&mut self, bus: Bus) -> Result<&mut BusTrack> {
        self.buses
            .get_mut(bus.index())
            .and_then(Option::as_mut)
            .ok_or_else(|| FlintError::AudioError(format!("bus {} unavailable", bus.index())))
    }

    /// A cached sound with its volume, rate, panning and loop set.
    fn data(voice: &Voice<'_>) -> Result<StaticSoundData> {
        let mut data = voice
            .data
            .ok_or_else(|| FlintError::AudioError(format!("Sound not cached: {}", voice.name)))?
            .volume(voice.db)
            .playback_rate(kira::PlaybackRate(voice.rate))
            .panning(kira::Panning(voice.pan));
        if voice.looping {
            data = data.loop_region(..);
        }
        Ok(data)
    }
}

/// Counts the times kira reads what was sent (#2158): once a callback, as
/// it starts, when every track takes its commands.
struct Ticks(Arc<AtomicU64>);

impl kira::effect::EffectBuilder for Ticks {
    type Handle = ();
    fn build(self) -> (Box<dyn kira::effect::Effect>, ()) {
        (Box::new(self), ())
    }
}

impl kira::effect::Effect for Ticks {
    fn on_start_processing(&mut self) {
        self.0.fetch_add(1, Ordering::Release);
    }
    fn process(&mut self, _: &mut [kira::Frame], _: f64, _: &kira::info::Info) {}
}

/// A bus as kira holds it here: the track that measures it (#2068), where
/// it hangs off its parent, and under that its own track (its volume), with
/// its own low-pass (#1218), echo and reverb (#2077), which its sounds and
/// child buses go through in that order. As the worklet's. Dropped (a
/// scene's, #2078), its own track lasts until what plays on it has ended,
/// and kira keeps the meter track while it does.
struct BusTrack {
    /// Kept for as long as the bus: dropping it would take the bus away.
    _meter_track: TrackHandle,
    track: TrackHandle,
    filter: BusFilterHandle,
    echo: BusEchoHandle,
    reverb: BusReverbHandle,
    level: Arc<LevelCell>,
}

impl BusTrack {
    /// A bus at `db`, its low-pass at `lowpass` Hz and no echo or reverb,
    /// as the worklet's mixer makes one: its meter track on the track `add`
    /// makes, its own track under that.
    fn new<E: std::fmt::Display>(
        db: Decibels,
        lowpass: f32,
        add: impl FnOnce(TrackBuilder) -> std::result::Result<TrackHandle, E>,
    ) -> Result<Self> {
        let (meter, level) = crate::level::meter_track();
        let mut meter_track = add(meter).map_err(|e| FlintError::AudioError(e.to_string()))?;
        let mut builder = TrackBuilder::new()
            .volume(db)
            .persist_until_sounds_finish(true);
        let filter = builder.add_effect(BusFilterBuilder {
            cutoff: lowpass as f64,
        });
        let echo = builder.add_effect(BusEchoBuilder);
        let reverb = builder.add_effect(BusReverbBuilder);
        let track = meter_track
            .add_sub_track(builder)
            .map_err(|e| FlintError::AudioError(e.to_string()))?;
        Ok(Self {
            _meter_track: meter_track,
            track,
            filter,
            echo,
            reverb,
            level,
        })
    }
}

fn play_error(name: &str, e: impl std::fmt::Display) -> FlintError {
    FlintError::AudioError(format!("Failed to play '{name}': {e}"))
}

impl<B: Hosts> MixerBackend for Local<B> {
    fn name(&self) -> &'static str {
        if self.game_clock.is_some() {
            "game clock"
        } else {
            "main thread"
        }
    }
    fn is_available(&self) -> bool {
        true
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
    // Plays from the engine's own copies.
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

    fn add_bus(&mut self, bus: Bus, parent: Option<Bus>, db: Decibels, lowpass: f32) -> Result<()> {
        if bus.index() != self.buses.len() {
            return Err(FlintError::AudioError(format!(
                "bus {} made out of order",
                bus.index()
            )));
        }
        let failed = |e| FlintError::AudioError(format!("bus {}: {e}", bus.index()));
        let made = match parent {
            None => BusTrack::new(db, lowpass, |t| self.manager.add_sub_track(t)),
            Some(p) => {
                let parent = self.bus(p)?;
                let made = BusTrack::new(db, lowpass, |t| parent.add_sub_track(t));
                self.child_buses.push(bus.index());
                made
            }
        }
        .map_err(failed)?;
        self.buses.push(Some(made));
        Ok(())
    }

    fn drop_bus(&mut self, bus: Bus) {
        // Only ever the last, and never a built-in, so no number moves.
        if bus.index() + 1 == self.buses.len() && bus.index() >= Bus::BUILT_IN.len() {
            self.buses.pop();
            self.child_buses.retain(|&child| child != bus.index());
        }
    }

    fn set_bus_lowpass(&mut self, bus: Bus, hz: f32, tween_secs: f64) {
        if let Ok(b) = self.bus_track(bus) {
            b.filter
                .set_cutoff(hz as f64, tween_ms((tween_secs * 1000.0) as u64));
        }
    }

    fn set_bus_reverb(&mut self, bus: Bus, reverb: Reverb, tween_secs: f64) {
        if let Ok(b) = self.bus_track(bus) {
            let room = Room {
                feedback: reverb.feedback as f32,
                damping: reverb.damping as f32,
            };
            let tween = tween_ms((tween_secs * 1000.0) as u64);
            b.reverb.set(room, reverb.mix, tween);
        }
    }

    fn set_bus_echo(&mut self, bus: Bus, echo: Echo, tween_secs: f64) {
        if let Ok(b) = self.bus_track(bus) {
            let tween = tween_ms((tween_secs * 1000.0) as u64);
            b.echo.set(echo.time, echo.feedback as f32, echo.mix, tween);
        }
    }

    fn set_bus_volume(&mut self, bus: Bus, db: Decibels, tween_secs: f64) {
        if let Ok(handle) = self.bus(bus) {
            handle.set_volume(db, tween_ms((tween_secs * 1000.0) as u64));
        }
    }

    fn set_main_volume(&mut self, db: Decibels, tween_secs: f64) {
        self.manager
            .main_track()
            .set_volume(db, tween_ms((tween_secs * 1000.0) as u64));
    }

    fn set_filter_cutoff(&mut self, hz: f32, tween_secs: f64) {
        self.filter
            .set_cutoff(hz as f64, tween_ms((tween_secs * 1000.0) as u64));
    }

    fn mark(&self) -> u64 {
        self.ticks.load(Ordering::Acquire)
    }

    // Two reads after the mark: the first may have begun before it, with
    // some tracks' commands read already.
    fn taken(&self, mark: u64) -> bool {
        self.ticks.load(Ordering::Acquire) >= mark + 2
    }

    fn create_listener(&mut self, pos: glam::Vec3, orientation: glam::Quat) -> Result<()> {
        let handle = self
            .manager
            .add_listener(pos, orientation)
            .map_err(|e| FlintError::AudioError(format!("Failed to create listener: {e}")))?;
        self.listener = Some(handle);
        Ok(())
    }

    fn has_listener(&self) -> bool {
        self.listener.is_some()
    }

    fn move_listener(&mut self, pos: glam::Vec3, orientation: glam::Quat) {
        if let Some(listener) = &mut self.listener {
            listener.set_position(pos, tween_ms(0));
            listener.set_orientation(orientation, tween_ms(0));
        }
    }

    fn create_spatial_track(
        &mut self,
        pos: glam::Vec3,
        falloff: Falloff,
        bus: Bus,
    ) -> Result<SpatialTrack> {
        let listener_id = self
            .listener
            .as_ref()
            .ok_or_else(|| FlintError::AudioError("No listener created".into()))?
            .id();
        let builder = SpatialTrackBuilder::new()
            .distances(SpatialTrackDistances {
                min_distance: falloff.min,
                max_distance: falloff.max,
            })
            .attenuation_function(Some(Easing::OutPowf(falloff.rolloff.max(0.01) as f64)));
        let handle = self
            .bus(bus)?
            .add_spatial_sub_track(listener_id, pos, builder)
            .map_err(|e| FlintError::AudioError(format!("Failed to create spatial track: {e}")))?;
        Ok(SpatialTrack::Local(Box::new(handle)))
    }

    fn play(&mut self, voice: Voice<'_>, on: On<'_>) -> Result<SoundHandle> {
        let cell = LevelCell::new();
        let data = Metered {
            data: Self::data(&voice)?,
            cell: cell.clone(),
        };
        let handle = match on {
            On::Bus(bus) => self.bus(bus)?.play(data),
            On::Track(SpatialTrack::Local(track)) => track.play(data),
            On::Track(SpatialTrack::Remote(_)) => {
                return Err(FlintError::AudioError(
                    "the mix moved; this track is gone".into(),
                ))
            }
        }
        .map_err(|e| play_error(voice.name, e))?;
        Ok(SoundHandle::Local(handle, cell))
    }

    fn play_on_own_track(
        &mut self,
        voice: Voice<'_>,
        pos: glam::Vec3,
        falloff: Falloff,
        bus: Bus,
    ) -> Result<Option<(SoundHandle, SpatialTrack)>> {
        let mut track = self.create_spatial_track(pos, falloff, bus)?;
        let handle = self.play(voice, On::Track(&mut track))?;
        Ok(Some((handle, track)))
    }

    // A local handle says when it has stopped.
    fn play_ends(&self, _: &str, _: f64, _: bool, _: Instant) -> Option<Instant> {
        None
    }

    // Each one-shot's own track is the engine's to drop.
    fn clear_oneshots(&mut self) {}

    fn add_counts(&self, counts: &mut MixCounts, held: &Held) -> Option<()> {
        for bus in self.buses.iter().flatten() {
            counts.voices += bus.track.num_sounds();
            counts.tracks += bus.track.num_sub_tracks();
        }
        counts.tracks = counts.tracks.saturating_sub(self.child_buses.len());
        counts.voices += held.on_tracks;
        Some(())
    }

    fn clock_now(&self, epoch: Instant) -> Option<f64> {
        Some(
            self.game_clock()
                .unwrap_or_else(|| epoch.elapsed().as_secs_f64()),
        )
    }

    fn advance(&mut self, secs: f64) {
        B::advance(&mut self.manager, secs);
    }

    fn settle(&mut self) {
        B::settle(&mut self.manager);
    }

    fn game_clock(&self) -> Option<f64> {
        self.game_clock
            .as_ref()
            .map(super::stepped::SteppedClock::secs)
    }

    // What was mixed since the last read; a meter the device hasn't fed
    // since keeps its last level.
    fn read_levels(&mut self, levels: &mut MixLevels) {
        if let Some(l) = self.main_level.take() {
            levels.main = l;
        }
        levels.buses.resize(self.buses.len(), Level::SILENCE);
        for (i, bus) in self.buses.iter().enumerate() {
            if let Some(l) = bus.as_ref().and_then(|b| b.level.take()) {
                levels.buses[i] = l;
            }
        }
    }

    // A device's samples go to the speakers on its own clock: only a mix
    // on the game clock keeps them (#2067)
    fn keep_mix(&mut self) -> bool {
        self.game_clock.as_ref().map(|c| c.keep()).is_some()
    }

    fn take_mix(&mut self) -> Option<flint_core::sound::Mix> {
        self.game_clock.as_ref()?.take()
    }

    // kira's desktop stream doesn't say what its device adds.
    fn output_latency(&self) -> Option<f64> {
        None
    }

    fn host(&mut self) -> std::result::Result<&mut dyn ClockedMixer, Unhosted> {
        B::lend(&mut self.manager)
    }
}
