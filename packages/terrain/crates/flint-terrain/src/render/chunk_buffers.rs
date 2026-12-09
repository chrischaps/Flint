//! A terrain's chunks share a few buffers (#1948): every chunk's vertices
//! in a few vertex blocks and every chunk's transform in one uniform
//! buffer, a slot each, all made once a terrain by
//! [`TerrainRenderer::begin_chunks`](super::chunks::TerrainRenderer::begin_chunks).
//!
//! A chunk's upload then makes no buffer of its own: its vertices are
//! written straight into the queue's staging memory at the chunk's place,
//! with no `Vec` of its own either, and its transform group binds its slot.
//! A streamed tile (#1889) uploads a share of its chunks a frame, and each
//! chunk's own vertex buffer (a driver allocation, now and then a new
//! block) and its own vertex list (whose free stalls every thread on
//! Windows) spiked those frames by up to 13 ms.

use flint_render::feature::{TransformUniforms, Vertex};
use flint_render::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use std::sync::Arc;

/// The most bytes a vertex block holds. A whole 2049² terrain's vertices
/// are about 200 MB, near the 256 MB wgpu lets a buffer be by default, so
/// they are cut into blocks this size; a chunk bigger than one gets a block
/// of its own.
pub(crate) const BLOCK_BYTES: u64 = 64 << 20;

/// One vertex's bytes.
const VERTEX: usize = std::mem::size_of::<Vertex>();

/// One transform's bytes.
const TRANSFORM: u64 = std::mem::size_of::<TransformUniforms>() as u64;

/// Where one chunk's vertices go: its block, the byte they start at, and
/// how many vertices it has room for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    block: usize,
    at: u64,
    room: u64,
}

/// The blocks and the transform buffer of one terrain's chunks, in grid
/// order: chunk `n`'s vertices at `places[n]`, its transform in slot `n`.
pub(crate) struct ChunkBuffers {
    blocks: Vec<Arc<CountedBuffer>>,
    places: Vec<Place>,
    transforms: CountedBuffer,
    /// Bytes from one transform slot to the next: a transform rounded up to
    /// the device's uniform offset alignment.
    stride: u64,
}

/// A chunk's draw as [`ChunkBuffers::write`] made it.
pub(crate) struct WrittenChunk {
    pub(crate) vertex_buffer: Arc<CountedBuffer>,
    pub(crate) vertex_offset: wgpu::BufferAddress,
    pub(crate) transform_bind_group: wgpu::BindGroup,
}

/// The vertices a chunk of `vertices` may draw with (#1822's levels: the
/// chunk's own, then each inner edge's skirt, its top row and its bottom,
/// each its own since #1922: at most four edges of `sqrt(vertices)`, two
/// rows each).
pub(crate) fn room_for(vertices: usize, lod: bool) -> u64 {
    let edges = if lod {
        8 * (vertices as f64).sqrt().ceil() as u64
    } else {
        0
    };
    vertices as u64 + edges
}

/// Each chunk's place for room of `rooms[n]` vertices, packed into blocks
/// of at most [`BLOCK_BYTES`], and each block's bytes.
fn lay_out(rooms: impl IntoIterator<Item = u64>) -> (Vec<Place>, Vec<u64>) {
    let mut places = Vec::new();
    let mut blocks: Vec<u64> = Vec::new();
    for room in rooms {
        let bytes = room * VERTEX as u64;
        let last = blocks.len().wrapping_sub(1);
        match blocks.last_mut() {
            Some(filled) if *filled + bytes <= BLOCK_BYTES => {
                places.push(Place {
                    block: last,
                    at: *filled,
                    room,
                });
                *filled += bytes;
            }
            _ => {
                places.push(Place {
                    block: blocks.len(),
                    at: 0,
                    room,
                });
                blocks.push(bytes);
            }
        }
    }
    (places, blocks)
}

impl ChunkBuffers {
    /// Room for chunk `n` to hold `rooms[n]` vertices ([`room_for`]).
    pub(crate) fn new(device: &wgpu::Device, rooms: impl IntoIterator<Item = u64>) -> Self {
        let (places, sizes) = lay_out(rooms);
        let blocks = sizes
            .iter()
            .map(|&size| {
                Arc::new(device.create_buffer_counted(&wgpu::BufferDescriptor {
                    label: Some("Terrain Chunk Vertex Block"),
                    size: size.max(VERTEX as u64),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }))
            })
            .collect();
        let align = device.limits().min_uniform_buffer_offset_alignment as u64;
        let stride = TRANSFORM.next_multiple_of(align.max(1));
        let transforms = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("Terrain Chunk Transforms"),
            size: stride * places.len().max(1) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            blocks,
            places,
            transforms,
            stride,
        }
    }

    /// Chunk `n`'s vertices (the three lists, one vertex an index, white
    /// with vertex `i`'s `alpha`: a skirt's mark, #1922)
    /// written at its place and `transform` into its slot, and its draw.
    /// A chunk with more vertices than its room (none: [`room_for`] is
    /// the most a level list holds) gets a buffer of its own rather than
    /// write over its neighbour.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        n: usize,
        positions: &[[f32; 3]],
        normals: &[[f32; 3]],
        uvs: &[[f32; 2]],
        alpha: impl Fn(usize) -> f32,
        transform: &TransformUniforms,
    ) -> WrittenChunk {
        let place = self.places.get(n).copied();
        let count = positions.len();
        let vertex = |i: usize| -> [u8; VERTEX] {
            bytemuck::cast(Vertex {
                position: positions[i],
                normal: normals[i],
                color: [1.0, 1.0, 1.0, alpha(i)],
                uv: uvs[i],
            })
        };
        let (vertex_buffer, vertex_offset) = match place {
            Some(p) if count as u64 <= p.room => {
                let block = &self.blocks[p.block];
                let size = wgpu::BufferSize::new((count * VERTEX) as u64);
                if let Some(mut view) =
                    size.and_then(|s| queue.write_buffer_with_counted(block, p.at, s))
                {
                    let (slots, _) = view.slice(..).into_chunks::<VERTEX>();
                    slots.write_iter((0..count).map(vertex));
                }
                (block.clone(), p.at)
            }
            _ => {
                debug_assert!(false, "chunk {n}: {count} vertices past its room {place:?}");
                let bytes: Vec<u8> = (0..count).flat_map(vertex).collect();
                let own = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                    label: Some("Terrain Chunk Vertex Buffer"),
                    contents: &bytes,
                    usage: wgpu::BufferUsages::VERTEX,
                });
                (Arc::new(own), 0)
            }
        };

        let slot = self.stride * n as u64;
        queue.write_buffer_counted(&self.transforms, slot, bytemuck::bytes_of(transform));
        let transform_bind_group = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &self.transforms,
                    offset: slot,
                    size: wgpu::BufferSize::new(TRANSFORM),
                }),
            }],
            label: Some("Terrain Chunk Transform Bind Group"),
        });
        WrittenChunk {
            vertex_buffer,
            vertex_offset,
            transform_bind_group,
        }
    }

    /// Every chunk's transform for a camera, in one write: `transforms`
    /// in grid order, each into its slot (the padding between them zeroed).
    pub(crate) fn write_transforms(
        &self,
        queue: &wgpu::Queue,
        count: usize,
        transforms: impl Iterator<Item = TransformUniforms>,
    ) {
        let count = count.min(self.places.len());
        let Some(size) = wgpu::BufferSize::new(self.stride * count as u64) else {
            return;
        };
        let Some(mut view) = queue.write_buffer_with_counted(&self.transforms, 0, size) else {
            return;
        };
        let stride = self.stride as usize;
        let mut all = view.slice(..);
        for (n, uniforms) in transforms.take(count).enumerate() {
            let (mut head, mut tail) = all
                .slice(n * stride..(n + 1) * stride)
                .split_at(TRANSFORM as usize);
            head.copy_from_slice(bytemuck::bytes_of(&uniforms));
            tail.fill(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chunks pack one after another into a block until the next would pass
    /// [`BLOCK_BYTES`], which starts the next block; a chunk bigger than a
    /// block has one of its own.
    #[test]
    fn chunks_pack_into_blocks_of_at_most_the_block_size() {
        let per_block = BLOCK_BYTES / VERTEX as u64;
        let third = per_block / 3;
        let (places, blocks) = lay_out([third, third, third, third, per_block * 2, 10]);
        let at = |k: u64| k * third * VERTEX as u64;
        assert_eq!(
            places.iter().map(|p| (p.block, p.at)).collect::<Vec<_>>(),
            [(0, at(0)), (0, at(1)), (0, at(2)), (1, 0), (2, 0), (3, 0)]
        );
        assert_eq!(
            blocks,
            [
                at(3),
                at(1),
                per_block * 2 * VERTEX as u64,
                10 * VERTEX as u64
            ]
        );
        assert!(blocks.iter().take(2).all(|&b| b <= BLOCK_BYTES));
    }

    /// A chunk's room holds its levels' vertices: its own, and a skirt under
    /// each edge another chunk shares (all four, inside a range).
    #[test]
    fn a_chunks_room_holds_every_skirt() {
        let grid = |edge: usize| -> flint_geometry::terrain_chunk::TerrainChunk {
            let mut chunk = flint_geometry::terrain_chunk::TerrainChunk {
                grid_pos: (1, 1),
                positions: Vec::new(),
                normals: Vec::new(),
                uvs: Vec::new(),
                indices: Vec::new(),
                skirts: Vec::new(),
                aabb_min: [0.0; 3],
                aabb_max: [1.0; 3],
            };
            for z in 0..edge {
                for x in 0..edge {
                    chunk
                        .positions
                        .push([x as f32, ((x * z) % 7) as f32 * 0.1, z as f32]);
                    chunk.normals.push([0.0, 1.0, 0.0]);
                    chunk.uvs.push([0.0, 0.0]);
                }
            }
            chunk
        };
        for edge in [5, 17, 33, 65] {
            let chunk = grid(edge);
            let levels = crate::chunk::chunk_levels_beside(&chunk, (3, 3), 0b1111);
            assert!(
                levels.positions.len() > chunk.positions.len(),
                "{edge}: skirts hung"
            );
            assert!(
                levels.positions.len() as u64 <= room_for(chunk.positions.len(), true),
                "{edge}: {} past {}",
                levels.positions.len(),
                room_for(chunk.positions.len(), true)
            );
        }
        assert_eq!(room_for(4225, false), 4225);
    }
}
