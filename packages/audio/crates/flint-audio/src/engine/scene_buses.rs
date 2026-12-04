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

use super::AudioEngine;
use crate::bus::{Bus, Duck, SceneBuses, LOWPASS_OPEN};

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
    /// Its duck before, where the scene gave it one.
    duck: Option<Option<Duck>>,
}

impl AudioEngine {
    /// Mix a scene's buses over the project's, or only the project's
    /// (`None`), until the next call. The last scene's come off first: its
    /// own buses go, and each bus it changed gets back the volume, low-pass
    /// and duck it had. A bus of the scene's that is already here (the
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
                let volume = says.volume.unwrap_or(1.0);
                match self.declare_bus(&says.name, parent, volume, says.lowpass) {
                    Ok(_) => layer.own += 1,
                    Err(e) => tracing::warn!("[flint-audio] {e}"),
                }
                continue;
            };
            let mut was = Was {
                bus,
                volume: None,
                lowpass: None,
                duck: None,
            };
            if let Some(volume) = says.volume {
                was.volume = self.bus_volume(bus);
                let scale = self.start_scales.get(bus.index()).copied().unwrap_or(1.0);
                self.set_bus_volume(bus, volume * scale);
            }
            if let Some(hz) = says.lowpass {
                was.lowpass = self.bus_lowpass(bus);
                self.set_bus_lowpass(bus, hz);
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
        // A name warned about under the last scene's buses is another
        // question under these.
        self.unknown_buses.clear();
    }

    /// Scale the volume a built-in bus starts at (`--music-volume`): now,
    /// and whatever a scene starts it at later (#2078), so a muted run
    /// stays muted.
    pub fn scale_starting_volume(&mut self, bus: Bus, scale: f64) {
        let Some(slot) = self.start_scales.get_mut(bus.index()) else {
            return;
        };
        *slot = scale;
        let declared = self.bus_volume(bus).unwrap_or(1.0);
        self.set_bus_volume(bus, declared * scale);
    }

    /// Take the scene's buses off.
    fn drop_scene_buses(&mut self) {
        let Some(layer) = self.scene_layer.take() else {
            return;
        };
        self.unknown_buses.clear();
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
                    self.bus_volumes[bus.index()],
                    self.bus_lowpass[bus.index()],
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
        }
        for o in &mut self.oneshots {
            o.bus = left(o.bus);
        }
        for (bus, _) in &mut self.tails {
            *bus = left(*bus);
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
        self.ducked.truncate(layer.from);
        for (name, parent, volume, lowpass, _) in &late {
            let parent = parent.as_deref().and_then(|p| self.buses.get(p));
            if let Err(e) = self.declare_bus(name, parent, *volume, Some(*lowpass)) {
                tracing::warn!("[flint-audio] {e}");
            }
        }
        for (name, _, _, _, duck) in &late {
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
        volume: f64,
        lowpass: Option<f64>,
    ) -> flint_core::Result<Bus> {
        let bus = self.buses.declare(name, parent, volume)?;
        let lowpass = lowpass.unwrap_or(LOWPASS_OPEN);
        self.buses.set_lowpass(bus, lowpass);
        self.bus_volumes.push(volume);
        self.bus_lowpass.push(lowpass);
        self.ducked.push(false);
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
