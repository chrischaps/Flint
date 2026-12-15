//! A grid of heights and its bilinear sampling: the plain half of the
//! terrain package's heightmap (#1623, ADR 0138 decision 5).
//!
//! It was flint-terrain's, where reading and writing its PNG still are
//! (`flint_terrain::HeightmapFiles`). Here it is what the kernel's ground
//! ([`GroundField`](crate::ground::GroundField)) samples, so flint-script and
//! a game's own ground need no terrain crate.

/// A grayscale heightmap with bilinear sampling
#[derive(Debug, Clone, PartialEq)]
pub struct Heightmap {
    /// Row-major height values normalized to [0..1]
    heights: Vec<f32>,
    /// Width in pixels
    pub width: u32,
    /// Depth (height) in pixels
    pub depth: u32,
}

impl Heightmap {
    /// A heightmap of `width` x `depth` samples, row by row.
    pub fn from_raw(heights: Vec<f32>, width: u32, depth: u32) -> Self {
        assert_eq!(heights.len(), (width * depth) as usize);
        Self {
            heights,
            width,
            depth,
        }
    }

    /// Bilinear sample at normalized UV coordinates (0..1, 0..1).
    /// Returns interpolated height in [0..1].
    pub fn sample(&self, u: f32, v: f32) -> f32 {
        self.sample_with(u, v, |_, _, h| h)
    }

    /// [`Heightmap::sample`] over the samples as `each` changes them: it
    /// is handed each of the four the bilinear reads (column, row, height)
    /// and answers the height to read there. What a map with something set
    /// into it reads at one point without the whole map changed (#2304).
    pub fn sample_with(&self, u: f32, v: f32, each: impl Fn(u32, u32, f32) -> f32) -> f32 {
        let u = u.clamp(0.0, 1.0);
        let v = v.clamp(0.0, 1.0);

        let fx = u * (self.width - 1) as f32;
        let fz = v * (self.depth - 1) as f32;

        let x0 = (fx as u32).min(self.width - 2);
        let z0 = (fz as u32).min(self.depth - 2);
        let x1 = x0 + 1;
        let z1 = z0 + 1;

        let tx = fx - x0 as f32;
        let tz = fz - z0 as f32;

        let h00 = each(x0, z0, self.get(x0, z0));
        let h10 = each(x1, z0, self.get(x1, z0));
        let h01 = each(x0, z1, self.get(x0, z1));
        let h11 = each(x1, z1, self.get(x1, z1));

        let h0 = h00 * (1.0 - tx) + h10 * tx;
        let h1 = h01 * (1.0 - tx) + h11 * tx;

        h0 * (1.0 - tz) + h1 * tz
    }

    /// Compute the surface normal at a UV position using finite differences.
    pub fn compute_normal(
        &self,
        u: f32,
        v: f32,
        world_width: f32,
        world_depth: f32,
        height_scale: f32,
    ) -> [f32; 3] {
        let eps_u = 1.0 / (self.width as f32);
        let eps_v = 1.0 / (self.depth as f32);

        let h_left = self.sample((u - eps_u).max(0.0), v) * height_scale;
        let h_right = self.sample((u + eps_u).min(1.0), v) * height_scale;
        let h_down = self.sample(u, (v - eps_v).max(0.0)) * height_scale;
        let h_up = self.sample(u, (v + eps_v).min(1.0)) * height_scale;

        let dx = (h_right - h_left) / (2.0 * eps_u * world_width);
        let dz = (h_up - h_down) / (2.0 * eps_v * world_depth);

        // Normal = normalize(-dh/dx, 1, -dh/dz)
        let nx = -dx;
        let ny = 1.0;
        let nz = -dz;
        let len = (nx * nx + ny * ny + nz * nz).sqrt();

        [nx / len, ny / len, nz / len]
    }

    /// Clone the raw height data (used by Terrain to take ownership)
    pub fn clone_heights(&self) -> Vec<f32> {
        self.heights.clone()
    }

    /// Get a reference to the raw height data.
    pub fn heights(&self) -> &[f32] {
        &self.heights
    }

    /// Get a mutable reference to the raw height data.
    pub fn heights_mut(&mut self) -> &mut [f32] {
        &mut self.heights
    }

    /// Replace the height data entirely.
    pub fn set_heights(&mut self, heights: Vec<f32>) {
        assert_eq!(heights.len(), (self.width * self.depth) as usize);
        self.heights = heights;
    }

    /// The sample at column `x`, row `z`.
    pub fn get(&self, x: u32, z: u32) -> f32 {
        self.heights[(z * self.width + x) as usize]
    }
}

/// The samples just outside a tile's heightmap (#1888): one ring, its
/// neighbours' in the range it was cut from, or its own edge's again where
/// the range ends. What lets a tile's edge vertices take the normal the
/// whole range has there, so two tiles that share an edge shade it alike.
#[derive(Debug, Clone, PartialEq)]
pub struct HeightRing {
    /// Column -1, rows -1 ..= depth: `depth + 2` samples.
    pub minus_x: Vec<f32>,
    /// Column `width`, rows -1 ..= depth: `depth + 2` samples.
    pub plus_x: Vec<f32>,
    /// Row -1, columns 0 .. width: `width` samples.
    pub minus_z: Vec<f32>,
    /// Row `depth`, columns 0 .. width: `width` samples.
    pub plus_z: Vec<f32>,
}

impl HeightRing {
    /// A ring of `heightmap`'s own edge again on every side: what a tile at
    /// a range's border has beyond it, and what [`Heightmap::compute_normal`]
    /// reads there by clamping.
    pub fn of_edges(heightmap: &Heightmap) -> Self {
        let (w, d) = (heightmap.width as i64, heightmap.depth as i64);
        let at = |c: i64, r: i64| heightmap.get(c.clamp(0, w - 1) as u32, r.clamp(0, d - 1) as u32);
        Self {
            minus_x: (-1..=d).map(|r| at(0, r)).collect(),
            plus_x: (-1..=d).map(|r| at(w - 1, r)).collect(),
            minus_z: (0..w).map(|c| at(c, 0)).collect(),
            plus_z: (0..w).map(|c| at(c, d - 1)).collect(),
        }
    }

    /// Whether it fits a `width` x `depth` heightmap.
    pub fn fits(&self, width: u32, depth: u32) -> bool {
        let (w, d) = (width as usize, depth as usize);
        self.minus_x.len() == d + 2
            && self.plus_x.len() == d + 2
            && self.minus_z.len() == w
            && self.plus_z.len() == w
    }
}

impl Heightmap {
    /// The sample at column `c`, row `r`, either of which may be one step
    /// outside the map (-1, or `width` / `depth`), where `ring` answers.
    /// Further out is held at the ring.
    fn ringed(&self, ring: &HeightRing, c: i64, r: i64) -> f32 {
        let (w, d) = (self.width as i64, self.depth as i64);
        let (c, r) = (c.clamp(-1, w), r.clamp(-1, d));
        if c == -1 {
            ring.minus_x[(r + 1) as usize]
        } else if c == w {
            ring.plus_x[(r + 1) as usize]
        } else if r == -1 {
            ring.minus_z[c as usize]
        } else if r == d {
            ring.plus_z[c as usize]
        } else {
            self.get(c as u32, r as u32)
        }
    }

    /// Bilinear between columns `c`, `c + 1` and rows `r`, `r + 1`, `tx`
    /// and `tz` of the way (each in [0, 1)), as [`sample`](Self::sample)
    /// blends them.
    fn ringed_bilinear(&self, ring: &HeightRing, c: i64, tx: f32, r: i64, tz: f32) -> f32 {
        let h00 = self.ringed(ring, c, r);
        let h10 = self.ringed(ring, c + 1, r);
        let h01 = self.ringed(ring, c, r + 1);
        let h11 = self.ringed(ring, c + 1, r + 1);
        let h0 = h00 * (1.0 - tx) + h10 * tx;
        let h1 = h01 * (1.0 - tx) + h11 * tx;
        h0 * (1.0 - tz) + h1 * tz
    }

    /// The surface normal at (u, v) of a tile with `ring` around it
    /// (#1888): central differences one sample either way, read from the
    /// ring past the edge. The offsets are whole samples from the point, so
    /// two tiles that share an edge read the same samples at the same
    /// weights there and agree to the bit. A one-terrain scene keeps
    /// [`compute_normal`](Self::compute_normal).
    #[allow(clippy::too_many_arguments)]
    pub fn ringed_normal(
        &self,
        ring: &HeightRing,
        u: f32,
        v: f32,
        world_width: f32,
        world_depth: f32,
        height_scale: f32,
    ) -> [f32; 3] {
        let split = |t: f32, n: u32| -> (i64, f32) {
            let f = t.clamp(0.0, 1.0) * (n - 1) as f32;
            let i = f.floor();
            (i as i64, f - i)
        };
        let (c, tx) = split(u, self.width);
        let (r, tz) = split(v, self.depth);
        let at =
            |dc: i64, dr: i64| self.ringed_bilinear(ring, c + dc, tx, r + dr, tz) * height_scale;
        let (h_left, h_right) = (at(-1, 0), at(1, 0));
        let (h_down, h_up) = (at(0, -1), at(0, 1));
        let step_x = world_width / (self.width - 1) as f32;
        let step_z = world_depth / (self.depth - 1) as f32;
        let dx = (h_right - h_left) / (2.0 * step_x);
        let dz = (h_up - h_down) / (2.0 * step_z);
        let len = (dx * dx + 1.0 + dz * dz).sqrt();
        [-dx / len, 1.0 / len, -dz / len]
    }
}

/// A drawn ground's heights on its vertex grid, in the ground's own frame:
/// column 0 at x = 0, the last at x = `width`; row 0 at z = 0, the last at
/// z = `depth`. A terrain's is `flint_terrain::Terrain::height_grid`, the
/// grid physics' heightfield follows (#1219).
#[derive(Debug, Clone, PartialEq)]
pub struct HeightGrid {
    /// Samples along X.
    pub columns: usize,
    /// Samples along Z.
    pub rows: usize,
    /// World heights, row by row: `heights[row * columns + column]`.
    pub heights: Vec<f32>,
    /// The X extent the columns span.
    pub width: f32,
    /// The Z extent the rows span.
    pub depth: f32,
}
