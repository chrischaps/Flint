//! The flight camera (#2346): behind a craft and above it along the
//! craft's own axes, so it follows through a loop and a roll with no
//! horizon of its own. It places the kernel's eye (`PlayerView::eye`) at
//! the frame's `Stage::View`, as the vehicle's chase camera does.
//!
//! **Its orientation is a quaternion** eased toward the craft's, never a
//! yaw and a pitch: the way it looks swings toward the nose at `lag`, and
//! its up turns about that toward the craft's up at `roll_lag`, slower, so
//! a roll reads as the world turning and a loop's top has no flip (the
//! issue's risk: a camera with a world up is undefined looking straight up
//! the loop's side). It sits at `distance` and `height` in that frame, so
//! the craft keeps its place in the shot at any speed, and looks at a
//! point `look_ahead` along the craft's nose, led `turn_lead` seconds into
//! the turn, so the shot opens toward where the craft is going.
//!
//! **It moves once a fixed step and is drawn between its steps as the
//! craft is** (#1683): the vehicle's scheme (`flint_vehicle`'s `chase`),
//! so at 144 Hz the craft holds still in the shot while physics draws it
//! a share of a step on.
//!
//! The kernel's eye has a roll and no up (`Eye::roll`, applied by the
//! player's `apply_camera_overrides` about a level basis), so the camera's
//! up goes out as the roll that basis needs ([`roll_for_up`]); only a look
//! within a hair of straight up or down, where that basis is undefined,
//! keeps the frame before's.

use super::model::{follow, Quat, V3};
use crate::{FLIGHT_CAMERA, FLIGHT_CONTROLLER};
use flint_core::{EntityId, Vec3};
use flint_ecs::FlintWorld;
use flint_physics::rapier::prelude::nalgebra::{Rotation3, Unit};
use flint_runtime::Eye;
use toml::Value;

/// A flight camera's tuning: the `flight_camera` fields that aren't
/// modifiers, each falling back to its schema default.
#[derive(Debug, Clone, PartialEq)]
pub struct CameraTuning {
    pub distance: f32,
    pub height: f32,
    pub look_ahead: f32,
    pub aim_height: f32,
    pub speed_pullback: f32,
    pub lag: f32,
    pub roll_lag: f32,
    pub turn_lead: f32,
    pub fov: f32,
    pub fov_speed: f32,
    pub fov_rate: f32,
    pub cut_distance: f32,
}

impl CameraTuning {
    pub fn read(world: &FlintWorld, entity: EntityId) -> Self {
        let v = world.view(entity, FLIGHT_CAMERA);
        Self {
            distance: v.f32("distance", 11.0).max(0.0),
            height: v.f32("height", 2.6),
            look_ahead: v.f32("look_ahead", 30.0).max(0.1),
            aim_height: v.f32("aim_height", 1.2),
            speed_pullback: v.f32("speed_pullback", 3.0),
            lag: v.f32("lag", 7.0).max(0.0),
            roll_lag: v.f32("roll_lag", 3.0).max(0.0),
            turn_lead: v.f32("turn_lead", 0.3).max(0.0),
            fov: v.f32("fov", 65.0).clamp(1.0, 179.0),
            fov_speed: v.f32("fov_speed", 22.0),
            fov_rate: v.f32("fov_rate", 3.0).max(0.0),
            cut_distance: v.f32("cut_distance", 25.0).max(0.0),
        }
    }
}

/// What a game wrote into `flight_camera`'s modifiers this frame.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CameraModifiers {
    pub shake: [f32; 3],
    pub fov_kick: f32,
    pub cut: bool,
    pub release: bool,
}

impl CameraModifiers {
    pub fn read(world: &FlintWorld, entity: EntityId) -> Self {
        let v = world.view(entity, FLIGHT_CAMERA);
        Self {
            shake: v.vec3("shake", [0.0; 3]),
            fov_kick: v.f32("fov_kick", 0.0),
            cut: v.bool("cut", false),
            release: v.bool("release", false),
        }
    }
}

/// The modifiers' neutral values, written back after each frame's eye.
pub(super) fn neutral() -> [(&'static str, Value); 4] {
    [
        ("shake", Value::Array(vec![Value::Float(0.0); 3])),
        ("fov_kick", Value::Float(0.0)),
        ("cut", Value::Boolean(false)),
        ("release", Value::Boolean(false)),
    ]
}

/// Where the craft is, as one step left it: what a camera step reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Followed {
    pub position: V3,
    pub rotation: Quat,
    /// `flight_controller.boost_speed`, for the speed's share
    pub boost_speed: f32,
}

impl Followed {
    /// The entity's world pose (its scale taken out) and its top speed.
    pub fn read(world: &FlintWorld, entity: EntityId) -> Option<Self> {
        let m = world.get_world_matrix(entity)?;
        let col = |i: usize| V3::new(m[i][0], m[i][1], m[i][2]).try_normalize(1e-9);
        let (x, y, z) = (col(0)?, col(1)?, col(2)?);
        let rotation = Quat::from_rotation_matrix(&Rotation3::from_basis_unchecked(&[x, y, z]));
        Some(Self {
            position: V3::new(m[3][0], m[3][1], m[3][2]),
            rotation,
            boost_speed: world
                .view(entity, FLIGHT_CONTROLLER)
                .f32("boost_speed", 70.0)
                .max(1.0),
        })
    }
}

/// The camera's state after a step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shot {
    pub position: V3,
    pub target: V3,
    pub up: V3,
    /// Degrees, eased toward its target
    pub fov: f32,
    /// The camera's frame: -Z the way it looks, +Y its up
    pub orientation: Quat,
    /// The craft's pose at the last step, for its velocity, its turn and
    /// a cut
    pub was_at: V3,
    pub was_turned: Quat,
    /// Its speed over the last step, m/s
    pub speed: f32,
}

/// One craft's flight camera.
#[derive(Debug, Clone, PartialEq)]
pub struct FlightCamera {
    pub entity: EntityId,
    /// `None` until its first step, which places it where it wants to be
    pub shot: Option<Shot>,
    /// The shot before the last step, which a frame between that step and
    /// the next blends from; the last itself after a cut
    pub before: Option<Shot>,
    pub steps: u64,
    pub cuts: u64,
}

/// `from` eased toward `to`: its look swung toward `to`'s by `swing` of
/// the angle between them, then its up turned about the new look toward
/// `to`'s by `twist` of theirs.
pub fn ease_orientation(from: &Quat, to: &Quat, swing: f32, twist: f32) -> Quat {
    let look = from * -V3::z();
    let wanted = to * -V3::z();
    let swung = match Quat::rotation_between(&look, &wanted) {
        Some(arc) => arc.powf(swing.clamp(0.0, 1.0)) * from,
        // Exactly opposed: half a turn about its own up
        None => {
            Quat::from_axis_angle(
                &Unit::new_normalize(from * V3::y()),
                std::f32::consts::PI * swing.clamp(0.0, 1.0),
            ) * from
        }
    };
    let look = swung * -V3::z();
    let up = swung * V3::y();
    let to_up = to * V3::y();
    let flat = to_up - look * to_up.dot(&look);
    if flat.norm() < 1e-5 {
        return swung;
    }
    let angle = look.dot(&up.cross(&flat)).atan2(up.dot(&flat));
    let Some(axis) = Unit::try_new(look, 1e-9) else {
        return swung;
    };
    Quat::from_axis_angle(&axis, angle * twist.clamp(0.0, 1.0)) * swung
}

/// The roll that makes the player's camera, looking from `position` at
/// `target`, have `up`: the angle from the level basis
/// `apply_camera_overrides` builds (`right = look x Y`, `base = right x
/// look`) to `up`, signed toward `right`. 0 looking straight up or down.
pub fn roll_for_up(position: V3, target: V3, up: V3) -> f32 {
    let Some(look) = (target - position).try_normalize(1e-9) else {
        return 0.0;
    };
    let Some(right) = look.cross(&V3::y()).try_normalize(1e-4) else {
        return 0.0;
    };
    let base = right.cross(&look);
    up.dot(&right).atan2(up.dot(&base))
}

fn vec3(v: V3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

impl FlightCamera {
    pub fn new(entity: EntityId) -> Self {
        Self {
            entity,
            shot: None,
            before: None,
            steps: 0,
            cuts: 0,
        }
    }

    /// One step of `dt` seconds toward where it wants to be, behind `at`.
    pub fn step(&mut self, at: &Followed, tuning: &CameraTuning, mods: &CameraModifiers, dt: f32) {
        self.steps += 1;
        let dt = dt.max(1e-6);
        let p = at.position;
        let q = at.rotation;
        // The craft's velocity and turn over the step, and whether the move
        // was a respawn
        let (velocity, spin, cut) = match &self.shot {
            None => (V3::zeros(), V3::zeros(), true),
            Some(shot) => {
                let moved = p - shot.was_at;
                let turned = (q * shot.was_turned.inverse()).scaled_axis() / dt;
                let cut = moved.norm() > tuning.cut_distance + shot.speed * dt * 3.0;
                (moved / dt, turned, cut)
            }
        };
        let cut = cut || mods.cut;
        if cut {
            self.cuts += 1;
        }
        let (velocity, spin) = if cut {
            (V3::zeros(), V3::zeros())
        } else {
            (velocity, spin)
        };
        let speed = velocity.norm();
        let orientation = match &self.shot {
            Some(shot) if !cut => ease_orientation(
                &shot.orientation,
                &q,
                follow(tuning.lag, dt),
                follow(tuning.roll_lag, dt),
            ),
            _ => q,
        };
        let ratio = (speed / at.boost_speed).clamp(0.0, 1.0);
        let back = tuning.distance + ratio * tuning.speed_pullback;
        let position = p + orientation * V3::new(0.0, tuning.height, back);
        // Where the nose will point `turn_lead` seconds on
        let nose = q * -V3::z();
        let lead = (nose + spin.cross(&nose) * tuning.turn_lead)
            .try_normalize(1e-6)
            .unwrap_or(nose);
        let target =
            p + orientation * V3::new(0.0, tuning.aim_height, 0.0) + lead * tuning.look_ahead;
        let up = orientation * V3::y();
        let fov_target = tuning.fov + ratio * tuning.fov_speed;
        let fov = match &self.shot {
            Some(shot) if !cut => shot.fov + (fov_target - shot.fov) * follow(tuning.fov_rate, dt),
            _ => fov_target,
        };
        let shot = Shot {
            position,
            target,
            up,
            fov,
            orientation,
            was_at: p,
            was_turned: q,
            speed,
        };
        self.before = match self.shot {
            Some(prior) if !cut => Some(prior),
            _ => Some(shot),
        };
        self.shot = Some(shot);
    }

    /// The eye at its last step, with the frame's shake and kick on top;
    /// `None` before its first step.
    pub fn eye(&self, mods: &CameraModifiers) -> Option<Eye> {
        self.eye_at(mods, 1.0)
    }

    /// The eye for a frame drawn `alpha` of a step after its last step: the
    /// shot before that step blended toward the last by `alpha`, as physics
    /// draws the craft, with the frame's shake and kick on top.
    pub fn eye_at(&self, mods: &CameraModifiers, alpha: f32) -> Option<Eye> {
        let last = self.shot?;
        let (position, target, up, fov) = match self.before {
            Some(before) if alpha < 1.0 => {
                let t = alpha.clamp(0.0, 1.0);
                (
                    before.position.lerp(&last.position, t),
                    before.target.lerp(&last.target, t),
                    before.up.lerp(&last.up, t),
                    before.fov + (last.fov - before.fov) * t,
                )
            }
            _ => (last.position, last.target, last.up, last.fov),
        };
        // The shake in the camera's own frame: side, up, and a roll
        let [side, lift, roll] = mods.shake;
        let look = (target - position).try_normalize(1e-9).unwrap_or(-V3::z());
        let right = look.cross(&up).try_normalize(1e-9).unwrap_or(V3::x());
        let up = right.cross(&look);
        let shift = right * side + up * lift;
        let (position, target) = (position + shift, target + shift);
        let mut eye = Eye::looking(vec3(position), vec3(target));
        eye.fov = Some((fov + mods.fov_kick).clamp(1.0, 179.0));
        eye.roll = roll_for_up(position, target, up) + roll;
        Some(eye)
    }
}

/// The craft the game is played as: the first with a `flight_camera`, by
/// name (one player, the first by name: ADR 0134 decision 1).
pub fn followed(world: &FlintWorld, crafts: &[EntityId]) -> Option<EntityId> {
    crafts
        .iter()
        .copied()
        .filter(|id| world.get_component(*id, FLIGHT_CAMERA).is_some())
        .min_by(|a, b| {
            world
                .get_name(*a)
                .unwrap_or("")
                .cmp(world.get_name(*b).unwrap_or(""))
        })
}
