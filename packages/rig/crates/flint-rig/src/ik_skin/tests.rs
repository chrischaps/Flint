//! IK on a skin's joints (#2363) on a leg shaped as Mixamo's are: the joints
//! in centimetres under an `Armature` node that scales them by 0.01 and turns
//! them +90° about X (the parent offset #294 put in the pose), on an entity
//! moved, turned and scaled in the world.

use super::*;
use crate::skeletal_clip::{JointCurve, JointTrack, SkeletalClip};
use flint_animation::clip::Interpolation;
use flint_animation::track::{Key, Quat, Track};
use flint_animation::{ClipNews, ClipPlaybackState};
use flint_core::components as comp;

/// Hips, thigh, shin, foot, toe: the leg hangs along the joints' +Z (the
/// Armature turns that to the model's -Y), 40 cm a bone.
fn leg() -> Skeleton {
    let s = std::f32::consts::FRAC_1_SQRT_2;
    let armature = {
        // scale 0.01, then +90° about X: column-major
        let c = 0.01;
        [
            [c, 0.0, 0.0, 0.0],
            [0.0, 0.0, c, 0.0],
            [0.0, -c, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ]
    };
    let at = |t: [f32; 3]| JointPose {
        translation: t,
        ..Default::default()
    };
    let mut hips = at([0.0, 0.0, -100.0]);
    // A turned joint, so the frames the solve converts through aren't the model's
    hips.rotation = [0.0, 0.0, s, s];
    Skeleton::from_rest(
        ["hips", "thigh", "shin", "foot", "toe"]
            .map(String::from)
            .to_vec(),
        vec![None, Some(0), Some(1), Some(2), Some(3)],
        vec![Some(armature), None, None, None, None],
        vec![
            hips,
            at([10.0, 0.0, 0.0]),
            at([0.0, 0.0, 40.0]),
            at([0.0, 0.0, 40.0]),
            at([0.0, 12.0, 0.0]),
        ],
    )
}

fn floats(v: &[f64]) -> toml::Value {
    toml::Value::Array(v.iter().map(|c| toml::Value::Float(*c)).collect())
}

fn place(world: &mut FlintWorld, name: &str, pos: [f64; 3]) -> EntityId {
    let id = world.spawn(name).unwrap();
    let mut t = toml::map::Map::new();
    t.insert("position".into(), floats(&pos));
    world
        .set_component(id, comp::TRANSFORM, toml::Value::Table(t))
        .unwrap();
    id
}

fn chain(joints: [&str; 3], target: &str, pole: &str) -> toml::Value {
    let mut c = toml::map::Map::new();
    c.insert(
        "joints".into(),
        toml::Value::Array(
            joints
                .iter()
                .map(|j| toml::Value::String(j.to_string()))
                .collect(),
        ),
    );
    c.insert("target".into(), toml::Value::String(target.into()));
    c.insert("pole".into(), toml::Value::String(pole.into()));
    toml::Value::Table(c)
}

struct Bench {
    world: FlintWorld,
    sync: SkeletalSync,
    ik: SkinIk,
    skier: EntityId,
    goal: EntityId,
}

/// The skier 2 m along X, turned 30° about Y and scaled 1.5; the goal in
/// reach of the hip, the pole in front of the knee.
fn bench() -> Bench {
    let mut world = FlintWorld::new();
    let skier = place(&mut world, "skier", [2.0, 0.0, -1.0]);
    world
        .set_field(
            skier,
            comp::TRANSFORM,
            "rotation",
            floats(&[0.0, 30.0, 0.0]),
        )
        .unwrap();
    world
        .set_field(skier, comp::TRANSFORM, "scale", floats(&[1.5, 1.5, 1.5]))
        .unwrap();
    let goal = place(&mut world, "goal", [0.0, 0.0, 0.0]);
    place(&mut world, "knee_pole", [0.0, 0.0, 0.0]);
    let mut ik = toml::map::Map::new();
    ik.insert(
        "chains".into(),
        toml::Value::Array(vec![chain(["thigh", "shin", "foot"], "goal", "knee_pole")]),
    );
    world
        .set_component(skier, IK_SKIN, toml::Value::Table(ik))
        .unwrap();
    let mut sync = SkeletalSync::new();
    sync.add_skeleton(skier, leg());
    let mut b = Bench {
        world,
        sync,
        ik: SkinIk::new(),
        skier,
        goal,
    };
    // Goal: the rest foot pulled up 25 cm and 10 cm forward; pole ahead
    let foot = b.joint_world("foot");
    let hip = b.joint_world("thigh");
    b.put(
        "goal",
        foot + Vec3::new(0.0, 0.25 * 1.5, 0.0) + b.forward() * 0.1,
    );
    b.put("knee_pole", (hip + foot) * 0.5 + b.forward() * 2.0);
    b
}

impl Bench {
    fn to_world(&self) -> [[f32; 4]; 4] {
        self.world.get_world_matrix(self.skier).unwrap()
    }

    /// The skier's forward (its model's +Z) in the world.
    fn forward(&self) -> Vec3 {
        let m = self.to_world();
        Vec3::new(m[2][0], m[2][1], m[2][2]).normalized()
    }

    fn joint_world(&self, name: &str) -> Vec3 {
        let s = self.sync.skeleton(&self.skier).unwrap();
        let g = s.global_matrices[s.joint_index(name).unwrap()];
        let m = self.to_world();
        let p = [g[3][0], g[3][1], g[3][2]];
        let c = |r: usize| m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r];
        Vec3::new(c(0), c(1), c(2))
    }

    fn put(&mut self, name: &str, p: Vec3) {
        let id = self.world.get_id(name).unwrap();
        self.world
            .set_field(
                id,
                comp::TRANSFORM,
                "position",
                floats(&[p.x as f64, p.y as f64, p.z as f64]),
            )
            .unwrap();
    }

    fn solve(&mut self) {
        self.ik.run(&mut self.sync, &self.world);
    }

    fn goal_at(&self) -> Vec3 {
        self.world.get_world_position(self.goal).unwrap()
    }

    fn set_chain(&mut self, key: &str, value: toml::Value) {
        let mut chains = self
            .world
            .view(self.skier, IK_SKIN)
            .raw("chains")
            .cloned()
            .unwrap();
        chains.as_array_mut().unwrap()[0]
            .as_table_mut()
            .unwrap()
            .insert(key.into(), value);
        self.world
            .set_field(self.skier, IK_SKIN, "chains", chains)
            .unwrap();
    }
}

fn dist(a: Vec3, b: Vec3) -> f32 {
    (a - b).length()
}

#[test]
fn the_foot_lands_on_the_target_and_the_knee_bends_toward_the_pole() {
    let mut b = bench();
    let (hip, knee_was) = (b.joint_world("thigh"), b.joint_world("shin"));
    b.solve();
    let foot = b.joint_world("foot");
    assert!(
        dist(foot, b.goal_at()) < 1e-4,
        "foot {foot:?} goal {:?} warned {:?}",
        b.goal_at(),
        b.ik.warned
    );
    // Bone lengths kept (40 cm x 1.5)
    let knee = b.joint_world("shin");
    assert!((dist(hip, knee) - 0.6).abs() < 1e-4);
    assert!((dist(knee, foot) - 0.6).abs() < 1e-4);
    assert!(
        dist(hip, b.joint_world("thigh")) < 1e-6,
        "the hip stays put"
    );
    // The knee moved forward, toward the pole
    assert!(
        (knee - knee_was).dot(&b.forward()) > 0.05,
        "knee {knee:?} was {knee_was:?}"
    );
}

#[test]
fn the_composed_pose_is_left_and_solving_again_changes_nothing() {
    let mut b = bench();
    let composed = b.sync.composed_pose(&b.skier).unwrap();
    b.solve();
    let first = b.sync.skeleton(&b.skier).unwrap().bone_matrices.clone();
    for _ in 0..5 {
        b.solve();
    }
    let again = &b.sync.skeleton(&b.skier).unwrap().bone_matrices;
    assert_eq!(&first, again, "every solve starts from the composed pose");
    let after = b.sync.composed_pose(&b.skier).unwrap();
    let rot = |p: &[JointPose]| p.iter().map(|j| j.rotation).collect::<Vec<_>>();
    assert_eq!(rot(&composed), rot(&after));
}

#[test]
fn a_target_moved_round_and_back_gives_the_first_answer() {
    let mut b = bench();
    b.solve();
    let first = b.sync.skeleton(&b.skier).unwrap().bone_matrices.clone();
    let home = b.goal_at();
    for step in 0..120 {
        let a = step as f32 * 0.1;
        b.put(
            "goal",
            home + Vec3::new(a.cos() * 0.2 - 0.2, a.sin() * 0.15, 0.1 * a.sin()),
        );
        b.solve();
        let foot = b.joint_world("foot");
        assert!(dist(foot, b.goal_at()) < 2e-4, "step {step}");
    }
    b.put("goal", home);
    b.solve();
    let back = &b.sync.skeleton(&b.skier).unwrap().bone_matrices;
    for (m, n) in first.iter().zip(back) {
        for (c, d) in m.iter().zip(n) {
            for (x, y) in c.iter().zip(d) {
                assert!((x - y).abs() < 1e-5, "twist drifted: {m:?} vs {n:?}");
            }
        }
    }
}

#[test]
fn past_reach_the_leg_points_straight_at_the_target() {
    let mut b = bench();
    let hip = b.joint_world("thigh");
    b.put("goal", hip + Vec3::new(3.0, -1.0, 0.5));
    b.solve();
    let foot = b.joint_world("foot");
    let reach = dist(hip, foot);
    assert!(reach > 1.19 && reach <= 1.2 + 1e-4, "reach {reach}");
    let d = (foot - hip).normalized();
    let t = (b.goal_at() - hip).normalized();
    assert!(d.dot(&t) > 0.9999, "{d:?} vs {t:?}");
}

#[test]
fn weight_blends_and_zero_or_off_or_gone_gives_the_composed_pose_back() {
    let mut b = bench();
    let rest = b.joint_world("foot");
    b.solve();
    let solved = b.joint_world("foot");

    b.set_chain("weight", toml::Value::Float(0.5));
    b.solve();
    let half = b.joint_world("foot");
    assert!(
        dist(half, rest) > 0.01 && dist(half, solved) > 0.01,
        "half way"
    );

    b.set_chain("weight", toml::Value::Float(0.0));
    b.solve();
    assert!(dist(b.joint_world("foot"), rest) < 1e-5);

    b.set_chain("weight", toml::Value::Float(1.0));
    b.set_chain("enabled", toml::Value::Boolean(false));
    b.solve();
    assert!(dist(b.joint_world("foot"), rest) < 1e-5);

    b.set_chain("enabled", toml::Value::Boolean(true));
    b.solve();
    assert!(dist(b.joint_world("foot"), solved) < 1e-5);
    b.world.remove_component(b.skier, IK_SKIN).unwrap();
    b.solve();
    assert!(
        dist(b.joint_world("foot"), rest) < 1e-5,
        "the component gone, the composed pose is drawn again"
    );
}

#[test]
fn a_chain_that_cannot_solve_warns_once_and_leaves_the_others() {
    let mut b = bench();
    let rest = b.joint_world("foot");
    let mut chains = b
        .world
        .view(b.skier, IK_SKIN)
        .raw("chains")
        .cloned()
        .unwrap();
    let list = chains.as_array_mut().unwrap();
    list.insert(0, chain(["thigh", "shinn", "foot"], "goal", "knee_pole"));
    list.insert(1, chain(["shin", "thigh", "foot"], "goal", "knee_pole"));
    list.insert(2, chain(["thigh", "shin", "foot"], "nowhere", "knee_pole"));
    b.world
        .set_field(b.skier, IK_SKIN, "chains", chains)
        .unwrap();
    b.solve();
    b.solve();
    assert_eq!(b.ik.warned.len(), 3, "{:?}", b.ik.warned);
    // The fourth chain, the good one, still solved
    assert!(dist(b.joint_world("foot"), b.goal_at()) < 1e-4);
    assert!(dist(rest, b.goal_at()) > 0.1);
    let skeleton = b.sync.skeleton(&b.skier).unwrap();
    assert_eq!(
        joint(skeleton, "shinn").unwrap_err(),
        "the skin has no joint `shinn` (did you mean `shin`?)"
    );
}

/// A clip swinging the thigh ±35° about the joints' X, a walk's stride.
fn stride() -> SkeletalClip {
    let swing = |deg: f32| {
        let h = deg.to_radians() * 0.5;
        Quat([h.sin(), 0.0, 0.0, h.cos()])
    };
    SkeletalClip {
        name: "walk".into(),
        duration: 1.0,
        joint_tracks: vec![JointTrack {
            joint_index: 1,
            curve: JointCurve::Rotation(Track::new(
                Interpolation::Linear,
                vec![
                    Key::new(0.0, swing(-35.0)),
                    Key::new(0.5, swing(35.0)),
                    Key::new(1.0, swing(-35.0)),
                ],
            )),
        }],
    }
}

#[test]
fn the_foot_holds_its_target_while_a_clip_swings_the_leg() {
    let mut b = bench();
    b.sync.add_clip(stride());
    let mut state = ClipPlaybackState::new("walk".into(), 1.0, true, true);
    let mut news = ClipNews::default();
    let mut swung = Vec::new();
    for frame in 0..90 {
        b.sync
            .advance_and_compute(b.skier, &mut state, 1.0 / 60.0, &mut news);
        swung.push(b.joint_world("foot"));
        b.solve();
        let foot = b.joint_world("foot");
        assert!(
            dist(foot, b.goal_at()) < 1e-4,
            "frame {frame}: foot {foot:?} goal {:?}",
            b.goal_at()
        );
    }
    let spread = swung
        .iter()
        .map(|p| dist(*p, swung[0]))
        .fold(0.0f32, f32::max);
    assert!(
        spread > 0.3,
        "the clip swings the foot ({spread} m) before the solve"
    );
}

/// A skeleton posed once and advanced by no clip since (a spawned model's
/// copy of one that plays): a joint a script turns (#2362) stays turned
/// under the solve, and is given back.
#[test]
fn a_joint_turned_after_the_last_clip_stays_turned_under_the_solve() {
    let mut b = bench();
    let skeleton = b.sync.skeleton_mut(&b.skier).unwrap();
    skeleton.posed = skeleton.local_poses.clone();
    let toe = skeleton.joint_index("toe").unwrap();
    b.solve();
    let still = b.sync.skeleton(&b.skier).unwrap().bone_matrices.clone();

    let turn = flint_core::euler_deg_to_quat(0.0, 40.0, 0.0);
    assert!(b.sync.follow_joint_turns(b.skier, &[(toe, turn)]));
    b.sync.pose_offsets_now(b.skier);
    b.solve();
    let turned = b.sync.skeleton(&b.skier).unwrap().bone_matrices.clone();
    assert_ne!(turned[toe], still[toe], "the toe keeps the script's turn");
    assert_eq!(turned[..toe], still[..toe], "the leg is solved as before");
    assert!(dist(b.joint_world("foot"), b.goal_at()) < 1e-4);

    assert!(b.sync.follow_joint_turns(b.skier, &[]));
    b.sync.pose_offsets_now(b.skier);
    b.solve();
    let back = &b.sync.skeleton(&b.skier).unwrap().bone_matrices;
    assert_eq!(back, &still, "the turn cleared, the toe is back");
}
