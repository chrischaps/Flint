//! One grass field over a range's tiles (#1923).
//!
//! A range (#1888) is baked whole and cut in tiles, each a terrain of its
//! own; the scene still grows one grass field (ADR 0089). So the field is
//! the whole range's: its heights and splat map laid back together from
//! the tiles', at the range's own samples and texels, over the range's
//! extent from its first corner. The compute then sees one ground, its
//! cell grid runs on over every border, and there is no line to see where
//! two tiles meet: the field is the one the range drawn whole would grow.
//!
//! A tile that isn't in (a streamed range, #1889) leaves its part of the
//! field bare: its splat texels read zero, so nothing grows there. Each
//! tile lays its own samples and the ring of its neighbours' just past
//! its edge, and only the splat texels whose centres lie on it: so beside
//! a tile that isn't in, the grass fades out within half a texel of the
//! edge, over heights that are the range's, and never stands on the
//! missing tile's zero heights. A tile that comes in is written into the
//! field in place ([`RangeField::heights_of`], [`RangeField::splat_of`]);
//! one that goes leaves its part as it was, the range's own data, which a
//! rebake alone changes (and that grows the field again).

use flint_package::bind::GroundTile;

/// The whole range one of its tiles was cut from, as one grass field.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RangeField {
    /// World position of the range's first corner (its first tile's).
    pub corner: [f32; 3],
    /// The range's world extent, x then z.
    pub size: [f32; 2],
    /// World y of a sample of 1.0.
    pub height_scale: f32,
    /// The range's tiles a side.
    pub tiles: u32,
    /// A tile's samples, columns then rows (the border's shared).
    pub tile_samples: [u32; 2],
    /// The range's samples, columns then rows.
    pub samples: [u32; 2],
    /// The range's splat texels a side.
    pub texels: u32,
}

/// Part of the field one tile writes: `width * height` texels at (`x`,
/// `y`), `per` values a texel, row by row.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Patch<T> {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub data: Vec<T>,
}

impl<T: Copy> Patch<T> {
    /// Lay it into `whole`, `columns` texels a row and `per` values each.
    pub fn paste(&self, whole: &mut [T], columns: u32, per: usize) {
        let row = self.width as usize * per;
        for r in 0..self.height as usize {
            let at = ((self.y as usize + r) * columns as usize + self.x as usize) * per;
            whole[at..at + row].copy_from_slice(&self.data[r * row..(r + 1) * row]);
        }
    }

    /// It as the feature writes it into its texture.
    #[cfg(feature = "render")]
    pub fn as_written(&self) -> crate::render::TerrainPatch<'_, T> {
        crate::render::TerrainPatch {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
            data: &self.data,
        }
    }
}

impl RangeField {
    /// The range `tile` was cut from, `None` for a terrain of its own or a
    /// tile with no splat map to lay back.
    pub fn of(tile: &GroundTile) -> Option<Self> {
        let range = tile.range.as_ref()?;
        tile.splat.as_ref()?;
        let [c, r] = range.tile;
        let n = range.tiles;
        let (w, d) = (tile.heightmap.width, tile.heightmap.depth);
        if n == 0 || w < 2 || d < 2 || !range.ring.fits(w, d) {
            return None;
        }
        Some(Self {
            corner: [
                tile.origin[0] - c as f32 * tile.size[0],
                tile.origin[1],
                tile.origin[2] - r as f32 * tile.size[1],
            ],
            size: [tile.size[0] * n as f32, tile.size[1] * n as f32],
            height_scale: tile.height_scale,
            tiles: n,
            tile_samples: [w, d],
            samples: [n * (w - 1) + 1, n * (d - 1) + 1],
            texels: range.splat_texels,
        })
    }

    /// Whether `tile` is a tile of this range: cut from a range of the
    /// same make, its first corner where this one's is (within a
    /// centimetre: each tile's corner is its own origin less its column's
    /// widths).
    pub fn holds(&self, tile: &GroundTile) -> bool {
        Self::of(tile).is_some_and(|other| {
            let near = |a: f32, b: f32| (a - b).abs() <= 0.01;
            other.tiles == self.tiles
                && other.tile_samples == self.tile_samples
                && other.texels == self.texels
                && other.height_scale == self.height_scale
                && near(other.size[0], self.size[0])
                && near(other.size[1], self.size[1])
                && (0..3).all(|k| near(other.corner[k], self.corner[k]))
        })
    }

    /// The field with no tile laid in: heights 0, every splat texel 0.
    pub fn blank(&self) -> (Vec<f32>, Vec<u8>) {
        let [sw, sd] = self.samples;
        let t = self.texels as usize;
        (vec![0.0; sw as usize * sd as usize], vec![0; t * t * 4])
    }

    /// `tile`'s heights in the field: its own samples, and its ring (its
    /// neighbours' samples just past each edge) where that lies inside the
    /// range.
    pub fn heights_of(&self, tile: &GroundTile) -> Patch<f32> {
        let range = tile.range.as_ref().expect("a range's tile");
        let ring = &range.ring;
        let hm = &tile.heightmap;
        let (w, d) = (hm.width as i64, hm.depth as i64);
        let (x0, z0) = (
            range.tile[0] as i64 * (w - 1),
            range.tile[1] as i64 * (d - 1),
        );
        let (last_x, last_z) = (self.samples[0] as i64 - 1, self.samples[1] as i64 - 1);
        let (from_x, to_x) = ((x0 - 1).max(0), (x0 + w).min(last_x));
        let (from_z, to_z) = ((z0 - 1).max(0), (z0 + d).min(last_z));
        let mut data = Vec::with_capacity(((to_x - from_x + 1) * (to_z - from_z + 1)) as usize);
        for z in from_z..=to_z {
            for x in from_x..=to_x {
                let (c, r) = (x - x0, z - z0);
                data.push(if c < 0 {
                    ring.minus_x[(r + 1) as usize]
                } else if c >= w {
                    ring.plus_x[(r + 1) as usize]
                } else if r < 0 {
                    ring.minus_z[c as usize]
                } else if r >= d {
                    ring.plus_z[c as usize]
                } else {
                    hm.get(c as u32, r as u32)
                });
            }
        }
        Patch {
            x: from_x as u32,
            y: from_z as u32,
            width: (to_x - from_x + 1) as u32,
            height: (to_z - from_z + 1) as u32,
            data,
        }
    }

    /// `tile`'s splat texels in the field: the range's texels whose centres
    /// lie on it, read from its window. `None` with no splat map.
    pub fn splat_of(&self, tile: &GroundTile) -> Option<Patch<u8>> {
        let range = tile.range.as_ref()?;
        let splat = tile.splat.as_ref()?;
        let texels = self.texels as f64;
        // Texel k's centre is (k + 0.5) / texels of the range: the first and
        // last of tile i's on [i / tiles, (i + 1) / tiles]
        let axis = |i: u32, from: u32, window: u32| -> (u32, u32) {
            let tiles = self.tiles as f64;
            let lo = (i as f64 / tiles * texels - 0.5).ceil().max(0.0) as u32;
            let hi = ((i + 1) as f64 / tiles * texels - 0.5)
                .floor()
                .min(texels - 1.0) as u32;
            // Within the window cut for it (it reaches past both ends)
            (lo.max(from), hi.min(from + window - 1))
        };
        let (x_lo, x_hi) = axis(range.tile[0], range.splat_from[0], splat.width);
        let (z_lo, z_hi) = axis(range.tile[1], range.splat_from[1], splat.height);
        if x_hi < x_lo || z_hi < z_lo {
            return None;
        }
        let (width, height) = (x_hi - x_lo + 1, z_hi - z_lo + 1);
        let mut data = Vec::with_capacity(width as usize * height as usize * 4);
        for z in z_lo..=z_hi {
            let row = (z - range.splat_from[1]) as usize * splat.width as usize;
            let a = (row + (x_lo - range.splat_from[0]) as usize) * 4;
            data.extend_from_slice(&splat.rgba[a..a + width as usize * 4]);
        }
        Some(Patch {
            x: x_lo,
            y: z_lo,
            width,
            height,
            data,
        })
    }

    /// The field over `tiles`: each this range's tile's heights, and its
    /// splat where `grows` says it grows; the rest bare.
    pub fn stitch<'a>(
        &self,
        tiles: impl IntoIterator<Item = (&'a GroundTile, bool)>,
    ) -> (Vec<f32>, Vec<u8>) {
        let (mut heights, mut splat) = self.blank();
        for (tile, grows) in tiles {
            if !self.holds(tile) {
                continue;
            }
            self.heights_of(tile)
                .paste(&mut heights, self.samples[0], 1);
            if grows {
                if let Some(patch) = self.splat_of(tile) {
                    patch.paste(&mut splat, self.texels, 4);
                }
            }
        }
        (heights, splat)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_package::bind::SplatWeights;
    use flint_terrain::tile::cut;
    use flint_terrain::{HeightGrid, TerrainMaps};

    /// A range `res` a side whose every sample and texel is its own.
    fn range(res: u32) -> TerrainMaps {
        let heights = (0..res * res)
            .map(|i| i as f32 / (res * res) as f32)
            .collect();
        let splat = (0..res * res)
            .flat_map(|i| [(i % res) as u8, (i / res) as u8, (i % 7) as u8, 255])
            .collect();
        TerrainMaps {
            heights,
            splat,
            resolution: res,
            uncovered: 0,
            seed: 1,
        }
    }

    /// Tile `tile` of `maps` cut `tiles` a side, as the terrain's bind
    /// makes its ground tile: `size` metres a side, the range's corner at
    /// `corner`.
    fn tile_of(maps: &TerrainMaps, tiles: u32, tile: [u32; 2], size: f32) -> GroundTile {
        let corner = [-100.0, 5.0, 40.0];
        let (heightmap, splat, range) = cut(maps, &|i| maps.heights[i], tiles, tile).unwrap();
        let (w, d) = (heightmap.width as usize, heightmap.depth as usize);
        GroundTile {
            entity: flint_core::EntityId::from_raw(tile[0] as u64 * 10 + tile[1] as u64 + 1),
            name: format!("tile_{}_{}", tile[0], tile[1]),
            grid: HeightGrid {
                columns: w,
                rows: d,
                heights: vec![0.0; w * d],
                width: size,
                depth: size,
            },
            origin: [
                corner[0] + tile[0] as f32 * size,
                corner[1],
                corner[2] + tile[1] as f32 * size,
            ],
            heightmap,
            size: [size, size],
            height_scale: 30.0,
            chunks: 1,
            splat: Some(SplatWeights::new(splat.width, splat.height, splat.rgba).unwrap()),
            range: Some(range),
        }
    }

    fn all(maps: &TerrainMaps, tiles: u32) -> Vec<GroundTile> {
        (0..tiles)
            .flat_map(|r| (0..tiles).map(move |c| [c, r]))
            .map(|t| tile_of(maps, tiles, t, 64.0))
            .collect()
    }

    /// The done-when's 2 x 2 range, and a 3 x 3: the tiles laid back
    /// together are the range itself, every sample and every texel, so the
    /// grass grows on each tile as on the range drawn whole, with no line
    /// where they meet.
    #[test]
    fn a_ranges_tiles_laid_back_together_are_the_range() {
        for (res, tiles) in [(9, 2), (17, 2), (13, 3), (33, 4)] {
            let maps = range(res);
            let tiles_of = all(&maps, tiles);
            let field = RangeField::of(&tiles_of[0]).unwrap();
            assert_eq!(field.samples, [res, res]);
            assert_eq!(field.texels, res);
            assert_eq!(field.corner, [-100.0, 5.0, 40.0]);
            assert_eq!(field.size, [64.0 * tiles as f32; 2]);
            assert!(tiles_of.iter().all(|t| field.holds(t)));
            let (heights, splat) = field.stitch(tiles_of.iter().map(|t| (t, true)));
            assert_eq!(heights, maps.heights, "{res} cut {tiles}");
            assert_eq!(splat, maps.splat, "{res} cut {tiles}");
        }
    }

    /// The order the tiles come in (a streamed range's) doesn't matter.
    #[test]
    fn the_field_is_the_same_whatever_order_the_tiles_come_in() {
        let maps = range(17);
        let mut tiles = all(&maps, 2);
        let field = RangeField::of(&tiles[3]).unwrap();
        tiles.reverse();
        let (heights, splat) = field.stitch(tiles.iter().map(|t| (t, true)));
        assert_eq!((heights, splat), (maps.heights.clone(), maps.splat.clone()));
    }

    /// A tile not in, or one that grows no grass, leaves its texels bare
    /// past the half texel round its neighbours' edge, and a missing
    /// tile's heights are its neighbours' ring alone.
    #[test]
    fn a_tile_that_isnt_in_grows_nothing_past_its_neighbours_edge() {
        let res = 17;
        let maps = range(res);
        let tiles = all(&maps, 2);
        let field = RangeField::of(&tiles[0]).unwrap();
        // [1, 1] is out; [0, 1] is in but grows none
        let (heights, splat) = field.stitch(
            tiles[..3]
                .iter()
                .map(|t| (t, t.range.as_ref().unwrap().tile != [0, 1])),
        );
        let half = res as f64 / 2.0;
        for z in 0..res {
            for x in 0..res {
                let centre = |k: u32| k as f64 + 0.5;
                let on = |k: u32, upper: bool| {
                    if upper {
                        centre(k) >= half
                    } else {
                        centre(k) <= half
                    }
                };
                // Texels on [0, 0] or [1, 0] are the range's; the rest bare
                let grows = on(z, false) && (on(x, false) || on(x, true));
                let at = (z * res + x) as usize * 4;
                let want: &[u8] = if grows {
                    &maps.splat[at..at + 4]
                } else {
                    &[0; 4]
                };
                assert_eq!(&splat[at..at + 4], want, "texel ({x}, {z})");
            }
        }
        // Samples of [0, 0], [1, 0] and [0, 1], and one sample past them
        // into [1, 1] (their rings), are the range's; the rest 0
        let n = (res - 1) / 2;
        for z in 0..res {
            for x in 0..res {
                let laid = z <= n + 1 || x <= n + 1;
                let at = (z * res + x) as usize;
                let want = if laid { maps.heights[at] } else { 0.0 };
                assert_eq!(heights[at], want, "sample ({x}, {z})");
            }
        }
    }

    /// One tile written into the field it arrives in is what stitching it
    /// in from the start makes.
    #[test]
    fn a_tile_written_in_on_arrival_is_the_tile_stitched_in() {
        let maps = range(13);
        let tiles = all(&maps, 3);
        let field = RangeField::of(&tiles[4]).unwrap();
        let (mut heights, mut splat) = field.stitch(tiles[..4].iter().map(|t| (t, true)));
        for tile in &tiles[4..] {
            field
                .heights_of(tile)
                .paste(&mut heights, field.samples[0], 1);
            field
                .splat_of(tile)
                .unwrap()
                .paste(&mut splat, field.texels, 4);
        }
        assert_eq!((heights, splat), (maps.heights.clone(), maps.splat.clone()));
    }

    /// Another range's tile, or a terrain of its own, isn't this field's.
    #[test]
    fn only_the_ranges_own_tiles_are_held() {
        let maps = range(17);
        let tiles = all(&maps, 2);
        let field = RangeField::of(&tiles[0]).unwrap();
        let mut moved = tiles[1].clone();
        moved.origin[0] += 64.0 * 2.0;
        assert!(!field.holds(&moved));
        let mut lone = tiles[1].clone();
        lone.range = None;
        assert!(!field.holds(&lone));
        assert!(RangeField::of(&lone).is_none());
        let other = all(&range(9), 2);
        assert!(!field.holds(&other[0]));
    }
}
