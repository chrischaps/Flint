//! #1987: a package presses tracks into the snow from its fixed step,
//! through the Package API alone: the scene's [`GroundTracks`] in the run's
//! resources (the terrain package's subsystem puts it there for every
//! scene), one [`Stamp::between`] a step from where its skis were to where
//! they are. What a ski package's edges write; the terrain draws the field
//! and `terrain_track` reads it.

use flint_ecs::FlintWorld;
use flint_package::bind::{GroundTracks, Stamp};
use flint_package::{FixedCtx, Resources, Subsystem};
use flint_runtime::{EventBus, InputState, StateConfig};

/// A package's skier sliding down +z at 10 m/s on two skis 20 cm apart.
struct Ski {
    z: f32,
}

impl Subsystem for Ski {
    fn name(&self) -> &'static str {
        "ski"
    }

    fn fixed_update(&mut self, ctx: &mut FixedCtx) {
        let next = self.z + 10.0 * ctx.dt as f32;
        if let Some(tracks) = ctx.resources.get::<GroundTracks>() {
            for x in [-0.1, 0.1] {
                tracks.stamp(&Stamp::between([x, self.z], [x, next], 0.09, 0.05));
            }
        }
        self.z = next;
    }
}

#[test]
fn a_packages_fixed_step_stamps_the_scenes_tracks() {
    let mut world = FlintWorld::new();
    let input = InputState::new();
    let mut events = EventBus::default();
    let policy = StateConfig::playing();
    let mut resources = Resources::new();
    let tracks = GroundTracks::default();
    resources.insert(tracks.clone());
    let mut ski = Ski { z: 0.0 };
    // One second at 120 Hz
    for n in 0..120 {
        ski.fixed_update(&mut FixedCtx {
            world: &mut world,
            dt: 1.0 / 120.0,
            step: (n, 120),
            input: &input,
            events: &mut events,
            policy: &policy,
            resources: &mut resources,
        });
    }
    // Both grooves all the way down, none between them or past the end
    for z in [0.5, 3.0, 6.5, 9.5] {
        for x in [-0.1, 0.1] {
            let p = tracks.at(x, z);
            assert!(p.depth > 0.02, "({x}, {z}): {p:?}");
        }
        assert_eq!(tracks.at(0.0, z).depth, 0.0, "between the skis at {z}");
    }
    assert_eq!(tracks.at(0.1, 11.0).depth, 0.0, "past where it stopped");
}
