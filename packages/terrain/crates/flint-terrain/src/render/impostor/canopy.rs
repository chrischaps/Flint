//! Forest tiles (#1936): past a rule's `impostor.tile` a square of ground's
//! trees of a kind are drawn as one proxy, a **canopy**: a small heightfield
//! laid over their crowns, so the far forest costs a tile's few hundred
//! triangles whatever its tree count.
//!
//! **The shell** is a grid of [`CELLS`] cells a tile side over the kind's
//! own tiles ([`super::TILE`], a far ring's [`super::FAR_TILE`]), every
//! vertex on one lattice across the world, so two tiles meet on the same
//! heights, laid over the trees' tops. Each vertex holds the canopy's height
//! and the forest there: its trees a square metre and their squared scales a
//! square metre. From a kind's trees ([`of_trees`]) it is the trees in the
//! four cells round the vertex; from a far ring's recipe ([`build`] over a
//! field) it is the density the rules would place there, so the ring's
//! hillsides carry no placements at all.
//!
//! **The crowns** are marched under it: each pixel's ray walks the crown
//! cells below the shell, each holding a cone at a spot fixed in the world
//! with the forest's chance, so the trees stand up seen from the side and
//! keep their places as the camera moves. Their spacing, width and depth
//! are the thinned cards' at the handover's end ([`CanopyLook::crowns`]), so
//! the canopy covers as much of the ground as the cards it takes over from.
//!
//! **The look** is baked from the cards' own atlas: for each of
//! [`ELEVATIONS`] heights of the eye over the horizon, the views the cards
//! would show from there, averaged round every side (a forest's trees face
//! every way): their colour, how much of the view they cover, and their
//! normals' mean (and spread) in the view's own frame. The shell is lit from
//! those the way the cards are lit from their texels, so a forest handed
//! over from cards to its canopy keeps its colour.
//!
//! **The handover** is the cards' dither (lod_fade.wgsl), a tile at a time:
//! over the band `[tile, tile * 1.25]` (`crate::scatter::band_of`) from the camera to the
//! tile's centre, the tile's cards keep the pixels whose threshold is at
//! least the amount and the canopy the rest.

use flint_pixels::impostor::{
    frame_basis, frame_direction, hemi_oct_encode, ImpostorImages, ImpostorShape,
};

use super::ImpostorInstance;

/// Cells along a tile's side: 8 m on a ground tile, 32 m on a far ring's.
pub const CELLS: u32 = 16;

/// Heights of the eye the look is baked at, from the horizon (0) to
/// straight overhead (the last), evenly in angle.
pub const ELEVATIONS: usize = 8;

/// Sides each elevation is averaged round.
const AZIMUTHS: usize = 32;

/// One tile's lattice as triangles: its `(CELLS + 1)²` vertices row by
/// row, each cell two triangles wound up (counter-clockwise seen from
/// above), the same for every tile.
pub fn lattice_indices() -> Vec<u32> {
    let n = CELLS + 1;
    let mut indices = Vec::with_capacity((CELLS * CELLS * 6) as usize);
    for z in 0..CELLS {
        for x in 0..CELLS {
            let a = z * n + x;
            let (b, c, d) = (a + 1, a + n, a + n + 1);
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    indices
}

/// Where the shell is laid on a tree, in the model's metres over its
/// origin: the top of its box, the crowns marched under it.
pub fn crown_height(images: &ImpostorImages) -> f32 {
    let s = images.shape;
    s.center[1] + s.half_extent[1]
}

/// The look's uniform (`CanopyLook` in the WGSL): three `vec4`s an
/// elevation (colour and cover; the normals' mean and spread; the unit
/// normals' mean), then the share of the forest its thinned cards keep at
/// the handover's end, the kind's seed, a tile's vertex count, and the
/// crowns ([`CanopyLook::crowns`]).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CanopyLook {
    pub bins: [[f32; 4]; ELEVATIONS * 3],
    pub misc: [f32; 4],
    /// The crown cell's side (metres), how much wider the thinned cards
    /// draw, and a crown cone's radius and depth for a tree of scale 1
    /// (metres): its radius so that from overhead it covers what the card
    /// does, its depth so that from the side it does too.
    pub crowns: [f32; 4],
}

/// One view's covered texels, summed.
#[derive(Clone, Copy, Default)]
struct ViewSums {
    covered: f32,
    texels: f32,
    albedo: [f32; 3],
    /// The texels' normals in the view's frame (right, up, toward the eye)
    normal: [f32; 3],
    unit: [f32; 3],
    /// Their squared lengths
    square: f32,
}

fn srgb_to_linear(b: u8) -> f32 {
    let c = b as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The look of a kind's atlas: what the cards show from each elevation,
/// averaged round every side, and its crowns. `spacing` is the rule's
/// (metres), `seed` the kind's, `thin` where its cards start thinning (0:
/// never) and `end` where its handover ends: the canopy shows the forest
/// the cards show there (`card_shown`'s thinning).
pub fn look_of(
    images: &ImpostorImages,
    spacing: f32,
    seed: f32,
    thin: f32,
    end: f32,
) -> CanopyLook {
    let shape = images.shape;
    let (n, cell) = (shape.frames, shape.cell as usize);
    let size = shape.size() as usize;
    // Each view's sums, from the atlas's first level
    let mut views = vec![ViewSums::default(); (n * n) as usize];
    for j in 0..n {
        for i in 0..n {
            let d = frame_direction(n, i, j);
            let (right, up) = frame_basis(d);
            let s = &mut views[(j * n + i) as usize];
            s.texels = (cell * cell) as f32;
            for y in 0..cell {
                for x in 0..cell {
                    let at = ((j as usize * cell + y) * size + i as usize * cell + x) * 4;
                    let a = &images.albedo[at..at + 4];
                    if (a[3] as f32) < 0.5 * 255.0 {
                        continue;
                    }
                    let m = &images.normal[at..at + 4];
                    let nm = [
                        m[0] as f32 / 255.0 * 2.0 - 1.0,
                        m[1] as f32 / 255.0 * 2.0 - 1.0,
                        m[2] as f32 / 255.0 * 2.0 - 1.0,
                    ];
                    let local = [dot(nm, right), dot(nm, up), dot(nm, d)];
                    let len = dot(local, local).sqrt().max(1e-6);
                    s.covered += 1.0;
                    for k in 0..3 {
                        s.albedo[k] += srgb_to_linear(a[k]);
                        s.normal[k] += local[k];
                        s.unit[k] += local[k] / len;
                    }
                    s.square += len * len;
                }
            }
        }
    }
    let mut bins = [[0.0f32; 4]; ELEVATIONS * 3];
    for e in 0..ELEVATIONS {
        let theta = e as f32 / (ELEVATIONS - 1) as f32 * std::f32::consts::FRAC_PI_2;
        // Weighted sums over the sides and each side's four views (the
        // shader's bilinear pick, impostor_shader.wgsl's `card`)
        let mut cover = 0.0;
        let mut weight = 0.0;
        let (mut covered, mut albedo, mut normal, mut unit, mut square) =
            (0.0, [0.0f32; 3], [0.0f32; 3], [0.0f32; 3], 0.0);
        for a in 0..AZIMUTHS {
            let phi = (a as f32 + 0.5) / AZIMUTHS as f32 * std::f32::consts::TAU;
            let d = [
                theta.cos() * phi.cos(),
                theta.sin(),
                theta.cos() * phi.sin(),
            ];
            let enc = hemi_oct_encode(d);
            let nf = n as f32;
            let g = [
                ((enc[0] * 0.5 + 0.5) * nf - 0.5).clamp(0.0, nf - 1.0),
                ((enc[1] * 0.5 + 0.5) * nf - 0.5).clamp(0.0, nf - 1.0),
            ];
            let (i0, j0) = (g[0].floor() as u32, g[1].floor() as u32);
            let (fx, fy) = (g[0] - i0 as f32, g[1] - j0 as f32);
            let (i1, j1) = ((i0 + 1).min(n - 1), (j0 + 1).min(n - 1));
            for (i, j, w) in [
                (i0, j0, (1.0 - fx) * (1.0 - fy)),
                (i1, j0, fx * (1.0 - fy)),
                (i0, j1, (1.0 - fx) * fy),
                (i1, j1, fx * fy),
            ] {
                let s = &views[(j * n + i) as usize];
                weight += w;
                cover += w * s.covered / s.texels.max(1.0);
                covered += w * s.covered;
                square += w * s.square;
                for k in 0..3 {
                    albedo[k] += w * s.albedo[k];
                    normal[k] += w * s.normal[k];
                    unit[k] += w * s.unit[k];
                }
            }
        }
        let c = covered.max(1e-6);
        let mean = normal.map(|v| v / c);
        let spread = (square / c - dot(mean, mean)).max(0.0).sqrt();
        bins[e * 3] = [
            albedo[0] / c,
            albedo[1] / c,
            albedo[2] / c,
            cover / weight.max(1e-6),
        ];
        bins[e * 3 + 1] = [mean[0], mean[1], mean[2], spread];
        bins[e * 3 + 2] = [unit[0] / c, unit[1] / c, unit[2] / c, 0.0];
    }
    CanopyLook {
        bins,
        misc: [0.0, seed, 0.0, ((CELLS + 1) * (CELLS + 1)) as f32],
        crowns: [0.0; 4],
    }
    .with_crowns(shape, spacing, thin, end)
}

impl CanopyLook {
    /// The crowns of a forest thrown `spacing` apart whose cards start
    /// thinning at `thin` (0: never), as they show at `end`.
    fn with_crowns(mut self, shape: ImpostorShape, spacing: f32, thin: f32, end: f32) -> Self {
        let side = 2.0 * shape.radius;
        let area = side * side;
        let keep = if thin > 0.0 && end > 0.0 {
            (thin / end).min(1.0)
        } else {
            1.0
        };
        let widen = (1.0 / keep.sqrt()).min(super::MAX_WIDEN);
        // A cell a dart cell of the kept forest: a tree in each at most
        let cell = (spacing.max(0.1) / (2.0 * keep).sqrt()).max(0.1);
        // A cone's top view is a disc, its side a triangle
        let (top, flank) = (self.bins[(ELEVATIONS - 1) * 3][3], self.bins[0][3]);
        let radius = (top * area / std::f32::consts::PI).sqrt().max(1e-3);
        let depth = (flank * area / radius)
            .min(2.0 * shape.half_extent[1])
            .max(1e-3);
        self.misc[0] = keep;
        self.crowns = [cell, widen, radius, depth];
        self
    }
}

/// One tile's shell: its key (row, column, as [`super::tile_by`] keys the
/// cards' squares), the centre its handover is measured to, its box, and
/// its `(CELLS + 1)²` vertices, row by row: position and the trees' squared
/// scales a square metre, then the normal and the trees a square metre.
#[derive(Clone, Debug, PartialEq)]
pub struct CanopyTile {
    pub key: (i64, i64),
    pub centre: [f32; 3],
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub vertices: Vec<[f32; 8]>,
}

/// What a lattice point is: the canopy's height there, and the forest's
/// trees' squared scales and trees a square metre (0 trees: no forest).
pub type Point = Option<(f32, f32, f32)>;

/// The shells of the tiles `keys` of `side` metres, each from `at` on the
/// lattice of [`CELLS`] cells a tile (point `(ix, iz)` at world
/// `(ix, iz) * side / CELLS`). A tile with no forest anywhere is left out.
/// A point with no height takes the mean of its tile's; it is a corner only
/// of forestless cells, which draw nothing.
pub fn build(
    keys: impl IntoIterator<Item = (i64, i64)>,
    side: f32,
    mut at: impl FnMut(i64, i64) -> Point,
) -> Vec<CanopyTile> {
    let cells = CELLS as i64;
    let step = side / CELLS as f32;
    // A tile's points and one more ring round them, for the normals
    let wide = (cells + 3) as usize;
    let mut tiles = Vec::new();
    for (row, col) in keys {
        let (x0, z0) = (col * cells - 1, row * cells - 1);
        let points: Vec<Point> = (0..wide as i64)
            .flat_map(|z| (0..wide as i64).map(move |x| (x, z)))
            .map(|(x, z)| at(x0 + x, z0 + z))
            .collect();
        let inner = |x: usize, z: usize| points[(z + 1) * wide + x + 1];
        let n = CELLS as usize + 1;
        let forested: Vec<f32> = (0..n * n)
            .filter_map(|k| inner(k % n, k / n).filter(|p| p.2 > 0.0).map(|p| p.0))
            .collect();
        if forested.is_empty() {
            continue;
        }
        let known: Vec<f32> = (0..n * n)
            .filter_map(|k| inner(k % n, k / n).map(|p| p.0))
            .collect();
        let fill = known.iter().sum::<f32>() / known.len().max(1) as f32;
        let height = |x: usize, z: usize| points[z * wide + x].map_or(fill, |p| p.0);
        let mut vertices = Vec::with_capacity(n * n);
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for z in 0..n {
            for x in 0..n {
                let (h, squares, trees) = inner(x, z).unwrap_or((fill, 0.0, 0.0));
                let (wx, wz) = (x + 1, z + 1);
                let dx = (height(wx + 1, wz) - height(wx - 1, wz)) / (2.0 * step);
                let dz = (height(wx, wz + 1) - height(wx, wz - 1)) / (2.0 * step);
                let len = (dx * dx + 1.0 + dz * dz).sqrt();
                vertices.push([
                    (col * cells + x as i64) as f32 * step,
                    h,
                    (row * cells + z as i64) as f32 * step,
                    squares,
                    -dx / len,
                    1.0 / len,
                    -dz / len,
                    trees,
                ]);
                lo = lo.min(h);
                hi = hi.max(h);
            }
        }
        let mean = forested.iter().sum::<f32>() / forested.len() as f32;
        tiles.push(CanopyTile {
            key: (row, col),
            centre: [(col as f32 + 0.5) * side, mean, (row as f32 + 0.5) * side],
            min: [col as f32 * side, lo, row as f32 * side],
            max: [(col + 1) as f32 * side, hi, (row + 1) as f32 * side],
            vertices,
        });
    }
    tiles
}

/// A cell's trees, summed.
#[derive(Clone, Copy, Default)]
struct CellSums {
    trees: f32,
    squares: f32,
    /// Their canopy heights (origin's height plus `crown` times the scale)
    tops: f32,
}

/// The shells over `trees`' own tiles of `side` metres: each vertex the
/// trees in the four cells round it, counting only the cells of tiles that
/// hold any of these trees (so where a terrain's trees end at its border,
/// or a tile has none, the forest's edge isn't thinned by ground it never
/// covered). `crown` is [`crown_height`].
pub fn of_trees(trees: &[ImpostorInstance], side: f32, crown: f32) -> Vec<CanopyTile> {
    use std::collections::{BTreeSet, HashMap};
    let cells = CELLS as i64;
    let step = side / CELLS as f32;
    let mut sums: HashMap<(i64, i64), CellSums> = HashMap::new();
    let mut keys = BTreeSet::new();
    for t in trees {
        let (x, z) = (t.base[0], t.base[2]);
        let (cx, cz) = ((x / step).floor() as i64, (z / step).floor() as i64);
        let s = sums.entry((cz, cx)).or_default();
        let scale = t.base[3];
        s.trees += 1.0;
        s.squares += scale * scale;
        s.tops += t.base[1] + crown * scale;
        keys.insert((cz.div_euclid(cells), cx.div_euclid(cells)));
    }
    let area = step * step;
    build(keys.iter().copied(), side, |ix, iz| {
        let (mut trees, mut squares, mut tops, mut counted) = (0.0, 0.0, 0.0, 0.0);
        for (cz, cx) in [(iz - 1, ix - 1), (iz - 1, ix), (iz, ix - 1), (iz, ix)] {
            if !keys.contains(&(cz.div_euclid(cells), cx.div_euclid(cells))) {
                continue;
            }
            counted += 1.0;
            if let Some(s) = sums.get(&(cz, cx)) {
                trees += s.trees;
                squares += s.squares;
                tops += s.tops;
            }
        }
        if trees > 0.0 {
            return Some((
                tops / trees,
                squares / (counted * area),
                trees / (counted * area),
            ));
        }
        // No tree here: the height of the nearest ring of cells with some,
        // so the edge of the forest leans on its own crowns
        for r in 1..=3i64 {
            let (mut t, mut h) = (0.0, 0.0);
            for cz in iz - 1 - r..=iz + r {
                for cx in ix - 1 - r..=ix + r {
                    if let Some(s) = sums.get(&(cz, cx)) {
                        t += s.trees;
                        h += s.tops;
                    }
                }
            }
            if t > 0.0 {
                return Some((h / t, 0.0, 0.0));
            }
        }
        None
    })
}

/// The tile keys (row, column) of `side`-metre squares overlapping the box
/// `min..max` (world x, z).
pub fn keys_over(min: [f32; 2], max: [f32; 2], side: f32) -> Vec<(i64, i64)> {
    let lo = |v: f32| (v / side).floor() as i64;
    // A box ending on a square's edge reaches no further
    let hi = |v: f32, from: f32| ((v / side).ceil() as i64 - 1).max(lo(from));
    let mut keys = Vec::new();
    for row in lo(min[1])..=hi(max[1], min[1]) {
        for col in lo(min[0])..=hi(max[0], min[0]) {
            keys.push((row, col));
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(x: f32, y: f32, z: f32, scale: f32) -> ImpostorInstance {
        ImpostorInstance::new([x, y, z], scale, 0.0, super::super::ALWAYS)
    }

    /// A tile's shell is its trees' canopy: on their crowns, as dense as
    /// they are, and two tiles of one forest meet on the same vertices.
    #[test]
    fn a_tiles_canopy_lies_on_its_trees_crowns_and_meets_its_neighbour() {
        // A tree every 4 m over two 128 m tiles side by side, scale 2, on
        // ground 10 m up
        let mut trees = Vec::new();
        for z in 0..32 {
            for x in 0..64 {
                trees.push(tree(x as f32 * 4.0 + 2.0, 10.0, z as f32 * 4.0 + 2.0, 2.0));
            }
        }
        let tiles = of_trees(&trees, 128.0, 5.0);
        assert_eq!(tiles.len(), 2);
        let n = CELLS as usize + 1;
        for t in &tiles {
            assert_eq!(t.vertices.len(), n * n);
            for v in &t.vertices {
                // 10 m up and 5 m of crown at scale 2
                assert!((v[1] - 20.0).abs() < 1e-4, "{v:?}");
                // A tree a 16 m², each 4 squared scale: 0.25 a m²
                assert!((v[3] - 0.25).abs() < 1e-5, "{v:?}");
                assert!((v[7] - 1.0 / 16.0).abs() < 1e-6, "{v:?}");
                assert!((v[5] - 1.0).abs() < 1e-5);
            }
            assert!((t.centre[1] - 20.0).abs() < 1e-4);
        }
        // The shared edge: the left tile's last column is the right's first
        let (a, b) = (&tiles[0], &tiles[1]);
        for z in 0..n {
            assert_eq!(a.vertices[z * n + n - 1], b.vertices[z * n]);
        }
    }

    /// Where a forest ends at its terrain's edge (no tile past it), the
    /// edge keeps its density; where it ends inside a tile, the density
    /// falls to nothing over a cell.
    #[test]
    fn a_forests_edge_is_thinned_only_where_its_ground_goes_on() {
        let mut trees = Vec::new();
        for z in 0..32 {
            for x in 0..16 {
                trees.push(tree(x as f32 * 4.0 + 2.0, 0.0, z as f32 * 4.0 + 2.0, 1.0));
            }
        }
        let tiles = of_trees(&trees, 128.0, 5.0);
        assert_eq!(tiles.len(), 1);
        let n = CELLS as usize + 1;
        let v = &tiles[0].vertices;
        // The tile's left edge, x = 0: the tile's own cells alone
        assert!((v[5 * n][3] - 1.0 / 16.0).abs() < 1e-6);
        // x = 64 m, where the trees stop mid-tile: half its cells have none
        assert!((v[5 * n + 8][3] - 0.5 / 16.0).abs() < 1e-6);
        assert_eq!(v[5 * n + 9][3], 0.0);
        // Past it, the height still leans on the crowns nearby
        assert!((v[5 * n + 9][1] - 5.0).abs() < 1e-4);
    }

    #[test]
    fn a_tile_without_forest_is_left_out_and_keys_cover_a_box() {
        let tiles = build([(0, 0), (0, 1)], 100.0, |ix, _| {
            let d = if ix > CELLS as i64 + 2 { 0.1 } else { 0.0 };
            Some((1.0, d, d))
        });
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].key, (0, 1));
        assert_eq!(
            keys_over([-10.0, 0.0], [250.0, 100.0], 100.0),
            vec![(0, -1), (0, 0), (0, 1), (0, 2)]
        );
    }

    /// A view that is all one colour, half covered, normals all facing
    /// the eye: every elevation reads that colour, half cover, a mean
    /// normal toward the eye and no spread.
    #[test]
    fn the_look_is_the_views_colour_cover_and_normals() {
        use flint_pixels::impostor::ImpostorShape;
        let shape = ImpostorShape {
            frames: 4,
            cell: 8,
            center: [0.0, 1.0, 0.0],
            radius: 2.0,
            half_extent: [1.0; 3],
        };
        let size = shape.size() as usize;
        let mut albedo = vec![0u8; size * size * 4];
        let mut normal = vec![0u8; size * size * 4];
        for j in 0..4u32 {
            for i in 0..4u32 {
                let d = frame_direction(4, i, j);
                for y in 0..8usize {
                    for x in 0..4usize {
                        let at = ((j as usize * 8 + y) * size + i as usize * 8 + x) * 4;
                        albedo[at..at + 4].copy_from_slice(&[188, 188, 188, 255]);
                        let e = d.map(|c| ((c * 0.5 + 0.5) * 255.0).round() as u8);
                        normal[at..at + 4].copy_from_slice(&[e[0], e[1], e[2], 255]);
                    }
                }
            }
        }
        let look = look_of(
            &ImpostorImages {
                shape,
                albedo,
                normal,
            },
            3.0,
            1.0,
            0.0,
            0.0,
        );
        let lin = srgb_to_linear(188);
        for e in 0..ELEVATIONS {
            let [r, _, _, cover] = look.bins[e * 3];
            assert!((r - lin).abs() < 1e-4);
            assert!((cover - 0.5).abs() < 1e-4);
            let [nx, ny, nz, spread] = look.bins[e * 3 + 1];
            assert!(
                nx.abs() < 0.02 && ny.abs() < 0.02 && (nz - 1.0).abs() < 0.02,
                "{e}"
            );
            assert!(spread < 0.05);
        }
        assert_eq!(look.misc, [1.0, 1.0, 0.0, 289.0]);
        // Unthinned: a cell of 3 / sqrt 2, a disc of half the 16 m² view,
        // a cone as deep as its triangle covers half the view, but no
        // deeper than the box is high
        let [cell, widen, radius, depth] = look.crowns;
        assert!((cell - 3.0 / 2f32.sqrt()).abs() < 1e-5);
        assert_eq!(widen, 1.0);
        assert!((radius - (8.0 / std::f32::consts::PI).sqrt()).abs() < 1e-4);
        assert!((depth - 2.0).abs() < 1e-5);
        // Kept a quarter at the handover's end: cells twice as wide, the
        // kept cards 1.5 times as wide (the most they widen)
        let thinned = look.with_crowns(shape, 3.0, 100.0, 400.0);
        assert_eq!(thinned.misc[0], 0.25);
        assert!((thinned.crowns[0] - 2.0 * cell).abs() < 1e-5);
        assert_eq!(thinned.crowns[1], 1.5);
    }
}
