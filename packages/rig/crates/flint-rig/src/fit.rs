//! A skeletal clip fitted to the body it plays on (#2440), so one set of
//! clips serves characters of any size.
//!
//! A glTF clip's keys are the joints' local poses on the skeleton it was made
//! for: its rest turns are in them, and its hips are at that body's height. A
//! [`ClipShelf`] keeps each clip with the [`Body`] it was made for, and a
//! copy of it for every other body that has played it, its joints found by
//! name and its keys put into that body's terms:
//!
//! ```text
//! rotation     q' = Pe⁻¹ Ps · q · Gs⁻¹ Ge
//! translation  t' = te + Me⁻¹ Ms (t - ts) k
//! scale        s' = se · s / ss
//! ```
//!
//! `s` is the clip's body and `e` the one that plays it; `G` is a joint's rest
//! turn in model space, `P` and `M` its parent's (`M` with its scale: a
//! Mixamo joint is in centimetres), `te` and `ts` its rest offsets, and `k`
//! how much taller one stands than the other ([`Body::stature`]). A joint
//! turns as far from its rest, in the model's own axes, as it did on the
//! clip's body.
//!
//! Everything but the key is constant, so the keys are changed once and
//! sampling, crossfades and layers never know. A constant quaternion on either
//! side keeps the angle between two keys, so an in-between of fitted keys is
//! the fitted in-between.

use crate::skeletal_clip::{JointCurve, JointTrack, SkeletalClip};
use crate::skeleton::{JointPose, Skeleton};
use flint_animation::track::{Key, Quat, Track};
use flint_core::EntityId;
use std::collections::HashMap;

type Mat3 = [[f64; 3]; 3];
type Quat64 = [f64; 4];

/// What of a skeleton a clip is made to: its joints' names, their order and
/// their rest. Two characters of one model have one body.
#[derive(Clone, Debug, PartialEq)]
pub struct Body {
    names: Vec<String>,
    parents: Vec<Option<usize>>,
    parent_offsets: Vec<Option<[[f32; 4]; 4]>>,
    rest: Vec<JointPose>,
}

/// A joint's rest in model space, and the space its local pose is in.
struct RestFrame {
    /// The joint's own turn (`G`)
    turn: Quat64,
    /// The turn (`P`) and the linear part (`M`) of what is above it
    above_turn: Quat64,
    above: Mat3,
    /// Its height over the model's origin
    height: f64,
}

impl Body {
    pub fn of(skeleton: &Skeleton) -> Self {
        Self {
            names: skeleton.joint_names.clone(),
            parents: skeleton.parents.clone(),
            parent_offsets: skeleton.parent_offsets.clone(),
            rest: skeleton.rest_poses.clone(),
        }
    }

    /// Whether it is this skeleton's, without copying it to see.
    fn is(&self, skeleton: &Skeleton) -> bool {
        self.names == skeleton.joint_names
            && self.parents == skeleton.parents
            && self.parent_offsets == skeleton.parent_offsets
            && self.rest == skeleton.rest_poses
    }

    fn index(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n == name)
    }

    /// Each joint's rest frame; parents come before children.
    fn frames(&self) -> Vec<RestFrame> {
        // (linear part, turn, position) of each joint
        let mut globals: Vec<(Mat3, Quat64, [f64; 3])> = Vec::with_capacity(self.rest.len());
        let mut frames = Vec::with_capacity(self.rest.len());
        for (i, rest) in self.rest.iter().enumerate() {
            let parent = self.parents.get(i).copied().flatten();
            let (mut above, mut above_turn, mut at) = parent
                .and_then(|p| globals.get(p).copied())
                .unwrap_or((IDENTITY, [0.0, 0.0, 0.0, 1.0], [0.0; 3]));
            if let Some(offset) = self.parent_offsets.get(i).copied().flatten() {
                let linear: Mat3 =
                    std::array::from_fn(|c| std::array::from_fn(|r| f64::from(offset[c][r])));
                let along = apply(&above, std::array::from_fn(|r| f64::from(offset[3][r])));
                at = std::array::from_fn(|r| at[r] + along[r]);
                above = mul(&above, &linear);
                above_turn = quat_mul(above_turn, turn_of(&linear));
            }
            let along = apply(&above, rest.translation.map(f64::from));
            at = std::array::from_fn(|r| at[r] + along[r]);
            let local = rest.rotation.map(f64::from);
            let turn = quat_mul(above_turn, local);
            let mut linear = mul(&above, &matrix_of(local));
            for (column, s) in linear.iter_mut().zip(rest.scale) {
                *column = column.map(|v| v * f64::from(s));
            }
            globals.push((linear, turn, at));
            frames.push(RestFrame {
                turn,
                above_turn,
                above,
                height: at[1],
            });
        }
        frames
    }

    /// The joint whose height says how big the body is: the first above the
    /// ground that the body branches from, which is the hips of anything that
    /// walks; on a rig that never branches, the first above the ground.
    fn stature(&self, frames: &[RestFrame]) -> Option<usize> {
        let tallest = frames.iter().fold(0.0f64, |m, f| m.max(f.height.abs()));
        let standing = |i: &usize| tallest > 0.0 && frames[*i].height > tallest * 0.05;
        let branches = |i: &usize| self.parents.iter().filter(|p| **p == Some(*i)).count() > 1;
        (0..frames.len())
            .find(|i| standing(i) && branches(i))
            .or_else(|| (0..frames.len()).find(standing))
    }
}

/// A clip as another body plays it.
#[derive(Clone, Debug)]
struct Fitted {
    clip: SkeletalClip,
    /// How much taller the body stands than the one the clip was made for
    size: f32,
}

/// A clip's joints that a body it was put on hasn't got: said once by whoever
/// has a world to say it in.
#[derive(Clone, Debug, PartialEq)]
pub struct Misfit {
    pub entity: EntityId,
    pub clip: String,
    pub missing: Vec<String>,
    /// None of its joints are the body's, so it plays by their place in the
    /// list, as it was written
    pub strangers: bool,
}

/// Every skeletal clip by name, and each as the bodies that play it need it.
#[derive(Default)]
pub struct ClipShelf {
    clips: HashMap<String, SkeletalClip>,
    /// The body each clip was made for; a clip with none plays as it is
    made_for: HashMap<String, usize>,
    bodies: Vec<Body>,
    body_of: HashMap<EntityId, usize>,
    /// `[body][clip]`; `None` plays as it was written
    fitted: HashMap<usize, HashMap<String, Option<Fitted>>>,
    misfits: Vec<Misfit>,
}

impl ClipShelf {
    /// Register a clip by name, in place of any of that name. With the
    /// skeleton it was made for it fits others; without, it plays as written.
    pub fn add(&mut self, clip: SkeletalClip, made_for: Option<&Skeleton>) {
        for fitted in self.fitted.values_mut() {
            fitted.remove(&clip.name);
        }
        match made_for {
            Some(skeleton) => {
                let body = self.body(skeleton);
                self.made_for.insert(clip.name.clone(), body);
            }
            None => {
                self.made_for.remove(&clip.name);
            }
        }
        self.clips.insert(clip.name.clone(), clip);
    }

    /// The entity's body is this skeleton's.
    pub fn embody(&mut self, entity: EntityId, skeleton: &Skeleton) {
        let body = self.body(skeleton);
        self.body_of.insert(entity, body);
    }

    fn body(&mut self, skeleton: &Skeleton) -> usize {
        self.bodies
            .iter()
            .position(|b| b.is(skeleton))
            .unwrap_or_else(|| {
                self.bodies.push(Body::of(skeleton));
                self.bodies.len() - 1
            })
    }

    pub fn len(&self) -> usize {
        self.clips.len()
    }

    pub fn is_empty(&self) -> bool {
        self.clips.is_empty()
    }

    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.clips.keys()
    }

    /// The clip as it was made.
    pub fn get(&self, name: &str) -> Option<&SkeletalClip> {
        self.clips.get(name)
    }

    /// The clip as `entity` plays it: fitted, once [`Self::fit`] has run.
    pub fn worn(&self, entity: &EntityId, name: &str) -> Option<&SkeletalClip> {
        match self.fitting(entity, name) {
            Some(fitted) => Some(&fitted.clip),
            None => self.clips.get(name),
        }
    }

    /// How much taller `entity` stands than the body the clip was made for
    /// (1 for its own): what a walk's ground speed is multiplied by.
    pub fn size(&self, entity: &EntityId, name: &str) -> f32 {
        self.fitting(entity, name).map_or(1.0, |f| f.size)
    }

    fn fitting(&self, entity: &EntityId, name: &str) -> Option<&Fitted> {
        let body = self.body_of.get(entity)?;
        self.fitted.get(body)?.get(name)?.as_ref()
    }

    /// Fit the clip to `entity`'s body, if it was made for another and that
    /// body hasn't played it yet.
    pub fn fit(&mut self, entity: EntityId, name: &str) {
        let (Some(&from), Some(&to)) = (self.made_for.get(name), self.body_of.get(&entity)) else {
            return;
        };
        if from == to || self.fitted.get(&to).is_some_and(|f| f.contains_key(name)) {
            return;
        }
        let Some(clip) = self.clips.get(name) else {
            return;
        };
        let (fitted, missing) = fit_clip(clip, &self.bodies[from], &self.bodies[to]);
        if !missing.is_empty() {
            self.misfits.push(Misfit {
                entity,
                clip: name.to_string(),
                missing,
                strangers: fitted.is_none(),
            });
        }
        self.fitted
            .entry(to)
            .or_default()
            .insert(name.to_string(), fitted);
    }

    /// The misfits found since the last call.
    pub fn take_misfits(&mut self) -> Vec<Misfit> {
        std::mem::take(&mut self.misfits)
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// `clip`, made for `from`, as `to` plays it, and the names of the joints it
/// moves that `to` hasn't got, which are left out. `None` when `to` has none
/// of them.
fn fit_clip(clip: &SkeletalClip, from: &Body, to: &Body) -> (Option<Fitted>, Vec<String>) {
    let (theirs, ours) = (from.frames(), to.frames());
    let size = match (from.stature(&theirs), to.stature(&ours)) {
        (Some(s), Some(e)) => {
            // The same joint of both, if both have it
            let e = to
                .index(&from.names[s])
                .filter(|&i| ours[i].height > 0.0)
                .unwrap_or(e);
            ours[e].height / theirs[s].height
        }
        _ => 1.0,
    };

    let mut missing: Vec<String> = Vec::new();
    let mut joint_tracks = Vec::with_capacity(clip.joint_tracks.len());
    for track in &clip.joint_tracks {
        let s = track.joint_index;
        let Some(name) = from.names.get(s) else {
            continue;
        };
        let Some(e) = to.index(name) else {
            if !missing.contains(name) {
                missing.push(name.clone());
            }
            continue;
        };
        let curve = match &track.curve {
            JointCurve::Rotation(keys) => {
                let before = quat_mul(conjugate(ours[e].above_turn), theirs[s].above_turn);
                let after = quat_mul(conjugate(theirs[s].turn), ours[e].turn);
                let turn = |q: [f32; 4]| {
                    quat_mul(quat_mul(before, q.map(f64::from)), after).map(|v| v as f32)
                };
                JointCurve::Rotation(rekey(keys, |q| Quat(turn(q.0)), |q| Quat(turn(q.0))))
            }
            JointCurve::Translation(keys) => {
                let into =
                    inverse(&ours[e].above).map_or(IDENTITY, |inv| mul(&inv, &theirs[s].above));
                let (rest_s, rest_e) = (from.rest[s].translation, to.rest[e].translation);
                let along = |v: [f32; 3]| apply(&into, v.map(|c| f64::from(c) * size));
                JointCurve::Translation(rekey(
                    keys,
                    |t| {
                        let moved = along(std::array::from_fn(|c| t[c] - rest_s[c]));
                        std::array::from_fn(|c| (f64::from(rest_e[c]) + moved[c]) as f32)
                    },
                    |t| along(t).map(|v| v as f32),
                ))
            }
            JointCurve::Scale(keys) => {
                let (rest_s, rest_e) = (from.rest[s].scale, to.rest[e].scale);
                let grown = |v: [f32; 3]| {
                    std::array::from_fn(|c| {
                        let of = rest_s[c].abs().max(1e-6).copysign(rest_s[c]);
                        rest_e[c] * v[c] / of
                    })
                };
                JointCurve::Scale(rekey(keys, grown, grown))
            }
        };
        joint_tracks.push(JointTrack {
            joint_index: e,
            curve,
        });
    }
    if joint_tracks.is_empty() && !clip.joint_tracks.is_empty() {
        return (None, missing);
    }
    let clip = SkeletalClip {
        name: clip.name.clone(),
        duration: clip.duration,
        joint_tracks,
    };
    (
        Some(Fitted {
            clip,
            size: size as f32,
        }),
        missing,
    )
}

/// `track` with `value` on its keys' values and `tangent` on their tangents,
/// which are slopes: turned and scaled as the values are, never moved.
fn rekey<V: Clone>(track: &Track<V>, value: impl Fn(V) -> V, tangent: impl Fn(V) -> V) -> Track<V> {
    Track {
        interpolation: track.interpolation,
        keys: track
            .keys
            .iter()
            .map(|k| Key {
                time: k.time,
                value: value(k.value.clone()),
                in_tangent: k.in_tangent.clone().map(&tangent),
                out_tangent: k.out_tangent.clone().map(&tangent),
            })
            .collect(),
    }
}

// Column-major, as the joints' matrices are: m[col][row].
const IDENTITY: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn apply(m: &Mat3, v: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|r| m[0][r] * v[0] + m[1][r] * v[1] + m[2][r] * v[2])
}

fn mul(a: &Mat3, b: &Mat3) -> Mat3 {
    b.map(|column| apply(a, column))
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `None` for a matrix that flattens space.
fn inverse(m: &Mat3) -> Option<Mat3> {
    let rows = [cross(m[1], m[2]), cross(m[2], m[0]), cross(m[0], m[1])];
    let det = dot(m[0], rows[0]);
    let size = m.iter().map(|c| dot(*c, *c).sqrt()).product::<f64>();
    if det.abs() <= size * 1e-9 {
        return None;
    }
    Some(std::array::from_fn(|c| {
        std::array::from_fn(|r| rows[r][c] / det)
    }))
}

fn quat_mul(a: Quat64, b: Quat64) -> Quat64 {
    let ([ax, ay, az, aw], [bx, by, bz, bw]) = (a, b);
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

fn conjugate([x, y, z, w]: Quat64) -> Quat64 {
    [-x, -y, -z, w]
}

fn matrix_of([x, y, z, w]: Quat64) -> Mat3 {
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y + w * z),
            2.0 * (x * z - w * y),
        ],
        [
            2.0 * (x * y - w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z + w * x),
        ],
        [
            2.0 * (x * z + w * y),
            2.0 * (y * z - w * x),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}

/// The turn in a matrix that may scale too. A mirrored one gives the turn of
/// its opposite, which moves joints the same way.
fn turn_of(m: &Mat3) -> Quat64 {
    let sign = dot(m[0], cross(m[1], m[2])).signum();
    let [x, y, z] = m.map(|c| {
        let length = dot(c, c).sqrt().max(1e-12) * sign;
        c.map(|v| v / length)
    });
    // The largest of the four is found first, so nothing divides by nearly 0
    let squares = [
        1.0 + x[0] - y[1] - z[2],
        1.0 - x[0] + y[1] - z[2],
        1.0 - x[0] - y[1] + z[2],
        1.0 + x[0] + y[1] + z[2],
    ];
    let largest = (0..4)
        .max_by(|&a, &b| squares[a].total_cmp(&squares[b]))
        .unwrap_or(3);
    let q = match largest {
        0 => [squares[0], x[1] + y[0], z[0] + x[2], y[2] - z[1]],
        1 => [x[1] + y[0], squares[1], y[2] + z[1], z[0] - x[2]],
        2 => [z[0] + x[2], y[2] + z[1], squares[2], x[1] - y[0]],
        _ => [y[2] - z[1], z[0] - x[2], x[1] - y[0], squares[3]],
    };
    let length = q.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-12);
    q.map(|v| v / length)
}

#[cfg(test)]
mod tests;
