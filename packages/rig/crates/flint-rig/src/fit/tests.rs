//! Clips fitted from one body to another (#2440): the bodies differ in size,
//! in how their joints are turned at rest, in the order they are listed and
//! in the units above them, and are held to one another in model space, by
//! the skeleton's own matrices.

use super::*;
use crate::skeletal_sync::SkeletalSync;
use flint_animation::clip::Interpolation;
use flint_animation::{AnimLayer, ClipNews, ClipPlaybackState, LayerMode};
use flint_core::{quat_from_axis_angle, quat_mul as qmul};

const WHO: EntityId = EntityId(1);

/// (joint, parent, its place in model space, on a body with hips at 1 m)
const PLAN: [(&str, &str, [f32; 3]); 9] = [
    ("root", "", [0.0, 0.0, 0.0]),
    ("hips", "root", [0.0, 1.0, 0.0]),
    ("thigh.L", "hips", [0.1, 0.95, 0.0]),
    ("shin.L", "thigh.L", [0.12, 0.5, 0.02]),
    ("foot.L", "shin.L", [0.12, 0.08, 0.0]),
    ("thigh.R", "hips", [-0.1, 0.95, 0.0]),
    ("shin.R", "thigh.R", [-0.12, 0.5, 0.02]),
    ("foot.R", "shin.R", [-0.12, 0.08, 0.0]),
    ("chest", "hips", [0.0, 1.35, 0.0]),
];

/// A body `size` times the plan, each joint turned at rest by its own amount
/// of `roll`. `other` lists the right leg first and puts it all in
/// centimetres under an `Armature` turned a quarter, as Mixamo does.
fn person(size: f32, roll: f32, other: bool) -> Skeleton {
    let mut plan = PLAN.to_vec();
    if other {
        plan.sort_by_key(|(name, ..)| match *name {
            "root" => 0,
            "hips" => 1,
            n if n.ends_with(".R") => 2,
            "chest" => 3,
            _ => 4,
        });
    }
    let armature = other.then(|| {
        let c = 0.01;
        [
            [c, 0.0, 0.0, 0.0],
            [0.0, 0.0, c, 0.0],
            [0.0, -c, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ]
    });
    let armature_turn = quat_from_axis_angle([1.0, 0.0, 0.0], std::f32::consts::FRAC_PI_2);
    let units = if other { 100.0 } else { 1.0 };
    let conj = |q: [f32; 4]| [-q[0], -q[1], -q[2], q[3]];
    let turned = |q: [f32; 4], v: [f32; 3]| {
        let r = qmul(&qmul(&q, &[v[0], v[1], v[2], 0.0]), &conj(q));
        [r[0], r[1], r[2]]
    };
    let above = |parent: Option<usize>, globals: &[[f32; 4]]| match parent {
        Some(p) => globals[p],
        None if other => armature_turn,
        None => [0.0, 0.0, 0.0, 1.0],
    };
    let mut globals: Vec<[f32; 4]> = Vec::new();
    let (mut parents, mut rest) = (Vec::new(), Vec::new());
    for (i, (_, parent, place)) in plan.iter().enumerate() {
        let p = plan.iter().position(|(n, ..)| n == parent);
        let axis = [[0.0, 1.0, 0.0], [0.6, 0.0, 0.8], [1.0, 0.0, 0.0]][i % 3];
        let global = quat_from_axis_angle(axis, roll * (i as f32 + 1.0));
        let from = p.map_or([0.0; 3], |p| plan[p].2);
        let over = above(p, &globals);
        let along = std::array::from_fn(|c| (place[c] - from[c]) * size * units);
        rest.push(JointPose {
            translation: turned(conj(over), along),
            rotation: qmul(&conj(over), &global),
            scale: [1.0; 3],
        });
        globals.push(global);
        parents.push(p);
    }
    let mut offsets = vec![None; plan.len()];
    offsets[0] = armature;
    let names = plan.iter().map(|(n, ..)| n.to_string()).collect();
    Skeleton::from_rest(names, parents, offsets, rest)
}

/// How far each joint is turned from its rest, in the model's axes, at `t`:
/// a stride for `"walk"`, a lean of the chest for `"lean"`.
fn turn_at(clip: &str, joint: &str, t: f32) -> [f32; 4] {
    let s = (std::f32::consts::TAU * t).sin();
    let (axis, degrees) = match (clip, joint) {
        ("walk", "thigh.L") => ([1.0, 0.0, 0.0], 30.0 * s),
        ("walk", "thigh.R") => ([1.0, 0.0, 0.0], -30.0 * s),
        ("walk", "shin.L" | "shin.R") => ([1.0, 0.0, 0.0], 20.0 + 15.0 * s),
        ("walk", "hips") => ([0.0, 1.0, 0.0], 8.0 * s),
        ("lean", "chest") => ([0.0, 0.0, 1.0], 25.0 * s),
        ("stand", "hips") => ([0.0, 1.0, 0.0], 5.0),
        _ => ([1.0, 0.0, 0.0], 0.0),
    };
    quat_from_axis_angle(axis, (degrees as f32).to_radians())
}

/// How far the hips are from their rest, on a body with hips at 1 m.
fn hips_at(clip: &str, t: f32) -> [f32; 3] {
    let c = (std::f32::consts::TAU * 2.0 * t).cos();
    match clip {
        "walk" => [0.02 * c, -0.06 + 0.02 * c, 0.01],
        "stand" => [0.03, -0.01, 0.0],
        _ => [0.0; 3],
    }
}

/// `clip` made for `skeleton`, whose hips stand at `size`: a second long.
fn made(clip: &str, skeleton: &Skeleton, size: f32) -> SkeletalClip {
    let frames = Body::of(skeleton).frames();
    let narrow = |q: Quat64| q.map(|v| v as f32);
    let wide = |q: [f32; 4]| q.map(f64::from);
    let times = || (0..=16).map(|k| k as f32 / 16.0);
    let mut joint_tracks = Vec::new();
    for (j, name) in skeleton.joint_names.iter().enumerate() {
        let moves = match clip {
            "lean" => name == "chest",
            "stand" => name == "hips",
            _ => name != "root" && name != "chest",
        };
        if !moves {
            continue;
        }
        let keys = times()
            .map(|t| {
                let turned = quat_mul(wide(turn_at(clip, name, t)), frames[j].turn);
                let local = quat_mul(conjugate(frames[j].above_turn), turned);
                Key::new(f64::from(t), Quat(narrow(local)))
            })
            .collect();
        joint_tracks.push(JointTrack {
            joint_index: j,
            curve: JointCurve::Rotation(Track::new(Interpolation::Linear, keys)),
        });
        if name == "hips" {
            let into = inverse(&frames[j].above).unwrap();
            let rest = skeleton.rest_poses[j].translation;
            let keys: Vec<(f64, [f32; 3])> = times()
                .map(|t| {
                    let moved = hips_at(clip, t).map(|v| f64::from(v * size));
                    let local = apply(&into, moved);
                    let at = std::array::from_fn(|c| rest[c] + local[c] as f32);
                    (f64::from(t), at)
                })
                .collect();
            joint_tracks.push(JointTrack::translation(j, Interpolation::Linear, &keys));
        }
    }
    SkeletalClip {
        name: clip.into(),
        duration: 1.0,
        joint_tracks,
    }
}

fn playing(clip: &str) -> ClipPlaybackState {
    ClipPlaybackState::new(clip.to_string(), 1.0, true, true)
}

fn step(sync: &mut SkeletalSync, state: &mut ClipPlaybackState, dt: f64) {
    sync.advance_and_compute(WHO, state, dt, &mut ClipNews::default());
}

/// Every joint's place in model space, by name.
fn places(sync: &SkeletalSync) -> Vec<(&'static str, [f32; 3])> {
    PLAN.iter()
        .map(|(n, ..)| (*n, sync.joint_position(&WHO, n).unwrap()))
        .collect()
}

fn furthest(a: &[(&str, [f32; 3])], b: &[(&str, [f32; 3])], scale: f32) -> f32 {
    a.iter()
        .zip(b)
        .flat_map(|((_, p), (_, q))| (0..3).map(move |c| (p[c] - q[c] * scale).abs()))
        .fold(0.0, f32::max)
}

/// A tall one's clip on a body 0.6 times its size, rolled another way, its
/// joints in another order and in centimetres: at every frame each joint is
/// where the tall one's is, at 0.6 of it.
#[test]
fn a_clip_fits_a_body_of_another_size_order_and_units() {
    let (tall, short) = (person(1.2, 0.0, false), person(0.72, 0.4, true));
    let walk = made("walk", &tall, 1.2);
    let mut theirs = SkeletalSync::new();
    theirs.add_clip_made_for(walk.clone(), &tall);
    theirs.add_skeleton(WHO, tall.clone());
    let mut ours = SkeletalSync::new();
    ours.add_clip_made_for(walk.clone(), &tall);
    ours.add_skeleton(WHO, short.clone());
    // As it was before: by place in the list, at the tall one's height
    let mut raw = SkeletalSync::new();
    raw.add_clip(walk);
    raw.add_skeleton(WHO, short);

    let (mut a, mut b, mut c) = (playing("walk"), playing("walk"), playing("walk"));
    let mut lost: f32 = 0.0;
    for _ in 0..40 {
        step(&mut theirs, &mut a, 0.037);
        step(&mut ours, &mut b, 0.037);
        step(&mut raw, &mut c, 0.037);
        let off = furthest(&places(&ours), &places(&theirs), 0.6);
        assert!(off < 1e-4, "a joint is {off} m off");
        lost = lost.max(furthest(&places(&raw), &places(&theirs), 0.6));
    }
    assert!(lost > 0.2, "unfitted, the clip is only {lost} m off");
    assert!((ours.clip_size(&WHO, "walk") - 0.6).abs() < 1e-5);
    assert_eq!(theirs.clip_size(&WHO, "walk"), 1.0);
    assert!(ours.take_misfits().is_empty());
}

/// On its own skeleton, and on another entity's just like it, the clip is the
/// one that was registered: no copy, so no bit of it changes.
#[test]
fn a_clip_on_its_own_body_is_left_alone() {
    let tall = person(1.2, 0.3, false);
    let mut shelf = ClipShelf::default();
    shelf.add(made("walk", &tall, 1.2), Some(&tall));
    let twin = EntityId(2);
    for who in [WHO, twin] {
        shelf.embody(who, &tall.clone());
        shelf.fit(who, "walk");
        assert!(std::ptr::eq(
            shelf.worn(&who, "walk").unwrap(),
            shelf.get("walk").unwrap()
        ));
    }
    assert!(shelf.fitted.is_empty());
}

/// Where only the list's order differs, the keys that come back are the ones
/// that went in.
#[test]
fn the_same_rest_gives_back_the_same_keys() {
    let tall = person(1.2, 0.3, false);
    let mut reordered = Body::of(&tall);
    // "chest", the last, hangs from the hips and carries nothing
    for list in [&mut reordered.names] {
        let last = list.pop().unwrap();
        list.insert(2, last);
    }
    let last = reordered.rest.pop().unwrap();
    reordered.rest.insert(2, last);
    let last = reordered.parents.pop().unwrap();
    reordered.parents.insert(2, last);
    for p in reordered.parents.iter_mut().flatten() {
        if *p >= 2 {
            *p += 1;
        }
    }
    let walk = made("walk", &tall, 1.2);
    let (fitted, missing) = fit_clip(&walk, &Body::of(&tall), &reordered);
    let fitted = fitted.unwrap();
    assert!(missing.is_empty());
    assert!((fitted.size - 1.0).abs() < 1e-6);
    for (was, is) in walk.joint_tracks.iter().zip(&fitted.clip.joint_tracks) {
        let moved = if was.joint_index >= 2 { 1 } else { 0 };
        assert_eq!(is.joint_index, was.joint_index + moved);
        let (a, b): (Vec<f32>, Vec<f32>) = match (&was.curve, &is.curve) {
            (JointCurve::Rotation(a), JointCurve::Rotation(b)) => (
                a.keys.iter().flat_map(|k| k.value.0).collect(),
                b.keys.iter().flat_map(|k| k.value.0).collect(),
            ),
            (JointCurve::Translation(a), JointCurve::Translation(b)) => (
                a.keys.iter().flat_map(|k| k.value).collect(),
                b.keys.iter().flat_map(|k| k.value).collect(),
            ),
            _ => panic!("a track changed what it moves"),
        };
        for (a, b) in a.iter().zip(&b) {
            assert!((a - b).abs() < 1e-6, "{a} became {b}");
        }
    }
}

/// Halfway through a crossfade from a clip fitted to it to one of its own,
/// under an override layer that is fitted too, a body stands where it does
/// when all three were made for it.
#[test]
fn it_holds_through_a_crossfade_and_under_a_layer() {
    let (tall, short) = (person(1.2, 0.0, false), person(0.72, 0.4, true));
    let mut lent = SkeletalSync::new();
    let mut own = SkeletalSync::new();
    for clip in ["walk", "lean"] {
        lent.add_clip_made_for(made(clip, &tall, 1.2), &tall);
        own.add_clip_made_for(made(clip, &short, 0.72), &short);
    }
    for sync in [&mut lent, &mut own] {
        sync.add_clip_made_for(made("stand", &short, 0.72), &short);
        sync.add_skeleton(WHO, short.clone());
    }
    for mode in [LayerMode::Override, LayerMode::Additive] {
        let start = || {
            let mut state = playing("walk");
            state.blend_target = "stand".into();
            state.blend_duration = 0.8;
            state.layers = vec![AnimLayer {
                clip: "lean".into(),
                weight: 0.7,
                mode,
                speed: 1.0,
                ..Default::default()
            }];
            state
        };
        let (mut a, mut b) = (start(), start());
        for _ in 0..30 {
            step(&mut lent, &mut a, 0.05);
            step(&mut own, &mut b, 0.05);
            let off = furthest(&places(&lent), &places(&own), 1.0);
            assert!(off < 1e-4, "{mode:?}: a joint is {off} m off");
        }
        assert_eq!(a.clip_name, "stand", "the crossfade landed");
    }
}

/// A cubic clip's curve between two keys is the fitted curve: tangents are
/// turned and scaled with the values, and not moved by the rest.
#[test]
fn tangents_go_with_the_values() {
    let (tall, short) = (person(1.2, 0.1, false), person(0.6, 0.5, true));
    let hips = 1;
    let rest = tall.rest_poses[hips].translation;
    let keys = vec![
        Key::cubic(0.0, [0.0; 3], rest, [0.3, -0.8, 0.1]),
        Key::cubic(1.0, [0.2, 0.4, -0.5], rest, [0.0; 3]),
    ];
    let clip = SkeletalClip {
        name: "hop".into(),
        duration: 1.0,
        joint_tracks: vec![JointTrack {
            joint_index: hips,
            curve: JointCurve::Translation(Track::new(Interpolation::CubicSpline, keys)),
        }],
    };
    let mut theirs = SkeletalSync::new();
    theirs.add_clip_made_for(clip.clone(), &tall);
    theirs.add_skeleton(WHO, tall.clone());
    let mut ours = SkeletalSync::new();
    ours.add_clip_made_for(clip, &tall);
    ours.add_skeleton(WHO, short);
    let (mut a, mut b) = (playing("hop"), playing("hop"));
    for _ in 0..9 {
        step(&mut theirs, &mut a, 0.1);
        step(&mut ours, &mut b, 0.1);
        let off = furthest(&places(&ours), &places(&theirs), 0.5);
        assert!(off < 1e-4, "a joint is {off} m off");
    }
}

/// A joint the body hasn't got is left out and named once; a body with none
/// of the clip's joints plays it by place, as every clip was before.
#[test]
fn joints_a_body_has_not_got_are_left_out_and_said_once() {
    let tall = person(1.2, 0.0, false);
    let mut armless = person(0.9, 0.0, false);
    armless.joint_names[4] = "hoof.L".into();
    let mut stranger = person(0.9, 0.0, false);
    for name in &mut stranger.joint_names {
        name.insert_str(0, "bip_");
    }
    let mut sync = SkeletalSync::new();
    let walk = made("walk", &tall, 1.2);
    let tracks = walk.joint_tracks.len();
    sync.add_clip_made_for(walk, &tall);
    sync.add_skeleton(WHO, armless);
    let mut state = playing("walk");
    step(&mut sync, &mut state, 0.1);
    step(&mut sync, &mut state, 0.1);
    let misfits = sync.take_misfits();
    assert_eq!(misfits.len(), 1);
    assert_eq!(misfits[0].missing, ["foot.L"]);
    assert!(!misfits[0].strangers);

    let mut shelf = ClipShelf::default();
    shelf.add(made("walk", &tall, 1.2), Some(&tall));
    shelf.embody(WHO, &stranger);
    shelf.fit(WHO, "walk");
    let misfits = shelf.take_misfits();
    assert!(misfits[0].strangers);
    assert_eq!(shelf.worn(&WHO, "walk").unwrap().joint_tracks.len(), tracks);
    assert_eq!(shelf.size(&WHO, "walk"), 1.0);
}

/// A clip registered again is fitted again.
#[test]
fn a_clip_replaced_is_fitted_afresh() {
    let (tall, short) = (person(1.2, 0.0, false), person(0.6, 0.0, false));
    let mut shelf = ClipShelf::default();
    shelf.embody(WHO, &short);
    shelf.add(made("walk", &tall, 1.2), Some(&tall));
    shelf.fit(WHO, "walk");
    assert!((shelf.size(&WHO, "walk") - 0.5).abs() < 1e-6);
    shelf.add(made("walk", &short, 0.6), Some(&short));
    shelf.fit(WHO, "walk");
    assert_eq!(shelf.size(&WHO, "walk"), 1.0);
}
