//! A scene's sound (#1619): the player's audio calls, each at the stage of
//! the frame where the player made it before the package was one. With no
//! sound opened (a capture, a test core) every hook does nothing, and a
//! script's sounds are dropped, as a silent run drops them: there is
//! nothing to play them on. (A capture refuses them by name before.)

use super::module::{
    BusReadout, BusTree, HeardSound, MainVolume, MixReadout, PlayingSound, SoundClock,
    SoundCommand, SoundFilter, SoundKind, SoundPlay, SoundReadout, SoundRef,
};
use super::{loading, system_of, system_of_mut, POLICY};
use crate::engine::{KeyedPlay, DEFAULT_DISTANCES, DEFAULT_ROLLOFF};
use crate::{AudioSystem, Buses, Moment, SceneBuses};
use flint_core::frame_notes::{self, NoteKind};
use flint_core::Vec3;
use flint_package::{ExitReport, ReportCtx, SceneCtx, Stage, StageCtx, Subsystem};
use flint_runtime::{Eye, PlayerView, RuntimeSystem};
use flint_script::context::ScriptCommand;
use flint_script::ScriptSystem;
use std::collections::HashSet;
use std::time::Duration;

/// Frame time given to decoding sounds while a late audio bundle settles in
/// (#124). A song is 85 to 190 ms of decoding in Chrome; at 2 ms a frame it
/// spreads over a second or two, and Float's 10 ms frames stay inside one
/// 16.7 ms vsync (at 4 ms they slipped to 33 ms now and then).
const DECODE_BUDGET: Duration = Duration::from_millis(2);

/// The game time a frame moves a mix on the game clock by (#2070): the
/// frame's step before `time_scale`, since a sound plays at its own rate
/// in slow motion and under a pause; nothing on the clock's first tick.
fn mix_step(clock: &flint_runtime::GameClock) -> f64 {
    if clock.time_scale > 0.0 {
        clock.delta_time / clock.time_scale
    } else if clock.delta_time == 0.0 && clock.raw_delta_time == 0.0 {
        0.0
    } else {
        clock.frame_step.unwrap_or(clock.raw_delta_time)
    }
}

/// The fade a loop a hot-reloaded script let go of stops over (#2080).
const LET_GO_FADE: Duration = Duration::from_millis(250);

/// The scene's sound: built for every scene.
pub struct AudioSubsystem {
    /// The scene's `[scene] preload_audio`, for a late bundle's sounds.
    preload: bool,
    /// The file source's generation the scene's sounds were loaded at: a
    /// late bundle (audio, #98) changes it.
    generation: u64,
    /// A script's master low-pass (`set_audio_lowpass`), the last asked
    /// since `Stage::Sync`, where it is set: once a frame, as the frame
    /// request it was until #1705.
    /// With its glide, seconds (#2074).
    lowpass: Option<(f32, f64)>,
    /// A script's `set_listener_to_camera(true)` (#2098): the listener goes
    /// where the frame is drawn from, every frame, a controller's eye or a
    /// script's camera. The scene's: the next one starts with the rule
    /// `follow_listener` keeps otherwise.
    listener_to_camera: bool,
}

/// Every scene's: its sounds load as it is built, before its scripts'
/// `on_init`, as the player loaded them.
pub(super) fn for_scene(ctx: &mut SceneCtx) -> Option<Box<dyn Subsystem>> {
    // Before the load, so a bundle landing meanwhile is loaded next frame
    let generation = flint_core::vfs::generation();
    // The player's `--music-volume` / `--sfx-volume` / `--mute`, once a
    // run, before any sound: each holds for the whole run, under whatever
    // the game sets (#2071), a scene's buses (#2078) included
    let flags = ctx.resources.remove::<super::VolumeArgs>();
    let own = scene_buses(ctx);
    let tree = match system_of_mut(ctx.resources) {
        Some(_) => None,
        // No sound to ask (a capture): what the files say, so a script
        // that draws its buses draws them there too
        None => Some(match &own {
            Some(own) => own.all.clone(),
            None => Buses::for_project(ctx.project).unwrap_or_default(),
        }),
    };
    if let Some(system) = system_of_mut(ctx.resources) {
        if let Some(flags) = flags {
            system
                .engine
                .set_run_scale(crate::Bus::MUSIC, flags.music_volume);
            system
                .engine
                .set_run_scale(crate::Bus::SFX, flags.sfx_volume);
            if flags.mute {
                system.engine.set_muted(true);
            }
        }
        // ...and over those the scene's own (#2078), before its sources and
        // its scripts' `on_init` name one
        system.engine.set_scene_buses(own.as_ref());
        ctx.script
            .set_module_state(BusTree::of(system.engine.buses()));
        let _note = frame_notes::begin(NoteKind::AudioLoad, String::new);
        loading::load_audio_from_world(
            ctx.world,
            system,
            ctx.project,
            ctx.scene_path,
            ctx.preload_audio,
            // In the browser the audio may already be here, and decoding it
            // all in one frame is the stall #124 removed: queue it. The
            // desktop decodes up front, as a load can afford.
            cfg!(target_arch = "wasm32"),
        );
        system
            .initialize(ctx.world)
            .unwrap_or_else(|e| tracing::warn!("Audio init failed: {:?}", e));
    }
    if let Some(tree) = tree {
        ctx.script.set_module_state(BusTree::of(&tree));
    }
    Some(Box::new(AudioSubsystem {
        preload: ctx.preload_audio,
        generation,
        lowpass: None,
        listener_to_camera: false,
    }))
}

/// The scene's `[audio.buses]` over its project's (#2078); `None` when it
/// declares none, or one that doesn't read, which is said: the scene plays
/// on the project's.
fn scene_buses(ctx: &SceneCtx) -> Option<SceneBuses> {
    if !ctx.tables.contains_key(crate::bus::MANIFEST_TABLE) {
        return None;
    }
    // A manifest that doesn't read was said when the host read it
    let project = Buses::for_project(ctx.project).unwrap_or_default();
    let file = flint_core::project::shown(std::path::Path::new(ctx.scene_path));
    project.with_scene(ctx.tables, &file).unwrap_or_else(|e| {
        tracing::error!(target: "load", "the scene's audio buses: {e}");
        None
    })
}

/// The mixer as the scripts read it this frame (#2068), refreshed in
/// place.
fn read_mix(system: &AudioSystem, r: &mut MixReadout) {
    let engine = &system.engine;
    // Each bus's count; the whole one is #2070's `SoundClock::sounding`.
    let (_, on) = engine.sounds_playing(system.sync.sounding_buses(engine.sound_now()));
    r.main = engine.main_level();
    r.buses.clear();
    for (bus, decl) in engine.buses().iter() {
        r.buses.insert(
            decl.name.clone(),
            BusReadout {
                level: engine.bus_level(bus),
                volume: engine.bus_volume(bus).unwrap_or(1.0),
                lowpass: engine.bus_lowpass(bus).unwrap_or(crate::bus::LOWPASS_OPEN),
                duck_db: engine.bus_duck_db(bus),
                playing: on.get(bus.index()).copied().unwrap_or(0),
            },
        );
    }
    r.listener = engine.listener_position();
    r.sounds.clear();
    for key in engine.playing_keys() {
        if let Some(read) = engine.keyed_reading(key) {
            r.sounds.insert(key, SoundReadout::from(read));
        }
    }
    // Sources and triggers by entity (#2101); a source's own sound wins
    // over a trigger's on the same entity
    r.entities.clear();
    for id in engine.sounding_triggers() {
        if let Some(read) = engine.trigger_reading(id) {
            r.entities.insert(id, SoundReadout::from(read));
        }
    }
    for id in system.sync.started() {
        if let Some(read) = system.sync.reading(id, engine) {
            r.entities.insert(id, SoundReadout::from(read));
        }
    }
}

/// The sounds sources and triggers play, as `playing_sounds(#{ kind })`
/// lists them (#2101).
fn heard_sounds(system: &AudioSystem, world: &flint_ecs::FlintWorld, heard: &mut Vec<HeardSound>) {
    use crate::engine::account::Asker;
    use flint_core::components::{AUDIO_SOURCE, AUDIO_TRIGGER};
    let buses = system.engine.buses();
    heard.clear();
    heard.extend(system.playing().into_iter().filter_map(|p| {
        let (kind, component) = match p.asker {
            Asker::Source => (SoundKind::Source, AUDIO_SOURCE),
            Asker::Trigger => (SoundKind::Trigger, AUDIO_TRIGGER),
            _ => return None,
        };
        let entity = p.entity?;
        // Its component's group (#2102), as a group stop reads it
        let group = world
            .view(entity, component)
            .raw("group")
            .and_then(|g| g.as_str())
            .map(str::to_string);
        Some(HeardSound {
            kind,
            entity,
            group,
            bus: buses
                .decl(p.bus)
                .map_or_else(|| "sfx".to_string(), |d| d.name.clone()),
            name: p.sound,
            looping: p.looping,
            placed: p.placed.is_some(),
            culled: p.culled,
        })
    }));
}

/// A script's sound as the engine plays it, on the bus it names: any the
/// game declares (#730); an unknown one is warned about once and plays on
/// sfx.
fn keyed(system: &mut AudioSystem, play: &SoundPlay) -> KeyedPlay {
    KeyedPlay {
        volume: play.volume,
        pitch: play.pitch,
        looping: play.looping,
        bus: system.engine.bus_or_sfx(&play.bus),
        send: match play.send.as_str() {
            "" => None,
            bus => system.engine.send_to(bus, play.send_volume),
        },
        max_same: None,
    }
}

/// The bus a script's sound plays on, by name: the one it asked for, or
/// `sfx` for a name that is no bus (where the engine plays it).
fn bus_name(system: &AudioSystem, play: &SoundPlay) -> String {
    match system.engine.bus(&play.bus) {
        Some(_) => play.bus.clone(),
        None => "sfx".into(),
    }
}

/// Start a script's sound and enter it in the account (#2080). With a
/// mixer, `start` plays it and the engine says from then on whether it
/// plays. In a run silent on purpose (a playtest) nothing plays: the
/// account keeps it as the mixer would, a loop until it is stopped and a
/// one-shot for its sound's length, so a test can see it. Silent for want
/// of a device (the web before Begin) a sound is dropped, as it always was.
fn start_script_sound(
    system: &mut AudioSystem,
    sound: PlayingSound,
    play: &SoundPlay,
    now: f64,
    function: &str,
    start: impl FnOnce(&mut AudioSystem) -> flint_core::Result<()>,
) {
    let pitch = play.pitch.abs().max(1e-3);
    if system.engine.is_available() {
        match start(system) {
            Ok(()) => system.scripts.add(sound, now, pitch, None),
            Err(e) => tracing::warn!(target: "script", "{function} error: {:?}", e),
        }
    } else {
        // Counted for the sound report, a wrong name or bus found out
        // quietly (#714, #2076)
        system.engine.play_unheard(&sound.name, &play.bus);
        if system.is_meant_silent() {
            if let Some(secs) = system.engine.length_at(&sound.name, pitch) {
                let ends = (!play.looping).then_some(now + secs);
                system.scripts.add(sound, now, pitch, ends);
            }
        }
    }
}

/// Stop every script sound `filter` matches, fading over `fade`. A filter
/// that names a group reaches the scene's sounds in it too (#2102): each
/// `audio_source` whose `group` it is (stopped until `play_audio`) and what
/// a trigger of that `group` is playing. Without a group, a filter means
/// the scripts' sounds alone, as it always did.
fn stop_matching(
    system: &mut AudioSystem,
    world: &flint_ecs::FlintWorld,
    filter: &SoundFilter,
    fade: Duration,
) {
    for handle in system.scripts.take_matching(filter) {
        system.engine.stop_keyed(handle, fade);
    }
    if filter.group.is_none() {
        return;
    }
    for id in grouped_sources(system, world, filter) {
        system.sync.stop(id, fade);
    }
    let bus_name = |system: &AudioSystem, bus| {
        let decl = system.engine.buses().decl(bus);
        decl.map_or_else(|| "sfx".to_string(), |d| d.name.clone())
    };
    let names: Vec<String> = system
        .trigger_sounds()
        .iter()
        .map(|t| bus_name(system, t.bus))
        .collect();
    let hit: HashSet<u64> = system
        .trigger_sounds()
        .iter()
        .zip(&names)
        .filter(|(t, bus)| {
            filter.matches(&PlayingSound {
                handle: t.key,
                name: t.sound.clone(),
                bus: (*bus).clone(),
                group: Some(t.group.clone()),
                looping: false,
                placed: t.placed,
                seconds: 0.0,
                owner: t.entity,
            })
        })
        .map(|(t, _)| t.key)
        .collect();
    system.stop_trigger_sounds(|t| hit.contains(&t.key), fade);
}

/// The `audio_source`s `filter` (one naming a group) matches: its `group`,
/// its `file` as the name, its bus (`sfx` for one that is no bus), `loop`
/// and `spatial` as placed.
fn grouped_sources(
    system: &AudioSystem,
    world: &flint_ecs::FlintWorld,
    filter: &SoundFilter,
) -> Vec<flint_core::EntityId> {
    let engine = &system.engine;
    let source = flint_core::components::AUDIO_SOURCE;
    world
        .entities_with_component(source)
        .iter()
        .copied()
        .filter(|&id| {
            let view = world.view(id, source);
            let Some(group) = view.raw("group").and_then(|g| g.as_str()) else {
                return false;
            };
            let bus = view.raw("bus").and_then(|b| b.as_str()).unwrap_or("sfx");
            let file = view.raw("file").and_then(|f| f.as_str()).unwrap_or("");
            let flag =
                |key: &str, default| view.raw(key).and_then(|v| v.as_bool()).unwrap_or(default);
            filter.matches(&PlayingSound {
                handle: 0,
                name: file.to_string(),
                bus: engine.bus(bus).map_or("sfx", |_| bus).to_string(),
                group: Some(group.to_string()),
                looping: flag("loop", false),
                placed: flag("spatial", true),
                seconds: 0.0,
                owner: id,
            })
        })
        .collect()
}

/// Settle the account as the frame begins: what ended is gone, and a
/// script hot-reloaded since the last frame loses the loops it let go of
/// (#2080). A reload keeps a script's top-level variables and drops what
/// its new top level made under the old names, so a loop whose handle the
/// script held before and holds no longer could never be stopped by it.
fn settle_account(system: &mut AudioSystem, script: &ScriptSystem, now: f64) {
    if system.engine.is_available() {
        let playing: HashSet<u64> = system.engine.playing_keys().collect();
        system.scripts.keep_playing(&playing);
    } else {
        system.scripts.keep_unfinished(now);
    }
    let reloaded = system.scripts.reloaded(|n| script.reloads_since(n));
    let let_go = system.scripts.let_go_on_reload(&reloaded, |owner, h| {
        script.state_holds_int(owner, h as i64)
    });
    for sound in &let_go {
        system.engine.stop_keyed(sound.handle, LET_GO_FADE);
    }
    if !let_go.is_empty() {
        let names: Vec<&str> = let_go.iter().map(|s| s.name.as_str()).collect();
        tracing::info!(
            target: "script",
            "hot reload: stopped {} loop(s) a reloaded script no longer holds: {}",
            let_go.len(),
            names.join(", ")
        );
    }
}

/// How a script's placed sound falls off, shifts and is capped: its opts
/// map's distances, rolloff, Doppler factor and `max_same`, each `None` for
/// the default.
struct Placed {
    distances: Option<(f32, f32)>,
    rolloff: Option<f32>,
    doppler: Option<f64>,
    max_same: Option<usize>,
}

/// Start a script's placed sound under `handle` at `at`.
fn place(
    system: &mut AudioSystem,
    handle: u64,
    name: &str,
    at: Vec3,
    play: &SoundPlay,
    placed: Placed,
) -> flint_core::Result<()> {
    let play = KeyedPlay {
        max_same: placed.max_same,
        ..keyed(system, play)
    };
    system.engine.play_keyed_at(
        handle,
        name,
        at,
        placed.distances.unwrap_or(DEFAULT_DISTANCES),
        placed.rolloff.unwrap_or(DEFAULT_ROLLOFF),
        play,
    )?;
    if let Some(factor) = placed.doppler {
        system.engine.set_keyed_doppler(handle, factor);
    }
    Ok(())
}

impl AudioSubsystem {
    /// The listener to `PlayerView::listener`, when the kernel moved it;
    /// or, once a script said `set_listener_to_camera(true)`, to the
    /// frame's camera at `PostPhysics`, where it is final (#2098).
    fn follow_listener(&self, stage: Stage, ctx: &mut StageCtx) {
        if self.listener_to_camera {
            if stage == Stage::PostPhysics {
                let ears = Eye::looking(ctx.camera.position, ctx.camera.target);
                if let Some(system) = system_of_mut(ctx.resources) {
                    system.update_listener(ears.position, ears.yaw, ears.pitch);
                }
            }
            return;
        }
        let Some(view) = ctx.resources.get::<PlayerView>() else {
            return;
        };
        let (listener, eye) = (view.listener, view.eye);
        let to = match stage {
            // The first-person eye, while the sound runs
            Stage::Physics => listener.filter(|_| eye.is_some() && ctx.runs(POLICY)),
            // A script-driven camera's (chase cam, etc.), where no
            // controller placed an eye (and so the kernel set none at
            // `Physics`), whatever the policy, as before
            _ => listener.filter(|_| eye.is_none()),
        };
        if let (Some(at), Some(system)) = (to, system_of_mut(ctx.resources)) {
            system.update_listener(at.position, at.yaw, at.pitch);
        }
    }

    /// The frame's sound, before animation moves on.
    fn sound(&mut self, ctx: &mut StageCtx) {
        let runs = ctx.runs(POLICY);
        // Who an `on_interact` sound is in reach of (#2072)
        let player = ctx.resources.get::<PlayerView>().and_then(|v| v.player);
        let Some(system) = system_of_mut(ctx.resources) else {
            return;
        };
        flint_core::scope!("sound");
        // A late bundle (audio, #98) landed: queue what wasn't there at
        // start. Already-loaded sounds are skipped, and an autoplay source
        // that was waiting for its file starts on the update after its
        // sound is decoded.
        let generation = flint_core::vfs::generation();
        if generation != self.generation {
            self.generation = generation;
            loading::load_audio_from_world(
                ctx.world,
                system,
                ctx.project,
                ctx.scene_path,
                self.preload,
                true,
            );
        }
        // ...and decode it a few milliseconds a frame (#124). A mix on the
        // game clock takes the whole queue now: a wall-clock budget would
        // let a slow machine's sound start frames later, and a stepped run
        // (a filmed take, #2067) must sound the same every time
        let budget = match system.engine.game_clock() {
            Some(_) => Duration::MAX,
            None => DECODE_BUDGET,
        };
        system.engine.decode_queued(budget);

        // Audio triggers from game events (skip when paused)
        if runs {
            let moment = Moment {
                now: ctx.clock.total_time,
                player,
            };
            system.process_events(ctx.events, ctx.world, moment);
            system.update(ctx.world, ctx.clock.delta_time).ok();
        }
    }
}

impl Subsystem for AudioSubsystem {
    fn name(&self) -> &'static str {
        POLICY
    }

    fn scene_unloading(&mut self, ctx: &mut SceneCtx) {
        // Last of the scene's subsystems to hear it: the music's stems
        // have stopped by now (ADR 0017's producer→handles→device order)
        if let Some(system) = system_of_mut(ctx.resources) {
            system.clear();
            // Its own buses go once its sounds are told to stop
            system.engine.set_scene_buses(None);
        }
    }

    fn update(&mut self, stage: Stage, ctx: &mut StageCtx) {
        match stage {
            // Where each audio_source is in its sound (#658), read every
            // frame, paused or not: loops play on under a pause menu. And
            // which of the sounds scripts started still play (#1000, #2080):
            // a command from last frame's batch is in the engine by now
            // (the module's state, #1705, refreshed in place). With no
            // mixer to say, a silent run's account says.
            Stage::PreScripts => {
                let mixed = mix_step(ctx.clock);
                if let Some(system) = system_of_mut(ctx.resources) {
                    // A mix on the game clock (a playtest's, #2070) moves
                    // on by the frame's game time first; a device's runs
                    // itself
                    system.advance(mixed);
                    system.sample_positions();
                    let now = ctx.clock.total_time;
                    settle_account(system, ctx.script, now);
                    let world = &*ctx.world;
                    ctx.script.with_module_state(|clock: &mut SoundClock| {
                        clock.positions.clone_from(system.sync.positions());
                        clock.output_latency = system.output_latency();
                        clock.playing.clear();
                        if system.engine.is_available() {
                            clock.playing.extend(system.engine.playing_keys());
                        } else {
                            clock.playing.extend(system.scripts.handles());
                        }
                        system.scripts.hand_over(now, &mut clock.sounds);
                        heard_sounds(system, world, &mut clock.heard);
                        // What sounds and what has started, for
                        // `sounds_playing` / `sounds_started` (#2070)
                        let account = system.engine.account();
                        clock.sounding = account.playing;
                        clock.started = account
                            .sounds
                            .iter()
                            .filter(|(_, c)| c.started > 0)
                            .map(|(name, c)| (name.clone(), c.started))
                            .collect();
                    });
                    // Told at the scene's build; again when an extension
                    // has declared one since
                    let buses = system.engine.buses();
                    ctx.script.with_module_state(|tree: &mut BusTree| {
                        if tree.0.len() != buses.len() {
                            *tree = BusTree::of(buses);
                        }
                    });
                    system.update_levels();
                    ctx.script
                        .with_module_state(|r: &mut MixReadout| read_mix(system, r));
                    let main = system.engine.main_volume();
                    ctx.script
                        .with_module_state(|m: &mut MainVolume| m.0 = Some(main));
                }
            }
            Stage::Physics | Stage::PostPhysics => self.follow_listener(stage, ctx),
            Stage::Sound => self.sound(ctx),
            // A script's master low-pass, once a frame
            Stage::Sync => {
                if let Some((cutoff, fade)) = self.lowpass.take() {
                    if let Some(system) = system_of_mut(ctx.resources) {
                        system.engine.fade_filter_cutoff(cutoff, fade);
                    }
                }
            }
            _ => {}
        }
    }

    /// The run's account (#2076), for `--exit-after`'s report.
    fn exit_report(&self, ctx: &ReportCtx, report: &mut ExitReport) {
        if let Some(system) = system_of(ctx.resources) {
            for line in system.report().lines() {
                report.line(line);
            }
        }
    }

    // A script's sounds are the engine's keyed ones (#699): the handle
    // `play_sound` returned is the key `stop_sound` and `set_sound_volume`
    // find it by, on kira here or in the browser's worklet alike. Each is
    // the module's own command (#1705), taken at the drain the kernel's
    // variants were. A player's own volume (`set_user_bus_volume`) is the
    // host's: it keeps them in its settings file.
    fn script_command(&mut self, command: &ScriptCommand, ctx: &mut StageCtx) -> bool {
        use SoundCommand as C;
        // A cut (`reset_style_history`): no Doppler shift across it (#2075).
        // Heard, not taken: the renderer's styles start over too
        if let ScriptCommand::ResetStyleHistory = command {
            if let Some(system) = system_of_mut(ctx.resources) {
                system.reset_motion();
            }
            return false;
        }
        let ScriptCommand::Module(module) = command else {
            return false;
        };
        let Some(command) = module.payload::<SoundCommand>() else {
            return false;
        };
        // The scene's rule for the listener, sound or none (#2098)
        if let C::ListenerToCamera { on } = command {
            self.listener_to_camera = *on;
            return true;
        }
        // Held for this frame's `Stage::Sync`, sound or none
        if let C::SetAudioLowpass { cutoff_hz, fade } = command {
            self.lowpass = Some((*cutoff_hz, *fade));
            return true;
        }
        let Some(system) = system_of_mut(ctx.resources) else {
            return true;
        };
        let now = ctx.clock.total_time;
        // What the account says of a script's sound (#2080)
        let entry = |system: &AudioSystem, handle, name: &str, play: &SoundPlay, owner, placed| {
            PlayingSound {
                handle,
                name: name.to_string(),
                bus: bus_name(system, play),
                group: play.group.clone(),
                looping: play.looping,
                placed,
                seconds: 0.0,
                owner,
            }
        };
        match command {
            C::PlaySound {
                handle,
                name,
                play,
                owner,
            } => {
                let sound = entry(system, *handle, name, play, *owner, false);
                start_script_sound(system, sound, play, now, "play_sound", |system| {
                    let keyed = keyed(system, play);
                    system.engine.play_keyed(*handle, name, keyed)
                });
            }
            C::PlaySoundAt {
                handle,
                name,
                owner,
                position,
                play,
                distances,
                rolloff,
                doppler,
                max_same,
            } => {
                let sound = entry(system, *handle, name, play, *owner, true);
                let pos = Vec3::new(position.0 as f32, position.1 as f32, position.2 as f32);
                let placed = Placed {
                    distances: *distances,
                    rolloff: *rolloff,
                    doppler: *doppler,
                    max_same: *max_same,
                };
                start_script_sound(system, sound, play, now, "play_sound_at", |system| {
                    place(system, *handle, name, pos, play, placed)
                });
            }
            C::PlaySoundOn {
                handle,
                entity,
                name,
                owner,
                play,
                distances,
                rolloff,
                doppler,
                max_same,
            } => {
                // Where it is now: its world position, else (no transform)
                // the origin of the frame it sits in
                let pos = ctx.world.get_world_position(*entity).unwrap_or_else(|| {
                    let m = ctx.world.get_frame_matrix(*entity);
                    Vec3::new(m[3][0], m[3][1], m[3][2])
                });
                let placed = Placed {
                    distances: *distances,
                    rolloff: *rolloff,
                    doppler: *doppler,
                    max_same: *max_same,
                };
                let sound = entry(system, *handle, name, play, *owner, true);
                start_script_sound(system, sound, play, now, "play_sound_on", |system| {
                    place(system, *handle, name, pos, play, placed)
                });
                // Placed, it follows; a one-shot out of earshot never was
                if system.engine.keyed_position(*handle).is_some() {
                    system.follow(*handle, *entity);
                }
            }
            C::SetSoundPosition { handle, position } => {
                let pos = Vec3::new(position.0 as f32, position.1 as f32, position.2 as f32);
                // The script places it now: it stops following an entity
                system.unfollow(*handle);
                system.engine.set_keyed_position(*handle, pos);
            }
            C::StopSound { sound, fade } => {
                let fade = Duration::from_secs_f64(fade.max(0.0));
                match sound {
                    SoundRef::Handle(h) => {
                        system.engine.stop_keyed(*h, fade);
                        system.scripts.remove(*h);
                    }
                    SoundRef::Name(name) => {
                        system.engine.stop_keyed_named(name, fade);
                        let named = SoundFilter {
                            name: Some(name.clone()),
                            ..SoundFilter::default()
                        };
                        system.scripts.take_matching(&named);
                    }
                }
            }
            C::StopSounds { filter, fade } => {
                stop_matching(system, ctx.world, filter, Duration::from_secs_f64(*fade));
            }
            C::StopSoundGroup { group, fade } => {
                let fade = Duration::from_secs_f64(*fade);
                stop_matching(system, ctx.world, &SoundFilter::group(group), fade);
            }
            C::SetSoundVolume {
                handle,
                volume,
                fade,
            } => {
                let fade = Duration::from_secs_f64(fade.max(0.0));
                system.engine.set_keyed_volume(*handle, *volume, fade);
            }
            C::SetSoundPitch {
                handle,
                pitch,
                fade,
            } => {
                let fade = Duration::from_secs_f64(fade.max(0.0));
                system.engine.set_keyed_pitch(*handle, *pitch, fade);
                // A silent one-shot's end moves as the engine's would
                if pitch.is_finite() {
                    let (lo, hi) = crate::engine::PITCH_RANGE.into_inner();
                    system.scripts.repitch(*handle, pitch.clamp(lo, hi), now);
                }
            }
            // Kept while silent too, so the mixer opens at it (the web's
            // Begin). A name that is no bus is warned about once, by the
            // engine.
            C::SetBusVolume { bus, volume, fade } => {
                let _ = system.engine.fade_bus_volume_named(bus, *volume, *fade);
            }
            C::SetBusLowpass { bus, hz, fade } => {
                let _ = system.engine.fade_bus_lowpass_named(bus, *hz, *fade);
            }
            C::SetBusReverb { bus, mix, fade } => {
                let fade = Duration::from_secs_f64(fade.max(0.0));
                let _ = system.engine.set_bus_reverb_named(bus, *mix, fade);
            }
            C::SetBusEcho { bus, mix, fade } => {
                let fade = Duration::from_secs_f64(fade.max(0.0));
                let _ = system.engine.set_bus_echo_named(bus, *mix, fade);
            }
            // An entity's own source (#2069): started from 0 now, at the
            // drain as a script's sounds are, or cued until it can be
            C::PlayAudio { entity } => {
                system.sync.play(*entity, ctx.world, &mut system.engine);
            }
            C::StopAudio { entity, fade } => {
                system
                    .sync
                    .stop(*entity, Duration::from_secs_f64(fade.max(0.0)));
            }
            C::SetAudioLowpass { .. } | C::ListenerToCamera { .. } => {
                unreachable!("held above")
            }
        }
        true
    }
}
