//! Audio trigger system: maps GameEvents to sound playback
//!
//! Reads `audio_trigger` components and plays their sounds on a collision's
//! start, an interaction (the player's `interact` in reach of the entity,
//! the rule a script's `on_interact` is called by) and a trigger volume's
//! enter and exit. A trigger's volume, pitch, bus and distances apply to
//! each of its sounds, and a collision can be as loud as it was hard
//! (`impulse_volume`, #2072). A trigger sends as a script's sound does,
//! caps its sound's one-shots at its own `max_same`, belongs to a `group`
//! that `stop_sound_group` reaches, and is silent while `enabled` is false,
//! read live (#2102).

use crate::bus::{Bus, Buses};
use crate::engine::{SendTo, DEFAULT_DISTANCES, DEFAULT_ROLLOFF};
use flint_core::components as comp;
use flint_core::diagnostic::{codes, Diagnostic};
use flint_core::toml_util::toml_f32;
use flint_core::{EntityId, Vec3};
use flint_ecs::FlintWorld;
use flint_runtime::GameEvent;
use std::collections::BTreeMap;

/// A sound to play in response to a game event
#[derive(Debug, Clone, PartialEq)]
pub enum AudioCommand {
    /// Play a sound, at its entity's place when it has one
    Play {
        /// The trigger that played it, which reads its sound back by it
        /// (#2101).
        entity: EntityId,
        sound: String,
        position: Option<Vec3>,
        /// Linear amplitude: the trigger's `volume`, times the impact's
        /// share of it under `impulse_volume`.
        volume: f64,
        /// Playback rate: the trigger's `pitch`, moved by `pitch_spread`.
        pitch: f64,
        bus: Bus,
        /// `(min, max)` metres: full volume within `min`, silent past `max`.
        distances: (f32, f32),
        rolloff: f32,
        /// A second voice on another bus (#2077, #2102).
        send: Option<SendTo>,
        /// How many of its sound may play at once, placed, this one
        /// included (#2073's cap; `None`: the project's).
        max_same: Option<usize>,
        /// The trigger's `group`, which `stop_sound_group` stops.
        group: Option<String>,
    },
}

/// How a trigger's sounds play: the same for each of them (#2072).
#[derive(Debug, Clone, PartialEq)]
struct Voice {
    volume: f64,
    pitch: f64,
    bus: Bus,
    distances: (f32, f32),
    rolloff: f32,
    /// `[low, high]`, N s: see [`impulse_share`]. `None`: every collision
    /// plays at `volume`.
    impulse: Option<(f32, f32)>,
    /// Semitones either way a play's pitch may wander, at random.
    pitch_spread: f64,
    /// Seconds a play keeps the trigger quiet after it.
    min_gap: f64,
    send: Option<SendTo>,
    max_same: Option<usize>,
    group: Option<String>,
}

/// Rules for which sounds to play on which events
#[derive(Debug, Clone)]
struct TriggerRules {
    on_collision: Option<String>,
    on_interact: Option<String>,
    on_enter: Option<String>,
    on_exit: Option<String>,
    voice: Voice,
    /// From the entity's name, so a trigger's pitches are the same each run
    /// and stay so when other entities come and go.
    seed: u64,
    plays: u64,
    /// Game time of the last play, for `min_gap`.
    last: f64,
}

/// What a trigger heard: a collision with its impulse (`None` where
/// nothing measured it), or an event that has none.
#[derive(Clone, Copy)]
enum Heard {
    Collision(Option<f32>),
    Interact,
    Enter,
    Exit,
}

/// What [`AudioTrigger::process_events`] needs of the frame besides its
/// events.
#[derive(Clone, Copy, Debug, Default)]
pub struct Moment {
    /// Game time, seconds: what `min_gap` is measured on.
    pub now: f64,
    /// Who the game is played as (`PlayerView::player`): an `on_interact`
    /// plays only within the entity's reach of them.
    pub player: Option<EntityId>,
}

/// Reads audio_trigger components and generates AudioCommands from GameEvents
#[derive(Default)]
pub struct AudioTrigger {
    /// By id, so every walk is in one order and two runs agree.
    entity_rules: BTreeMap<EntityId, TriggerRules>,
}

impl AudioTrigger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Scan the world for entities with `audio_trigger` components. A
    /// trigger's `bus` is one of `buses`; any other name is reported once
    /// and plays on sfx, as an `audio_source`'s does.
    ///
    /// Runs every frame, so it walks the world's component index, not the
    /// world (#1968): a scene without triggers costs a map lookup, and one
    /// with them a look at each trigger it already has.
    pub fn load_rules(&mut self, world: &FlintWorld, buses: &Buses) {
        for &id in world.entities_with_component(comp::AUDIO_TRIGGER) {
            if self.entity_rules.contains_key(&id) {
                continue;
            }

            // The typed view (ADR 0115): a sound named with anything but a
            // string is reported once, and that rule is off
            let trigger = world.view(id, comp::AUDIO_TRIGGER);
            if !trigger.exists() {
                continue;
            }
            let sound = |field: &str| trigger.opt_str(field).map(String::from);
            let names: Vec<&str> = buses.names().collect();
            let bus = buses
                .get(trigger.choice("bus", &names, "sfx"))
                .unwrap_or(Bus::SFX);
            let impulse = trigger.raw("impulse_volume").and_then(|v| {
                let pair = v
                    .as_array()
                    .filter(|a| a.len() == 2)
                    .and_then(|a| Some((toml_f32(&a[0])?, toml_f32(&a[1])?)))
                    .filter(|&(low, high)| low >= 0.0 && low < high);
                if pair.is_none() {
                    trigger.report("impulse_volume", || {
                        Diagnostic::error(
                            codes::BAD_TYPE,
                            format!("expected [low, high] impulses, 0 <= low < high, got {v}"),
                        )
                        .hint("every collision plays at `volume`")
                    });
                }
                pair
            });
            let (near, far) = DEFAULT_DISTANCES;
            // A name that is no bus is reported once, and the sound plays
            // unsent, as a script's does
            let send = trigger
                .opt_choice("send", &names)
                .and_then(|name| buses.get(name))
                .map(|bus| SendTo {
                    bus,
                    volume: trigger.f64("send_volume", 1.0).max(0.0),
                })
                .filter(|to| to.volume > 0.0);
            let max_same = trigger
                .raw("max_same")
                .is_some()
                .then(|| trigger.f64("max_same", 0.0))
                .filter(|&n| {
                    let whole = n >= 1.0 && n.fract() == 0.0;
                    if !whole {
                        trigger.report("max_same", || {
                            Diagnostic::error(
                                codes::BAD_TYPE,
                                format!("expected a whole number, 1 or more, got {n}"),
                            )
                            .hint("the project's oneshots_per_sound caps it")
                        });
                    }
                    whole
                })
                .map(|n| n as usize);

            let rules = TriggerRules {
                on_collision: sound("on_collision"),
                on_interact: sound("on_interact"),
                on_enter: sound("on_enter"),
                on_exit: sound("on_exit"),
                voice: Voice {
                    volume: trigger.f64("volume", 1.0).max(0.0),
                    pitch: trigger.f64("pitch", 1.0).max(0.01),
                    bus,
                    distances: (
                        trigger.f32("min_distance", near),
                        trigger.f32("max_distance", far),
                    ),
                    rolloff: trigger.f32("rolloff", DEFAULT_ROLLOFF),
                    impulse,
                    pitch_spread: trigger.f64("pitch_spread", 0.0).abs(),
                    min_gap: trigger.f64("min_gap", 0.0),
                    send,
                    max_same,
                    group: sound("group"),
                },
                seed: name_seed(world.get_name(id).unwrap_or_default()),
                plays: 0,
                last: f64::NEG_INFINITY,
            };

            self.entity_rules.insert(id, rules);
        }
    }

    /// Process a list of game events and generate audio commands
    pub fn process_events(
        &mut self,
        events: &[GameEvent],
        world: &FlintWorld,
        moment: Moment,
    ) -> Vec<AudioCommand> {
        let mut commands = Vec::new();
        let mut hear = |rules: &mut Self, entity: EntityId, heard: Heard| {
            if let Some(cmd) = rules.play(entity, heard, world, moment.now) {
                commands.push(cmd);
            }
        };

        for event in events {
            match event {
                GameEvent::CollisionStarted {
                    entity_a,
                    entity_b,
                    contact,
                } => {
                    let impulse = contact.map(|c| c.impulse);
                    hear(self, *entity_a, Heard::Collision(impulse));
                    hear(self, *entity_b, Heard::Collision(impulse));
                }
                GameEvent::TriggerEntered { trigger, .. } => hear(self, *trigger, Heard::Enter),
                GameEvent::TriggerExited { trigger, .. } => hear(self, *trigger, Heard::Exit),
                GameEvent::ActionPressed(action) if action == "interact" => {
                    let near: Vec<EntityId> = self
                        .entity_rules
                        .iter()
                        .filter(|(id, r)| {
                            r.on_interact.is_some() && in_reach(**id, world, moment.player)
                        })
                        .map(|(id, _)| *id)
                        .collect();
                    for id in near {
                        hear(self, id, Heard::Interact);
                    }
                }
                _ => {}
            }
        }

        commands
    }

    /// The command for `entity`'s sound for what it heard, if it has one
    /// and is to play it now.
    fn play(
        &mut self,
        entity: EntityId,
        heard: Heard,
        world: &FlintWorld,
        now: f64,
    ) -> Option<AudioCommand> {
        let rules = self.entity_rules.get_mut(&entity)?;
        // Switched off, read live: nothing it hears plays or counts (#2102)
        if !world
            .view(entity, comp::AUDIO_TRIGGER)
            .bool("enabled", true)
        {
            return None;
        }
        let sound = match heard {
            Heard::Collision(_) => &rules.on_collision,
            Heard::Interact => &rules.on_interact,
            Heard::Enter => &rules.on_enter,
            Heard::Exit => &rules.on_exit,
        }
        .as_ref()?;
        let voice = &rules.voice;
        let share = match (heard, voice.impulse) {
            (Heard::Collision(Some(impulse)), Some((low, high))) => {
                impulse_share(impulse, low, high)?
            }
            _ => 1.0,
        };
        if now - rules.last < voice.min_gap {
            return None;
        }
        rules.last = now;
        rules.plays += 1;
        let wander = if voice.pitch_spread > 0.0 {
            let u = unit_noise(rules.seed, rules.plays);
            2f64.powf(u * voice.pitch_spread / 12.0)
        } else {
            1.0
        };
        Some(AudioCommand::Play {
            entity,
            sound: sound.clone(),
            position: sound_position(entity, world),
            volume: voice.volume * share,
            pitch: voice.pitch * wander,
            bus: voice.bus,
            distances: voice.distances,
            rolloff: voice.rolloff,
            send: voice.send,
            max_same: voice.max_same,
            group: voice.group.clone(),
        })
    }
}

/// How much of `volume` an impact of `impulse` plays at, under
/// `impulse_volume = [low, high]`: none at or under `low` (a resting
/// contact's nudges), all at or over `high`, and between in proportion to
/// the impulse, as a struck thing's loudness is to how hard it was struck.
/// A ball that keeps a fraction `e` of its speed each bounce hits `e` as
/// hard each time and is heard `e` as loud: even steps down in decibels, as
/// a real bounce dies away.
fn impulse_share(impulse: f32, low: f32, high: f32) -> Option<f64> {
    (impulse > low).then(|| (impulse / high).min(1.0) as f64)
}

/// Where a trigger's sound is played: the entity's place in the world, so a
/// trigger under a parent sounds from where it is drawn, not from its offset
/// under the parent, near the scene's origin (#2079). Falls back to the
/// transform, as `sync.rs` places an `audio_source`.
fn sound_position(entity: EntityId, world: &FlintWorld) -> Option<Vec3> {
    world
        .get_world_position(entity)
        .or_else(|| world.get_transform(entity).map(|t| t.position))
}

/// Whether `entity` is within its `interactable` reach (`range`, 3 m by
/// default, while `enabled`) of `player`: flint-script's rule for calling
/// `on_interact` (`interact.rs`), so a sound and a script agree. Measured
/// where both are in the world (#2099), as the sound is placed (#2079).
fn in_reach(entity: EntityId, world: &FlintWorld, player: Option<EntityId>) -> bool {
    let reach = world.view(entity, comp::INTERACTABLE);
    if !reach.bool("enabled", true) {
        return false;
    }
    let (Some(p), Some(e)) = (
        player.and_then(|p| sound_position(p, world)),
        sound_position(entity, world),
    ) else {
        return false;
    };
    let d = [p.x - e.x, p.y - e.y, p.z - e.z].map(f64::from);
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() <= reach.f64("range", 3.0)
}

/// FNV-1a of an entity's name: a trigger's own random sequence.
fn name_seed(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

/// A number in [-1, 1) for play `n` of the trigger seeded `seed`
/// (SplitMix64's mix).
fn unit_noise(seed: u64, n: u64) -> f64 {
    let mut z = seed.wrapping_add(n.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
}

#[cfg(test)]
#[path = "trigger_tests.rs"]
mod tests;
