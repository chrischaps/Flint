//! The flight model (#2346): arcade rates and grip on a dynamic Rapier
//! body, set once a fixed step.
//!
//! **The body is dynamic, and the package sets its velocity and spin**
//! before Rapier's step integrates them, rather than sweeping a kinematic
//! body as the walker is. Rapier's solver then does what a swept body
//! would have to do by hand: it keeps the craft out of the walls (with CCD
//! on, so a boost at two metres a step doesn't pass through a wall a few
//! centimetres thick), slides it along one it grazes, and pushes the other
//! dynamic bodies it meets, which push back. Physics draws it between
//! steps as it draws every dynamic body (#1683). The model reads the
//! velocity the last solve left, so a wall's push is the start of the next
//! step's sum, not something the controller has to be told.
//!
//! **The turn** is three body rates (pitch about +X, yaw about +Y, roll
//! about +Z), each the stick times its rate, eased toward the stick at
//! `turn_response` by a first-order lag. A lag with a gain of one turns
//! the craft through exactly `rate x time held` however it eases in and
//! out, so a loop held for 360 / `pitch_rate` seconds comes back level
//! ([`rates_after`] is that sum, and a test holds Rapier to it).
//!
//! **The travel** follows the nose at `grip`: the velocity is turned
//! toward the nose by `1 - e^(-grip dt)` of the angle between them each
//! step, keeping its length, so a turn costs no speed; and the speed along
//! the nose is brought toward the throttle's at `acceleration`. At grip 0
//! the velocity keeps its direction while the nose turns (Newtonian drift
//! with a speed hold along the nose). With `assist = false` there is no
//! hold at all: the throttle is thrust along the nose, the velocity is
//! whatever the thrust made it, and the nose turns freely over it.

use crate::{FLIGHT_CONTROLLER, FLIGHT_INPUT};
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_physics::rapier::prelude::nalgebra::{Unit, UnitQuaternion};
use flint_physics::rapier::prelude::*;
use flint_physics::PhysicsSystem;
use toml::Value;

/// A vector in the world or the body's frame.
pub type V3 = Vector<Real>;
/// A rotation.
pub type Quat = UnitQuaternion<Real>;

/// Who fills `flight_input`'s flying fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pilot {
    /// The package, from the player's actions
    Player,
    /// A script (an AI, a replay)
    Script,
}

/// Which way the mouse's left and right steer the craft.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseX {
    Yaw,
    Roll,
}

/// A craft's tuning: the `flight_controller` fields, each falling back to
/// its schema default, angles in radians.
#[derive(Debug, Clone, PartialEq)]
pub struct Tuning {
    pub max_speed: f32,
    pub boost_speed: f32,
    pub min_speed: f32,
    pub cruise_speed: f32,
    pub acceleration: f32,
    pub strafe_speed: f32,
    /// Radians a second at full stick, about the craft's own axes
    pub pitch_rate: f32,
    pub yaw_rate: f32,
    pub roll_rate: f32,
    /// How fast the rates follow the stick, a second (0: at once)
    pub turn_response: f32,
    pub grip: f32,
    pub assist: bool,
    pub auto_level: f32,
    /// Radians the drawn model rolls at full yaw
    pub bank: f32,
    pub bank_child: String,
    pub pilot: Pilot,
    pub invert_pitch: bool,
    pub mouse: bool,
    pub mouse_x: MouseX,
    pub mouse_dead_zone: f32,
    pub mouse_range: f32,
    pub mouse_curve: f32,
}

impl Default for Tuning {
    fn default() -> Self {
        Self::read(&FlintWorld::new(), EntityId::from_raw(0))
    }
}

impl Tuning {
    pub fn read(world: &FlintWorld, entity: EntityId) -> Self {
        let v = world.view(entity, FLIGHT_CONTROLLER);
        let max_speed = v.f32("max_speed", 40.0).max(0.0);
        let min_speed = v.f32("min_speed", 0.0).clamp(0.0, max_speed);
        Self {
            max_speed,
            boost_speed: v.f32("boost_speed", 70.0).max(max_speed),
            min_speed,
            cruise_speed: v.f32("cruise_speed", 25.0).clamp(min_speed, max_speed),
            acceleration: v.f32("acceleration", 20.0).max(0.0),
            strafe_speed: v.f32("strafe_speed", 10.0).max(0.0),
            pitch_rate: v.f32("pitch_rate", 90.0).max(0.0).to_radians(),
            yaw_rate: v.f32("yaw_rate", 60.0).max(0.0).to_radians(),
            roll_rate: v.f32("roll_rate", 180.0).max(0.0).to_radians(),
            turn_response: v.f32("turn_response", 8.0).max(0.0),
            grip: v.f32("grip", 6.0).max(0.0),
            assist: v.bool("assist", true),
            auto_level: v.f32("auto_level", 1.5).max(0.0),
            bank: v.f32("bank", 35.0).to_radians(),
            bank_child: v.str("bank_child", "model").to_string(),
            pilot: match v.choice("pilot", &["player", "script"], "player") {
                "script" => Pilot::Script,
                _ => Pilot::Player,
            },
            invert_pitch: v.bool("invert_pitch", false),
            mouse: v.bool("mouse", true),
            mouse_x: match v.choice("mouse_x", &["yaw", "roll"], "yaw") {
                "roll" => MouseX::Roll,
                _ => MouseX::Yaw,
            },
            mouse_dead_zone: v.f32("mouse_dead_zone", 0.04).clamp(0.0, 0.95),
            mouse_range: v.f32("mouse_range", 0.6).max(0.01),
            mouse_curve: v.f32("mouse_curve", 1.5).max(0.1),
        }
    }

    /// The speed the throttle asks for: `cruise_speed` at 0, `max_speed`
    /// at 1, `min_speed` at -1, `boost_speed` while boosting.
    pub fn target_speed(&self, throttle: f32, boost: bool) -> f32 {
        if boost {
            return self.boost_speed;
        }
        let t = throttle.clamp(-1.0, 1.0);
        if t >= 0.0 {
            self.cruise_speed + t * (self.max_speed - self.cruise_speed)
        } else {
            self.cruise_speed + t * (self.cruise_speed - self.min_speed)
        }
    }

    /// The speed cap: `boost_speed` while boosting, else `max_speed`.
    pub fn cap(&self, boost: bool) -> f32 {
        if boost {
            self.boost_speed
        } else {
            self.max_speed
        }
    }
}

/// What flies a craft this step: `flight_input`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Input {
    /// Pitch (up), yaw (right), roll (right), each -1 to 1
    pub stick: [f32; 3],
    pub throttle: f32,
    pub strafe: f32,
    pub boost: bool,
    /// A point the craft turns its nose toward this frame
    /// (`flight_steer_toward`), which writes the stick's pitch and yaw
    pub steer_toward: Option<[f32; 3]>,
}

impl Input {
    pub fn read(world: &FlintWorld, entity: EntityId) -> Self {
        let v = world.view(entity, FLIGHT_INPUT);
        let s = v.vec3("stick", [0.0; 3]);
        Self {
            stick: s.map(|x| x.clamp(-1.0, 1.0)),
            throttle: v.f32("throttle", 0.0).clamp(-1.0, 1.0),
            strafe: v.f32("strafe", 0.0).clamp(-1.0, 1.0),
            boost: v.bool("boost", false),
            steer_toward: v
                .bool("steering", false)
                .then(|| v.vec3("steer_toward", [0.0; 3])),
        }
    }
}

/// The share `1 - e^(-rate dt)`: how far a first-order lag at `rate` a
/// second closes in one step. 0 at rate 0.
pub fn follow(rate: f32, dt: f32) -> f32 {
    if rate <= 0.0 {
        0.0
    } else {
        1.0 - (-rate * dt).exp()
    }
}

/// The turn's share a step: [`follow`] at `turn_response`, or all of it
/// at 0 (the rates are the stick's at once).
pub fn response(tuning: &Tuning, dt: f32) -> f32 {
    if tuning.turn_response <= 0.0 {
        1.0
    } else {
        follow(tuning.turn_response, dt)
    }
}

/// The body rates the stick asks for, radians a second in the body's
/// frame: pitch up about +X, yaw right about -Y, roll right about -Z.
pub fn stick_rates(tuning: &Tuning, stick: [f32; 3]) -> V3 {
    V3::new(
        stick[0] * tuning.pitch_rate,
        -stick[1] * tuning.yaw_rate,
        -stick[2] * tuning.roll_rate,
    )
}

/// The craft's bank: radians its right wing is below the horizon (rolled
/// right is positive), 0 flying level and upright, near +-pi inverted.
pub fn bank_of(rotation: &Quat) -> f32 {
    let right = rotation * V3::x();
    let up = rotation * V3::y();
    (-right.y).atan2(up.y)
}

/// The roll rate `auto_level` adds (about +Z, radians a second): back
/// toward wings level, at full strength with the roll and pitch sticks
/// let go, none with either held over, and fading out as the nose points
/// up or down (where level means nothing).
pub fn level_rate(tuning: &Tuning, rotation: &Quat, stick: [f32; 3]) -> f32 {
    if tuning.auto_level <= 0.0 {
        return 0.0;
    }
    let nose = rotation * -V3::z();
    let free = (1.0 - stick[2].abs()).max(0.0) * (1.0 - stick[0].abs()).max(0.0);
    let upright = (1.0 - nose.y.abs()).clamp(0.0, 1.0);
    let rate = tuning.auto_level * bank_of(rotation) * free * upright;
    rate.clamp(-tuning.roll_rate, tuning.roll_rate)
}

/// The body rates after one step of `dt` from `rates` toward the stick's
/// (and the auto level's): the first-order lag at `turn_response`.
pub fn rates_after(tuning: &Tuning, rates: V3, rotation: &Quat, stick: [f32; 3], dt: f32) -> V3 {
    let mut target = stick_rates(tuning, stick);
    target.z += level_rate(tuning, rotation, stick);
    rates + (target - rates) * response(tuning, dt)
}

/// `v` turned toward the unit `aim` by `share` of the angle between them,
/// its length kept. Exactly opposed, it turns about `fallback`.
pub fn turn_toward(v: V3, aim: V3, share: f32, fallback: V3) -> V3 {
    let len = v.norm();
    if len < 1e-5 || share <= 0.0 {
        return v;
    }
    let dir = v / len;
    // The angle from the sine and cosine together: acos of a dot product
    // in f32 can't tell an angle under ~3.5e-4 rad from none, which left
    // the travel that far off the nose for good (2.8 cm of drop over the
    // example's 200 m after a loop)
    let axis = dir.cross(&aim);
    let angle = axis.norm().atan2(dir.dot(&aim));
    if angle < 1e-7 {
        return v;
    }
    let axis = if axis.norm() > 1e-6 { axis } else { fallback };
    let Some(axis) = Unit::try_new(axis, 1e-9) else {
        return v;
    };
    Quat::from_axis_angle(&axis, angle * share.min(1.0)) * v
}

/// The velocity after one step's control (before Rapier's step adds
/// gravity and its contacts): see the module's doc.
pub fn velocity_after(tuning: &Tuning, rotation: &Quat, v: V3, input: &Input, dt: f32) -> V3 {
    let nose = rotation * -V3::z();
    let right = rotation * V3::x();
    let up = rotation * V3::y();
    let accel = tuning.acceleration * dt;
    if !tuning.assist {
        // Thrust along the nose (a boost is full thrust), the velocity
        // the craft's own, eased back under the cap at `acceleration`
        let throttle = if input.boost { 1.0 } else { input.throttle };
        let mut v = v + (nose * throttle + right * input.strafe) * accel;
        let cap = tuning.cap(input.boost);
        let speed = v.norm();
        if speed > cap && speed > 0.0 {
            v *= (speed - accel).max(cap) / speed;
        }
        return v;
    }
    let wanted = nose * tuning.target_speed(input.throttle, input.boost)
        + right * (input.strafe * tuning.strafe_speed);
    let (aim, speed) = match wanted.try_normalize(1e-5) {
        Some(aim) => (aim, wanted.norm()),
        None => (nose, 0.0),
    };
    // The travel turned toward the aim, keeping its speed
    let v = turn_toward(v, aim, follow(tuning.grip, dt), up);
    // The speed along the aim toward the throttle's
    let along = v.dot(&aim);
    v + aim * (speed - along).clamp(-accel, accel)
}

/// The stick's pitch and yaw that turn the nose toward `target`, from a
/// craft at `position` turned `rotation`, and the angle between the nose
/// and it, radians. A proportional steer that asks for the angle's worth
/// of turn over a short horizon, so the nose settles on the point without
/// swinging past it; the roll is left to `auto_level`.
pub fn steer_stick(
    tuning: &Tuning,
    position: V3,
    rotation: &Quat,
    target: V3,
    roll: f32,
) -> ([f32; 3], f32) {
    let local = rotation.inverse() * (target - position);
    if local.norm() < 1e-3 {
        return ([0.0, 0.0, roll], 0.0);
    }
    let ahead = -local.z;
    let yaw = local.x.atan2(ahead);
    let pitch = local.y.atan2((local.x * local.x + ahead * ahead).sqrt());
    let angle = (local.x * local.x + local.y * local.y).sqrt().atan2(ahead);
    // Long enough for the turn's lag to settle in
    let horizon = 0.15
        + if tuning.turn_response > 0.0 {
            1.5 / tuning.turn_response
        } else {
            0.0
        };
    let share = |err: f32, rate: f32| {
        if rate > 0.0 {
            (err / (rate * horizon)).clamp(-1.0, 1.0)
        } else {
            0.0
        }
    };
    (
        [
            share(pitch, tuning.pitch_rate),
            share(yaw, tuning.yaw_rate),
            roll,
        ],
        angle,
    )
}

/// The mouse's virtual stick: the pointer's offset from the screen's
/// centre, in half-heights, as `[pitch, side]` each -1 to 1 (up and right
/// positive): nothing inside the dead zone, full at `mouse_range`, shaped
/// by `mouse_curve` between.
pub fn mouse_stick(tuning: &Tuning, pointer: (f64, f64), screen: (f64, f64)) -> [f32; 2] {
    let half = (screen.1 * 0.5).max(1.0) as f32;
    let dx = (pointer.0 - screen.0 * 0.5) as f32 / half;
    let dy = (screen.1 * 0.5 - pointer.1) as f32 / half;
    let r = (dx * dx + dy * dy).sqrt() / tuning.mouse_range;
    if r <= tuning.mouse_dead_zone || r <= 0.0 {
        return [0.0, 0.0];
    }
    let live = ((r - tuning.mouse_dead_zone) / (1.0 - tuning.mouse_dead_zone)).min(1.0);
    let scale = live.powf(tuning.mouse_curve) / (r * tuning.mouse_range);
    [(dy * scale).clamp(-1.0, 1.0), (dx * scale).clamp(-1.0, 1.0)]
}

/// What a craft was doing as a step began: what scripts read.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Snapshot {
    pub speed: f32,
    pub velocity: [f32; 3],
    pub forward: [f32; 3],
    pub up: [f32; 3],
    /// Degrees a second about its own axes, signed as the stick: pitch up,
    /// yaw right, roll right
    pub rates: [f32; 3],
    pub target_speed: f32,
    pub boosting: bool,
    pub contact: bool,
    /// Pointing at the craft
    pub contact_normal: [f32; 3],
    pub contact_entity: Option<EntityId>,
    /// The speed the contact took away, m/s
    pub impact: f32,
}

fn arr(v: &V3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

/// One craft, as the subsystem flies it.
#[derive(Debug, Clone)]
pub struct Craft {
    pub entity: EntityId,
    /// Its body rates, radians a second in its own frame (the eased turn)
    pub rates: V3,
    /// The drawn model's bank after the last step, and before it
    pub bank: f32,
    pub bank_was: f32,
    /// The child the bank rolls, and its own rotation (`[x, y, z, w]`)
    pub bank_child: Option<(EntityId, [f32; 4])>,
    pub snapshot: Snapshot,
    pub steps: u64,
    ccd_set: bool,
    warned: bool,
}

/// A child's rotation as its transform says it: the quaternion when it has
/// one, else its Euler degrees as `Transform::to_matrix` reads them.
fn rest_rotation(world: &FlintWorld, child: EntityId) -> [f32; 4] {
    let Some(t) = world.get_transform(child) else {
        return [0.0, 0.0, 0.0, 1.0];
    };
    if let Some(q) = t.rotation_quat {
        return q;
    }
    let q = Quat::from_euler_angles(
        t.rotation.x.to_radians(),
        t.rotation.y.to_radians(),
        t.rotation.z.to_radians(),
    );
    [q.i, q.j, q.k, q.w]
}

impl Craft {
    pub fn new(world: &FlintWorld, entity: EntityId) -> Self {
        let mut craft = Self {
            entity,
            rates: V3::zeros(),
            bank: 0.0,
            bank_was: 0.0,
            bank_child: None,
            snapshot: Snapshot::default(),
            steps: 0,
            ccd_set: false,
            warned: false,
        };
        craft.find_bank_child(world, &Tuning::read(world, entity).bank_child);
        craft
    }

    /// The child named `name` (its name, or its name after the craft's and
    /// an underscore), and its rotation as the scene put it.
    pub fn find_bank_child(&mut self, world: &FlintWorld, name: &str) {
        if name.is_empty() {
            self.bank_child = None;
            return;
        }
        let prefixed = world.get_name(self.entity).map(|n| format!("{n}_{name}"));
        let child = world.children(self.entity).iter().copied().find(|c| {
            world
                .get_name(*c)
                .is_some_and(|n| n == name || Some(n) == prefixed.as_deref())
        });
        self.bank_child = child.map(|c| (c, rest_rotation(world, c)));
    }

    /// One fixed step: the craft's rates and velocity set for Rapier's step
    /// to integrate. The stick it flew (a steer's, when it steered), or
    /// `None` when it has no dynamic body (warned once).
    pub fn step(
        &mut self,
        physics: &mut PhysicsSystem,
        tuning: &Tuning,
        input: &Input,
        dt: f32,
    ) -> Option<[f32; 3]> {
        let handle = physics.body_of(self.entity)?;
        if physics.bodies().get(handle).is_none_or(|b| !b.is_dynamic()) {
            if !std::mem::replace(&mut self.warned, true) {
                tracing::warn!(
                    target: "flight",
                    "a flight_controller needs a dynamic rigidbody: entity {} isn't flown",
                    self.entity.raw()
                );
            }
            return None;
        }
        self.steps += 1;
        if !self.ccd_set {
            // A boost covers metres a step: swept, so it can't pass a wall
            physics.bodies_mut()[handle].enable_ccd(true);
            self.ccd_set = true;
        }
        let (position, rotation, velocity, mass) = {
            let b = &physics.bodies()[handle];
            (*b.translation(), *b.rotation(), *b.linvel(), b.mass())
        };

        // The stick, or the steer toward a point at this step's pose
        let stick = match input.steer_toward {
            Some(t) => {
                let target = V3::new(t[0], t[1], t[2]);
                steer_stick(tuning, position, &rotation, target, input.stick[2]).0
            }
            None => input.stick,
        };

        // What it is as this step begins: the state scripts read
        let contacts = physics.contacts_of(self.entity);
        let hardest = contacts
            .iter()
            .max_by(|a, b| a.contact.impulse.total_cmp(&b.contact.impulse));
        self.snapshot = Snapshot {
            speed: velocity.norm(),
            velocity: arr(&velocity),
            forward: arr(&(rotation * -V3::z())),
            up: arr(&(rotation * V3::y())),
            rates: [
                self.rates.x.to_degrees(),
                -self.rates.y.to_degrees(),
                -self.rates.z.to_degrees(),
            ],
            target_speed: if tuning.assist {
                tuning.target_speed(input.throttle, input.boost)
            } else {
                tuning.cap(input.boost)
            },
            boosting: input.boost,
            contact: !contacts.is_empty(),
            contact_normal: hardest.map_or([0.0; 3], |c| c.contact.normal.map(|n| -n)),
            contact_entity: hardest.map(|c| c.other),
            impact: hardest.map_or(0.0, |c| c.contact.impulse / mass.max(1e-3)),
        };

        self.rates = rates_after(tuning, self.rates, &rotation, stick, dt);
        let v = velocity_after(
            tuning,
            &rotation,
            velocity,
            &Input {
                stick,
                ..input.clone()
            },
            dt,
        );
        let body = &mut physics.bodies_mut()[handle];
        body.set_linvel(v, true);
        body.set_angvel(rotation * self.rates, true);

        // The drawn model rolls into the yaw
        self.bank_was = self.bank;
        self.bank = if tuning.yaw_rate > 0.0 {
            (self.rates.y / tuning.yaw_rate).clamp(-1.0, 1.0) * tuning.bank
        } else {
            0.0
        };
        Some(stick)
    }

    /// The bank child's rotation (`[x, y, z, w]`) drawn `alpha` of a step
    /// after the last: its own rotation rolled by the bank between the
    /// last two steps.
    pub fn bank_pose(&self, alpha: f32) -> Option<(EntityId, [f32; 4])> {
        let (child, [x, y, z, w]) = self.bank_child?;
        let t = alpha.clamp(0.0, 1.0);
        let bank = self.bank_was + (self.bank - self.bank_was) * t;
        let rest = Quat::new_normalize(nalgebra_quat(w, x, y, z));
        let q = rest * Quat::from_axis_angle(&V3::z_axis(), bank);
        Some((child, [q.i, q.j, q.k, q.w]))
    }
}

fn nalgebra_quat(
    w: f32,
    x: f32,
    y: f32,
    z: f32,
) -> flint_physics::rapier::prelude::nalgebra::Quaternion<f32> {
    flint_physics::rapier::prelude::nalgebra::Quaternion::new(w, x, y, z)
}

/// A `vec3` field's value.
pub fn vec3_value(v: [f32; 3]) -> Value {
    Value::Array(v.iter().map(|c| Value::Float(*c as f64)).collect())
}
