//! Ground held in round a point (#1990): what a script asks of a streamed
//! range before it puts something there.
//!
//! A range streams its tiles by the camera's distance (#1889), so a body a
//! game places far from the camera (a skier sent back to a checkpoint)
//! lands on a tile that isn't in, and is held still until it is (#1975).
//! `terrain_hold(x, z, radius)` keeps every tile within `radius` of the
//! point in whatever the camera does, beside the camera's own radius, and
//! puts them first in the bake queue; `terrain_ready_at(x, z)` says when
//! the tile under a point has its ground, and the event
//! [`TERRAIN_READY`] says so once for each hold.
//!
//! The holds are the `terrain` module's state ([`TerrainHolds`]), which a
//! script writes and the subsystem reads at the next frame's
//! `PreScripts`, before the streamer decides. A hold ends with
//! `terrain_release`, with the entity whose script made it, or with the
//! scene.

use flint_core::EntityId;

/// The event a script's `on_event(name, data)` hears the frame after a
/// held point's ground is in: `data` is `#{handle, x, z}`.
pub const TERRAIN_READY: &str = "terrain_ready";

/// A point whose tiles are held in: what the streamer reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeldPoint {
    pub x: f32,
    pub z: f32,
    /// Metres in plan from the point: every tile whose footprint comes
    /// this near is held. 0 holds the tile (or tiles, on a border) under
    /// the point alone.
    pub radius: f32,
}

#[derive(Debug, Clone)]
struct Hold {
    handle: i64,
    at: HeldPoint,
    /// The entity whose script made it: the hold ends with it.
    owner: EntityId,
    /// Whether its ground was in when last looked at, so the event is
    /// raised once each time it comes in.
    ready: bool,
}

/// The scene's holds, as the `terrain` module's state.
#[derive(Debug, Default)]
pub struct TerrainHolds {
    /// The last handle given; handles start at 1 and are never reused in
    /// a run.
    last: i64,
    holds: Vec<Hold>,
}

impl TerrainHolds {
    /// Hold the tiles within `radius` of (x, z) in for `owner`: the hold's
    /// handle, for [`release`](Self::release).
    pub fn hold(&mut self, x: f32, z: f32, radius: f32, owner: EntityId) -> i64 {
        self.last += 1;
        self.holds.push(Hold {
            handle: self.last,
            at: HeldPoint {
                x,
                z,
                radius: radius.max(0.0),
            },
            owner,
            ready: false,
        });
        self.last
    }

    /// Let the hold `handle` go: whether there was one.
    pub fn release(&mut self, handle: i64) -> bool {
        let before = self.holds.len();
        self.holds.retain(|h| h.handle != handle);
        self.holds.len() != before
    }

    /// Every hold let go (the scene's end); handles go on counting.
    pub fn clear(&mut self) {
        self.holds.clear();
    }

    /// The holds whose owner is gone end with it.
    pub fn forget_gone(&mut self, alive: impl Fn(EntityId) -> bool) {
        self.holds.retain(|h| alive(h.owner));
    }

    /// The points held now, in the order they were held.
    pub fn points(&self) -> impl Iterator<Item = HeldPoint> + '_ {
        self.holds.iter().map(|h| h.at)
    }

    /// How many holds there are.
    pub fn len(&self) -> usize {
        self.holds.len()
    }

    pub fn is_empty(&self) -> bool {
        self.holds.is_empty()
    }

    /// Each hold whose point's ground is in now (`ready_at`) and wasn't
    /// when last looked at, as `(handle, x, z)` onto `out`; a hold whose
    /// ground went is looked for again.
    pub fn newly_ready(
        &mut self,
        ready_at: impl Fn(f32, f32) -> bool,
        out: &mut Vec<(i64, f32, f32)>,
    ) {
        for hold in &mut self.holds {
            let ready = ready_at(hold.at.x, hold.at.z);
            if ready && !hold.ready {
                out.push((hold.handle, hold.at.x, hold.at.z));
            }
            hold.ready = ready;
        }
    }
}

/// The event's game event: [`TERRAIN_READY`] with `#{handle, x, z}`.
pub fn ready_event(handle: i64, x: f32, z: f32) -> flint_runtime::GameEvent {
    let mut data = toml::Table::new();
    data.insert("handle".into(), toml::Value::Integer(handle));
    data.insert("x".into(), toml::Value::Float(x as f64));
    data.insert("z".into(), toml::Value::Float(z as f64));
    flint_runtime::GameEvent::Custom {
        name: TERRAIN_READY.into(),
        data: toml::Value::Table(data),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u64) -> EntityId {
        EntityId::from_raw(n)
    }

    #[test]
    fn a_hold_has_its_own_handle_until_it_is_released() {
        let mut holds = TerrainHolds::default();
        let a = holds.hold(1.0, 2.0, 50.0, id(7));
        let b = holds.hold(-3.0, 4.0, -1.0, id(7));
        assert_eq!((a, b), (1, 2));
        assert_eq!(
            holds.points().collect::<Vec<_>>(),
            [
                HeldPoint {
                    x: 1.0,
                    z: 2.0,
                    radius: 50.0
                },
                // A radius under 0 holds the tile under the point
                HeldPoint {
                    x: -3.0,
                    z: 4.0,
                    radius: 0.0
                }
            ]
        );
        assert!(holds.release(a));
        assert!(!holds.release(a), "released once");
        assert_eq!(holds.len(), 1);
        // A handle is never given again
        assert_eq!(holds.hold(0.0, 0.0, 0.0, id(7)), 3);
    }

    #[test]
    fn a_hold_ends_with_the_entity_whose_script_made_it() {
        let mut holds = TerrainHolds::default();
        holds.hold(0.0, 0.0, 10.0, id(1));
        let kept = holds.hold(5.0, 5.0, 10.0, id(2));
        holds.forget_gone(|e| e != id(1));
        assert_eq!(holds.len(), 1);
        assert!(holds.release(kept));
        assert!(holds.is_empty());
    }

    #[test]
    fn a_held_point_is_said_ready_once_each_time_its_ground_comes_in() {
        let mut holds = TerrainHolds::default();
        let far = holds.hold(1000.0, 0.0, 0.0, id(1));
        let near = holds.hold(10.0, 0.0, 0.0, id(1));
        let mut out = Vec::new();
        // Only the near one's ground is in
        holds.newly_ready(|x, _| x < 500.0, &mut out);
        assert_eq!(out, [(near, 10.0, 0.0)]);
        out.clear();
        holds.newly_ready(|x, _| x < 500.0, &mut out);
        assert!(out.is_empty(), "said once");
        // The far one's comes in
        holds.newly_ready(|_, _| true, &mut out);
        assert_eq!(out, [(far, 1000.0, 0.0)]);
        out.clear();
        // Its ground goes (its recipe saved and baked again) and comes back
        holds.newly_ready(|x, _| x < 500.0, &mut out);
        holds.newly_ready(|_, _| true, &mut out);
        assert_eq!(out, [(far, 1000.0, 0.0)]);
    }

    #[test]
    fn the_event_carries_the_handle_and_the_point() {
        let flint_runtime::GameEvent::Custom { name, data } = ready_event(4, 1.5, -2.0) else {
            panic!("a custom event");
        };
        assert_eq!(name, TERRAIN_READY);
        assert_eq!(data["handle"].as_integer(), Some(4));
        assert_eq!(flint_core::toml_util::toml_f64(&data["x"]), Some(1.5));
        assert_eq!(flint_core::toml_util::toml_f64(&data["z"]), Some(-2.0));
    }
}
