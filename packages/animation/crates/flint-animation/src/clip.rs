//! Property clips: tracks that write component fields (`.anim.toml`)
//!
//! Each track is one [`Track`] of the value type its target names
//! ([`FieldKind`]): a transform's position, rotation (Euler degrees) or scale
//! is a vec3; a [`TrackTarget::Field`] says its own type, so a stepped track
//! writes `sprite.layer` as the integer it is (#1664).

use crate::track::{Key, Stepped, Track};
use flint_core::components as comp;
use flint_core::toml_util::{toml_f32, toml_vec3, toml_vec4};
use serde::{Deserialize, Serialize};

/// A complete animation clip with named tracks and timed events
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnimationClip {
    /// Human-readable name
    pub name: String,
    /// Total duration in seconds
    pub duration: f64,
    /// Animated property tracks
    pub tracks: Vec<AnimationTrack>,
    /// Events fired at specific times
    #[serde(default)]
    pub events: Vec<AnimationEvent>,
}

/// One track of a property clip: the field it writes and its keys, in that
/// field's type. Read from (and written as) `.anim.toml`'s `[[tracks]]`:
/// a `target`, an `interpolation` and `[[tracks.keyframes]]` of `time`,
/// `value` and, for a cubic track, `in_tangent` / `out_tangent`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawTrack", into = "RawTrack")]
pub struct AnimationTrack {
    /// What property this track drives
    pub target: TrackTarget,
    /// Its keys, in the target's type
    pub curve: Curve,
}

impl AnimationTrack {
    /// A track whose keys are already in the target's type. `None` when the
    /// curve's type is not the target's ([`TrackTarget::kind`]).
    pub fn new(target: TrackTarget, curve: Curve) -> Option<Self> {
        (curve.kind() == target.kind()).then_some(Self { target, curve })
    }

    /// The track's value at `time`.
    pub fn sample(&self, time: f64) -> PropertyValue {
        self.curve.sample(time)
    }

    /// How many keys the track has.
    pub fn key_count(&self) -> usize {
        self.curve.key_count()
    }
}

/// What property an animation track drives
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type")]
pub enum TrackTarget {
    /// Drives transform.position (a vec3)
    Position,
    /// Drives transform.rotation (a vec3 of Euler degrees, blended per axis)
    Rotation,
    /// Drives transform.scale (a vec3)
    Scale,
    /// Drives a float field on a named component. Its keys may be numbers,
    /// or `[v, 0, 0]` as files before #1664 wrote them.
    CustomFloat { component: String, field: String },
    /// Drives any field on a named component, in the type `kind` names
    /// (#1664): `sprite.layer` is an `int`, `sprite.source_rect` a `vec4`,
    /// `sprite.texture` a `string`.
    Field {
        component: String,
        field: String,
        kind: FieldKind,
    },
}

impl TrackTarget {
    /// The component and field the track writes.
    pub fn field(&self) -> (&str, &str) {
        match self {
            TrackTarget::Position => (comp::TRANSFORM, "position"),
            TrackTarget::Rotation => (comp::TRANSFORM, "rotation"),
            TrackTarget::Scale => (comp::TRANSFORM, "scale"),
            TrackTarget::CustomFloat { component, field }
            | TrackTarget::Field {
                component, field, ..
            } => (component, field),
        }
    }

    /// The type of the field's value.
    pub fn kind(&self) -> FieldKind {
        match self {
            TrackTarget::Position | TrackTarget::Rotation | TrackTarget::Scale => FieldKind::Vec3,
            TrackTarget::CustomFloat { .. } => FieldKind::Float,
            TrackTarget::Field { kind, .. } => *kind,
        }
    }
}

/// The type of a field a track writes. `float` and the vectors blend
/// between keys; `int`, `bool` and `string` step, whatever the track's
/// interpolation, since none has a value half way between two keys.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    Float,
    Vec2,
    Vec3,
    Vec4,
    Int,
    Bool,
    String,
}

impl FieldKind {
    /// What a key's `value` must be, as an error message says it.
    fn expects(self) -> &'static str {
        match self {
            FieldKind::Float => "a number",
            FieldKind::Vec2 => "an array of 2 numbers",
            FieldKind::Vec3 => "an array of 3 numbers",
            FieldKind::Vec4 => "an array of 4 numbers",
            FieldKind::Int => "an integer",
            FieldKind::Bool => "true or false",
            FieldKind::String => "a string",
        }
    }
}

/// A discrete field's value: one a [`Stepped`] track holds.
#[derive(Debug, Clone, PartialEq)]
pub enum Discrete {
    Int(i64),
    Bool(bool),
    Text(String),
}

impl Default for Discrete {
    fn default() -> Self {
        Discrete::Int(0)
    }
}

/// A property track's keys, in its field's type.
#[derive(Debug, Clone, PartialEq)]
pub enum Curve {
    Float(Track<f32>),
    Vec2(Track<[f32; 2]>),
    Vec3(Track<[f32; 3]>),
    Vec4(Track<[f32; 4]>),
    /// An `int`, `bool` or `string` field's
    Stepped(FieldKind, Track<Stepped<Discrete>>),
}

impl Curve {
    pub fn kind(&self) -> FieldKind {
        match self {
            Curve::Float(_) => FieldKind::Float,
            Curve::Vec2(_) => FieldKind::Vec2,
            Curve::Vec3(_) => FieldKind::Vec3,
            Curve::Vec4(_) => FieldKind::Vec4,
            Curve::Stepped(kind, _) => *kind,
        }
    }

    pub fn sample(&self, time: f64) -> PropertyValue {
        match self {
            Curve::Float(t) => PropertyValue::Float(t.sample(time)),
            Curve::Vec2(t) => PropertyValue::Vec2(t.sample(time)),
            Curve::Vec3(t) => PropertyValue::Vec3(t.sample(time)),
            Curve::Vec4(t) => PropertyValue::Vec4(t.sample(time)),
            Curve::Stepped(_, t) => PropertyValue::Discrete(t.sample(time).0),
        }
    }

    pub fn key_count(&self) -> usize {
        match self {
            Curve::Float(t) => t.keys.len(),
            Curve::Vec2(t) => t.keys.len(),
            Curve::Vec3(t) => t.keys.len(),
            Curve::Vec4(t) => t.keys.len(),
            Curve::Stepped(_, t) => t.keys.len(),
        }
    }

    fn interpolation(&self) -> Interpolation {
        match self {
            Curve::Float(t) => t.interpolation,
            Curve::Vec2(t) => t.interpolation,
            Curve::Vec3(t) => t.interpolation,
            Curve::Vec4(t) => t.interpolation,
            Curve::Stepped(_, t) => t.interpolation,
        }
    }
}

/// A property track's value at one time, ready to write.
#[derive(Debug, Clone, PartialEq)]
pub enum PropertyValue {
    Float(f32),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
    Discrete(Discrete),
}

impl PropertyValue {
    /// The value as its field holds it: a float, an array of floats, an
    /// integer, a boolean or a string.
    pub fn to_toml(&self) -> toml::Value {
        fn floats(v: &[f32]) -> toml::Value {
            toml::Value::Array(v.iter().map(|c| toml::Value::Float(*c as f64)).collect())
        }
        match self {
            PropertyValue::Float(v) => toml::Value::Float(*v as f64),
            PropertyValue::Vec2(v) => floats(v),
            PropertyValue::Vec3(v) => floats(v),
            PropertyValue::Vec4(v) => floats(v),
            PropertyValue::Discrete(Discrete::Int(i)) => toml::Value::Integer(*i),
            PropertyValue::Discrete(Discrete::Bool(b)) => toml::Value::Boolean(*b),
            PropertyValue::Discrete(Discrete::Text(s)) => toml::Value::String(s.clone()),
        }
    }
}

/// How to interpolate between keyframes
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub enum Interpolation {
    /// Jump to next value (no blending)
    Step,
    /// Linear interpolation (a quaternion's is slerp)
    #[default]
    Linear,
    /// Cubic Hermite spline. A key without tangents is flat there, so
    /// a track with none eases in and out of every key.
    CubicSpline,
}

/// An event fired at a specific time during playback
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnimationEvent {
    /// Time in seconds when this event fires
    pub time: f64,
    /// Event name (consumed by game logic / audio triggers)
    pub event_name: String,
}

/// A track as `.anim.toml` spells it: values still TOML, until the target
/// says their type.
#[derive(Serialize, Deserialize)]
struct RawTrack {
    target: TrackTarget,
    #[serde(default)]
    interpolation: Interpolation,
    keyframes: Vec<RawKey>,
}

#[derive(Serialize, Deserialize)]
struct RawKey {
    time: f64,
    value: toml::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    in_tangent: Option<toml::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    out_tangent: Option<toml::Value>,
}

/// Read a key's values (value and tangents) with `read`, naming the key in
/// the error.
fn read_keys<V>(
    keys: Vec<RawKey>,
    kind: FieldKind,
    read: impl Fn(&toml::Value) -> Option<V>,
) -> Result<Vec<Key<V>>, String> {
    keys.into_iter()
        .enumerate()
        .map(|(i, k)| {
            let one = |v: &toml::Value, what: &str| {
                read(v).ok_or_else(|| {
                    format!(
                        "keyframe {i}'s {what} is {v}, but a {kind:?} track's is {}",
                        kind.expects()
                    )
                })
            };
            Ok(Key {
                time: k.time,
                value: one(&k.value, "value")?,
                in_tangent: k
                    .in_tangent
                    .as_ref()
                    .map(|v| one(v, "in_tangent"))
                    .transpose()?,
                out_tangent: k
                    .out_tangent
                    .as_ref()
                    .map(|v| one(v, "out_tangent"))
                    .transpose()?,
            })
        })
        .collect()
}

fn vec2(v: &toml::Value) -> Option<[f32; 2]> {
    match v.as_array()?.as_slice() {
        [x, y, ..] => Some([toml_f32(x)?, toml_f32(y)?]),
        _ => None,
    }
}

impl TryFrom<RawTrack> for AnimationTrack {
    type Error = String;

    fn try_from(raw: RawTrack) -> Result<Self, String> {
        let kind = raw.target.kind();
        let interpolation = raw.interpolation;
        let keys = raw.keyframes;
        // A discrete key's tangents mean nothing: it only steps
        let discrete = |keys: Vec<RawKey>, read: fn(&toml::Value) -> Option<Discrete>| {
            let keys = keys
                .into_iter()
                .map(|k| RawKey {
                    in_tangent: None,
                    out_tangent: None,
                    ..k
                })
                .collect();
            read_keys(keys, kind, |v| read(v).map(Stepped))
                .map(|keys| Curve::Stepped(kind, Track::new(interpolation, keys)))
        };
        let curve = match &raw.target {
            // `[v, 0, 0]`: a float as files wrote it before #1664
            TrackTarget::CustomFloat { .. } => {
                let read = |v: &toml::Value| match v.as_array() {
                    Some(arr) => arr.first().and_then(toml_f32),
                    None => toml_f32(v),
                };
                Curve::Float(Track::new(interpolation, read_keys(keys, kind, read)?))
            }
            _ => match kind {
                FieldKind::Float => {
                    Curve::Float(Track::new(interpolation, read_keys(keys, kind, toml_f32)?))
                }
                FieldKind::Vec2 => {
                    Curve::Vec2(Track::new(interpolation, read_keys(keys, kind, vec2)?))
                }
                FieldKind::Vec3 => {
                    Curve::Vec3(Track::new(interpolation, read_keys(keys, kind, toml_vec3)?))
                }
                FieldKind::Vec4 => {
                    Curve::Vec4(Track::new(interpolation, read_keys(keys, kind, toml_vec4)?))
                }
                FieldKind::Int => discrete(keys, |v| v.as_integer().map(Discrete::Int))?,
                FieldKind::Bool => discrete(keys, |v| v.as_bool().map(Discrete::Bool))?,
                FieldKind::String => {
                    discrete(keys, |v| v.as_str().map(|s| Discrete::Text(s.into())))?
                }
            },
        };
        Ok(AnimationTrack {
            target: raw.target,
            curve,
        })
    }
}

impl From<AnimationTrack> for RawTrack {
    fn from(track: AnimationTrack) -> Self {
        fn raw<V>(track: &Track<V>, write: impl Fn(&V) -> toml::Value) -> Vec<RawKey> {
            track
                .keys
                .iter()
                .map(|k| RawKey {
                    time: k.time,
                    value: write(&k.value),
                    in_tangent: k.in_tangent.as_ref().map(&write),
                    out_tangent: k.out_tangent.as_ref().map(&write),
                })
                .collect()
        }
        let interpolation = track.curve.interpolation();
        let keyframes = match &track.curve {
            Curve::Float(t) => raw(t, |v| PropertyValue::Float(*v).to_toml()),
            Curve::Vec2(t) => raw(t, |v| PropertyValue::Vec2(*v).to_toml()),
            Curve::Vec3(t) => raw(t, |v| PropertyValue::Vec3(*v).to_toml()),
            Curve::Vec4(t) => raw(t, |v| PropertyValue::Vec4(*v).to_toml()),
            Curve::Stepped(_, t) => raw(t, |v| PropertyValue::Discrete(v.0.clone()).to_toml()),
        };
        RawTrack {
            target: track.target,
            interpolation,
            keyframes,
        }
    }
}
