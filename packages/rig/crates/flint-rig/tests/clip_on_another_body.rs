//! One clip on two bodies (#2440), from the files: the tall walker's `Walk` on
//! the small walker, whose glTF has no clip and lists its joints in another
//! order, through `AnimationSystem` as the player steps it. The golden
//! `clip-fit` draws the same two.

use flint_animation::AnimationSystem;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_import::ImportResult;
use flint_rig::skeletal_clip::SkeletalClip;
use flint_rig::skeleton::Skeleton;
use flint_rig::Rig as _;
use flint_scene::load_scene_string;
use flint_schema::SchemaRegistry;
use flint_script::engine::ScriptEngine;
use std::path::Path;

const DT: f64 = 1.0 / 60.0;

const SCENE: &str = r#"
[scene]
name = "Two walkers"

[entities.tall.skeleton]
[entities.tall.animator]
clip = "Walk"
playing = true
loop = true

[entities.small.skeleton]
[entities.small.animator]
clip = "Walk"
playing = true
loop = true
[entities.small.told]
size = 0.0
"#;

const SCRIPT: &str = r#"
fn on_update() {
    let me = self_entity();
    set_field(me, "told", "size", clip_size(me));
}
"#;

fn walker(name: &str) -> ImportResult {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../goldens/scenes/models")
        .join(format!("{name}.glb"));
    flint_import::import_gltf(&path).expect("import a walker")
}

struct Pair {
    world: FlintWorld,
    system: AnimationSystem,
    engine: ScriptEngine,
    tall: EntityId,
    small: EntityId,
}

fn pair() -> Pair {
    let (world, _) = load_scene_string(SCENE, &SchemaRegistry::new()).unwrap();
    let (tall, small) = (
        world.get_id("tall").unwrap(),
        world.get_id("small").unwrap(),
    );
    let mut system = AnimationSystem::new();
    let (tall_file, small_file) = (walker("walker_tall"), walker("walker_small"));
    assert!(small_file.skeletal_clips.is_empty());
    let skeleton = Skeleton::from_imported(&tall_file.skeletons[0]);
    for clip in &tall_file.skeletal_clips {
        system.add_skeletal_clip_made_for(SkeletalClip::from_imported(clip), &skeleton);
    }
    system.add_skeleton(tall, skeleton);
    system.add_skeleton(small, Skeleton::from_imported(&small_file.skeletons[0]));
    system.skeletal_mut().add_skinned([
        (tall, "walker_tall".to_string()),
        (small, "walker_small".to_string()),
    ]);
    let mut engine = ScriptEngine::new();
    engine.declare_enabled_module(&flint_rig::player::RIG_MODULE);
    engine.add_script(small, engine.compile(SCRIPT).unwrap(), "small.rhai".into());
    Pair {
        world,
        system,
        engine,
        tall,
        small,
    }
}

impl Pair {
    fn frame(&mut self) {
        self.system.follow(&self.world);
        self.system.advance_skeletal(&mut self.world, DT);
    }

    fn at(&self, who: EntityId, joint: &str) -> [f32; 3] {
        self.system.joint_position(&who, joint).unwrap()
    }

    /// The ankle nearer the ground
    fn lower_foot(&self, who: EntityId) -> f32 {
        self.at(who, "foot.L")[1].min(self.at(who, "foot.R")[1])
    }
}

/// Both walk on the ground, stride for stride: the same foot in front, the
/// small one's stride as much shorter as its legs are, and right stays right.
#[test]
fn the_small_one_walks_the_tall_ones_walk_on_the_ground() {
    let mut p = pair();
    let mut strides = [0.0f32; 2];
    for _ in 0..60 {
        p.frame();
        for who in [p.tall, p.small] {
            let low = p.lower_foot(who);
            assert!((low - 0.075).abs() < 0.012, "an ankle at {low} m");
            assert!(p.at(who, "foot.L")[0] > 0.0 && p.at(who, "foot.R")[0] < 0.0);
            assert!(p.at(who, "head")[1] > p.at(who, "hips")[1]);
        }
        let stride = |who| p.at(who, "foot.L")[2] - p.at(who, "foot.R")[2];
        let (tall, small) = (stride(p.tall), stride(p.small));
        assert!(tall * small > -1e-3, "out of step: {tall} and {small}");
        strides[0] = strides[0].max(tall);
        strides[1] = strides[1].max(small);
    }
    let shorter = strides[1] / strides[0];
    assert!(
        (shorter - 0.4 / 0.86).abs() < 0.03,
        "a stride {shorter} as long"
    );
}

/// A script on the small one is told how much smaller it stands; the tall
/// one plays its own clip, and nothing is written on it.
#[test]
fn a_script_hears_the_clips_size() {
    let mut p = pair();
    p.engine.call_inits(&mut p.world);
    for _ in 0..3 {
        p.engine.call_updates(&mut p.world);
        p.frame();
    }
    let told = p.world.view(p.small, "told").f64("size", 0.0);
    let hips = |name: &str| {
        let mut rest = Skeleton::from_imported(&walker(name).skeletons[0]);
        rest.compute_bone_matrices();
        f64::from(rest.joint_position("hips").unwrap()[1])
    };
    let size = hips("walker_small") / hips("walker_tall");
    assert!((told - size).abs() < 1e-5, "{told}, not {size}");
    let tall = p.world.get_components(p.tall).unwrap();
    assert!(tall.get("skeleton").unwrap().get("clip_size").is_none());
}
