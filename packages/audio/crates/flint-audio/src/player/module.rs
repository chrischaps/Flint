//! The `audio` module: sounds a script plays, stops and fades, where a
//! source is in its sound, the buses and the master low-pass (ADR 0116).
//! The sounds are commands the audio subsystem plays after the script
//! batch (`script_command`); each `play_sound*` returns a handle the script
//! names it by later (#699). The audio package's since #1619, moved from
//! flint-script with its names and arities unchanged: enabled in every
//! scene of a run with the package
//! (`Registry::every_scene_modules`).
//!
//! What a function asks is the package's own (#1705, ADR 0138 decision
//! 3): a [`SoundCommand`] in a [`ModuleCommand`], taken at the drain the
//! kernel's sound variants were (after the fixed steps, and after
//! `on_draw_ui`), so no sound moves a frame. What the functions read is
//! the module's state: the [`SoundClock`] the subsystem sets at
//! `Stage::PreScripts`, and the player's volumes
//! ([`flint_package::sound::UserVolumes`]), which the host sets. The player's
//! own volume is the one request the host takes
//! ([`flint_package::sound::UserVolume`]): it keeps it in its settings file.

use crate::level::Level;
use flint_core::EntityId;
use flint_package::sound::{UserVolume, UserVolumes};
use flint_script::api::builder::kind::{Any, Bool, Entity, Int, Map, Num, Str};
use flint_script::api::{Call, CallResult, Module};
use flint_script::context::{ScriptCallContext, ScriptCommand};
use flint_script::{ModuleCommand, ScriptModule};
use rhai::Dynamic;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

/// Handles for the sounds scripts start, never reused in a run (0 is none).
static NEXT_SOUND_HANDLE: AtomicU64 = AtomicU64::new(1);

/// What `play_sound`'s opts map takes, and `play_sound_at`'s.
const PLAY_KEYS: &[&str] = &["volume", "pitch", "looping", "bus"];
const PLACE_KEYS: &[&str] = &[
    "volume",
    "pitch",
    "looping",
    "bus",
    "min_distance",
    "max_distance",
    "rolloff",
];

const HANDLE_NOTE: &str =
    "its handle, for stop_sound, set_sound_volume, set_sound_pitch and is_sound_playing";

/// The module's name.
pub const MODULE: &str = "audio";

/// How a script's sound plays (#699): `play_sound` / `play_sound_at`'s
/// volume and pitch, and their opts map's `looping` and `bus`.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundPlay {
    /// 0..1.
    pub volume: f64,
    /// A playback-rate multiplier.
    pub pitch: f64,
    /// Plays until `stop_sound`, or the scene's end.
    pub looping: bool,
    /// The mixer bus by name: `sfx` (the default), `music` or one the game
    /// declares in `flint.toml` (#730).
    pub bus: String,
}

impl Default for SoundPlay {
    fn default() -> Self {
        Self {
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            bus: "sfx".into(),
        }
    }
}

/// Which sounds `stop_sound` stops: the one its handle names, or every one
/// a script started by that name.
#[derive(Debug, Clone, PartialEq)]
pub enum SoundRef {
    Handle(u64),
    Name(String),
}

/// What one of the module's functions asked of the sound: the payload of
/// its [`ModuleCommand`], which the audio subsystem takes
/// (`script_command`). The player's own volume is the host's
/// ([`UserVolume`]).
#[derive(Debug, Clone, PartialEq)]
pub enum SoundCommand {
    /// `play_sound`: `handle` is what it returned, for `stop_sound` and
    /// `set_sound_volume` (#699).
    PlaySound {
        handle: u64,
        name: String,
        play: SoundPlay,
    },
    /// `play_sound_at`, with its handle as for `PlaySound`.
    PlaySoundAt {
        handle: u64,
        name: String,
        position: (f64, f64, f64),
        play: SoundPlay,
        /// `(min, max)` metres from the listener; `None` is the engine's
        /// default (1 to 25).
        distances: Option<(f32, f32)>,
        /// The falloff curve between them; `None` is the engine's default.
        rolloff: Option<f32>,
    },
    /// `stop_sound`: one sound by its handle, or every sound a script
    /// started by that name, fading over `fade` seconds.
    StopSound { sound: SoundRef, fade: f64 },
    /// `set_sound_volume`: fade a sound a script started to `volume` (0..1)
    /// over `fade` seconds.
    SetSoundVolume { handle: u64, volume: f64, fade: f64 },
    /// `set_sound_pitch`: glide a sound a script started to `pitch` (a
    /// playback-rate multiplier, as `play_sound`'s) over `fade` seconds
    /// (#1899).
    SetSoundPitch { handle: u64, pitch: f64, fade: f64 },
    /// `set_bus_volume`: a mixer bus's volume (linear, 1 = unity), by name:
    /// `sfx`, `music` or one the game declares in `flint.toml` (#730).
    SetBusVolume { bus: String, volume: f64 },
    /// `set_bus_lowpass`: a mixer bus's own low-pass cutoff, Hz (20000 is
    /// open), by name (#1218).
    SetBusLowpass { bus: String, hz: f64 },
    /// `set_audio_lowpass`: the master bus low-pass cutoff, held by the
    /// subsystem until `Stage::Sync`, where the last of a frame's is set.
    SetAudioLowpass { cutoff_hz: f32 },
}

/// The sound as it was when the frame began, for the module's reads: the
/// audio subsystem's module state, set at `Stage::PreScripts` paused or
/// not. A host with no sound never sets it: every handle is silent and no
/// source has started.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundClock {
    /// Seconds into each playing `audio_source`'s sound, wrapped for a
    /// loop, for `audio_position` (#658); a source missing from it hasn't
    /// started.
    pub positions: HashMap<EntityId, f64>,
    /// How long after it is mixed a sound is heard, seconds, where the
    /// platform says (the browser), for `audio_output_latency`.
    pub output_latency: Option<f64>,
    /// The handles of the sounds scripts started that are playing, for
    /// `is_sound_playing` (#1000).
    pub playing: HashSet<u64>,
}

/// The mixer as it was when the frame began (#2068), for the module's
/// readers: how loud the mix, each bus and each script's sound is, what
/// each bus is set to now and how many sounds play. The audio subsystem's
/// module state, set at `Stage::PreScripts` paused or not. A host with no
/// sound never sets it, and a silent engine measures nothing: every level
/// reads silence.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MixReadout {
    /// The main track's level: everything heard, after the master
    /// low-pass.
    pub main: Level,
    /// Every bus by name.
    pub buses: HashMap<String, BusReadout>,
    /// Every sound a script started that is playing, by handle.
    pub sounds: HashMap<u64, SoundReadout>,
    /// How many sounds play, on every bus.
    pub playing: usize,
}

/// One bus, as [`MixReadout`] has it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BusReadout {
    /// After its volume, duck and low-pass, its child buses in it.
    pub level: Level,
    /// The game's volume (`set_bus_volume`'s), before the player's and a
    /// duck.
    pub volume: f64,
    /// Its own low-pass cutoff, Hz.
    pub lowpass: f64,
    /// How far its duck has it down now, dB (0 or less).
    pub duck_db: f64,
    /// Sounds playing on it and on the buses under it.
    pub playing: usize,
}

/// One script's sound, as [`MixReadout`] has it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundReadout {
    pub level: Level,
    pub volume: f64,
    pub pitch: f64,
    /// Seconds into its file; `None` until the mixer has said (the web).
    pub position: Option<f64>,
}

/// A level as a script reads it: `#{peak, rms, peak_left, peak_right,
/// rms_left, rms_right}`, each 0..1 (more is past full scale).
fn level_map(l: &Level) -> rhai::Map {
    let mut m = rhai::Map::new();
    let mut put = |k: &str, v: f32| {
        m.insert(k.into(), Dynamic::from_float(v as f64));
    };
    put("peak", l.peak());
    put("rms", l.rms());
    put("peak_left", l.peak[0]);
    put("peak_right", l.peak[1]);
    put("rms_left", l.rms[0]);
    put("rms_right", l.rms[1]);
    m
}

const LEVEL_NOTE: &str = "#{peak, rms, peak_left, peak_right, rms_left, rms_right}: linear, 0..1 (1 is full scale), over the last frame's mix; peak is the louder side's, rms both sides'";

/// The mixer the frame began with.
fn readout<'c>(call: &'c mut Call<'_>) -> &'c MixReadout {
    call.ctx().module_state.get_mut::<MixReadout>()
}

/// A bus by name, or `None` and a warning (once a function and name) when
/// the run has sound and it is no bus.
fn bus<'c>(call: &'c mut Call<'_>, func: &'static str, name: &str) -> Option<&'c BusReadout> {
    let ctx = call.ctx();
    let known = {
        let r = ctx.module_state.get_mut::<MixReadout>();
        if r.buses.contains_key(name) {
            true
        } else {
            let mut names: Vec<String> = r.buses.keys().cloned().collect();
            names.sort();
            if !names.is_empty() && ctx.opts_warned.insert((func, format!("bus {name}"))) {
                tracing::warn!(
                    "{func}: no bus '{name}' (the buses are {}). Warned once for this function and name",
                    names.join(", ")
                );
            }
            false
        }
    };
    if !known {
        return None;
    }
    readout(call).buses.get(name)
}

/// A script's sound by handle, if it is playing.
fn sound<'c>(call: &'c mut Call<'_>, handle: i64) -> Option<&'c SoundReadout> {
    let h = u64::try_from(handle).ok()?;
    readout(call).sounds.get(&h)
}

/// Queue `command` as `function`'s, for the subsystem.
fn queue(
    call: &mut Call<'_>,
    function: &'static str,
    command: impl flint_script::module::ModulePayload,
) {
    call.ctx()
        .commands
        .push(ScriptCommand::Module(ModuleCommand::new(function, command)));
}

/// The clock the frame began with.
fn clock<'c>(call: &'c mut Call<'_>) -> &'c SoundClock {
    call.ctx().module_state.get_mut::<SoundClock>()
}

/// The `audio` module (`flint script api` lists it under the audio
/// package).
pub struct AudioModule;

pub static AUDIO_MODULE: AudioModule = AudioModule;

impl ScriptModule for AudioModule {
    fn name(&self) -> &'static str {
        MODULE
    }

    fn enabled_when(&self) -> &'static str {
        "the build has sound (the audio package)"
    }

    fn declare(&self, m: &mut Module<'_>) {
        m.func(
            "play_sound",
            "Play a sound at full volume, not placed in the world.",
        )
        .arg("name", Str)
        .returns(Int, HANDLE_NOTE)
        .run(|call, (name,)| play(call, &name, SoundPlay::default()));

        m.func(
            "play_sound",
            "Play a sound, not placed in the world: a volume (0..1), or a map of any of volume, pitch, looping (until stop_sound), bus (sfx, music or one the game declares).",
        )
        .arg("name", Str)
        .arg("volume_or_opts", Any)
        .returns(Int, HANDLE_NOTE)
        .run(|call, (name, last)| -> CallResult<i64> {
            let opts = volume_or_opts(call, "play_sound", &last, PLAY_KEYS)?;
            Ok(play(call, &name, opts.play))
        });

        m.func(
            "play_sound",
            "Play a sound at a volume and a pitch multiplier, not placed in the world.",
        )
        .arg("name", Str)
        .arg("volume", Num)
        .arg("pitch", Num)
        .returns(Int, HANDLE_NOTE)
        .run(|call, (name, volume, pitch)| {
            let opts = SoundPlay {
                volume,
                pitch,
                ..SoundPlay::default()
            };
            play(call, &name, opts)
        });

        m.func(
            "play_sound_at",
            "Play a sound at a point: a volume, or a map of any of volume, pitch, looping, bus, min_distance, max_distance, rolloff.",
        )
        .arg("name", Str)
        .arg("x", Num)
        .arg("y", Num)
        .arg("z", Num)
        .arg("volume_or_opts", Any)
        .returns(Int, HANDLE_NOTE)
        .run(|call, (name, x, y, z, last)| -> CallResult<i64> {
            // One arity, two shapes: before the builder these were two
            // overloads, a float volume and an options map
            let opts = volume_or_opts(call, "play_sound_at", &last, PLACE_KEYS)?;
            Ok(play_at(call, &name, (x, y, z), opts))
        });

        m.func(
            "play_sound_at",
            "Play a sound at a point, at a volume and a pitch multiplier.",
        )
        .arg("name", Str)
        .arg("x", Num)
        .arg("y", Num)
        .arg("z", Num)
        .arg("volume", Num)
        .arg("pitch", Num)
        .returns(Int, HANDLE_NOTE)
        .run(|call, (name, x, y, z, volume, pitch)| {
            let opts = SoundOpts {
                play: SoundPlay {
                    volume,
                    pitch,
                    ..SoundPlay::default()
                },
                ..SoundOpts::default()
            };
            play_at(call, &name, (x, y, z), opts)
        });

        m.func(
            "stop_sound",
            "Stop a sound a script started: its handle, or a name for every one playing it.",
        )
        .arg("sound", Any)
        .run(|call, (sound,)| stop(call, &sound, 0.0));

        m.func(
            "stop_sound",
            "Stop a sound a script started (a handle or a name), fading out over seconds.",
        )
        .arg("sound", Any)
        .arg("fade", Num)
        .run(|call, (sound, fade)| stop(call, &sound, fade));

        m.func(
            "set_sound_volume",
            "Set the volume (0..1) of a sound a script started, by its handle.",
        )
        .arg("handle", Int)
        .arg("volume", Num)
        .run(|call, (h, volume)| set_volume(call, h, volume, 0.0));

        m.func(
            "set_sound_volume",
            "Fade a sound a script started to a volume (0..1) over seconds, by its handle.",
        )
        .arg("handle", Int)
        .arg("volume", Num)
        .arg("fade", Num)
        .run(|call, (h, volume, fade)| set_volume(call, h, volume, fade));

        m.func(
            "set_sound_pitch",
            "Set the pitch of a sound a script started, by its handle: a playback-rate multiplier as play_sound's pitch is (2 is an octave up, 0.5 one down), held to 1/16..16.",
        )
        .arg("handle", Int)
        .arg("pitch", Num)
        .run(|call, (h, pitch)| set_pitch(call, h, pitch, 0.0));

        m.func(
            "set_sound_pitch",
            "Glide a sound a script started to a pitch (a playback-rate multiplier, 1/16..16) over seconds, by its handle.",
        )
        .arg("handle", Int)
        .arg("pitch", Num)
        .arg("fade", Num)
        .run(|call, (h, pitch, fade)| set_pitch(call, h, pitch, fade));

        m.func(
            "is_sound_playing",
            "Whether a sound a script started is still playing, by its handle, as the frame began: true from the frame after play_sound until it ends or is stopped. Headless (flint render --scripts, a capture) there is no sound, so always false.",
        )
        .arg("handle", Int)
        .returns(
            Bool,
            "false for a sound that ended, was stopped or never started (an unknown name, no sound device, a one-shot placed out of earshot, the web before Begin) and for an unknown handle",
        )
        .run(|call, (h,)| u64::try_from(h).is_ok_and(|h| clock(call).playing.contains(&h)));

        m.func(
            "audio_position",
            "Seconds into the sound the entity's audio_source plays, wrapped for a loop, on the mixer's clock.",
        )
        .arg("id", Entity)
        .returns(
            Num,
            "seconds; -1.0 before it has started, after it ends, and for no entity",
        )
        .or_return(-1.0_f64)
        .run(|call, (id,)| clock(call).positions.get(&id).copied().unwrap_or(-1.0));

        m.func(
            "audio_output_latency",
            "How long after it is mixed a sound is heard, where the platform says (the browser).",
        )
        .returns(Num, "seconds; -1.0 where it isn't known (the desktop)")
        .run(|call, ()| clock(call).output_latency.unwrap_or(-1.0));

        m.func(
            "set_bus_volume",
            "A mixer bus's volume (0 mutes, 1 is unity), by name: sfx, music or one the game declares in flint.toml's [audio.buses]; it scales the bus's children too.",
        )
        .arg("bus", Str)
        .arg("volume", Num)
        .run(|call, (bus, volume)| {
            let set = SoundCommand::SetBusVolume {
                bus: bus.to_string(),
                volume: volume.max(0.0),
            };
            queue(call, "set_bus_volume", set);
        });

        m.func(
            "user_bus_volume",
            "The player's own volume for a bus (a settings menu's), by name, apart from the game's set_bus_volume; saved between runs.",
        )
        .arg("bus", Str)
        .returns(Num, "0..1; 1 for a bus the player never set")
        .run(|call, (bus,)| {
            let volumes = call.ctx().module_state.get_mut::<UserVolumes>();
            volumes.0.get(bus.as_str()).copied().unwrap_or(1.0)
        });

        m.func(
            "set_user_bus_volume",
            "The player's own volume for a bus (0..1), for a settings menu: heard times the game's set_bus_volume, so a fade never overwrites it, and saved for the next run.",
        )
        .arg("bus", Str)
        .arg("volume", Num)
        .run(|call, (bus, volume)| {
            let volume = if volume.is_finite() {
                volume.clamp(0.0, 1.0)
            } else {
                1.0
            };
            let ctx = call.ctx();
            let volumes = ctx.module_state.get_mut::<UserVolumes>();
            volumes.0.insert(bus.to_string(), volume);
            let bus = bus.to_string();
            queue(call, "set_user_bus_volume", UserVolume { bus, volume });
        });

        m.func(
            "set_bus_lowpass",
            "A mixer bus's own low-pass cutoff in Hz (20000 for none, as low as 10), by name: it muffles the bus and the buses under it and nothing else, and holds until changed.",
        )
        .arg("bus", Str)
        .arg("cutoff_hz", Num)
        .run(|call, (bus, cutoff_hz)| {
            let set = SoundCommand::SetBusLowpass {
                bus: bus.to_string(),
                hz: cutoff_hz,
            };
            queue(call, "set_bus_lowpass", set);
        });

        m.func(
            "set_audio_lowpass",
            "The master bus low-pass cutoff in Hz (20000 for none), held until changed.",
        )
        .arg("cutoff_hz", Num)
        .run(|call, (cutoff_hz,)| {
            let set = SoundCommand::SetAudioLowpass {
                cutoff_hz: cutoff_hz as f32,
            };
            queue(call, "set_audio_lowpass", set);
        });

        declare_readers(m);
    }
}

/// What a script reads back from the mixer (#2068), as the frame began.
fn declare_readers(m: &mut Module<'_>) {
    m.func(
        "audio_level",
        "How loud everything heard is: the main track, after the master low-pass, as the mixer measured it over the last frame.",
    )
    .returns(Map, LEVEL_NOTE)
    .run(|call, ()| level_map(&readout(call).main));

    m.func(
        "bus_level",
        "How loud a bus is, by name, as the mixer measured it over the last frame: after its volume (the player's, a duck and a hold included) and its low-pass, with the buses under it.",
    )
    .arg("bus", Str)
    .returns(Map, "as audio_level's; silence for no bus")
    .run(|call, (name,)| {
        let level = bus(call, "bus_level", &name).map(|b| b.level).unwrap_or_default();
        level_map(&level)
    });

    m.func(
        "sound_level",
        "How loud a sound a script started is, by its handle, as the mixer measured it over the last frame: its own output after its volume, pitch and panning (a placed sound's distance included), before its bus.",
    )
    .arg("handle", Int)
    .returns(Map, "as audio_level's; silence for a sound that isn't playing")
    .run(|call, (h,)| {
        let level = sound(call, h).map(|s| s.level).unwrap_or_default();
        level_map(&level)
    });

    m.func(
        "bus_volume",
        "A bus's volume as the game set it (set_bus_volume's, before the player's own and a duck), by name.",
    )
    .arg("bus", Str)
    .returns(Num, "0 mutes, 1 is unity; -1.0 for no bus")
    .run(|call, (name,)| bus(call, "bus_volume", &name).map_or(-1.0, |b| b.volume));

    m.func(
        "bus_lowpass",
        "A bus's own low-pass cutoff in Hz, by name (20000 is open).",
    )
    .arg("bus", Str)
    .returns(Num, "Hz; -1.0 for no bus")
    .run(|call, (name,)| bus(call, "bus_lowpass", &name).map_or(-1.0, |b| b.lowpass));

    m.func(
        "bus_duck_db",
        "How far a bus's duck has it down now, in dB, along the duck's attack and release (flint.toml's duck = { under, by_db, attack, release }).",
    )
    .arg("bus", Str)
    .returns(Num, "0 or less: 0 when it isn't ducked, has no duck or is no bus")
    .run(|call, (name,)| bus(call, "bus_duck_db", &name).map_or(0.0, |b| b.duck_db));

    m.func(
        "sound_volume",
        "A sound a script started's volume now (0..1), along a fade set_sound_volume started, by its handle: the one set, before distance.",
    )
    .arg("handle", Int)
    .returns(Num, "0..1; -1.0 for a sound that isn't playing")
    .run(|call, (h,)| sound(call, h).map_or(-1.0, |s| s.volume));

    m.func(
        "sound_pitch",
        "A sound a script started's pitch now (a playback-rate multiplier), along a glide set_sound_pitch started, by its handle.",
    )
    .arg("handle", Int)
    .returns(Num, "-1.0 for a sound that isn't playing")
    .run(|call, (h,)| sound(call, h).map_or(-1.0, |s| s.pitch));

    m.func(
        "sound_position",
        "Seconds into its file a sound a script started is, wrapped for a loop, by its handle: the mixer's own position (in the browser, its last report run on at the sound's pitch).",
    )
    .arg("handle", Int)
    .returns(
        Num,
        "seconds; -1.0 for a sound that isn't playing, and in the browser until the mixer has said",
    )
    .run(|call, (h,)| sound(call, h).and_then(|s| s.position).unwrap_or(-1.0));

    m.func(
        "sounds_playing",
        "How many sounds play now, on every bus: scripts', audio sources', triggers' and one-shots' (not a music suite's stems).",
    )
    .returns(Int, "0 with no sound")
    .run(|call, ()| readout(call).playing as i64);

    m.func(
        "sounds_playing",
        "How many sounds play now on a bus, by name, the buses under it included.",
    )
    .arg("bus", Str)
    .returns(Int, "0 for no bus")
    .run(|call, (name,)| bus(call, "sounds_playing", &name).map_or(0, |b| b.playing as i64));
}

fn next_handle() -> u64 {
    NEXT_SOUND_HANDLE.fetch_add(1, Ordering::Relaxed)
}

fn play(call: &mut Call<'_>, name: &str, play: SoundPlay) -> i64 {
    let handle = next_handle();
    let name = name.to_string();
    queue(
        call,
        "play_sound",
        SoundCommand::PlaySound { handle, name, play },
    );
    handle as i64
}

fn play_at(call: &mut Call<'_>, name: &str, position: (f64, f64, f64), o: SoundOpts) -> i64 {
    let handle = next_handle();
    let play = SoundCommand::PlaySoundAt {
        handle,
        name: name.to_string(),
        position,
        play: o.play,
        distances: o.distances,
        rolloff: o.rolloff,
    };
    queue(call, "play_sound_at", play);
    handle as i64
}

/// `stop_sound`'s first argument: a handle (an int) or a sound's name.
fn stop(call: &mut Call<'_>, sound: &Dynamic, fade: f64) -> CallResult<()> {
    let sound = if let Ok(h) = sound.as_int() {
        SoundRef::Handle(h.max(0) as u64)
    } else if let Some(name) = sound.read_lock::<rhai::ImmutableString>() {
        SoundRef::Name(name.to_string())
    } else {
        return Err(call.error(format_args!(
            "argument `sound` must be a handle from play_sound or a sound's name, not {}",
            sound.type_name()
        )));
    };
    let fade = fade.max(0.0);
    queue(call, "stop_sound", SoundCommand::StopSound { sound, fade });
    Ok(())
}

fn set_volume(call: &mut Call<'_>, handle: i64, volume: f64, fade: f64) {
    let set = SoundCommand::SetSoundVolume {
        handle: handle.max(0) as u64,
        volume: volume.max(0.0),
        fade: fade.max(0.0),
    };
    queue(call, "set_sound_volume", set);
}

/// `set_sound_pitch` (#1899): the engine holds the rate to its range.
fn set_pitch(call: &mut Call<'_>, handle: i64, pitch: f64, fade: f64) {
    let set = SoundCommand::SetSoundPitch {
        handle: handle.max(0) as u64,
        pitch,
        fade: fade.max(0.0),
    };
    queue(call, "set_sound_pitch", set);
}

/// The last argument of `play_sound` / `play_sound_at`: a volume, or an
/// opts map of `keys`, whose problems warn once per function and key.
fn volume_or_opts(
    call: &mut Call<'_>,
    func: &'static str,
    last: &Dynamic,
    keys: &[&str],
) -> CallResult<SoundOpts> {
    if let Some(map) = last.read_lock::<rhai::Map>() {
        let (opts, problems) = SoundOpts::from_map(&map, keys);
        for p in problems {
            warn_opts(call.ctx(), func, p);
        }
        Ok(opts)
    } else if let Some(volume) = number(last) {
        Ok(SoundOpts {
            play: SoundPlay {
                volume,
                ..SoundPlay::default()
            },
            ..SoundOpts::default()
        })
    } else {
        Err(call.error(format_args!(
            "argument `volume_or_opts` must be a number or a map of options, not {}",
            last.type_name()
        )))
    }
}

fn warn_opts(c: &mut ScriptCallContext, func: &'static str, p: OptsProblem) {
    if !c.opts_warned.insert((func, p.key.clone())) {
        return;
    }
    tracing::warn!(
        "{func}: opts key \"{}\" {}; ignored. Warned once for this function and key",
        p.key,
        p.why
    );
}

/// An int or a float.
fn number(v: &Dynamic) -> Option<f64> {
    v.as_float()
        .ok()
        .or_else(|| v.as_int().ok().map(|i| i as f64))
}

/// A key of a sound's opts map that was ignored, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct OptsProblem {
    pub key: String,
    pub why: String,
}

/// Parsed `play_sound` / `play_sound_at` option map. Every key is
/// optional: full volume, normal pitch, once, on `sfx`, and the engine's
/// falloff. Naming only one distance keeps the engine's default (1 or 25)
/// for the other.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SoundOpts {
    pub play: SoundPlay,
    pub distances: Option<(f32, f32)>,
    pub rolloff: Option<f32>,
}

impl SoundOpts {
    /// The options `opts` gives of `keys`, and what it got wrong: a key not
    /// in `keys` (`loop` is a Rhai keyword, so the key is `looping`), a
    /// value of the wrong shape, a bus that isn't one.
    pub fn from_map(opts: &rhai::Map, keys: &[&str]) -> (Self, Vec<OptsProblem>) {
        let mut problems = Vec::new();
        let mut problem = |key: &str, why: String| {
            problems.push(OptsProblem {
                key: key.to_string(),
                why,
            })
        };
        let mut o = Self::default();
        let (mut min, mut max) = (None, None);
        for (key, value) in opts {
            let key = key.as_str();
            if !keys.contains(&key) {
                problem(key, format!("is not one it takes ({})", keys.join(", ")));
                continue;
            }
            match key {
                "looping" => match value.as_bool() {
                    Ok(b) => o.play.looping = b,
                    Err(_) => problem(key, "should be true or false".into()),
                },
                // Any bus the game declares (#730): the engine says once
                // when a name is none and plays it on sfx.
                "bus" => match value.read_lock::<rhai::ImmutableString>() {
                    Some(bus) if !bus.is_empty() => o.play.bus = bus.to_string(),
                    _ => problem(
                        key,
                        "should be a bus's name (sfx, music or the game's)".into(),
                    ),
                },
                _ => {
                    let Some(v) = number(value) else {
                        problem(key, "should be a number".into());
                        continue;
                    };
                    match key {
                        "volume" => o.play.volume = v,
                        "pitch" => o.play.pitch = v,
                        "min_distance" => min = Some(v as f32),
                        "max_distance" => max = Some(v as f32),
                        _ => o.rolloff = Some(v as f32),
                    }
                }
            }
        }
        o.distances =
            (min.is_some() || max.is_some()).then(|| (min.unwrap_or(1.0), max.unwrap_or(25.0)));
        (o, problems)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_script::ScriptSystem;

    /// A bare script system with the module declared and enabled, as every
    /// scene of a run with the audio package has it.
    fn system() -> ScriptSystem {
        let mut s = ScriptSystem::new();
        s.declare_module(&AUDIO_MODULE);
        s.set_enabled_modules(vec![MODULE]);
        s
    }

    fn eval<T: Clone + Send + Sync + 'static>(s: &mut ScriptSystem, src: &str) -> T {
        s.rhai_engine_mut().eval::<T>(src).expect(src)
    }

    /// The sound commands the scripts queued since the last drain, each
    /// under the function that queued it.
    fn sounds(s: &mut ScriptSystem) -> Vec<SoundCommand> {
        s.drain_commands()
            .into_iter()
            .map(|c| match c {
                ScriptCommand::Module(m) => {
                    let sound = m.payload::<SoundCommand>().expect("a sound").clone();
                    assert_eq!(m.function(), function(&sound), "{sound:?}");
                    sound
                }
                other => panic!("{other:?}"),
            })
            .collect()
    }

    /// The function each command is queued by.
    fn function(c: &SoundCommand) -> &'static str {
        use SoundCommand as S;
        match c {
            S::PlaySound { .. } => "play_sound",
            S::PlaySoundAt { .. } => "play_sound_at",
            S::StopSound { .. } => "stop_sound",
            S::SetSoundVolume { .. } => "set_sound_volume",
            S::SetSoundPitch { .. } => "set_sound_pitch",
            S::SetBusVolume { .. } => "set_bus_volume",
            S::SetBusLowpass { .. } => "set_bus_lowpass",
            S::SetAudioLowpass { .. } => "set_audio_lowpass",
        }
    }

    #[test]
    fn a_script_reads_where_its_sounds_are_and_the_latency() {
        let mut s = system();
        assert_eq!(eval::<f64>(&mut s, "audio_position(-1)"), -1.0);
        assert_eq!(
            eval::<f64>(&mut s, "audio_output_latency()"),
            -1.0,
            "unknown"
        );
        s.set_module_state(SoundClock {
            output_latency: Some(0.042),
            ..SoundClock::default()
        });
        assert_eq!(eval::<f64>(&mut s, "audio_output_latency()"), 0.042);
    }

    /// #1000: `is_sound_playing` reads the host's set of playing handles,
    /// which nothing fills headless; an unknown or negative handle is false.
    #[test]
    fn is_sound_playing_reads_the_hosts_set() {
        let mut s = system();
        let h: i64 = eval(&mut s, r#"play_sound("hum")"#);
        let asks = format!("is_sound_playing({h})");
        assert!(
            !eval::<bool>(&mut s, &asks),
            "no host has said so: headless"
        );
        let playing = |handles: &[u64]| SoundClock {
            playing: handles.iter().copied().collect(),
            ..SoundClock::default()
        };
        s.set_module_state(playing(&[h as u64, 7]));
        assert!(eval::<bool>(&mut s, &asks));
        assert!(eval::<bool>(&mut s, "is_sound_playing(7)"));
        assert!(!eval::<bool>(&mut s, "is_sound_playing(8)"), "unknown");
        assert!(
            !eval::<bool>(&mut s, "is_sound_playing(-1)"),
            "never a handle"
        );
        s.set_module_state(playing(&[7]));
        assert!(
            !eval::<bool>(&mut s, &asks),
            "each frame's set replaces the last"
        );
    }

    #[test]
    fn play_sound_at_takes_a_volume_or_options_and_ints() {
        let mut s = system();
        for line in [
            "play_sound_at(\"a\", 1, 2, 3, 0.5)",
            "play_sound_at(\"b\", 1.0, 2.0, 3.0, 1)",
            "play_sound_at(\"c\", 0, 0, 0, #{ pitch: 2, max_distance: 80 })",
            "play_sound_at(\"d\", 0, 0, 0, 0.5, 1.5)",
            "play_sound(\"e\", 1)",
        ] {
            s.rhai_engine_mut().run(line).unwrap();
        }
        let err = s
            .rhai_engine_mut()
            .run("play_sound_at(\"f\", 0, 0, 0, \"loud\")")
            .unwrap_err()
            .to_string();
        assert!(err.contains("volume_or_opts"), "{err}");
        let got: Vec<_> = sounds(&mut s)
            .into_iter()
            .map(|c| match c {
                SoundCommand::PlaySoundAt {
                    name,
                    position,
                    play,
                    distances,
                    ..
                } => (name, position, play.volume, play.pitch, distances),
                SoundCommand::PlaySound { name, play, .. } => {
                    (name, (0.0, 0.0, 0.0), play.volume, play.pitch, None)
                }
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            got,
            vec![
                ("a".into(), (1.0, 2.0, 3.0), 0.5, 1.0, None),
                ("b".into(), (1.0, 2.0, 3.0), 1.0, 1.0, None),
                ("c".into(), (0.0, 0.0, 0.0), 1.0, 2.0, Some((1.0, 80.0))),
                ("d".into(), (0.0, 0.0, 0.0), 0.5, 1.5, None),
                ("e".into(), (0.0, 0.0, 0.0), 1.0, 1.0, None),
            ]
        );
    }

    /// #699: a sound a script starts comes back as a handle, which stops
    /// it, fades it and sets its volume; a name stops every one by that
    /// name; and the opts map loops it and picks its bus.
    #[test]
    fn a_handle_from_play_sound_stops_and_fades_it() {
        let mut s = system();
        let handles: rhai::Array = eval(
            &mut s,
            r#"
            let hum = play_sound("hum", #{ looping: true, bus: "music", volume: 0.5 });
            let tap = play_sound_at("tap", 1, 2, 3, #{ looping: true, max_distance: 40 });
            let once = play_sound("ding");
            set_sound_volume(hum, 0.2, 1.5);
            set_sound_volume(tap, 0);
            set_sound_pitch(hum, 1.5, 0.75);
            set_sound_pitch(tap, 2);
            stop_sound(hum, 2);
            stop_sound(tap);
            stop_sound("ding", 0.25);
            [hum, tap, once]
            "#,
        );
        let h: Vec<u64> = handles.iter().map(|d| d.as_int().unwrap() as u64).collect();
        assert!(
            h[0] > 0 && h[1] > h[0] && h[2] > h[1],
            "fresh handles: {h:?}"
        );
        let cmds = sounds(&mut s);
        let hum = SoundPlay {
            volume: 0.5,
            looping: true,
            bus: "music".into(),
            ..SoundPlay::default()
        };
        let tap = SoundPlay {
            looping: true,
            ..SoundPlay::default()
        };
        assert!(matches!(&cmds[0],
            SoundCommand::PlaySound { handle, name, play }
                if *handle == h[0] && name == "hum" && *play == hum));
        assert!(matches!(&cmds[1],
            SoundCommand::PlaySoundAt { handle, play, distances, .. }
                if *handle == h[1] && *play == tap && *distances == Some((1.0, 40.0))));
        assert!(matches!(&cmds[2],
            SoundCommand::PlaySound { handle, play, .. }
                if *handle == h[2] && *play == SoundPlay::default()));
        let rest: Vec<String> = cmds[3..].iter().map(|c| format!("{c:?}")).collect();
        assert_eq!(
            rest,
            [
                format!(
                    "SetSoundVolume {{ handle: {}, volume: 0.2, fade: 1.5 }}",
                    h[0]
                ),
                format!(
                    "SetSoundVolume {{ handle: {}, volume: 0.0, fade: 0.0 }}",
                    h[1]
                ),
                format!(
                    "SetSoundPitch {{ handle: {}, pitch: 1.5, fade: 0.75 }}",
                    h[0]
                ),
                format!(
                    "SetSoundPitch {{ handle: {}, pitch: 2.0, fade: 0.0 }}",
                    h[1]
                ),
                format!(
                    "StopSound {{ sound: {:?}, fade: 2.0 }}",
                    SoundRef::Handle(h[0])
                ),
                format!(
                    "StopSound {{ sound: {:?}, fade: 0.0 }}",
                    SoundRef::Handle(h[1])
                ),
                format!(
                    "StopSound {{ sound: {:?}, fade: 0.25 }}",
                    SoundRef::Name("ding".into())
                ),
            ]
        );
        let err = s
            .rhai_engine_mut()
            .run("stop_sound(#{})")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("stop_sound") && err.contains("handle"),
            "{err}"
        );
    }

    /// A wrong key (`loop` is Rhai's keyword: the key is `looping`), a
    /// wrong shape or an unknown bus is ignored with a warning, once per
    /// function and key; the rest of the map still counts.
    #[test]
    fn sound_opts_name_what_they_ignore() {
        let mut s = system();
        let map: rhai::Map = eval(
            &mut s,
            r#"#{ "loop": true, looping: 1, bus: 3, pitch: 2, max_distance: 9 }"#,
        );
        let (o, problems) = SoundOpts::from_map(&map, PLAY_KEYS);
        assert_eq!(o.play.pitch, 2.0);
        assert!(!o.play.looping && o.play.bus == "sfx" && o.distances.is_none());
        let mut keys: Vec<&str> = problems.iter().map(|p| p.key.as_str()).collect();
        keys.sort();
        assert_eq!(keys, ["bus", "loop", "looping", "max_distance"]);
        let (o, problems) = SoundOpts::from_map(&map, PLACE_KEYS);
        assert_eq!(o.distances, Some((1.0, 9.0)));
        assert_eq!(problems.len(), 3, "max_distance is play_sound_at's");
    }

    /// A placed sound's pitch, falloff distances and rolloff reach the
    /// command; an empty map leaves the engine's defaults (moved from
    /// flint-script's `test_play_sound_pitch_and_falloff`).
    #[test]
    fn play_sound_carries_its_pitch_and_falloff() {
        let mut s = system();
        s.rhai_engine_mut()
            .run(
                r#"
                play_sound("click", 0.5, 1.2);
                play_sound_at("bell", 1.0, 2.0, 3.0, #{ volume: 0.8, max_distance: 400, rolloff: 0.7 });
                play_sound_at("tap", 0.0, 0.0, 0.0, #{});
                "#,
            )
            .unwrap();
        let commands = sounds(&mut s);
        assert_eq!(commands.len(), 3);
        match &commands[0] {
            SoundCommand::PlaySound { play, .. } => {
                assert!((play.volume - 0.5).abs() < 1e-10);
                assert!((play.pitch - 1.2).abs() < 1e-6);
            }
            other => panic!("Expected PlaySound, got {other:?}"),
        }
        match &commands[1] {
            SoundCommand::PlaySoundAt {
                name,
                position,
                play,
                distances,
                rolloff,
                ..
            } => {
                assert_eq!(name, "bell");
                assert_eq!(*position, (1.0, 2.0, 3.0));
                assert!((play.volume - 0.8).abs() < 1e-6);
                assert_eq!(*distances, Some((1.0, 400.0)));
                assert_eq!(*rolloff, Some(0.7));
            }
            other => panic!("Expected PlaySoundAt, got {other:?}"),
        }
        match &commands[2] {
            SoundCommand::PlaySoundAt {
                play,
                distances,
                rolloff,
                ..
            } => {
                assert!((play.volume - 1.0).abs() < 1e-10);
                assert_eq!(*distances, None);
                assert_eq!(*rolloff, None);
            }
            other => panic!("Expected PlaySoundAt, got {other:?}"),
        }
    }

    /// The module's functions are the package's: a scene of a run without
    /// it (the module not enabled) refuses them by name.
    #[test]
    fn without_the_package_enabled_a_sound_call_is_refused() {
        let mut s = ScriptSystem::new();
        s.declare_module(&AUDIO_MODULE);
        s.set_enabled_modules(vec![]);
        let err = s
            .rhai_engine_mut()
            .run(r#"play_sound("hum")"#)
            .unwrap_err()
            .to_string();
        assert!(err.contains("audio"), "{err}");
    }
}
