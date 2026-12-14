//! A height field placed in the world, and a ray against it (ADR 0095).
//!
//! [`Heightmap`] knows its samples but not where it lies: the terrain
//! editor and the terrain package's `Terrain` put it at the origin, `width`
//! by `depth`.
//! A game that builds its own ground (from a function, a server, a mesh it
//! makes itself) needs to ask the same questions of it at any place and
//! scale: how high is the ground here, and where does this ray meet it.
//! [`GroundField`] answers both, so click-to-move and a camera rig can find
//! the real ground on a hill instead of a plane at some guessed height.
//!
//! Samples sit on the vertices of a grid spanning `origin .. origin + size`
//! in x and z, as `Heightmap::sample` reads them: column 0 at `origin[0]`,
//! the last column at `origin[0] + size[0]`. Between them the ground is
//! bilinear. World y is `sample × height_scale + base_y`.
//!
//! It was flint-terrain's until #1623 made terrain a package: the kernel's
//! scripts (`screen_to_heightfield`, `ground_height`) read it, so it is the
//! kernel's plain data, as ADR 0138 decision 5 says. [`SceneGround`] is the
//! other half: the ground a package built for a scene, handed to the host.

use crate::heightmap::{HeightGrid, HeightRing, Heightmap};
use flint_core::EntityId;

/// A [`Heightmap`] placed in the world. Build it once (it scans the samples
/// for their range) and share it; every query takes `&self`.
pub struct GroundField {
    heightmap: Heightmap,
    origin: [f32; 2],
    size: [f32; 2],
    height_scale: f32,
    base_y: f32,
    /// World y of the lowest and highest sample: the box a ray is clipped to.
    y_range: [f32; 2],
}

impl GroundField {
    /// Place `heightmap` with its first sample at `origin` (world x, z) and
    /// its last at `origin + size`. A sample `h` stands at world y
    /// `h × height_scale + base_y`.
    ///
    /// Panics if the heightmap is narrower than 2 × 2 samples, or `size`
    /// isn't positive: there'd be no ground between the samples.
    pub fn new(
        heightmap: Heightmap,
        origin: [f32; 2],
        size: [f32; 2],
        height_scale: f32,
        base_y: f32,
    ) -> Self {
        assert!(
            heightmap.width >= 2 && heightmap.depth >= 2,
            "a ground field needs at least 2x2 samples, got {}x{}",
            heightmap.width,
            heightmap.depth
        );
        assert!(
            size[0] > 0.0 && size[1] > 0.0,
            "a ground field's size must be positive, got {size:?}"
        );
        let (lo, hi) = heightmap
            .heights()
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &h| {
                (lo.min(h), hi.max(h))
            });
        let (a, b) = (lo * height_scale + base_y, hi * height_scale + base_y);
        Self {
            heightmap,
            origin,
            size,
            height_scale,
            base_y,
            y_range: [a.min(b), a.max(b)],
        }
    }

    pub fn heightmap(&self) -> &Heightmap {
        &self.heightmap
    }

    pub fn origin(&self) -> [f32; 2] {
        self.origin
    }

    pub fn size(&self) -> [f32; 2] {
        self.size
    }

    /// World y of the lowest and highest sample.
    pub fn y_range(&self) -> [f32; 2] {
        self.y_range
    }

    /// The spacing of the samples in world units, along x and z.
    pub fn texel(&self) -> [f32; 2] {
        [
            self.size[0] / (self.heightmap.width - 1) as f32,
            self.size[1] / (self.heightmap.depth - 1) as f32,
        ]
    }

    /// Whether (x, z) lies over the field, edges included.
    pub fn contains(&self, x: f32, z: f32) -> bool {
        let (u, v) = self.uv(x, z);
        (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v)
    }

    /// World y of the ground at (x, z), or `None` off the field.
    pub fn height_at(&self, x: f32, z: f32) -> Option<f32> {
        self.contains(x, z).then(|| self.height_clamped(x, z))
    }

    /// Where a ray first comes down onto the ground, as a world point, or
    /// `None` if it misses. `dir` needn't be unit length.
    ///
    /// The ray is clipped to the field's box (its x/z extent and the range
    /// of its heights) first, so it can start anywhere: far off the field,
    /// or high above it. One that comes in through the field's side below
    /// the ground meets the ground at the edge, as if the field had a
    /// wall there. One that starts under the ground is reported where it
    /// next comes down onto it from above, if it does. The hit is
    /// found by stepping one texel at a time over the ground and bisecting
    /// the step that crosses it, so a ridge thinner than a texel can be
    /// stepped over.
    pub fn ray(&self, origin: [f32; 3], dir: [f32; 3]) -> Option<[f32; 3]> {
        let lo = [self.origin[0], self.y_range[0], self.origin[1]];
        let hi = [
            self.origin[0] + self.size[0],
            self.y_range[1],
            self.origin[1] + self.size[1],
        ];
        let [tx, tz] = self.texel();
        march(origin, dir, lo, hi, tx.min(tz), |x, z| {
            self.height_clamped(x, z)
        })
    }

    fn uv(&self, x: f32, z: f32) -> (f32, f32) {
        (
            (x - self.origin[0]) / self.size[0],
            (z - self.origin[1]) / self.size[1],
        )
    }

    fn height_clamped(&self, x: f32, z: f32) -> f32 {
        let (u, v) = self.uv(x, z);
        self.heightmap.sample(u, v) * self.height_scale + self.base_y
    }
}

/// A scene's ground as the package that built it hands it to the host
/// (#1623, ADR 0138 decision 5): the terrains', made when the renderer
/// binds the scene, one [`GroundTile`] each (#1888: a range is several,
/// side by side). The player registers physics' static heightfield over
/// each tile's [`grid`](GroundTile::grid) where its
/// [`origin`](GroundTile::origin) puts it (#1219), and the terrain
/// package's `terrain_height` asks [`height`](Self::height); `flint
/// render` says its size. What the ground is at a point (#1819) is
/// [`at`](Self::at), answered by whichever tile the point is on: a package
/// reads it from the run's resources, the `terrain` script module from its
/// own copy.
///
/// A streamed range's tile that is out (#1889) has no tile here, but it has
/// a stand-in (#2287): the coarse ground its stand-in draws (#1893), which
/// answers a point on it until the tile is in. Stand-ins are never anyone's
/// collider, so a body there still waits for the tile (#1975's `GroundGaps`
/// says where; #1990's holds bring it in).
#[derive(Debug, Clone)]
pub struct SceneGround {
    /// Its terrains, in the order the scene names them (a streamed range,
    /// #1889: in the order they came in); never empty, but on a streamed
    /// range whose every tile is out, where [`stand_ins`](Self::stand_ins)
    /// answer alone. Each is shared, so a copy of the ground (the `terrain`
    /// module's) costs no heights.
    pub tiles: Vec<std::sync::Arc<GroundTile>>,
    /// Each streamed tile's stand-in as ground (#2287), in or out: what a
    /// point on a tile that is out reads, the shape drawn there. Empty for
    /// a ground that doesn't stream.
    pub stand_ins: Vec<std::sync::Arc<GroundTile>>,
}

/// One terrain of a scene's ground: its heights, where it lies, and what
/// paints it.
#[derive(Debug, Clone)]
pub struct GroundTile {
    /// The entity it was built from.
    pub entity: EntityId,
    pub name: String,
    /// The drawn surface's vertex grid, in the ground's own frame.
    pub grid: HeightGrid,
    /// Where the entity's transform puts the grid's first corner.
    pub origin: [f32; 3],
    /// The samples the ground was made from.
    pub heightmap: Heightmap,
    /// The world extent the samples span, x then z, from the grid's corner.
    pub size: [f32; 2],
    /// World y of a sample of 1.0.
    pub height_scale: f32,
    /// How many chunks it is drawn in.
    pub chunks: usize,
    /// The splat map the surface is painted with (#1819): what its four
    /// layers weigh at each texel. `None`: the terrain names none, and
    /// [`weights`](Self::weights) reads all layer 0.
    pub splat: Option<SplatWeights>,
    /// Where it lies in the range it was cut from (#1888), `None` for a
    /// terrain of its own.
    pub range: Option<RangeTile>,
}

/// A tile's place in the range its recipe was baked as (#1888): what makes
/// two tiles that share an edge one surface there.
#[derive(Debug, Clone, PartialEq)]
pub struct RangeTile {
    /// Its column (along x) and row (along z) in the range.
    pub tile: [u32; 2],
    /// The range's tiles a side.
    pub tiles: u32,
    /// The samples just outside it, its neighbours': its normals read them.
    pub ring: HeightRing,
    /// Where its (u, v) reads its splat map, a window cut from the range's:
    /// `[u scale, u offset, v scale, v offset]`.
    pub splat_window: [f32; 4],
    /// The range's splat map's texels a side (#1923).
    pub splat_texels: u32,
    /// The range's texel (column, row) the window's first is (#1923): where
    /// the window lies in the whole map, so the grass can lay the tiles'
    /// windows back into it.
    pub splat_from: [u32; 2],
}

impl RangeTile {
    /// The tile's (u, v) in its splat map's window.
    pub fn splat_uv(&self, u: f32, v: f32) -> (f32, f32) {
        let [su, ou, sv, ov] = self.splat_window;
        (u * su + ou, v * sv + ov)
    }

    /// Which of its edges another tile of the range lies beyond, a bit
    /// each in the chunks' order: -z, +z, -x, +x.
    pub fn neighbours(&self) -> u8 {
        let [c, r] = self.tile;
        let last = self.tiles.saturating_sub(1);
        (r > 0) as u8 | ((r < last) as u8) << 1 | ((c > 0) as u8) << 2 | ((c < last) as u8) << 3
    }
}

/// A splat map's four layer weights, as the file or the bake stores them:
/// RGBA8, row by row, red the first layer. Spread over the terrain as the
/// renderer spreads it: texel centres at `(i + 0.5) / width` of the map.
#[derive(Debug, Clone, PartialEq)]
pub struct SplatWeights {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

impl SplatWeights {
    /// The weights `rgba` holds, or `None` when its length isn't
    /// `width * height * 4` or the map is empty.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        (width > 0 && height > 0 && rgba.len() == width as usize * height as usize * 4).then_some(
            Self {
                width,
                height,
                rgba,
            },
        )
    }

    /// The four weights at map coordinates (u, v), each 0..1: bilinear
    /// between texel centres, as a linear sampler reads them, and held at
    /// the edge's texels outside them (the map doesn't wrap).
    pub fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        let axis = |t: f32, n: u32| -> (usize, usize, f32) {
            let f = (t.clamp(0.0, 1.0) * n as f32 - 0.5).clamp(0.0, (n - 1) as f32);
            let i0 = f.floor() as usize;
            let i1 = (i0 + 1).min(n as usize - 1);
            (i0, i1, f - i0 as f32)
        };
        let (x0, x1, tx) = axis(u, self.width);
        let (z0, z1, tz) = axis(v, self.height);
        let texel = |x: usize, z: usize| {
            let at = (z * self.width as usize + x) * 4;
            let p = &self.rgba[at..at + 4];
            [p[0], p[1], p[2], p[3]].map(|b| b as f32 / 255.0)
        };
        let (a, b, c, d) = (texel(x0, z0), texel(x1, z0), texel(x0, z1), texel(x1, z1));
        std::array::from_fn(|k| {
            let top = a[k] + (b[k] - a[k]) * tx;
            let bottom = c[k] + (d[k] - c[k]) * tx;
            top + (bottom - top) * tz
        })
    }
}

/// What the ground is at a point (#1819): what a ski reads each step for its
/// edge angle and its snow, and a footstep for its sound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundPoint {
    /// World y of the surface, as `terrain_height` reads it.
    pub height: f32,
    /// The surface's unit normal, pointing up: the drawn mesh's
    /// interpolated vertex normal there.
    pub normal: [f32; 3],
    /// The four layers' weights, each 0..1 (a painted or baked map's sum to
    /// about 1).
    pub weights: [f32; 4],
}

impl GroundPoint {
    /// The slope, in degrees from level: the angle between the normal and
    /// straight up. 0 on flat ground, 45 where it rises a metre a metre.
    pub fn slope_degrees(&self) -> f32 {
        self.normal[1].clamp(-1.0, 1.0).acos().to_degrees()
    }

    /// The layer that weighs most (the first of a tie): the surface's kind.
    pub fn layer(&self) -> usize {
        dominant(&self.weights)
    }
}

/// The index of the largest of `weights`, the first of a tie.
pub fn dominant(weights: &[f32; 4]) -> usize {
    (1..4).fold(
        0,
        |best, i| if weights[i] > weights[best] { i } else { best },
    )
}

impl SceneGround {
    /// A ground of one terrain.
    pub fn one(tile: GroundTile) -> Self {
        Self::of(std::iter::once(tile))
    }

    /// A ground of `tiles`, in their order: `None` for none.
    pub fn new(tiles: impl IntoIterator<Item = GroundTile>) -> Option<Self> {
        let ground = Self::of(tiles);
        (!ground.tiles.is_empty()).then_some(ground)
    }

    fn of(tiles: impl IntoIterator<Item = GroundTile>) -> Self {
        Self {
            tiles: tiles.into_iter().map(std::sync::Arc::new).collect(),
            stand_ins: Vec::new(),
        }
    }

    /// The same ground with `stand_ins` (#2287): each streamed tile's
    /// coarse ground, read where its tile is out.
    pub fn with_stand_ins(mut self, stand_ins: impl IntoIterator<Item = GroundTile>) -> Self {
        self.stand_ins = stand_ins.into_iter().map(std::sync::Arc::new).collect();
        self
    }

    /// Whether nothing is left to answer: no tile and no stand-in.
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty() && self.stand_ins.is_empty()
    }

    /// `tile` in place of the one of its entity, else after the others
    /// (#1889: a tile streamed in, or rebuilt).
    pub fn put(&mut self, tile: impl Into<std::sync::Arc<GroundTile>>) {
        let tile = tile.into();
        match self.tiles.iter_mut().find(|t| t.entity == tile.entity) {
            Some(old) => *old = tile,
            None => self.tiles.push(tile),
        }
    }

    /// The tile of `entity` taken out (#1889: streamed out), handed back
    /// for the caller to free where it likes. A ground with none left is
    /// the caller's to drop.
    pub fn take(&mut self, entity: EntityId) -> Option<std::sync::Arc<GroundTile>> {
        let at = self.tiles.iter().position(|t| t.entity == entity)?;
        Some(self.tiles.remove(at))
    }

    /// Its first terrain: the scene's only one, unless it lays a range.
    /// Panics on a ground of stand-ins alone, which only a streamed range
    /// whose every tile went out is.
    pub fn first(&self) -> &GroundTile {
        &self.tiles[0]
    }

    /// The tile of `entity`, if it is one.
    pub fn tile_of(&self, entity: EntityId) -> Option<&GroundTile> {
        self.tiles.iter().find(|t| t.entity == entity).map(|t| &**t)
    }

    /// The tile world (x, z) is on: the first whose map holds it (two that
    /// share an edge agree on it); else, on a streamed range, the stand-in
    /// of the tile that is out there (#2287); else the nearest tile, whose
    /// edge answers.
    pub fn tile_at(&self, x: f32, z: f32) -> &GroundTile {
        if let Some(tile) = self.tiles.iter().find(|t| t.distance(x, z) <= 0.0) {
            return tile;
        }
        if let Some(stand_in) = self.stand_ins.iter().find(|t| t.distance(x, z) <= 0.0) {
            return stand_in;
        }
        // Off every map: the nearest edge, a tile's while any is in
        let nearest = if self.tiles.is_empty() {
            &self.stand_ins
        } else {
            &self.tiles
        };
        let mut best = (f32::INFINITY, 0);
        for (i, tile) in nearest.iter().enumerate() {
            let away = tile.distance(x, z);
            if away < best.0 {
                best = (away, i);
            }
        }
        &nearest[best.1]
    }

    /// Whether world (x, z) is answered by a stand-in (#2287): on a
    /// streamed tile that is out, so its height is the coarse shape drawn
    /// there, and nothing stands on it yet.
    pub fn stands_in(&self, x: f32, z: f32) -> bool {
        !self.tiles.iter().any(|t| t.distance(x, z) <= 0.0)
            && self.stand_ins.iter().any(|t| t.distance(x, z) <= 0.0)
    }

    /// Height, normal and layer weights at world (x, z), in one call: what a
    /// package asks from its fixed step (`ctx.resources.get::<SceneGround>()`),
    /// answered by the tile the point is on. On a streamed tile that is out,
    /// its stand-in's (#2287: the coarse shape drawn there, within the
    /// stand-in's error of the tile's; [`stands_in`](Self::stands_in) says
    /// so). A point off every map reads the nearest edge's.
    pub fn at(&self, x: f32, z: f32) -> GroundPoint {
        self.tile_at(x, z).at(x, z)
    }

    /// World y of the drawn surface at world (x, z).
    pub fn height(&self, x: f32, z: f32) -> f32 {
        self.tile_at(x, z).height(x, z)
    }

    /// The surface's unit normal at world (x, z).
    pub fn normal(&self, x: f32, z: f32) -> [f32; 3] {
        self.tile_at(x, z).normal(x, z)
    }

    /// The four layers' weights at world (x, z).
    pub fn weights(&self, x: f32, z: f32) -> [f32; 4] {
        self.tile_at(x, z).weights(x, z)
    }

    /// The chunks every tile is drawn in.
    pub fn chunks(&self) -> usize {
        self.tiles.iter().map(|t| t.chunks).sum()
    }
}

impl GroundTile {
    /// How far world (x, z) is from the tile's map in x and z: 0 on it.
    pub fn distance(&self, x: f32, z: f32) -> f32 {
        let dx = (self.origin[0] - x)
            .max(x - (self.origin[0] + self.size[0]))
            .max(0.0);
        let dz = (self.origin[2] - z)
            .max(z - (self.origin[2] + self.size[1]))
            .max(0.0);
        dx.hypot(dz)
    }

    /// Height, normal and layer weights at world (x, z), in one call. A
    /// point off the map reads the nearest edge's.
    pub fn at(&self, x: f32, z: f32) -> GroundPoint {
        GroundPoint {
            height: self.height(x, z),
            normal: self.normal(x, z),
            weights: self.weights(x, z),
        }
    }

    /// The ground's map coordinates of world (x, z): 0..1 across it.
    fn uv(&self, x: f32, z: f32) -> (f32, f32) {
        (
            (x - self.origin[0]) / self.size[0],
            (z - self.origin[2]) / self.size[1],
        )
    }

    /// World y of the drawn surface at world (x, z) (#1691): the heightmap
    /// bilinear in the terrain's frame, the transform's y added.
    pub fn height(&self, x: f32, z: f32) -> f32 {
        let (u, v) = self.uv(x, z);
        self.heightmap.sample(u, v) * self.height_scale + self.origin[1]
    }

    /// The surface's unit normal at world (x, z): the drawn mesh's vertex
    /// normals, blended across the triangle (x, z) is in as the GPU blends
    /// them, then normalized as the terrain's shader does. Each quad of the
    /// vertex grid is split from its (x0, z0) corner to its (x1, z1) corner,
    /// as the chunks are.
    pub fn normal(&self, x: f32, z: f32) -> [f32; 3] {
        let (u, v) = self.uv(x, z);
        let (columns, rows) = if self.grid.columns >= 2 && self.grid.rows >= 2 {
            (self.grid.columns, self.grid.rows)
        } else {
            (self.heightmap.width as usize, self.heightmap.depth as usize)
        };
        let cell = |t: f32, n: usize| -> (usize, f32) {
            let f = t.clamp(0.0, 1.0) * (n - 1) as f32;
            let i = (f.floor() as usize).min(n - 2);
            (i, f - i as f32)
        };
        let (i, fx) = cell(u, columns);
        let (j, fz) = cell(v, rows);
        let vertex = |i: usize, j: usize| {
            let (u, v) = (
                i as f32 / (columns - 1) as f32,
                j as f32 / (rows - 1) as f32,
            );
            match &self.range {
                // A tile's edge reads its neighbours, as its chunks do (#1888)
                Some(range) => self.heightmap.ringed_normal(
                    &range.ring,
                    u,
                    v,
                    self.size[0],
                    self.size[1],
                    self.height_scale,
                ),
                None => self.heightmap.compute_normal(
                    u,
                    v,
                    self.size[0],
                    self.size[1],
                    self.height_scale,
                ),
            }
        };
        // Barycentric weights in the triangle holding (fx, fz): (tl, bl, br)
        // below the diagonal (fz >= fx), (tl, br, tr) above it
        let tl = vertex(i, j);
        let br = vertex(i + 1, j + 1);
        let (other, w_tl, w_other, w_br) = if fz >= fx {
            (vertex(i, j + 1), 1.0 - fz, fz - fx, fx)
        } else {
            (vertex(i + 1, j), 1.0 - fx, fx - fz, fz)
        };
        let n: [f32; 3] = std::array::from_fn(|k| tl[k] * w_tl + other[k] * w_other + br[k] * w_br);
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len > 1e-12 {
            n.map(|c| c / len)
        } else {
            [0.0, 1.0, 0.0]
        }
    }

    /// The four layers' weights at world (x, z), as the splat map holds
    /// them; with no splat map, all layer 0.
    pub fn weights(&self, x: f32, z: f32) -> [f32; 4] {
        let (u, v) = self.uv(x, z);
        // A tile's map is a window of its range's (#1888)
        let (u, v) = match &self.range {
            Some(range) => range.splat_uv(u.clamp(0.0, 1.0), v.clamp(0.0, 1.0)),
            None => (u, v),
        };
        match &self.splat {
            Some(splat) => splat.sample(u, v),
            None => [1.0, 0.0, 0.0, 0.0],
        }
    }
}

/// The first point where a ray comes down onto the ground `height(x, z)`,
/// within the box `lo..hi`. `step` is the ground's texel: the ray advances
/// that far over the ground per sample, then the crossing step is bisected.
pub fn march(
    origin: [f32; 3],
    dir: [f32; 3],
    lo: [f32; 3],
    hi: [f32; 3],
    step: f32,
    height: impl Fn(f32, f32) -> f32,
) -> Option<[f32; 3]> {
    let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
    if len.is_nan() || len <= 1e-12 || step.is_nan() || step <= 0.0 {
        return None;
    }
    let d = [dir[0] / len, dir[1] / len, dir[2] / len];

    // Slab clip to the box. A flat field (lo y == hi y) still has a box: a
    // ray through its plane enters and leaves at the same t.
    let (mut t_in, mut t_out) = (0.0f32, f32::INFINITY);
    for axis in 0..3 {
        if d[axis].abs() < 1e-12 {
            if origin[axis] < lo[axis] || origin[axis] > hi[axis] {
                return None;
            }
            continue;
        }
        let a = (lo[axis] - origin[axis]) / d[axis];
        let b = (hi[axis] - origin[axis]) / d[axis];
        t_in = t_in.max(a.min(b));
        t_out = t_out.min(a.max(b));
    }
    if t_in.is_nan() || t_out.is_nan() || t_in > t_out {
        return None;
    }

    let at = |t: f32| {
        [
            origin[0] + d[0] * t,
            origin[1] + d[1] * t,
            origin[2] + d[2] * t,
        ]
    };
    // Above the ground: positive. On it: zero.
    let above = |t: f32| {
        let p = at(t);
        p[1] - height(p[0], p[2])
    };

    // One texel over the ground per step; a vertical ray takes the box's
    // height in one step, which is exact, since the ground under it is one
    // height.
    let over = (d[0] * d[0] + d[2] * d[2]).sqrt();
    let span = t_out - t_in;
    let dt = if over > 1e-9 {
        (step / over).min(span)
    } else {
        span
    };
    let steps = if dt > 0.0 {
        ((span / dt).ceil() as u64).clamp(1, 1 << 22)
    } else {
        1
    };

    let mut prev_t = t_in;
    let mut prev = above(t_in);
    // On the ground as it enters, or coming in through the field's side
    // under the ground: it meets the field's edge.
    if prev == 0.0 || (prev < 0.0 && t_in > 0.0) {
        let p = at(t_in);
        return Some([p[0], height(p[0], p[2]), p[2]]);
    }
    for i in 1..=steps {
        let t = if i == steps {
            t_out
        } else {
            t_in + dt * i as f32
        };
        let cur = above(t);
        if prev > 0.0 && cur <= 0.0 {
            let (mut a, mut b) = (prev_t, t);
            for _ in 0..24 {
                let mid = 0.5 * (a + b);
                if above(mid) > 0.0 {
                    a = mid;
                } else {
                    b = mid;
                }
            }
            let p = at(0.5 * (a + b));
            return Some([p[0], height(p[0], p[2]), p[2]]);
        }
        prev_t = t;
        prev = cur;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ramp along x: y = x / 4 over 0..100, sampled every `texel` units,
    /// placed at `origin`.
    fn ramp(origin: [f32; 2], texel: f32) -> GroundField {
        let n = (100.0 / texel) as u32 + 1;
        let mut heights = Vec::with_capacity((n * n) as usize);
        for _row in 0..n {
            for col in 0..n {
                heights.push(col as f32 * texel / 4.0);
            }
        }
        GroundField::new(
            Heightmap::from_raw(heights, n, n),
            origin,
            [100.0, 100.0],
            1.0,
            0.0,
        )
    }

    /// Hills: a sum of sines, sampled every 2 units over 200 x 200.
    fn hills() -> (GroundField, impl Fn(f32, f32) -> f32) {
        let f = |x: f32, z: f32| 12.0 * (x * 0.031).sin() * (z * 0.047).cos() + 15.0;
        let n = 101u32;
        let mut heights = Vec::with_capacity((n * n) as usize);
        for row in 0..n {
            for col in 0..n {
                heights.push(f(-50.0 + col as f32 * 2.0, 30.0 + row as f32 * 2.0));
            }
        }
        let field = GroundField::new(
            Heightmap::from_raw(heights, n, n),
            [-50.0, 30.0],
            [200.0, 200.0],
            1.0,
            0.0,
        );
        (field, f)
    }

    #[test]
    fn height_at_reads_the_placed_field() {
        let g = ramp([1000.0, -500.0], 1.0);
        assert!((g.height_at(1040.0, -450.0).unwrap() - 10.0).abs() < 1e-3);
        assert!((g.height_at(1040.5, -450.0).unwrap() - 10.125).abs() < 1e-3);
        assert_eq!(g.height_at(999.0, -450.0), None);
        assert_eq!(g.height_at(1040.0, -399.0), None);
        assert_eq!(g.y_range(), [0.0, 25.0]);
    }

    #[test]
    fn a_ray_down_lands_on_the_slope() {
        let g = ramp([0.0, 0.0], 1.0);
        let hit = g.ray([60.0, 500.0, 20.0], [0.0, -1.0, 0.0]).unwrap();
        assert!((hit[0] - 60.0).abs() < 1e-3 && (hit[2] - 20.0).abs() < 1e-3);
        assert!((hit[1] - 15.0).abs() < 1e-3, "{hit:?}");
    }

    #[test]
    fn a_slant_ray_finds_the_slope_not_the_plane_below() {
        // From high on the low side, looking up the slope: a plane at y = 0
        // would put the hit far past the true point.
        let g = ramp([0.0, 0.0], 2.0);
        let truth = [70.0f32, 17.5, 50.0];
        let eye = [10.0f32, 60.0, 50.0];
        let dir = [truth[0] - eye[0], truth[1] - eye[1], truth[2] - eye[2]];
        let hit = g.ray(eye, dir).unwrap();
        let err = ((hit[0] - truth[0]).powi(2) + (hit[2] - truth[2]).powi(2)).sqrt();
        assert!(err < 1e-2, "{hit:?}");
    }

    #[test]
    fn a_ray_from_off_the_field_comes_in() {
        let g = ramp([0.0, 0.0], 1.0);
        // Starts 400 units off the field's low edge, comes down in the middle.
        let eye = [-400.0f32, 100.0, 50.0];
        let truth = [40.0f32, 10.0, 50.0];
        let dir = [truth[0] - eye[0], truth[1] - eye[1], truth[2] - eye[2]];
        let hit = g.ray(eye, dir).unwrap();
        assert!((hit[0] - 40.0).abs() < 1e-2, "{hit:?}");
    }

    #[test]
    fn misses_are_none() {
        let g = ramp([0.0, 0.0], 1.0);
        // Up, into the sky.
        assert_eq!(g.ray([50.0, 100.0, 50.0], [0.0, 1.0, 0.0]), None);
        // Down, beside the field.
        assert_eq!(g.ray([150.0, 100.0, 50.0], [0.0, -1.0, 0.0]), None);
        // Level, above the highest ground.
        assert_eq!(g.ray([-10.0, 30.0, 50.0], [1.0, 0.0, 0.0]), None);
        // No direction.
        assert_eq!(g.ray([50.0, 100.0, 50.0], [0.0, 0.0, 0.0]), None);
    }

    #[test]
    fn a_ray_under_the_ground_comes_out_first() {
        // Level at y = 5, starting under the ramp's high side and running
        // down it, never comes down onto it from above: no hit.
        let g = ramp([0.0, 0.0], 1.0);
        assert_eq!(g.ray([90.0, 5.0, 50.0], [-1.0, 0.0, 0.0]), None);
    }

    #[test]
    fn a_ray_in_through_the_side_under_the_ground_meets_the_edge() {
        // Level at y = 10, coming in at the ramp's high edge (ground 25).
        let g = ramp([0.0, 0.0], 1.0);
        let hit = g.ray([300.0, 10.0, 50.0], [-1.0, 0.0, 0.0]).unwrap();
        assert!(
            (hit[0] - 100.0).abs() < 1e-3 && (hit[1] - 25.0).abs() < 1e-3,
            "{hit:?}"
        );
    }

    /// A flat tile `size` metres a side at `x`, its ground at `y`.
    fn flat(entity: u64, x: f32, y: f32, size: f32) -> GroundTile {
        GroundTile {
            entity: EntityId(entity),
            name: format!("t{entity}"),
            grid: HeightGrid {
                columns: 2,
                rows: 2,
                heights: vec![0.0; 4],
                width: size,
                depth: size,
            },
            origin: [x, y, 0.0],
            heightmap: Heightmap::from_raw(vec![0.0; 4], 2, 2),
            size: [size, size],
            height_scale: 1.0,
            chunks: 1,
            splat: None,
            range: None,
        }
    }

    /// #2287: a tile in answers on its map, a stand-in where no tile in
    /// does, and off every map the nearest tile in's edge (a stand-in's
    /// with none in).
    #[test]
    fn a_stand_in_answers_where_its_tile_is_out() {
        let ground = SceneGround::one(flat(1, 0.0, 10.0, 100.0))
            .with_stand_ins([flat(1, 0.0, 12.0, 100.0), flat(2, 100.0, 300.0, 100.0)]);
        assert_eq!(ground.height(50.0, 50.0), 10.0);
        assert!(!ground.stands_in(50.0, 50.0));
        assert_eq!(ground.height(150.0, 50.0), 300.0);
        assert!(ground.stands_in(150.0, 50.0));
        // Off every map: the tile in's edge, as before
        assert_eq!(ground.height(400.0, 50.0), 10.0);
        assert!(!ground.stands_in(400.0, 50.0));
        // Every tile out: the stand-ins answer alone
        let out = SceneGround {
            tiles: Vec::new(),
            stand_ins: Vec::new(),
        }
        .with_stand_ins([flat(2, 100.0, 300.0, 100.0)]);
        assert!(!out.is_empty());
        assert_eq!(out.height(400.0, 50.0), 300.0);
        assert_eq!(out.at(150.0, 50.0).normal, [0.0, 1.0, 0.0]);
    }

    #[test]
    fn hits_on_hills_lie_on_the_ground_within_a_texel() {
        let (g, f) = hills();
        let eye = [-120.0f32, 90.0, -40.0];
        let mut n = 0;
        for i in 0..20 {
            for j in 0..20 {
                // Aim a little under points on the true surface (the
                // bilinear ground can sit a hair below the sines), so every
                // ray comes down by the target. The first hit may be a hill
                // in front of it, so check the hit is on the ground and no
                // farther than the target.
                let tx = -40.0 + i as f32 * 9.5;
                let tz = 40.0 + j as f32 * 9.5;
                let target = [tx, f(tx, tz) - 0.1, tz];
                let dir = [target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]];
                let hit = g.ray(eye, dir).unwrap();
                assert!((hit[1] - g.height_at(hit[0], hit[2]).unwrap()).abs() < 1e-3);
                let d_hit = (hit[0] - eye[0]).hypot(hit[2] - eye[2]);
                let d_target = (tx - eye[0]).hypot(tz - eye[2]);
                assert!(d_hit <= d_target + 2.0, "{hit:?} past {target:?}");
                if d_target - d_hit < 2.0 {
                    n += 1;
                }
            }
        }
        // Most targets are in plain view of the eye, and land on themselves.
        assert!(n > 200, "{n}");
    }
}
