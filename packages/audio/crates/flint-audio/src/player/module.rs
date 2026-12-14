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
use flint_script::api::builder::kind::{Any, Array, Bool, Entity, Int, Map, Num, Str};
use flint_script::api::{Call, CallResult, Module};
use flint_script::context::{ScriptCallContext, ScriptCommand};
use flint_script::{ModuleCommand, ScriptModule};
use rhai::Dynamic;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

/// Handles for the sounds scripts start, never reused in a run (0 is none).
static NEXT_SOUND_HANDLE: AtomicU64 = AtomicU64::new(1);

/// What `play_sound`'s opts map takes, and `play_sound_at`'s.
const PLAY_KEYS: &[&str] = &[
    "volume",
    "pitch",
    "looping",
    "bus",
    "group",
    "send",
    "send_volume",
];
const PLACE_KEYS: &[&str] = &[
    "volume",
    "pitch",
    "looping",
    "bus",
    "group",
    "send",
    "send_volume",
    "min_distance",
    "max_distance",
    "rolloff",
    "doppler",
    "max_same",
];

/// What `playing_sounds`' filter map takes (#2080).
const FILTER_KEYS: &[&str] = &["bus", "name", "group", "looping", "placed"];
/// What `stop_sounds`' map takes: the filter's keys and a fade.
const STOP_KEYS: &[&str] = &["bus", "name", "group", "looping", "placed", "fade"];

const HANDLE_NOTE: &str =
    "its handle, for stop_sound, set_sound_volume, set_sound_pitch and is_sound_playing";

const PLACED_NOTE: &str =
    "its handle, for stop_sound, set_sound_volume, set_sound_pitch, set_sound_position and is_sound_playing";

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
    /// The group it is started in, which `stop_sound_group` stops whole
    /// (#2080): a station's, a room's, a menu's.
    pub group: Option<String>,
    /// A second bus it is sent to (#2077), a reverb's or an echo's; none
    /// for empty.
    pub send: String,
    /// How loud its send is (1: as loud as the sound).
    pub send_volume: f64,
}

impl Default for SoundPlay {
    fn default() -> Self {
        Self {
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            bus: "sfx".into(),
            group: None,
            send: String::new(),
            send_volume: 1.0,
        }
    }
}

/// A sound a script started that is still playing, as `playing_sounds`
/// lists it (#2080): the audio subsystem's account, handed to the scripts
/// once a frame in [`SoundClock::sounds`].
#[derive(Debug, Clone, PartialEq)]
pub struct PlayingSound {
    pub handle: u64,
    /// As the script named it.
    pub name: String,
    /// The bus it plays on: the one it asked for, or `sfx` for a name that
    /// is no bus.
    pub bus: String,
    pub group: Option<String>,
    pub looping: bool,
    /// Started by `play_sound_at`.
    pub placed: bool,
    /// Game seconds since it started, as the frame began.
    pub seconds: f64,
    /// The entity whose script started it.
    pub owner: EntityId,
}

impl PlayingSound {
    /// As a script reads it.
    pub fn to_map(&self) -> rhai::Map {
        let mut m = rhai::Map::new();
        m.insert("handle".into(), (self.handle as i64).into());
        m.insert("name".into(), self.name.clone().into());
        m.insert("bus".into(), self.bus.clone().into());
        let group = self.group.clone().map_or(Dynamic::UNIT, Dynamic::from);
        m.insert("group".into(), group);
        m.insert("looping".into(), self.looping.into());
        m.insert("placed".into(), self.placed.into());
        m.insert("seconds".into(), self.seconds.into());
        m.insert("owner".into(), (self.owner.raw() as i64).into());
        m.insert("kind".into(), "script".into());
        m.insert("entity".into(), Dynamic::UNIT);
        m
    }
}

/// Who started a sound `playing_sounds` lists (#2101): a script, an
/// `audio_source` or an `audio_trigger`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundKind {
    Script,
    Source,
    Trigger,
}

impl SoundKind {
    pub fn word(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Source => "source",
            Self::Trigger => "trigger",
        }
    }
}

/// What a `playing_sounds` filter's `kind` takes (#2101): scripts' sounds
/// alone unless it says, so a filter means what it meant before.
const KINDS: &str = "\"script\" (the default), \"source\", \"trigger\" or \"all\"";

/// A sound an `audio_source` or an `audio_trigger` plays (#2101), as
/// `playing_sounds(#{ kind: .. })` lists it beside the scripts': the
/// audio subsystem hands them over once a frame in [`SoundClock::heard`].
#[derive(Debug, Clone, PartialEq)]
pub struct HeardSound {
    pub kind: SoundKind,
    /// The source's or the trigger's entity, which `audio_level` and the
    /// rest read it by.
    pub entity: EntityId,
    /// Its file, as the scene names it.
    pub name: String,
    pub bus: String,
    /// Its component's `group` (#2102), which a filter's `group` matches.
    pub group: Option<String>,
    pub looping: bool,
    pub placed: bool,
    /// Paused because nobody can hear it (a loop past its reach).
    pub culled: bool,
}

impl HeardSound {
    /// As a script reads it: the scripts' keys, with `handle`, `seconds`
    /// and `owner` `()` (and `group` for one in none).
    pub fn to_map(&self) -> rhai::Map {
        let mut m = rhai::Map::new();
        m.insert("kind".into(), self.kind.word().into());
        m.insert("entity".into(), (self.entity.raw() as i64).into());
        m.insert("name".into(), self.name.clone().into());
        m.insert("bus".into(), self.bus.clone().into());
        m.insert(
            "group".into(),
            self.group.clone().map_or(Dynamic::UNIT, Dynamic::from),
        );
        m.insert("looping".into(), self.looping.into());
        m.insert("placed".into(), self.placed.into());
        m.insert("culled".into(), self.culled.into());
        for unit in ["handle", "seconds", "owner"] {
            m.insert(unit.into(), Dynamic::UNIT);
        }
        m
    }
}

/// Which of the playing script sounds a call means (#2080): every one
/// whose fields match all it names; with nothing named, every one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundFilter {
    pub bus: Option<String>,
    /// A sound's name as played, or its file: `rain` finds a sound played
    /// as `audio/rain.ogg` and the other way round.
    pub name: Option<String>,
    pub group: Option<String>,
    pub looping: Option<bool>,
    pub placed: Option<bool>,
}

/// A sound's name without its `audio/` folder and its extension, so a
/// stem and the file it finds compare equal.
fn stem(name: &str) -> &str {
    let bare = name.strip_prefix("audio/").unwrap_or(name);
    match bare.rsplit_once('.') {
        Some((stem, ext))
            if crate::engine::SOUND_EXTENSIONS
                .iter()
                .any(|e| e.eq_ignore_ascii_case(ext)) =>
        {
            stem
        }
        _ => bare,
    }
}

impl SoundFilter {
    /// The filter that means every sound in `group`.
    pub fn group(group: &str) -> Self {
        Self {
            group: Some(group.to_string()),
            ..Self::default()
        }
    }

    /// Whether `sound` is one of those it means.
    pub fn matches(&self, sound: &PlayingSound) -> bool {
        self.matches_parts(
            &sound.bus,
            &sound.name,
            sound.group.as_ref(),
            sound.looping,
            sound.placed,
        )
    }

    /// Whether a source's or a trigger's sound is one it means (#2101):
    /// it has no group, so a filter naming one means none of them.
    pub fn matches_heard(&self, sound: &HeardSound) -> bool {
        self.matches_parts(
            &sound.bus,
            &sound.name,
            sound.group.as_ref(),
            sound.looping,
            sound.placed,
        )
    }

    fn matches_parts(
        &self,
        bus: &str,
        name: &str,
        group: Option<&String>,
        looping: bool,
        placed: bool,
    ) -> bool {
        self.bus.as_ref().is_none_or(|b| b == bus)
            && self.name.as_ref().is_none_or(|n| stem(n) == stem(name))
            && self.group.as_ref().is_none_or(|g| Some(g) == group)
            && self.looping.is_none_or(|l| l == looping)
            && self.placed.is_none_or(|p| p == placed)
    }

    /// The filter a map names, its fade (for `stop_sounds`), and what it
    /// got wrong: a key not in `keys`, a value of the wrong shape.
    pub fn from_map(map: &rhai::Map, keys: &[&str]) -> (Self, f64, Vec<OptsProblem>) {
        let mut f = Self::default();
        let mut fade = 0.0;
        let mut problems = Vec::new();
        let mut problem = |key: &str, why: &str| {
            problems.push(OptsProblem {
                key: key.to_string(),
                why: why.to_string(),
            })
        };
        for (key, value) in map {
            let key = key.as_str();
            if !keys.contains(&key) {
                problem(key, &format!("is not one it takes ({})", keys.join(", ")));
                continue;
            }
            match key {
                "bus" | "name" | "group" => {
                    let Some(text) = value.read_lock::<rhai::ImmutableString>() else {
                        problem(key, "should be a string");
                        continue;
                    };
                    let text = Some(text.to_string());
                    match key {
                        "bus" => f.bus = text,
                        "name" => f.name = text,
                        _ => f.group = text,
                    }
                }
                "looping" | "placed" => match value.as_bool() {
                    Ok(b) if key == "looping" => f.looping = Some(b),
                    Ok(b) => f.placed = Some(b),
                    Err(_) => problem(key, "should be true or false"),
                },
                _ => match number(value) {
                    Some(v) => fade = v.max(0.0),
                    None => problem(key, "should be a number"),
                },
            }
        }
        (f, fade, problems)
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
        /// The entity whose script asked (#2080).
        owner: EntityId,
    },
    /// `play_sound_at`, with its handle as for `PlaySound`.
    PlaySoundAt {
        handle: u64,
        name: String,
        owner: EntityId,
        position: (f64, f64, f64),
        play: SoundPlay,
        /// `(min, max)` metres from the listener; `None` is the engine's
        /// default (1 to 25).
        distances: Option<(f32, f32)>,
        /// The falloff curve between them; `None` is the engine's default.
        rolloff: Option<f32>,
        /// Its Doppler factor (#2075): 0 none, 1 physical; `None` is the
        /// project's (`flint.toml`'s `[audio] doppler`, 0 unless it says).
        doppler: Option<f64>,
        /// How many of this sound may play placed at once, this one
        /// included, before the oldest fades out (#2073); `None` is the
        /// project's `[audio] oneshots_per_sound`, else 4.
        max_same: Option<usize>,
    },
    /// `play_sound_on` (#2075): a placed sound that follows `entity`, moved
    /// to its world position every frame until it ends; a loop stops when
    /// the entity is gone. Its handle and options are `PlaySoundAt`'s.
    PlaySoundOn {
        handle: u64,
        entity: EntityId,
        name: String,
        /// The entity whose script asked (#2080).
        owner: EntityId,
        play: SoundPlay,
        distances: Option<(f32, f32)>,
        rolloff: Option<f32>,
        doppler: Option<f64>,
        max_same: Option<usize>,
    },
    /// `set_sound_position` (#2075): move a placed sound a script started
    /// to a point; one following an entity stops following it.
    SetSoundPosition {
        handle: u64,
        position: (f64, f64, f64),
    },
    /// `stop_sound`: one sound by its handle, or every sound a script
    /// started by that name, fading over `fade` seconds.
    StopSound { sound: SoundRef, fade: f64 },
    /// `stop_sounds`: every sound a script started that `filter` matches,
    /// fading over `fade` seconds (#2080).
    StopSounds { filter: SoundFilter, fade: f64 },
    /// `stop_sound_group`: every sound a script started in `group`
    /// (#2080).
    StopSoundGroup { group: String, fade: f64 },
    /// `set_sound_volume`: fade a sound a script started to `volume` (0..1)
    /// over `fade` seconds.
    SetSoundVolume { handle: u64, volume: f64, fade: f64 },
    /// `set_sound_pitch`: glide a sound a script started to `pitch` (a
    /// playback-rate multiplier, as `play_sound`'s) over `fade` seconds
    /// (#1899).
    SetSoundPitch { handle: u64, pitch: f64, fade: f64 },
    /// `set_bus_volume`: a mixer bus's volume (linear, 1 = unity), by name:
    /// `sfx`, `music` or one the game declares in `flint.toml` (#730),
    /// faded over `fade` seconds (0 for the two-argument form, a frame;
    /// #2074).
    SetBusVolume { bus: String, volume: f64, fade: f64 },
    /// `set_bus_lowpass`: a mixer bus's own low-pass cutoff, Hz (20000 is
    /// open), by name (#1218), gliding over `fade` seconds in pitch.
    SetBusLowpass { bus: String, hz: f64, fade: f64 },
    /// `set_bus_reverb`: how much of a mixer bus is its reverb (0..1),
    /// reached over `fade` seconds, by name (#2077).
    SetBusReverb { bus: String, mix: f64, fade: f64 },
    /// `set_bus_echo`: the same of its echo.
    SetBusEcho { bus: String, mix: f64, fade: f64 },
    /// `set_audio_lowpass`: the master bus low-pass cutoff, gliding over
    /// `fade` seconds in pitch, held by the subsystem until `Stage::Sync`,
    /// where the last of a frame's is set.
    SetAudioLowpass { cutoff_hz: f32, fade: f64 },
    /// `set_listener_to_camera`: whether the listener goes where the frame
    /// is drawn from every frame, eye or no eye (#2098); off, it is a
    /// controller's eye where one placed it and a script's camera where
    /// none did. The scene's, until it ends.
    ListenerToCamera { on: bool },
    /// `play_audio`: start an entity's `audio_source` from its beginning,
    /// `autoplay` or not (#2069).
    PlayAudio { entity: EntityId },
    /// `stop_audio`: stop an entity's `audio_source`, fading over `fade`
    /// seconds, until `play_audio` starts it again (#2069).
    StopAudio { entity: EntityId, fade: f64 },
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
    /// Those sounds, oldest first, for `playing_sounds` (#2080).
    pub sounds: Vec<PlayingSound>,
    /// The sounds `audio_source`s and `audio_trigger`s play, for
    /// `playing_sounds(#{ kind: .. })` (#2101): sources by entity, then
    /// triggers' oldest first.
    pub heard: Vec<HeardSound>,
    /// How many sounds are sounding, every kind, for `sounds_playing`
    /// (#2070).
    pub sounding: usize,
    /// How many sounds have started since the run began, by the name each
    /// is kept under, for `sounds_started` (#2070).
    pub started: std::collections::BTreeMap<String, u64>,
}

impl SoundClock {
    /// How many times a sound `name` finds has started: the name as kept,
    /// or as a script plays it (`bell` for `audio/bell.ogg`, as
    /// `AudioEngine::resolve_sound` finds it); every sound for `""`.
    pub fn started_of(&self, name: &str) -> u64 {
        if name.is_empty() {
            return self.started.values().sum();
        }
        crate::engine::sound_names_for(name)
            .iter()
            .find_map(|n| self.started.get(n))
            .copied()
            .unwrap_or(0)
    }
}

/// The mixer as it was when the frame began (#2068), for the module's
/// readers: how loud the mix, each bus and each script's sound is, what
/// each bus is set to now and how many sounds play on it. The audio subsystem's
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
    /// Every `audio_source` with a sound started, and every
    /// `audio_trigger` with one playing, by entity (#2101).
    pub entities: HashMap<EntityId, SoundReadout>,
    /// Where the listener stood as the frame began; `None` before there
    /// is one (#2098).
    pub listener: Option<flint_core::Vec3>,
}

/// The main track's volume as the game set it (#2157), for
/// `bus_volume("master")`: [`AudioEngine::main_volume`](crate::engine::AudioEngine::main_volume)
/// as the frame began, beside [`MixReadout`] (a type of its own, so the
/// readout's literal stays as it was). `None` with no sound, where every
/// bus reads none too.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct MainVolume(pub(crate) Option<f64>);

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

/// One sound, as [`MixReadout`] has it: a script's, a source's or a
/// trigger's.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundReadout {
    /// The mixer's, after its volume, pitch and panning.
    pub level: Level,
    /// Where it is made, before distance, ears and bus (#2101).
    pub source: Level,
    pub volume: f64,
    pub pitch: f64,
    /// Its pitch times its Doppler shift: the rate the mixer plays it at
    /// (#2101).
    pub heard_pitch: f64,
    /// Seconds into its file; `None` until the mixer has said (the web).
    pub position: Option<f64>,
}

impl From<crate::engine::Reading> for SoundReadout {
    fn from(r: crate::engine::Reading) -> Self {
        Self {
            level: r.level,
            source: r.source,
            volume: r.volume,
            pitch: r.pitch,
            heard_pitch: r.heard_pitch,
            position: r.position,
        }
    }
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

/// A sound's level as a script reads it (#2101): [`level_map`]'s, and
/// `source_peak` / `source_rms` where it is made.
fn sound_level_map(r: Option<&SoundReadout>) -> rhai::Map {
    let (level, source) = r.map_or((Level::SILENCE, Level::SILENCE), |r| (r.level, r.source));
    let mut m = level_map(&level);
    m.insert(
        "source_peak".into(),
        Dynamic::from_float(source.peak() as f64),
    );
    m.insert(
        "source_rms".into(),
        Dynamic::from_float(source.rms() as f64),
    );
    m
}

const SOUND_LEVEL_NOTE: &str = "#{peak, rms, peak_left, peak_right, rms_left, rms_right, source_peak, source_rms}: as audio_level's, and source_peak and source_rms where the sound is made: its file over the last frame times its volume, before distance, ears and bus, so the same at any distance";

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

/// An `audio_source`'s or an `audio_trigger`'s sound, by entity (#2101).
fn entity_sound<'c>(call: &'c mut Call<'_>, id: EntityId) -> Option<&'c SoundReadout> {
    readout(call).entities.get(&id)
}

/// The mixer's buses as a script lists them (`audio_buses`, #2078): each
/// one's name and its parent's, in the mixer's order. The audio module's
/// state, set as the scene is built, sound or none.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BusTree(pub Vec<(String, String)>);

impl BusTree {
    /// `buses` as a script lists them: `master` is what the top ones hang
    /// off, as a manifest's `parent` says it.
    pub fn of(buses: &crate::Buses) -> Self {
        let entry = |(bus, decl): (crate::Bus, &crate::BusDecl)| {
            let parent = buses.parent_name(bus).unwrap_or(crate::bus::MAIN);
            (decl.name.clone(), parent.to_string())
        };
        Self(buses.iter().map(entry).collect())
    }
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
            "Play a sound, not placed in the world: a volume (0..1), or a map of any of volume, pitch, looping (until stop_sound), bus (sfx, music or one the game declares), send (a second bus it is sent to, a reverb's) and send_volume.",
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
            "Play a sound at a point: a volume, or a map of any of volume, pitch, looping, bus, group, send, send_volume, min_distance, max_distance, rolloff, doppler, max_same. doppler is 0 none, 1 physical; the project's [audio] doppler, 0, when unset. At most 4 placed one-shots of one sound play at once, at any pitch (flint.toml's [audio] oneshots_per_sound changes it): one more fades the oldest out over 50 ms. max_same: n makes room for n; play_sound and a loop have no cap.",
        )
        .arg("name", Str)
        .arg("x", Num)
        .arg("y", Num)
        .arg("z", Num)
        .arg("volume_or_opts", Any)
        .returns(Int, PLACED_NOTE)
        .run(|call, (name, x, y, z, last)| -> CallResult<i64> {
            // One arity, two shapes: before the builder these were two
            // overloads, a float volume and an options map
            let opts = volume_or_opts(call, "play_sound_at", &last, PLACE_KEYS)?;
            Ok(play_at(call, &name, (x, y, z), opts))
        });

        m.func(
            "play_sound_at",
            "Play a sound at a point, at a volume and a pitch multiplier. At most 4 placed one-shots of one sound play at once, as with play_sound_at's map, which takes max_same.",
        )
        .arg("name", Str)
        .arg("x", Num)
        .arg("y", Num)
        .arg("z", Num)
        .arg("volume", Num)
        .arg("pitch", Num)
        .returns(Int, PLACED_NOTE)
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
            "play_sound_on",
            "Play a sound on an entity, at full volume: placed where the entity is and following it every frame until the sound ends; a loop stops when the entity is gone.",
        )
        .arg("id", Entity)
        .arg("name", Str)
        .returns(Int, PLACED_NOTE)
        .run(|call, (id, name)| play_on(call, id, &name, SoundOpts::default()));

        m.func(
            "play_sound_on",
            "Play a sound on an entity, following it: a volume, or a map of any of play_sound_at's (volume, pitch, looping, bus, group, send, send_volume, min_distance, max_distance, rolloff, doppler, max_same).",
        )
        .arg("id", Entity)
        .arg("name", Str)
        .arg("volume_or_opts", Any)
        .returns(Int, PLACED_NOTE)
        .run(|call, (id, name, last)| -> CallResult<i64> {
            let opts = volume_or_opts(call, "play_sound_on", &last, PLACE_KEYS)?;
            Ok(play_on(call, id, &name, opts))
        });

        m.func(
            "set_sound_position",
            "Move a placed sound a script started (play_sound_at, play_sound_on) to a point, by its handle: it pans and fades from there, and is heard moving with Doppler on; one following an entity stops following it.",
        )
        .arg("handle", Int)
        .arg("x", Num)
        .arg("y", Num)
        .arg("z", Num)
        .run(|call, (h, x, y, z)| {
            let set = SoundCommand::SetSoundPosition {
                handle: h.max(0) as u64,
                position: (x, y, z),
            };
            queue(call, "set_sound_position", set);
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
            "Whether a sound a script started is still playing, by its handle, as the frame began: true from the frame after play_sound until it ends or is stopped. A capture (flint render --scripts) has no sound, so always false there; a playtest mixes on the game clock and answers as in play.",
        )
        .arg("handle", Int)
        .returns(
            Bool,
            "false for a sound that ended, was stopped or never started (an unknown name, no sound device, a one-shot placed out of earshot, the web before Begin) and for an unknown handle",
        )
        .run(|call, (h,)| u64::try_from(h).is_ok_and(|h| clock(call).playing.contains(&h)));

        m.func(
            "playing_sounds",
            "The sounds this run's scripts started that are still playing, as the frame began, oldest first: a loop whose handle a script lost among them.",
        )
        .returns(Array, PLAYING_NOTE)
        .run(|call, ()| playing(call, &SoundFilter::default(), &[SoundKind::Script]));

        m.func(
            "playing_sounds",
            "The playing sounds a filter map matches: any of bus, name, group, looping, placed, and kind: \"script\" (the default: sounds scripts started), \"source\" (audio_sources'), \"trigger\" (audio_triggers') or \"all\".",
        )
        .arg("filter", Map)
        .returns(Array, PLAYING_NOTE)
        .run(|call, (filter,)| {
            let mut filter = filter;
            let kinds = kinds_of(call, &mut filter);
            let (filter, _) = filter_of(call, "playing_sounds", &filter, FILTER_KEYS);
            playing(call, &filter, &kinds)
        });

        m.func(
            "stop_sounds",
            "Stop every sound this run's scripts started, whoever holds its handle.",
        )
        .run(|call, ()| {
            let stop = SoundCommand::StopSounds {
                filter: SoundFilter::default(),
                fade: 0.0,
            };
            queue(call, "stop_sounds", stop);
        });

        m.func(
            "stop_sounds",
            "Stop every sound scripts started that a map matches (any of bus, name, group, looping, placed), fading out over its fade seconds. A map naming a group stops the scene's sounds in it too: each audio_source of that group (until play_audio) and what an audio_trigger of that group is playing.",
        )
        .arg("filter", Map)
        .run(|call, (filter,)| {
            let (filter, fade) = filter_of(call, "stop_sounds", &filter, STOP_KEYS);
            queue(call, "stop_sounds", SoundCommand::StopSounds { filter, fade });
        });

        m.func(
            "stop_sound_group",
            "Stop every sound started in a group (play_sound's group option), without its handles: a script's, an audio_source's of that group (until play_audio) and what an audio_trigger of that group is playing.",
        )
        .arg("group", Str)
        .run(|call, (group,)| stop_group(call, &group, 0.0));

        m.func(
            "stop_sound_group",
            "Stop every sound started in a group, fading out over seconds.",
        )
        .arg("group", Str)
        .arg("fade", Num)
        .run(|call, (group, fade)| stop_group(call, &group, fade));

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
            "sounds_playing",
            "How many sounds are sounding, as the frame began: a script's, a source's, a trigger's, the music's stems left out. In a headless playtest the mix runs on the game clock, so this counts there too.",
        )
        .returns(Int, "0 with no sound (a capture, flint render --scripts)")
        .run(|call, ()| clock(call).sounding as i64);

        m.func(
            "sounds_started",
            "How many sounds have started since the run began, every kind, as the frame began.",
        )
        .returns(Int, "0 with no sound")
        .run(|call, ()| clock(call).started_of("") as i64);

        m.func(
            "sounds_started",
            "How many times a sound has started since the run began, by its name as play_sound takes it (\"bell\" finds audio/bell.ogg), as the frame began.",
        )
        .arg("name", Str)
        .returns(Int, "0 for a sound never started, and with no sound")
        .run(|call, (name,)| clock(call).started_of(&name) as i64);

        m.func(
            "play_audio",
            "Start the entity's audio_source from its beginning, a loop or a one-shot: one with autoplay = false, or one playing, which starts over. audio_position reads from 0 once it is mixed.",
        )
        .arg("id", Entity)
        .run(|call, (id,)| play_source(call, id));

        m.func(
            "stop_audio",
            "Stop the entity's audio_source until play_audio starts it again.",
        )
        .arg("id", Entity)
        .run(|call, (id,)| stop_source(call, id, 0.0));

        m.func(
            "stop_audio",
            "Stop the entity's audio_source, fading out over seconds, until play_audio starts it again.",
        )
        .arg("id", Entity)
        .arg("fade", Num)
        .run(|call, (id, fade)| stop_source(call, id, fade));

        m.func(
            "audio_output_latency",
            "How long after it is mixed a sound is heard, where the platform says (the browser).",
        )
        .returns(Num, "seconds; -1.0 where it isn't known (the desktop)")
        .run(|call, ()| clock(call).output_latency.unwrap_or(-1.0));

        m.func(
            "audio_buses",
            "Every mixer bus, in the mixer's order (a bus comes after its parent): sfx, music, the game's from flint.toml's [audio.buses], then the scene's own.",
        )
        .returns(
            Array,
            "a map for each: name, and parent (the bus it hangs off, or \"master\" for the main track)",
        )
        .run(|call, ()| {
            let tree = call.ctx().module_state.get_mut::<BusTree>();
            let bus = |(name, parent): &(String, String)| {
                let mut map = rhai::Map::new();
                map.insert("name".into(), name.into());
                map.insert("parent".into(), parent.into());
                Dynamic::from_map(map)
            };
            tree.0.iter().map(bus).collect::<rhai::Array>()
        });

        m.func(
            "set_bus_volume",
            "A mixer bus's volume (0 mutes, 1 is unity), by name: sfx, music or one the game declares in [audio.buses] (flint.toml, or the scene); it scales the bus's children too.",
        )
        .arg("bus", Str)
        .arg("volume", Num)
        .run(|call, (bus, volume)| set_bus_volume(call, &bus, volume, 0.0));

        m.func(
            "set_bus_volume",
            "Fade a mixer bus's volume (0 mutes, 1 is unity) over seconds, by name, evenly in decibels: the mixer runs the fade, so it never steps with the frame. It multiplies with the player's volume and a duck.",
        )
        .arg("bus", Str)
        .arg("volume", Num)
        .arg("fade", Num)
        .run(|call, (bus, volume, fade)| set_bus_volume(call, &bus, volume, fade));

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
        .run(|call, (bus, cutoff_hz)| set_bus_lowpass(call, &bus, cutoff_hz, 0.0));

        m.func(
            "set_bus_lowpass",
            "Glide a mixer bus's own low-pass to a cutoff in Hz (20000 for none) over seconds, by name, evenly in pitch: 20000 to 500 passes 3200 half-way.",
        )
        .arg("bus", Str)
        .arg("cutoff_hz", Num)
        .arg("fade", Num)
        .run(|call, (bus, cutoff_hz, fade)| set_bus_lowpass(call, &bus, cutoff_hz, fade));

        m.func(
            "set_bus_reverb",
            "How much of what is heard on a mixer bus is its reverb, by name: 0 none, 1 nothing else, held until changed. The room is the bus's reverb in flint.toml, or a hall.",
        )
        .arg("bus", Str)
        .arg("mix", Num)
        .run(|call, (bus, mix)| set_reverb(call, &bus, mix, 0.0));

        m.func(
            "set_bus_reverb",
            "Fade how much of a mixer bus is its reverb (0..1), by name, over seconds: up on walking into the cave.",
        )
        .arg("bus", Str)
        .arg("mix", Num)
        .arg("fade", Num)
        .run(|call, (bus, mix, fade)| set_reverb(call, &bus, mix, fade));

        m.func(
            "set_bus_echo",
            "How much of what is heard on a mixer bus is its echo, by name: 0 none, 1 nothing else, held until changed. Its time and feedback are the bus's echo in flint.toml.",
        )
        .arg("bus", Str)
        .arg("mix", Num)
        .run(|call, (bus, mix)| set_echo(call, &bus, mix, 0.0));

        m.func(
            "set_bus_echo",
            "Fade how much of a mixer bus is its echo (0..1), by name, over seconds.",
        )
        .arg("bus", Str)
        .arg("mix", Num)
        .arg("fade", Num)
        .run(|call, (bus, mix, fade)| set_echo(call, &bus, mix, fade));

        m.func(
            "set_audio_lowpass",
            "The master bus low-pass cutoff in Hz (20000 for none), held until changed.",
        )
        .arg("cutoff_hz", Num)
        .run(|call, (cutoff_hz,)| set_audio_lowpass(call, cutoff_hz, 0.0));

        m.func(
            "set_audio_lowpass",
            "Glide the master bus low-pass to a cutoff in Hz (20000 for none) over seconds, evenly in pitch, held until changed.",
        )
        .arg("cutoff_hz", Num)
        .arg("fade", Num)
        .run(|call, (cutoff_hz, fade)| set_audio_lowpass(call, cutoff_hz, fade));

        m.func(
            "set_listener_to_camera",
            "Whether the listener goes where the frame is drawn from, every frame, for the rest of the scene: true puts the ears on the camera even while a first-person player's eye is placed (a cutscene, a tour, a fixed view); false, how a scene starts, keeps them on that eye while there is one (a third-person camera's ears stay on the character) and on a script's camera only where there is none.",
        )
        .arg("on", Bool)
        .run(|call, (on,)| {
            queue(
                call,
                "set_listener_to_camera",
                SoundCommand::ListenerToCamera { on },
            )
        });

        declare_readers(m);
    }
}

fn set_bus_volume(call: &mut Call<'_>, bus: &str, volume: f64, fade: f64) {
    let set = SoundCommand::SetBusVolume {
        bus: bus.to_string(),
        volume: volume.max(0.0),
        fade,
    };
    queue(call, "set_bus_volume", set);
}

fn set_bus_lowpass(call: &mut Call<'_>, bus: &str, hz: f64, fade: f64) {
    let set = SoundCommand::SetBusLowpass {
        bus: bus.to_string(),
        hz,
        fade,
    };
    queue(call, "set_bus_lowpass", set);
}

fn set_audio_lowpass(call: &mut Call<'_>, cutoff_hz: f64, fade: f64) {
    let set = SoundCommand::SetAudioLowpass {
        cutoff_hz: cutoff_hz as f32,
        fade,
    };
    queue(call, "set_audio_lowpass", set);
}

const PLAYING_NOTE: &str = "an array of maps #{ kind, handle, name, bus, group, looping, placed, seconds, owner, entity }: a script's has kind \"script\", group () when none, seconds since it started, owner the entity whose script started it and entity (); a source's or a trigger's (kind \"source\" or \"trigger\") has its entity, its file as name, culled, and handle, group, seconds and owner (); a playtest lists what a mixer would play; empty in a capture and with no sound device";

/// `playing_sounds`: the frame's account, filtered; scripts' sounds unless
/// `kinds` names others (#2101).
fn playing(call: &mut Call<'_>, filter: &SoundFilter, kinds: &[SoundKind]) -> rhai::Array {
    let clock = clock(call);
    let scripts = clock
        .sounds
        .iter()
        .filter(|_| kinds.contains(&SoundKind::Script))
        .filter(|s| filter.matches(s))
        .map(|s| Dynamic::from_map(s.to_map()));
    let others = clock
        .heard
        .iter()
        .filter(|s| kinds.contains(&s.kind))
        .filter(|s| filter.matches_heard(s))
        .map(|s| Dynamic::from_map(s.to_map()));
    scripts.chain(others).collect()
}

/// A `playing_sounds` filter's `kind` (#2101), taken out of the map before
/// the rest is read as `stop_sounds` reads it.
fn kinds_of(call: &mut Call<'_>, map: &mut rhai::Map) -> Vec<SoundKind> {
    let Some(value) = map.remove("kind") else {
        return vec![SoundKind::Script];
    };
    let word = value
        .read_lock::<rhai::ImmutableString>()
        .map(|s| s.to_string());
    match word.as_deref() {
        Some("script") => vec![SoundKind::Script],
        Some("source") => vec![SoundKind::Source],
        Some("trigger") => vec![SoundKind::Trigger],
        Some("all") => vec![SoundKind::Script, SoundKind::Source, SoundKind::Trigger],
        _ => {
            let problem = OptsProblem {
                key: "kind".into(),
                why: format!("should be {KINDS}"),
            };
            warn_opts(call.ctx(), "playing_sounds", problem);
            vec![SoundKind::Script]
        }
    }
}

/// A filter map's filter and fade; its problems warn once per function
/// and key, as a sound's opts do.
fn filter_of(
    call: &mut Call<'_>,
    func: &'static str,
    map: &rhai::Map,
    keys: &[&str],
) -> (SoundFilter, f64) {
    let (filter, fade, problems) = SoundFilter::from_map(map, keys);
    for p in problems {
        warn_opts(call.ctx(), func, p);
    }
    (filter, fade)
}

fn stop_group(call: &mut Call<'_>, group: &str, fade: f64) {
    let stop = SoundCommand::StopSoundGroup {
        group: group.to_string(),
        fade: fade.max(0.0),
    };
    queue(call, "stop_sound_group", stop);
}

/// What a script reads back from the mixer (#2068), as the frame began.
fn declare_readers(m: &mut Module<'_>) {
    m.func(
        "listener_position",
        "Where the listener stood as the frame began: the place placed sounds are heard from (set_listener_to_camera says which camera's that is).",
    )
    .returns(
        Any,
        "#{x, y, z}; () before there is a listener and with no sound",
    )
    .run(|call, ()| {
        readout(call)
            .listener
            .map(|at| {
                let mut m = rhai::Map::new();
                m.insert("x".into(), Dynamic::from_float(at.x as f64));
                m.insert("y".into(), Dynamic::from_float(at.y as f64));
                m.insert("z".into(), Dynamic::from_float(at.z as f64));
                Dynamic::from_map(m)
            })
            .unwrap_or(Dynamic::UNIT)
    });

    m.func(
        "audio_level",
        "How loud everything heard is: the main track, after the master low-pass, as the mixer measured it over the last frame.",
    )
    .returns(Map, LEVEL_NOTE)
    .run(|call, ()| level_map(&readout(call).main));

    m.func(
        "bus_level",
        "How loud a bus is, by name, as the mixer measured it over the last frame: after its volume (the player's, a duck and a hold included) and its low-pass, echo and reverb, with the buses under it.",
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
    .returns(Map, SOUND_LEVEL_NOTE)
    .run(|call, (h,)| sound_level_map(sound(call, h)));

    m.func(
        "audio_level",
        "How loud the sound an entity's audio_source plays is (or the sounds its audio_trigger plays now, together), as the mixer measured it over the last frame: after its volume, pitch and panning (distance and ears), before its bus; and how loud it is where it is made.",
    )
    .arg("id", Entity)
    .returns(Map, "as sound_level's; silence for an entity playing nothing")
    .or_return(sound_level_map(None))
    .run(|call, (id,)| sound_level_map(entity_sound(call, id)));

    m.func(
        "bus_volume",
        "A bus's volume as the game set it (set_bus_volume's, before the player's own and a duck), by name; master is the main track's.",
    )
    .arg("bus", Str)
    .returns(Num, "0 mutes, 1 is unity; -1.0 for no bus")
    .run(|call, (name,)| {
        if name == crate::bus::MAIN {
            let main = call.ctx().module_state.get_mut::<MainVolume>();
            return main.0.unwrap_or(-1.0);
        }
        bus(call, "bus_volume", &name).map_or(-1.0, |b| b.volume)
    });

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
        "sound_heard_pitch",
        "The rate the mixer plays a sound a script started at, by its handle: its pitch times its Doppler shift (a placed sound moving against the listener), as sent to the mixer this frame.",
    )
    .arg("handle", Int)
    .returns(Num, "a playback-rate multiplier; -1.0 for a sound that isn't playing")
    .run(|call, (h,)| sound(call, h).map_or(-1.0, |s| s.heard_pitch));

    m.func(
        "audio_volume",
        "The volume (0..1) of an entity's audio_source as set, before distance; for an audio_trigger, its newest sound's (an impact's share in it).",
    )
    .arg("id", Entity)
    .returns(Num, "0..1; -1.0 for an entity playing nothing")
    .or_return(-1.0_f64)
    .run(|call, (id,)| entity_sound(call, id).map_or(-1.0, |s| s.volume));

    m.func(
        "audio_pitch",
        "The pitch of an entity's audio_source as set (a playback-rate multiplier, which a Doppler shift multiplies); for an audio_trigger, its newest sound's.",
    )
    .arg("id", Entity)
    .returns(Num, "-1.0 for an entity playing nothing")
    .or_return(-1.0_f64)
    .run(|call, (id,)| entity_sound(call, id).map_or(-1.0, |s| s.pitch));

    m.func(
        "audio_heard_pitch",
        "The rate the mixer plays an entity's audio_source at (for an audio_trigger, its newest sound): its pitch times its Doppler shift, as sent to the mixer this frame.",
    )
    .arg("id", Entity)
    .returns(Num, "a playback-rate multiplier; -1.0 for an entity playing nothing")
    .or_return(-1.0_f64)
    .run(|call, (id,)| entity_sound(call, id).map_or(-1.0, |s| s.heard_pitch));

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

    // sounds_playing() is #2070's, declared beside sounds_started: it
    // counts on the game clock in a playtest too. This is its bus form.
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
    let owner = call.ctx().current_entity;
    let play = SoundCommand::PlaySound {
        handle,
        name,
        play,
        owner,
    };
    queue(call, "play_sound", play);
    handle as i64
}

fn play_at(call: &mut Call<'_>, name: &str, position: (f64, f64, f64), o: SoundOpts) -> i64 {
    let handle = next_handle();
    let owner = call.ctx().current_entity;
    let play = SoundCommand::PlaySoundAt {
        handle,
        name: name.to_string(),
        owner,
        position,
        play: o.play,
        distances: o.distances,
        rolloff: o.rolloff,
        doppler: o.doppler,
        max_same: o.max_same,
    };
    queue(call, "play_sound_at", play);
    handle as i64
}

/// `play_sound_on` (#2075): the subsystem places it where `entity` is.
fn play_on(call: &mut Call<'_>, entity: EntityId, name: &str, o: SoundOpts) -> i64 {
    let handle = next_handle();
    let owner = call.ctx().current_entity;
    let play = SoundCommand::PlaySoundOn {
        handle,
        entity,
        name: name.to_string(),
        owner,
        play: o.play,
        distances: o.distances,
        rolloff: o.rolloff,
        doppler: o.doppler,
        max_same: o.max_same,
    };
    queue(call, "play_sound_on", play);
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

/// `play_audio` (#2069).
fn play_source(call: &mut Call<'_>, entity: EntityId) {
    queue(call, "play_audio", SoundCommand::PlayAudio { entity });
}

/// `stop_audio` (#2069).
fn stop_source(call: &mut Call<'_>, entity: EntityId, fade: f64) {
    let fade = if fade.is_finite() { fade.max(0.0) } else { 0.0 };
    queue(call, "stop_audio", SoundCommand::StopAudio { entity, fade });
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

/// A mix's fade, seconds: none for anything not a number, an hour at most.
fn mix_fade(fade: f64) -> f64 {
    if fade.is_nan() {
        return 0.0;
    }
    fade.clamp(0.0, 3600.0)
}

fn set_reverb(call: &mut Call<'_>, bus: &str, mix: f64, fade: f64) {
    let set = SoundCommand::SetBusReverb {
        bus: bus.to_string(),
        mix,
        fade: mix_fade(fade),
    };
    queue(call, "set_bus_reverb", set);
}

fn set_echo(call: &mut Call<'_>, bus: &str, mix: f64, fade: f64) {
    let set = SoundCommand::SetBusEcho {
        bus: bus.to_string(),
        mix,
        fade: mix_fade(fade),
    };
    queue(call, "set_bus_echo", set);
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
    /// The Doppler factor (#2075); `None` is the project's.
    pub doppler: Option<f64>,
    /// `max_same`: a whole number, 1 or more (#2073).
    pub max_same: Option<usize>,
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
                "bus" | "send" => match value.read_lock::<rhai::ImmutableString>() {
                    Some(bus) if !bus.is_empty() => match key {
                        "bus" => o.play.bus = bus.to_string(),
                        _ => o.play.send = bus.to_string(),
                    },
                    _ => problem(
                        key,
                        "should be a bus's name (sfx, music or the game's)".into(),
                    ),
                },
                "max_same" => match value.as_int() {
                    Ok(n) if n >= 1 => o.max_same = Some(n as usize),
                    _ => problem(key, "should be a whole number, 1 or more".into()),
                },
                "group" => match value.read_lock::<rhai::ImmutableString>() {
                    Some(group) if !group.is_empty() => o.play.group = Some(group.to_string()),
                    _ => problem(key, "should be a group's name, a string".into()),
                },
                _ => {
                    let Some(v) = number(value) else {
                        problem(key, "should be a number".into());
                        continue;
                    };
                    match key {
                        "volume" => o.play.volume = v,
                        "pitch" => o.play.pitch = v,
                        "send_volume" => o.play.send_volume = v,
                        "min_distance" => min = Some(v as f32),
                        "max_distance" => max = Some(v as f32),
                        "doppler" => o.doppler = Some(v),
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
            S::PlaySoundOn { .. } => "play_sound_on",
            S::SetSoundPosition { .. } => "set_sound_position",
            S::StopSound { .. } => "stop_sound",
            S::StopSounds { .. } => "stop_sounds",
            S::StopSoundGroup { .. } => "stop_sound_group",
            S::SetSoundVolume { .. } => "set_sound_volume",
            S::SetSoundPitch { .. } => "set_sound_pitch",
            S::SetBusVolume { .. } => "set_bus_volume",
            S::SetBusLowpass { .. } => "set_bus_lowpass",
            S::SetBusReverb { .. } => "set_bus_reverb",
            S::SetBusEcho { .. } => "set_bus_echo",
            S::SetAudioLowpass { .. } => "set_audio_lowpass",
            S::PlayAudio { .. } => "play_audio",
            S::StopAudio { .. } => "stop_audio",
            S::ListenerToCamera { .. } => "set_listener_to_camera",
        }
    }

    /// #2098: `set_listener_to_camera` queues the scene's word for the
    /// subsystem, and `listener_position` reads where the ears stood as
    /// the frame began: `()` until a sound placed them.
    #[test]
    fn a_script_says_where_the_listener_goes_and_reads_where_it_is() {
        let mut s = system();
        let _: () = eval(
            &mut s,
            "set_listener_to_camera(true); set_listener_to_camera(false)",
        );
        assert_eq!(
            sounds(&mut s),
            [
                SoundCommand::ListenerToCamera { on: true },
                SoundCommand::ListenerToCamera { on: false }
            ]
        );
        assert!(eval::<Dynamic>(&mut s, "listener_position()").is_unit());
        s.set_module_state(MixReadout {
            listener: Some(flint_core::Vec3::new(30.0, 1.5, -2.0)),
            ..MixReadout::default()
        });
        let at: rhai::Map = eval(&mut s, "listener_position()");
        let get = |k: &str| at[k].as_float().unwrap();
        assert_eq!((get("x"), get("y"), get("z")), (30.0, 1.5, -2.0));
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

    /// #2078: a script lists the buses, each after its parent, and a system
    /// nothing has told of any lists none.
    #[test]
    fn audio_buses_lists_each_bus_and_its_parent() {
        let mut s = system();
        assert_eq!(eval::<i64>(&mut s, "audio_buses().len()"), 0);
        let project = crate::Buses::from_manifest(
            &"[audio.buses.ui]\nparent = \"sfx\"\n".parse().unwrap(),
            "flint.toml",
        )
        .unwrap();
        let scene = "[audio.buses.bells]\nparent = \"world\"\n[audio.buses.world]\n";
        let all = project
            .with_scene(&scene.parse().unwrap(), "a.scene.toml")
            .unwrap()
            .unwrap()
            .all;
        s.set_module_state(BusTree::of(&all));
        let listed: String = eval(
            &mut s,
            r#"
            let out = "";
            for b in audio_buses() { out += `${b.name}<${b.parent} `; }
            out
            "#,
        );
        assert_eq!(
            listed,
            "sfx<master music<master ui<sfx world<master bells<world "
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
            SoundCommand::PlaySound { handle, name, play, .. }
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

    /// #2077: a bus's reverb and echo turned up, over a fade or at once,
    /// and a sound's send in its opts.
    #[test]
    fn a_script_turns_a_room_up_and_sends_a_sound_to_one() {
        let mut s = system();
        s.rhai_engine_mut()
            .run(
                r#"
                set_bus_reverb("sfx", 0.4, 2);
                set_bus_reverb("sfx", 0);
                set_bus_echo("shore", 1, -3.0);
                play_sound("drip", #{ send: "hall", send_volume: 0.4 });
                play_sound_at("horn", 1, 2, 3, #{ send: "shore", max_distance: 900 });
                "#,
            )
            .unwrap();
        let cmds = sounds(&mut s);
        let reverb = |mix, fade| SoundCommand::SetBusReverb {
            bus: "sfx".into(),
            mix,
            fade,
        };
        assert_eq!(cmds[0], reverb(0.4, 2.0));
        assert_eq!(cmds[1], reverb(0.0, 0.0));
        let echo = SoundCommand::SetBusEcho {
            bus: "shore".into(),
            mix: 1.0,
            fade: 0.0,
        };
        assert_eq!(cmds[2], echo);
        assert!(matches!(&cmds[3], SoundCommand::PlaySound { play, .. }
            if play.send == "hall" && play.send_volume == 0.4 && play.bus == "sfx"));
        assert!(matches!(&cmds[4], SoundCommand::PlaySoundAt { play, .. }
            if play.send == "shore" && play.send_volume == 1.0));
        let map: rhai::Map = eval(&mut s, r#"#{ send: 3, send_volume: "loud" }"#);
        let (o, problems) = SoundOpts::from_map(&map, PLAY_KEYS);
        assert_eq!(o.play, SoundPlay::default());
        assert_eq!(problems.len(), 2);
    }

    /// #2080: `play_sound` takes a group and says who asked; `playing_sounds`
    /// reads the account the host hands over, filtered by a map; and the
    /// stops by filter and group are commands naming what to stop.
    #[test]
    fn playing_sounds_lists_the_account_and_the_stops_name_what_they_stop() {
        let mut s = system();
        let _: i64 = eval(
            &mut s,
            r#"play_sound_at("rain", 1, 2, 3, #{ looping: true, group: "dock" })"#,
        );
        match &sounds(&mut s)[0] {
            SoundCommand::PlaySoundAt { play, .. } => {
                assert_eq!(play.group.as_deref(), Some("dock"));
                assert!(play.looping);
            }
            other => panic!("{other:?}"),
        }
        let names = |s: &mut ScriptSystem, src: &str| -> Vec<String> {
            let found: rhai::Array = eval(s, src);
            found.iter().map(|n| n.to_string()).collect()
        };
        assert!(
            names(&mut s, "playing_sounds().map(|s| s.name)").is_empty(),
            "no host has handed an account over: a capture's"
        );

        let sound =
            |handle: u64, name: &str, bus: &str, group: Option<&str>, looping: bool| PlayingSound {
                handle,
                name: name.into(),
                bus: bus.into(),
                group: group.map(str::to_string),
                looping,
                placed: handle == 2,
                seconds: handle as f64 * 0.5,
                owner: EntityId(7),
            };
        s.set_module_state(SoundClock {
            sounds: vec![
                sound(1, "rain", "ambience", Some("dock"), true),
                sound(2, "audio/wind.ogg", "ambience", Some("dock"), true),
                sound(3, "click", "sfx", None, false),
                sound(4, "rain", "sfx", None, true),
            ],
            ..SoundClock::default()
        });
        assert_eq!(
            names(&mut s, "playing_sounds().map(|s| s.name)"),
            ["rain", "audio/wind.ogg", "click", "rain"]
        );
        assert_eq!(
            names(
                &mut s,
                r#"playing_sounds(#{ looping: true, bus: "ambience" }).map(|s| s.name)"#
            ),
            ["rain", "audio/wind.ogg"]
        );
        assert_eq!(
            names(
                &mut s,
                r#"playing_sounds(#{ name: "wind" }).map(|s| s.name)"#
            ),
            ["audio/wind.ogg"],
            "a stem finds its file"
        );
        assert_eq!(
            names(
                &mut s,
                "playing_sounds(#{ placed: false, looping: false }).map(|s| s.name)"
            ),
            ["click"]
        );
        let wind: rhai::Map = eval(&mut s, "playing_sounds()[1]");
        let field = |k: &str| wind[k].to_string();
        assert_eq!(
            [
                field("handle"),
                field("bus"),
                field("group"),
                field("placed"),
                field("seconds"),
                field("owner")
            ],
            ["2", "ambience", "dock", "true", "1.0", "7"]
        );
        let click: rhai::Map = eval(&mut s, "playing_sounds()[2]");
        assert!(click["group"].is_unit(), "no group: ()");

        s.rhai_engine_mut()
            .run(
                r#"
                stop_sounds();
                stop_sounds(#{ group: "dock", looping: true, fade: 1.5 });
                stop_sound_group("dock");
                stop_sound_group("menu", 0.5);
                playing_sounds(#{ loud: true, looping: 1 });
                "#,
            )
            .unwrap();
        let stops: Vec<String> = sounds(&mut s).iter().map(|c| format!("{c:?}")).collect();
        let dock = SoundFilter {
            group: Some("dock".into()),
            looping: Some(true),
            ..SoundFilter::default()
        };
        assert_eq!(
            stops,
            [
                format!(
                    "StopSounds {{ filter: {:?}, fade: 0.0 }}",
                    SoundFilter::default()
                ),
                format!("StopSounds {{ filter: {dock:?}, fade: 1.5 }}"),
                "StopSoundGroup { group: \"dock\", fade: 0.0 }".to_string(),
                "StopSoundGroup { group: \"menu\", fade: 0.5 }".to_string(),
            ]
        );
        let map: rhai::Map = eval(&mut s, r#"#{ loud: true, looping: 1, name: 3 }"#);
        let (_, _, problems) = SoundFilter::from_map(&map, FILTER_KEYS);
        let mut keys: Vec<&str> = problems.iter().map(|p| p.key.as_str()).collect();
        keys.sort();
        assert_eq!(
            keys,
            ["looping", "loud", "name"],
            "each named, the call goes on"
        );
    }

    /// #2101: `playing_sounds` lists sources' and triggers' sounds when its
    /// filter's `kind` asks, and the scripts' alone when it doesn't, so a
    /// filter means what it meant before.
    #[test]
    fn playing_sounds_lists_sources_and_triggers_by_kind() {
        let mut s = system();
        let heard = |kind, entity, name: &str, looping| HeardSound {
            kind,
            entity: EntityId(entity),
            name: name.into(),
            bus: "sfx".into(),
            group: (kind == SoundKind::Trigger).then(|| "dock".to_string()),
            looping,
            placed: true,
            culled: false,
        };
        s.set_module_state(SoundClock {
            sounds: vec![PlayingSound {
                handle: 1,
                name: "bell".into(),
                bus: "sfx".into(),
                group: Some("dock".into()),
                looping: false,
                placed: false,
                seconds: 0.5,
                owner: EntityId(7),
            }],
            heard: vec![
                heard(SoundKind::Source, 3, "audio/sea.ogg", true),
                heard(SoundKind::Trigger, 4, "audio/knock.ogg", false),
            ],
            ..SoundClock::default()
        });
        let kinds = |s: &mut ScriptSystem, src: &str| -> Vec<String> {
            let found: rhai::Array = eval(s, src);
            found.iter().map(|n| n.to_string()).collect()
        };
        assert_eq!(
            kinds(&mut s, "playing_sounds().map(|s| s.kind)"),
            ["script"]
        );
        assert_eq!(
            kinds(&mut s, r#"playing_sounds(#{ bus: "sfx" }).map(|s| s.kind)"#),
            ["script"],
            "a filter without kind means the scripts' sounds, as before"
        );
        assert_eq!(
            kinds(
                &mut s,
                r#"playing_sounds(#{ kind: "all" }).map(|s| s.kind)"#
            ),
            ["script", "source", "trigger"]
        );
        assert_eq!(
            kinds(
                &mut s,
                r#"playing_sounds(#{ kind: "all", looping: true }).map(|s| s.name)"#
            ),
            ["audio/sea.ogg"]
        );
        assert_eq!(
            kinds(
                &mut s,
                r#"playing_sounds(#{ kind: "source", name: "sea" }).map(|s| s.entity)"#
            ),
            ["3"],
            "a stem finds its file; the entity reads it back"
        );
        assert_eq!(
            kinds(
                &mut s,
                r#"playing_sounds(#{ kind: "all", group: "dock" }).map(|s| s.kind)"#
            ),
            ["script", "trigger"],
            "a group finds a trigger's sound by its component's group (#2102)"
        );
        assert!(
            kinds(
                &mut s,
                r#"playing_sounds(#{ kind: "source", group: "dock" })"#
            )
            .is_empty(),
            "the sea is in no group"
        );
        let sea: rhai::Map = eval(&mut s, r#"playing_sounds(#{ kind: "source" })[0]"#);
        assert!(sea["group"].is_unit());
        let knock: rhai::Map = eval(&mut s, r#"playing_sounds(#{ kind: "trigger" })[0]"#);
        assert_eq!(knock["group"].clone().into_string().unwrap(), "dock");
        assert!(knock["handle"].is_unit() && knock["owner"].is_unit());
        assert_eq!(knock["entity"].as_int().unwrap(), 4);
        let bell: rhai::Map = eval(&mut s, "playing_sounds()[0]");
        assert!(bell["entity"].is_unit());
        assert_eq!(
            kinds(
                &mut s,
                r#"playing_sounds(#{ kind: "everything" }).map(|s| s.kind)"#
            ),
            ["script"],
            "a kind that is none warns and lists the scripts'"
        );
    }

    /// #2101: a script's sound reads its level at the source and the pitch
    /// it is heard at from the frame's readout; an entity playing nothing
    /// (here, none at all: the readers by entity are held live by
    /// flint-player's `script_source_meter_tests`) reads silence and -1.
    #[test]
    fn a_sounds_source_level_and_heard_pitch_are_read_back() {
        let mut s = system();
        let level = |v: f32| Level {
            peak: [v; 2],
            rms: [v / 2.0; 2],
        };
        let mut r = MixReadout::default();
        r.sounds.insert(
            1,
            SoundReadout {
                level: level(0.1),
                source: level(0.5),
                volume: 0.5,
                pitch: 1.0,
                heard_pitch: 1.06,
                position: Some(0.25),
            },
        );
        s.set_module_state(r);
        let read: rhai::Map = eval(&mut s, "sound_level(1)");
        let n = |k: &str| read[k].as_float().unwrap();
        assert!((n("peak") - 0.1).abs() < 1e-6, "{read:?}");
        assert!((n("source_peak") - 0.5).abs() < 1e-6, "{read:?}");
        assert!((n("source_rms") - 0.25).abs() < 1e-6, "{read:?}");
        assert_eq!(eval::<f64>(&mut s, "sound_pitch(1)"), 1.0);
        assert!((eval::<f64>(&mut s, "sound_heard_pitch(1)") - 1.06).abs() < 1e-9);
        assert_eq!(eval::<f64>(&mut s, "sound_heard_pitch(2)"), -1.0);
        let none: rhai::Map = eval(&mut s, "audio_level(9)");
        assert_eq!(none["source_rms"].as_float().unwrap(), 0.0);
        assert_eq!(eval::<f64>(&mut s, "audio_heard_pitch(9)"), -1.0);
        assert_eq!(eval::<f64>(&mut s, "audio_volume(9)"), -1.0);
        let main: rhai::Map = eval(&mut s, "audio_level()");
        assert!(!main.contains_key("source_rms"), "the mix has no source");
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

    /// `max_same` (#2073) is `play_sound_at`'s: a whole number, 1 or more,
    /// carried to the command; unsaid, the engine's number. `play_sound`
    /// has no cap and refuses the key.
    #[test]
    fn max_same_reaches_the_command_and_is_a_whole_number() {
        let mut s = system();
        s.rhai_engine_mut()
            .run(
                r#"
                play_sound_at("bell", 0, 0, 0, #{ max_same: 8, pitch: 1.5 });
                play_sound_at("bell", 0, 0, 0, #{ pitch: 1.5 });
                play_sound_at("bell", 0, 0, 0, 1.0);
                "#,
            )
            .unwrap();
        let got: Vec<Option<usize>> = sounds(&mut s)
            .into_iter()
            .map(|c| match c {
                SoundCommand::PlaySoundAt { max_same, .. } => max_same,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(got, [Some(8), None, None]);

        let mut s = system();
        for (opts, keys) in [
            ("#{ max_same: 0 }", PLACE_KEYS),
            ("#{ max_same: 2.5 }", PLACE_KEYS),
            ("#{ max_same: \"all\" }", PLACE_KEYS),
            ("#{ max_same: 8 }", PLAY_KEYS),
        ] {
            let map: rhai::Map = eval(&mut s, opts);
            let (o, problems) = SoundOpts::from_map(&map, keys);
            assert_eq!(o.max_same, None, "{opts}");
            assert_eq!(problems.len(), 1, "{opts}");
            assert_eq!(problems[0].key, "max_same");
        }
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

    /// #2069: `play_audio` and `stop_audio` name an entity's source; a
    /// fade is never negative, and an id that names no entity queues
    /// nothing.
    #[test]
    fn play_audio_and_stop_audio_name_a_source() {
        let mut s = system();
        let mut world = flint_ecs::FlintWorld::new();
        let horn = world.spawn("horn").unwrap();
        let id = horn.raw() as i64;
        let line = format!(
            "play_audio({id}); stop_audio({id}); stop_audio({id}, 1.5); stop_audio({id}, -2); \
             play_audio({});",
            id + 99
        );
        s.with_world(&mut world, |engine| engine.run(&line))
            .unwrap();
        assert_eq!(
            sounds(&mut s),
            [
                SoundCommand::PlayAudio { entity: horn },
                SoundCommand::StopAudio {
                    entity: horn,
                    fade: 0.0
                },
                SoundCommand::StopAudio {
                    entity: horn,
                    fade: 1.5
                },
                SoundCommand::StopAudio {
                    entity: horn,
                    fade: 0.0
                },
            ]
        );
    }

    /// #2075: `play_sound_on` names its entity and takes `play_sound_at`'s
    /// options, `doppler` among them; `set_sound_position` names a handle.
    #[test]
    fn play_sound_on_and_set_sound_position_queue_what_they_say() {
        let mut s = system();
        let mut world = flint_ecs::FlintWorld::new();
        let car = world.spawn("car").unwrap();
        let h: i64 = {
            let src = format!(
                "let h = play_sound_on({}, \"hum\", #{{ looping: true, doppler: 1 }}); \
                 play_sound_on({}, \"tap\"); \
                 play_sound_at(\"bell\", 0, 0, 0, #{{ doppler: 0.5 }}); \
                 set_sound_position(h, 1, 2, 3); h",
                car.raw(),
                car.raw()
            );
            s.with_world(&mut world, |engine| engine.eval::<i64>(&src))
                .expect("it runs")
        };
        let cmds = sounds(&mut s);
        assert!(matches!(&cmds[0],
            SoundCommand::PlaySoundOn { handle, entity, name, play, doppler, .. }
                if *handle == h as u64 && *entity == car && name == "hum"
                    && play.looping && *doppler == Some(1.0)));
        assert!(matches!(&cmds[1],
            SoundCommand::PlaySoundOn { doppler: None, play, .. } if *play == SoundPlay::default()));
        assert!(
            matches!(&cmds[2], SoundCommand::PlaySoundAt { doppler: Some(d), .. } if *d == 0.5)
        );
        assert_eq!(
            cmds[3],
            SoundCommand::SetSoundPosition {
                handle: h as u64,
                position: (1.0, 2.0, 3.0)
            }
        );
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
