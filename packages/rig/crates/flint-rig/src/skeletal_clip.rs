//! Skeletal animation clip — per-joint keyframe tracks with quaternion rotation
//!
//! A joint's translation and scale are the animation core's vec3 tracks and
//! its rotation a quaternion track (`flint_animation::track`, #1664): one
//! sampler for property, node and skeletal clips.

use crate::skeleton::JointPose;
use flint_animation::clip::Interpolation;
use flint_animation::track::{make_rotation_track_continuous, Key, Quat, Track};

/// Which joint property a track animates
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JointProperty {
    Translation,
    Rotation,
    Scale,
}

/// A joint's (or a node's) keys for one property, in that property's type.
#[derive(Debug, Clone, PartialEq)]
pub enum JointCurve {
    Translation(Track<[f32; 3]>),
    Rotation(Track<Quat>),
    Scale(Track<[f32; 3]>),
}

/// A [`JointCurve`]'s value at one time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JointSample {
    Translation([f32; 3]),
    /// `[x, y, z, w]`
    Rotation([f32; 4]),
    Scale([f32; 3]),
}

impl JointSample {
    /// Put the sampled property into `pose`, leaving its others.
    pub fn write_to(self, pose: &mut JointPose) {
        match self {
            JointSample::Translation(t) => pose.translation = t,
            JointSample::Rotation(r) => pose.rotation = r,
            JointSample::Scale(s) => pose.scale = s,
        }
    }
}

impl JointCurve {
    pub fn property(&self) -> JointProperty {
        match self {
            JointCurve::Translation(_) => JointProperty::Translation,
            JointCurve::Rotation(_) => JointProperty::Rotation,
            JointCurve::Scale(_) => JointProperty::Scale,
        }
    }

    pub fn interpolation(&self) -> Interpolation {
        match self {
            JointCurve::Translation(t) | JointCurve::Scale(t) => t.interpolation,
            JointCurve::Rotation(t) => t.interpolation,
        }
    }

    pub fn sample(&self, time: f64) -> JointSample {
        match self {
            JointCurve::Translation(t) => JointSample::Translation(t.sample(time)),
            JointCurve::Rotation(t) => JointSample::Rotation(t.sample(time).0),
            JointCurve::Scale(t) => JointSample::Scale(t.sample(time)),
        }
    }

    /// The earliest key's time.
    pub fn start(&self) -> Option<f64> {
        match self {
            JointCurve::Translation(t) | JointCurve::Scale(t) => t.start(),
            JointCurve::Rotation(t) => t.start(),
        }
    }

    /// Move every key `by` seconds.
    pub fn shift(&mut self, by: f64) {
        match self {
            JointCurve::Translation(t) | JointCurve::Scale(t) => t.shift(by),
            JointCurve::Rotation(t) => t.shift(by),
        }
    }

    /// A glTF channel's keys as a curve. A rotation is made
    /// hemisphere-continuous; a cubic channel the importer found no tangents
    /// for (it warns, and reads it as linear) blends linearly, as the joint
    /// sampler did before #1664. A key with too few values is dropped.
    pub fn from_imported(
        property: &flint_import::JointProperty,
        interpolation: &str,
        keys: &[flint_import::ImportedKeyframe],
    ) -> Self {
        let mut interpolation = match interpolation {
            "STEP" => Interpolation::Step,
            "CUBICSPLINE" => Interpolation::CubicSpline,
            _ => Interpolation::Linear,
        };
        fn typed<const N: usize>(keys: &[flint_import::ImportedKeyframe]) -> Vec<Key<[f32; N]>> {
            let arr = |v: &[f32]| <[f32; N]>::try_from(v.get(..N)?).ok();
            keys.iter()
                .filter_map(|k| {
                    Some(Key {
                        time: k.time as f64,
                        value: arr(&k.value)?,
                        in_tangent: arr(&k.in_tangent),
                        out_tangent: arr(&k.out_tangent),
                    })
                })
                .collect()
        }
        let untangented = |n: usize| {
            keys.iter()
                .any(|k| k.in_tangent.len() < n || k.out_tangent.len() < n)
        };
        match property {
            flint_import::JointProperty::Translation | flint_import::JointProperty::Scale => {
                if interpolation == Interpolation::CubicSpline && untangented(3) {
                    interpolation = Interpolation::Linear;
                }
                let track = Track::new(interpolation, typed::<3>(keys));
                match property {
                    flint_import::JointProperty::Scale => JointCurve::Scale(track),
                    _ => JointCurve::Translation(track),
                }
            }
            flint_import::JointProperty::Rotation => {
                if interpolation == Interpolation::CubicSpline && untangented(4) {
                    interpolation = Interpolation::Linear;
                }
                let mut keys: Vec<Key<Quat>> =
                    typed::<4>(keys).into_iter().map(|k| k.map(Quat)).collect();
                make_rotation_track_continuous(&mut keys);
                JointCurve::Rotation(Track::new(interpolation, keys))
            }
        }
    }
}

/// A single track targeting one joint's property (translation, rotation, or scale)
#[derive(Debug, Clone, PartialEq)]
pub struct JointTrack {
    pub joint_index: usize,
    pub curve: JointCurve,
}

impl JointTrack {
    pub fn property(&self) -> JointProperty {
        self.curve.property()
    }

    pub fn sample(&self, time: f64) -> JointSample {
        self.curve.sample(time)
    }

    /// A translation track: `(time, [x, y, z])` keys.
    pub fn translation(
        joint_index: usize,
        interpolation: Interpolation,
        keys: &[(f64, [f32; 3])],
    ) -> Self {
        let keys = keys.iter().map(|&(t, v)| Key::new(t, v)).collect();
        Self {
            joint_index,
            curve: JointCurve::Translation(Track::new(interpolation, keys)),
        }
    }
}

/// Slide a clip's keys so its earliest one is at 0, and return the clip's
/// length from there (`end` is its last key's time as the file wrote it).
///
/// A glTF clip's keys need not start at 0. Blender writes frame N at N / fps,
/// so an action on frames 1..250 (every Mixamo clip through Blender) has its
/// first key at 1/30 s. The sampler clamps before the first key, so playback
/// from 0 held the first pose for that long (#872): a `--frame-step` capture
/// drew the same pose on frames 0 and 1 while physics moved, and every loop
/// paused on its seam. A clip plays from its first key instead, as Blender's
/// "slide to zero" export would have written it. Every track moves by the same
/// amount, so they stay in step with each other. A clip already at 0 is
/// untouched.
pub(crate) fn slide_to_first_key<'a>(
    curves: impl IntoIterator<Item = &'a mut JointCurve>,
    end: f64,
) -> f64 {
    let mut curves: Vec<&mut JointCurve> = curves.into_iter().collect();
    let start = curves
        .iter()
        .filter_map(|c| c.start())
        .fold(f64::INFINITY, f64::min);
    if !(start.is_finite() && start > 0.0) {
        return end;
    }
    for curve in &mut curves {
        curve.shift(-start);
    }
    (end - start).max(0.0)
}

/// A complete skeletal animation clip with per-joint tracks
#[derive(Debug, Clone)]
pub struct SkeletalClip {
    pub name: String,
    pub duration: f64,
    pub joint_tracks: Vec<JointTrack>,
}

impl SkeletalClip {
    /// Convert from imported glTF data. The clip starts at its first key
    /// (`slide_to_first_key`), so its `duration` is from there to its last.
    pub fn from_imported(imported: &flint_import::ImportedSkeletalClip) -> Self {
        let mut joint_tracks: Vec<JointTrack> = imported
            .channels
            .iter()
            .map(|ch| JointTrack {
                joint_index: ch.joint_index,
                curve: JointCurve::from_imported(&ch.property, &ch.interpolation, &ch.keyframes),
            })
            .collect();
        let duration = slide_to_first_key(
            joint_tracks.iter_mut().map(|t| &mut t.curve),
            imported.duration as f64,
        );

        Self {
            name: imported.name.clone(),
            duration,
            joint_tracks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clip as Blender writes an action on frames 1..4 at 30 fps: the
    /// first key at 1/30 s, not 0.
    fn from_frame_one() -> flint_import::ImportedSkeletalClip {
        let key = |frame: f32, x: f32| flint_import::ImportedKeyframe {
            time: frame / 30.0,
            value: vec![x, 0.0, 0.0],
            in_tangent: Vec::new(),
            out_tangent: Vec::new(),
        };
        flint_import::ImportedSkeletalClip {
            name: "walk".into(),
            duration: 4.0 / 30.0,
            channels: vec![
                flint_import::ImportedChannel {
                    joint_index: 0,
                    property: flint_import::JointProperty::Translation,
                    interpolation: "LINEAR".into(),
                    keyframes: vec![key(1.0, 0.0), key(2.0, 1.0), key(4.0, 3.0)],
                },
                // A second track that starts a frame later keeps its place
                flint_import::ImportedChannel {
                    joint_index: 1,
                    property: flint_import::JointProperty::Translation,
                    interpolation: "LINEAR".into(),
                    keyframes: vec![key(2.0, 5.0), key(4.0, 7.0)],
                },
            ],
        }
    }

    #[test]
    fn a_clip_starts_at_its_first_key() {
        let clip = SkeletalClip::from_imported(&from_frame_one());
        let first: Vec<f64> = clip
            .joint_tracks
            .iter()
            .map(|t| t.curve.start().unwrap())
            .collect();
        assert_eq!(first[0], 0.0);
        assert!((first[1] - 1.0 / 30.0).abs() < 1e-6, "{first:?}");
        assert!(
            (clip.duration - 3.0 / 30.0).abs() < 1e-6,
            "{}",
            clip.duration
        );
    }

    /// #872: the pose one 1/48 s step in is not the pose at 0. Before the
    /// slide, both sampled before the first key and drew the same pose.
    #[test]
    fn the_first_step_moves() {
        let clip = SkeletalClip::from_imported(&from_frame_one());
        let track = &clip.joint_tracks[0];
        let x = |t: f64| match track.sample(t) {
            JointSample::Translation(v) => v[0],
            other => panic!("{other:?}"),
        };
        assert_eq!(x(0.0), 0.0);
        assert!(x(1.0 / 48.0) > 0.5, "{}", x(1.0 / 48.0));
    }

    #[test]
    fn a_clip_already_at_zero_is_untouched() {
        let mut imported = from_frame_one();
        for ch in &mut imported.channels {
            for kf in &mut ch.keyframes {
                kf.time -= 1.0 / 30.0;
            }
        }
        imported.duration = 3.0 / 30.0;
        let clip = SkeletalClip::from_imported(&imported);
        for (ch, track) in imported.channels.iter().zip(&clip.joint_tracks) {
            let JointCurve::Translation(track) = &track.curve else {
                panic!("{track:?}");
            };
            for (a, b) in ch.keyframes.iter().zip(&track.keys) {
                assert_eq!(a.time as f64, b.time);
            }
        }
        assert_eq!(clip.duration, imported.duration as f64);
    }
}
