//! #1819: a package reads the ground from its fixed step, through the
//! Package API alone (what a game's package made by `flint init --package`
//! depends on): the scene's [`SceneGround`] in the run's resources, and
//! [`SceneGround::at`] for the height, normal and layer weights at a point
//! in one call. What a ski package's edge angle and snow drag read.

use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_geometry::heightmap::{HeightGrid, Heightmap};
use flint_package::bind::{GroundPoint, GroundTile, SceneGround, SplatWeights};
use flint_package::{FixedCtx, Resources, Subsystem};
use flint_runtime::{EventBus, InputState, StateConfig};

/// A package's subsystem that asks the ground under its skier each step.
struct Ski {
    at: [f32; 2],
    read: Vec<GroundPoint>,
}

impl Subsystem for Ski {
    fn name(&self) -> &'static str {
        "ski"
    }

    fn fixed_update(&mut self, ctx: &mut FixedCtx) {
        if let Some(ground) = ctx.resources.get::<SceneGround>() {
            self.read.push(ground.at(self.at[0], self.at[1]));
        }
    }
}

/// A 30-degree slope down +z: 5 x 5 samples over 40 m, falling
/// tan(30) m a metre, painted all layer 3 (ice).
fn slope() -> SceneGround {
    let fall = 30f32.to_radians().tan() * 40.0;
    let heights: Vec<f32> = (0..25).map(|i| 1.0 - (i / 5) as f32 / 4.0).collect();
    SceneGround::one(GroundTile {
        entity: EntityId::from_raw(1),
        name: "slope".into(),
        grid: HeightGrid {
            columns: 0,
            rows: 0,
            heights: Vec::new(),
            width: 40.0,
            depth: 40.0,
        },
        origin: [0.0, 0.0, 0.0],
        heightmap: Heightmap::from_raw(heights, 5, 5),
        size: [40.0, 40.0],
        height_scale: fall,
        chunks: 1,
        splat: SplatWeights::new(1, 1, vec![0, 0, 0, 255]),
        range: None,
    })
}

#[test]
fn a_packages_fixed_step_reads_the_ground_under_a_point() {
    let mut world = FlintWorld::new();
    let input = InputState::new();
    let mut events = EventBus::default();
    let policy = StateConfig::playing();
    let mut resources = Resources::new();
    resources.insert(slope());
    let mut ski = Ski {
        at: [20.0, 20.0],
        read: Vec::new(),
    };
    ski.fixed_update(&mut FixedCtx {
        world: &mut world,
        dt: 1.0 / 120.0,
        step: (0, 1),
        input: &input,
        events: &mut events,
        policy: &policy,
        resources: &mut resources,
    });
    let [p] = ski.read[..] else {
        panic!("one step, one reading: {:?}", ski.read);
    };
    assert!((p.slope_degrees() - 30.0).abs() < 1e-3, "{p:?}");
    // Leaning down the slope, toward +z
    assert!(p.normal[2] > 0.49 && p.normal[0].abs() < 1e-6, "{p:?}");
    assert_eq!(p.layer(), 3);
    assert_eq!(p.weights, [0.0, 0.0, 0.0, 1.0]);
    let half = 30f32.to_radians().tan() * 20.0;
    assert!((p.height - half).abs() < 1e-3, "{p:?}");
}
