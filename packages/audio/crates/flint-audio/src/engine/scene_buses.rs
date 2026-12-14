//! A scene's own buses (#2078, ADR 0144).
//!
//! A project's buses last the run; a scene's are laid over them as it loads
//! and taken off as it goes ([`AudioEngine::set_scene_buses`]). Its own are
//! numbered after every other, so taking them off is a truncation here and
//! in either mixer. What it changed of a bus the project has (a built-in's
//! volume, say) goes back to what it was when the scene came, whatever the
//! scene did to it since.
//!
//! A sound that outlives its bus (a script's one-shot across a transition)
//! plays to its end on a track nobody can name any more, and counts for the
//! nearest bus above that is left, or for none.

use super::{amplitude_to_db, bus_level, AudioEngine};
use crate::bus::{Bus, Duck, Echo, Reverb, SceneBuses, LOWPASS_OPEN};

/// What a scene's table changed, to be put back.
#[derive(Debug, Default)]
pub(super) struct SceneLayer {
    /// The first of its own buses, by number: they and every bus declared
    /// since go with it.
    from: usize,
    /// How many of its own there are, from `from`.
    own: usize,
    /// Each bus it changed.
    was: Vec<Was>,
}

/// A bus the scene changed, as it was.
#[derive(Debug)]
struct Was {
    bus: Bus,
    volume: Option<f64>,
    lowpass: Option<f64>,
    /// Its reverb and echo, where the scene gave it either.
    space: Option<(Reverb, Echo)>,
    /// Its duck before, where the scene gave it one.
    duck: Option<Option<Duck>>,
}

/// A new bus as it starts.
#[derive(Debug, Clone, Copy)]
pub(super) struct NewBus {
    pub volume: f64,
    pub lowpass: f64,
    pub reverb: Reverb,
    pub echo: Echo,
}

impl AudioEngine {
    /// Mix a scene's buses over the project's, or only the project's
    /// (`None`), until the next call. The last scene's come off first: its
    /// own buses go, and each bus it changed gets back the volume, low-pass,
    /// reverb, echo and duck it had. A bus of the scene's that is already here (the
    /// project's, a built-in, one an extension declared) is changed where
    /// it is and keeps its parent.
    pub fn set_scene_buses(&mut self, scene: Option<&SceneBuses>) {
        self.drop_scene_buses();
        let Some(scene) = scene else {
            return;
        };
        let from = self.buses.len();
        let mut layer = SceneLayer {
            from,
            ..SceneLayer::default()
        };
        for says in &scene.says {
            let Some(bus) = self.buses.get(&says.name) else {
                let parent = says.parent.as_deref().and_then(|p| self.buses.get(p));
                let new = NewBus {
                    volume: says.volume.unwrap_or(1.0),
                    lowpass: says.lowpass.unwrap_or(LOWPASS_OPEN),
                    reverb: says.reverb.unwrap_or_default(),
                    echo: says.echo.unwrap_or_default(),
                };
                match self.declare_bus(&says.name, parent, new) {
                    Ok(_) => layer.own += 1,
                    Err(e) => tracing::warn!("[flint-audio] {e}"),
                }
                continue;
            };
            let mut was = Was {
                bus,
                volume: None,
                lowpass: None,
                space: None,
                duck: None,
            };
            // A built-in's stays under the run's own scale (`--music-volume`,
            // `run_scales`), as anything a game gives it does.
            if let Some(volume) = says.volume {
                was.volume = self.bus_volume(bus);
                self.set_bus_volume(bus, volume);
            }
            if let Some(hz) = says.lowpass {
                was.lowpass = self.bus_lowpass(bus);
                self.set_bus_lowpass(bus, hz);
            }
            if says.reverb.is_some() || says.echo.is_some() {
                let (reverb, echo) = (self.bus_reverb[bus.index()], self.bus_echo[bus.index()]);
                was.space = Some((reverb, echo));
                self.set_space(
                    bus,
                    says.reverb.unwrap_or(reverb),
                    says.echo.unwrap_or(echo),
                );
            }
            if says.duck.is_some() {
                was.duck = self.buses.decl(bus).map(|d| d.duck);
            }
            layer.was.push(was);
        }
        // Every bus is here now: each duck's `under`, numbered as this
        // engine numbers it.
        for says in &scene.says {
            let Some((under, duck)) = &says.duck else {
                continue;
            };
            let (Some(bus), Some(under)) = (self.buses.get(&says.name), self.buses.get(under))
            else {
                continue;
            };
            self.give_duck(bus, Some(Duck { under, ..*duck }));
        }
        self.make_buses(from);
        self.scene_layer = Some(layer);
    }

    /// Take the scene's buses off.
    fn drop_scene_buses(&mut self) {
        let Some(layer) = self.scene_layer.take() else {
            return;
        };
        for was in layer.was.iter().rev() {
            if let Some(duck) = was.duck {
                self.give_duck(was.bus, duck);
            }
            if let Some(volume) = was.volume {
                self.set_bus_volume(was.bus, volume);
            }
            if let Some(hz) = was.lowpass {
                self.set_bus_lowpass(was.bus, hz);
            }
            if let Some((reverb, echo)) = was.space {
                self.set_space(was.bus, reverb, echo);
            }
        }
        if self.buses.len() == layer.from {
            return;
        }
        // A duck an extension gave since, under one that goes.
        let orphaned: Vec<Bus> = self
            .buses
            .iter()
            .take(layer.from)
            .filter(|(_, d)| d.duck.is_some_and(|d| d.under.index() >= layer.from))
            .map(|(bus, _)| bus)
            .collect();
        for bus in orphaned {
            self.give_duck(bus, None);
        }
        // Buses declared while it was loaded (an extension's, another
        // project's table) stay: they are made again after the rest go,
        // each with what the game has given it.
        let late: Vec<_> = self
            .buses
            .iter()
            .skip(layer.from + layer.own)
            .map(|(bus, decl)| {
                (
                    decl.name.clone(),
                    self.buses.parent_name(bus).map(str::to_string),
                    NewBus {
                        volume: self.bus_volumes[bus.index()],
                        lowpass: self.bus_lowpass[bus.index()],
                        reverb: self.bus_reverb[bus.index()],
                        echo: self.bus_echo[bus.index()],
                    },
                    decl.duck
                        .and_then(|d| Some((self.buses.decl(d.under)?.name.clone(), d))),
                )
            })
            .collect();
        // What is still playing on them counts for what is above.
        let left = |bus: Bus| {
            self.buses
                .with_parents(bus)
                .find(|b| b.index() < layer.from)
                .unwrap_or(Bus::GONE)
        };
        for k in &mut self.keyed {
            k.bus = left(k.bus);
            if let Some(send) = &mut k.send {
                send.rebus(&left);
            }
        }
        for o in &mut self.oneshots {
            o.bus = left(o.bus);
            if let Some(send) = &mut o.send {
                send.rebus(&left);
            }
        }
        for tail in &mut self.tails {
            tail.bus = left(tail.bus);
        }
        // Children before their parents.
        for i in (layer.from..self.buses.len()).rev() {
            if let Some((bus, _)) = self.buses.iter().nth(i) {
                self.mixer.drop_bus(bus);
            }
        }
        self.buses.truncate(layer.from);
        self.bus_volumes.truncate(layer.from);
        self.bus_lowpass.truncate(layer.from);
        self.bus_reverb.truncate(layer.from);
        self.bus_echo.truncate(layer.from);
        self.bus_levels.truncate(layer.from);
        self.ducked.truncate(layer.from);
        self.account.forget_buses_from(layer.from);
        self.jumps.forget_buses_from(layer.from);
        for (name, parent, new, _) in &late {
            let parent = parent.as_deref().and_then(|p| self.buses.get(p));
            if let Err(e) = self.declare_bus(name, parent, *new) {
                tracing::warn!("[flint-audio] {e}");
            }
        }
        for (name, _, _, duck) in &late {
            let duck = duck.as_ref().and_then(|(under, d)| {
                let under = self.buses.get(under)?;
                Some(Duck { under, ..*d })
            });
            if let (Some(bus), Some(duck)) = (self.buses.get(name), duck) {
                self.give_duck(bus, Some(duck));
            }
        }
        self.make_buses(layer.from);
        // ...and one the scene's own stood in for is the project's again.
        if let Some(table) = self.applied_buses.clone() {
            self.lay_buses(&table, false);
        }
    }

    /// A new bus of the engine's, not yet made in the mixer.
    pub(super) fn declare_bus(
        &mut self,
        name: &str,
        parent: Option<Bus>,
        new: NewBus,
    ) -> flint_core::Result<Bus> {
        let bus = self.buses.declare(name, parent, new.volume)?;
        self.buses.set_lowpass(bus, new.lowpass);
        self.buses.set_reverb(bus, new.reverb);
        self.buses.set_echo(bus, new.echo);
        self.bus_volumes.push(new.volume);
        self.bus_lowpass.push(new.lowpass);
        self.bus_reverb.push(new.reverb);
        self.bus_echo.push(new.echo);
        self.ducked.push(false);
        let db = amplitude_to_db(new.volume).0 as f64;
        let rest = self.rest_db(bus);
        self.bus_levels
            .push(bus_level::BusLevel::new(db, rest, self.now()));
        Ok(bus)
    }

    /// Give `bus` a duck, or none. One that is down comes back up over its
    /// old duck's release; the next [`update_ducks`](Self::update_ducks)
    /// takes it down again if the new one says so.
    fn give_duck(&mut self, bus: Bus, duck: Option<Duck>) {
        let old = self.buses.decl(bus).and_then(|d| d.duck);
        if let Err(e) = self.buses.set_duck(bus, duck) {
            let name = self.buses.decl(bus).map(|d| d.name.as_str());
            tracing::warn!("[flint-audio] bus '{}': {e}", name.unwrap_or_default());
            return;
        }
        if std::mem::take(&mut self.ducked[bus.index()]) {
            self.send_bus_volume(bus, old.map_or(0.016, |d| d.release));
        }
    }
}

#[cfg(test)]
#[path = "scene_buses_tests.rs"]
mod tests;
