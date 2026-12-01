//! Node-level animation clip — per-node keyframe tracks for transform animation
//!
//! Mirrors the skeletal clip types but targets named scene-graph nodes instead of
//! skeleton joints. Used for glTF node animations where entire objects move/rotate
//! via their transforms (as opposed to vertex skinning).

use crate::skeletal_clip::{slide_to_first_key, JointCurve};

/// A single track targeting one node's property (translation, rotation, or scale)
#[derive(Debug, Clone)]
pub struct NodeTrack {
    pub node_name: String,
    /// The node's keys for one property: a joint track's type, and sampler
    pub curve: JointCurve,
}

/// A complete node-level animation clip with per-node tracks
#[derive(Debug, Clone)]
pub struct NodeClip {
    pub name: String,
    pub duration: f64,
    pub node_tracks: Vec<NodeTrack>,
}

impl NodeClip {
    /// Convert from imported glTF node animation data. The clip starts at its
    /// first key, as a skeletal clip does (`slide_to_first_key`, #872): one
    /// glTF animation can drive joints and plain nodes, and the two halves
    /// must stay in step.
    pub fn from_imported(imported: &flint_import::ImportedNodeClip) -> Self {
        let mut node_tracks: Vec<NodeTrack> = imported
            .channels
            .iter()
            .map(|ch| NodeTrack {
                node_name: ch.node_name.clone(),
                curve: JointCurve::from_imported(&ch.property, &ch.interpolation, &ch.keyframes),
            })
            .collect();
        let duration = slide_to_first_key(
            node_tracks.iter_mut().map(|t| &mut t.curve),
            imported.duration as f64,
        );

        Self {
            name: imported.name.clone(),
            duration,
            node_tracks,
        }
    }
}
