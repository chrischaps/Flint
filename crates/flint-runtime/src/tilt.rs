//! The device's tilt as input (#2404): a phone leaned in the hands reads
//! as a stick pushed over.
//!
//! A host gives the device's orientation as it has it: the web host a
//! `deviceorientation` event's `alpha`, `beta`, `gamma` and the screen's
//! `screen.orientation.angle`, an input script or `--tilt` the lean itself.
//! [`screen_gravity`] turns the first into where gravity points in the
//! *screen's* frame (x to the right of the picture, y up it, z out of the
//! glass toward the player), and that vector is all the tilt keeps.
//!
//! **Gravity, not the Euler angles.** `beta` and `gamma` jump near 90
//! degrees (`gamma` wraps and `beta` swings by 180), which is where a
//! landscape phone is held. Gravity is a fact about the phone's rotation,
//! the same from either triple that names it, so it moves smoothly where
//! the angles jump. And it leaves out `alpha`, the compass heading: a
//! player who turns in their chair has not leaned the phone.
//!
//! **Two angles, measured from a neutral.** Nobody holds a phone level, so
//! the readings are relative to the gravity at the last recenter
//! ([`TiltState::recenter`], a script's `tilt_recenter()`, and the web
//! page's Begin tap):
//!
//! - **roll**, the phone turned like a steering wheel: positive turning
//!   clockwise as the player sees the screen, the right edge dipping. It is
//!   the angle of gravity in the plane of the glass, so it reads the turn
//!   alone however far back the phone is reclined. Lying flat the glass has
//!   no "down" in it, and the roll fades to rest within about 15 degrees of
//!   flat.
//! - **pitch**, the top of the phone tipped away from the player (positive)
//!   or toward them: how far gravity points into the glass, which a turn of
//!   the wheel leaves alone.
//!
//! A [`Binding::Tilt`](crate::Binding) reads them as an axis: `roll` or
//! `pitch` alone for an `axis1d` action, `both` (roll on x, pitch on y) for
//! an `axis2d` one, each over its `deadzone` and `range` in degrees.

/// Which of the tilt's angles a binding reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TiltAxis {
    /// Turned like a steering wheel: clockwise is positive.
    Roll,
    /// The top tipped away from the player is positive.
    Pitch,
    /// Roll on x and pitch on y, for an `axis2d` action.
    Both,
}

/// The degrees a tilt binding's reading reaches 1 at, unless it says.
pub const DEFAULT_TILT_RANGE: f32 = 30.0;

/// The degrees a tilt binding reads as rest, unless it says: a hand's
/// tremble is about a degree.
pub const DEFAULT_TILT_DEADZONE: f32 = 2.0;

/// Below this much of gravity in the plane of the glass (the phone within
/// about 6 degrees of flat) the roll means nothing and reads 0; it comes
/// back fully by [`ROLL_FULL`] (about 15 degrees).
const ROLL_FADE: f32 = 0.1;
const ROLL_FULL: f32 = 0.25;

/// The neutral a stand-in leans from when nothing has set one: a phone
/// held in landscape, reclined 30 degrees from upright, as a hand holds one.
const STAND_IN_RECLINE_DEG: f32 = 30.0;

/// Where gravity points in the screen's frame, as a unit vector, from a
/// `deviceorientation` reading: `alpha`, `beta`, `gamma` in degrees (the
/// W3C's Z-X'-Y'' angles) and the screen's `screen.orientation.angle` (0,
/// 90, 180 or 270: how far the picture is turned counterclockwise from the
/// device's natural way up). `alpha` turns about the vertical, so gravity
/// never depends on it; it is taken only to name the reading whole.
///
/// The device's frame is x to the right of its natural (portrait on a
/// phone) screen, y up it, z out of the glass. Gravity there is
/// `(cos b sin g, -sin b, -cos b cos g)`; the screen's frame is that one
/// turned by the screen's angle, so landscape either way round reads the
/// same lean.
pub fn screen_gravity(_alpha: f64, beta: f64, gamma: f64, screen_angle: f64) -> [f32; 3] {
    let (b, g) = (beta.to_radians(), gamma.to_radians());
    let device = [b.cos() * g.sin(), -b.sin(), -b.cos() * g.cos()];
    let a = screen_angle.to_radians();
    let (sa, ca) = (a.sin(), a.cos());
    // The picture's right is the device's (cos a, -sin a); its up (sin a,
    // cos a): at 90 the device's top points left and its right edge up
    let x = device[0] * ca - device[1] * sa;
    let y = device[0] * sa + device[1] * ca;
    normalized([x as f32, y as f32, device[2] as f32])
}

fn normalized(v: [f32; 3]) -> [f32; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if length < 1e-6 || !length.is_finite() {
        return [0.0, -1.0, 0.0];
    }
    [v[0] / length, v[1] / length, v[2] / length]
}

/// The roll of `gravity` in the glass, degrees, and how much it can be
/// trusted (0 lying flat, 1 from about 15 degrees off flat).
fn roll_of(gravity: [f32; 3]) -> (f32, f32) {
    let across = (gravity[0] * gravity[0] + gravity[1] * gravity[1]).sqrt();
    let t = ((across - ROLL_FADE) / (ROLL_FULL - ROLL_FADE)).clamp(0.0, 1.0);
    let weight = t * t * (3.0 - 2.0 * t);
    (gravity[0].atan2(-gravity[1]).to_degrees(), weight)
}

/// How far back from upright `gravity` says the glass is reclined, degrees.
fn recline_of(gravity: [f32; 3]) -> f32 {
    (-gravity[2]).clamp(-1.0, 1.0).asin().to_degrees()
}

/// `degrees` brought into (-180, 180].
fn wrapped(degrees: f32) -> f32 {
    let d = (degrees + 180.0).rem_euclid(360.0) - 180.0;
    if d == -180.0 {
        180.0
    } else {
        d
    }
}

/// The gravity a phone reclined `recline` degrees and turned `roll` degrees
/// clockwise has in its screen's frame.
fn gravity_at(roll: f32, recline: f32) -> [f32; 3] {
    let (r, p) = (roll.to_radians(), recline.to_radians());
    [p.cos() * r.sin(), -p.cos() * r.cos(), -p.sin()]
}

/// The device's tilt, as the host last read it, and the neutral it is
/// measured from. [`InputState`](crate::InputState) keeps one.
#[derive(Debug, Clone, Default)]
pub struct TiltState {
    /// Gravity in the screen's frame at the last reading; `None` until one
    /// arrives, as on a desktop or after a refused permission.
    gravity: Option<[f32; 3]>,
    /// Gravity at the last recenter.
    neutral: Option<[f32; 3]>,
    /// A recenter asked for before there was a reading: the next one is
    /// the neutral.
    recenter_pending: bool,
}

impl TiltState {
    /// A reading from the device: gravity in the screen's frame
    /// ([`screen_gravity`]). The first reading is the neutral when nothing
    /// has set one, and so is the first after a recenter asked for early.
    pub fn set_gravity(&mut self, gravity: [f32; 3]) {
        let gravity = normalized(gravity);
        self.gravity = Some(gravity);
        if self.neutral.is_none() || self.recenter_pending {
            self.neutral = Some(gravity);
            self.recenter_pending = false;
        }
    }

    /// A stand-in's lean (an input script's `tilt`, `--tilt`): the device
    /// reads `roll` and `pitch` degrees from its neutral from now on, as a
    /// phone leaned that far would. With no neutral yet the phone is taken
    /// as held in landscape, reclined 30 degrees.
    pub fn set_angles(&mut self, roll: f32, pitch: f32) {
        let neutral = *self
            .neutral
            .get_or_insert_with(|| gravity_at(0.0, STAND_IN_RECLINE_DEG));
        let (roll0, _) = roll_of(neutral);
        let recline = (recline_of(neutral) + pitch).clamp(-89.0, 89.0);
        self.gravity = Some(gravity_at(roll0 + roll, recline));
        self.recenter_pending = false;
    }

    /// The phone as it is held now reads as rest from now on. Before any
    /// reading, the first one to arrive is the neutral.
    pub fn recenter(&mut self) {
        match self.gravity {
            Some(gravity) => {
                self.neutral = Some(gravity);
                self.recenter_pending = false;
            }
            None => self.recenter_pending = true,
        }
    }

    /// The device has given a reading (a phone that allows it, or a stand-in).
    pub fn available(&self) -> bool {
        self.gravity.is_some()
    }

    /// `(roll, pitch)` in degrees from the neutral; `(0, 0)` with no reading.
    pub fn angles(&self) -> (f32, f32) {
        let (Some(gravity), Some(neutral)) = (self.gravity, self.neutral) else {
            return (0.0, 0.0);
        };
        let (roll, trust) = roll_of(gravity);
        let (roll0, trust0) = roll_of(neutral);
        let roll = wrapped(roll - roll0) * trust.min(trust0);
        let pitch = recline_of(gravity) - recline_of(neutral);
        (roll, pitch)
    }

    /// Gravity in the screen's frame now, if the device has given it.
    pub fn gravity(&self) -> Option<[f32; 3]> {
        self.gravity
    }

    /// Forget every reading and the neutral (a page that lost permission).
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// One angle as a binding reads it: 0 within `deadzone` degrees of
/// `neutral`, 1 at `range`, signed, clamped.
pub fn tilt_axis_value(degrees: f32, neutral: f32, deadzone: f32, range: f32) -> f32 {
    let d = degrees - neutral;
    let over = (d.abs() - deadzone).max(0.0);
    let span = (range - deadzone).max(f32::EPSILON);
    (over / span).min(1.0).copysign(d)
}

#[cfg(test)]
#[path = "tilt_tests.rs"]
mod tests;
