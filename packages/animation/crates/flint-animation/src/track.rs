//! One keyframe track for every clip kind (#1664, ADR 0139 section 10).
//!
//! A [`Track`] is keys of one value type and the [`Interpolation`] between
//! them; [`Track::sample`] is the one sampler. The value type says how it
//! moves between two keys ([`TrackValue`]):
//!
//! - `f32` and `[f32; N]` (a vec2, vec3 or vec4) blend component by
//!   component, and follow glTF's cubic Hermite with tangents;
//! - [`Quat`] slerps the short way, and normalises its Hermite curve;
//! - [`Stepped`] holds each key until the next, whatever the interpolation:
//!   an integer, a flag or a name has no value half way between two keys.
//!
//! Property clips (`clip.rs`), and the rig package's joint and node clips,
//! all hold these tracks.

use crate::clip::Interpolation;

/// A value a [`Track`] can hold: what it is with no keys, and how it moves
/// between two keys.
pub trait TrackValue: Clone {
    /// What an empty track samples to.
    fn empty() -> Self;

    /// Between keys `a` and `b`, `t` of the way (0..1): `Linear`'s blend.
    fn lerp(a: &Self, b: &Self, t: f32) -> Self;

    /// glTF's cubic Hermite between `p0` (leaving along `m0`) and `p1`
    /// (arriving along `m1`). Tangents are slopes a second, so they scale
    /// by the span's length in seconds, `span`.
    fn hermite(p0: &Self, m0: &Self, p1: &Self, m1: &Self, t: f32, span: f32) -> Self;

    /// The tangent a cubic key without one uses: flat. A value that only
    /// steps has no slope, so it is the value itself, which `hermite`
    /// ignores.
    fn flat(of: &Self) -> Self;
}

/// One key: a value at a time, with the tangents a cubic span uses.
#[derive(Debug, Clone, PartialEq)]
pub struct Key<V> {
    /// Seconds from the clip's start.
    pub time: f64,
    pub value: V,
    /// The slope arriving at this key (a `CubicSpline` track's).
    pub in_tangent: Option<V>,
    /// The slope leaving this key (a `CubicSpline` track's).
    pub out_tangent: Option<V>,
}

impl<V> Key<V> {
    /// A key with no tangents.
    pub fn new(time: f64, value: V) -> Self {
        Self {
            time,
            value,
            in_tangent: None,
            out_tangent: None,
        }
    }

    /// A key with both tangents (a `CubicSpline` track's).
    pub fn cubic(time: f64, in_tangent: V, value: V, out_tangent: V) -> Self {
        Self {
            time,
            value,
            in_tangent: Some(in_tangent),
            out_tangent: Some(out_tangent),
        }
    }

    /// This key with its value (and tangents) changed by `f`.
    pub fn map<W>(self, mut f: impl FnMut(V) -> W) -> Key<W> {
        Key {
            time: self.time,
            value: f(self.value),
            in_tangent: self.in_tangent.map(&mut f),
            out_tangent: self.out_tangent.map(&mut f),
        }
    }
}

/// Keys of one value type, sorted by time, and how to move between them.
#[derive(Debug, Clone, PartialEq)]
pub struct Track<V> {
    pub interpolation: Interpolation,
    pub keys: Vec<Key<V>>,
}

impl<V: TrackValue> Track<V> {
    pub fn new(interpolation: Interpolation, keys: Vec<Key<V>>) -> Self {
        Self {
            interpolation,
            keys,
        }
    }

    /// The track's value at `time`: the first key's before it, the last
    /// key's after it, a key's own at its time, and between two keys the
    /// track's interpolation of the value type.
    pub fn sample(&self, time: f64) -> V {
        let keys = &self.keys;
        let (Some(first), Some(last)) = (keys.first(), keys.last()) else {
            return V::empty();
        };
        if time <= first.time {
            return first.value.clone();
        }
        if time >= last.time {
            return last.value.clone();
        }
        let next = match keys.binary_search_by(|k| k.time.partial_cmp(&time).unwrap()) {
            Ok(i) => return keys[i].value.clone(),
            Err(i) => i,
        };
        let (prev, next) = (&keys[next - 1], &keys[next]);
        let span = next.time - prev.time;
        if span <= 0.0 {
            return prev.value.clone();
        }
        let t = ((time - prev.time) / span) as f32;
        match self.interpolation {
            Interpolation::Step => prev.value.clone(),
            Interpolation::Linear => V::lerp(&prev.value, &next.value, t),
            Interpolation::CubicSpline => {
                let flat_out;
                let out_tangent = match &prev.out_tangent {
                    Some(m) => m,
                    None => {
                        flat_out = V::flat(&prev.value);
                        &flat_out
                    }
                };
                let flat_in;
                let in_tangent = match &next.in_tangent {
                    Some(m) => m,
                    None => {
                        flat_in = V::flat(&next.value);
                        &flat_in
                    }
                };
                V::hermite(
                    &prev.value,
                    out_tangent,
                    &next.value,
                    in_tangent,
                    t,
                    span as f32,
                )
            }
        }
    }
}

impl<V> Track<V> {
    /// The earliest key's time, if the track has a key.
    pub fn start(&self) -> Option<f64> {
        self.keys.first().map(|k| k.time)
    }

    /// Move every key `by` seconds later (earlier when negative).
    pub fn shift(&mut self, by: f64) {
        for key in &mut self.keys {
            key.time += by;
        }
    }

    /// The track with its keys' values changed by `f`.
    pub fn map<W>(self, mut f: impl FnMut(V) -> W) -> Track<W> {
        Track {
            interpolation: self.interpolation,
            keys: self.keys.into_iter().map(|k| k.map(&mut f)).collect(),
        }
    }
}

/// The glTF Hermite basis at `t`: the weights of `p0`, `m0`, `p1`, `m1`.
fn hermite_basis(t: f32) -> [f32; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        2.0 * t3 - 3.0 * t2 + 1.0,
        t3 - 2.0 * t2 + t,
        -2.0 * t3 + 3.0 * t2,
        t3 - t2,
    ]
}

/// One component of the Hermite curve. The product order is the joint
/// sampler's from before #1664, so a skinned pose is the bits it was.
fn hermite_component(p0: f32, m0: f32, p1: f32, m1: f32, h: [f32; 4], span: f32) -> f32 {
    h[0] * p0 + h[1] * span * m0 + h[2] * p1 + h[3] * span * m1
}

impl TrackValue for f32 {
    fn empty() -> Self {
        0.0
    }

    fn lerp(a: &Self, b: &Self, t: f32) -> Self {
        a + (b - a) * t
    }

    fn hermite(p0: &Self, m0: &Self, p1: &Self, m1: &Self, t: f32, span: f32) -> Self {
        hermite_component(*p0, *m0, *p1, *m1, hermite_basis(t), span)
    }

    fn flat(_: &Self) -> Self {
        0.0
    }
}

/// A vec2, vec3 or vec4: each component an `f32` of its own.
impl<const N: usize> TrackValue for [f32; N] {
    fn empty() -> Self {
        [0.0; N]
    }

    fn lerp(a: &Self, b: &Self, t: f32) -> Self {
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
    }

    fn hermite(p0: &Self, m0: &Self, p1: &Self, m1: &Self, t: f32, span: f32) -> Self {
        let h = hermite_basis(t);
        std::array::from_fn(|i| hermite_component(p0[i], m0[i], p1[i], m1[i], h, span))
    }

    fn flat(_: &Self) -> Self {
        [0.0; N]
    }
}

/// A rotation as a unit quaternion, `[x, y, z, w]`: it slerps the short way
/// between keys, and its cubic curve is normalised back onto the sphere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quat(pub [f32; 4]);

impl Quat {
    pub const IDENTITY: Quat = Quat([0.0, 0.0, 0.0, 1.0]);

    /// The quaternion with every component negated: the same rotation.
    pub fn negated(self) -> Quat {
        Quat(self.0.map(|c| -c))
    }

    /// The four components' dot product.
    pub fn dot(&self, other: &Quat) -> f32 {
        self.0.iter().zip(&other.0).map(|(a, b)| a * b).sum()
    }
}

impl TrackValue for Quat {
    fn empty() -> Self {
        Quat::IDENTITY
    }

    fn lerp(a: &Self, b: &Self, t: f32) -> Self {
        Quat(slerp(&a.0, &b.0, t))
    }

    fn hermite(p0: &Self, m0: &Self, p1: &Self, m1: &Self, t: f32, span: f32) -> Self {
        let mut q = <[f32; 4]>::hermite(&p0.0, &m0.0, &p1.0, &m1.0, t, span);
        let len = q.iter().map(|c| c * c).sum::<f32>().sqrt();
        if len > 1e-6 {
            for c in &mut q {
                *c /= len;
            }
        } else {
            q = Quat::IDENTITY.0;
        }
        Quat(q)
    }

    fn flat(_: &Self) -> Self {
        Quat([0.0; 4])
    }
}

/// Quaternion slerp (`[x, y, z, w]`) the short way, normalised.
pub fn slerp(a: &[f32; 4], b: &[f32; 4], t: f32) -> [f32; 4] {
    let (ax, ay, az, aw) = (a[0], a[1], a[2], a[3]);
    let (mut bx, mut by, mut bz, mut bw) = (b[0], b[1], b[2], b[3]);
    let mut dot = ax * bx + ay * by + az * bz + aw * bw;
    // q and -q are one rotation: go the short way round
    if dot < 0.0 {
        bx = -bx;
        by = -by;
        bz = -bz;
        bw = -bw;
        dot = -dot;
    }
    // Nearly the same rotation: blend, which avoids dividing by ~0
    let (scale_a, scale_b) = if dot > 0.9995 {
        (1.0 - t, t)
    } else {
        let theta = dot.acos();
        let sin_theta = theta.sin();
        (
            ((1.0 - t) * theta).sin() / sin_theta,
            (t * theta).sin() / sin_theta,
        )
    };
    let rx = scale_a * ax + scale_b * bx;
    let ry = scale_a * ay + scale_b * by;
    let rz = scale_a * az + scale_b * bz;
    let rw = scale_a * aw + scale_b * bw;
    let len = (rx * rx + ry * ry + rz * rz + rw * rw).sqrt();
    if len < 1e-10 {
        return Quat::IDENTITY.0;
    }
    [rx / len, ry / len, rz / len, rw / len]
}

/// Make a rotation track's quaternions hemisphere-continuous.
///
/// `q` and `-q` are the same rotation, but interpolating between them passes
/// through zero. Slerp guards against this per-sample; cubic Hermite does not,
/// so a sign flip between adjacent keys collapses the curve mid-span and the
/// renormalised result snaps to a wrong pose (Blender's glTF exporter emits
/// such flips on large joint rotations, e.g. thighs in a walk cycle). Negating
/// the key — value and both tangents — when its dot with the previous key is
/// negative makes the path continuous without changing any keyed rotation.
pub fn make_rotation_track_continuous(keys: &mut [Key<Quat>]) {
    for i in 1..keys.len() {
        let (prev, cur) = keys.split_at_mut(i);
        let (prev, cur) = (&prev[i - 1], &mut cur[0]);
        if prev.value.dot(&cur.value) < 0.0 {
            cur.value = cur.value.negated();
            cur.in_tangent = cur.in_tangent.map(Quat::negated);
            cur.out_tangent = cur.out_tangent.map(Quat::negated);
        }
    }
}

/// A value that only steps: each key holds until the next, whatever the
/// track's interpolation. A draw order (`sprite.layer`, an integer), a flag,
/// a texture's name: none has a value half way between two keys.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Stepped<T>(pub T);

impl<T: Clone + Default> TrackValue for Stepped<T> {
    fn empty() -> Self {
        Stepped(T::default())
    }

    fn lerp(a: &Self, _: &Self, _: f32) -> Self {
        a.clone()
    }

    fn hermite(p0: &Self, _: &Self, _: &Self, _: &Self, _: f32, _: f32) -> Self {
        p0.clone()
    }

    fn flat(of: &Self) -> Self {
        of.clone()
    }
}

#[cfg(test)]
// The quaternions here are written as a file would hold them (0.7071 for a
// quarter turn), which clippy reads as an approximate FRAC_1_SQRT_2.
#[allow(clippy::approx_constant)]
mod tests;
