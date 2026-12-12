//! A streamed tile's stand-in (#1893): what draws where a tile isn't in.
//!
//! A range streams its tiles (#1889) so that only the ground near the
//! camera costs a collider, trees and a few hundred chunks. But the rest of
//! the range is still in view, out to its far edge 6 km off, and a tile that
//! isn't in drew nothing: a hole in the mountain. So every tile that streams
//! keeps a stand-in from the scene's load on: the tile as **one mesh** at
//! its coarsest level of detail, drawn while the tile itself isn't, cast
//! into the shadows as it would be, and gone the frame the tile commits.
//!
//! **It is the tile's own far level.** Its vertices are the tile's every
//! `step`th, where `step` is the coarsest of [`LOD_STEPS`] its chunks
//! take, each with the position, normal and uv the tile's chunk gives that
//! vertex ([`generate_tile_chunk`](crate::chunk::generate_tile_chunk)'s
//! sums, to the bit), split as its chunks split their quads. A tile farther
//! than twice its `lod_distance` draws exactly these triangles, so a tile
//! that streams in or out past that changes no pixel of its shape.
//!
//! **A skirt round all of it.** Beside a tile that is in, drawing its full
//! level near the camera, the stand-in's edge is a straight line between
//! every `step`th vertex: the two part by up to what that skips. Each edge
//! hangs a skirt straight down, twice the most the coarse edge leaves the
//! fine one plus a cell ([`ChunkLevels`](crate::chunk::ChunkLevels)'s
//! rule), facing out, so the slit is closed whatever the neighbour draws.

use crate::chunk::LOD_STEPS;
use crate::heightmap::Heightmap;
use crate::terrain::TerrainConfig;
use flint_geometry::ground::RangeTile;
use flint_geometry::heightmap::HeightGrid;
use flint_geometry::terrain_chunk::TerrainChunk;

/// `heightmap` drawn as `config` sizes it (a tile of `range`, or a terrain
/// of its own) as one chunk at its coarsest level of detail, with a skirt
/// under each of its four edges: what the module's doc says.
pub fn stand_in(
    heightmap: &Heightmap,
    config: &TerrainConfig,
    range: Option<&RangeTile>,
) -> TerrainChunk {
    flint_core::scope!("terrain::stand_in");
    // The tile's chunk grid, as `Terrain::generate_tile` lays it
    let res = config.chunk_resolution.max(2);
    let chunks_x = ((heightmap.width - 1) as f32 / res as f32).ceil().max(1.0) as u32;
    let chunks_z = ((heightmap.depth - 1) as f32 / res as f32).ceil().max(1.0) as u32;
    let step = step_of(res);
    let (cells_x, cells_z) = (chunks_x * res, chunks_z * res);

    // A vertex of the tile's grid, by its place in the whole grid: the one
    // its chunk makes (the last chunk's last column for the far edge)
    let vertex = |gx: u32, gz: u32| {
        let (u, v) = (grid_uv(gx, res, chunks_x), grid_uv(gz, res, chunks_z));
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
        ([u * config.width, height, v * config.depth], normal, uv)
    };

    let (wx, wz) = (cells_x / step + 1, cells_z / step + 1);
    let mut positions = Vec::with_capacity((wx * wz) as usize + 2 * (wx + wz) as usize);
    let mut normals = Vec::with_capacity(positions.capacity());
    let mut uvs = Vec::with_capacity(positions.capacity());
    for b in 0..wz {
        for a in 0..wx {
            let (p, n, uv) = vertex(a * step, b * step);
            positions.push(p);
            normals.push(n);
            uvs.push(uv);
        }
    }
    let at = |a: u32, b: u32| b * wx + a;
    let mut indices = Vec::with_capacity(((wx - 1) * (wz - 1) * 6) as usize);
    for b in 0..wz - 1 {
        for a in 0..wx - 1 {
            let (tl, tr, bl, br) = (at(a, b), at(a + 1, b), at(a, b + 1), at(a + 1, b + 1));
            indices.extend_from_slice(&[tl, bl, br, tl, br, tr]);
        }
    }

    // The four edges, each in the order whose skirt faces out (as a
    // chunk's are), its fine vertices along it (every one of the tile's)
    // and the coarse ones' indices
    let fine = |along: &dyn Fn(u32) -> (u32, u32), n: u32| -> Vec<f32> {
        (0..=n)
            .map(|k| {
                let (gx, gz) = along(k);
                vertex(gx, gz).0[1]
            })
            .collect()
    };
    let edges: [(Vec<f32>, Vec<u32>); 4] = [
        // -z, along +x
        (
            fine(&|k| (k, 0), cells_x),
            (0..wx).map(|a| at(a, 0)).collect(),
        ),
        // +z, along -x
        (
            fine(&|k| (cells_x - k, cells_z), cells_x),
            (0..wx).rev().map(|a| at(a, wz - 1)).collect(),
        ),
        // -x, along -z
        (
            fine(&|k| (0, cells_z - k), cells_z),
            (0..wz).rev().map(|b| at(0, b)).collect(),
        ),
        // +x, along +z
        (
            fine(&|k| (cells_x, k), cells_z),
            (0..wz).map(|b| at(wx - 1, b)).collect(),
        ),
    ];
    let parted = edges
        .iter()
        .map(|(heights, _)| crate::far::deviation(heights, step as usize))
        .fold(0.0f32, f32::max);
    let cell = config.width / cells_x.max(1) as f32;
    let skirt = 2.0 * parted + cell;
    // Each skirt's vertices are its own, its top edge too (#1922): the
    // edge's again, then again below them
    let ground = positions.len() as u32;
    for (_, coarse) in &edges {
        let first = positions.len() as u32;
        let n = coarse.len() as u32;
        for drop in [0.0, skirt] {
            for &v in coarse {
                let [x, y, z] = positions[v as usize];
                positions.push([x, y - drop, z]);
                normals.push(normals[v as usize]);
                uvs.push(uvs[v as usize]);
            }
        }
        for k in 0..n - 1 {
            let (a, b) = (first + k, first + k + 1);
            let (a2, b2) = (a + n, b + n);
            indices.extend_from_slice(&[a, b, a2, b, b2, a2]);
        }
    }
    let skirts = std::iter::once(ground..positions.len() as u32).collect();

    let mut aabb_min = [f32::MAX; 3];
    let mut aabb_max = [f32::MIN; 3];
    for p in &positions {
        for i in 0..3 {
            aabb_min[i] = aabb_min[i].min(p[i]);
            aabb_max[i] = aabb_max[i].max(p[i]);
        }
    }
    TerrainChunk {
        grid_pos: (0, 0),
        positions,
        normals,
        uvs,
        indices,
        aabb_min,
        aabb_max,
        skirts,
    }
}

/// Where vertex `g` of a tile's whole grid (`chunks` chunks of `res`
/// quads along one axis) lies, 0 to 1: the sum its chunk makes it by
/// ([`generate_tile_chunk`](crate::chunk::generate_tile_chunk)'s), so the
/// same float to the bit. The far edge's vertex is the last chunk's.
fn grid_uv(g: u32, res: u32, chunks: u32) -> f32 {
    let chunk = (g / res).min(chunks - 1);
    let k = g - chunk * res;
    (chunk as f32 + k as f32 / res as f32) / chunks as f32
}

/// The stand-in as ground (#2287): what `terrain_height` and
/// `SceneGround::at` read on the tile while it is out. Its heights are the
/// stand-in's vertices (the tile's every `step`th drawn vertex), so a point
/// reads the shape drawn there, within what the coarse level leaves out of
/// the tile (bilinear between them, where the stand-in draws two
/// triangles: the same at every vertex). Its normals are central
/// differences of those, one-sided at its edges. Its weights are a range
/// tile's splat window averaged over `step` texels a side, its window
/// moved to match ([`coarse_splat`]): a range's splat is as fine as its
/// heights (the Range's, 4 MB a tile). About `1 / step²` of the tile's
/// heights and weights.
pub fn ground(
    heightmap: &Heightmap,
    config: &TerrainConfig,
    range: Option<&RangeTile>,
    entity: flint_core::EntityId,
    name: &str,
    origin: [f32; 3],
    splat: Option<flint_geometry::ground::SplatWeights>,
) -> flint_geometry::ground::GroundTile {
    let res = config.chunk_resolution.max(2);
    let chunks_x = ((heightmap.width - 1) as f32 / res as f32).ceil().max(1.0) as u32;
    let chunks_z = ((heightmap.depth - 1) as f32 / res as f32).ceil().max(1.0) as u32;
    let step = step_of(res);
    let (wx, wz) = (chunks_x * res / step + 1, chunks_z * res / step + 1);
    let mut samples = Vec::with_capacity((wx * wz) as usize);
    for b in 0..wz {
        let v = grid_uv(b * step, res, chunks_z);
        for a in 0..wx {
            samples.push(heightmap.sample(grid_uv(a * step, res, chunks_x), v));
        }
    }
    let coarse = Heightmap::from_raw(samples, wx, wz);
    let grid = HeightGrid {
        columns: wx as usize,
        rows: wz as usize,
        heights: coarse
            .heights()
            .iter()
            .map(|h| h * config.height_scale)
            .collect(),
        width: config.width,
        depth: config.depth,
    };
    // Its edges read its own samples again, not the neighbours' fine ones
    let mut range = range.map(|r| RangeTile {
        ring: flint_geometry::heightmap::HeightRing::of_edges(&coarse),
        ..r.clone()
    });
    // A range's window, coarse as its heights; a terrain of its own keeps
    // its map, which it reads with no window to move
    let splat = match (splat, range.as_mut()) {
        (Some(splat), Some(range)) => Some(coarse_splat(&splat, step, &mut range.splat_window)),
        (splat, _) => splat,
    };
    flint_geometry::ground::GroundTile {
        entity,
        name: name.to_string(),
        grid,
        origin,
        heightmap: coarse,
        size: [config.width, config.depth],
        height_scale: config.height_scale,
        chunks: 0,
        splat,
        range,
    }
}

/// `splat` averaged over blocks of `step` texels a side (the last ones
/// what is left), and `window` (a range tile's `[u scale, u offset, v
/// scale, v offset]` into it) moved so a point reads the block its texel
/// is in at the block's centre, as the fine map reads a texel at its own.
pub fn coarse_splat(
    splat: &flint_geometry::ground::SplatWeights,
    step: u32,
    window: &mut [f32; 4],
) -> flint_geometry::ground::SplatWeights {
    let step = step.max(1);
    let (w, h) = (splat.width.div_ceil(step), splat.height.div_ceil(step));
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for bz in 0..h {
        for bx in 0..w {
            let mut sum = [0u32; 4];
            let mut n = 0;
            for z in bz * step..((bz + 1) * step).min(splat.height) {
                for x in bx * step..((bx + 1) * step).min(splat.width) {
                    let at = (z * splat.width + x) as usize * 4;
                    for (k, s) in sum.iter_mut().enumerate() {
                        *s += splat.rgba[at + k] as u32;
                    }
                    n += 1;
                }
            }
            rgba.extend(sum.map(|s| ((s + n / 2) / n) as u8));
        }
    }
    // A texel's place in blocks: the fine map's coordinate times its
    // texels, over `step` and the coarse map's texels
    let (ku, kv) = (
        splat.width as f32 / (step * w) as f32,
        splat.height as f32 / (step * h) as f32,
    );
    *window = [
        window[0] * ku,
        window[1] * ku,
        window[2] * kv,
        window[3] * kv,
    ];
    flint_geometry::ground::SplatWeights::new(w, h, rgba).expect("whole blocks")
}

/// `heightmap`'s drawn vertex grid at `config`'s size: every vertex's
/// height as its chunk draws it, which is
/// [`Terrain::height_grid`](crate::Terrain::height_grid)'s answer with no
/// chunk made. What a far ring stitches to (#1890) round a tile that isn't
/// in (#1893).
pub fn grid_of(heightmap: &Heightmap, config: &TerrainConfig) -> HeightGrid {
    let res = config.chunk_resolution.max(2);
    let chunks_x = ((heightmap.width - 1) as f32 / res as f32).ceil().max(1.0) as u32;
    let chunks_z = ((heightmap.depth - 1) as f32 / res as f32).ceil().max(1.0) as u32;
    let (columns, rows) = ((chunks_x * res + 1) as usize, (chunks_z * res + 1) as usize);
    let mut heights = Vec::with_capacity(columns * rows);
    for gz in 0..rows as u32 {
        let v = grid_uv(gz, res, chunks_z);
        for gx in 0..columns as u32 {
            let u = grid_uv(gx, res, chunks_x);
            heights.push(heightmap.sample(u, v) * config.height_scale);
        }
    }
    HeightGrid {
        columns,
        rows,
        heights,
        width: grid_uv(columns as u32 - 1, res, chunks_x) * config.width,
        depth: grid_uv(rows as u32 - 1, res, chunks_z) * config.depth,
    }
}

/// The coarsest step a chunk of `res` quads takes ([`LOD_STEPS`], the ones
/// that divide it, as `chunk_levels_beside` keeps them).
pub fn step_of(res: u32) -> u32 {
    LOD_STEPS
        .iter()
        .copied()
        .filter(|s| *s == 1 || (res >= *s && res.is_multiple_of(*s)))
        .max()
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::chunk_levels_beside;
    use crate::terrain::Terrain;

    /// A 2 x 2 grid of 8-quad chunks over a bumpy map.
    fn bumpy() -> (Heightmap, TerrainConfig) {
        let n = 17u32;
        let heights = (0..n * n)
            .map(|i| {
                let (x, z) = ((i % n) as f32, (i / n) as f32);
                0.5 + 0.3 * (x * 1.7).sin() * (z * 1.3).cos()
            })
            .collect();
        let config = TerrainConfig {
            width: 32.0,
            depth: 32.0,
            height_scale: 10.0,
            chunk_resolution: 8,
            ..Default::default()
        };
        (Heightmap::from_raw(heights, n, n), config)
    }

    #[test]
    fn its_triangles_are_the_tiles_coarsest_levels_to_the_bit() {
        let (hm, config) = bumpy();
        let terrain = Terrain::generate_tile(&hm, &config, None);
        let one = stand_in(&hm, &config, None);
        let step = step_of(8) as usize;
        assert_eq!(step, 4);
        // Every triangle of every chunk's coarsest level that isn't a
        // skirt's is one of the stand-in's, vertex for vertex
        let mut theirs = Vec::new();
        for chunk in &terrain.chunks {
            let levels = chunk_levels_beside(chunk, (terrain.chunks_x, terrain.chunks_z), 0);
            let last = levels.levels.last().unwrap();
            let own = chunk.positions.len();
            for t in last.chunks(3) {
                if t.iter().all(|&i| (i as usize) < own) {
                    theirs.push(
                        t.iter()
                            .map(|&i| levels.positions[i as usize])
                            .collect::<Vec<_>>(),
                    );
                }
            }
        }
        let ours: Vec<Vec<[f32; 3]>> = one
            .indices
            .chunks(3)
            .map(|t| t.iter().map(|&i| one.positions[i as usize]).collect())
            .filter(|t: &Vec<[f32; 3]>| {
                // the skirts hang below the ground
                t.iter()
                    .all(|p| (p[1] - hm.sample(p[0] / 32.0, p[2] / 32.0) * 10.0).abs() < 1e-4)
            })
            .collect();
        assert_eq!(theirs.len(), ours.len());
        for t in &theirs {
            assert!(
                ours.contains(t),
                "a coarse triangle {t:?} the stand-in lacks"
            );
        }
    }

    #[test]
    fn its_grid_is_the_terrains_height_grid_to_the_bit() {
        let (hm, config) = bumpy();
        let terrain = Terrain::generate_tile(&hm, &config, None);
        let ours = grid_of(&hm, &config);
        let theirs = terrain.height_grid();
        assert_eq!((ours.columns, ours.rows), (theirs.columns, theirs.rows));
        assert_eq!(ours.heights, theirs.heights);
        assert_eq!((ours.width, ours.depth), (theirs.width, theirs.depth));
    }

    /// Its ground (#2287) stands exactly at the stand-in's every vertex:
    /// a point on a tile that is out reads the shape drawn there.
    #[test]
    fn its_ground_meets_every_vertex_it_draws() {
        let (hm, config) = bumpy();
        let one = stand_in(&hm, &config, None);
        let origin = [10.0, -3.0, 20.0];
        let ground = ground(
            &hm,
            &config,
            None,
            flint_core::EntityId(1),
            "t",
            origin,
            None,
        );
        let grid = 5 * 5;
        assert_eq!((ground.grid.columns, ground.grid.rows), (5, 5));
        for p in &one.positions[..grid] {
            let at = ground.height(p[0] + origin[0], p[2] + origin[2]);
            assert!((at - (p[1] + origin[1])).abs() < 1e-4, "{p:?}: {at}");
        }
        assert_eq!(ground.size, [config.width, config.depth]);
    }

    /// A coarse splat (#2287) reads a ramp where the fine map does, through
    /// its moved window: a block's mean is the ramp at the block's centre.
    /// Even with a last block cut short (66 texels in blocks of 4).
    #[test]
    fn a_coarse_splat_reads_a_ramp_where_the_fine_one_does() {
        for (width, window) in [
            (64u32, [1.0f32, 0.0, 1.0, 0.0]),
            (66, [0.9, 0.04, 0.8, 0.1]),
        ] {
            let rgba: Vec<u8> = (0..width * 8)
                .flat_map(|i| {
                    let x = (i % width) as f32;
                    [(x * 255.0 / width as f32) as u8, 0, 0, 255]
                })
                .collect();
            let fine = flint_geometry::ground::SplatWeights::new(width, 8, rgba).unwrap();
            let mut moved = window;
            let coarse = coarse_splat(&fine, 4, &mut moved);
            assert_eq!((coarse.width, coarse.height), (width.div_ceil(4), 2));
            let read = |s: &flint_geometry::ground::SplatWeights, w: [f32; 4], u: f32| {
                s.sample(u * w[0] + w[1], 0.5 * w[2] + w[3])[0]
            };
            // Away from the ends, where the two clamp differently
            for k in 2..=18 {
                let u = k as f32 / 20.0;
                let (a, b) = (read(&fine, window, u), read(&coarse, moved, u));
                assert!((a - b).abs() < 0.02, "{width} u {u}: {a} {b}");
            }
        }
    }

    #[test]
    fn its_normals_and_uvs_are_the_chunks_own() {
        let (hm, config) = bumpy();
        let terrain = Terrain::generate_tile(&hm, &config, None);
        let one = stand_in(&hm, &config, None);
        for chunk in &terrain.chunks {
            for ((p, n), uv) in chunk.positions.iter().zip(&chunk.normals).zip(&chunk.uvs) {
                if let Some(k) = one.positions.iter().position(|q| q == p) {
                    assert_eq!(one.normals[k], *n);
                    assert_eq!(one.uvs[k], *uv);
                }
            }
        }
    }

    #[test]
    fn a_skirt_hangs_under_every_edge_deep_enough_and_faces_out() {
        let (hm, config) = bumpy();
        let one = stand_in(&hm, &config, None);
        let low = one.positions.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        let ground_low = (0..17 * 17)
            .map(|i| hm.sample((i % 17) as f32 / 16.0, (i / 17) as f32 / 16.0) * 10.0)
            .fold(f32::MAX, f32::min);
        assert!(low < ground_low - 2.0, "skirts hang below the ground");
        // Every skirt triangle faces away from the middle
        let mid = [16.0, 0.0, 16.0];
        let grid = 5 * 5;
        let mut skirts = 0;
        for t in one.indices.chunks(3) {
            if t.iter().all(|&i| (i as usize) < grid) {
                continue;
            }
            skirts += 1;
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| one.positions[i as usize]);
            let (u, v) = (
                [b[0] - a[0], b[1] - a[1], b[2] - a[2]],
                [c[0] - a[0], c[1] - a[1], c[2] - a[2]],
            );
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            let out = [a[0] - mid[0], 0.0, a[2] - mid[2]];
            assert!(
                n[0] * out[0] + n[2] * out[2] > 0.0,
                "a skirt faces in: {t:?}"
            );
        }
        assert_eq!(skirts, 4 * 4 * 2);
    }

    /// Its skirts' vertices are its own and say so (#1922): `skirts` is
    /// every vertex past the grid's, the top row at the edge's own height
    /// and the bottom below it; no triangle of the ground uses one and a
    /// skirt's triangles use nothing else, so the renderer draws the
    /// skirts a few depth steps deeper and the ground as it was.
    #[test]
    fn its_skirts_share_no_vertex_with_the_ground_and_are_named() {
        let (hm, config) = bumpy();
        let one = stand_in(&hm, &config, None);
        let grid = 5 * 5;
        assert_eq!(one.skirts, vec![grid..one.positions.len() as u32]);
        // Four edges of five vertices, a top row and a bottom one each
        assert_eq!(one.positions.len() as u32 - grid, 4 * 5 * 2);
        let hung = |i: &u32| one.skirts.iter().any(|r| r.contains(i));
        for t in one.indices.chunks(3) {
            let n = t.iter().filter(|i| hung(i)).count();
            assert!(n == 0 || n == 3, "{t:?} mixes the ground and a skirt");
        }
    }
}
