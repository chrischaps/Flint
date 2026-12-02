//! The `.cutout.toml` clip format: a 2D rig's clips, keyed by bone, each key
//! a change from the bone's setup pose (the transform the scene wrote).
//!
//! ```toml
//! [clip.walk]
//! duration = 0.8                       # else the last key's time
//! interpolation = "smooth"             # linear (default), step, smooth
//! events = [{ time = 0.0, name = "footstep" }, { time = 0.4, name = "footstep" }]
//!
//! [clip.walk.bones.thigh_front]
//! rotate = [[0.0, 25.0], [0.4, -25.0], [0.8, 25.0]]   # [time, degrees about Z]
//! translate = [[0.0, 0.0, 0.0], [0.2, 0.0, 0.05]]     # [time, x, y], added
//! scale = [[0.0, 1.0, 1.0]]                           # [time, x, y], multiplied
//! ```
//!
//! A bone may set its own `interpolation`. `smooth` is a cubic with flat
//! tangents: each key eases in and out, as a hand-keyed 2D clip wants.
//! Each clip becomes a [`SkeletalClip`] over the rig's joints, the setup
//! pose folded in, so the rig's crossfades and layers blend it joint by
//! joint as they blend a glTF clip.

use flint_animation::clip::{AnimationEvent, Interpolation};
use flint_animation::track::{Key, Quat, Track};
use flint_core::{quat_from_axis_angle, quat_mul};
use flint_rig::skeletal_clip::{JointCurve, JointTrack, SkeletalClip};
use flint_rig::skeleton::Skeleton;
use serde::Deserialize;
use std::collections::BTreeMap;

/// One clip as the file wrote it.
#[derive(Clone, Debug)]
pub struct CutoutClip {
    pub name: String,
    pub duration: f64,
    /// Sorted by time.
    pub events: Vec<AnimationEvent>,
    /// Each bone's tracks, by bone name.
    pub bones: BTreeMap<String, BoneTracks>,
}

/// One bone's keys in a clip.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoneTracks {
    pub interpolation: Interpolation,
    /// `(time, degrees about Z)`
    pub rotate: Vec<(f64, f32)>,
    /// `(time, [x, y])`, added to the setup position
    pub translate: Vec<(f64, [f32; 2])>,
    /// `(time, [x, y])`, multiplying the setup scale
    pub scale: Vec<(f64, [f32; 2])>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    #[serde(default)]
    clip: BTreeMap<String, RawClip>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawClip {
    duration: Option<f64>,
    interpolation: Option<String>,
    #[serde(default)]
    events: Vec<RawEvent>,
    #[serde(default)]
    bones: BTreeMap<String, RawBone>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEvent {
    time: f64,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBone {
    interpolation: Option<String>,
    #[serde(default)]
    rotate: Vec<Vec<f64>>,
    #[serde(default)]
    translate: Vec<Vec<f64>>,
    #[serde(default)]
    scale: Vec<Vec<f64>>,
}

fn interpolation(name: Option<&str>, fallback: Interpolation) -> Result<Interpolation, String> {
    match name {
        None => Ok(fallback),
        Some("linear") => Ok(Interpolation::Linear),
        Some("step") => Ok(Interpolation::Step),
        Some("smooth") => Ok(Interpolation::CubicSpline),
        Some(other) => Err(format!(
            "interpolation `{other}` is none of linear, step, smooth"
        )),
    }
}

/// `[time, v...]` keys of `n` values each, sorted by time.
fn keys<const N: usize>(rows: &[Vec<f64>], what: &str) -> Result<Vec<(f64, [f32; N])>, String> {
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        if row.len() != N + 1 {
            return Err(format!(
                "a `{what}` key is [time, {} value(s)], not {row:?}",
                N
            ));
        }
        let mut v = [0.0f32; N];
        for (slot, x) in v.iter_mut().zip(&row[1..]) {
            *slot = *x as f32;
        }
        out.push((row[0], v));
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(out)
}

/// Every clip of a `.cutout.toml`, by name; an error names the clip and
/// bone it's in.
pub fn parse(text: &str) -> Result<Vec<CutoutClip>, String> {
    let raw: RawFile = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for (name, clip) in raw.clip {
        let at = |e: String| format!("clip `{name}`: {e}");
        let base =
            interpolation(clip.interpolation.as_deref(), Interpolation::Linear).map_err(at)?;
        let mut bones = BTreeMap::new();
        let mut last: f64 = 0.0;
        for (bone, raw) in clip.bones {
            let at = |e: String| format!("clip `{name}`, bone `{bone}`: {e}");
            let tracks = BoneTracks {
                interpolation: interpolation(raw.interpolation.as_deref(), base).map_err(at)?,
                rotate: keys::<1>(&raw.rotate, "rotate")
                    .map_err(at)?
                    .into_iter()
                    .map(|(t, [d])| (t, d))
                    .collect(),
                translate: keys::<2>(&raw.translate, "translate").map_err(at)?,
                scale: keys::<2>(&raw.scale, "scale").map_err(at)?,
            };
            for t in tracks
                .rotate
                .iter()
                .map(|k| k.0)
                .chain(tracks.translate.iter().map(|k| k.0))
                .chain(tracks.scale.iter().map(|k| k.0))
            {
                last = last.max(t);
            }
            bones.insert(bone, tracks);
        }
        let mut events: Vec<AnimationEvent> = clip
            .events
            .into_iter()
            .map(|e| AnimationEvent {
                time: e.time,
                event_name: e.name,
            })
            .collect();
        events.sort_by(|a, b| a.time.total_cmp(&b.time));
        out.push(CutoutClip {
            duration: clip.duration.unwrap_or(last),
            name,
            events,
            bones,
        });
    }
    Ok(out)
}

impl CutoutClip {
    /// The clip over `skeleton`'s joints, each key folded into its joint's
    /// setup pose: a rotation turns the setup's about Z, a translation adds
    /// to its position, a scale multiplies its scale. A bone the skeleton
    /// doesn't have is told to `missing` and skipped.
    pub fn to_skeletal(&self, skeleton: &Skeleton, missing: &mut dyn FnMut(&str)) -> SkeletalClip {
        let mut joint_tracks = Vec::new();
        for (bone, tracks) in &self.bones {
            let Some(joint) = skeleton.joint_index(bone) else {
                missing(bone);
                continue;
            };
            let rest = &skeleton.rest_poses[joint];
            let how = tracks.interpolation;
            if !tracks.rotate.is_empty() {
                let mut previous: Option<[f32; 4]> = None;
                let keys = tracks
                    .rotate
                    .iter()
                    .map(|&(t, degrees)| {
                        let turn = quat_from_axis_angle([0.0, 0.0, 1.0], degrees.to_radians());
                        let mut q = quat_mul(&rest.rotation, &turn);
                        // One hemisphere, so each span turns the short way
                        if let Some(p) = previous {
                            let dot: f32 = (0..4).map(|i| p[i] * q[i]).sum();
                            if dot < 0.0 {
                                q = q.map(|c| -c);
                            }
                        }
                        previous = Some(q);
                        Key::new(t, Quat(q))
                    })
                    .collect();
                joint_tracks.push(JointTrack {
                    joint_index: joint,
                    curve: JointCurve::Rotation(Track::new(how, keys)),
                });
            }
            if !tracks.translate.is_empty() {
                let r = rest.translation;
                let keys = tracks
                    .translate
                    .iter()
                    .map(|&(t, [x, y])| Key::new(t, [r[0] + x, r[1] + y, r[2]]))
                    .collect();
                joint_tracks.push(JointTrack {
                    joint_index: joint,
                    curve: JointCurve::Translation(Track::new(how, keys)),
                });
            }
            if !tracks.scale.is_empty() {
                let s = rest.scale;
                let keys = tracks
                    .scale
                    .iter()
                    .map(|&(t, [x, y])| Key::new(t, [s[0] * x, s[1] * y, s[2]]))
                    .collect();
                joint_tracks.push(JointTrack {
                    joint_index: joint,
                    curve: JointCurve::Scale(Track::new(how, keys)),
                });
            }
        }
        SkeletalClip {
            name: self.name.clone(),
            duration: self.duration,
            joint_tracks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_rig::skeletal_clip::JointSample;
    use flint_rig::skeleton::JointPose;

    const WALK: &str = r#"
[clip.walk]
interpolation = "smooth"
events = [{ time = 0.4, name = "footstep" }, { time = 0.0, name = "footstep" }]

[clip.walk.bones.thigh]
rotate = [[0.0, 30.0], [0.4, -30.0], [0.8, 30.0]]

[clip.walk.bones.hip]
interpolation = "linear"
translate = [[0.0, 0.0, 0.0], [0.2, 0.0, 0.1]]
"#;

    #[test]
    fn a_file_reads_its_clips_events_and_tracks() {
        let clips = parse(WALK).unwrap();
        let walk = &clips[0];
        assert_eq!(walk.name, "walk");
        assert_eq!(walk.duration, 0.8, "the last key's time");
        let times: Vec<f64> = walk.events.iter().map(|e| e.time).collect();
        assert_eq!(times, [0.0, 0.4], "sorted");
        assert_eq!(
            walk.bones["thigh"].interpolation,
            Interpolation::CubicSpline
        );
        assert_eq!(walk.bones["hip"].interpolation, Interpolation::Linear);
        assert_eq!(walk.bones["hip"].translate[1], (0.2, [0.0, 0.1]));
    }

    #[test]
    fn a_bad_key_names_where_it_is() {
        let err = parse("[clip.run.bones.shin]\nrotate = [[0.0, 1.0, 2.0]]\n").unwrap_err();
        assert!(err.contains("clip `run`, bone `shin`"), "{err}");
        let err = parse("[clip.run]\ninterpolation = \"bouncy\"\n").unwrap_err();
        assert!(err.contains("bouncy"), "{err}");
    }

    #[test]
    fn keys_fold_into_the_setup_pose() {
        let rest = |x: f32, deg: f32| JointPose {
            translation: [x, 0.0, 0.0],
            rotation: quat_from_axis_angle([0.0, 0.0, 1.0], deg.to_radians()),
            scale: [1.0; 3],
        };
        let skeleton = Skeleton::from_rest(
            vec!["hip".into(), "thigh".into()],
            vec![None, Some(0)],
            vec![None, None],
            vec![rest(0.0, 0.0), rest(1.0, 90.0)],
        );
        let clip = parse(WALK).unwrap().remove(0);
        let mut missing = Vec::new();
        let skeletal = clip.to_skeletal(&skeleton, &mut |b| missing.push(b.to_string()));
        assert!(missing.is_empty());
        let thigh = skeletal
            .joint_tracks
            .iter()
            .find(|t| t.joint_index == 1)
            .unwrap();
        // At 0 the thigh is its setup 90 degrees turned 30 more: 120
        let JointSample::Rotation(q) = thigh.sample(0.0) else {
            panic!()
        };
        let want = quat_from_axis_angle([0.0, 0.0, 1.0], 120f32.to_radians());
        let dot: f32 = (0..4).map(|i| q[i] * want[i]).sum();
        assert!(dot.abs() > 0.9999, "{q:?}");
        let hip = skeletal
            .joint_tracks
            .iter()
            .find(|t| t.joint_index == 0)
            .unwrap();
        let JointSample::Translation(at) = hip.sample(0.1) else {
            panic!()
        };
        assert!((at[1] - 0.05).abs() < 1e-6, "{at:?}");
        // A bone the rig hasn't is told
        let other = parse("[clip.x.bones.tail]\nrotate = [[0.0, 1.0]]\n")
            .unwrap()
            .remove(0);
        other.to_skeletal(&skeleton, &mut |b| missing.push(b.to_string()));
        assert_eq!(missing, ["tail"]);
    }
}
