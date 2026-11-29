//! The listener hears the way the camera looks, whichever camera placed it
//! (#1666): a first-person eye (pitch up from level, as the walker writes
//! it) and a script's camera (`Eye::looking`, from where it is and what it
//! looks at) give the same ears, and those ears favour what is ahead of
//! the eye, above or below it, left or right of it.

use super::AudioEngine;
use crate::pan::{Ears, Falloff};
use crate::remote::Link;
use flint_core::Vec3;
use flint_runtime::Eye;

const FALLOFF: Falloff = Falloff {
    min: 1.0,
    max: 20.0,
    rolloff: 2.0,
};

/// Where an eye with this yaw and pitch looks, as the camera's
/// `update_first_person` and the walker's `camera_target` work it out.
fn forward(yaw: f32, pitch: f32) -> Vec3 {
    Vec3::new(
        pitch.cos() * yaw.sin(),
        pitch.sin(),
        pitch.cos() * yaw.cos(),
    )
}

fn offset(at: Vec3, by: Vec3, k: f32) -> Vec3 {
    Vec3::new(at.x + by.x * k, at.y + by.y * k, at.z + by.z * k)
}

/// The two cameras' eyes looking the same way from `at`: a walker's, built
/// as the first-person package builds it, and a script camera's.
fn eyes(at: Vec3, yaw: f32, pitch: f32) -> [(&'static str, Eye); 2] {
    let target = offset(at, forward(yaw, pitch), 1.0);
    let first_person = Eye {
        position: at,
        target,
        yaw,
        pitch,
        fov: None,
        roll: 0.0,
    };
    // A chase camera's distance from what it looks at, not a unit step
    let script = Eye::looking(at, offset(at, forward(yaw, pitch), 6.5));
    [("first-person", first_person), ("script camera", script)]
}

/// The engine's ears once the kernel has moved its listener to `eye`.
fn ears_at(eye: &Eye) -> Ears {
    let mut engine = AudioEngine::silent();
    engine.start_remote(Link::default());
    engine.create_listener(eye.position).unwrap();
    engine.update_listener(eye.position, eye.yaw, eye.pitch);
    engine.ears()
}

fn loudness(ears: &Ears, source: Vec3) -> f32 {
    let (l, r) = ears.gains(glam::Vec3::new(source.x, source.y, source.z), &FALLOFF);
    l + r
}

#[test]
fn a_listener_looking_up_hears_above_and_looking_down_hears_below() {
    let at = Vec3::new(2.0, 1.6, -3.0);
    let (above, below) = (
        Vec3::new(at.x, at.y + 4.0, at.z),
        Vec3::new(at.x, at.y - 4.0, at.z),
    );
    for yaw in [0.0f32, 0.9, -2.2, std::f32::consts::PI] {
        for (pitch, up) in [(0.7f32, true), (-0.7, false)] {
            for (camera, eye) in eyes(at, yaw, pitch) {
                let ears = ears_at(&eye);
                let (a, b) = (loudness(&ears, above), loudness(&ears, below));
                let case = format!("{camera} yaw {yaw} pitch {pitch}: above {a} below {b}");
                // As far either way, so only which way it faces differs
                if up {
                    assert!(a > b * 1.05, "{case}");
                } else {
                    assert!(b > a * 1.05, "{case}");
                }
            }
        }
    }
}

#[test]
fn a_sound_on_the_eyes_right_is_in_the_right_ear() {
    let at = Vec3::new(0.0, 1.6, 0.0);
    for yaw in [0.0f32, 0.9, -2.2, std::f32::consts::PI] {
        for pitch in [0.0f32, 0.6, -0.6] {
            for (camera, eye) in eyes(at, yaw, pitch) {
                let ears = ears_at(&eye);
                // The screen's right: forward × up, in a right-handed world
                let f = forward(yaw, 0.0);
                let right = Vec3::new(-f.z, 0.0, f.x);
                let source = offset(at, right, 4.0);
                let (l, r) = ears.gains(glam::Vec3::new(source.x, source.y, source.z), &FALLOFF);
                assert!(r > l * 1.5, "{camera} yaw {yaw} pitch {pitch}: {l} {r}");
                // Straight ahead is centred, both ears alike
                let ahead = offset(at, forward(yaw, pitch), 4.0);
                let (l, r) = ears.gains(glam::Vec3::new(ahead.x, ahead.y, ahead.z), &FALLOFF);
                assert!((l - r).abs() < 1e-4, "{camera} ahead: {l} {r}");
            }
        }
    }
}

#[test]
fn both_cameras_looking_the_same_way_give_the_same_ears() {
    let at = Vec3::new(-1.0, 2.0, 5.0);
    for (yaw, pitch) in [(0.3f32, 0.8f32), (-1.7, -0.9), (2.8, 0.0)] {
        let [(_, walker), (_, script)] = eyes(at, yaw, pitch);
        let (a, b) = (ears_at(&walker), ears_at(&script));
        assert!(
            a.orientation.abs_diff_eq(b.orientation, 1e-5)
                || a.orientation.abs_diff_eq(-b.orientation, 1e-5),
            "yaw {yaw} pitch {pitch}: {:?} {:?}",
            a.orientation,
            b.orientation
        );
    }
}
