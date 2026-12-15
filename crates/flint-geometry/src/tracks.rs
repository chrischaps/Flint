//! Tracks in the snow (#1987): what a skier leaves behind, kept as a field
//! over the world that a package's fixed step or a script stamps while the
//! game runs, and the terrain draws as a groove.
//!
//! The field is the CPU's, and the one truth: stamps are rasterized here the
//! moment they are made, so a script reads a track back the same step
//! (`terrain_track`), every host (the player, `flint playtest` with no GPU,
//! `flint render --scripts`) keeps the same bytes, and a tile that streams
//! out and back in is handed its tracks again from here with nothing read
//! back from the GPU. The terrain's renderer takes what changed once a frame
//! (`TrackField::take_dirty`), a rectangle a page, and draws it.
//!
//! **Pages.** The world is cut into squares of [`PAGE`] texels a side at
//! `TrackSettings::texel` metres a texel (3.2 m at the default 0.05 m), on
//! one lattice from the world's origin, so a track crossing a range's tile
//! border is one track. A page is made on the first stamp that reaches it,
//! so the field holds the snow skied on and nothing else, and the oldest
//! stamped is let go past `TrackSettings::pages`.
//!
//! **A texel** is four bytes: red the depth (a share of
//! `TrackSettings::depth` metres), green the disturbance (snow thrown about
//! beside the groove: 1 at the groove's middle, 0 past [`SPRAY`] times its
//! half width), blue and alpha the depth's slope along x and z (metres a
//! metre, [`GRADIENT_MAX`] at 0 and 255, 0 at [`NEUTRAL`]), worked out here
//! so the shader's normal is one smooth fetch. Each page keeps its mip
//! levels too, every texel the mean of the four below, so a track far off
//! averages to a faint line instead of sparkling.
//!
//! **A stamp** is a stadium: the segment `length` long through (x, z) along
//! `heading` (degrees about +y, 0 facing -z, as `forward_from_yaw`), and
//! every point within `width / 2` of it, its depth falling as `(1 - s^2)^2`
//! across it (smooth at its edges, so a groove's slope has no step). Depth and disturbance keep the most any stamp gave them, so a
//! skier stamping each step leaves one unbroken groove and a second pass
//! over it deepens nothing that isn't deeper.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// Texels along a page's side.
pub const PAGE: u32 = 64;

/// A page's mip levels: 64 texels a side down to 1.
pub const LEVELS: u32 = PAGE.trailing_zeros() + 1;

/// The steepest slope blue and alpha hold, metres a metre.
pub const GRADIENT_MAX: f32 = 4.0;

/// Blue's and alpha's byte for no slope.
pub const NEUTRAL: u8 = 128;

/// How far past a groove's half width its stamp disturbs the snow.
pub const SPRAY: f32 = 1.6;

/// The narrowest half width a groove is drawn at, in texels: a narrower
/// one is spread to it, shallower. A groove sampled at texel centres reads
/// deeper where its middle passes over one than between two; at 0.75
/// texels a side, a ski's groove beaded along its length like a chain.
pub const NARROWEST: f32 = 1.5;

/// Cells along a page's side in its occupancy ([`TrackField::cells`]): 4,
/// so a page's cells are 16 bits, 16 texels (0.8 m at the default texel) a
/// side.
pub const CELLS: u32 = 4;

/// Texels along a cell's side.
pub const CELL: u32 = PAGE / CELLS;

/// A texel nothing has stamped: no depth, no disturbance, level.
pub const EMPTY: [u8; 4] = [0, 0, NEUTRAL, NEUTRAL];

/// How the scene keeps its tracks: read from its first `terrain` that says
/// (the component's `track_texel`, `track_depth`, `track_pages`,
/// `track_keep`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackSettings {
    /// Metres a texel (default 0.05: a ski's groove is two or three).
    pub texel: f32,
    /// Metres of depth a texel's red byte holds at 255 (default 0.5).
    pub depth: f32,
    /// The most pages kept, the oldest stamped let go past it (default 2048:
    /// about 6.5 km of one ski's line at the default texel, 45 MB with
    /// their mips, and as much again on the GPU).
    pub pages: usize,
    /// Whether a tile that streams out keeps its tracks to show again when
    /// it streams back in (default true); false lets them go with it.
    pub keep: bool,
}

/// [`TrackSettings::texel`]'s default.
pub const DEFAULT_TEXEL: f32 = 0.05;
/// [`TrackSettings::depth`]'s default.
pub const DEFAULT_DEPTH: f32 = 0.5;
/// [`TrackSettings::pages`]'s default.
pub const DEFAULT_PAGES: usize = 2048;

impl Default for TrackSettings {
    fn default() -> Self {
        Self {
            texel: DEFAULT_TEXEL,
            depth: DEFAULT_DEPTH,
            pages: DEFAULT_PAGES,
            keep: true,
        }
    }
}

impl TrackSettings {
    /// These settings with every number held to what the field can use: a
    /// texel of at least 1 cm, a depth over 0, at least one page.
    pub fn held(self) -> Self {
        let pos = |v: f32, least: f32, or: f32| if v.is_finite() { v.max(least) } else { or };
        Self {
            texel: pos(self.texel, 0.01, DEFAULT_TEXEL),
            depth: pos(self.depth, 0.001, DEFAULT_DEPTH),
            pages: self.pages.max(1),
            keep: self.keep,
        }
    }

    /// A page's side in metres.
    pub fn page_metres(&self) -> f32 {
        self.texel * PAGE as f32
    }
}

/// One mark in the snow: a groove `width` wide and `depth` deep along the
/// `length` metres through world (x, z) that `heading` points along.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stamp {
    pub x: f32,
    pub z: f32,
    /// Degrees about +y, 0 facing -z, positive turning left (as
    /// `forward_from_yaw` and `vehicle_place`).
    pub heading: f32,
    /// Metres across.
    pub width: f32,
    /// Metres along; 0 is a round dent `width` across.
    pub length: f32,
    /// Metres down at its middle.
    pub depth: f32,
}

impl Stamp {
    /// The groove between two points: what a skier stamps from where a ski
    /// was last step to where it is now.
    pub fn between(from: [f32; 2], to: [f32; 2], width: f32, depth: f32) -> Self {
        let (dx, dz) = (to[0] - from[0], to[1] - from[1]);
        let length = (dx * dx + dz * dz).sqrt();
        // forward = (-sin h, -cos h)
        let heading = if length > 0.0 {
            (-dx).atan2(-dz).to_degrees()
        } else {
            0.0
        };
        Self {
            x: (from[0] + to[0]) * 0.5,
            z: (from[1] + to[1]) * 0.5,
            heading,
            width,
            length,
            depth,
        }
    }

    /// Its segment's two ends.
    fn ends(&self) -> ([f32; 2], [f32; 2]) {
        let h = self.heading.to_radians();
        let half = self.length.max(0.0) * 0.5;
        let (fx, fz) = (-h.sin() * half, -h.cos() * half);
        ([self.x - fx, self.z - fz], [self.x + fx, self.z + fz])
    }

    /// Whether it can mark anything: every number finite, a width and a
    /// depth over 0.
    fn marks(&self) -> bool {
        [
            self.x,
            self.z,
            self.heading,
            self.width,
            self.length,
            self.depth,
        ]
        .iter()
        .all(|v| v.is_finite())
            && self.width > 0.0
            && self.depth > 0.0
    }
}

/// What the tracks are at a point.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TrackPoint {
    /// Metres the snow is pressed down.
    pub depth: f32,
    /// How churned it is, 0 to 1.
    pub disturbance: f32,
}

/// A page's place: its column along x and row along z, from the world's
/// origin.
pub type PageKey = [i32; 2];

/// Texels `[x0, x1) x [y0, y1)` of one page's level, x along world x and y
/// along world z.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Rect {
    fn union(self, o: Rect) -> Rect {
        Rect {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }

    /// The texels of `level` this rectangle of level 0 covers.
    pub fn at_level(self, level: u32) -> Rect {
        let up = |v: u32| (v + (1 << level) - 1) >> level;
        Rect {
            x0: self.x0 >> level,
            y0: self.y0 >> level,
            x1: up(self.x1),
            y1: up(self.y1),
        }
    }

    pub fn width(&self) -> u32 {
        self.x1 - self.x0
    }

    pub fn height(&self) -> u32 {
        self.y1 - self.y0
    }

    /// The whole of a level.
    pub fn whole(level: u32) -> Rect {
        let n = PAGE >> level;
        Rect {
            x0: 0,
            y0: 0,
            x1: n,
            y1: n,
        }
    }
}

/// One page: its levels, finest first, each row by row along x.
struct Page {
    levels: Vec<Vec<[u8; 4]>>,
    /// What changed at level 0 since the renderer last took it.
    dirty: Option<Rect>,
    /// The field's clock at its last stamp: the oldest goes first.
    used: u64,
    /// Bit `cy * CELLS + cx` set where any texel of that cell of level 0
    /// isn't [`EMPTY`] (#2274).
    cells: u16,
}

impl Page {
    fn new(used: u64) -> Self {
        Self {
            levels: (0..LEVELS)
                .map(|l| vec![EMPTY; ((PAGE >> l) * (PAGE >> l)) as usize])
                .collect(),
            dirty: None,
            used,
            cells: 0,
        }
    }

    fn mark(&mut self, r: Rect) {
        self.dirty = Some(self.dirty.map_or(r, |d| d.union(r)));
    }

    /// Levels 1 and on, and the cells, made again over what changed at
    /// level 0.
    fn settle(&mut self, r: Rect) {
        self.occupy(r);
        for level in 1..LEVELS {
            let n = (PAGE >> level) as usize;
            let below = n * 2;
            let r = r.at_level(level);
            let (lower, upper) = self.levels.split_at_mut(level as usize);
            let (src, dst) = (&lower[level as usize - 1], &mut upper[0]);
            for y in r.y0 as usize..r.y1 as usize {
                for x in r.x0 as usize..r.x1 as usize {
                    let at = |dx: usize, dy: usize| src[(y * 2 + dy) * below + x * 2 + dx];
                    let four = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
                    let mut out = [0u8; 4];
                    for (c, o) in out.iter_mut().enumerate() {
                        let sum: u32 = four.iter().map(|t| t[c] as u32).sum();
                        *o = ((sum + 2) / 4) as u8;
                    }
                    dst[y * n + x] = out;
                }
            }
        }
    }
}

impl Page {
    /// The cells `r` touches looked at again: each set where any of its
    /// texels holds something. A whole cell is read, so a cell is cleared
    /// only when all of it is empty.
    fn occupy(&mut self, r: Rect) {
        let texels = &self.levels[0];
        for cy in r.y0 / CELL..r.y1.div_ceil(CELL) {
            for cx in r.x0 / CELL..r.x1.div_ceil(CELL) {
                let full = (cy * CELL..(cy + 1) * CELL).any(|y| {
                    let row = (y * PAGE + cx * CELL) as usize;
                    texels[row..row + CELL as usize].iter().any(|t| *t != EMPTY)
                });
                let bit = 1u16 << (cy * CELLS + cx);
                if full {
                    self.cells |= bit;
                } else {
                    self.cells &= !bit;
                }
            }
        }
    }
}

/// Every field made gets its own id, so a renderer handed a new scene's
/// field forgets the last one's pages.
static FIELDS: AtomicU64 = AtomicU64::new(1);

/// The scene's tracks: every page stamped, by place.
pub struct TrackField {
    settings: TrackSettings,
    pages: HashMap<PageKey, Page>,
    /// Counts stamps, so the oldest page is known.
    clock: u64,
    id: u64,
    /// Counts `clear`s, and pages let go (to the cap or with a tile), so a
    /// renderer knows when to look again at what it holds.
    cleared: u64,
    dropped: u64,
}

impl Default for TrackField {
    fn default() -> Self {
        Self::new(TrackSettings::default())
    }
}

impl TrackField {
    pub fn new(settings: TrackSettings) -> Self {
        Self {
            settings: settings.held(),
            pages: HashMap::new(),
            clock: 0,
            id: FIELDS.fetch_add(1, Ordering::Relaxed),
            cleared: 0,
            dropped: 0,
        }
    }

    pub fn settings(&self) -> &TrackSettings {
        &self.settings
    }

    /// This field's own number: another field (the next scene's) has another.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// How many times it was cleared.
    pub fn cleared(&self) -> u64 {
        self.cleared
    }

    /// How many pages it has let go, one way or another.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// How many pages it holds.
    pub fn len(&self) -> usize {
        self.pages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    /// The bytes its pages hold, every level.
    pub fn bytes(&self) -> usize {
        self.pages.len() * page_bytes()
    }

    /// Every track gone: what a restart calls.
    pub fn clear(&mut self) {
        self.pages.clear();
        self.cleared += 1;
    }

    /// Lay one stamp into the snow. False, and nothing marked, for a stamp
    /// with a number that isn't finite or no width or depth.
    pub fn stamp(&mut self, s: &Stamp) -> bool {
        if !s.marks() {
            return false;
        }
        self.clock += 1;
        let t = self.settings.texel;
        let (a, b) = s.ends();
        // A groove a texel or two wide reads deeper where its middle
        // passes over a texel centre than between two, a chain of beads:
        // spread to NARROWEST texels, as shallow as keeps its cross-section
        let r = (s.width * 0.5).max(t * NARROWEST);
        let spread = s.width * 0.5 / r;
        let reach = r * SPRAY;
        // The texels whose centres the spray could reach
        let lo = |v: f32| ((v - reach) / t - 0.5).floor() as i64;
        let hi = |v: f32| ((v + reach) / t - 0.5).ceil() as i64;
        let (x0, x1) = (lo(a[0].min(b[0])), hi(a[0].max(b[0])));
        let (z0, z1) = (lo(a[1].min(b[1])), hi(a[1].max(b[1])));
        let range = |v0: i64, v1: i64| {
            (
                v0.max(i32::MIN as i64 + 1) as i32,
                v1.min(i32::MAX as i64 - 1) as i32,
            )
        };
        let ((x0, x1), (z0, z1)) = (range(x0, x1), range(z0, z1));
        let full = (s.depth * spread / self.settings.depth).min(1.0) * 255.0;
        let (ab, ab2) = ([b[0] - a[0], b[1] - a[1]], {
            let d = [b[0] - a[0], b[1] - a[1]];
            d[0] * d[0] + d[1] * d[1]
        });
        let clock = self.clock;
        self.each_texel(x0, x1, z0, z1, clock, |ix, iz, texel| {
            let p = [(ix as f32 + 0.5) * t, (iz as f32 + 0.5) * t];
            let along = if ab2 > 0.0 {
                (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / ab2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (dx, dz) = (p[0] - a[0] - ab[0] * along, p[1] - a[1] - ab[1] * along);
            let q = (dx * dx + dz * dz).sqrt() / r;
            let depth = if q < 1.0 {
                let k = 1.0 - q * q;
                (full * k * k).round() as u8
            } else {
                0
            };
            let churn = (((SPRAY - q) / (SPRAY - 0.5)).clamp(0.0, 1.0) * 255.0).round() as u8;
            texel[0] = texel[0].max(depth);
            texel[1] = texel[1].max(churn);
        });
        // The slope one texel round what moved
        self.slopes(x0 - 1, x1 + 1, z0 - 1, z1 + 1);
        true
    }

    /// Visit every texel of `[x0, x1] x [z0, z1]` (global texel indices),
    /// making the pages it reaches, a page at a time.
    fn each_texel(
        &mut self,
        x0: i32,
        x1: i32,
        z0: i32,
        z1: i32,
        clock: u64,
        mut visit: impl FnMut(i32, i32, &mut [u8; 4]),
    ) {
        let n = PAGE as i32;
        for pz in z0.div_euclid(n)..=z1.div_euclid(n) {
            for px in x0.div_euclid(n)..=x1.div_euclid(n) {
                let (bx, bz) = (px * n, pz * n);
                let (lx0, lx1) = ((x0 - bx).max(0), (x1 - bx).min(n - 1));
                let (lz0, lz1) = ((z0 - bz).max(0), (z1 - bz).min(n - 1));
                let page = self.page_mut([px, pz], clock);
                for lz in lz0..=lz1 {
                    for lx in lx0..=lx1 {
                        let texel = &mut page.levels[0][(lz * n + lx) as usize];
                        visit(bx + lx, bz + lz, texel);
                    }
                }
                page.used = clock;
                page.mark(Rect {
                    x0: lx0 as u32,
                    y0: lz0 as u32,
                    x1: lx1 as u32 + 1,
                    y1: lz1 as u32 + 1,
                });
            }
        }
    }

    /// The page at `key`, made if it isn't, letting the oldest go when the
    /// field is full.
    fn page_mut(&mut self, key: PageKey, clock: u64) -> &mut Page {
        if !self.pages.contains_key(&key) && self.pages.len() >= self.settings.pages {
            // Never one this stamp has marked: their clock is now's
            let oldest = self
                .pages
                .iter()
                .filter(|(_, p)| p.used < clock)
                .min_by_key(|(k, p)| (p.used, **k))
                .map(|(k, _)| *k);
            if let Some(oldest) = oldest {
                self.pages.remove(&oldest);
                self.dropped += 1;
            }
        }
        self.pages.entry(key).or_insert_with(|| Page::new(clock))
    }

    /// The raw depth byte at global texel (ix, iz): 0 where no page is.
    fn depth_byte(&self, ix: i32, iz: i32) -> u8 {
        self.texel(ix, iz).map_or(0, |t| t[0])
    }

    fn texel(&self, ix: i32, iz: i32) -> Option<[u8; 4]> {
        let n = PAGE as i32;
        let page = self.pages.get(&[ix.div_euclid(n), iz.div_euclid(n)])?;
        Some(page.levels[0][(iz.rem_euclid(n) * n + ix.rem_euclid(n)) as usize])
    }

    /// Blue and alpha again over `[x0, x1] x [z0, z1]`: each texel's depth
    /// slope by central differences, in metres a metre.
    fn slopes(&mut self, x0: i32, x1: i32, z0: i32, z1: i32) {
        let scale = self.settings.depth / 255.0 / (2.0 * self.settings.texel);
        let encode =
            |g: f32| (NEUTRAL as f32 + (g / GRADIENT_MAX).clamp(-1.0, 1.0) * 127.0).round() as u8;
        // Worked out first, since a texel reads its neighbours' pages
        let w = (x1 - x0 + 1) as usize;
        let mut out = Vec::with_capacity(w * (z1 - z0 + 1) as usize);
        for iz in z0..=z1 {
            for ix in x0..=x1 {
                let d = |x: i32, z: i32| self.depth_byte(x, z) as f32;
                let gx = (d(ix + 1, iz) - d(ix - 1, iz)) * scale;
                let gz = (d(ix, iz + 1) - d(ix, iz - 1)) * scale;
                out.push([encode(gx), encode(gz)]);
            }
        }
        // A page the stamp didn't reach is made only for a slope it shows
        let n = PAGE as i32;
        let clock = self.clock;
        for pz in z0.div_euclid(n)..=z1.div_euclid(n) {
            for px in x0.div_euclid(n)..=x1.div_euclid(n) {
                let (bx, bz) = (px * n, pz * n);
                let (sx0, sx1) = ((x0).max(bx), x1.min(bx + n - 1));
                let (sz0, sz1) = ((z0).max(bz), z1.min(bz + n - 1));
                let at = |ix: i32, iz: i32| out[(iz - z0) as usize * w + (ix - x0) as usize];
                let level = |ix, iz| at(ix, iz) == [NEUTRAL, NEUTRAL];
                if !self.pages.contains_key(&[px, pz])
                    && (sz0..=sz1).all(|iz| (sx0..=sx1).all(|ix| level(ix, iz)))
                {
                    continue;
                }
                self.each_texel(sx0, sx1, sz0, sz1, clock, |ix, iz, texel| {
                    let [gx, gz] = at(ix, iz);
                    texel[2] = gx;
                    texel[3] = gz;
                });
            }
        }
    }

    /// The tracks at world (x, z): depth and disturbance bilinear between
    /// texel centres, as the terrain's shader reads its finest level.
    pub fn at(&self, x: f32, z: f32) -> TrackPoint {
        if self.pages.is_empty() || !(x.is_finite() && z.is_finite()) {
            return TrackPoint::default();
        }
        let t = self.settings.texel;
        let (u, v) = (x / t - 0.5, z / t - 0.5);
        let (i, j) = (u.floor(), v.floor());
        let (fu, fv) = (u - i, v - j);
        let (i, j) = (i as i32, j as i32);
        let get = |di: i32, dj: i32| self.texel(i + di, j + dj).unwrap_or(EMPTY);
        let mix = |c: usize| {
            let row = |dj| get(0, dj)[c] as f32 * (1.0 - fu) + get(1, dj)[c] as f32 * fu;
            (row(0) * (1.0 - fv) + row(1) * fv) / 255.0
        };
        TrackPoint {
            depth: mix(0) * self.settings.depth,
            disturbance: mix(1),
        }
    }

    /// Take what changed since the last take: each page whose texels moved
    /// and the rectangle of its level 0 they lie in, its coarser levels made
    /// again under it ([`Rect::at_level`] says where). Pages in key order.
    pub fn take_dirty(&mut self) -> Vec<(PageKey, Rect)> {
        let mut out = Vec::new();
        for (key, page) in &mut self.pages {
            if let Some(r) = page.dirty.take() {
                page.settle(r);
                out.push((*key, r));
            }
        }
        out.sort_by_key(|(k, _)| [k[1], k[0]]);
        out
    }

    /// A page's level as it stands, row by row along x: `None` where no
    /// page is.
    pub fn level(&self, key: PageKey, level: u32) -> Option<&[[u8; 4]]> {
        self.pages
            .get(&key)
            .and_then(|p| p.levels.get(level as usize))
            .map(Vec::as_slice)
    }

    /// A page's occupancy as it stands after the last [`take_dirty`]: bit
    /// `cy * CELLS + cx` set where any texel of that cell (`CELL` texels a
    /// side of level 0, `cx` along x) isn't [`EMPTY`]. A coarser level's
    /// texel is the rounded mean of the four below, so it is `EMPTY`
    /// wherever every level-0 texel under it is: a cell clear here is clear
    /// at every level, which lets the shader stop before reading the atlas
    /// (#2274). 0 where no page is.
    ///
    /// [`take_dirty`]: Self::take_dirty
    pub fn cells(&self, key: PageKey) -> u16 {
        self.pages.get(&key).map_or(0, |p| p.cells)
    }

    /// Whether a page is held.
    pub fn has(&self, key: PageKey) -> bool {
        self.pages.contains_key(&key)
    }

    /// The pages held that lie over the world box `min..max` (x, z), in key
    /// order.
    pub fn pages_over(&self, min: [f32; 2], max: [f32; 2]) -> Vec<PageKey> {
        let [lo, hi] = self.keys_over(min, max);
        let mut keys: Vec<PageKey> = self
            .pages
            .keys()
            .filter(|k| (lo[0]..=hi[0]).contains(&k[0]) && (lo[1]..=hi[1]).contains(&k[1]))
            .copied()
            .collect();
        keys.sort_by_key(|k| [k[1], k[0]]);
        keys
    }

    /// The first and last page keys over the world box `min..max`.
    pub fn keys_over(&self, min: [f32; 2], max: [f32; 2]) -> [PageKey; 2] {
        let m = self.settings.page_metres();
        let key = |p: [f32; 2]| [(p[0] / m).floor() as i32, (p[1] / m).floor() as i32];
        [key(min), key(max)]
    }

    /// Let every page go that lies over none of `boxes` (world x, z): what a
    /// field that doesn't keep its tracks does when a tile streams out.
    pub fn retain_over(&mut self, boxes: &[([f32; 2], [f32; 2])]) {
        let spans: Vec<[PageKey; 2]> = boxes.iter().map(|(a, b)| self.keys_over(*a, *b)).collect();
        let before = self.pages.len();
        self.pages.retain(|k, _| {
            spans
                .iter()
                .any(|[lo, hi]| (lo[0]..=hi[0]).contains(&k[0]) && (lo[1]..=hi[1]).contains(&k[1]))
        });
        self.dropped += (before - self.pages.len()) as u64;
    }
}

/// The bytes a page holds, every level.
pub fn page_bytes() -> usize {
    (0..LEVELS)
        .map(|l| ((PAGE >> l) * (PAGE >> l)) as usize * 4)
        .sum()
}

/// The scene's tracks as the run lends them (#1987): in its resources, for a
/// package's fixed step (`ctx.resources.get::<GroundTracks>()`), and the
/// `terrain` module's state, for scripts. A clone is the same field.
#[derive(Clone, Default)]
pub struct GroundTracks(Arc<Mutex<TrackField>>);

impl GroundTracks {
    pub fn new(settings: TrackSettings) -> Self {
        Self(Arc::new(Mutex::new(TrackField::new(settings))))
    }

    /// The field itself, for as long as the guard lives.
    pub fn field(&self) -> MutexGuard<'_, TrackField> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Lay one stamp into the snow ([`TrackField::stamp`]).
    pub fn stamp(&self, stamp: &Stamp) -> bool {
        self.field().stamp(stamp)
    }

    /// Every track gone.
    pub fn clear(&self) {
        self.field().clear()
    }

    /// The tracks at world (x, z).
    pub fn at(&self, x: f32, z: f32) -> TrackPoint {
        self.field().at(x, z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A field at 0.1 m texels: pages 6.4 m a side.
    fn field() -> TrackField {
        TrackField::new(TrackSettings {
            texel: 0.1,
            ..TrackSettings::default()
        })
    }

    #[test]
    fn a_stamp_presses_its_middle_deepest_and_leaves_the_snow_past_it() {
        let mut f = field();
        // Down a column of texel centres (0.1 m texels: centres at .05)
        assert!(f.stamp(&Stamp {
            x: 1.05,
            z: 1.05,
            heading: 0.0,
            width: 0.4,
            length: 2.0,
            depth: 0.1,
        }));
        let mid = f.at(1.05, 1.05);
        assert!((mid.depth - 0.1).abs() < 0.01, "{mid:?}");
        assert!(mid.disturbance > 0.99);
        // Along it (heading 0 runs along z): as deep
        assert!((f.at(1.05, 1.85).depth - 0.1).abs() < 0.01);
        // Across it, past its half width: none, but churned
        let beside = f.at(1.35, 1.05);
        assert_eq!(beside.depth, 0.0);
        assert!(beside.disturbance > 0.0);
        // Past the spray: untouched
        assert_eq!(f.at(1.55, 1.05), TrackPoint::default());
        // Past its end
        assert_eq!(f.at(1.05, 2.55).depth, 0.0);
    }

    #[test]
    fn stamps_keep_the_deepest_and_cross_pages_as_one_groove() {
        let mut f = field();
        let m = f.settings().page_metres();
        // Across a page border at x = m, along a row of texel centres
        let s = Stamp::between([m - 2.0, 3.05], [m + 2.0, 3.05], 0.3, 0.05);
        assert!((s.heading - -90.0).abs() < 1e-3 || (s.heading - 270.0).abs() < 1e-3);
        f.stamp(&s);
        assert_eq!(f.len(), 2);
        for x in [m - 1.5, m - 0.05, m, m + 0.05, m + 1.5] {
            let p = f.at(x, 3.05);
            assert!((p.depth - 0.05).abs() < 0.003, "at {x}: {p:?}");
        }
        // A shallower stamp over it changes nothing; a deeper one deepens
        f.stamp(&Stamp::between([m - 2.0, 3.05], [m + 2.0, 3.05], 0.3, 0.02));
        assert!((f.at(m, 3.05).depth - 0.05).abs() < 0.003);
        f.stamp(&Stamp::between([m - 2.0, 3.05], [m + 2.0, 3.05], 0.3, 0.2));
        assert!((f.at(m, 3.05).depth - 0.2).abs() < 0.003);
    }

    #[test]
    fn the_slope_bytes_lean_toward_the_groove() {
        let mut f = field();
        f.stamp(&Stamp {
            x: 0.55,
            z: 0.55,
            heading: 0.0,
            width: 0.6,
            length: 1.0,
            depth: 0.1,
        });
        // West of the middle the depth grows toward +x: blue over neutral
        let west = f.texel(3, 5).unwrap();
        let east = f.texel(7, 5).unwrap();
        assert!(west[2] > NEUTRAL && east[2] < NEUTRAL, "{west:?} {east:?}");
        // Along the groove: no slope in z
        assert_eq!(f.texel(5, 5).unwrap()[3], NEUTRAL);
    }

    #[test]
    fn a_page_settles_its_mips_over_what_changed() {
        let mut f = field();
        f.stamp(&Stamp {
            x: 3.2,
            z: 3.2,
            heading: 0.0,
            width: 1.0,
            length: 1.0,
            depth: 0.5,
        });
        let dirty = f.take_dirty();
        assert_eq!(dirty.len(), 1);
        assert!(f.take_dirty().is_empty(), "taken once");
        let (key, _) = dirty[0];
        let last = f.level(key, LEVELS - 1).unwrap();
        assert_eq!(last.len(), 1);
        // The whole page's mean depth
        let l0 = f.level(key, 0).unwrap();
        let mean = l0.iter().map(|t| t[0] as f32).sum::<f32>() / l0.len() as f32;
        assert!(
            (last[0][0] as f32 - mean).abs() <= 3.0,
            "{} {mean}",
            last[0][0]
        );
        assert!(last[0][0] > 0);
    }

    /// #2274: a cell clear in `cells` is clear at every level, so the
    /// shader may stop there before reading a texel; a cell holding any
    /// level-0 texel is set.
    #[test]
    fn a_pages_cells_hold_every_texel_it_draws_at_every_level() {
        let mut f = field();
        // A faint groove (a byte or two deep) beside a deep one, crossing
        // a page's corner, so the mips round some cells to nothing
        f.stamp(&Stamp::between([0.3, 0.4], [2.9, 3.0], 0.1, 0.002));
        f.stamp(&Stamp::between([1.0, 2.5], [5.0, 2.7], 0.2, 0.3));
        f.take_dirty();
        let mut seen = 0;
        for key in f.pages_over([-4.0, -4.0], [8.0, 8.0]) {
            let cells = f.cells(key);
            for level in 0..LEVELS {
                let n = PAGE >> level;
                let texels = f.level(key, level).unwrap();
                for y in 0..n {
                    for x in 0..n {
                        // Level-0 texels under this one, and so its cells
                        let (x0, y0) = ((x << level) / CELL, (y << level) / CELL);
                        let (x1, y1) = (
                            (((x + 1) << level) - 1) / CELL,
                            (((y + 1) << level) - 1) / CELL,
                        );
                        let any = (y0..=y1)
                            .any(|cy| (x0..=x1).any(|cx| cells & (1 << (cy * CELLS + cx)) != 0));
                        let full = texels[(y * n + x) as usize] != EMPTY;
                        assert!(!full || any, "{key:?} level {level} texel {x},{y}");
                        if level == 0 {
                            let bit = cells & (1 << (y / CELL * CELLS + x / CELL)) != 0;
                            seen += full as usize;
                            if full {
                                assert!(bit);
                            }
                        }
                    }
                }
            }
            // A set cell holds something at level 0
            let l0 = f.level(key, 0).unwrap();
            for c in 0..CELLS * CELLS {
                if cells & (1 << c) == 0 {
                    continue;
                }
                let (cx, cy) = (c % CELLS, c / CELLS);
                let any = (cy * CELL..(cy + 1) * CELL).any(|y| {
                    (cx * CELL..(cx + 1) * CELL).any(|x| l0[(y * PAGE + x) as usize] != EMPTY)
                });
                assert!(any, "{key:?} cell {cx},{cy} set over nothing");
            }
            assert_ne!(
                cells, 0xFFFF,
                "{key:?}: a page with a groove across it has empty cells"
            );
        }
        assert!(seen > 0);
        assert_eq!(f.cells([40, 40]), 0, "no page");
    }

    #[test]
    fn the_oldest_page_goes_when_the_field_is_full() {
        let mut f = TrackField::new(TrackSettings {
            pages: 2,
            texel: 0.1,
            ..TrackSettings::default()
        });
        let m = f.settings().page_metres();
        let dent = |f: &mut TrackField, x: f32| {
            f.stamp(&Stamp {
                x,
                z: m * 0.5,
                heading: 0.0,
                width: 0.2,
                length: 0.0,
                depth: 0.1,
            })
        };
        dent(&mut f, m * 0.5);
        dent(&mut f, m * 1.5);
        dent(&mut f, m * 0.5); // the first again: now the newest
        dent(&mut f, m * 2.5);
        assert_eq!(f.len(), 2);
        assert!(f.has([0, 0]) && f.has([2, 0]) && !f.has([1, 0]));
        assert_eq!(f.dropped(), 1);
    }

    #[test]
    fn a_field_that_keeps_nothing_lets_go_what_lies_over_no_tile() {
        let mut f = field();
        f.stamp(&Stamp::between([1.0, 1.0], [30.0, 1.0], 0.3, 0.1));
        let n = f.len();
        assert!(n >= 5);
        f.retain_over(&[([0.0, 0.0], [10.0, 10.0])]);
        assert_eq!(f.len(), 2, "the pages over 0..10 m");
        assert_eq!(f.dropped(), (n - 2) as u64);
    }

    /// A ski's 9 cm groove at the default 5 cm texels, at an angle to the
    /// texel rows: read along its middle, as the shader reads it, its depth
    /// holds within a fifth. Drawn at 0.75 texel a side with a `1 - s^2`
    /// profile it read 0.71 to 1.0 of its depth, and its slope (sharp at the
    /// profile's edge) jumped from texel to texel: a chain of beads close up.
    #[test]
    fn a_narrow_groove_reads_level_along_its_length() {
        let mut f = TrackField::new(TrackSettings::default());
        let (a, b) = ([0.013, 0.0], [3.0, 1.1]);
        f.stamp(&Stamp::between(a, b, 0.09, 0.05));
        let along: Vec<f32> = (0..=200)
            .map(|i| {
                let s = 0.2 + 0.6 * i as f32 / 200.0;
                f.at(a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s)
                    .depth
            })
            .collect();
        let most = along.iter().cloned().fold(0.0, f32::max);
        let least = along.iter().cloned().fold(f32::MAX, f32::min);
        assert!(most > 0.02, "{most}");
        assert!(least > 0.78 * most, "{least} to {most} along the groove");
    }

    #[test]
    fn a_stamp_that_cant_mark_marks_nothing() {
        let mut f = field();
        for s in [
            Stamp::between([0.0, 0.0], [1.0, 0.0], 0.0, 0.1),
            Stamp::between([0.0, 0.0], [1.0, 0.0], 0.2, -0.1),
            Stamp::between([0.0, f32::NAN], [1.0, 0.0], 0.2, 0.1),
        ] {
            assert!(!f.stamp(&s));
        }
        assert!(f.is_empty());
        // Below zero too: pages on the lattice's negative side
        assert!(f.stamp(&Stamp::between([-3.0, -3.0], [-2.0, -2.0], 0.4, 0.1)));
        assert!(f.at(-2.45, -2.45).depth > 0.09, "{:?}", f.at(-2.45, -2.45));
        assert!(f.has([-1, -1]));
    }
}

/// What two skis stamping at 60 Hz cost the CPU (#1987), measured:
/// `cargo test -p flint-geometry --release --lib two_skis -- --ignored --nocapture`.
/// A skier carving S-turns at 15 m/s on the default field, each frame two
/// stamps from where the skis were and the frame's take (the dirty pages'
/// mips settled: what the renderer uploads). Prints the frame's time, its
/// bytes to upload and the field's size after a minute.
#[cfg(test)]
mod cost {
    use super::*;

    #[test]
    #[ignore = "a measurement: run in release with --nocapture"]
    fn two_skis_at_60_hz() {
        let mut f = TrackField::new(TrackSettings::default());
        let line = |t: f32| {
            let z = -15.0 * t;
            [16.0 + 6.5 * (-z * 0.13).sin(), z]
        };
        let skis = |t: f32| {
            let (a, b) = (line(t), line(t + 0.01));
            let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
            let len = (dx * dx + dz * dz).sqrt();
            let (ox, oz) = (dz / len * 0.12, -dx / len * 0.12);
            [[a[0] + ox, a[1] + oz], [a[0] - ox, a[1] - oz]]
        };
        let frames = 3600;
        let mut times = Vec::with_capacity(frames);
        let mut bytes = Vec::with_capacity(frames);
        for n in 1..=frames {
            let (t0, t1) = ((n - 1) as f32 / 60.0, n as f32 / 60.0);
            let (from, to) = (skis(t0), skis(t1));
            let start = std::time::Instant::now();
            for i in 0..2 {
                f.stamp(&Stamp::between(from[i], to[i], 0.09, 0.05));
            }
            let dirty = f.take_dirty();
            times.push(start.elapsed().as_secs_f64() * 1e6);
            bytes.push(
                dirty
                    .iter()
                    .map(|(_, r)| {
                        (0..LEVELS)
                            .map(|l| {
                                let r = r.at_level(l);
                                (r.width() * r.height() * 4) as usize
                            })
                            .sum::<usize>()
                    })
                    .sum::<usize>(),
            );
        }
        times.sort_by(f64::total_cmp);
        bytes.sort();
        let q = |v: &[f64], p: f64| v[((v.len() - 1) as f64 * p) as usize];
        println!(
            "two skis at 60 Hz, {} frames: {:.1} us p50, {:.1} p99, {:.1} max a frame; \
             upload {} bytes p50, {} p99, {} max; {} pages, {:.1} MB",
            frames,
            q(&times, 0.5),
            q(&times, 0.99),
            times[frames - 1],
            bytes[frames / 2],
            bytes[frames * 99 / 100],
            bytes[frames - 1],
            f.len(),
            f.bytes() as f64 / 1e6
        );
    }
}
