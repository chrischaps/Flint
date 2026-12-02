//! A `sprite_mesh`'s grid, on the CPU: its vertices in the mesh entity's
//! frame, each weighted to the bones along the sprite's width.
//!
//! Bone `i` owns the width from `joints[i]` to `joints[i + 1]`. Across
//! each joint, over `blend` of the width centred on it, a vertex's weight
//! passes from the bone before to the bone after along a smoothstep: two
//! bones, never more, so the skin is the plain two-bone blend a joint wants
//! and the bend has no corner. Bone `i` is bound at its joint on the
//! sprite's centre line, unturned: the setup the scene's bones are placed
//! in, so a bone turned from there bends the sprite about that point.

use flint_ecs::{ComponentView, FlintWorld};

/// The most bones a mesh follows (its skin's palette).
pub const MAX_BONES: usize = 16;

/// A `sprite_mesh` as its component wrote it.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshSpec {
    pub texture: String,
    pub width: f32,
    pub height: f32,
    pub anchor: [f32; 2],
    pub columns: u32,
    pub rows: u32,
    pub bones: Vec<String>,
    /// One a bone, each in 0-1 along the width, rising.
    pub joints: Vec<f32>,
    pub blend: f32,
    pub layer: i32,
    pub tint: [f32; 4],
}

/// One vertex of the grid: 48 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Default)]
#[cfg_attr(feature = "render", derive(bytemuck::Pod, bytemuck::Zeroable))]
pub struct Vertex2d {
    /// In the mesh entity's frame.
    pub position: [f32; 2],
    pub uv: [f32; 2],
    pub joints: [u32; 4],
    pub weights: [f32; 4],
}

impl MeshSpec {
    /// The component's fields; `None` with no bone named.
    pub fn read(view: &ComponentView<'_>) -> Option<Self> {
        let strings = |field: &str| -> Vec<String> {
            view.raw(field)
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        let bones = strings("bones");
        if bones.is_empty() {
            return None;
        }
        let mut joints: Vec<f32> = view
            .raw("joints")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(flint_core::toml_util::toml_f32)
                    .collect()
            })
            .unwrap_or_default();
        // Unwritten joints share the width evenly
        if joints.len() != bones.len() {
            joints = (0..bones.len())
                .map(|i| i as f32 / bones.len() as f32)
                .collect();
        }
        let bones: Vec<String> = bones.into_iter().take(MAX_BONES).collect();
        joints.truncate(bones.len());
        Some(Self {
            texture: view.str("texture", "").to_string(),
            width: view.f32("width", 1.0),
            height: view.f32("height", 1.0),
            anchor: [view.f32("anchor_x", 0.0), view.f32("anchor_y", 0.5)],
            columns: view.i64("columns", 16).clamp(1, 256) as u32,
            rows: view.i64("rows", 2).clamp(1, 64) as u32,
            bones,
            joints,
            blend: view.f32("blend", 0.15).max(0.0),
            layer: view.i64("layer", 0) as i32,
            tint: view.vec4("tint", [1.0; 4]),
        })
    }

    /// Bone `i`'s bind point in the mesh's frame: its joint on the centre
    /// line.
    pub fn bind_point(&self, i: usize) -> [f32; 2] {
        [
            (self.joints[i] - self.anchor[0]) * self.width,
            (0.5 - self.anchor[1]) * self.height,
        ]
    }

    /// The bones (two at most) and weights at `u` (0-1 along the width).
    pub fn weights_at(&self, u: f32) -> ([u32; 4], [f32; 4]) {
        let n = self.joints.len();
        // The bone whose span holds u
        let owner = (1..n)
            .take_while(|&i| u >= self.joints[i])
            .last()
            .unwrap_or(0);
        let half = self.blend * 0.5;
        // The nearest joint (between owner-1/owner or owner/owner+1)
        for k in [owner, owner + 1] {
            if k == 0 || k >= n {
                continue;
            }
            // Never blend past the middle of a neighbouring span
            let span = (self.joints[k] - self.joints[k - 1])
                .min(self.joints.get(k + 1).copied().unwrap_or(1.0) - self.joints[k]);
            let half = half.min(span * 0.5);
            if half <= 0.0 {
                continue;
            }
            let from = self.joints[k] - half;
            if u >= from && u <= self.joints[k] + half {
                let t = ((u - from) / (2.0 * half)).clamp(0.0, 1.0);
                let after = t * t * (3.0 - 2.0 * t);
                return (
                    [k as u32 - 1, k as u32, 0, 0],
                    [1.0 - after, after, 0.0, 0.0],
                );
            }
        }
        ([owner as u32, 0, 0, 0], [1.0, 0.0, 0.0, 0.0])
    }

    /// The grid's vertices, row by row from the bottom, and its triangles.
    pub fn grid(&self) -> (Vec<Vertex2d>, Vec<u32>) {
        let (cols, rows) = (self.columns, self.rows);
        let mut vertices = Vec::with_capacity(((cols + 1) * (rows + 1)) as usize);
        for r in 0..=rows {
            let v = r as f32 / rows as f32;
            for c in 0..=cols {
                let u = c as f32 / cols as f32;
                let (joints, weights) = self.weights_at(u);
                vertices.push(Vertex2d {
                    position: [
                        (u - self.anchor[0]) * self.width,
                        (v - self.anchor[1]) * self.height,
                    ],
                    // The texture's top is its first row
                    uv: [u, 1.0 - v],
                    joints,
                    weights,
                });
            }
        }
        let mut indices = Vec::with_capacity((cols * rows * 6) as usize);
        let at = |c: u32, r: u32| r * (cols + 1) + c;
        for r in 0..rows {
            for c in 0..cols {
                let (a, b, d, e) = (at(c, r), at(c + 1, r), at(c, r + 1), at(c + 1, r + 1));
                indices.extend_from_slice(&[a, b, d, d, b, e]);
            }
        }
        (vertices, indices)
    }
}

/// The entity a mesh's bone name means: the nearest of that name in the
/// subtree of the mesh's parent (a character's own tail, not another's),
/// else the scene's entity of that name.
pub fn find_bone(
    world: &FlintWorld,
    mesh: flint_core::EntityId,
    name: &str,
) -> Option<flint_core::EntityId> {
    let mut scope = world.get_parent(mesh);
    while let Some(top) = scope {
        let mut stack = vec![top];
        while let Some(id) = stack.pop() {
            if id != mesh && world.get_name(id) == Some(name) {
                return Some(id);
            }
            stack.extend(world.children(id).iter().copied());
        }
        scope = world.get_parent(top);
    }
    world.get_id(name)
}

/// Bone `i`'s skin matrix: from the mesh's bind frame to the world as the
/// bone is now (`bone_world * translate(-bind)`), so a vertex in the mesh's
/// frame goes where its bone carries it. In the setup pose (the bone at the
/// mesh's world times its bind point) it is the mesh's own world matrix.
pub fn skin_matrix(bone_world: &[[f32; 4]; 4], bind: [f32; 2]) -> [[f32; 4]; 4] {
    let mut m = *bone_world;
    for row in 0..4 {
        m[3][row] -= bone_world[0][row] * bind[0] + bone_world[1][row] * bind[1];
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tail() -> MeshSpec {
        MeshSpec {
            texture: String::new(),
            width: 2.0,
            height: 0.5,
            anchor: [0.0, 0.5],
            columns: 8,
            rows: 1,
            bones: vec!["a".into(), "b".into()],
            joints: vec![0.0, 0.5],
            blend: 0.2,
            layer: 0,
            tint: [1.0; 4],
        }
    }

    #[test]
    fn a_joint_blends_two_bones_smoothly_and_only_there() {
        let m = tail();
        assert_eq!(m.weights_at(0.1), ([0, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]));
        assert_eq!(m.weights_at(0.9), ([1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]));
        let (j, w) = m.weights_at(0.5);
        assert_eq!(j[..2], [0, 1]);
        assert!((w[0] - 0.5).abs() < 1e-6 && (w[1] - 0.5).abs() < 1e-6);
        // Rising through the blend, every weight pair sums to one
        let mut last = 0.0;
        for i in 0..=20 {
            let u = 0.4 + 0.2 * i as f32 / 20.0;
            let (j, w) = m.weights_at(u);
            let after = if j[0] == 1 { w[0] } else { w[1] };
            assert!(after >= last - 1e-6, "{u}: {after} after {last}");
            assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-6);
            last = after;
        }
    }

    #[test]
    fn the_grid_spans_the_sprite_from_its_anchor() {
        let (v, i) = tail().grid();
        assert_eq!(v.len(), 9 * 2);
        assert_eq!(i.len(), 8 * 6);
        assert_eq!(v[0].position, [0.0, -0.25]);
        assert_eq!(v[17].position, [2.0, 0.25]);
        assert_eq!(v[0].uv, [0.0, 1.0]);
        assert_eq!(tail().bind_point(1), [1.0, 0.0]);
    }

    #[test]
    fn a_bone_in_its_setup_pose_skins_to_the_mesh() {
        // The mesh at x = 3; bone b at its bind point, x = 3 + 1
        let mut bone = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [4.0, 0.0, 0.0, 1.0],
        ];
        let m = skin_matrix(&bone, [1.0, 0.0]);
        assert_eq!(m[3], [3.0, 0.0, 0.0, 1.0]);
        // Turned a quarter: a vertex 1 past the joint swings up
        bone[0] = [0.0, 1.0, 0.0, 0.0];
        bone[1] = [-1.0, 0.0, 0.0, 0.0];
        let m = skin_matrix(&bone, [1.0, 0.0]);
        let v = [2.0f32, 0.0];
        let x = m[0][0] * v[0] + m[1][0] * v[1] + m[3][0];
        let y = m[0][1] * v[0] + m[1][1] * v[1] + m[3][1];
        assert!((x - 4.0).abs() < 1e-6 && (y - 1.0).abs() < 1e-6, "{x} {y}");
    }
}
