//! `set_joint_rotation` / `clear_joint_rotation` from a real script (#2362):
//! the call writes `skeleton.joint_rotations`, and the skeletal kind lays the
//! turn on the joint the next frame exactly as the previewer's
//! `--pose-bone` does (`Rig::set_joint_offset`), with a clip playing or none.

use flint_animation::clip::Interpolation;
use flint_animation::AnimationSystem;
use flint_core::{euler_deg_to_quat, EntityId};
use flint_ecs::FlintWorld;
use flint_rig::skeletal_clip::{JointTrack, SkeletalClip};
use flint_rig::skeleton::{JointPose, Skeleton};
use flint_rig::Rig as _;
use flint_scene::load_scene_string;
use flint_schema::SchemaRegistry;
use flint_script::engine::ScriptEngine;

const IDENT: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

const DT: f64 = 1.0 / 60.0;

const SPINE: usize = 1;
const HEAD: usize = 2;

/// Hips, spine one up, head one above that: Mixamo's names.
fn spine() -> Skeleton {
    let at = |y: f32| JointPose {
        translation: [0.0, y, 0.0],
        ..JointPose::default()
    };
    let mut skeleton = Skeleton {
        joint_names: vec![
            "mixamorig:Hips".into(),
            "mixamorig:Spine".into(),
            "mixamorig:Head".into(),
        ],
        parents: vec![None, Some(0), Some(1)],
        inverse_bind_matrices: vec![IDENT; 3],
        parent_offsets: vec![None; 3],
        local_poses: vec![at(0.0), at(1.0), at(1.0)],
        rest_poses: vec![at(0.0), at(1.0), at(1.0)],
        bone_matrices: vec![IDENT; 3],
        global_matrices: vec![IDENT; 3],
        posed: Vec::new(),
    };
    skeleton.compute_bone_matrices();
    skeleton
}

/// Sways the hips along X, so the clip moves every frame.
fn sway() -> SkeletalClip {
    SkeletalClip {
        name: "idle".into(),
        duration: 2.0,
        joint_tracks: vec![JointTrack::translation(
            0,
            Interpolation::Linear,
            &[(0.0, [0.0; 3]), (2.0, [1.0, 0.0, 0.0])],
        )],
    }
}

const ANIMATED: &str = r#"
[scene]
name = "Joint turns"

[entities.skier.animator]
clip = "idle"
playing = true
loop = true

[entities.skier.skeleton]
skin = "rig"

[entities.skier.cue]
op = ""
joint = ""
"#;

const STILL: &str = r#"
[scene]
name = "Joint turns, no clip"

[entities.skier.skeleton]
skin = "rig"

[entities.skier.cue]
op = ""
joint = ""
"#;

/// The script does what the test cues, once.
const SCRIPT: &str = r#"
fn on_update() {
    let me = self_entity();
    let op = get_field(me, "cue", "op");
    let joint = get_field(me, "cue", "joint");
    if op == "turn" {
        set_joint_rotation(me, joint, 0.0, 40, 0.0);
    } else if op == "clear" {
        clear_joint_rotation(me, joint);
    }
    set_field(me, "cue", "op", "");
}
"#;

struct Skier {
    world: FlintWorld,
    engine: ScriptEngine,
    anim: AnimationSystem,
    /// The same skeleton and clip, turned by hand: what the turn must be.
    by_hand: AnimationSystem,
    id: EntityId,
}

impl Skier {
    fn new(scene: &str) -> Self {
        let (mut world, _) = load_scene_string(scene, &SchemaRegistry::new()).unwrap();
        let id = world.get_id("skier").unwrap();
        let mut engine = ScriptEngine::new();
        engine.declare_enabled_module(&flint_rig::player::RIG_MODULE);
        engine.errors_mut().set_quiet(true);
        let ast = engine.compile(SCRIPT).unwrap();
        engine.add_script(id, ast, "skier.rhai".into());
        engine.call_inits(&mut world);
        let system = || {
            let mut anim = AnimationSystem::new();
            anim.add_skeletal_clip(sway());
            anim.add_skeleton(id, spine());
            anim.skeletal_mut()
                .add_skinned([(id, "skier.glb".to_string())]);
            anim
        };
        Skier {
            world,
            engine,
            anim: system(),
            by_hand: system(),
            id,
        }
    }

    /// Scripts, then the skeletal tier, as the player orders a frame; the
    /// hand-turned system steps beside it.
    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.engine.call_updates(&mut self.world);
            self.anim.follow(&self.world);
            self.anim.advance_skeletal(&mut self.world, DT);
            self.by_hand.follow(&self.world);
            self.by_hand.advance_skeletal(&mut self.world, DT);
        }
    }

    fn cue(&mut self, op: &str, joint: &str) {
        for (field, v) in [("op", op), ("joint", joint)] {
            self.world
                .set_field(self.id, "cue", field, toml::Value::String(v.into()))
                .unwrap();
        }
    }

    fn bones(&self) -> Vec<[[f32; 4]; 4]> {
        self.anim.bone_matrices(&self.id).unwrap().to_vec()
    }

    fn bones_by_hand(&self) -> Vec<[[f32; 4]; 4]> {
        self.by_hand.bone_matrices(&self.id).unwrap().to_vec()
    }

    fn turn_by_hand(&mut self, joint: usize, degrees: Option<[f32; 3]>) {
        let q = degrees.map(|[x, y, z]| euler_deg_to_quat(x, y, z));
        self.by_hand.set_joint_offset(self.id, joint, q);
    }
}

#[test]
fn a_script_turns_a_playing_skeletons_spine_as_the_previewer_does() {
    let mut skier = Skier::new(ANIMATED);
    skier.frames(10);
    let unturned = skier.bones();
    assert_eq!(unturned, skier.bones_by_hand());

    skier.cue("turn", "mixamorig:Spine");
    skier.turn_by_hand(SPINE, Some([0.0, 40.0, 0.0]));
    skier.frames(1);
    assert!(
        skier.engine.errors().all().is_empty(),
        "{:?}",
        skier.engine.errors().all()
    );
    assert_ne!(
        skier.bones()[HEAD],
        unturned[HEAD],
        "the spine carries the head round"
    );
    assert_eq!(skier.bones(), skier.bones_by_hand());

    // It holds while the clip plays on
    skier.frames(30);
    assert_eq!(skier.bones(), skier.bones_by_hand());

    skier.cue("clear", "mixamorig:Spine");
    skier.turn_by_hand(SPINE, None);
    skier.frames(1);
    assert_eq!(skier.bones(), skier.bones_by_hand());
    assert!(skier
        .world
        .get_components(skier.id)
        .and_then(|c| c.get("skeleton"))
        .and_then(|s| s.get("joint_rotations"))
        .and_then(|t| t.as_table())
        .is_some_and(|t| t.is_empty()));
}

#[test]
fn a_skeleton_no_clip_plays_shows_its_turn() {
    let mut skier = Skier::new(STILL);
    skier.frames(1);
    let unturned = skier.bones();

    skier.cue("turn", "mixamorig:Spine");
    skier.turn_by_hand(SPINE, Some([0.0, 40.0, 0.0]));
    skier.frames(1);
    assert_ne!(skier.bones()[HEAD], unturned[HEAD]);
    assert_eq!(skier.bones(), skier.bones_by_hand());

    skier.cue("clear", "mixamorig:Spine");
    skier.frames(1);
    assert_eq!(skier.bones(), unturned);
}

#[test]
fn a_hand_offset_on_another_joint_outlives_the_scripts_turns() {
    let mut skier = Skier::new(ANIMATED);
    // The previewer's turn, on the head, in both systems
    skier
        .anim
        .set_joint_offset(skier.id, HEAD, Some(euler_deg_to_quat(20.0, 0.0, 0.0)));
    skier.turn_by_hand(HEAD, Some([20.0, 0.0, 0.0]));

    skier.cue("turn", "mixamorig:Spine");
    skier.turn_by_hand(SPINE, Some([0.0, 40.0, 0.0]));
    skier.frames(2);
    skier.cue("clear", "mixamorig:Spine");
    skier.turn_by_hand(SPINE, None);
    skier.frames(2);
    assert_eq!(skier.bones(), skier.bones_by_hand());
    assert!(skier
        .anim
        .joint_offsets(&skier.id)
        .unwrap()
        .contains_key(&HEAD));
}

#[test]
fn an_unknown_joint_is_said_once_and_turns_nothing() {
    let mut skier = Skier::new(ANIMATED);
    skier.cue("turn", "Spine1");
    skier.frames(1);
    skier.cue("turn", "Spine1");
    skier.frames(5);
    assert_eq!(skier.bones(), skier.bones_by_hand());

    let said: Vec<_> = skier
        .world
        .read_reports()
        .snapshot()
        .into_iter()
        .filter(|d| d.code == "unknown-joint")
        .collect();
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0].field.as_deref(), Some("joint_rotations.Spine1"));
    assert!(
        said[0]
            .hint
            .as_deref()
            .is_some_and(|h| h.contains("\"mixamorig:Spine\"")),
        "{:?}",
        said[0].hint
    );
}

#[test]
fn turning_an_entity_with_no_skeleton_is_a_script_error() {
    let scene = r#"
[scene]
name = "No skeleton"

[entities.crate.cue]
op = "turn"
joint = "mixamorig:Spine"
"#;
    let (mut world, _) = load_scene_string(scene, &SchemaRegistry::new()).unwrap();
    let id = world.get_id("crate").unwrap();
    let mut engine = ScriptEngine::new();
    engine.declare_enabled_module(&flint_rig::player::RIG_MODULE);
    engine.errors_mut().set_quiet(true);
    let ast = engine.compile(SCRIPT).unwrap();
    engine.add_script(id, ast, "crate.rhai".into());
    engine.call_inits(&mut world);
    engine.call_updates(&mut world);

    let errors = engine.errors().all();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0]
            .message
            .contains("set_joint_rotation: `crate` has no skeleton"),
        "{}",
        errors[0].message
    );
    assert!(world.get_components(id).unwrap().get("skeleton").is_none());
}
