//! Two-bone IK on a glTF skin's joints (#2363), through `AnimationSystem` as
//! the player steps it (`update` at `Stage::Animate`, `pose` at
//! `Stage::Pose`, then the bones it hands the GPU): the YBot's left foot
//! holds a target entity while its base clip walks.
//!
//! The fixtures' YBot has an idle and no walk, so the walk is made here on
//! its real joints: the thighs swing ±30° about their rest, the shins bend
//! on the way through and the hips bob, a stride a second. The skin, its
//! joints' frames and Mixamo's `Armature` node (0.01 scale, +90° X) are the
//! file's.

use flint_animation::clip::Interpolation;
use flint_animation::track::{Key, Quat, Track};
use flint_animation::AnimationSystem;
use flint_core::{quat_from_axis_angle, quat_mul, EntityId, Vec3};
use flint_ecs::FlintWorld;
use flint_rig::skeletal_clip::{JointCurve, JointTrack, SkeletalClip};
use flint_rig::skeleton::Skeleton;
use flint_rig::{Rig, IK_SKIN};
use flint_runtime::RuntimeSystem;
use std::path::Path;

const DT: f64 = 1.0 / 60.0;

fn load_ybot() -> Skeleton {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../tests/fixtures/scenes/models/YBot.glb");
    let imported = flint_import::import_gltf(&path).expect("import the YBot");
    Skeleton::from_imported(&imported.skeletons[0])
}

/// A walk on the YBot's joints: each thigh swings about its own X from its
/// rest, the two half a stride apart, each shin bends as its leg passes
/// under the body, and the hips bob.
fn walk(skeleton: &Skeleton) -> SkeletalClip {
    let joint = |name: &str| skeleton.joint_index(name).unwrap();
    let swung = |j: usize, phase: f32, amount: f32, bend: bool| {
        let rest = skeleton.rest_poses[j].rotation;
        let keys = (0..=16)
            .map(|k| {
                let t = k as f32 / 16.0;
                let s = (std::f32::consts::TAU * (t + phase)).sin();
                let deg = if bend {
                    amount * s.max(0.0)
                } else {
                    amount * s
                };
                let turn = quat_from_axis_angle([1.0, 0.0, 0.0], deg.to_radians());
                Key::new(t as f64, Quat(quat_mul(&rest, &turn)))
            })
            .collect();
        JointTrack {
            joint_index: j,
            curve: JointCurve::Rotation(Track::new(Interpolation::Linear, keys)),
        }
    };
    let hips = joint("mixamorig:Hips");
    let rest = skeleton.rest_poses[hips].translation;
    let bob = (0..=8)
        .map(|k| {
            let t = k as f64 / 8.0;
            let up = 3.0 * (std::f64::consts::TAU * 2.0 * t).cos() as f32;
            // The joints are centimetres under the Armature, which turns Z up
            (t, [rest[0], rest[1], rest[2] + up])
        })
        .collect::<Vec<_>>();
    SkeletalClip {
        name: "walk".into(),
        duration: 1.0,
        joint_tracks: vec![
            swung(joint("mixamorig:LeftUpLeg"), 0.0, 30.0, false),
            swung(joint("mixamorig:RightUpLeg"), 0.5, 30.0, false),
            swung(joint("mixamorig:LeftLeg"), 0.25, 40.0, true),
            swung(joint("mixamorig:RightLeg"), 0.75, 40.0, true),
            JointTrack::translation(hips, Interpolation::Linear, &bob),
        ],
    }
}

fn spawn(world: &mut FlintWorld, name: &str, toml_text: &str) -> EntityId {
    let id = world.spawn(name).unwrap();
    let table: toml::Table = toml::from_str(toml_text).unwrap();
    for (component, value) in table {
        world.set_component(id, &component, value).unwrap();
    }
    id
}

struct Walker {
    world: FlintWorld,
    system: AnimationSystem,
    ybot: EntityId,
    foot: usize,
}

/// The YBot stands at (1, 0, -2) turned 40° and walks in place; the target
/// is where its left foot is at rest, lifted 10 cm and moved 15 cm forward,
/// the pole a metre in front of its left knee.
fn walker(ik: bool) -> Walker {
    let mut world = FlintWorld::new();
    let ybot = spawn(
        &mut world,
        "ybot",
        r#"
        transform = { position = [1.0, 0.0, -2.0], rotation = [0.0, 40.0, 0.0] }
        skeleton = {}
        animator = { clip = "walk", playing = true, loop = true, autoplay = true }
        "#,
    );
    let skeleton = load_ybot();
    let foot = skeleton.joint_index("mixamorig:LeftFoot").unwrap();
    let knee = skeleton.joint_index("mixamorig:LeftLeg").unwrap();
    let mut rest = skeleton.clone();
    rest.compute_bone_matrices();
    let (foot_at, knee_at) = {
        let m = |j: usize| {
            let g = rest.global_matrices[j];
            Vec3::new(g[3][0], g[3][1], g[3][2])
        };
        (m(foot), m(knee))
    };
    // Model space: the YBot faces +Z, up is +Y
    let model_target = foot_at + Vec3::new(0.0, 0.10, 0.15);
    let model_pole = knee_at + Vec3::new(0.0, 0.0, 1.0);
    let to_world = world.get_world_matrix(ybot).unwrap();
    let put = |p: Vec3| {
        let c = |r: usize| {
            to_world[0][r] * p.x + to_world[1][r] * p.y + to_world[2][r] * p.z + to_world[3][r]
        };
        format!(
            "transform = {{ position = [{}, {}, {}] }}",
            c(0),
            c(1),
            c(2)
        )
    };
    spawn(&mut world, "left_boot", &put(model_target));
    spawn(&mut world, "left_knee_pole", &put(model_pole));
    if ik {
        world
            .set_component(
                ybot,
                IK_SKIN,
                toml::from_str::<toml::Table>(
                    r#"
                    [[chains]]
                    joints = ["mixamorig:LeftUpLeg", "mixamorig:LeftLeg", "mixamorig:LeftFoot"]
                    target = "left_boot"
                    pole = "left_knee_pole"
                    "#,
                )
                .unwrap()
                .into(),
            )
            .unwrap();
    }
    let mut system = AnimationSystem::new();
    system.add_skeletal_clip(walk(&skeleton));
    system.add_skeleton(ybot, skeleton);
    system.initialize(&mut world).unwrap();
    Walker {
        world,
        system,
        ybot,
        foot,
    }
}

impl Walker {
    /// One frame as the player steps it: `Stage::Animate`, then `Stage::Pose`.
    fn frame(&mut self) {
        self.system.update(&mut self.world, DT).unwrap();
        self.system.pose(&mut self.world);
    }

    /// The foot where the GPU draws it: the bone matrix the frame hands up,
    /// times the joint's bind (the inverse of its inverse bind), in the world.
    fn foot_drawn(&self) -> Vec3 {
        let skeleton = self.system.skeleton(&self.ybot).unwrap();
        let bone = self.system.bone_matrices(&self.ybot).unwrap()[self.foot];
        let bind =
            flint_core::projection::mat4_inverse_f64(&skeleton.inverse_bind_matrices[self.foot])
                .unwrap();
        let model: Vec<f32> = (0..3)
            .map(|r| (0..4).map(|k| bone[k][r] as f64 * bind[3][k]).sum::<f64>() as f32)
            .collect();
        let m = self.world.get_world_matrix(self.ybot).unwrap();
        let c = |r: usize| m[0][r] * model[0] + m[1][r] * model[1] + m[2][r] * model[2] + m[3][r];
        Vec3::new(c(0), c(1), c(2))
    }

    fn boot(&self) -> Vec3 {
        let id = self.world.get_id("left_boot").unwrap();
        self.world.get_world_position(id).unwrap()
    }
}

#[test]
fn the_ybots_foot_holds_its_target_while_its_base_clip_walks() {
    let mut walking = walker(false);
    let mut held = walker(true);
    let mut swing = 0.0f32;
    for frame in 0..120 {
        walking.frame();
        held.frame();
        swing = swing.max((walking.foot_drawn() - walking.boot()).length());
        let off = (held.foot_drawn() - held.boot()).length();
        assert!(
            off < 1e-3,
            "frame {frame}: the foot is drawn {:.1} mm off its target",
            off * 1000.0
        );
    }
    assert!(
        swing > 0.2,
        "without IK the walk carries the foot {swing:.2} m from the target"
    );
}

#[test]
fn the_rest_of_the_body_walks_as_the_clip_says() {
    let mut walking = walker(false);
    let mut held = walker(true);
    for _ in 0..37 {
        walking.frame();
        held.frame();
    }
    let a = walking.system.bone_matrices(&walking.ybot).unwrap();
    let b = held.system.bone_matrices(&held.ybot).unwrap();
    let skeleton = held.system.skeleton(&held.ybot).unwrap();
    let left_leg = skeleton
        .subtree_mask("mixamorig:LeftUpLeg")
        .expect("the left leg");
    for (j, (m, n)) in a.iter().zip(b).enumerate() {
        if left_leg[j] {
            continue;
        }
        assert_eq!(m, n, "{} moved", skeleton.joint_names[j]);
    }
    let foot = skeleton.joint_index("mixamorig:LeftFoot").unwrap();
    assert_ne!(a[foot], b[foot], "the left foot is the solve's");
}

/// The schema types each chain's `target` and `pole` as entities, so `flint
/// check` names one the scene lacks, and holds `weight` to 0..1.
#[test]
fn the_schema_types_each_chains_target_and_pole_as_an_entity() {
    let mut registry = flint_schema::SchemaRegistry::new();
    registry
        .load_component_string(include_str!("../../../schemas/components/ik_skin.toml"))
        .unwrap();
    let schema = registry.get_component(IK_SKIN).unwrap();
    let data: toml::Value = toml::from_str(
        r#"
        [[chains]]
        joints = ["mixamorig:LeftUpLeg", "mixamorig:LeftLeg", "mixamorig:LeftFoot"]
        target = "left_boot"
        pole = "left_knee_pole"
        "#,
    )
    .unwrap();
    let mut named: Vec<(String, String)> = flint_schema::references(schema, &data)
        .into_iter()
        .map(|r| (r.field, r.name))
        .collect();
    named.sort();
    assert_eq!(
        named,
        [
            ("chains[0].pole".to_string(), "left_knee_pole".to_string()),
            ("chains[0].target".to_string(), "left_boot".to_string()),
        ]
    );
    assert!(flint_schema::validate_component(schema, &data).is_empty());
    let mut heavy = data.clone();
    heavy["chains"][0]
        .as_table_mut()
        .unwrap()
        .insert("weight".into(), toml::Value::Float(2.0));
    let found = flint_schema::validate_component(schema, &heavy);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].code, "out-of-range");
}
