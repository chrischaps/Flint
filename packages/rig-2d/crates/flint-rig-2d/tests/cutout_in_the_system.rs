//! A cutout rig driven through `AnimationSystem` as the player drives it
//! (`initialize`, then one `update` a frame), watched where a player sees
//! it: its bones' transforms and the events scripts hear (#1625's
//! done-when: a walk and a run blended, a cue on a footstep).
//!
//! The rig is a leg: a `hip` bone and a `paw` entity hanging from it. The
//! walk swings the hip from +20 to -20 degrees; the run from +60 to -60.
//! Both are one second, with a footstep at 0.25 of the walk.

use flint_animation::AnimationSystem;
use flint_core::components as comp;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_rig::bones::BONE;
use flint_rig_2d::kind::CutoutKind;
use flint_rig_2d::CUTOUT;
use flint_runtime::RuntimeSystem;

const DT: f64 = 1.0 / 60.0;

const CLIPS: &str = r#"
[clip.walk]
duration = 1.0
events = [{ time = 0.25, name = "footstep" }]
[clip.walk.bones.hip]
rotate = [[0.0, 20.0], [0.5, -20.0], [1.0, 20.0]]

[clip.run]
duration = 1.0
[clip.run.bones.hip]
rotate = [[0.0, 60.0], [0.5, -60.0], [1.0, 60.0]]
"#;

struct Fox {
    world: FlintWorld,
    system: AnimationSystem,
    root: EntityId,
    paw: EntityId,
}

impl Fox {
    fn new(animator: &str) -> Self {
        let mut world = FlintWorld::new();
        let root = world.spawn("fox").unwrap();
        let hip = world.spawn("hip").unwrap();
        world.set_parent(hip, root).unwrap();
        world
            .set_component(hip, BONE, toml::Value::Table(Default::default()))
            .unwrap();
        // The paw a unit below the hip
        let paw = world.spawn("paw").unwrap();
        world.set_parent(paw, hip).unwrap();
        world
            .set_component(
                paw,
                comp::TRANSFORM,
                toml::from_str("position = [0.0, -1.0, 0.0]").unwrap(),
            )
            .unwrap();
        world
            .set_component(root, CUTOUT, toml::from_str("clips = \"fox\"").unwrap())
            .unwrap();
        world
            .set_component(root, comp::ANIMATOR, toml::from_str(animator).unwrap())
            .unwrap();
        let mut kind = CutoutKind::default();
        kind.add_clips("fox", flint_rig_2d::clip::parse(CLIPS).unwrap());
        let mut system = AnimationSystem::new();
        system.add_kind(Box::new(kind));
        system.initialize(&mut world).unwrap();
        Fox {
            world,
            system,
            root,
            paw,
        }
    }

    fn frames(&mut self, n: usize) -> Vec<String> {
        let mut heard = Vec::new();
        for _ in 0..n {
            self.system.update(&mut self.world, DT).unwrap();
            for e in self.system.drain_clip_events() {
                assert_eq!(e.entity_id, self.root);
                heard.push(format!("{}:{}", e.clip_name, e.event));
            }
        }
        heard
    }

    /// The hip's swing, in degrees, read off the paw: 0 hanging straight
    /// down, positive forward (+X).
    fn swing(&self) -> f32 {
        let p = self.world.get_world_position(self.paw).unwrap();
        p.x.atan2(-p.y).to_degrees()
    }
}

#[test]
fn a_walk_poses_the_bones_and_says_its_footstep() {
    let mut fox = Fox::new("clip = \"walk\"\nplaying = true\nloop = true");
    fox.frames(1);
    assert!((fox.swing() - 20.0).abs() < 1.5, "{}", fox.swing());
    // Half a cycle on: swung back
    let heard = fox.frames(29);
    assert!((fox.swing() + 20.0).abs() < 1.5, "{}", fox.swing());
    assert_eq!(heard, ["walk:footstep"], "once, a quarter of the way in");
    // Round the loop again: the footstep again, once
    let heard = fox.frames(60);
    assert_eq!(heard, ["walk:footstep"]);
}

#[test]
fn a_run_layer_blends_into_the_walk_by_its_weight() {
    let swing_at = |weight: f32| {
        let mut fox = Fox::new(&format!(
            "clip = \"walk\"\nplaying = true\nloop = true\n\
             layers = [{{ clip = \"run\", weight = {weight}, mode = \"override\" }}]"
        ));
        fox.frames(1);
        fox.swing()
    };
    // A frame in: each clip a sixtieth of a second along
    let (walk, half, run) = (swing_at(0.0), swing_at(0.5), swing_at(1.0));
    assert!((walk - 18.67).abs() < 0.1, "{walk}");
    assert!((run - 56.0).abs() < 0.1, "{run}");
    // Joint by joint, halfway between
    assert!((half - (walk + run) / 2.0).abs() < 0.05, "{half}");
}

#[test]
fn a_stopped_rig_holds_and_says_nothing() {
    let mut fox = Fox::new("clip = \"walk\"\nplaying = false");
    let heard = fox.frames(90);
    assert!(heard.is_empty(), "{heard:?}");
    assert!((fox.swing() - 20.0).abs() < 1.5, "{}", fox.swing());
}
