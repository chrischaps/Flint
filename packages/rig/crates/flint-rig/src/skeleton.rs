//! Runtime skeleton representation with joint hierarchy and bone matrix computation

/// A single joint's local-space pose (translation, rotation, scale)
#[derive(Debug, Clone, PartialEq)]
pub struct JointPose {
    pub translation: [f32; 3],
    pub rotation: [f32; 4], // quaternion xyzw
    pub scale: [f32; 3],
}

impl Default for JointPose {
    fn default() -> Self {
        Self {
            translation: [0.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0], // identity quaternion
            scale: [1.0, 1.0, 1.0],
        }
    }
}

/// Runtime skeleton with joint hierarchy, inverse bind matrices, and computed bone matrices.
///
/// The bone matrix pipeline:
/// 1. Animation writes into `local_poses` (per-joint TRS)
/// 2. `compute_bone_matrices()` walks the hierarchy root-to-leaf
/// 3. Accumulates `global[i] = global[parent[i]] * local_to_mat4(local_poses[i])`
/// 4. Final: `bone_matrices[i] = global[i] * inverse_bind_matrices[i]`
/// 5. `bone_matrices` is uploaded to GPU for vertex skinning
#[derive(Clone, Debug)]
pub struct Skeleton {
    pub joint_names: Vec<String>,
    pub parents: Vec<Option<usize>>,
    pub inverse_bind_matrices: Vec<[[f32; 4]; 4]>,
    /// Per joint, the non-joint glTF nodes between it and its parent (or
    /// the scene root), applied before its local pose; `None` is identity.
    /// A Mixamo `Armature` node's centimetre scale and Z-up turn ride here
    /// (`flint_import::ImportedJoint::parent_offset`, #294).
    pub parent_offsets: Vec<Option<[[f32; 4]; 4]>>,
    pub local_poses: Vec<JointPose>,
    /// Rest (bind) local poses — the reference for additive layers
    pub rest_poses: Vec<JointPose>,
    /// GPU-ready bone matrices (global * inverse_bind)
    pub bone_matrices: Vec<[[f32; 4]; 4]>,
    /// Model-space joint globals from the last pose computation
    /// (bone_probe reads these — e.g. a camera following an "eye" joint)
    pub global_matrices: Vec<[[f32; 4]; 4]>,
    /// The local poses the last pose computation composed, layers and
    /// joint offsets included (`local_poses` is restored to the pre-layer
    /// pose after it): what a bone rig writes onto its bones (#1625,
    /// [`crate::bones::write_pose`]). Empty until the first computation.
    pub posed: Vec<JointPose>,
}

impl Skeleton {
    /// A skeleton from its joints' names, parents (parents first), parent
    /// offsets and rest poses (#1625: a [`crate::bones::BoneRig`]'s). Each
    /// joint's inverse bind is the inverse of its rest's model-space matrix,
    /// so the rest pose's bone matrices are the identity.
    pub fn from_rest(
        joint_names: Vec<String>,
        parents: Vec<Option<usize>>,
        parent_offsets: Vec<Option<[[f32; 4]; 4]>>,
        rest_poses: Vec<JointPose>,
    ) -> Self {
        let count = joint_names.len();
        let mut skeleton = Self {
            joint_names,
            parents,
            inverse_bind_matrices: vec![IDENTITY_4X4; count],
            parent_offsets,
            local_poses: rest_poses.clone(),
            rest_poses,
            bone_matrices: vec![IDENTITY_4X4; count],
            global_matrices: vec![IDENTITY_4X4; count],
            posed: Vec::new(),
        };
        skeleton.compute_bone_matrices();
        skeleton.inverse_bind_matrices = skeleton
            .global_matrices
            .iter()
            .map(|m| {
                flint_core::projection::mat4_inverse_f64(m)
                    .map(|inv| inv.map(|col| col.map(|v| v as f32)))
                    .unwrap_or(IDENTITY_4X4)
            })
            .collect();
        skeleton.compute_bone_matrices();
        skeleton
    }

    /// Create a new skeleton from imported data
    pub fn from_imported(imported: &flint_import::ImportedSkeleton) -> Self {
        let joint_count = imported.joints.len();

        let joint_names: Vec<String> = imported.joints.iter().map(|j| j.name.clone()).collect();
        let parents: Vec<Option<usize>> = imported.joints.iter().map(|j| j.parent).collect();
        let inverse_bind_matrices: Vec<[[f32; 4]; 4]> = imported
            .joints
            .iter()
            .map(|j| j.inverse_bind_matrix)
            .collect();
        let parent_offsets = imported.joints.iter().map(|j| j.parent_offset).collect();
        // Seed the pose buffer from the joints' REST transforms, not
        // identity: clips only overwrite the properties they animate, so
        // an unanimated joint must hold its bind-local transform — with
        // identity it collapses onto its parent (sparse clips made every
        // un-keyed limb fold into the body).
        let rest_poses: Vec<JointPose> = imported
            .joints
            .iter()
            .map(|j| JointPose {
                translation: j.rest_translation,
                rotation: j.rest_rotation,
                scale: j.rest_scale,
            })
            .collect();
        let local_poses = rest_poses.clone();
        let bone_matrices = vec![IDENTITY_4X4; joint_count];
        let global_matrices = vec![IDENTITY_4X4; joint_count];

        Self {
            joint_names,
            parents,
            inverse_bind_matrices,
            parent_offsets,
            local_poses,
            rest_poses,
            bone_matrices,
            global_matrices,
            posed: Vec::new(),
        }
    }

    /// Model-space position of a joint after the last `compute_bone_matrices`.
    pub fn joint_position(&self, name: &str) -> Option<[f32; 3]> {
        let i = self.joint_names.iter().position(|n| n == name)?;
        let m = self.global_matrices.get(i)?;
        Some([m[3][0], m[3][1], m[3][2]])
    }

    pub fn joint_count(&self) -> usize {
        self.joint_names.len()
    }

    /// Index of a joint by name
    pub fn joint_index(&self, name: &str) -> Option<usize> {
        self.joint_names.iter().position(|n| n == name)
    }

    /// Per-joint mask that is `true` for `root_name` and every joint
    /// beneath it. `None` if the joint doesn't exist. A single forward
    /// pass suffices because joints are topologically ordered.
    pub fn subtree_mask(&self, root_name: &str) -> Option<Vec<bool>> {
        let root = self.joint_index(root_name)?;
        let mut mask = vec![false; self.joint_count()];
        for i in 0..mask.len() {
            mask[i] = i == root || self.parents[i].map(|p| mask[p]).unwrap_or(false);
        }
        Some(mask)
    }

    /// Compute final bone matrices by walking the hierarchy root-to-leaf.
    ///
    /// glTF guarantees that joint arrays are in topological order (parents before children),
    /// so a single forward pass suffices.
    pub fn compute_bone_matrices(&mut self) {
        let poses = std::mem::take(&mut self.local_poses);
        self.compute_bone_matrices_from(&poses);
        self.local_poses = poses;
    }

    /// [`Self::compute_bone_matrices`] from `poses` in place of
    /// `local_poses`, which it leaves alone: what two-bone IK on the skin
    /// (#2363) draws, a solved copy of the composed pose.
    pub fn compute_bone_matrices_from(&mut self, poses: &[JointPose]) {
        let count = self.joint_count();

        for (i, pose) in poses.iter().enumerate().take(count) {
            let mut local = pose_to_mat4(pose);
            if let Some(offset) = self.parent_offsets.get(i).copied().flatten() {
                local = mat4_mul(&offset, &local);
            }

            self.global_matrices[i] = match self.parents[i] {
                Some(parent_idx) => mat4_mul(&self.global_matrices[parent_idx], &local),
                None => local,
            };

            self.bone_matrices[i] =
                mat4_mul(&self.global_matrices[i], &self.inverse_bind_matrices[i]);
        }
    }
}

const IDENTITY_4X4: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// Convert a JointPose (TRS) to a column-major 4x4 matrix
fn pose_to_mat4(pose: &JointPose) -> [[f32; 4]; 4] {
    let [tx, ty, tz] = pose.translation;
    let [qx, qy, qz, qw] = pose.rotation;
    let [sx, sy, sz] = pose.scale;

    // Rotation matrix from quaternion
    let x2 = qx + qx;
    let y2 = qy + qy;
    let z2 = qz + qz;
    let xx = qx * x2;
    let xy = qx * y2;
    let xz = qx * z2;
    let yy = qy * y2;
    let yz = qy * z2;
    let zz = qz * z2;
    let wx = qw * x2;
    let wy = qw * y2;
    let wz = qw * z2;

    // Column-major: m[col][row]
    [
        [(1.0 - (yy + zz)) * sx, (xy + wz) * sx, (xz - wy) * sx, 0.0],
        [(xy - wz) * sy, (1.0 - (xx + zz)) * sy, (yz + wx) * sy, 0.0],
        [(xz + wy) * sz, (yz - wx) * sz, (1.0 - (xx + yy)) * sz, 0.0],
        [tx, ty, tz, 1.0],
    ]
}

/// Multiply two column-major 4x4 matrices
fn mat4_mul(a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut out = [[0.0f32; 4]; 4];
    for col in 0..4 {
        for row in 0..4 {
            out[col][row] = (0..4).map(|k| a[k][row] * b[col][k]).sum();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_pose_produces_identity_matrix() {
        let pose = JointPose::default();
        let m = pose_to_mat4(&pose);
        for col in 0..4 {
            for row in 0..4 {
                let expected = if col == row { 1.0 } else { 0.0 };
                assert!(
                    (m[col][row] - expected).abs() < 1e-6,
                    "m[{}][{}] = {}, expected {}",
                    col,
                    row,
                    m[col][row],
                    expected
                );
            }
        }
    }

    #[test]
    fn translation_pose_sets_last_column() {
        let pose = JointPose {
            translation: [3.0, 5.0, 7.0],
            ..Default::default()
        };
        let m = pose_to_mat4(&pose);
        assert!((m[3][0] - 3.0).abs() < 1e-6);
        assert!((m[3][1] - 5.0).abs() < 1e-6);
        assert!((m[3][2] - 7.0).abs() < 1e-6);
        assert!((m[3][3] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn scale_pose_scales_diagonal() {
        let pose = JointPose {
            scale: [2.0, 3.0, 4.0],
            ..Default::default()
        };
        let m = pose_to_mat4(&pose);
        assert!((m[0][0] - 2.0).abs() < 1e-6);
        assert!((m[1][1] - 3.0).abs() < 1e-6);
        assert!((m[2][2] - 4.0).abs() < 1e-6);
    }

    #[test]
    fn bone_matrix_identity_skeleton() {
        // A two-joint skeleton where joint 1 is child of joint 0
        // With identity poses and identity IBMs, bone matrices should be identity
        let imported = flint_import::ImportedSkeleton {
            name: "test".to_string(),
            joints: vec![
                flint_import::ImportedJoint {
                    name: "root".to_string(),
                    index: 0,
                    parent: None,
                    inverse_bind_matrix: IDENTITY_4X4,
                    rest_translation: [0.0, 0.0, 0.0],
                    rest_rotation: [0.0, 0.0, 0.0, 1.0],
                    rest_scale: [1.0, 1.0, 1.0],
                    parent_offset: None,
                },
                flint_import::ImportedJoint {
                    name: "child".to_string(),
                    index: 1,
                    parent: Some(0),
                    inverse_bind_matrix: IDENTITY_4X4,
                    rest_translation: [0.0, 0.0, 0.0],
                    rest_rotation: [0.0, 0.0, 0.0, 1.0],
                    rest_scale: [1.0, 1.0, 1.0],
                    parent_offset: None,
                },
            ],
        };

        let mut skel = Skeleton::from_imported(&imported);
        skel.compute_bone_matrices();

        for (i, bm) in skel.bone_matrices.iter().enumerate() {
            for col in 0..4 {
                for row in 0..4 {
                    let expected = if col == row { 1.0 } else { 0.0 };
                    assert!(
                        (bm[col][row] - expected).abs() < 1e-5,
                        "bone_matrices[{}][{}][{}] = {}, expected {}",
                        i,
                        col,
                        row,
                        bm[col][row],
                        expected
                    );
                }
            }
        }
    }

    #[test]
    fn bone_matrix_with_translation() {
        // Root translated by (1,0,0), child translated by (0,2,0) relative to root
        // With identity IBMs, child's global should be (1,2,0)
        let imported = flint_import::ImportedSkeleton {
            name: "test".to_string(),
            joints: vec![
                flint_import::ImportedJoint {
                    name: "root".to_string(),
                    index: 0,
                    parent: None,
                    inverse_bind_matrix: IDENTITY_4X4,
                    rest_translation: [0.0, 0.0, 0.0],
                    rest_rotation: [0.0, 0.0, 0.0, 1.0],
                    rest_scale: [1.0, 1.0, 1.0],
                    parent_offset: None,
                },
                flint_import::ImportedJoint {
                    name: "child".to_string(),
                    index: 1,
                    parent: Some(0),
                    inverse_bind_matrix: IDENTITY_4X4,
                    rest_translation: [0.0, 0.0, 0.0],
                    rest_rotation: [0.0, 0.0, 0.0, 1.0],
                    rest_scale: [1.0, 1.0, 1.0],
                    parent_offset: None,
                },
            ],
        };

        let mut skel = Skeleton::from_imported(&imported);
        skel.local_poses[0].translation = [1.0, 0.0, 0.0];
        skel.local_poses[1].translation = [0.0, 2.0, 0.0];
        skel.compute_bone_matrices();

        // Root bone matrix should have translation (1,0,0)
        assert!((skel.bone_matrices[0][3][0] - 1.0).abs() < 1e-5);
        assert!((skel.bone_matrices[0][3][1] - 0.0).abs() < 1e-5);

        // Child bone matrix should have translation (1,2,0) — accumulated from parent
        assert!((skel.bone_matrices[1][3][0] - 1.0).abs() < 1e-5);
        assert!((skel.bone_matrices[1][3][1] - 2.0).abs() < 1e-5);
    }

    #[test]
    fn from_imported_seeds_rest_pose_not_identity() {
        // Sparse clips only overwrite the properties they animate — an
        // unanimated joint must hold its REST local transform. Seeding
        // identity collapses it onto its parent (regression: the seated
        // body's legs folded into the pelvis in the player).
        let imported = flint_import::ImportedSkeleton {
            name: "test".to_string(),
            joints: vec![flint_import::ImportedJoint {
                name: "hip".to_string(),
                index: 0,
                parent: None,
                inverse_bind_matrix: IDENTITY_4X4,
                rest_translation: [0.13, 0.0, -0.05],
                rest_rotation: [0.0, 0.0, 0.0, 1.0],
                rest_scale: [1.0, 1.0, 1.0],
                parent_offset: None,
            }],
        };
        let skel = Skeleton::from_imported(&imported);
        assert_eq!(skel.local_poses[0].translation, [0.13, 0.0, -0.05]);
    }

    #[test]
    fn subtree_mask_includes_root_and_descendants_only() {
        let skel = Skeleton {
            joint_names: vec![
                "root".into(),
                "hips".into(),
                "head".into(),
                "star".into(),
                "leg".into(),
            ],
            parents: vec![None, Some(0), Some(1), Some(2), Some(1)],
            inverse_bind_matrices: vec![IDENTITY_4X4; 5],
            parent_offsets: vec![None; 5],
            local_poses: vec![JointPose::default(); 5],
            rest_poses: vec![JointPose::default(); 5],
            bone_matrices: vec![IDENTITY_4X4; 5],
            global_matrices: vec![IDENTITY_4X4; 5],
            posed: Vec::new(),
        };
        assert_eq!(
            skel.subtree_mask("head").unwrap(),
            vec![false, false, true, true, false]
        );
        assert_eq!(skel.subtree_mask("root").unwrap(), vec![true; 5]);
        assert!(skel.subtree_mask("nope").is_none());
    }

    /// The Mixamo YBot keeps its root joint under an `Armature` node
    /// (scale 0.01, +90 degrees about X) that its inverse bind matrices are
    /// written against. Posed without that node, every bone was 100 times
    /// too large and lying down, so the tavern's NPCs needed a 0.015 scale
    /// to look right while animated and were 3 cm tall at rest (#294).
    #[test]
    fn mixamo_armature_node_is_part_of_the_pose() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../../tests/fixtures/scenes/models/YBotWithIdle.glb"
        );
        let import = flint_import::import_gltf(path).expect("YBotWithIdle.glb imports");
        let mut skel = Skeleton::from_imported(&import.skeletons[0]);
        let hips = skel.joint_index("mixamorig:Hips").unwrap();
        assert!(
            skel.parent_offsets[hips].is_some(),
            "Armature rides on Hips"
        );
        skel.compute_bone_matrices();

        // The rest pose is the bind pose: every bone matrix is identity, so
        // an animated figure is as large as the mesh, which is metre-scale.
        for (i, bone) in skel.bone_matrices.iter().enumerate() {
            for (col, column) in bone.iter().enumerate() {
                for (row, value) in column.iter().enumerate() {
                    let want = if col == row { 1.0 } else { 0.0 };
                    assert!(
                        (value - want).abs() < 1e-3,
                        "{}: bone[{col}][{row}] = {value}",
                        skel.joint_names[i],
                    );
                }
            }
        }
        // Hips about a metre up, standing on Y.
        let [x, y, z] = skel.joint_position("mixamorig:Hips").unwrap();
        assert!((0.9..1.1).contains(&y), "hips at y = {y}");
        assert!(x.abs() < 0.05 && z.abs() < 0.05, "hips at ({x}, {z})");
    }
}
