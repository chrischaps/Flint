//! The wireframe views' lines over the core's meshes (#2297).
//!
//! Both views (`DebugMode::WireframeOverlay`, `DebugMode::WireframeOnly`)
//! draw every non-wireframe static item's unique edges as black lines. They
//! were made afresh each frame: the mesh's indices and vertices copied out,
//! its edges found again through a `HashSet`, every vertex copied to colour
//! it black, and a vertex, index, transform and material buffer with two
//! bind groups made per mesh (#139's cliff). On the tavern (19 draws, 166k
//! triangles) that was 170-230 ms a frame in debug and 15-25 in release.
//!
//! Now a mesh's edges are an index buffer made once, over the mesh's own
//! vertex buffer, kept while a frame draws them ([`WireEdges`], keyed by
//! the mesh's index buffer). The black is the material's, not the
//! vertices' (`use_vertex_color` off, `base_color` black: the same albedo
//! and alpha the black vertices gave, so the same pixels). Each line draw's
//! transform and material come from the draw bind cache under
//! `(entity, WIRE_KEY | sub-mesh)`, one shared material for all of them, so
//! a steady wireframe frame makes no GPU object. The lines are made from the
//! items as they are pushed, so a kept entity's items (#1831) bring theirs.

use super::*;

/// The draw bind cache's key bit a line draw takes, beside its mesh's own
/// `(entity, sub-mesh)` (a feature's draws take `FEATURE_KEY`, bit 31).
pub(super) const WIRE_KEY: u32 = 1 << 30;

/// One mesh's unique edges as a line list over its own vertex buffer.
struct Edges {
    /// The mesh's index buffer, held so its address keys no other while
    /// this entry lives.
    _source: Arc<CountedBuffer>,
    /// `None`: the mesh has no edge (no triangle).
    lines: Option<(Arc<CountedBuffer>, u32)>,
    touched: u64,
}

/// What a line draw is made of: a pushed item's mesh and where it's drawn.
pub(super) struct Lined<'a> {
    pub vertex_buffer: &'a Arc<CountedBuffer>,
    pub index_buffer: &'a Arc<CountedBuffer>,
    pub model: [[f32; 4]; 4],
    pub model_inv_transpose: [[f32; 4]; 4],
}

impl<'a> Lined<'a> {
    pub fn of(draw: &'a DrawCall) -> Self {
        Self {
            vertex_buffer: &draw.vertex_buffer,
            index_buffer: &draw.index_buffer,
            model: draw.model,
            model_inv_transpose: draw.model_inv_transpose,
        }
    }
}

/// Every mesh's edges a frame drew, and the frame's line draws (a
/// `SceneRenderer` field).
#[derive(Default)]
pub(super) struct WireEdges {
    edges: HashMap<usize, Edges>,
    /// This frame's line draws, in the order their meshes were pushed.
    pub draws: Vec<DrawCall>,
}

/// The line draws' material: the black the overlay was drawn in, unlit by
/// nothing more than any surface (the PBR stage with a black albedo).
fn black() -> MaterialUniforms {
    MaterialUniforms {
        base_color: [0.0, 0.0, 0.0, 1.0],
        use_vertex_color: 0,
        ..MaterialUniforms::procedural()
    }
}

impl WireEdges {
    /// Whether `index_buffer`'s edges are made: a kept entity's items can
    /// bring their lines only when each one's are (it has no triangles to
    /// make them from).
    pub fn has(&self, index_buffer: &Arc<CountedBuffer>) -> bool {
        self.edges.contains_key(&key(index_buffer))
    }

    /// The edges of the mesh drawn from `index_buffer`, made from
    /// `triangles` (its triangle list) the first time.
    fn edges(
        &mut self,
        device: &wgpu::Device,
        index_buffer: &Arc<CountedBuffer>,
        frame: u64,
        triangles: impl FnOnce() -> Option<Vec<u32>>,
    ) -> Option<(Arc<CountedBuffer>, u32)> {
        use std::collections::hash_map::Entry;
        let entry = match self.edges.entry(key(index_buffer)) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let lines = crate::primitives::triangles_to_wireframe_indices(&triangles()?);
                let lines = (!lines.is_empty()).then(|| {
                    let buffer =
                        device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                            label: Some("Wireframe Edge Index Buffer"),
                            contents: bytemuck::cast_slice(&lines),
                            usage: wgpu::BufferUsages::INDEX,
                        });
                    (Arc::new(buffer), lines.len() as u32)
                });
                e.insert(Edges {
                    _source: index_buffer.clone(),
                    lines,
                    touched: frame,
                })
            }
        };
        entry.touched = frame;
        entry.lines.clone()
    }

    /// Push the lines of `mesh`, an item of `key` (its bind cache key)
    /// pushed this frame: its edges (made from `triangles` on a miss;
    /// `None` makes none), drawn with its vertices, its model matrix and
    /// the shared black.
    #[allow(clippy::too_many_arguments)]
    pub fn push(
        &mut self,
        device: &wgpu::Device,
        layouts: &SceneLayouts,
        cache: &mut DrawBindCache,
        tex_cache: &TextureCache,
        frame: u64,
        key: (flint_core::EntityId, u32),
        mesh: Lined<'_>,
        triangles: impl FnOnce() -> Option<Vec<u32>>,
    ) {
        let Some((lines, count)) = self.edges(device, mesh.index_buffer, frame, triangles) else {
            return;
        };
        let material = black();
        let material_key = hash_parts(&[b"wire overlay", bytemuck::bytes_of(&material)]);
        let transform = TransformUniforms {
            view_proj: [[0.0; 4]; 4],
            model: mesh.model,
            model_inv_transpose: mesh.model_inv_transpose,
            camera_pos: [0.0; 3],
            _pad: 0.0,
        };
        let binds = SceneRenderer::cached_binds(
            cache,
            frame,
            device,
            layouts,
            (key.0, key.1 | WIRE_KEY),
            &transform,
            &material,
            material_key,
            &tex_cache.default_white.view,
            &tex_cache.default_normal.view,
            &tex_cache.default_metallic_roughness.view,
            &tex_cache.default_white.view,
        );
        self.draws.push(SceneRenderer::draw_from_cache(
            mesh.vertex_buffer,
            &lines,
            count,
            true,
            binds,
            mesh.model,
            mesh.model_inv_transpose,
        ));
    }

    /// Drop the edges no draw of `frame` used: every one, the frame after
    /// the views are turned off.
    pub fn retain_frame(&mut self, frame: u64) {
        self.edges.retain(|_, e| e.touched == frame);
    }

    /// Forget every mesh's edges (a scene's models cleared).
    pub fn clear(&mut self) {
        self.edges.clear();
        self.draws.clear();
    }
}

fn key(index_buffer: &Arc<CountedBuffer>) -> usize {
    Arc::as_ptr(index_buffer) as usize
}
