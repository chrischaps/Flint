//! The wall as triangles: surface nets over a [`Field`], chunk by chunk.
//!
//! Space is a grid of cells `cell` metres across. A cell the wall passes
//! through (its eight corners are not all open or all rock) gets one
//! vertex, at the mean of where the wall crosses its edges; every grid
//! edge the wall crosses gets a quad joining the four cells round it. No
//! table, and the triangles come out even.
//!
//! Chunks are meshed apart and in parallel. A chunk reads a layer of cells
//! past its low sides, so the vertices it shares with its neighbours are
//! worked out twice from the same samples and land on the same spot: the
//! chunks meet with no crack. Most of a chunk is far from any wall, so its
//! samples are taken in blocks, and a block whose middle is farther from
//! the wall than the block is wide is filled without asking the field.

use crate::field::Field;

type V3 = [f32; 3];

/// Cells along a chunk's side.
pub const CHUNK_CELLS: usize = 32;

/// Corners along a sample block's side.
const BLOCK: usize = 8;

/// How much faster than a metre a metre the field may change: its
/// openings are true distances, and the rock's character and the
/// formations steepen it.
const STEEPEST: f32 = 2.2;

/// One chunk's share of the wall.
#[derive(Clone, Debug, Default)]
pub struct Chunk {
    pub positions: Vec<V3>,
    /// Unit, pointing into the open.
    pub normals: Vec<V3>,
    /// `[open, formation]` a vertex: how open the space before it is (1
    /// in the middle of a room's wall, toward 0 deep in a crevice) and how
    /// much of a formation it is.
    pub shade: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    /// The box its vertices are in.
    pub min: V3,
    pub max: V3,
}

/// What to make of each vertex beyond its position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    /// Positions and triangles: a collider's mesh.
    Shape,
    /// Normals and shade too: a drawn mesh.
    Drawn,
}

/// The grid a field is meshed on.
#[derive(Clone, Copy, Debug)]
struct Grid {
    origin: V3,
    cell: f32,
    /// Cells along each axis
    cells: [usize; 3],
}

impl Grid {
    fn of(field: &Field, cell: f32) -> Grid {
        let (lo, hi) = field.bounds;
        let mut cells = [0; 3];
        for a in 0..3 {
            cells[a] = (((hi[a] - lo[a]) / cell).floor() as usize).max(1);
        }
        Grid {
            origin: lo,
            cell,
            cells,
        }
    }

    /// The corner at grid coordinates `c`.
    fn corner(&self, c: [i64; 3]) -> V3 {
        [
            self.origin[0] + c[0] as f32 * self.cell,
            self.origin[1] + c[1] as f32 * self.cell,
            self.origin[2] + c[2] as f32 * self.cell,
        ]
    }

    fn has_cell(&self, c: [i64; 3]) -> bool {
        (0..3).all(|a| c[a] >= 0 && (c[a] as usize) < self.cells[a])
    }
}

/// The whole wall of `field`, at `cell` metres a cell: every chunk that
/// has any of it.
pub fn mesh(field: &Field, cell: f32, detail: Detail) -> Vec<Chunk> {
    let grid = Grid::of(field, cell);
    let n = CHUNK_CELLS;
    let count = [
        grid.cells[0].div_ceil(n),
        grid.cells[1].div_ceil(n),
        grid.cells[2].div_ceil(n),
    ];
    let mut wanted = Vec::new();
    for z in 0..count[2] {
        for y in 0..count[1] {
            for x in 0..count[0] {
                wanted.push([x, y, z]);
            }
        }
    }
    let made = in_parallel(&wanted, |at| mesh_chunk(field, &grid, *at, detail));
    made.into_iter().flatten().collect()
}

/// `work` over every item, on every core where there are threads, in the
/// items' order.
fn in_parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(items.len().max(1));
        if threads > 1 {
            let next = AtomicUsize::new(0);
            let mut slots: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
            let done = std::sync::Mutex::new(&mut slots);
            std::thread::scope(|scope| {
                for _ in 0..threads {
                    scope.spawn(|| loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= items.len() {
                            break;
                        }
                        let made = work(&items[i]);
                        done.lock().unwrap()[i] = Some(made);
                    });
                }
            });
            return slots.into_iter().map(|s| s.unwrap()).collect();
        }
    }
    items.iter().map(work).collect()
}

/// One chunk's wall, or nothing when no wall passes through it.
fn mesh_chunk(field: &Field, grid: &Grid, at: [usize; 3], detail: Detail) -> Option<Chunk> {
    let n = CHUNK_CELLS as i64;
    let h = grid.cell;
    // The chunk's first cell, and corners from one cell before it to its
    // far side: `s` a side
    let base = [at[0] as i64 * n, at[1] as i64 * n, at[2] as i64 * n];
    let s = CHUNK_CELLS + 2;

    // The whole chunk far from any wall?
    let half = (s as f32 * h) * 0.5;
    let middle = grid.corner([
        base[0] - 1 + s as i64 / 2,
        base[1] - 1 + s as i64 / 2,
        base[2] - 1 + s as i64 / 2,
    ]);
    if field.distance(middle).abs() > (half * 1.7321 + h) * STEEPEST {
        return None;
    }

    // Samples, a block at a time
    let mut samples = vec![0.0f32; s * s * s];
    let index = |x: usize, y: usize, z: usize| (z * s + y) * s + x;
    let blocks = s.div_ceil(BLOCK);
    for bz in 0..blocks {
        for by in 0..blocks {
            for bx in 0..blocks {
                let lo = [bx * BLOCK, by * BLOCK, bz * BLOCK];
                let hi = [
                    (lo[0] + BLOCK).min(s),
                    (lo[1] + BLOCK).min(s),
                    (lo[2] + BLOCK).min(s),
                ];
                let mid = [
                    base[0] - 1 + (lo[0] + hi[0]) as i64 / 2,
                    base[1] - 1 + (lo[1] + hi[1]) as i64 / 2,
                    base[2] - 1 + (lo[2] + hi[2]) as i64 / 2,
                ];
                let d = field.distance(grid.corner(mid));
                let far = (BLOCK as f32 * h * 0.5 * 1.7321 + h * 2.0) * STEEPEST;
                for z in lo[2]..hi[2] {
                    for y in lo[1]..hi[1] {
                        for x in lo[0]..hi[0] {
                            samples[index(x, y, z)] = if d.abs() > far {
                                d
                            } else {
                                field.distance(grid.corner([
                                    base[0] - 1 + x as i64,
                                    base[1] - 1 + y as i64,
                                    base[2] - 1 + z as i64,
                                ]))
                            };
                        }
                    }
                }
            }
        }
    }

    // A vertex for each cell the wall passes through. Cells are indexed
    // from the one before the chunk's first: `c` a side
    let c = CHUNK_CELLS + 1;
    const NONE: u32 = u32::MAX;
    let mut cell_vertex = vec![NONE; c * c * c];
    let cell_index = |x: usize, y: usize, z: usize| (z * c + y) * c + x;
    let mut chunk = Chunk {
        min: [f32::MAX; 3],
        max: [f32::MIN; 3],
        ..Default::default()
    };
    // A cell's twelve edges, as pairs of its corners (bit 0 x, 1 y, 2 z)
    const EDGES: [(usize, usize); 12] = [
        (0, 1),
        (2, 3),
        (4, 5),
        (6, 7),
        (0, 2),
        (1, 3),
        (4, 6),
        (5, 7),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    for z in 0..c {
        for y in 0..c {
            for x in 0..c {
                let cell = [
                    base[0] - 1 + x as i64,
                    base[1] - 1 + y as i64,
                    base[2] - 1 + z as i64,
                ];
                if !grid.has_cell(cell) {
                    continue;
                }
                let mut d = [0.0f32; 8];
                let mut inside = 0;
                for (k, slot) in d.iter_mut().enumerate() {
                    *slot = samples[index(x + (k & 1), y + ((k >> 1) & 1), z + ((k >> 2) & 1))];
                    if *slot < 0.0 {
                        inside += 1;
                    }
                }
                if inside == 0 || inside == 8 {
                    continue;
                }
                let mut sum = [0.0f32; 3];
                let mut crossings = 0.0;
                for (a, b) in EDGES {
                    if (d[a] < 0.0) == (d[b] < 0.0) {
                        continue;
                    }
                    let t = d[a] / (d[a] - d[b]);
                    for (axis, s) in sum.iter_mut().enumerate() {
                        let ca = ((a >> axis) & 1) as f32;
                        let cb = ((b >> axis) & 1) as f32;
                        *s += ca + (cb - ca) * t;
                    }
                    crossings += 1.0;
                }
                let corner = grid.corner(cell);
                let p = [
                    corner[0] + sum[0] / crossings * h,
                    corner[1] + sum[1] / crossings * h,
                    corner[2] + sum[2] / crossings * h,
                ];
                cell_vertex[cell_index(x, y, z)] = chunk.positions.len() as u32;
                chunk.positions.push(p);
            }
        }
    }
    if chunk.positions.is_empty() {
        return None;
    }

    // A quad for each grid edge the wall crosses, of the edges that start
    // at one of the chunk's own cells' low corner
    let mut used = vec![false; chunk.positions.len()];
    for z in 1..c {
        for y in 1..c {
            for x in 1..c {
                let here = [x, y, z];
                let d0 = samples[index(x, y, z)];
                for axis in 0..3 {
                    let (b, cc) = ((axis + 1) % 3, (axis + 2) % 3);
                    let mut far = here;
                    far[axis] += 1;
                    let d1 = samples[index(far[0], far[1], far[2])];
                    if (d0 < 0.0) == (d1 < 0.0) {
                        continue;
                    }
                    // The four cells round the edge, counter-clockwise
                    // seen from its far end
                    let cell_at = |db: usize, dc: usize| {
                        let mut q = here;
                        q[b] -= db;
                        q[cc] -= dc;
                        cell_vertex[cell_index(q[0], q[1], q[2])]
                    };
                    let quad = [cell_at(1, 1), cell_at(0, 1), cell_at(0, 0), cell_at(1, 0)];
                    if quad.contains(&NONE) {
                        continue;
                    }
                    // Faces look into the open: toward the edge's near
                    // end when that is the open one
                    let order: [usize; 6] = if d1 < 0.0 {
                        [0, 1, 2, 0, 2, 3]
                    } else {
                        [0, 2, 1, 0, 3, 2]
                    };
                    for k in order {
                        chunk.indices.push(quad[k]);
                        used[quad[k] as usize] = true;
                    }
                }
            }
        }
    }
    if chunk.indices.is_empty() {
        return None;
    }

    // Only the vertices a triangle uses, in their first order
    let mut renumber = vec![NONE; used.len()];
    let mut positions = Vec::new();
    for (i, p) in chunk.positions.iter().enumerate() {
        if used[i] {
            renumber[i] = positions.len() as u32;
            positions.push(*p);
        }
    }
    for i in &mut chunk.indices {
        *i = renumber[*i as usize];
    }
    chunk.positions = positions;
    for p in &chunk.positions {
        for (a, &v) in p.iter().enumerate() {
            chunk.min[a] = chunk.min[a].min(v);
            chunk.max[a] = chunk.max[a].max(v);
        }
    }

    if detail == Detail::Drawn {
        chunk.normals.reserve(chunk.positions.len());
        chunk.shade.reserve(chunk.positions.len());
        for &p in &chunk.positions {
            let g = field.gradient(p);
            let n = [-g[0], -g[1], -g[2]];
            // How open the space before the wall is: the field a few
            // steps out along the normal, against how far out that is
            let mut open = 0.0;
            for reach in [0.35f32, 0.9, 2.0] {
                let q = [
                    p[0] + n[0] * reach,
                    p[1] + n[1] * reach,
                    p[2] + n[2] * reach,
                ];
                open += (-field.distance(q) / reach).clamp(0.0, 1.0);
            }
            chunk.normals.push(n);
            chunk.shade.push([open / 3.0, field.formation(p)]);
        }
    }
    Some(chunk)
}

/// Every chunk's triangles as one mesh, for a collider: positions, and
/// triangles as triples of indices into them.
pub fn merged(chunks: &[Chunk]) -> (Vec<V3>, Vec<[u32; 3]>) {
    let mut positions = Vec::new();
    let mut triangles = Vec::new();
    for chunk in chunks {
        let first = positions.len() as u32;
        positions.extend_from_slice(&chunk.positions);
        triangles.extend(
            chunk
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| [t[0] + first, t[1] + first, t[2] + first]),
        );
    }
    (positions, triangles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe::Recipe;

    fn sub(a: V3, b: V3) -> V3 {
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    }

    fn cross(a: V3, b: V3) -> V3 {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    }

    fn dot(a: V3, b: V3) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }

    /// A smooth round room 20 m across, big enough to span chunks.
    fn round_room() -> Field {
        Field::new(
            &Recipe::parse(
                r#"
                [cave]
                cell = 0.5
                [rock]
                warp = 0.0
                detail = 0.0
                strata = 0.0
                [[room]]
                center = [1.0, 2.0, 3.0]
                size = [10.0, 10.0, 10.0]
                "#,
            )
            .unwrap(),
        )
    }

    #[test]
    fn a_round_room_meshes_as_a_sphere_whose_faces_look_inward() {
        let field = round_room();
        let chunks = mesh(&field, 0.5, Detail::Drawn);
        assert!(chunks.len() > 1, "one chunk: the seams aren't tested");
        let center = [1.0, 2.0, 3.0];
        let mut triangles = 0;
        for chunk in &chunks {
            for (p, n) in chunk.positions.iter().zip(&chunk.normals) {
                let r = dot(sub(*p, center), sub(*p, center)).sqrt();
                assert!((r - 10.0).abs() < 0.3, "a vertex {r} m from the middle");
                // The normal points back at the middle
                assert!(dot(*n, sub(center, *p)) / r > 0.97);
            }
            for t in chunk.indices.as_chunks::<3>().0 {
                let (a, b, c) = (
                    chunk.positions[t[0] as usize],
                    chunk.positions[t[1] as usize],
                    chunk.positions[t[2] as usize],
                );
                let face = cross(sub(b, a), sub(c, a));
                let mid = [
                    (a[0] + b[0] + c[0]) / 3.0,
                    (a[1] + b[1] + c[1]) / 3.0,
                    (a[2] + b[2] + c[2]) / 3.0,
                ];
                // Counter-clockwise seen from inside the room
                assert!(
                    dot(face, sub(center, mid)) >= 0.0,
                    "a face looks into the rock"
                );
                triangles += 1;
            }
            assert!(chunk.shade.iter().all(|s| s[0] > 0.8 && s[1] == 0.0));
        }
        // A sphere's area over a triangle's, within a third
        let expected = 4.0 * std::f32::consts::PI * 100.0 / (0.5 * 0.5 * 0.5);
        assert!(
            (triangles as f32) > expected * 0.66 && (triangles as f32) < expected * 1.5,
            "{triangles} triangles, about {expected} expected"
        );
    }

    #[test]
    fn chunks_meet_with_no_crack() {
        let field = round_room();
        let chunks = mesh(&field, 0.5, Detail::Shape);
        let (positions, triangles) = merged(&chunks);
        // Closed: every edge of the welded mesh is shared by two faces
        let mut weld = std::collections::HashMap::new();
        let key = |p: V3| [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()];
        let mut edges = std::collections::HashMap::new();
        for t in &triangles {
            let ids: Vec<usize> = t
                .iter()
                .map(|&i| {
                    let n = weld.len();
                    *weld.entry(key(positions[i as usize])).or_insert(n)
                })
                .collect();
            for (a, b) in [(0, 1), (1, 2), (2, 0)] {
                let e = (ids[a].min(ids[b]), ids[a].max(ids[b]));
                *edges.entry(e).or_insert(0) += 1;
            }
        }
        let open = edges.values().filter(|&&n| n != 2).count();
        assert_eq!(
            open,
            0,
            "{open} edges of {} are not shared by two faces",
            edges.len()
        );
    }

    #[test]
    fn a_mouth_is_left_open_at_the_height_the_recipe_names() {
        let field = Field::new(
            &Recipe::parse(
                r#"
                [cave]
                cell = 0.5
                open_above = 4.0
                [rock]
                warp = 0.0
                detail = 0.0
                strata = 0.0
                [[room]]
                center = [0.0, 0.0, 0.0]
                size = [8.0, 8.0, 8.0]
                "#,
            )
            .unwrap(),
        );
        let chunks = mesh(&field, 0.5, Detail::Shape);
        let top = chunks.iter().map(|c| c.max[1]).fold(f32::MIN, f32::max);
        assert!(top <= 4.0 && top > 3.0, "the wall reaches {top}");
    }
}
