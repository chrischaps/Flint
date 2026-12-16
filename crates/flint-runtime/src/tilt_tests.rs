use super::*;
use crate::{InputConfig, InputState};

fn close(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance
}

fn assert_vec(got: [f32; 3], want: [f32; 3]) {
    for i in 0..3 {
        assert!(close(got[i], want[i], 1e-4), "got {got:?}, want {want:?}");
    }
}

/// Gravity in the device's frame the long way, from the W3C's rotation
/// `R = Rz(alpha) Rx(beta) Ry(gamma)` (device to earth): `R^T (0, 0, -1)`.
fn gravity_by_matrix(alpha: f64, beta: f64, gamma: f64) -> [f64; 3] {
    type M = [[f64; 3]; 3];
    let (a, b, g) = (alpha.to_radians(), beta.to_radians(), gamma.to_radians());
    let rz: M = [
        [a.cos(), -a.sin(), 0.0],
        [a.sin(), a.cos(), 0.0],
        [0.0, 0.0, 1.0],
    ];
    let rx: M = [
        [1.0, 0.0, 0.0],
        [0.0, b.cos(), -b.sin()],
        [0.0, b.sin(), b.cos()],
    ];
    let ry: M = [
        [g.cos(), 0.0, g.sin()],
        [0.0, 1.0, 0.0],
        [-g.sin(), 0.0, g.cos()],
    ];
    let mul = |p: M, q: M| {
        let mut out = [[0.0; 3]; 3];
        for (i, row) in out.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = (0..3).map(|k| p[i][k] * q[k][j]).sum();
            }
        }
        out
    };
    let r = mul(mul(rz, rx), ry);
    // R^T times (0, 0, -1) is minus R's third row
    [-r[2][0], -r[2][1], -r[2][2]]
}

/// The triple a browser gives for a device whose gravity (in its own
/// frame) is `d`: beta in [-180, 180), gamma in [-90, 90), as the spec
/// ranges them. This is where the angles jump.
fn browser_angles(d: [f64; 3]) -> (f64, f64) {
    let s = if -d[2] >= 0.0 { 1.0 } else { -1.0 };
    let beta = (-d[1]).atan2(s * (d[0] * d[0] + d[2] * d[2]).sqrt());
    let gamma = (d[0] * s).atan2(-d[2] * s);
    (beta.to_degrees(), gamma.to_degrees())
}

/// A device's own gravity for screen-frame gravity `s` at `screen_angle`.
fn device_of(s: [f32; 3], screen_angle: f64) -> [f64; 3] {
    let a = screen_angle.to_radians();
    let (sa, ca) = (a.sin(), a.cos());
    let (x, y) = (s[0] as f64, s[1] as f64);
    [x * ca + y * sa, -x * sa + y * ca, s[2] as f64]
}

#[test]
fn the_closed_form_is_the_w3c_rotation() {
    for (alpha, beta, gamma) in [
        (0.0, 0.0, 0.0),
        (30.0, 45.0, -20.0),
        (200.0, -120.0, 80.0),
        (10.0, 170.0, -89.0),
        (350.0, -10.0, 60.0),
    ] {
        let want = gravity_by_matrix(alpha, beta, gamma);
        let got = screen_gravity(alpha, beta, gamma, 0.0);
        assert_vec(got, want.map(|v| v as f32));
    }
}

#[test]
fn upright_reads_down_the_screen_in_every_way_round() {
    // Portrait, upright: beta 90
    assert_vec(screen_gravity(0.0, 90.0, 0.0, 0.0), [0.0, -1.0, 0.0]);
    // Landscape, turned counterclockwise (the top to the left): the
    // device's x points up, gravity is down its x, gamma -90
    assert_vec(screen_gravity(0.0, 0.0, -90.0, 90.0), [0.0, -1.0, 0.0]);
    // Landscape the other way (the top to the right): gamma 90, angle 270
    assert_vec(screen_gravity(0.0, 0.0, 90.0, 270.0), [0.0, -1.0, 0.0]);
    // Lying flat, face up
    assert_vec(screen_gravity(0.0, 0.0, 0.0, 90.0), [0.0, 0.0, -1.0]);
}

#[test]
fn alpha_never_moves_the_tilt() {
    // Turning in a chair turns the compass, not the lean
    let a = screen_gravity(0.0, 40.0, -70.0, 90.0);
    let b = screen_gravity(123.0, 40.0, -70.0, 90.0);
    assert_vec(a, b);
}

/// A phone in landscape at `screen_angle`, reclined `recline` degrees and
/// turned `roll` clockwise, as the browser would read it to the page.
fn read_as_browser(roll: f32, recline: f32, screen_angle: f64) -> [f32; 3] {
    let device = device_of(gravity_at(roll, recline), screen_angle);
    let (beta, gamma) = browser_angles(device);
    screen_gravity(77.0, beta, gamma, screen_angle)
}

#[test]
fn landscape_either_way_round_leans_the_same_way() {
    for angle in [90.0, 270.0, 0.0, 180.0] {
        let mut tilt = TiltState::default();
        tilt.set_gravity(read_as_browser(0.0, 35.0, angle));
        tilt.set_gravity(read_as_browser(12.0, 35.0, angle));
        let (roll, pitch) = tilt.angles();
        assert!(close(roll, 12.0, 0.01), "angle {angle}: roll {roll}");
        assert!(close(pitch, 0.0, 0.01), "angle {angle}: pitch {pitch}");
        tilt.set_gravity(read_as_browser(-20.0, 50.0, angle));
        let (roll, pitch) = tilt.angles();
        assert!(close(roll, -20.0, 0.01), "angle {angle}: roll {roll}");
        assert!(close(pitch, 15.0, 0.01), "angle {angle}: pitch {pitch}");
    }
}

#[test]
fn the_angles_jump_at_upright_and_the_tilt_does_not() {
    // A landscape phone tipped through upright, top toward the player to
    // top away, turned 10 degrees clockwise all the while: the browser's
    // beta swings by about 180 and gamma wraps, and the readings glide
    let mut tilt = TiltState::default();
    tilt.set_gravity(read_as_browser(0.0, 0.0, 90.0));
    let mut last: Option<((f64, f64), (f32, f32))> = None;
    let mut jumped = false;
    for step in 0..=40 {
        let recline = -10.0 + step as f32 * 0.5;
        let device = device_of(gravity_at(10.0, recline), 90.0);
        let euler = browser_angles(device);
        tilt.set_gravity(screen_gravity(0.0, euler.0, euler.1, 90.0));
        let read = tilt.angles();
        if let Some((euler0, read0)) = last {
            if (euler.0 - euler0.0).abs() > 90.0 || (euler.1 - euler0.1).abs() > 90.0 {
                jumped = true;
            }
            assert!(
                close(read.0, read0.0, 0.01),
                "roll {} then {}",
                read0.0,
                read.0
            );
            assert!(
                close(read.1 - read0.1, 0.5, 0.01),
                "pitch {} then {}",
                read0.1,
                read.1
            );
        }
        assert!(close(read.0, 10.0, 0.01), "roll {}", read.0);
        last = Some((euler, read));
    }
    assert!(jumped, "the sweep never crossed the angles' jump");
}

#[test]
fn a_turn_of_the_wheel_leaves_the_pitch_and_a_tip_the_roll() {
    let mut tilt = TiltState::default();
    tilt.set_gravity(gravity_at(0.0, 40.0));
    for roll in [-60.0, -25.0, 5.0, 45.0] {
        tilt.set_gravity(gravity_at(roll, 40.0));
        let (r, p) = tilt.angles();
        assert!(
            close(r, roll, 0.01) && close(p, 0.0, 0.01),
            "{roll}: {r}, {p}"
        );
    }
    for pitch in [-30.0, 10.0, 25.0] {
        tilt.set_gravity(gravity_at(0.0, 40.0 + pitch));
        let (r, p) = tilt.angles();
        assert!(
            close(r, 0.0, 0.01) && close(p, pitch, 0.01),
            "{pitch}: {r}, {p}"
        );
    }
}

#[test]
fn lying_flat_the_roll_rests() {
    let mut tilt = TiltState::default();
    tilt.set_gravity(gravity_at(0.0, 30.0));
    tilt.set_gravity(gravity_at(40.0, 88.0));
    let (roll, pitch) = tilt.angles();
    assert_eq!(roll, 0.0);
    assert!(close(pitch, 58.0, 0.01));
}

#[test]
fn recenter_makes_now_the_rest_and_waits_for_a_first_reading() {
    let mut tilt = TiltState::default();
    assert!(!tilt.available());
    assert_eq!(tilt.angles(), (0.0, 0.0));
    // Asked before any reading: the first one is the rest
    tilt.recenter();
    tilt.set_gravity(gravity_at(15.0, 20.0));
    assert!(tilt.available());
    assert_eq!(tilt.angles(), (0.0, 0.0));
    tilt.set_gravity(gravity_at(25.0, 30.0));
    let (roll, pitch) = tilt.angles();
    assert!(close(roll, 10.0, 0.01) && close(pitch, 10.0, 0.01));
    tilt.recenter();
    assert_eq!(tilt.angles(), (0.0, 0.0));
}

#[test]
fn a_stand_in_leans_from_the_neutral() {
    let mut tilt = TiltState::default();
    tilt.set_angles(20.0, -5.0);
    let (roll, pitch) = tilt.angles();
    assert!(close(roll, 20.0, 0.01) && close(pitch, -5.0, 0.01));
    tilt.set_angles(0.0, 0.0);
    assert!(close(tilt.angles().0, 0.0, 0.01));
}

#[test]
fn an_axis_reads_past_its_deadzone_to_its_range() {
    assert_eq!(tilt_axis_value(1.5, 0.0, 2.0, 30.0), 0.0);
    assert!(close(tilt_axis_value(16.0, 0.0, 2.0, 30.0), 0.5, 1e-6));
    assert!(close(tilt_axis_value(-16.0, 0.0, 2.0, 30.0), -0.5, 1e-6));
    assert_eq!(tilt_axis_value(45.0, 0.0, 2.0, 30.0), 1.0);
    assert_eq!(tilt_axis_value(-45.0, 0.0, 2.0, 30.0), -1.0);
    // A neutral of 10: 10 is rest
    assert_eq!(tilt_axis_value(10.0, 10.0, 2.0, 30.0), 0.0);
}

fn input(toml: &str) -> InputState {
    let mut state = InputState::new();
    state
        .load_bindings(InputConfig::from_toml_str(toml).expect("config reads"))
        .expect("bindings load");
    state
}

const LEAN: &str = r#"
[actions.lean]
kind = "axis1d"
bindings = [{ type = "tilt", axis = "roll", deadzone = 2.0, range = 30.0 }]

[actions.tip]
kind = "axis1d"
bindings = [{ type = "tilt", axis = "pitch", deadzone = 0.0, range = 20.0, invert_pitch = true }]

[actions.board]
kind = "axis2d"
bindings = [{ type = "tilt", axis = "both", deadzone = 0.0, range = 40.0 }]
"#;

#[test]
fn an_action_bound_to_tilt_reads_minus_one_to_one() {
    let mut state = input(LEAN);
    // No device: rest
    assert_eq!(state.action_value("lean"), 0.0);
    assert!(!state.tilt_available());

    state.set_tilt_angles(16.0, 0.0);
    assert!(state.tilt_available());
    assert!(close(state.action_value("lean"), 0.5, 1e-3));
    assert!(state.is_action_pressed("lean"));
    state.set_tilt_angles(-40.0, 0.0);
    assert!(close(state.action_value("lean"), -1.0, 1e-3));
    state.set_tilt_angles(1.0, 0.0);
    assert_eq!(state.action_value("lean"), 0.0);

    state.set_tilt_angles(0.0, 10.0);
    assert!(close(state.action_value("tip"), -0.5, 1e-3));

    state.set_tilt_angles(20.0, -20.0);
    let (x, y) = state.action_vec2("board");
    assert!(close(x, 0.5, 1e-3) && close(y, -0.5, 1e-3), "{x}, {y}");
}

#[test]
fn recenter_puts_the_action_back_at_rest() {
    let mut state = input(LEAN);
    state.set_tilt_angles(25.0, 0.0);
    assert!(state.action_value("lean") > 0.7);
    state.tilt_recenter();
    assert_eq!(state.action_value("lean"), 0.0);
    assert_eq!(state.tilt_angles(), (0.0, 0.0));
}

#[test]
fn a_tilt_binding_must_say_its_axis_and_fit_its_action() {
    let bad = |toml: &str| InputConfig::from_toml_str(toml).unwrap_err().to_string();
    let why = bad(r#"
[actions.lean]
kind = "axis1d"
bindings = [{ type = "tilt", axis = "both" }]
"#);
    assert!(why.contains("axis2d"), "{why}");
    let why = bad(r#"
[actions.lean]
kind = "axis2d"
bindings = [{ type = "tilt", axis = "roll" }]
"#);
    assert!(why.contains("axis2d"), "{why}");
    let why = bad(r#"
[actions.lean]
kind = "axis1d"
bindings = [{ type = "tilt", axis = "roll", deadzone = 30.0, range = 20.0 }]
"#);
    assert!(why.contains("range"), "{why}");
    let why = bad(r#"
[actions.lean]
kind = "axis1d"
bindings = [{ type = "tilt" }]
"#);
    assert!(why.contains("axis"), "{why}");
}

#[test]
fn a_tilt_binding_has_a_label() {
    let config = InputConfig::from_toml_str(LEAN).unwrap();
    let label = crate::binding_label(&config.actions["board"].bindings[0]);
    assert_eq!(label, "Tilt");
    let label = crate::binding_label(&config.actions["lean"].bindings[0]);
    assert_eq!(label, "Tilt:roll");
}
