//! A far ring (#1890): the mountains past the playable ground, seen and
//! never touched.
//!
//! A terrain whose component says `far = true` is made from its recipe as
//! any other, but it is drawn as **one mesh**, and it is nobody's ground: no
//! collider, no `SceneGround` tile (so no `terrain_height`, no grass), no
//! scatter, and it casts no shadow. What it has to do is be seen, out to the
//! horizon, at one draw's cost.
//!
//! **Coarser with distance.** The ring is cut into chunks of
//! `chunk_resolution` quads, as a terrain is, and each chunk takes one step
//! through its samples for good, by how far it lies from the playable
//! ground ([`Footprint`]): every sample within `lod_distance`, every second
//! to twice that, every fourth to four times, every eighth past it, so a
//! cell covers about the same share of the screen near and far. Where two
//! steps meet, each side hangs a skirt as deep as the slit can open
//! ([`chunk.rs`](crate::chunk)'s rule, #1822). The camera never leaves the
//! playable ground, so the steps can be fixed at the load.
//!
//! **A hole where the playable ground is.** Every cell of the ring over the
//! [`Footprint`] is left out, so the two never draw over each other and
//! nothing fights in depth. The ring's inner edge then stands half a cell
//! to a cell and a half outside the footprint, and a strip stitches it to
//! the playable ground's own border vertices, at their heights, so the two
//! surfaces meet at one line with no slit.
//!
//! **Its heights lean on the border.** Near the playable ground the ring
//! takes the height of the border's nearest point, and it rises (or falls)
//! to its own recipe's heights over `far_blend` metres, eased by a
//! smoothstep: the playable ground's ridges run on into the ring, and the
//! ring's mountains stand up behind them.
//!
//! **Its forest runs on** (#1944). The ring's own `[[scatter]]` is placed
//! off the playable ground and out to `far_reach`, on the heights it draws
//! ([`FarSurface`]), and every tree is a card alone
//! ([`crate::scatter::far_placed`]): no entity, no collider, no shadow.
//! Where the playable ground's forest stops at its border, the ring's
//! carries on.

use crate::heightmap::Heightmap;
use crate::terrain::TerrainConfig;
use flint_geometry::ground::SceneGround;
use flint_geometry::terrain_chunk::TerrainChunk;

/// The steps a far ring's chunks take through its samples, nearest first.
pub const FAR_STEPS: [u32; 4] = [1, 2, 4, 8];

/// How far the ring's heights take to rise from the playable ground's
/// border to their own, when the component says nothing (metres).
pub const DEFAULT_BLEND: f32 = 1000.0;

/// How far from the playable ground the ring's forest reaches, when the
/// component says nothing (metres, #1944).
pub const DEFAULT_REACH: f32 = 3000.0;

/// What a terrain's component says about being a far ring: `far = true`,
/// `far_blend` and `far_reach`. `None` for a terrain that is ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FarRing {
    /// Metres from the playable ground's border over which the ring's
    /// heights rise from the border's to the recipe's.
    pub blend: f32,
    /// Metres from the playable ground's border out to which the ring's
    /// `[[scatter]]` places its cards (#1944), thinning to none over the
    /// last half of it. 0: no forest.
    pub reach: f32,
}

impl FarRing {
    /// Read from a `terrain` component: `Some` when it says `far = true`.
    pub fn of(view: &flint_ecs::ComponentView<'_>) -> Option<Self> {
        view.bool("far", false).then(|| Self {
            blend: view.f32("far_blend", DEFAULT_BLEND).max(0.0),
            reach: view.f32("far_reach", DEFAULT_REACH).max(0.0),
        })
    }

    /// A ring leaning on the border over `blend` metres, its forest out
    /// to [`DEFAULT_REACH`].
    pub fn blending(blend: f32) -> Self {
        Self {
            blend,
            reach: DEFAULT_REACH,
        }
    }
}

/// Where the playable ground lies, in world x and z: the box around every
/// tile of the scene's ground. The far ring leaves a hole over it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Footprint {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl Footprint {
    /// The box around every tile of `ground`.
    pub fn of(ground: &SceneGround) -> Option<Self> {
        let mut tiles = ground.tiles.iter();
        let first = tiles.next()?;
        let corner = |t: &flint_geometry::ground::GroundTile| {
            (
                [t.origin[0], t.origin[2]],
                [t.origin[0] + t.size[0], t.origin[2] + t.size[1]],
            )
        };
        let (mut min, mut max) = corner(first);
        for (lo, hi) in tiles.map(|t| corner(t)) {
            min = [min[0].min(lo[0]), min[1].min(lo[1])];
            max = [max[0].max(hi[0]), max[1].max(hi[1])];
        }
        Some(Self { min, max })
    }

    /// How far world (x, z) is from the box: 0 inside it.
    pub fn distance(&self, x: f32, z: f32) -> f32 {
        let dx = (self.min[0] - x).max(x - self.max[0]).max(0.0);
        let dz = (self.min[1] - z).max(z - self.max[1]).max(0.0);
        dx.hypot(dz)
    }

    /// The box's nearest point to world (x, z).
    pub fn nearest(&self, x: f32, z: f32) -> (f32, f32) {
        (
            x.clamp(self.min[0], self.max[0]),
            z.clamp(self.min[1], self.max[1]),
        )
    }

    /// How far the box `[lo, hi]` (world x, z) is from this one: 0 when
    /// they touch.
    fn distance_to_box(&self, lo: [f32; 2], hi: [f32; 2]) -> f32 {
        let dx = (self.min[0] - hi[0]).max(lo[0] - self.max[0]).max(0.0);
        let dz = (self.min[1] - hi[1]).max(lo[1] - self.max[1]).max(0.0);
        dx.hypot(dz)
    }
}

/// A far ring's mesh, and what it is made of.
pub struct FarMesh {
    /// The whole ring as one chunk: one draw.
    pub chunk: TerrainChunk,
    /// How many chunks took each of [`FAR_STEPS`].
    pub chunks_at: [usize; 4],
    /// Triangles in all, skirts and the stitch included.
    pub triangles: usize,
    /// Triangles a full-resolution ring would have had, with no hole.
    pub full_triangles: usize,
    /// The stitch's triangles, between the ring's inner edge and the
    /// playable ground's border.
    pub stitched: usize,
    /// Where the ring's hole is, in its cells: `[x0, x1) x [z0, z1)`; empty
    /// with no playable ground under it.
    pub hole: [usize; 4],
    /// The heights it draws, for what stands on it (#1944).
    pub surface: FarSurface,
}

/// The surface a far ring draws (#1944): its heights as they lean on the
/// border, read on the triangles each chunk's step draws, so a tree placed
/// on the ring stands on what is drawn, not on the recipe's heights or the
/// full grid a coarse chunk skips. In the ring's own frame: x and z from
/// its first corner, heights in metres over its origin.
#[derive(Debug, Clone, Default)]
pub struct FarSurface {
    heights: Vec<f32>,
    /// Samples a row.
    nx: usize,
    cells: [usize; 2],
    cell: [f32; 2],
    /// Cells a chunk's side.
    chunk: usize,
    chunks: [usize; 2],
    steps: Vec<usize>,
}

impl FarSurface {
    /// The drawn height at (x, z), in metres over the ring's origin: on the
    /// triangle its chunk's step draws there (in the hole's cells, which
    /// draw none, the full grid's). `None` off the ring.
    pub fn height(&self, x: f32, z: f32) -> Option<f32> {
        let (gx, gz) = self.grid(x, z)?;
        let (cx, cz) = (
            (gx as usize / self.chunk).min(self.chunks[0] - 1),
            (gz as usize / self.chunk).min(self.chunks[1] - 1),
        );
        let s = self.steps[cz * self.chunks[0] + cx];
        let span = |c: usize, axis: usize| {
            let from = c * self.chunk;
            (from, (from + self.chunk).min(self.cells[axis]))
        };
        Some(self.on_triangle(gx, gz, s, span(cx, 0), span(cz, 1)).0)
    }

    /// The slope at (x, z), rise over run, of the full grid's triangle
    /// there: the lie of the land, whatever step draws it. `None` off the
    /// ring.
    pub fn slope(&self, x: f32, z: f32) -> Option<f32> {
        let (gx, gz) = self.grid(x, z)?;
        let (_, [sx, sz]) = self.on_triangle(gx, gz, 1, (0, self.cells[0]), (0, self.cells[1]));
        Some(sx.hypot(sz))
    }

    /// (x, z) in cells, when it is on the ring.
    fn grid(&self, x: f32, z: f32) -> Option<(f32, f32)> {
        if self.heights.is_empty() {
            return None;
        }
        let (gx, gz) = (x / self.cell[0], z / self.cell[1]);
        let on = |g: f32, n: usize| (0.0..=n as f32).contains(&g);
        (on(gx, self.cells[0]) && on(gz, self.cells[1])).then_some((gx, gz))
    }

    /// The height and gradient (a metre in x and in z) of the triangle at
    /// grid point (gx, gz) of the grid taking every `s`th sample over the
    /// cells `xs` by `zs`, its quads split from (i, j) to (i + s, j + s), as
    /// [`far_mesh`] splits them.
    fn on_triangle(
        &self,
        gx: f32,
        gz: f32,
        s: usize,
        xs: (usize, usize),
        zs: (usize, usize),
    ) -> (f32, [f32; 2]) {
        let quad = |g: f32, (from, to): (usize, usize)| {
            let quads = ((to - from) / s).max(1);
            let q = (((g - from as f32) / s as f32).floor().max(0.0) as usize).min(quads - 1);
            let i = from + q * s;
            (i, ((g - i as f32) / s as f32).clamp(0.0, 1.0))
        };
        let ((i, fx), (j, fz)) = (quad(gx, xs), quad(gz, zs));
        let at = |i: usize, j: usize| {
            let (i, j) = (i.min(self.cells[0]), j.min(self.cells[1]));
            self.heights[j * self.nx + i]
        };
        let (tl, tr, bl, br) = (at(i, j), at(i + s, j), at(i, j + s), at(i + s, j + s));
        let (wx, wz) = (s as f32 * self.cell[0], s as f32 * self.cell[1]);
        if fx <= fz {
            // The triangle (tl, bl, br)
            (
                tl + fz * (bl - tl) + fx * (br - bl),
                [(br - bl) / wx, (bl - tl) / wz],
            )
        } else {
            // The triangle (tl, br, tr)
            (
                tl + fx * (tr - tl) + fz * (br - tr),
                [(tr - tl) / wx, (br - tr) / wz],
            )
        }
    }
}

/// What a far ring stands round (#1945): the playable ground's box and its
/// border's vertices (their heights and normals), all the ring reads of the
/// ground. The bind takes it once from the whole range, tiles in or not, so
/// a ring rebuilt later (its recipe saved in play) meets the same border
/// whatever has streamed in by then, and holds no tile's grid to do it.
#[derive(Debug, Clone, PartialEq)]
pub struct Rim {
    footprint: Footprint,
    border: Border,
}

impl Rim {
    /// The rim of `ground`; `None` with no tile in it.
    pub fn of(ground: &SceneGround) -> Option<Self> {
        let footprint = Footprint::of(ground)?;
        Some(Self {
            footprint,
            border: Border::of(ground, footprint),
        })
    }

    /// The box the ring leaves its hole over.
    pub fn footprint(&self) -> Footprint {
        self.footprint
    }
}

/// The ring's mesh (what the module's doc says): `heightmap` drawn as
/// `config` sizes it, its first corner at world `origin`, around the
/// playable `near` ground (`None`: a ring with no hole, every step measured
/// from its own middle). [`far_mesh_around`] its [`Rim`].
pub fn far_mesh(
    heightmap: &Heightmap,
    config: &TerrainConfig,
    origin: [f32; 3],
    near: Option<&SceneGround>,
    ring: FarRing,
) -> FarMesh {
    let rim = near.and_then(Rim::of);
    far_mesh_around(heightmap, config, origin, rim.as_ref(), ring)
}

/// The ring's mesh around `rim`, the playable ground as the ring sees it
/// (`None`: no hole): [`far_mesh`]'s, to the bit, for the rim of its ground.
pub fn far_mesh_around(
    heightmap: &Heightmap,
    config: &TerrainConfig,
    origin: [f32; 3],
    rim: Option<&Rim>,
    ring: FarRing,
) -> FarMesh {
    flint_core::scope!("terrain::far_mesh");
    let (nx, nz) = (heightmap.width as usize, heightmap.depth as usize);
    let (cells_x, cells_z) = (nx.saturating_sub(1).max(1), nz.saturating_sub(1).max(1));
    let (dx, dz) = (config.width / cells_x as f32, config.depth / cells_z as f32);
    let cell = dx.max(dz);
    let world = |i: usize, j: usize| (origin[0] + i as f32 * dx, origin[2] + j as f32 * dz);
    let footprint = rim.map(|r| r.footprint);
    let border = rim.map(|r| &r.border);

    // The heights: the recipe's, leaning on the border near it. What it
    // leans on is the border's height averaged along it over as far as the
    // sample is from it, so at the border it is the border's own and a
    // kilometre out it is the lie of the land, not each bump of the edge
    // drawn out into a streak
    let mut h = vec![0.0f32; nx * nz];
    for j in 0..nz {
        for i in 0..nx {
            let own = heightmap.get(i as u32, j as u32) * config.height_scale;
            let (x, z) = world(i, j);
            h[j * nx + i] = match (footprint, &border) {
                (Some(fp), Some(border)) if fp.distance(x, z) < ring.blend => {
                    let d = fp.distance(x, z);
                    let under = border.leaned_on(fp, x, z, d) - origin[1];
                    let t = d / ring.blend;
                    under + (own - under) * t * t * (3.0 - 2.0 * t)
                }
                _ => own,
            };
        }
    }
    let at = |i: usize, j: usize| h[j * nx + i];
    let normal = |i: usize, j: usize| {
        let (i0, i1) = (i.saturating_sub(1), (i + 1).min(nx - 1));
        let (j0, j1) = (j.saturating_sub(1), (j + 1).min(nz - 1));
        let sx = (at(i1, j) - at(i0, j)) / ((i1 - i0).max(1) as f32 * dx);
        let sz = (at(i, j1) - at(i, j0)) / ((j1 - j0).max(1) as f32 * dz);
        normalize([-sx, 1.0, -sz])
    };

    // The hole: every cell over the footprint, widened until the ring's
    // inner edge stands at least half a cell off it, so the stitch has room
    let hole = footprint.map(|fp| {
        let span = |lo: f32, hi: f32, o: f32, d: f32, cells: usize| {
            let (lo, hi) = ((lo - o) / d, (hi - o) / d);
            let mut a = lo.floor();
            let mut b = hi.ceil();
            if lo - a < 0.5 {
                a -= 1.0;
            }
            if b - hi < 0.5 {
                b += 1.0;
            }
            let a = a.clamp(0.0, cells as f32) as usize;
            let b = b.clamp(0.0, cells as f32) as usize;
            (a, b.max(a))
        };
        let (x0, x1) = span(fp.min[0], fp.max[0], origin[0], dx, cells_x);
        let (z0, z1) = span(fp.min[1], fp.max[1], origin[2], dz, cells_z);
        [x0, x1, z0, z1]
    });
    let hole_box = hole.unwrap_or([0; 4]);
    let in_hole = |i: usize, j: usize| {
        let [x0, x1, z0, z1] = hole_box;
        (x0..x1).contains(&i) && (z0..z1).contains(&j)
    };

    // The chunks and their steps: one step a chunk, by its distance from
    // the playable ground (its own middle with none)
    let c = config.chunk_resolution.max(1) as usize;
    let even = cells_x % c == 0 && cells_z % c == 0;
    let c = if even { c } else { cells_x.max(cells_z) };
    let (chunks_x, chunks_z) = (cells_x.div_ceil(c), cells_z.div_ceil(c));
    let from = footprint.unwrap_or_else(|| {
        let mid = [
            origin[0] + config.width * 0.5,
            origin[2] + config.depth * 0.5,
        ];
        Footprint { min: mid, max: mid }
    });
    let mut steps = vec![1usize; chunks_x * chunks_z];
    let mut chunks_at = [0usize; 4];
    for cz in 0..chunks_z {
        for cx in 0..chunks_x {
            let (lo, hi) = (
                world(cx * c, cz * c),
                world(((cx + 1) * c).min(cells_x), ((cz + 1) * c).min(cells_z)),
            );
            // A chunk the hole reaches, or that touches its box, is always
            // whole: the stitch meets every sample of the ring's inner edge
            let [x0, x1, z0, z1] = hole_box;
            let touches = hole.is_some()
                && cx * c <= x1
                && x0 <= (cx + 1) * c
                && cz * c <= z1
                && z0 <= (cz + 1) * c;
            let d = from.distance_to_box([lo.0, lo.1], [hi.0, hi.1]);
            let mut level = if touches || config.lod_distance <= 0.0 || !even {
                0
            } else {
                let mut level = 0;
                while level + 1 < FAR_STEPS.len()
                    && d >= config.lod_distance * (1u32 << level) as f32
                {
                    level += 1;
                }
                level
            };
            while c % FAR_STEPS[level] as usize != 0 {
                level -= 1;
            }
            steps[cz * chunks_x + cx] = FAR_STEPS[level] as usize;
            chunks_at[level] += 1;
        }
    }
    let step_of = |cx: usize, cz: usize| steps[cz * chunks_x + cx];

    let mut out = Builder::default();
    let uv = |x: f32, z: f32| {
        [
            (x - origin[0]) / config.width,
            (z - origin[2]) / config.depth,
        ]
    };
    // Each chunk's grid at its step, its own copy of its edge vertices (a
    // neighbour of the same step has them at the same place to the bit)
    for cz in 0..chunks_z {
        for cx in 0..chunks_x {
            let s = step_of(cx, cz);
            let (i0, j0) = (cx * c, cz * c);
            let (i1, j1) = ((i0 + c).min(cells_x), (j0 + c).min(cells_z));
            let (wx, wz) = ((i1 - i0) / s + 1, (j1 - j0) / s + 1);
            let base = out.positions.len() as u32;
            for b in 0..wz {
                for a in 0..wx {
                    let (i, j) = (i0 + a * s, j0 + b * s);
                    let (x, z) = world(i, j);
                    out.vertex(
                        [x - origin[0], at(i, j), z - origin[2]],
                        normal(i, j),
                        uv(x, z),
                    );
                }
            }
            for b in 0..wz - 1 {
                for a in 0..wx - 1 {
                    let (i, j) = (i0 + a * s, j0 + b * s);
                    if (i..i + s).any(|i| (j..j + s).any(|j| in_hole(i, j))) {
                        continue;
                    }
                    let tl = base + (b * wx + a) as u32;
                    let (tr, bl) = (tl + 1, tl + wx as u32);
                    let br = bl + 1;
                    out.indices.extend_from_slice(&[tl, bl, br, tl, br, tr]);
                }
            }
            // A skirt under each edge whose neighbour takes another step,
            // deep enough to close the slit whichever side is higher
            let edges: [(isize, isize); 4] = [(0, -1), (0, 1), (-1, 0), (1, 0)];
            for (ex, ez) in edges {
                let (nxc, nzc) = (cx as isize + ex, cz as isize + ez);
                if nxc < 0 || nzc < 0 || nxc >= chunks_x as isize || nzc >= chunks_z as isize {
                    continue;
                }
                let other = step_of(nxc as usize, nzc as usize);
                if other == s {
                    continue;
                }
                // The edge's samples, fine, from one corner to the other
                let line: Vec<(usize, usize)> = match (ex, ez) {
                    (0, -1) => (i0..=i1).map(|i| (i, j0)).collect(),
                    (0, _) => (i0..=i1).map(|i| (i, j1)).collect(),
                    (-1, _) => (j0..=j1).map(|j| (i0, j)).collect(),
                    _ => (j0..=j1).map(|j| (i1, j)).collect(),
                };
                let heights: Vec<f32> = line.iter().map(|&(i, j)| at(i, j)).collect();
                let skirt = deviation(&heights, s) + deviation(&heights, other) + cell;
                // (A chunk the hole reaches, and every chunk beside it, is
                // whole, so a seam between two steps never meets the hole)
                let outward = [ex as f32, 0.0, ez as f32];
                for k in (0..line.len() - 1).step_by(s) {
                    let (a, b) = (line[k], line[(k + s).min(line.len() - 1)]);
                    let top = |p: (usize, usize)| {
                        let (x, z) = world(p.0, p.1);
                        (
                            [x - origin[0], at(p.0, p.1), z - origin[2]],
                            normal(p.0, p.1),
                            uv(x, z),
                        )
                    };
                    let (pa, na, ua) = top(a);
                    let (pb, nb, ub) = top(b);
                    let low = |p: [f32; 3]| [p[0], p[1] - skirt, p[2]];
                    // Its own vertices, its top edge too (#1922)
                    let ia = out.vertex(pa, na, ua);
                    let ib = out.vertex(pb, nb, ub);
                    let la = out.vertex(low(pa), na, ua);
                    let lb = out.vertex(low(pb), nb, ub);
                    out.skirt_from(ia);
                    out.facing([ia, la, lb], outward);
                    out.facing([ia, lb, ib], outward);
                }
            }
        }
    }
    let ring_triangles = out.indices.len() / 3;

    // The stitch: the ring's inner edge to the playable ground's border
    if let (Some(fp), Some(border), Some([x0, x1, z0, z1])) = (footprint, border, hole) {
        let ring_point = |i: usize, j: usize| {
            let (x, z) = world(i, j);
            (
                [x - origin[0], at(i, j), z - origin[2]],
                normal(i, j),
                uv(x, z),
            )
        };
        let ground_point = |x: f32, z: f32, y: f32, n: [f32; 3]| {
            ([x - origin[0], y - origin[1], z - origin[2]], n, uv(x, z))
        };
        // Each side, corner to corner, where the ring has an edge there
        let sides = [
            (z0 > 0, Side::MinZ),
            (z1 < cells_z, Side::MaxZ),
            (x0 > 0, Side::MinX),
            (x1 < cells_x, Side::MaxX),
        ];
        for (inside, side) in sides {
            if !inside {
                continue;
            }
            let ring_line: Vec<(usize, usize)> = match side {
                Side::MinZ => (x0..=x1).map(|i| (i, z0)).collect(),
                Side::MaxZ => (x0..=x1).map(|i| (i, z1)).collect(),
                Side::MinX => (z0..=z1).map(|j| (x0, j)).collect(),
                Side::MaxX => (z0..=z1).map(|j| (x1, j)).collect(),
            };
            let ground_line = border.side(side);
            let ring_t: Vec<f32> = (0..ring_line.len())
                .map(|k| k as f32 / (ring_line.len() - 1).max(1) as f32)
                .collect();
            let (lo, hi) = side.span(fp);
            let ground_t: Vec<f32> = ground_line
                .iter()
                .map(|p| (side.along(p.0, p.1) - lo) / (hi - lo).max(f32::EPSILON))
                .collect();
            let ring_ids: Vec<u32> = ring_line
                .iter()
                .map(|&(i, j)| {
                    let (p, n, u) = ring_point(i, j);
                    out.vertex(p, n, u)
                })
                .collect();
            let ground_ids: Vec<u32> = ground_line
                .iter()
                .zip(border.normals(side))
                .map(|(&(x, z, y), &n)| {
                    let (p, n, u) = ground_point(x, z, y, n);
                    out.vertex(p, n, u)
                })
                .collect();
            let (mut a, mut b) = (0usize, 0usize);
            while a + 1 < ground_ids.len() || b + 1 < ring_ids.len() {
                let ground_next = a + 1 < ground_ids.len()
                    && (b + 1 >= ring_ids.len() || ground_t[a + 1] <= ring_t[b + 1]);
                if ground_next {
                    out.up([ground_ids[a], ground_ids[a + 1], ring_ids[b]]);
                    a += 1;
                } else {
                    out.up([ground_ids[a], ring_ids[b + 1], ring_ids[b]]);
                    b += 1;
                }
            }
        }
    }
    let triangles = out.indices.len() / 3;
    let surface = FarSurface {
        heights: h,
        nx,
        cells: [cells_x, cells_z],
        cell: [dx, dz],
        chunk: c,
        chunks: [chunks_x, chunks_z],
        steps,
    };
    FarMesh {
        chunks_at,
        triangles,
        full_triangles: cells_x * cells_z * 2,
        stitched: triangles - ring_triangles,
        hole: hole.unwrap_or([0; 4]),
        chunk: out.finish(),
        surface,
    }
}

/// The most a line of `heights` (one a sample) parts from itself drawn
/// through every `step`th sample: how far that edge's slit can open.
pub(crate) fn deviation(heights: &[f32], step: usize) -> f32 {
    if step <= 1 || heights.len() < 2 {
        return 0.0;
    }
    let last = heights.len() - 1;
    let mut most = 0.0f32;
    for k in 0..=last {
        let a = (k / step) * step;
        let b = (a + step).min(last);
        let t = if b > a {
            (k - a) as f32 / (b - a) as f32
        } else {
            0.0
        };
        let line = heights[a] + (heights[b] - heights[a]) * t;
        most = most.max((heights[k] - line).abs());
    }
    most
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2])
        .sqrt()
        .max(f32::EPSILON);
    [v[0] / len, v[1] / len, v[2] / len]
}

/// A side of the footprint.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Side {
    MinZ,
    MaxZ,
    MinX,
    MaxX,
}

impl Side {
    /// The coordinate that runs along it.
    fn along(self, x: f32, z: f32) -> f32 {
        match self {
            Side::MinZ | Side::MaxZ => x,
            Side::MinX | Side::MaxX => z,
        }
    }

    /// Where it starts and ends, in [`along`](Self::along).
    fn span(self, fp: Footprint) -> (f32, f32) {
        match self {
            Side::MinZ | Side::MaxZ => (fp.min[0], fp.max[0]),
            Side::MinX | Side::MaxX => (fp.min[1], fp.max[1]),
        }
    }
}

/// The playable ground's border vertices, side by side: every tile's edge
/// vertex that lies on the footprint's edge, at its drawn height (the tile's
/// own vertex grid, so the stitch meets the tile's mesh exactly), and the
/// footprint's corners; and the ground's normal at each, which the stitch's
/// vertices take.
#[derive(Debug, Clone, PartialEq)]
struct Border {
    sides: [Vec<(f32, f32, f32)>; 4],
    normals: [Vec<[f32; 3]>; 4],
}

impl Border {
    fn of(ground: &SceneGround, fp: Footprint) -> Self {
        let mut sides: [Vec<(f32, f32, f32)>; 4] = Default::default();
        let eps = 1e-3 * (fp.max[0] - fp.min[0]).max(fp.max[1] - fp.min[1]).max(1.0);
        for tile in &ground.tiles {
            let (columns, rows) = (tile.grid.columns, tile.grid.rows);
            if columns < 2 || rows < 2 {
                continue;
            }
            let vertex = |c: usize, r: usize| {
                let x = tile.origin[0] + c as f32 / (columns - 1) as f32 * tile.size[0];
                let z = tile.origin[2] + r as f32 / (rows - 1) as f32 * tile.size[1];
                (x, z, tile.grid.heights[r * columns + c] + tile.origin[1])
            };
            let edges = [
                (0..columns).map(|c| vertex(c, 0)).collect::<Vec<_>>(),
                (0..columns).map(|c| vertex(c, rows - 1)).collect(),
                (0..rows).map(|r| vertex(0, r)).collect(),
                (0..rows).map(|r| vertex(columns - 1, r)).collect(),
            ];
            for points in edges {
                for p in points {
                    let on = [
                        (p.1 - fp.min[1]).abs() < eps,
                        (p.1 - fp.max[1]).abs() < eps,
                        (p.0 - fp.min[0]).abs() < eps,
                        (p.0 - fp.max[0]).abs() < eps,
                    ];
                    for (k, on) in on.into_iter().enumerate() {
                        if on {
                            sides[k].push(p);
                        }
                    }
                }
            }
        }
        let corner = |x: f32, z: f32| (x, z, ground.height(x, z));
        let corners = [
            [corner(fp.min[0], fp.min[1]), corner(fp.max[0], fp.min[1])],
            [corner(fp.min[0], fp.max[1]), corner(fp.max[0], fp.max[1])],
            [corner(fp.min[0], fp.min[1]), corner(fp.min[0], fp.max[1])],
            [corner(fp.max[0], fp.min[1]), corner(fp.max[0], fp.max[1])],
        ];
        let kinds = [Side::MinZ, Side::MaxZ, Side::MinX, Side::MaxX];
        for (k, side) in sides.iter_mut().enumerate() {
            let along = |p: &(f32, f32, f32)| kinds[k].along(p.0, p.1);
            // Snap each point onto the side, so the strip's edge is straight
            for p in side.iter_mut() {
                match kinds[k] {
                    Side::MinZ => p.1 = fp.min[1],
                    Side::MaxZ => p.1 = fp.max[1],
                    Side::MinX => p.0 = fp.min[0],
                    Side::MaxX => p.0 = fp.max[0],
                }
            }
            side.sort_by(|a, b| along(a).total_cmp(&along(b)));
            side.dedup_by(|a, b| (along(a) - along(b)).abs() < eps);
            let [first, last] = corners[k];
            if side.first().is_none_or(|p| along(p) - along(&first) > eps) {
                side.insert(0, first);
            }
            if side.last().is_none_or(|p| along(&last) - along(p) > eps) {
                side.push(last);
            }
        }
        let normals = sides
            .each_ref()
            .map(|side| side.iter().map(|p| ground.normal(p.0, p.1)).collect());
        Self { sides, normals }
    }

    fn side(&self, side: Side) -> &[(f32, f32, f32)] {
        &self.sides[side as usize]
    }

    /// The ground's normal at each of `side`'s points.
    fn normals(&self, side: Side) -> &[[f32; 3]] {
        &self.normals[side as usize]
    }

    /// The mean height of `side`'s points whose place along it is within
    /// `[lo, hi]`; with none there, the side's height at the middle,
    /// between the points either side of it.
    fn mean(&self, side: Side, lo: f32, hi: f32) -> f32 {
        let points = self.side(side);
        let along = |p: &(f32, f32, f32)| side.along(p.0, p.1);
        let a = points.partition_point(|p| along(p) < lo);
        let b = points.partition_point(|p| along(p) <= hi);
        if b > a {
            let sum: f64 = points[a..b].iter().map(|p| p.2 as f64).sum();
            return (sum / (b - a) as f64) as f32;
        }
        let at = 0.5 * (lo + hi);
        let k = points.partition_point(|p| along(p) < at);
        match (k.checked_sub(1).and_then(|k| points.get(k)), points.get(k)) {
            (Some(p), Some(q)) => {
                let t = (at - along(p)) / (along(q) - along(p)).max(f32::EPSILON);
                p.2 + (q.2 - p.2) * t.clamp(0.0, 1.0)
            }
            (Some(p), None) | (None, Some(p)) => p.2,
            (None, None) => 0.0,
        }
    }

    /// What a ring sample at world (x, z), `d` metres off the footprint,
    /// leans on: the border's height averaged along it over `d` either way
    /// of the nearest point (its own height at `d = 0`); past a corner, the
    /// two sides' means from the corner out to `d`, weighed by which side
    /// the sample is more beyond, so the corner meets each side's answer
    /// where it meets that side's slab.
    fn leaned_on(&self, fp: Footprint, x: f32, z: f32, d: f32) -> f32 {
        let before_x = x < fp.min[0];
        let past_x = x > fp.max[0];
        let before_z = z < fp.min[1];
        let past_z = z > fp.max[1];
        let along_x = |side| self.mean(side, x - d, x + d);
        let along_z = |side| self.mean(side, z - d, z + d);
        let zside = if before_z { Side::MinZ } else { Side::MaxZ };
        let xside = if before_x { Side::MinX } else { Side::MaxX };
        match (before_x || past_x, before_z || past_z) {
            (false, true) => along_x(zside),
            (true, false) => along_z(xside),
            (true, true) => {
                let (cx, cz) = fp.nearest(x, z);
                let run_x = if before_x { (cx, cx + d) } else { (cx - d, cx) };
                let run_z = if before_z { (cz, cz + d) } else { (cz - d, cz) };
                // 0 on the line out of the corner along z (the z side's
                // slab begins there), 1 on the one along x
                let (ox, oz) = ((x - cx).abs(), (z - cz).abs());
                let w = ox / (ox + oz).max(f32::EPSILON);
                let along_zside = self.mean(zside, run_x.0, run_x.1);
                let along_xside = self.mean(xside, run_z.0, run_z.1);
                along_zside + (along_xside - along_zside) * w
            }
            // On the footprint (the hole's): its nearest side's own height
            (false, false) => along_x(Side::MinZ),
        }
    }
}

#[derive(Default)]
struct Builder {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    /// [`TerrainChunk::skirts`]: the skirts' vertices, which no ground
    /// triangle shares, a range each run of them.
    skirts: Vec<std::ops::Range<u32>>,
}

impl Builder {
    /// The vertices from `first` to the last made hang in a skirt.
    fn skirt_from(&mut self, first: u32) {
        let end = self.positions.len() as u32;
        match self.skirts.last_mut() {
            Some(run) if run.end == first => run.end = end,
            _ => self.skirts.push(first..end),
        }
    }

    fn vertex(&mut self, p: [f32; 3], n: [f32; 3], uv: [f32; 2]) -> u32 {
        self.positions.push(p);
        self.normals.push(n);
        self.uvs.push(uv);
        (self.positions.len() - 1) as u32
    }

    /// The triangle's face normal, unnormalized, by the winding the
    /// terrain's chunks use (front faces wound so this points up).
    fn face(&self, t: [u32; 3]) -> [f32; 3] {
        let [a, b, c] = t.map(|i| self.positions[i as usize]);
        let (u, v) = (
            [b[0] - a[0], b[1] - a[1], b[2] - a[2]],
            [c[0] - a[0], c[1] - a[1], c[2] - a[2]],
        );
        [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ]
    }

    /// A triangle of the ground, wound to face up.
    fn up(&mut self, t: [u32; 3]) {
        self.facing(t, [0.0, 1.0, 0.0]);
    }

    /// A triangle wound to face `toward`.
    fn facing(&mut self, t: [u32; 3], toward: [f32; 3]) {
        let n = self.face(t);
        let dot = n[0] * toward[0] + n[1] * toward[1] + n[2] * toward[2];
        let t = if dot < 0.0 { [t[0], t[2], t[1]] } else { t };
        self.indices.extend_from_slice(&t);
    }

    fn finish(self) -> TerrainChunk {
        let mut aabb_min = [f32::MAX; 3];
        let mut aabb_max = [f32::MIN; 3];
        for p in &self.positions {
            for k in 0..3 {
                aabb_min[k] = aabb_min[k].min(p[k]);
                aabb_max[k] = aabb_max[k].max(p[k]);
            }
        }
        TerrainChunk {
            grid_pos: (0, 0),
            positions: self.positions,
            normals: self.normals,
            uvs: self.uvs,
            indices: self.indices,
            aabb_min,
            aabb_max,
            skirts: self.skirts,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Terrain;
    use flint_core::EntityId;

    /// A small playable ground: 160 m square, its corner at (-80, 0, -80),
    /// a hump along +X and ripples along Z, so its border's heights vary.
    fn ground() -> SceneGround {
        let n = 17u32;
        let heights = (0..n * n)
            .map(|k| {
                let (x, z) = ((k % n) as f32 / 16.0, (k / n) as f32 / 16.0);
                0.3 + 0.4 * x * x + 0.2 * (z * 6.0).sin().abs()
            })
            .collect();
        let hm = Heightmap::from_raw(heights, n, n);
        let config = TerrainConfig {
            width: 160.0,
            depth: 160.0,
            height_scale: 40.0,
            chunk_resolution: 8,
            ..TerrainConfig::default()
        };
        let terrain = Terrain::generate(&hm, &config);
        SceneGround::one(terrain.ground(EntityId(1), "near", &config, [-80.0, 0.0, -80.0], None))
    }

    /// The ring: 65 x 65 samples over 1280 m (20 m cells) in chunks of 8,
    /// its corner at (-640, -50, -640), rolling hills.
    fn ring(lod_distance: f32) -> (Heightmap, TerrainConfig, [f32; 3]) {
        let n = 65u32;
        let heights = (0..n * n)
            .map(|k| {
                let (x, z) = ((k % n) as f32 * 0.37, (k / n) as f32 * 0.29);
                0.5 + 0.25 * x.sin() * z.cos() + 0.1 * (x * 3.1 + z).sin()
            })
            .collect();
        let config = TerrainConfig {
            width: 1280.0,
            depth: 1280.0,
            height_scale: 200.0,
            chunk_resolution: 8,
            lod_distance,
            ..TerrainConfig::default()
        };
        (
            Heightmap::from_raw(heights, n, n),
            config,
            [-640.0, -50.0, -640.0],
        )
    }

    fn mesh(lod_distance: f32, near: Option<&SceneGround>) -> (FarMesh, [f32; 3]) {
        let (hm, config, origin) = ring(lod_distance);
        let blend = FarRing::blending(200.0);
        (far_mesh(&hm, &config, origin, near, blend), origin)
    }

    fn triangles(chunk: &TerrainChunk) -> impl Iterator<Item = [[f32; 3]; 3]> + '_ {
        chunk
            .indices
            .chunks(3)
            .map(|t| [0, 1, 2].map(|k| chunk.positions[t[k] as usize]))
    }

    /// Twice the triangle's area seen from above, signed: positive when it
    /// is wound to face up.
    fn plan_area(t: &[[f32; 3]; 3]) -> f32 {
        let (a, b, c) = (t[0], t[1], t[2]);
        (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2])
    }

    fn holds(t: &[[f32; 3]; 3], x: f32, z: f32) -> bool {
        let side =
            |p: [f32; 3], q: [f32; 3]| (q[0] - p[0]) * (z - p[2]) - (q[2] - p[2]) * (x - p[0]);
        let s = [side(t[0], t[1]), side(t[1], t[2]), side(t[2], t[0])];
        let eps = 1e-3;
        s.iter().all(|v| *v >= -eps) || s.iter().all(|v| *v <= eps)
    }

    #[test]
    fn no_triangle_of_the_ring_lies_over_the_playable_ground() {
        let near = ground();
        let (far, origin) = mesh(100.0, Some(&near));
        let fp = Footprint::of(&near).unwrap();
        assert!(far.stitched > 0, "the ring is stitched to the border");
        for t in triangles(&far.chunk) {
            let x = (t[0][0] + t[1][0] + t[2][0]) / 3.0 + origin[0];
            let z = (t[0][2] + t[1][2] + t[2][2]) / 3.0 + origin[2];
            let inside = x > fp.min[0] + 1e-3
                && x < fp.max[0] - 1e-3
                && z > fp.min[1] + 1e-3
                && z < fp.max[1] - 1e-3;
            assert!(!inside, "a triangle at ({x}, {z}) is over the ground");
        }
    }

    /// Seen from above, every point of the ring off the playable ground is
    /// under a triangle: the hole is the ground's and no more, and the
    /// stitch leaves no gap between the two.
    #[test]
    fn the_ring_covers_everything_around_the_ground_without_a_gap() {
        let near = ground();
        let (far, origin) = mesh(100.0, Some(&near));
        let fp = Footprint::of(&near).unwrap();
        let tris: Vec<_> = triangles(&far.chunk)
            .filter(|t| plan_area(t).abs() > 1e-4)
            .collect();
        // A grid of points over the ring, and more along the border
        let mut points = Vec::new();
        for a in 0..48 {
            for b in 0..48 {
                points.push((-630.0 + a as f32 * 26.6, -630.0 + b as f32 * 26.6));
            }
        }
        for k in 0..200 {
            let t = k as f32 / 200.0 * 160.0 - 80.0;
            for off in [0.05, 3.0, 17.0, 31.0] {
                points.extend([
                    (t, -80.0 - off),
                    (t, 80.0 + off),
                    (-80.0 - off, t),
                    (80.0 + off, t),
                ]);
            }
        }
        for (x, z) in points {
            if fp.distance(x, z) <= 0.0 {
                continue;
            }
            let (lx, lz) = (x - origin[0], z - origin[2]);
            assert!(
                tris.iter().any(|t| holds(t, lx, lz)),
                "nothing drawn at ({x}, {z})"
            );
        }
    }

    #[test]
    fn the_stitch_meets_every_border_vertex_of_the_ground_at_its_height() {
        let near = ground();
        let (far, origin) = mesh(100.0, Some(&near));
        let tile = &near.tiles[0];
        let (columns, rows) = (tile.grid.columns, tile.grid.rows);
        let mut checked = 0;
        for r in 0..rows {
            for c in 0..columns {
                if !(r == 0 || c == 0 || r == rows - 1 || c == columns - 1) {
                    continue;
                }
                let x = tile.origin[0] + c as f32 * 10.0;
                let z = tile.origin[2] + r as f32 * 10.0;
                let y = tile.grid.heights[r * columns + c];
                let found = far.chunk.positions.iter().any(|p| {
                    (p[0] + origin[0] - x).abs() < 1e-3
                        && (p[2] + origin[2] - z).abs() < 1e-3
                        && (p[1] + origin[1] - y).abs() < 1e-4
                });
                assert!(found, "no ring vertex on the border vertex ({x}, {y}, {z})");
                checked += 1;
            }
        }
        assert_eq!(checked, 64);
    }

    #[test]
    fn the_ring_rises_from_the_borders_height_to_its_own() {
        let near = ground();
        let (hm, config, origin) = ring(0.0);
        let far = far_mesh(&hm, &config, origin, Some(&near), FarRing::blending(200.0));
        let fp = Footprint::of(&near).unwrap();
        // With no steps there are no skirts: every vertex off the border
        // is one of the ring's samples
        let mut leaning = 0;
        for p in &far.chunk.positions {
            let (x, z) = (p[0] + origin[0], p[2] + origin[2]);
            let d = fp.distance(x, z);
            let (i, j) = ((p[0] / 20.0).round(), (p[2] / 20.0).round());
            if d <= 0.0 || (p[0] - i * 20.0).abs() > 1e-3 || (p[2] - j * 20.0).abs() > 1e-3 {
                continue;
            }
            let own = hm.get(i as u32, j as u32) * config.height_scale;
            if d >= 200.0 {
                assert_eq!(p[1], own, "past the blend, the recipe's height");
            } else if d > 0.0 && d < 25.0 {
                // Near the border, between the heights the border has
                // within as far either way of the nearest point
                let (bx, bz) = fp.nearest(x, z);
                let span = (0..=8).map(|k| {
                    let s = -d + k as f32 * d / 4.0;
                    let (sx, sz) = if bx == x { (bx + s, bz) } else { (bx, bz + s) };
                    near.height(
                        sx.clamp(fp.min[0], fp.max[0]),
                        sz.clamp(fp.min[1], fp.max[1]),
                    ) - origin[1]
                });
                let (lo, hi) = span.fold((f32::MAX, f32::MIN), |(a, b), y| (a.min(y), b.max(y)));
                let slack = 0.05 * (own - lo).abs().max((own - hi).abs()) + 1e-3;
                assert!(
                    p[1] > lo - slack && p[1] < hi + slack,
                    "{d} m out, {} against the border's {lo} to {hi}",
                    p[1]
                );
                leaning += 1;
            }
        }
        assert!(leaning > 8, "{leaning} samples near the border");
    }

    /// What the ring leans on runs on without a step from a side's slab
    /// into the corner beyond it: a step there drew a line out of each
    /// corner of the Mountain, kilometres long.
    #[test]
    fn what_the_ring_leans_on_has_no_step_at_a_corner() {
        let near = ground();
        let fp = Footprint::of(&near).unwrap();
        let border = Border::of(&near, fp);
        for d in [5.0f32, 60.0, 150.0, 400.0] {
            for corner in [(fp.min[0], fp.min[1]), (fp.max[0], fp.max[1])] {
                let sx = if corner.0 == fp.min[0] { -1.0 } else { 1.0 };
                let sz = if corner.1 == fp.min[1] { -1.0 } else { 1.0 };
                // Just inside the z side's slab, and just past it
                let (x, z) = (corner.0 - sx * 0.01, corner.1 + sz * d);
                let a = border.leaned_on(fp, x, z, fp.distance(x, z));
                let (x, z) = (corner.0 + sx * 0.01, corner.1 + sz * d);
                let b = border.leaned_on(fp, x, z, fp.distance(x, z));
                assert!(
                    (a - b).abs() < 0.05,
                    "{d} m out by {corner:?}: {a} then {b}"
                );
                // And the x side's
                let (x, z) = (corner.0 + sx * d, corner.1 - sz * 0.01);
                let a = border.leaned_on(fp, x, z, fp.distance(x, z));
                let (x, z) = (corner.0 + sx * d, corner.1 + sz * 0.01);
                let b = border.leaned_on(fp, x, z, fp.distance(x, z));
                assert!(
                    (a - b).abs() < 0.05,
                    "{d} m out by {corner:?}: {a} then {b}"
                );
            }
        }
    }

    /// A ring of flat land leans on a rippled border: out from it the
    /// ripples smooth away, not run on as streaks (the border's height
    /// averaged over as far as the sample is from it).
    #[test]
    fn the_borders_bumps_smooth_out_instead_of_running_on() {
        let near = ground();
        let (_, config, origin) = ring(0.0);
        let flat = Heightmap::from_raw(vec![0.5; 65 * 65], 65, 65);
        let far = far_mesh(
            &flat,
            &config,
            origin,
            Some(&near),
            FarRing::blending(400.0),
        );
        let fp = Footprint::of(&near).unwrap();
        // The -x side's border ripples along z (|sin 6v| on the ground)
        let border: Vec<f32> = (0..=16)
            .map(|k| near.height(fp.min[0], fp.min[1] + k as f32 * 10.0))
            .collect();
        let range = |v: &[f32]| {
            v.iter().cloned().fold(f32::MIN, f32::max) - v.iter().cloned().fold(f32::MAX, f32::min)
        };
        // The ring's samples 120 m out from that side, along it
        let x = fp.min[0] - 120.0;
        let out: Vec<f32> = far
            .chunk
            .positions
            .iter()
            .filter(|p| {
                let (px, pz) = (p[0] + origin[0], p[2] + origin[2]);
                (px - x).abs() < 1e-3 && pz > fp.min[1] && pz < fp.max[1]
            })
            .map(|p| p[1] + origin[1])
            .collect();
        assert!(out.len() >= 6, "{} samples", out.len());
        assert!(
            range(&out) < 0.25 * range(&border),
            "the border varies {} m, the ring 120 m out {} m",
            range(&border),
            range(&out)
        );
    }

    #[test]
    fn far_chunks_take_coarser_steps_with_a_skirt_at_each_change() {
        let near = ground();
        let (whole, _) = mesh(0.0, Some(&near));
        let (far, _) = mesh(100.0, Some(&near));
        assert_eq!(
            whole.chunks_at,
            [64, 0, 0, 0],
            "with no steps, every chunk whole"
        );
        assert!(
            far.chunks_at[1..].iter().all(|n| *n > 0),
            "{:?}",
            far.chunks_at
        );
        assert_eq!(far.chunks_at.iter().sum::<usize>(), 64);
        assert!(
            far.triangles * 2 < whole.triangles,
            "{} against {}",
            far.triangles,
            whole.triangles
        );
        // The skirts: triangles on end, hung from the edges between steps
        let on_end = |chunk: &TerrainChunk| {
            triangles(chunk)
                .filter(|t| plan_area(t).abs() <= 1e-4)
                .count()
        };
        assert!(on_end(&far.chunk) > 0);
        // Every triangle of the ground faces up
        for t in triangles(&far.chunk) {
            assert!(plan_area(&t) >= -1e-4, "a triangle faces down");
        }
    }

    /// The skirts' vertices are their own and named (#1922): a triangle
    /// uses only `skirts` vertices or none, those it uses only are on end,
    /// and every one of them hangs in some skirt, so the renderer draws
    /// the skirts a few depth steps deeper and leaves the ground, the
    /// stitch included, as it was.
    #[test]
    fn the_skirts_share_no_vertex_with_the_ground_and_are_named() {
        let near = ground();
        let (far, _) = mesh(100.0, Some(&near));
        let chunk = &far.chunk;
        assert!(!chunk.skirts.is_empty());
        let hung = |i: u32| chunk.skirts.iter().any(|r| r.contains(&i));
        let mut used = vec![false; chunk.positions.len()];
        for t in chunk.indices.chunks(3) {
            let n = t.iter().filter(|&&i| hung(i)).count();
            assert!(n == 0 || n == 3, "{t:?} mixes the ground and a skirt");
            if n == 3 {
                let p = [t[0], t[1], t[2]].map(|i| chunk.positions[i as usize]);
                assert!(plan_area(&p).abs() <= 1e-4, "a skirt's triangle lies flat");
                for &i in t {
                    used[i as usize] = true;
                }
            }
        }
        for r in &chunk.skirts {
            assert!(
                r.clone().all(|i| used[i as usize]),
                "{r:?}: a vertex no skirt uses"
            );
        }
        // Runs side by side are one range
        for w in chunk.skirts.windows(2) {
            assert!(w[0].end < w[1].start, "{:?} then {:?}", w[0], w[1]);
        }
    }

    #[test]
    fn a_skirt_is_as_deep_as_the_slit_its_steps_can_open() {
        let line = [0.0, 5.0, 0.0, 0.0, 0.0, -2.0, 0.0, 0.0, 0.0];
        assert_eq!(deviation(&line, 1), 0.0);
        assert_eq!(deviation(&line, 2), 5.0);
        assert_eq!(deviation(&line, 4), 5.0);
        assert_eq!(deviation(&line, 8), 5.0);
        assert_eq!(
            deviation(&[1.0, 2.0, 3.0, 4.0, 5.0], 4),
            0.0,
            "a straight line parts from nothing"
        );
    }

    #[test]
    fn a_ring_with_no_ground_is_whole() {
        let (far, _) = mesh(0.0, None);
        assert_eq!(far.hole, [0; 4]);
        assert_eq!(far.stitched, 0);
        assert_eq!(far.triangles, far.full_triangles);
    }

    /// A ring rebuilt round the rim the bind kept (#1945: its recipe saved
    /// in play), the ground gone by then, is the bind's ring to the bit:
    /// the rim holds all the ring reads of the ground.
    #[test]
    fn a_ring_built_round_its_kept_rim_is_the_one_built_round_the_ground() {
        let (hm, config, origin) = ring(100.0);
        let blend = FarRing::blending(200.0);
        let (bound, rim) = {
            let near = ground();
            (
                far_mesh(&hm, &config, origin, Some(&near), blend),
                Rim::of(&near).expect("a tile"),
            )
        };
        let again = far_mesh_around(&hm, &config, origin, Some(&rim), blend);
        assert_eq!(again.chunk.positions, bound.chunk.positions);
        assert_eq!(again.chunk.normals, bound.chunk.normals);
        assert_eq!(again.chunk.uvs, bound.chunk.uvs);
        assert_eq!(again.chunk.indices, bound.chunk.indices);
        assert_eq!(again.stitched, bound.stitched);
        assert!(bound.stitched > 0);
        assert_eq!(rim.footprint().min, [-80.0, -80.0]);
        assert_eq!(
            Rim::of(&SceneGround {
                tiles: Vec::new(),
                stand_ins: Vec::new()
            }),
            None
        );
    }

    #[test]
    fn far_is_read_from_the_component() {
        let mut world = flint_ecs::FlintWorld::new();
        let id = world.spawn("peaks").unwrap();
        let data: toml::Value =
            toml::from_str("far = true\nfar_blend = 600.0\nfar_reach = 2500.0").unwrap();
        world.set_component(id, "terrain", data).unwrap();
        assert_eq!(
            FarRing::of(&world.view(id, "terrain")),
            Some(FarRing {
                blend: 600.0,
                reach: 2500.0
            })
        );
        let unsaid = world.spawn("ring").unwrap();
        let data: toml::Value = toml::from_str("far = true").unwrap();
        world.set_component(unsaid, "terrain", data).unwrap();
        assert_eq!(
            FarRing::of(&world.view(unsaid, "terrain")),
            Some(FarRing {
                blend: DEFAULT_BLEND,
                reach: DEFAULT_REACH
            })
        );
        let other = world.spawn("ground").unwrap();
        let plain: toml::Value = toml::from_str("spec = \"x\"").unwrap();
        world.set_component(other, "terrain", plain).unwrap();
        assert_eq!(FarRing::of(&world.view(other, "terrain")), None);
    }

    /// The height of triangle `t` over (x, z), which it holds.
    fn height_on(t: &[[f32; 3]; 3], x: f32, z: f32) -> f32 {
        let area = plan_area(t);
        let w = |a: [f32; 3], b: [f32; 3]| {
            ((b[2] - a[2]) * (x - a[0]) - (b[0] - a[0]) * (z - a[2])) / area
        };
        // Each vertex weighed by the share of the triangle across from it
        let (w0, w1) = (w(t[1], t[2]), w(t[2], t[0]));
        w0 * t[0][1] + w1 * t[1][1] + (1.0 - w0 - w1) * t[2][1]
    }

    #[test]
    fn the_surface_is_the_triangle_drawn_there() {
        // With steps of 1, 2, 4 and 8 in the ring, so a coarse chunk's
        // height is its own triangles', not the grid's under them
        let near = ground();
        let (far, origin) = mesh(100.0, Some(&near));
        assert!(
            far.chunks_at[1..].iter().all(|&n| n > 0),
            "every step drawn"
        );
        let fp = Footprint::of(&near).unwrap();
        let tris: Vec<_> = triangles(&far.chunk)
            .filter(|t| plan_area(t).abs() > 1e-2)
            .collect();
        let mut checked = 0;
        for k in 0..41 {
            for l in 0..41 {
                let (x, z) = (5.0 + k as f32 * 31.1, 7.0 + l as f32 * 31.3);
                // The stitch draws the strip by the border, not the grid;
                // and on a cell's edge two chunks of different steps both
                // draw an edge, the skirt between them
                let on_edge = |a: f32| (a + 0.05).rem_euclid(20.0) < 0.1;
                if fp.distance(x + origin[0], z + origin[2]) < 50.0 || on_edge(x) || on_edge(z) {
                    continue;
                }
                let drawn = far.surface.height(x, z).expect("on the ring");
                let t = tris
                    .iter()
                    .find(|t| holds(t, x, z))
                    .expect("a triangle over every point off the ground");
                let want = height_on(t, x, z);
                assert!(
                    (drawn - want).abs() < 1e-3,
                    "at ({x}, {z}) the surface says {drawn}, the drawn triangle {want}"
                );
                checked += 1;
            }
        }
        assert!(checked > 1500, "{checked} points");
        assert_eq!(far.surface.height(-1.0, 10.0), None, "off the ring");
        assert_eq!(far.surface.height(10.0, 1281.0), None, "off the ring");
    }

    /// The ring's forest (#1944): one rule over the test ring's own heights,
    /// thinned past `thin` metres, out to `reach`. With its mesh and the
    /// footprint in the ring's frame.
    fn forest(thin: f32, reach: f32) -> (crate::scatter::Scattered, FarMesh, Footprint, [f32; 3]) {
        use crate::bake::TerrainMaps;
        use crate::scatter::{far_placed, FarGround};
        let (hm, config, origin) = ring(100.0);
        let near = ground();
        let far = far_mesh(&hm, &config, origin, Some(&near), FarRing::blending(200.0));
        let mut spec = crate::spec::TerrainSpec::default_spec("ring");
        let mut rule: crate::spec::ScatterRule =
            toml::from_str("name = \"pines\"\nmodel = \"pine\"\ndensity = 0.02\nsink = 0.3")
                .unwrap();
        rule.spacing = 5.0;
        rule.impostor = Some(crate::spec::ScatterImpostor {
            mesh: false,
            thin,
            ..Default::default()
        });
        spec.scatter.push(rule);
        let n = hm.width;
        let maps = TerrainMaps {
            heights: (0..n * n).map(|k| hm.get(k % n, k / n)).collect(),
            splat: [255u8, 0, 0, 0].repeat((n * n) as usize),
            resolution: n,
            uncovered: 0,
            seed: 7,
        };
        let world = Footprint::of(&near).unwrap();
        let footprint = Footprint {
            min: [world.min[0] - origin[0], world.min[1] - origin[2]],
            max: [world.max[0] - origin[0], world.max[1] - origin[2]],
        };
        let placed = far_placed(
            &spec,
            &maps,
            &config,
            7,
            &FarGround {
                surface: &far.surface,
                footprint,
                reach,
            },
        );
        (placed, far, footprint, origin)
    }

    #[test]
    fn a_far_rings_forest_stands_off_the_ground_within_its_reach_on_what_is_drawn() {
        let (placed, far, fp, _) = forest(0.0, 300.0);
        assert!(
            placed.placements.len() > 1000,
            "{}",
            placed.placements.len()
        );
        let (mut inner, mut outer) = (0, 0);
        for p in &placed.placements {
            let [x, y, z] = p.position;
            let d = fp.distance(x, z);
            assert!(d > 0.0 && d <= 300.0, "{} is {d} m off the ground", p.name);
            let ground = far.surface.height(x, z).unwrap();
            assert!(
                (y - (ground - 0.3 * p.scale)).abs() < 1e-3,
                "{} stands at {y}, the drawn ground at {ground}",
                p.name
            );
            if d < 150.0 {
                inner += 1;
            } else {
                outer += 1;
            }
        }
        // It thins away over the last half of its reach, which holds more
        // ground than the first
        assert!(outer < inner, "{inner} within 150 m, {outer} past it");
        let (none, ..) = forest(0.0, 0.0);
        assert!(none.placements.is_empty(), "no reach, no forest");
    }

    #[test]
    fn a_thinned_far_forest_leaves_out_only_cards_no_camera_on_the_ground_draws() {
        use crate::scatter::{rank_of, THIN_SHRINK};
        // A reach past the ring's corners: no fade, only the thinning
        let (whole, _, fp, _) = forest(0.0, 2000.0);
        let (thinned, ..) = forest(60.0, 2000.0);
        assert!(
            thinned.placements.len() * 2 < whole.placements.len(),
            "{} of {}",
            thinned.placements.len(),
            whole.placements.len()
        );
        for p in &whole.placements {
            let d = fp.distance(p.position[0], p.position[2]);
            // The shader's keep from the nearest a camera on the ground is
            let shown = rank_of(&p.name) < (1.0 + THIN_SHRINK) * (60.0 / d).min(1.0);
            let kept = thinned.placements.iter().find(|q| q.name == p.name);
            assert_eq!(kept.is_some(), shown, "{} at {d} m", p.name);
            if let Some(q) = kept {
                assert_eq!(q, p, "a kept card is the same tree");
            }
        }
    }
}
