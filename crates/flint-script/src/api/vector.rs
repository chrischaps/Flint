//! The `math` module's vectors and rotations: `vec_*` over `#{x, y, z}` maps
//! (what `get_position` returns) and `quat_*` over `#{x, y, z, w}` maps (what
//! `get_rotation_quat` returns), so a script that turns in three dimensions
//! (a spacecraft, a swimmer, a thrown thing) writes its orientation as one
//! rotation and never as Euler angles, which lock when the nose points
//! straight up.
//!
//! Conventions, the engine's own: Y up, right-handed, forward is -Z and
//! right is +X (`forward_from_yaw`), angles in degrees. A rotation `a * b`
//! applies `b` first, so `quat_mul(q, quat_from_axis_angle(vec3(1, 0, 0), 5))`
//! pitches by five degrees about the body's own X axis and
//! `quat_mul(quat_from_axis_angle(..), q)` about the world's.
//!
//! All are `.run_pure()`, as the rest of `math`: none takes the call
//! context's lock. A key a map lacks reads as 0 (a rotation's `w` as 1), so
//! `#{y: 1}` is the up vector.

use super::builder::kind::{Map, Num};
use super::builder::ScriptApi;
use rhai::Dynamic;

type V = [f64; 3];
type Q = [f64; 4];

fn num(map: &rhai::Map, key: &str, missing: f64) -> f64 {
    match map.get(key) {
        Some(v) => v
            .as_float()
            .ok()
            .or_else(|| v.as_int().ok().map(|i| i as f64))
            .unwrap_or(missing),
        None => missing,
    }
}

fn vec_of(map: &rhai::Map) -> V {
    [num(map, "x", 0.0), num(map, "y", 0.0), num(map, "z", 0.0)]
}

fn quat_of(map: &rhai::Map) -> Q {
    normalized_q([
        num(map, "x", 0.0),
        num(map, "y", 0.0),
        num(map, "z", 0.0),
        num(map, "w", 1.0),
    ])
}

fn vec_map(v: V) -> rhai::Map {
    let mut map = rhai::Map::new();
    map.insert("x".into(), Dynamic::from(v[0]));
    map.insert("y".into(), Dynamic::from(v[1]));
    map.insert("z".into(), Dynamic::from(v[2]));
    map
}

fn quat_map(q: Q) -> rhai::Map {
    let mut map = rhai::Map::new();
    map.insert("x".into(), Dynamic::from(q[0]));
    map.insert("y".into(), Dynamic::from(q[1]));
    map.insert("z".into(), Dynamic::from(q[2]));
    map.insert("w".into(), Dynamic::from(q[3]));
    map
}

fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: V, s: f64) -> V {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn length(a: V) -> f64 {
    dot(a, a).sqrt()
}

/// `a` at unit length; the zero vector stays zero, so a script can
/// normalize a stick's push or a velocity at rest without a guard.
fn normalized(a: V) -> V {
    let len = length(a);
    if len > 1e-12 {
        scale(a, 1.0 / len)
    } else {
        [0.0; 3]
    }
}

/// `q` at unit length; a zero quaternion is the identity.
fn normalized_q(q: Q) -> Q {
    let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if len > 1e-12 {
        [q[0] / len, q[1] / len, q[2] / len, q[3] / len]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// The Hamilton product: the rotation `b`, then `a`.
fn mul(a: Q, b: Q) -> Q {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn conjugate(q: Q) -> Q {
    [-q[0], -q[1], -q[2], q[3]]
}

/// `v` turned by the unit quaternion `q`.
fn rotate(q: Q, v: V) -> V {
    let u = [q[0], q[1], q[2]];
    let t = scale(cross(u, v), 2.0);
    add(add(v, scale(t, q[3])), cross(u, t))
}

fn axis_angle(axis: V, degrees: f64) -> Q {
    let axis = normalized(axis);
    if axis == [0.0; 3] {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let (s, c) = (degrees.to_radians() * 0.5).sin_cos();
    [axis[0] * s, axis[1] * s, axis[2] * s, c]
}

/// The rotation whose columns are `right`, `up` and `back` (an orthonormal,
/// right-handed basis).
fn from_basis(right: V, up: V, back: V) -> Q {
    let (m00, m01, m02) = (right[0], up[0], back[0]);
    let (m10, m11, m12) = (right[1], up[1], back[1]);
    let (m20, m21, m22) = (right[2], up[2], back[2]);
    let trace = m00 + m11 + m22;
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]
    };
    normalized_q(q)
}

/// The rotation that faces -Z along `forward` with +Y as near `up` as that
/// allows. A `forward` of no length is the identity; an `up` along
/// `forward` (or of no length) falls back to the world's up, then its
/// forward, so the answer is always a rotation.
///
/// It doesn't warn when it falls back (#2343): a body flying straight up
/// with world up as its `up` passes through that case for a frame in the
/// middle of every loop, so a warning would fire in working games; and a
/// pure function has no call context to warn once through.
fn look(forward: V, up: V) -> Q {
    let f = normalized(forward);
    if f == [0.0; 3] {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let mut right = cross(f, up);
    for fallback in [[0.0, 1.0, 0.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]] {
        if dot(right, right) > 1e-12 {
            break;
        }
        right = cross(f, fallback);
    }
    let right = normalized(right);
    let up = cross(right, f);
    from_basis(right, up, scale(f, -1.0))
}

/// Spherical interpolation along the shorter arc.
fn slerp(a: Q, b: Q, t: f64) -> Q {
    let mut cos = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let mut b = b;
    if cos < 0.0 {
        cos = -cos;
        b = [-b[0], -b[1], -b[2], -b[3]];
    }
    // Nearly the same rotation: the sine is too small to divide by
    if cos > 0.9995 {
        return normalized_q([
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
            a[3] + (b[3] - a[3]) * t,
        ]);
    }
    let theta = cos.clamp(-1.0, 1.0).acos();
    let sin = theta.sin();
    let wa = ((1.0 - t) * theta).sin() / sin;
    let wb = (t * theta).sin() / sin;
    normalized_q([
        a[0] * wa + b[0] * wb,
        a[1] * wa + b[1] * wb,
        a[2] * wa + b[2] * wb,
        a[3] * wa + b[3] * wb,
    ])
}

pub(crate) fn register(api: &mut ScriptApi) {
    let mut m = api.module("math");

    // ── Vectors: #{x, y, z} ──
    m.func("vec3", "A vector from its three numbers.")
        .arg("x", Num)
        .arg("y", Num)
        .arg("z", Num)
        .returns(Map, "#{x, y, z}")
        .run_pure(|(x, y, z)| vec_map([x, y, z]));
    m.func("vec_add", "The sum of two vectors.")
        .arg("a", Map)
        .arg("b", Map)
        .returns(Map, "#{x, y, z}")
        .run_pure(|(a, b)| vec_map(add(vec_of(&a), vec_of(&b))));
    m.func("vec_sub", "The vector from b to a: a minus b.")
        .arg("a", Map)
        .arg("b", Map)
        .returns(Map, "#{x, y, z}")
        .run_pure(|(a, b)| vec_map(sub(vec_of(&a), vec_of(&b))));
    m.func("vec_scale", "A vector times a number.")
        .arg("a", Map)
        .arg("s", Num)
        .returns(Map, "#{x, y, z}")
        .run_pure(|(a, s)| vec_map(scale(vec_of(&a), s)));
    m.func(
        "vec_add_scaled",
        "a plus b times s: a step along a direction, a position after a time at a velocity.",
    )
    .arg("a", Map)
    .arg("b", Map)
    .arg("s", Num)
    .returns(Map, "#{x, y, z}")
    .run_pure(|(a, b, s)| vec_map(add(vec_of(&a), scale(vec_of(&b), s))));
    m.func(
        "vec_dot",
        "The dot product: how far one vector runs along the other.",
    )
    .arg("a", Map)
    .arg("b", Map)
    .returns(Num, "")
    .run_pure(|(a, b)| dot(vec_of(&a), vec_of(&b)));
    m.func(
        "vec_cross",
        "The cross product, at right angles to both (right-handed: x cross y is z).",
    )
    .arg("a", Map)
    .arg("b", Map)
    .returns(Map, "#{x, y, z}")
    .run_pure(|(a, b)| vec_map(cross(vec_of(&a), vec_of(&b))));
    m.func("vec_length", "A vector's length.")
        .arg("a", Map)
        .returns(Num, "")
        .run_pure(|(a,)| length(vec_of(&a)));
    m.func("vec_distance", "The distance between two points.")
        .arg("a", Map)
        .arg("b", Map)
        .returns(Num, "")
        .run_pure(|(a, b)| length(sub(vec_of(&a), vec_of(&b))));
    m.func("vec_normalize", "A vector at unit length.")
        .arg("a", Map)
        .returns(Map, "#{x, y, z}; the zero vector stays zero")
        .run_pure(|(a,)| vec_map(normalized(vec_of(&a))));
    m.func("vec_lerp", "The point t of the way from a to b (0 a, 1 b).")
        .arg("a", Map)
        .arg("b", Map)
        .arg("t", Num)
        .returns(Map, "#{x, y, z}")
        .run_pure(|(a, b, t)| {
            let (a, b) = (vec_of(&a), vec_of(&b));
            vec_map(add(a, scale(sub(b, a), t)))
        });

    // ── Rotations: #{x, y, z, w} ──
    m.func(
        "quat_from_axis_angle",
        "The rotation by an angle in degrees about an axis (counter-clockwise looking down it).",
    )
    .arg("axis", Map)
    .arg("degrees", Num)
    .returns(Map, "#{x, y, z, w}; the identity for an axis of no length")
    .run_pure(|(axis, degrees)| quat_map(axis_angle(vec_of(&axis), degrees)));
    m.func(
        "quat_from_euler",
        "The rotation set_rotation(id, x, y, z) gives an entity, from Euler degrees.",
    )
    .arg("x_deg", Num)
    .arg("y_deg", Num)
    .arg("z_deg", Num)
    .returns(Map, "#{x, y, z, w}")
    .run_pure(|(x, y, z)| {
        let q = flint_core::quat::euler_deg_to_quat(x as f32, y as f32, z as f32);
        quat_map(normalized_q([
            q[0] as f64,
            q[1] as f64,
            q[2] as f64,
            q[3] as f64,
        ]))
    });
    m.func(
        "quat_look",
        "The rotation that faces forward (-Z) along a direction, its up (+Y) as near `up` as \
         that allows.",
    )
    .arg("forward", Map)
    .arg("up", Map)
    .returns(
        Map,
        "#{x, y, z, w}; the identity for a direction of no length; an up along the direction \
         (or of no length) is replaced by world +Y, then -Z, quietly",
    )
    .run_pure(|(forward, up)| quat_map(look(vec_of(&forward), vec_of(&up))));
    m.func(
        "quat_mul",
        "Two rotations as one: b first, then a. quat_mul(q, turn) turns about q's own axes, \
         quat_mul(turn, q) about the world's.",
    )
    .arg("a", Map)
    .arg("b", Map)
    .returns(Map, "#{x, y, z, w}, unit length")
    .run_pure(|(a, b)| quat_map(normalized_q(mul(quat_of(&a), quat_of(&b)))));
    m.func("quat_inverse", "The rotation that undoes this one.")
        .arg("q", Map)
        .returns(Map, "#{x, y, z, w}")
        .run_pure(|(q,)| quat_map(conjugate(quat_of(&q))));
    m.func(
        "quat_rotate",
        "A vector turned by a rotation: body space to world space.",
    )
    .arg("q", Map)
    .arg("v", Map)
    .returns(Map, "#{x, y, z}")
    .run_pure(|(q, v)| vec_map(rotate(quat_of(&q), vec_of(&v))));
    m.func(
        "quat_unrotate",
        "A vector turned back by a rotation: world space to body space.",
    )
    .arg("q", Map)
    .arg("v", Map)
    .returns(Map, "#{x, y, z}")
    .run_pure(|(q, v)| vec_map(rotate(conjugate(quat_of(&q)), vec_of(&v))));
    m.func(
        "quat_slerp",
        "The rotation t of the way from a to b by the shorter arc (0 a, 1 b).",
    )
    .arg("a", Map)
    .arg("b", Map)
    .arg("t", Num)
    .returns(Map, "#{x, y, z, w}")
    .run_pure(|(a, b, t)| quat_map(slerp(quat_of(&a), quat_of(&b), t)));
    m.func(
        "quat_angle",
        "The angle between two rotations: how far one must turn to be the other.",
    )
    .arg("a", Map)
    .arg("b", Map)
    .returns(Num, "degrees, 0..180")
    .run_pure(|(a, b)| {
        let (a, b) = (quat_of(&a), quat_of(&b));
        let cos = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]).abs();
        (2.0 * cos.clamp(0.0, 1.0).acos()).to_degrees()
    });
    m.func(
        "quat_forward",
        "The way a rotation faces: its -Z axis in the world.",
    )
    .arg("q", Map)
    .returns(Map, "#{x, y, z}, unit length")
    .run_pure(|(q,)| vec_map(rotate(quat_of(&q), [0.0, 0.0, -1.0])));
    m.func(
        "quat_right",
        "A rotation's right: its +X axis in the world.",
    )
    .arg("q", Map)
    .returns(Map, "#{x, y, z}, unit length")
    .run_pure(|(q,)| vec_map(rotate(quat_of(&q), [1.0, 0.0, 0.0])));
    m.func("quat_up", "A rotation's up: its +Y axis in the world.")
        .arg("q", Map)
        .returns(Map, "#{x, y, z}, unit length")
        .run_pure(|(q,)| vec_map(rotate(quat_of(&q), [0.0, 1.0, 0.0])));
}

#[cfg(test)]
mod tests {
    use crate::engine::ScriptEngine;

    fn eval<T: Clone + Send + Sync + 'static>(src: &str) -> T {
        ScriptEngine::new().rhai_engine().eval::<T>(src).unwrap()
    }

    fn near(src: &str, want: f64) {
        let got = eval::<f64>(src);
        assert!((got - want).abs() < 1e-9, "{src} = {got}, not {want}");
    }

    #[test]
    fn vectors_add_scale_and_measure() {
        near("vec_add(vec3(1, 2, 3), vec3(10, 20, 30)).y", 22.0);
        near("vec_sub(vec3(1, 2, 3), vec3(10, 20, 30)).z", -27.0);
        near("vec_scale(vec3(1, 2, 3), 2).x", 2.0);
        near("vec_add_scaled(vec3(1, 0, 0), vec3(0, 0, -4), 0.5).z", -2.0);
        near("vec_dot(vec3(1, 2, 3), vec3(4, 5, 6))", 32.0);
        near("vec_length(vec3(3, 4, 12))", 13.0);
        near("vec_distance(vec3(1, 1, 1), vec3(4, 5, 13))", 13.0);
        near("vec_lerp(vec3(0, 0, 0), vec3(8, 0, 0), 0.25).x", 2.0);
        near("vec_length(vec_normalize(vec3(0, 0, 7)))", 1.0);
    }

    /// x cross y is z, the engine's right-handed axes.
    #[test]
    fn the_cross_product_is_right_handed() {
        near("vec_cross(vec3(1, 0, 0), vec3(0, 1, 0)).z", 1.0);
        near("vec_cross(vec3(0, 1, 0), vec3(1, 0, 0)).z", -1.0);
    }

    /// What a position getter returns goes straight in, ints and missing
    /// keys included, and the zero vector normalizes to itself.
    #[test]
    fn a_map_with_ints_or_missing_keys_is_a_vector() {
        near("vec_length(#{x: 3, y: 4})", 5.0);
        near("vec_length(vec_normalize(#{}))", 0.0);
        near("quat_rotate(#{}, vec3(1, 2, 3)).y", 2.0);
    }

    /// Forward is -Z, as `forward_from_yaw` has it, and a yaw of 90 degrees
    /// about +Y turns it to -X.
    #[test]
    fn a_rotation_faces_where_the_engine_says_forward_is() {
        near("quat_forward(#{w: 1}).z", -1.0);
        let yawed = "quat_from_axis_angle(vec3(0, 1, 0), 90)";
        near(&format!("quat_forward({yawed}).x"), -1.0);
        near(
            &format!("quat_forward({yawed}).x - forward_from_yaw(90).x"),
            0.0,
        );
        near(&format!("quat_right({yawed}).z"), -1.0);
        near(&format!("quat_up({yawed}).y"), 1.0);
    }

    /// The product applies its right side first: a pitch written on the
    /// right is about the body's own axis, on the left about the world's.
    #[test]
    fn the_product_turns_about_the_bodys_axes_on_the_right() {
        let yaw = "quat_from_axis_angle(vec3(0, 1, 0), 90)";
        let pitch = "quat_from_axis_angle(vec3(1, 0, 0), 90)";
        // Yawed to face -X, then nose up about its own right: facing +Y
        near(&format!("quat_forward(quat_mul({yaw}, {pitch})).y"), 1.0);
        // Pitched up to face +Y, then yawed about its own up, which now
        // lies along +Z: the nose swings from +Y to -X
        near(&format!("quat_forward(quat_mul({pitch}, {yaw})).x"), -1.0);
    }

    #[test]
    fn a_rotation_and_its_inverse_cancel() {
        let q = "quat_from_axis_angle(vec3(1, 2, 3), 71)";
        near(
            &format!("quat_angle(quat_mul({q}, quat_inverse({q})), #{{w: 1}})"),
            0.0,
        );
        near(
            &format!("quat_unrotate({q}, quat_rotate({q}, vec3(4, 5, 6))).y"),
            5.0,
        );
    }

    /// `quat_from_euler` is the rotation `set_rotation` gives, so a script
    /// can move between the two forms without a jump.
    #[test]
    fn euler_degrees_agree_with_the_engines_own() {
        let q = flint_core::quat::euler_deg_to_quat(20.0, 40.0, 60.0);
        let got = eval::<rhai::Map>("quat_from_euler(20, 40, 60)");
        for (key, want) in ["x", "y", "z", "w"].iter().zip(q) {
            let got = got[*key].as_float().unwrap();
            assert!((got - want as f64).abs() < 1e-6, "{key}: {got} vs {want}");
        }
    }

    /// Straight up is where Euler angles lock; a look rotation there is
    /// still a rotation, facing up.
    #[test]
    fn look_faces_the_direction_even_straight_up() {
        near(
            "quat_forward(quat_look(vec3(3, 0, 0), vec3(0, 1, 0))).x",
            1.0,
        );
        near("quat_up(quat_look(vec3(3, 0, 0), vec3(0, 1, 0))).y", 1.0);
        near(
            "quat_forward(quat_look(vec3(0, 5, 0), vec3(0, 1, 0))).y",
            1.0,
        );
        near(
            "quat_forward(quat_look(vec3(0, -5, 0), vec3(0, 0, 0))).y",
            -1.0,
        );
        // The up asked for is kept as nearly as the direction allows
        near("quat_up(quat_look(vec3(0, 0, -1), vec3(1, 0, 0))).x", 1.0);
    }

    #[test]
    fn slerp_goes_the_short_way_at_an_even_rate() {
        let a = "#{w: 1}";
        let b = "quat_from_axis_angle(vec3(0, 1, 0), 120)";
        near(
            &format!("quat_angle({a}, quat_slerp({a}, {b}, 0.25))"),
            30.0,
        );
        near(&format!("quat_angle({a}, quat_slerp({a}, {b}, 1))"), 120.0);
        // 350 degrees one way is 10 the other
        let far = "quat_from_axis_angle(vec3(0, 1, 0), 350)";
        near(
            &format!("quat_angle({a}, quat_slerp({a}, {far}, 0.5))"),
            5.0,
        );
    }
}
