//! How an analog binding answers a push (#1820): a response curve, and the
//! round dead zone of a stick.
//!
//! A stick's two axes filtered one at a time square its dead zone: pushed
//! slightly off a diagonal, one axis is still inside its zone and reads 0,
//! so the angle snaps toward the nearest axis near the centre. The radial
//! filter takes the push's length instead, so the angle is the hand's at
//! every distance, and rescales what is past the inner zone so that the
//! outer edge (where a worn stick or a round gate stops) reads 1.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The shape a binding gives its value after the dead zone: `out =
/// curve(in)` for `in` in 0..1, the sign kept. Linear by default.
///
/// In an input config it is a number (`curve = 2.0`, the power) or a table:
/// `curve = { power = 1.6, expo = 0.3 }`, or `curve = { points = [[0.3,
/// 0.1], [0.7, 0.5]] }`, a line through the points from (0, 0) to (1, 1)
/// (a point at x 0 or 1 replaces that end). Points take the place of power
/// and expo: a curve gives one or the other.
#[derive(Debug, Clone, PartialEq)]
pub struct ResponseCurve {
    /// `in^power`: above 1 is finer near the centre, below 1 quicker.
    pub power: f32,
    /// The RC transmitter's expo, `(1 - e) x + e x^3`, after the power: 0
    /// is linear, 1 a cube. It keeps the full push at 1.
    pub expo: f32,
    /// A curve drawn by hand, `[in, out]` with `in` rising.
    pub points: Vec<[f32; 2]>,
}

impl Default for ResponseCurve {
    fn default() -> Self {
        Self::LINEAR
    }
}

impl ResponseCurve {
    pub const LINEAR: ResponseCurve = ResponseCurve {
        power: 1.0,
        expo: 0.0,
        points: Vec::new(),
    };

    /// A curve of the power alone.
    pub fn power(power: f32) -> Self {
        Self {
            power,
            ..Self::LINEAR
        }
    }

    /// Whether it changes nothing (what a config leaves unwritten).
    pub fn is_linear(&self) -> bool {
        *self == Self::LINEAR
    }

    /// The curve at `x`, clamped to 0..1.
    pub fn apply(&self, x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        if !self.points.is_empty() {
            return self.through_points(x);
        }
        let shaped = if self.power == 1.0 {
            x
        } else {
            x.powf(self.power)
        };
        (1.0 - self.expo) * shaped + self.expo * shaped * shaped * shaped
    }

    /// The curve on `|v|`, with `v`'s sign.
    pub fn signed(&self, v: f32) -> f32 {
        if self.is_linear() {
            return v;
        }
        self.apply(v.abs()).copysign(v)
    }

    fn through_points(&self, x: f32) -> f32 {
        let first = self.points[0];
        let last = self.points[self.points.len() - 1];
        let start = (first[0] > 0.0).then_some([0.0, 0.0]);
        let end = (last[0] < 1.0).then_some([1.0, 1.0]);
        let mut prev: Option<[f32; 2]> = None;
        for p in start
            .into_iter()
            .chain(self.points.iter().copied())
            .chain(end)
        {
            if x <= p[0] {
                return match prev {
                    Some(a) if p[0] > a[0] => a[1] + (p[1] - a[1]) * (x - a[0]) / (p[0] - a[0]),
                    _ => p[1],
                };
            }
            prev = Some(p);
        }
        last[1]
    }

    /// What's wrong with it, if anything: the input config's check.
    pub fn check(&self) -> Result<(), String> {
        if !self.power.is_finite() || self.power <= 0.0 {
            return Err(format!("curve power {} must be above 0", self.power));
        }
        if !self.expo.is_finite() || !(0.0..=1.0).contains(&self.expo) {
            return Err(format!("curve expo {} must be in [0, 1]", self.expo));
        }
        if self.points.is_empty() {
            return Ok(());
        }
        if self.power != 1.0 || self.expo != 0.0 {
            return Err("a curve gives points or power and expo, not both".into());
        }
        let mut last_x = f32::NEG_INFINITY;
        for [x, y] in &self.points {
            let unit = |v: &f32| v.is_finite() && (0.0..=1.0).contains(v);
            if !unit(x) || !unit(y) {
                return Err(format!("curve point [{x}, {y}] must lie in [0, 1]"));
            }
            if *x <= last_x {
                return Err(format!("curve points must rise in x; {x} follows {last_x}"));
            }
            last_x = *x;
        }
        Ok(())
    }
}

/// A stick's push `(x, y)` through a round dead zone: 0 inside `inner`,
/// then the length past it rescaled so `outer` reads 1, shaped by `curve`,
/// along the push's own angle.
pub fn radial_deadzone(
    x: f32,
    y: f32,
    inner: f32,
    outer: f32,
    curve: &ResponseCurve,
) -> (f32, f32) {
    let length = (x * x + y * y).sqrt();
    if length <= inner || length <= f32::EPSILON {
        return (0.0, 0.0);
    }
    let past = ((length - inner) / (outer - inner).max(f32::EPSILON)).min(1.0);
    let k = curve.apply(past) / length;
    (x * k, y * k)
}

#[derive(Serialize, Deserialize)]
struct CurveTable {
    #[serde(default = "one", skip_serializing_if = "is_one")]
    power: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    expo: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    points: Vec<[f32; 2]>,
}

fn one() -> f32 {
    1.0
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

impl Serialize for ResponseCurve {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        CurveTable {
            power: self.power,
            expo: self.expo,
            points: self.points.clone(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ResponseCurve {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Power(f32),
            Table(CurveTable),
        }
        Ok(match Repr::deserialize(deserializer)? {
            Repr::Power(power) => ResponseCurve::power(power),
            Repr::Table(t) => ResponseCurve {
                power: t.power,
                expo: t.expo,
                points: t.points,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn linear_changes_nothing() {
        let c = ResponseCurve::default();
        for v in [-1.0, -0.4, 0.0, 0.25, 1.0] {
            assert_eq!(c.signed(v), v);
        }
    }

    #[test]
    fn a_power_and_an_expo_keep_the_ends() {
        let c = ResponseCurve {
            power: 2.0,
            expo: 0.5,
            ..ResponseCurve::LINEAR
        };
        assert!(near(c.apply(0.0), 0.0));
        assert!(near(c.apply(1.0), 1.0));
        // 0.5^2 = 0.25; half linear, half cubed: 0.125 + 0.5 * 0.015625
        assert!(near(c.apply(0.5), 0.125 + 0.5 * 0.015625));
        assert!(near(c.signed(-0.5), -c.apply(0.5)));
    }

    #[test]
    fn points_draw_a_line_from_zero_to_one() {
        let c = ResponseCurve {
            points: vec![[0.5, 0.2]],
            ..ResponseCurve::LINEAR
        };
        assert!(near(c.apply(0.25), 0.1));
        assert!(near(c.apply(0.5), 0.2));
        assert!(near(c.apply(0.75), 0.6));
        assert!(near(c.apply(1.0), 1.0));
        // An end given replaces the implied one: a trigger that tops out.
        let capped = ResponseCurve {
            points: vec![[0.0, 0.0], [1.0, 0.8]],
            ..ResponseCurve::LINEAR
        };
        assert!(near(capped.apply(1.0), 0.8));
        assert!(near(capped.apply(0.5), 0.4));
    }

    #[test]
    fn the_check_refuses_bad_curves() {
        let bad = [
            ResponseCurve::power(0.0),
            ResponseCurve::power(f32::NAN),
            ResponseCurve {
                expo: 1.5,
                ..ResponseCurve::LINEAR
            },
            ResponseCurve {
                points: vec![[0.6, 0.2], [0.4, 0.5]],
                ..ResponseCurve::LINEAR
            },
            ResponseCurve {
                points: vec![[0.5, 1.2]],
                ..ResponseCurve::LINEAR
            },
            ResponseCurve {
                power: 2.0,
                points: vec![[0.5, 0.2]],
                ..ResponseCurve::LINEAR
            },
        ];
        for c in bad {
            assert!(c.check().is_err(), "{c:?} should be refused");
        }
        assert!(ResponseCurve::power(2.0).check().is_ok());
    }

    #[test]
    fn a_curve_reads_as_a_number_or_a_table_and_writes_back() {
        #[derive(Deserialize, Serialize)]
        struct B {
            curve: ResponseCurve,
        }
        let b: B = toml::from_str("curve = 2.5").unwrap();
        assert_eq!(b.curve, ResponseCurve::power(2.5));
        let b: B = toml::from_str("curve = { expo = 0.3 }").unwrap();
        assert_eq!(b.curve.expo, 0.3);
        assert_eq!(b.curve.power, 1.0);
        let b: B = toml::from_str("curve = { points = [[0.5, 0.2]] }").unwrap();
        let again: B = toml::from_str(&toml::to_string(&b).unwrap()).unwrap();
        assert_eq!(again.curve, b.curve);
    }

    #[test]
    fn the_round_zone_keeps_the_angle_near_the_centre() {
        // Off the x axis by 20 degrees at 0.2: square zones of 0.15 read
        // y = 0.068 as 0 and snap to the axis; the round one keeps 20.
        let a = 20f32.to_radians();
        let (x, y) = radial_deadzone(
            0.2 * a.cos(),
            0.2 * a.sin(),
            0.15,
            1.0,
            &ResponseCurve::LINEAR,
        );
        assert!(near(y.atan2(x), a));
        assert!(near((x * x + y * y).sqrt(), 0.05 / 0.85));
        assert_eq!(
            radial_deadzone(0.1, 0.1, 0.15, 1.0, &ResponseCurve::LINEAR),
            (0.0, 0.0)
        );
        // Past the outer edge it reads 1.
        let (x, y) = radial_deadzone(0.96, 0.0, 0.15, 0.95, &ResponseCurve::LINEAR);
        assert!(near(x, 1.0) && y == 0.0);
    }
}
