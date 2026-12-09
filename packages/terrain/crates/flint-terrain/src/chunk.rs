//! Terrain chunk mesh generation

use crate::heightmap::Heightmap;
use crate::terrain::TerrainConfig;
use flint_geometry::ground::RangeTile;

/// The chunk's mesh data: plain data in flint-geometry, which the renderer
/// takes as a slice without linking this crate (#1615).
pub use flint_geometry::terrain_chunk::TerrainChunk;

/// Generate mesh data for a single terrain chunk.
///
/// `col` and `row` identify which chunk in the grid.
/// `resolution` is the number of quads per chunk edge (vertices = resolution + 1).
/// `chunks_x` and `chunks_z` are the total number of chunks in each direction.
pub fn generate_chunk(
    heightmap: &Heightmap,
    config: &TerrainConfig,
    col: u32,
    row: u32,
    resolution: u32,
    chunks_x: u32,
    chunks_z: u32,
) -> TerrainChunk {
    generate_tile_chunk(
        heightmap, config, col, row, resolution, chunks_x, chunks_z, None,
    )
}

/// [`generate_chunk`] of a tile cut from a range (#1888), `range` its place
/// there: its normals read the ring of its neighbours' samples past its
/// edge ([`Heightmap::ringed_normal`]), so two tiles that share an edge
/// shade it alike, and its uvs are its splat map's window of the range's,
/// so the blend runs on across the seam. `None` is a terrain of its own,
/// byte for byte the chunk it always was.
#[allow(clippy::too_many_arguments)]
pub fn generate_tile_chunk(
    heightmap: &Heightmap,
    config: &TerrainConfig,
    col: u32,
    row: u32,
    resolution: u32,
    chunks_x: u32,
    chunks_z: u32,
    range: Option<&RangeTile>,
) -> TerrainChunk {
    let verts_per_edge = resolution + 1;
    let vert_count = (verts_per_edge * verts_per_edge) as usize;

    let mut positions = Vec::with_capacity(vert_count);
    let mut normals = Vec::with_capacity(vert_count);
    let mut uvs = Vec::with_capacity(vert_count);

    let mut aabb_min = [f32::MAX; 3];
    let mut aabb_max = [f32::MIN; 3];

    for vz in 0..verts_per_edge {
        for vx in 0..verts_per_edge {
            // Normalized position within the entire terrain [0..1]
            let u = (col as f32 + vx as f32 / resolution as f32) / chunks_x as f32;
            let v = (row as f32 + vz as f32 / resolution as f32) / chunks_z as f32;

            let world_x = u * config.width;
            let world_z = v * config.depth;
            let height = heightmap.sample(u, v) * config.height_scale;

            let (normal, uv) = match range {
                Some(range) => (
                    heightmap.ringed_normal(
                        &range.ring,
                        u,
                        v,
                        config.width,
                        config.depth,
                        config.height_scale,
                    ),
                    range.splat_uv(u, v).into(),
                ),
                None => (
                    heightmap.compute_normal(u, v, config.width, config.depth, config.height_scale),
                    [u, v],
                ),
            };

            let pos = [world_x, height, world_z];

            // Update AABB
            for i in 0..3 {
                aabb_min[i] = aabb_min[i].min(pos[i]);
                aabb_max[i] = aabb_max[i].max(pos[i]);
            }

            positions.push(pos);
            normals.push(normal);
            uvs.push(uv);
        }
    }

    // Generate indices (two triangles per quad, CCW winding)
    let index_count = (resolution * resolution * 6) as usize;
    let mut indices = Vec::with_capacity(index_count);

    for qz in 0..resolution {
        for qx in 0..resolution {
            let tl = qz * verts_per_edge + qx;
            let tr = tl + 1;
            let bl = tl + verts_per_edge;
            let br = bl + 1;

            // First triangle (top-left, bottom-left, bottom-right)
            indices.push(tl);
            indices.push(bl);
            indices.push(br);

            // Second triangle (top-left, bottom-right, top-right)
            indices.push(tl);
            indices.push(br);
            indices.push(tr);
        }
    }

    TerrainChunk {
        grid_pos: (col, row),
        positions,
        normals,
        uvs,
        indices,
        aabb_min,
        aabb_max,
        skirts: Vec::new(),
    }
}

/// The steps a chunk's levels of detail take through its vertex grid
/// (#1822): every vertex, every second, every fourth. A level whose step
/// doesn't divide the chunk's quads is left out.
pub const LOD_STEPS: [u32; 3] = [1, 2, 4];

/// A chunk drawn at several levels of detail (#1822): its vertices with a
/// skirt under each edge it shares with another chunk, and one triangle
/// list a level, the full grid first. All the levels index the one vertex
/// list, so the coarse ones take the full grid's every second or fourth
/// vertex, with its own height and normal.
///
/// **No cracks.** A coarse level's edge is a straight line between the
/// vertices it keeps, where a finer neighbour follows every vertex, so the
/// two edges part by up to the height the coarse one skips. Each level
/// hangs a skirt from its edge, straight down by [`skirt`](Self::skirt)
/// metres (twice the most any level's edge leaves the full one, plus a
/// cell), so the slit between any two levels is closed by one side's skirt
/// whatever level its neighbour draws. A skirt lies under the ground, out
/// of sight, wherever there is no slit to fill. The terrain's own border
/// has none: nothing is beside it to part from.
///
/// **A skirt has vertices of its own** (#1922), its top edge too: each
/// edge's vertices again where it meets the ground, then again `skirt`
/// lower. No ground triangle uses them, so the renderer draws them a few
/// depth steps deeper (`terrain_shader.wgsl`'s `SKIRT_DEPTH`). Where a skirt
/// meets the ground beside it the two are one depth, and far off one
/// depth step is metres (1.3 at 1.5 km), so without that the first drawn
/// won the pixel, and a skirt, upright, picks its layers' mips unlike the
/// ground: 103 single pixels of a range's tiles shaded unlike the range
/// drawn whole.
#[derive(Default)]
pub struct ChunkLevels {
    /// The chunk's vertices, then the skirts' (each inner edge's vertices
    /// again, then again `skirt` lower, all with the edge vertex's normal
    /// and uv, so a slit's face shades as the ground beside it): every
    /// vertex past the chunk's own hangs in a skirt.
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// One triangle list a level, finest first: its grid's triangles (split
    /// as the full grid is) then its skirts'.
    pub levels: Vec<Vec<u32>>,
    /// How far the skirts hang, in metres.
    pub skirt: f32,
    /// Which edges have a chunk beside them (and so a skirt), a bit each:
    /// -z, +z, -x, +x. With the level, all that decides its triangles.
    pub inner: u8,
}

/// `chunk`'s levels of detail, the chunk being at its `grid_pos` in a grid
/// `grid` chunks across x and z: what [`ChunkLevels`] says. A chunk whose
/// grid can't be halved has one level, its own triangles, and no skirt.
pub fn chunk_levels(chunk: &TerrainChunk, grid: (u32, u32)) -> ChunkLevels {
    chunk_levels_beside(chunk, grid, 0)
}

/// [`chunk_levels`] of a tile's chunk (#1888): `beside` says which of the
/// tile's own edges another tile of its range lies beyond (a bit each, in
/// [`ChunkLevels::inner`]'s order: -z, +z, -x, +x, as
/// [`RangeTile::neighbours`] gives them). A chunk on such an edge hangs a
/// skirt there as under an edge it shares with a chunk of its own terrain,
/// so the neighbour tile may draw any level beside it.
pub fn chunk_levels_beside(chunk: &TerrainChunk, grid: (u32, u32), beside: u8) -> ChunkLevels {
    let edge = (chunk.positions.len() as f64).sqrt().round() as u32;
    let res = edge.saturating_sub(1);
    let steps: Vec<u32> = LOD_STEPS
        .iter()
        .copied()
        .filter(|s| *s == 1 || (res >= *s && res % s == 0))
        .collect();
    let mut out = ChunkLevels {
        positions: chunk.positions.clone(),
        normals: chunk.normals.clone(),
        uvs: chunk.uvs.clone(),
        levels: Vec::with_capacity(steps.len()),
        skirt: 0.0,
        inner: 0,
    };
    if steps.len() < 2 || edge * edge != chunk.positions.len() as u32 {
        out.levels.push(chunk.indices.clone());
        return out;
    }
    let at = |vx: u32, vz: u32| vz * edge + vx;
    let height = |i: u32| chunk.positions[i as usize][1];

    // The chunk's four edges, each as its vertices in the order whose
    // skirt faces out of the chunk (`skirt_quad`'s winding), and whether a
    // chunk is beside it
    let (col, row) = chunk.grid_pos;
    let last = edge - 1;
    let tile = |bit: u8| beside & (1 << bit) != 0;
    let edges: [(Vec<u32>, bool); 4] = [
        // -z, toward row - 1: along +x
        ((0..edge).map(|x| at(x, 0)).collect(), row > 0 || tile(0)),
        // +z, toward row + 1: along -x
        (
            (0..edge).rev().map(|x| at(x, last)).collect(),
            row + 1 < grid.1 || tile(1),
        ),
        // -x, toward col - 1: along -z
        (
            (0..edge).rev().map(|z| at(0, z)).collect(),
            col > 0 || tile(2),
        ),
        // +x, toward col + 1: along +z
        (
            (0..edge).map(|z| at(last, z)).collect(),
            col + 1 < grid.0 || tile(3),
        ),
    ];

    out.inner = edges
        .iter()
        .enumerate()
        .fold(0, |m, (i, (_, inner))| m | ((*inner as u8) << i));

    // The most a coarse level's edge leaves the full one's heights
    let mut parted = 0.0f32;
    for (verts, inner) in &edges {
        if !inner {
            continue;
        }
        for &s in &steps[1..] {
            for (k, &v) in verts.iter().enumerate() {
                let k = k as u32;
                let (a, b) = (k / s * s, (k / s * s + s).min(last));
                let t = if b > a {
                    (k - a) as f32 / (b - a) as f32
                } else {
                    0.0
                };
                let line = height(verts[a as usize]) * (1.0 - t) + height(verts[b as usize]) * t;
                parted = parted.max((height(v) - line).abs());
            }
        }
    }
    let cell = (chunk.positions[1][0] - chunk.positions[0][0]).abs();
    out.skirt = 2.0 * parted + cell;

    // Each inner edge's skirt vertices: its own again, then below them
    let mut below: Vec<Option<u32>> = Vec::with_capacity(4);
    for (verts, inner) in &edges {
        if !inner {
            below.push(None);
            continue;
        }
        below.push(Some(out.positions.len() as u32));
        for drop in [0.0, out.skirt] {
            for &v in verts {
                let [x, y, z] = chunk.positions[v as usize];
                out.positions.push([x, y - drop, z]);
                out.normals.push(chunk.normals[v as usize]);
                out.uvs.push(chunk.uvs[v as usize]);
            }
        }
    }

    for &s in &steps {
        let mut tris = Vec::new();
        if s == 1 {
            // The full grid as the chunk's own list, so its triangles are
            // the ones the collider and the ground's normal follow
            tris.extend_from_slice(&chunk.indices);
        } else {
            for qz in (0..res).step_by(s as usize) {
                for qx in (0..res).step_by(s as usize) {
                    let tl = at(qx, qz);
                    let tr = at(qx + s, qz);
                    let bl = at(qx, qz + s);
                    let br = at(qx + s, qz + s);
                    tris.extend_from_slice(&[tl, bl, br, tl, br, tr]);
                }
            }
        }
        for first in below.iter().flatten().copied() {
            for k in (0..last).step_by(s as usize) {
                let (a, b) = (first + k, first + k + s);
                let (a2, b2) = (a + edge, b + edge);
                // Faces (b - a) x down: out of the chunk, as the edge's
                // order was chosen for
                tris.extend_from_slice(&[a, b, a2, b, b2, a2]);
            }
        }
        out.levels.push(tris);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2 x 2 grid of 8-quad chunks over a bumpy map.
    fn bumpy_chunks() -> (Vec<TerrainChunk>, (u32, u32)) {
        let n = 17u32;
        let heights = (0..n * n)
            .map(|i| {
                let (x, z) = ((i % n) as f32, (i / n) as f32);
                0.5 + 0.3 * (x * 1.7).sin() * (z * 1.3).cos()
            })
            .collect();
        let hm = Heightmap::from_raw(heights, n, n);
        let config = TerrainConfig {
            width: 32.0,
            depth: 32.0,
            height_scale: 10.0,
            chunk_resolution: 8,
            ..TerrainConfig::default()
        };
        let chunks = (0..2)
            .flat_map(|row| (0..2).map(move |col| (col, row)))
            .map(|(col, row)| generate_chunk(&hm, &config, col, row, 8, 2, 2))
            .collect();
        (chunks, (2, 2))
    }

    /// The full level is the chunk's own triangles, and each coarser one
    /// draws its grid with a quarter of the triangles of the one before.
    #[test]
    fn each_level_draws_a_quarter_of_the_last_ones_ground() {
        let (chunks, grid) = bumpy_chunks();
        let levels = chunk_levels(&chunks[0], grid);
        assert_eq!(levels.levels.len(), 3);
        assert!(levels.levels[0].starts_with(&chunks[0].indices));
        // Corner chunk (0, 0): skirts on its +z and +x edges, a quad per
        // step of each
        let grid_tris = |s: usize| (8 / s) * (8 / s) * 2;
        for (l, s) in [1usize, 2, 4].into_iter().enumerate() {
            let skirts = 2 * (8 / s) * 2;
            assert_eq!(
                levels.levels[l].len() / 3,
                grid_tris(s) + skirts,
                "level {l}"
            );
        }
    }

    /// No slit through the ground between two chunks at any two levels: on
    /// their shared edge, wherever the two drawn edges part, one side's
    /// skirt reaches below the other's edge.
    #[test]
    fn a_skirt_closes_the_slit_between_any_two_levels() {
        let (chunks, grid) = bumpy_chunks();
        // Chunks 0 (0, 0) and 1 (1, 0) share chunk 0's +x edge
        let (a, b) = (
            chunk_levels(&chunks[0], grid),
            chunk_levels(&chunks[1], grid),
        );
        assert!(a.skirt > 0.0 && b.skirt > 0.0);
        let along = |c: &TerrainChunk, x: usize| -> Vec<f32> {
            (0..9).map(|z| c.positions[z * 9 + x][1]).collect()
        };
        let (ea, eb) = (along(&chunks[0], 8), along(&chunks[1], 0));
        assert_eq!(ea, eb, "the chunks share their edge's vertices");
        let drawn = |h: &[f32], s: usize, k: usize| {
            let (i, j) = (k / s * s, (k / s * s + s).min(8));
            let t = if j > i {
                (k - i) as f32 / (j - i) as f32
            } else {
                0.0
            };
            h[i] * (1.0 - t) + h[j] * t
        };
        for sa in [1, 2, 4] {
            for sb in [1, 2, 4] {
                for k in 0..=8 {
                    let (ha, hb) = (drawn(&ea, sa, k), drawn(&eb, sb, k));
                    let covered = (ha - a.skirt <= hb) && (hb - b.skirt <= ha);
                    assert!(covered, "levels {sa}/{sb} at {k}: {ha} vs {hb}");
                }
            }
        }
    }

    /// A skirt hangs straight down from an edge with its vertex's normal
    /// and uv, and faces out of the chunk (its winding's normal points away
    /// from the chunk's middle).
    #[test]
    fn a_skirt_hangs_straight_down_and_faces_out() {
        let (chunks, grid) = bumpy_chunks();
        let chunk = &chunks[3]; // (1, 1): skirts on its -z and -x edges
        let levels = chunk_levels(chunk, grid);
        let p = &levels.positions;
        let middle = [
            (chunk.aabb_min[0] + chunk.aabb_max[0]) / 2.0,
            (chunk.aabb_min[2] + chunk.aabb_max[2]) / 2.0,
        ];
        let first_skirt = chunk.positions.len();
        for l in &levels.levels {
            for t in l
                .chunks(3)
                .filter(|t| t.iter().any(|&i| i as usize >= first_skirt))
            {
                let [a, b, c] = [p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]];
                let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                // The cross product's x and z: a skirt's face is upright
                let n = [u[1] * v[2] - u[2] * v[1], u[0] * v[1] - u[1] * v[0]];
                let out = [
                    (a[0] + b[0]) / 2.0 - middle[0],
                    (a[2] + b[2]) / 2.0 - middle[1],
                ];
                assert!(n[0] * out[0] + n[1] * out[1] > 0.0, "{t:?} faces in");
            }
        }
        let mut hung = 0;
        for (i, q) in p.iter().enumerate().skip(first_skirt) {
            let above = chunk
                .positions
                .iter()
                .position(|v| v[0] == q[0] && v[2] == q[2])
                .unwrap();
            // Its top edge the edge's height, its bottom `skirt` below
            let ground = chunk.positions[above][1];
            assert!(
                q[1] == ground || q[1] == ground - levels.skirt,
                "vertex {i}"
            );
            hung += usize::from(q[1] != ground);
            assert_eq!(levels.normals[i], chunk.normals[above]);
            assert_eq!(levels.uvs[i], chunk.uvs[above]);
        }
        assert_eq!(
            hung * 2,
            p.len() - first_skirt,
            "a top and a bottom row each"
        );
    }

    /// A skirt's vertices are its own (#1922): no triangle of the ground
    /// uses one, and a skirt's triangles use nothing else, so the renderer
    /// can draw every skirt a few depth steps deeper (every vertex past the
    /// chunk's own, which `upload_chunk` marks) and leave the ground as it
    /// was, at every level.
    #[test]
    fn a_skirt_shares_no_vertex_with_the_ground() {
        let (chunks, grid) = bumpy_chunks();
        for chunk in &chunks {
            let levels = chunk_levels(chunk, grid);
            let own = chunk.positions.len() as u32;
            for (l, tris) in levels.levels.iter().enumerate() {
                let mut skirts = 0;
                for t in tris.chunks(3) {
                    let hung = t.iter().filter(|&&i| i >= own).count();
                    assert!(hung == 0 || hung == 3, "level {l}: {t:?} mixes");
                    skirts += usize::from(hung == 3);
                }
                assert!(skirts > 0, "level {l} hangs its skirts");
            }
        }
    }

    /// A chunk alone (the terrain's whole border) hangs no skirt, and a
    /// grid with an odd number of quads draws its one level.
    #[test]
    fn the_terrains_border_has_no_skirt_and_an_odd_grid_one_level() {
        let (chunks, _) = bumpy_chunks();
        let alone = chunk_levels(&chunks[0], (1, 1));
        assert_eq!(alone.positions.len(), chunks[0].positions.len());
        assert_eq!(alone.levels[0], chunks[0].indices);
        let hm = Heightmap::from_raw(vec![0.5; 8 * 8], 8, 8);
        let odd = generate_chunk(&hm, &TerrainConfig::default(), 0, 0, 7, 1, 1);
        let levels = chunk_levels(&odd, (1, 1));
        assert_eq!(levels.levels, vec![odd.indices.clone()]);
    }
}
