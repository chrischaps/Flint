//! What became of the sounds asked for (#2076): the engine's account, which
//! the end reports write ([`SoundReport`]), the F3 Audio panel lists and the
//! audio view marks in the world.
//!
//! Sound fails in silence. A bus named with a typo plays on `sfx`, a
//! one-shot past its `max` distance never starts, a fifth one of a sound
//! steals the first, and a duck that never lifts is a game that is a little
//! too quiet. Each is said here by the code that does it: counted for the
//! run, kept by sound, and for a placed one-shot marked where it happened
//! for [`MARK_SECS`].
//!
//! The account is counted whether or not anyone looks. What is playing now
//! ([`AudioEngine::playing`]) and the buses ([`AudioEngine::bus_lines`]) are
//! copies, made only when something asks.

use super::{AudioEngine, Bus};
use crate::pan::Falloff;
use flint_core::sound::{SoundCounts, SoundReport};
use flint_core::{EntityId, Vec3};
use std::collections::{BTreeMap, VecDeque};
use web_time::Instant;

/// How long a placed one-shot's mark is kept, seconds.
pub const MARK_SECS: f64 = 2.0;

/// The most marks kept at once: the oldest go first.
pub const MARKS_KEPT: usize = 64;

/// What asked for a sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Asker {
    /// A script's `play_sound` or `play_sound_at`.
    Script,
    /// An `audio_source`.
    Source,
    /// An `audio_trigger`.
    Trigger,
    /// A game's Rust, through the engine or `ExtensionAudio`.
    #[default]
    Game,
}

impl Asker {
    pub fn word(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Source => "source",
            Self::Trigger => "trigger",
            Self::Game => "game",
        }
    }
}

/// What became of a placed one-shot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    /// It started here.
    Played,
    /// It wasn't started: the listener was past its `max` distance.
    Refused,
    /// It was stopped here to make room for another of its sound.
    Stolen,
}

/// Where a placed one-shot was played, refused or stolen.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub kind: MarkKind,
    pub sound: String,
    pub bus: Bus,
    pub position: Vec3,
    /// From the listener, metres, when there was one.
    pub distance: Option<f32>,
    pub at: Instant,
}

impl Mark {
    /// How much of its time is left: 1 as it is made, 0 at [`MARK_SECS`].
    pub fn left(&self, now: Instant) -> f32 {
        let age = now.saturating_duration_since(self.at).as_secs_f64();
        (1.0 - age / MARK_SECS).clamp(0.0, 1.0) as f32
    }
}

/// Where a playing sound is, and what reaches the listener of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub position: Vec3,
    pub falloff: Falloff,
    /// From the listener, metres.
    pub distance: f32,
    /// What distance leaves of its volume, 0..1.
    pub gain: f32,
}

/// A sound playing now.
#[derive(Debug, Clone, PartialEq)]
pub struct Playing {
    pub sound: String,
    pub bus: Bus,
    /// Its own, before distance and the buses.
    pub volume: f64,
    pub pitch: f64,
    /// `None` for a sound from nowhere.
    pub placed: Option<Placed>,
    pub asker: Asker,
    /// The `audio_source`'s entity, or the `audio_trigger`'s that played
    /// it (#2101).
    pub entity: Option<EntityId>,
    pub looping: bool,
    /// Paused because nobody can hear it.
    pub culled: bool,
}

/// A bus as it stands.
#[derive(Debug, Clone, PartialEq)]
pub struct BusLine {
    pub bus: Bus,
    pub name: String,
    /// Buses above it.
    pub depth: usize,
    /// The game's volume, and the player's own.
    pub game: f64,
    pub player: f64,
    pub duck: Option<DuckLine>,
    /// Hz; [`LOWPASS_OPEN`](crate::bus::LOWPASS_OPEN) is none.
    pub lowpass: f64,
    /// What it multiplies a sound on it by: the game's volume, the player's
    /// and the duck.
    pub own: f64,
    /// [`own`](Self::own) times every bus above it.
    pub total: f64,
}

/// A bus's duck as it stands.
#[derive(Debug, Clone, PartialEq)]
pub struct DuckLine {
    /// The bus it dips under.
    pub under: String,
    pub by_db: f64,
    /// Whether that bus is sounding.
    pub down: bool,
    /// How far down it is now, decibels: between 0 and `by_db` while it
    /// dips or comes back.
    pub now_db: f64,
}

/// A duck on its way: decibels, linear over `secs`, as kira tweens it.
#[derive(Debug, Clone, Copy)]
struct Glide {
    from: f64,
    to: f64,
    start: Instant,
    secs: f64,
}

impl Glide {
    fn at(&self, now: Instant) -> f64 {
        let t = now.saturating_duration_since(self.start).as_secs_f64();
        if t >= self.secs {
            self.to
        } else {
            self.from + (self.to - self.from) * t / self.secs
        }
    }
}

/// A sound played with no key and no loop, kept to its end to say what is
/// sounding where (#1218) and what it is.
pub(super) struct Tail {
    pub sound: String,
    pub bus: Bus,
    pub volume: f64,
    pub pitch: f64,
    pub ends_at: Instant,
    pub asker: Asker,
}

/// The run's account: see the module.
#[derive(Default)]
pub(super) struct Account {
    report: SoundReport,
    marks: VecDeque<Mark>,
    /// Each ducked bus's dip, by number.
    glides: BTreeMap<usize, Glide>,
}

impl Account {
    fn of(&mut self, sound: &str) -> &mut SoundCounts {
        if !self.report.sounds.contains_key(sound) {
            self.report
                .sounds
                .insert(sound.to_string(), SoundCounts::default());
        }
        self.report.sounds.get_mut(sound).expect("just put in")
    }

    /// A sound started, kept under `sound`, on the bus named `bus`.
    pub(super) fn started(&mut self, sound: &str, bus: &str) {
        self.report.started += 1;
        self.of(sound).started += 1;
        *self.report.by_bus.entry(bus.to_string()).or_default() += 1;
    }

    /// A bus dipped under the bus its `duck` names (#2070).
    pub(super) fn ducked(&mut self, bus: &str) {
        *self.report.ducks.entry(bus.to_string()).or_default() += 1;
    }

    /// `n` sounds sound now (#2070).
    pub(super) fn playing(&mut self, n: usize) {
        self.report.playing = n;
    }

    pub(super) fn undecoded(&mut self, sound: &str) {
        self.report.undecoded += 1;
        self.of(sound).undecoded += 1;
    }

    pub(super) fn unheard(&mut self, sound: &str) {
        self.report.unheard += 1;
        self.of(sound).unheard += 1;
    }

    pub(super) fn unknown_sound(&mut self, name: &str) {
        *self
            .report
            .unknown_sounds
            .entry(name.to_string())
            .or_default() += 1;
    }

    /// Count a name that is no bus; whether this is its first time, when
    /// it is worth a warning.
    pub(super) fn unknown_bus(&mut self, name: &str) -> bool {
        let count = self
            .report
            .unknown_buses
            .entry(name.to_string())
            .or_default();
        *count += 1;
        *count == 1
    }

    /// Mark a placed one-shot, counting one refused or stolen.
    fn mark(&mut self, mark: Mark) {
        match mark.kind {
            MarkKind::Played => {}
            MarkKind::Refused => {
                self.report.refused += 1;
                self.of(&mark.sound).refused += 1;
            }
            MarkKind::Stolen => {
                self.report.stolen += 1;
                self.of(&mark.sound).stolen += 1;
            }
        }
        while self.marks.len() >= MARKS_KEPT
            || self.marks.front().is_some_and(|m| m.left(mark.at) <= 0.0)
        {
            self.marks.pop_front();
        }
        self.marks.push_back(mark);
    }

    pub(super) fn forget_marks(&mut self) {
        self.marks.clear();
    }

    /// Forget the duck lines of the buses numbered `from` on: a scene's
    /// own, gone, whose numbers the next scene's take (#2078).
    pub(super) fn forget_buses_from(&mut self, from: usize) {
        self.glides.retain(|&bus, _| bus < from);
    }

    pub(super) fn duck_db(&self, bus: Bus, now: Instant) -> f64 {
        self.glides.get(&bus.index()).map_or(0.0, |g| g.at(now))
    }

    /// The mixer was told to take `bus` to `to` decibels of duck over
    /// `secs`.
    pub(super) fn duck(&mut self, bus: Bus, to: f64, secs: f64, now: Instant) {
        let from = self.duck_db(bus, now);
        if from != to {
            let glide = Glide {
                from,
                to,
                start: now,
                secs,
            };
            self.glides.insert(bus.index(), glide);
        }
    }
}

impl AudioEngine {
    /// What became of the sounds the run asked for. The sources' side of it
    /// is [`AudioSystem::report`](crate::AudioSystem::report)'s.
    pub fn account(&self) -> &SoundReport {
        &self.account.report
    }

    /// The placed one-shots played, refused and stolen in the last
    /// [`MARK_SECS`], oldest first.
    pub fn marks(&self) -> impl Iterator<Item = &Mark> {
        let now = self.now();
        self.account.marks.iter().filter(move |m| m.left(now) > 0.0)
    }

    /// Note how many voices play now, for the run's peak.
    pub(crate) fn note_voices(&mut self, live: usize) {
        let peak = &mut self.account.report.peak_voices;
        *peak = (*peak).max(live);
    }

    /// Count a scene's bus name that is no bus (an `audio_source`'s; the
    /// typed view has said so).
    pub(crate) fn count_unknown_bus(&mut self, name: &str) {
        self.account.unknown_bus(name);
    }

    /// Who plays the sounds that come next with no key: a trigger, while
    /// its commands run.
    pub(crate) fn set_asker(&mut self, asker: Asker) {
        self.asker = asker;
    }

    /// The entity the sounds that come next with no key are played for (a
    /// trigger's, #2101), so its placed one-shots are metered and read
    /// back by it. Put back to `None` after.
    pub(crate) fn set_asker_entity(&mut self, entity: Option<EntityId>) {
        self.asker_entity = entity;
    }

    /// A play asked of an engine with no mixer (a playtest, a machine with
    /// no device): counted by name, and a name no sound or bus has is found
    /// out as it would be with one, saying nothing (#714).
    #[cfg_attr(not(feature = "player"), allow(dead_code))]
    pub(crate) fn play_unheard(&mut self, name: &str, bus: &str) {
        if self.buses.get(bus).is_none() {
            self.account.unknown_bus(bus);
        }
        let name = self.resolve_sound(name).into_owned();
        let known = self.account.report.sounds.contains_key(&name)
            || self.knows_sound(&name)
            || self.search_for_sound(&name).is_some();
        if known {
            self.account.unheard(&name);
        } else {
            self.account.unknown_sound(&name);
        }
    }

    /// A sound at `position` from where the listener is.
    pub(crate) fn placed(&self, position: Vec3, falloff: Falloff) -> Placed {
        let ears = self.ears().position;
        let distance = (Vec3::new(ears.x, ears.y, ears.z) - position).length();
        Placed {
            position,
            falloff,
            distance,
            gain: falloff.amplitude(distance),
        }
    }

    pub(super) fn mark_placed(
        &mut self,
        kind: MarkKind,
        sound: &str,
        bus: Bus,
        position: Vec3,
        at: Instant,
    ) {
        let distance = self
            .listener_position
            .map(|listener| (listener - position).length());
        self.account.mark(Mark {
            kind,
            sound: sound.to_string(),
            bus,
            position,
            distance,
            at,
        });
    }

    /// Every sound the engine holds that plays now, oldest first of each
    /// kind: scripts' on a bus, placed ones, then those a trigger or a
    /// game's Rust played flat. The `audio_source`s are
    /// [`AudioSync::playing`](crate::sync::AudioSync::playing)'s. A loop a
    /// game plays and holds itself, and a music suite's stems, are in
    /// neither: only the mixer's count has them.
    pub fn playing(&self) -> Vec<Playing> {
        let now = self.now();
        let on_a_bus = self
            .keyed
            .iter()
            .filter(|k| k.is_sounding(now))
            .map(|k| Playing {
                sound: k.sound.clone(),
                bus: k.bus,
                volume: k.volume.at(now).0,
                pitch: k.pace.at(now),
                placed: None,
                asker: Asker::Script,
                entity: None,
                looping: k.looping,
                culled: false,
            });
        let placed = self
            .oneshots
            .iter()
            .filter(|o| o.is_sounding(now))
            .map(|o| Playing {
                sound: o.sound.clone(),
                bus: o.bus,
                volume: o.ramp.map_or(o.volume, |ramp| ramp.at(now).0),
                pitch: o.pace.at(now),
                placed: Some(self.placed(o.position, o.falloff)),
                // A trigger's grouped sound is keyed too (#2102)
                asker: if o.key.is_some() && o.entity.is_none() {
                    Asker::Script
                } else {
                    o.asker
                },
                entity: o.entity,
                looping: o.looping,
                culled: false,
            });
        let flat = self
            .tails
            .iter()
            .filter(|t| now < t.ends_at)
            .map(|t| Playing {
                sound: t.sound.clone(),
                bus: t.bus,
                volume: t.volume,
                pitch: t.pitch,
                placed: None,
                asker: t.asker,
                entity: None,
                looping: false,
                culled: false,
            });
        on_a_bus.chain(placed).chain(flat).collect()
    }

    /// Every bus as it stands, each above the buses that hang off it.
    pub fn bus_lines(&self) -> Vec<BusLine> {
        let mut lines = Vec::with_capacity(self.buses.len());
        self.add_bus_lines(None, 0, 1.0, self.now(), &mut lines);
        lines
    }

    fn add_bus_lines(
        &self,
        parent: Option<Bus>,
        depth: usize,
        above: f64,
        now: Instant,
        lines: &mut Vec<BusLine>,
    ) {
        for (bus, decl) in self.buses.iter().filter(|(_, d)| d.parent == parent) {
            let duck = decl.duck.map(|d| DuckLine {
                under: self
                    .buses
                    .decl(d.under)
                    .map(|u| u.name.clone())
                    .unwrap_or_default(),
                by_db: d.by_db,
                down: self.is_ducked(bus),
                now_db: self.account.duck_db(bus, now),
            });
            let game = self.bus_volumes[bus.index()];
            let player = self.user_bus_volume(&decl.name);
            let dip = duck.as_ref().map_or(1.0, |d| 10f64.powf(d.now_db / 20.0));
            let own = game * player * dip;
            lines.push(BusLine {
                bus,
                name: decl.name.clone(),
                depth,
                game,
                player,
                duck,
                lowpass: self.bus_lowpass[bus.index()],
                own,
                total: above * own,
            });
            self.add_bus_lines(Some(bus), depth + 1, above * own, now, lines);
        }
    }
}

#[cfg(test)]
#[path = "account_tests.rs"]
mod tests;
