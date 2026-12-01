//! The one sampler's tests: the property sampler's and the joint sampler's
//! from before #1664, on one track type, and the stepped values'.

use super::*;

fn vec3(interpolation: Interpolation, keys: &[(f64, [f32; 3])]) -> Track<[f32; 3]> {
    Track::new(
        interpolation,
        keys.iter().map(|&(t, v)| Key::new(t, v)).collect(),
    )
}

fn close<const N: usize>(a: [f32; N], b: [f32; N]) -> bool {
    a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-4)
}

#[test]
fn an_empty_track_samples_its_types_empty_value() {
    assert_eq!(
        Track::<[f32; 3]>::new(Interpolation::Linear, vec![]).sample(0.5),
        [0.0; 3]
    );
    assert_eq!(
        Track::<Quat>::new(Interpolation::Linear, vec![]).sample(0.5),
        Quat::IDENTITY
    );
    assert_eq!(
        Track::<f32>::new(Interpolation::Linear, vec![]).sample(0.5),
        0.0
    );
}

#[test]
fn before_the_first_key_and_after_the_last_clamp() {
    let track = vec3(
        Interpolation::Linear,
        &[(1.0, [5.0, 10.0, 15.0]), (2.0, [10.0, 20.0, 30.0])],
    );
    assert_eq!(track.sample(0.0), [5.0, 10.0, 15.0]);
    assert_eq!(track.sample(5.0), [10.0, 20.0, 30.0]);
}

#[test]
fn linear_blends_each_component() {
    let track = vec3(
        Interpolation::Linear,
        &[(0.0, [0.0; 3]), (2.0, [10.0, 20.0, 30.0])],
    );
    assert!(close(track.sample(1.0), [5.0, 10.0, 15.0]));
}

#[test]
fn step_holds_the_previous_key() {
    let track = vec3(
        Interpolation::Step,
        &[(0.0, [1.0, 2.0, 3.0]), (1.0, [4.0, 5.0, 6.0])],
    );
    assert_eq!(track.sample(0.5), [1.0, 2.0, 3.0]);
}

#[test]
fn a_keys_time_samples_its_own_value() {
    let track = vec3(
        Interpolation::Linear,
        &[(0.0, [0.0; 3]), (1.0, [10.0; 3]), (2.0, [20.0; 3])],
    );
    assert_eq!(track.sample(1.0), [10.0; 3]);
}

#[test]
fn cubic_with_zero_tangents_never_collapses() {
    // Blender exports CUBICSPLINE with zero tangents: every sample stays
    // between the keys rather than dipping toward zero.
    let track = Track::new(
        Interpolation::CubicSpline,
        vec![
            Key::cubic(0.0, [0.0; 3], [1.0; 3], [0.0; 3]),
            Key::cubic(2.0, [0.0; 3], [1.0; 3], [0.0; 3]),
        ],
    );
    for i in 0..=20 {
        for c in track.sample(i as f64 * 0.1) {
            assert!((c - 1.0).abs() < 1e-6, "drifted to {c}");
        }
    }
}

#[test]
fn cubic_matches_gltfs_hermite() {
    // p0=0, m0=1, p1=2, m1=1 over a 2 s span at t = 0.5:
    // 0.5*0 + 0.125*2*1 + 0.5*2 + (-0.125)*2*1 = 1.0
    let mut track = Track::new(
        Interpolation::CubicSpline,
        vec![
            Key::cubic(0.0, [0.0; 3], [0.0; 3], [1.0, 0.0, 0.0]),
            Key::cubic(2.0, [1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0; 3]),
        ],
    );
    assert!((track.sample(1.0)[0] - 1.0).abs() < 1e-6);
    // A steeper out-tangent bends the middle up
    track.keys[0].out_tangent = Some([4.0, 0.0, 0.0]);
    assert!(track.sample(1.0)[0] > 1.0);
}

#[test]
fn a_cubic_key_without_tangents_is_flat() {
    // The property sampler's rule: no tangents eases in and out (smoothstep)
    let track = Track::new(
        Interpolation::CubicSpline,
        vec![Key::new(0.0, 0.0f32), Key::new(1.0, 1.0)],
    );
    assert!((track.sample(0.5) - 0.5).abs() < 1e-6);
    assert!((track.sample(0.25) - 0.15625).abs() < 1e-6);
}

#[test]
fn slerp_keeps_the_endpoints_and_unit_length() {
    let a = [0.0, 0.0, 0.0, 1.0];
    let b = [0.0, 0.7071, 0.0, 0.7071];
    assert!(close(slerp(&a, &b, 0.0), a));
    assert!(close(slerp(&a, &b, 1.0), b));
    let half = slerp(&a, &[0.0, 1.0, 0.0, 0.0], 0.5);
    let len = half.iter().map(|c| c * c).sum::<f32>().sqrt();
    assert!((len - 1.0).abs() < 1e-5, "{len}");
}

#[test]
fn slerp_goes_the_short_way() {
    // q and -q are one rotation: half way is still that rotation
    let r = slerp(&[0.0, 0.0, 0.0, 1.0], &[0.0, 0.0, 0.0, -1.0], 0.5);
    assert!((r[3].abs() - 1.0).abs() < 1e-4);
}

#[test]
fn a_rotation_track_slerps() {
    let track = Track::new(
        Interpolation::Linear,
        vec![
            Key::new(0.0, Quat::IDENTITY),
            Key::new(1.0, Quat([0.0, 0.7071, 0.0, 0.7071])),
        ],
    );
    assert!((track.sample(0.0).0[3] - 1.0).abs() < 1e-3);
    let mid = track.sample(0.5).0;
    assert!((mid.iter().map(|c| c * c).sum::<f32>().sqrt() - 1.0).abs() < 1e-5);
    // An eighth turn about Y: the slerp, not a blend of components
    assert!(close(mid, [0.0, 0.38268, 0.0, 0.92388]), "{mid:?}");
}

#[test]
fn a_cubic_rotation_is_normalised() {
    let track = Track::new(
        Interpolation::CubicSpline,
        vec![
            Key::cubic(
                0.0,
                Quat([0.0; 4]),
                Quat::IDENTITY,
                Quat([0.5, 0.0, 0.0, 0.0]),
            ),
            Key::cubic(
                1.0,
                Quat([0.5, 0.0, 0.0, 0.0]),
                Quat([0.7071068, 0.0, 0.0, 0.7071068]),
                Quat([0.0; 4]),
            ),
        ],
    );
    let q = track.sample(0.5).0;
    let len = q.iter().map(|c| c * c).sum::<f32>().sqrt();
    assert!((len - 1.0).abs() < 1e-5, "length {len}");
}

#[test]
fn a_cubic_rotation_survives_a_hemisphere_flip() {
    // One rotation keyed as q then -q (Blender's thighs): without
    // continuity the Hermite curve passes through zero and snaps ~180°.
    let q = Quat([0.0, 0.7071068, 0.0, 0.7071068]);
    let flat = Quat([0.0; 4]);
    let mut keys = vec![
        Key::cubic(0.0, flat, q, flat),
        Key::cubic(1.0, flat, q.negated(), flat),
    ];
    make_rotation_track_continuous(&mut keys);
    let track = Track::new(Interpolation::CubicSpline, keys);
    for i in 0..=10 {
        let v = track.sample(i as f64 * 0.1);
        assert!(v.dot(&q).abs() > 0.999, "drifted at step {i}: {v:?}");
    }
}

#[test]
fn a_stepped_value_holds_whatever_the_interpolation() {
    for interpolation in [
        Interpolation::Step,
        Interpolation::Linear,
        Interpolation::CubicSpline,
    ] {
        let track = Track::new(
            interpolation,
            vec![
                Key::new(0.0, Stepped(2_i64)),
                Key::new(1.0, Stepped(5)),
                Key::new(2.0, Stepped(-1)),
            ],
        );
        assert_eq!(track.sample(0.0), Stepped(2), "{interpolation:?}");
        assert_eq!(track.sample(0.99), Stepped(2), "{interpolation:?}");
        assert_eq!(track.sample(1.0), Stepped(5), "{interpolation:?}");
        assert_eq!(track.sample(1.5), Stepped(5), "{interpolation:?}");
        assert_eq!(track.sample(9.0), Stepped(-1), "{interpolation:?}");
    }
}

#[test]
fn shift_and_start_move_every_key() {
    let mut track = vec3(Interpolation::Linear, &[(0.5, [0.0; 3]), (1.5, [1.0; 3])]);
    assert_eq!(track.start(), Some(0.5));
    track.shift(-0.5);
    assert_eq!(
        track.keys.iter().map(|k| k.time).collect::<Vec<_>>(),
        [0.0, 1.0]
    );
}
