//! A range cut in tiles (#1888): several terrains made from one recipe,
//! laid side by side, that meet without a seam.
//!
//! A recipe whose `[geometry]` says `tiles = n` is a range: it is baked
//! whole, `width` by `depth` at `resolution`, as a recipe of one terrain is
//! (one bake, through the cache), so its falloffs, its erosion and its
//! splat rules see the whole range and agree across every border. Each
//! `terrain` that names the recipe and its place in it (`tile = [column,
//! row]`) is then the range's `n x n`-th part, cut from the bake:
//!
//! - **Heights**: `(resolution - 1) / n + 1` samples a side, the edge's
//!   samples shared with the neighbour, so two tiles stand at the same
//!   height along their border and their colliders meet.
//! - **Normals**: a ring of the neighbours' samples just past the edge
//!   ([`HeightRing`]), which the chunks' normals and the ground's read
//!   (`Heightmap::ringed_normal`), so both tiles shade the border as the
//!   whole range would.
//! - **Splat**: the window of the range's splat map the tile reads, with a
//!   texel or two of its neighbours' beyond its edge, and the tile's uvs
//!   mapped into it ([`RangeTile::splat_window`]), so the bilinear blend
//!   runs on over the border.
//! - **Place**: a tile stands where its entity's transform puts the range's
//!   first corner, plus its column's widths and its row's depths
//!   ([`MadeTile::offset`]): every tile of a range names the same transform.

use crate::bake::TerrainMaps;
use crate::Heightmap;
use flint_geometry::ground::{RangeTile, SplatWeights};
use flint_geometry::heightmap::HeightRing;

/// A tile cut from its range: its place there, and where it stands from the
/// range's corner.
#[derive(Debug, Clone)]
pub struct MadeTile {
    pub range: RangeTile,
    /// World x and z from the range's first corner (the entity's transform)
    /// to the tile's.
    pub offset: [f32; 2],
}

/// What a `terrain` component's `tile` says: `None` when it names none,
/// `Err` when it isn't two whole numbers from 0.
pub fn tile_key(view: &flint_ecs::ComponentView<'_>) -> Option<Result<[u32; 2], String>> {
    let raw = view.raw("tile")?;
    let bad = || format!("`tile` is [column, row], two whole numbers from 0, not {raw}");
    let Some([c, r]) = raw
        .as_array()
        .and_then(|a| <&[toml::Value; 2]>::try_from(a.as_slice()).ok())
    else {
        return Some(Err(bad()));
    };
    let whole = |v: &toml::Value| v.as_integer().and_then(|i| u32::try_from(i).ok());
    Some(match (whole(c), whole(r)) {
        (Some(c), Some(r)) => Ok([c, r]),
        _ => Err(bad()),
    })
}

/// The samples a side of each tile of a range `resolution` samples a side
/// cut `tiles` x `tiles`, or why it can't be cut so.
pub fn tile_samples(resolution: u32, tiles: u32) -> Result<u32, String> {
    if tiles < 2 {
        return Err("its recipe is one terrain: give its [geometry] `tiles`".into());
    }
    let quads = resolution.saturating_sub(1);
    if !quads.is_multiple_of(tiles) || quads / tiles < 1 {
        return Err(format!(
            "a range of {resolution} samples can't be cut in {tiles} tiles sharing their edges: \
             `resolution - 1` ({quads}) must divide by `tiles`, as 2049 does by 2, 4 and 8"
        ));
    }
    Ok(quads / tiles + 1)
}

/// Tile `tile` of `maps` (the range's bake, `height(i)` its sample `i` as
/// the terrain reads it: PNG-quantized) cut `tiles` x `tiles`: its
/// heights, its window of the splat map, and its place in the range. `Err`
/// when the range can't be cut so, or the tile is outside it. Only the
/// tile's samples and its ring are read (#1889).
pub fn cut(
    maps: &TerrainMaps,
    height: &dyn Fn(usize) -> f32,
    tiles: u32,
    tile: [u32; 2],
) -> Result<(Heightmap, SplatWeights, RangeTile), String> {
    let range = maps.resolution;
    let n = tile_samples(range, tiles)?;
    if tile[0] >= tiles || tile[1] >= tiles {
        return Err(format!(
            "tile [{}, {}] is outside its range of {tiles} x {tiles} (columns and rows from 0 to {})",
            tile[0],
            tile[1],
            tiles - 1
        ));
    }
    let (c0, r0) = (tile[0] * (n - 1), tile[1] * (n - 1));
    // A sample of the range, held at its border: past it, the range's own
    // edge again, which is what a terrain of its own reads there
    let at = |c: i64, r: i64| {
        let last = range as i64 - 1;
        height((r.clamp(0, last) * range as i64 + c.clamp(0, last)) as usize)
    };
    let (c0, r0, n) = (c0 as i64, r0 as i64, n as i64);
    let mut own = Vec::with_capacity((n * n) as usize);
    for r in 0..n {
        for c in 0..n {
            own.push(at(c0 + c, r0 + r));
        }
    }
    let ring = HeightRing {
        minus_x: (-1..=n).map(|r| at(c0 - 1, r0 + r)).collect(),
        plus_x: (-1..=n).map(|r| at(c0 + n, r0 + r)).collect(),
        minus_z: (0..n).map(|c| at(c0 + c, r0 - 1)).collect(),
        plus_z: (0..n).map(|c| at(c0 + c, r0 + n)).collect(),
    };
    let (splat, splat_window, splat_from) = splat_cut(maps, tiles, tile);
    Ok((
        Heightmap::from_raw(own, n as u32, n as u32),
        splat,
        RangeTile {
            tile,
            tiles,
            ring,
            splat_window,
            splat_texels: maps.resolution,
            splat_from,
        },
    ))
}

/// The texels of the range's splat map (`maps.resolution` a side, texel `k`
/// centred at `(k + 0.5) / resolution` of the range) a tile's bilinear reads
/// reach, one more either side, and the window that maps the tile's (u, v)
/// into them: the tile reads the same texels at the same place as the range
/// would, so the blend is one across the border. Last, the range's texel
/// the window's first is (#1923).
fn splat_cut(maps: &TerrainMaps, tiles: u32, tile: [u32; 2]) -> (SplatWeights, [f32; 4], [u32; 2]) {
    let size = maps.resolution as i64;
    let texels = maps.resolution as f64;
    // The texels along one axis from the tile's start to its end, and the
    // window's scale and offset there
    let axis = |i: u32| -> (i64, i64, f32, f32) {
        let from = i as f64 / tiles as f64 * texels - 0.5;
        let to = (i + 1) as f64 / tiles as f64 * texels - 0.5;
        let k0 = (from.floor() as i64 - 1).max(0);
        let k1 = (to.floor() as i64 + 3).min(size);
        let span = (k1 - k0) as f64;
        // tile u -> range texel coordinate U * texels -> the cut's u
        let scale = texels / tiles as f64 / span;
        let offset = (i as f64 / tiles as f64 * texels - k0 as f64) / span;
        (k0, k1, scale as f32, offset as f32)
    };
    let (x0, x1, su, ou) = axis(tile[0]);
    let (z0, z1, sv, ov) = axis(tile[1]);
    let (w, h) = ((x1 - x0) as u32, (z1 - z0) as u32);
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for z in z0..z1 {
        let row = (z * size) as usize * 4;
        rgba.extend_from_slice(&maps.splat[row + x0 as usize * 4..row + x1 as usize * 4]);
    }
    let splat = SplatWeights::new(w, h, rgba).expect("a window of whole texels");
    (splat, [su, ou, sv, ov], [x0 as u32, z0 as u32])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A range of `res` samples a side whose heights and splat say where
    /// each texel is, so a cut can be read back.
    fn range(res: u32) -> TerrainMaps {
        let heights = (0..res * res)
            .map(|i| ((i % res) * 1000 + i / res) as f32)
            .collect();
        let splat = (0..res * res)
            .flat_map(|i| [(i % res) as u8, (i / res) as u8, 0, 255])
            .collect();
        TerrainMaps {
            heights,
            splat,
            resolution: res,
            uncovered: 0,
            seed: 1,
        }
    }

    #[test]
    fn neighbours_share_their_edge_and_ring_each_other() {
        let maps = range(9);
        let cut_at = |t| cut(&maps, &|i| maps.heights[i], 2, t).unwrap();
        let (a, _, ra) = cut_at([0, 0]);
        let (b, _, rb) = cut_at([1, 0]);
        let (above, _, _) = cut_at([0, 1]);
        assert_eq!((a.width, a.depth), (5, 5));
        for r in 0..5 {
            // The shared column, and each one's ring the other's next one in
            assert_eq!(a.get(4, r), b.get(0, r));
            assert_eq!(ra.ring.plus_x[r as usize + 1], b.get(1, r));
            assert_eq!(rb.ring.minus_x[r as usize + 1], a.get(3, r));
        }
        for c in 0..5 {
            assert_eq!(a.get(c, 4), above.get(c, 0));
            assert_eq!(ra.ring.plus_z[c as usize], above.get(c, 1));
        }
        // Past the range's border the ring is the edge again
        assert_eq!(ra.ring.minus_x[2], a.get(0, 1));
        assert_eq!(ra.ring.minus_z[3], a.get(3, 0));
        assert!(ra.ring.fits(5, 5));
        assert_eq!(ra.neighbours(), 0b1010);
        assert_eq!(rb.neighbours(), 0b0110);
    }

    #[test]
    fn a_tiles_splat_window_reads_the_ranges_texel_at_the_same_place() {
        let maps = range(17);
        let whole = SplatWeights::new(17, 17, maps.splat.clone()).unwrap();
        for tile in [[0, 0], [1, 0], [0, 1], [1, 1]] {
            let (_, splat, range) = cut(&maps, &|i| maps.heights[i], 2, tile).unwrap();
            for step in 0..=32 {
                let (u, v) = (step as f32 / 32.0, (32 - step) as f32 / 32.0);
                let (wu, wv) = range.splat_uv(u, v);
                let (ru, rv) = ((tile[0] as f32 + u) / 2.0, (tile[1] as f32 + v) / 2.0);
                let (got, want) = (splat.sample(wu, wv), whole.sample(ru, rv));
                for k in 0..4 {
                    assert!(
                        (got[k] - want[k]).abs() < 1e-4,
                        "{tile:?} at {u},{v}: {got:?} {want:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_range_that_cant_share_its_edges_is_said() {
        let maps = range(10);
        assert!(cut(&maps, &|i| maps.heights[i], 2, [0, 0])
            .unwrap_err()
            .contains("divide"));
        let maps = range(9);
        assert!(cut(&maps, &|i| maps.heights[i], 2, [2, 0])
            .unwrap_err()
            .contains("outside"));
        assert!(cut(&maps, &|i| maps.heights[i], 1, [0, 0])
            .unwrap_err()
            .contains("tiles"));
    }

    /// A range recipe of 4 x 4 x 2 x 2 tiles' worth: 65 samples, cut 2 x 2
    /// into 33-sample tiles of 4 chunks a side, ridged and eroded, with a
    /// scatter rule; and a world of its four tiles (and of it whole, when
    /// `whole`), all at one corner.
    fn range_world(
        whole: bool,
    ) -> (
        std::path::PathBuf,
        flint_core::project::Project,
        flint_ecs::FlintWorld,
        Vec<flint_core::EntityId>,
    ) {
        use flint_core::components as comp;
        // A folder a call: tests run side by side, and each removes its own
        static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("flint-terrain-range-{}-{call}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("range.terrain.toml"),
            "[meta]\nname = \"range\"\n[seed]\nvalue = 1888\n\
             [geometry]\nwidth = 256.0\ndepth = 256.0\nheight_scale = 60.0\nresolution = 65\n\
             chunk_resolution = 8\ntiles = 2\n\
             [[height_layers]]\nop = \"noise\"\nnoise_type = \"ridged\"\noctaves = 4\nfrequency = 3.0\n\
             [[height_layers]]\nop = \"erosion\"\nkind = \"hydraulic\"\nrainfall = 0.5\n\
             [[splat_rules]]\nlayer = 0\nheight_max = 0.6\n\
             [[splat_rules]]\nlayer = 2\nheight_min = 0.4\nslope_min = 0.5\n\
             [[scatter]]\nname = \"pines\"\nmodel = \"pine\"\ndensity = 0.05\nspacing = 3.0\n",
        )
        .unwrap();
        let project = flint_core::project::Project::for_scene(&dir.join("range.scene.toml"));
        let mut world = flint_ecs::FlintWorld::new();
        let mut ids = Vec::new();
        let mut terrain = |world: &mut flint_ecs::FlintWorld, name: &str, tile: &str| {
            let id = world.spawn(name).unwrap();
            let t: toml::Value =
                toml::from_str(&format!("spec = \"range.terrain.toml\"\n{tile}")).unwrap();
            world
                .set_component(id, crate::components::TERRAIN, t)
                .unwrap();
            let p: toml::Value = toml::from_str("position = [-128.0, 5.0, -128.0]").unwrap();
            world.set_component(id, comp::TRANSFORM, p).unwrap();
            ids.push(id);
        };
        for (name, tile) in [
            ("sw", "[0, 0]"),
            ("se", "[1, 0]"),
            ("nw", "[0, 1]"),
            ("ne", "[1, 1]"),
        ] {
            terrain(&mut world, name, &format!("tile = {tile}"));
        }
        if whole {
            terrain(&mut world, "whole", "");
        }
        (dir, project, world, ids)
    }

    fn made(
        world: &flint_ecs::FlintWorld,
        id: flint_core::EntityId,
        project: &flint_core::project::Project,
        dir: &std::path::Path,
    ) -> crate::source::MadeTerrain {
        let view = world.view(id, crate::components::TERRAIN);
        crate::source::make_terrain(&view, project, dir).unwrap()
    }

    /// The done-when's heart: where two tiles meet, their chunks' edge
    /// vertices are the same vertex, to the bit (position, normal) and
    /// their splat uvs read the range's map at the same place; and the
    /// ground answers for whichever tile a point is on, as the range whole
    /// does.
    #[test]
    fn neighbouring_tiles_draw_one_edge_and_the_ground_is_the_whole_ranges() {
        use crate::Terrain;
        let (dir, project, world, ids) = range_world(true);
        let made: Vec<_> = ids
            .iter()
            .map(|&id| made(&world, id, &project, &dir))
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        let tiles: Vec<_> = made[..4]
            .iter()
            .map(|m| {
                let t = m.tile.as_ref().expect("a tile");
                let terrain =
                    Terrain::generate_tile(&m.heightmap, &m.config, Some(t.range.clone()));
                (terrain, t.offset, m)
            })
            .collect();
        assert_eq!((made[0].heightmap.width, made[0].config.width), (33, 128.0));
        assert_eq!(tiles[1].1, [128.0, 0.0]);

        // Every chunk vertex of one tile at a world point another tile has
        // a vertex at is that vertex again
        let mut at: std::collections::HashMap<(i64, i64), ([f32; 3], [f32; 3])> =
            Default::default();
        let mut shared = 0;
        for (terrain, offset, _) in &tiles {
            for chunk in &terrain.chunks {
                for (p, n) in chunk.positions.iter().zip(&chunk.normals) {
                    let key = (
                        (p[0] + offset[0]) as i64 * 1000,
                        (p[2] + offset[1]) as i64 * 1000,
                    );
                    let world = [p[0] + offset[0], p[1], p[2] + offset[1]];
                    match at.get(&key) {
                        Some((q, m)) => {
                            assert_eq!((*q, *m), (world, *n), "at {key:?}");
                            shared += 1;
                        }
                        None => {
                            at.insert(key, (world, *n));
                        }
                    }
                }
            }
        }
        // The chunks' own shared edges, and the tiles': 2 borders of 33
        // vertices, the corner on four tiles
        assert!(shared > 2 * 33, "{shared}");

        // The ground: one surface across the borders, the whole range's
        let ground = flint_geometry::ground::SceneGround::new(tiles.iter().zip(&ids).map(
            |((terrain, offset, m), &id)| {
                let splat = m.splat.weights(&project, &dir).unwrap();
                terrain.ground(
                    id,
                    "tile",
                    &m.config,
                    [-128.0 + offset[0], 5.0, -128.0 + offset[1]],
                    splat,
                )
            },
        ))
        .unwrap();
        let whole = &made[4];
        let one = Terrain::generate(&whole.heightmap, &whole.config).ground(
            ids[4],
            "whole",
            &whole.config,
            [-128.0, 5.0, -128.0],
            whole.splat.weights(&project, &dir).unwrap(),
        );
        for i in 0..=64 {
            for (x, z) in [
                (-128.0 + i as f32 * 4.0, 0.0),
                (0.0, -128.0 + i as f32 * 4.0),
                (-128.0 + i as f32 * 4.0 + 1.3, -50.7 + i as f32 * 1.7),
            ] {
                let (a, b) = (ground.at(x, z), one.at(x, z));
                assert!(
                    (a.height - b.height).abs() < 1e-3,
                    "({x}, {z}): {a:?} {b:?}"
                );
                for k in 0..3 {
                    assert!(
                        (a.normal[k] - b.normal[k]).abs() < 0.02,
                        "({x}, {z}): {a:?} {b:?}"
                    );
                }
                for k in 0..4 {
                    assert!(
                        (a.weights[k] - b.weights[k]).abs() < 1e-3,
                        "({x}, {z}): {a:?} {b:?}"
                    );
                }
            }
        }
        // Either side of a border, the two tiles' answers meet
        for i in 1..64 {
            let z = -128.0 + i as f32 * 4.0 + 0.5;
            let (w, e) = (&ground.tiles[0], &ground.tiles[1]);
            let (w, e) = if z < 0.0 {
                (w, e)
            } else {
                (&ground.tiles[2], &ground.tiles[3])
            };
            assert_eq!(w.height(0.0, z), e.height(0.0, z), "z {z}");
            assert_eq!(w.normal(0.0, z), e.normal(0.0, z), "z {z}");
        }
    }

    /// #2287: on a 2 x 2 range with only its first tile in, a point on each
    /// tile that is out reads that tile's stand-in: within what the coarse
    /// level leaves out of the tile's own ground (the most at any of the
    /// tile's vertices bounds it everywhere, both surfaces being bilinear
    /// over the tile's cells), with near the tile's own weights. Until #2287
    /// it read the tile in's nearest edge.
    #[test]
    fn a_point_on_a_tile_that_is_out_reads_its_stand_in() {
        use crate::Terrain;
        use flint_geometry::ground::{GroundTile, SceneGround};
        let (dir, project, world, ids) = range_world(false);
        let made: Vec<_> = ids
            .iter()
            .map(|&id| made(&world, id, &project, &dir))
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        let corner = |i: usize| {
            let o = made[i].tile.as_ref().unwrap().offset;
            [-128.0 + o[0], 5.0, -128.0 + o[1]]
        };
        let splat = |i: usize| made[i].splat.weights(&project, &dir).unwrap();
        let tiles: Vec<GroundTile> = (0..4)
            .map(|i| {
                let m = &made[i];
                let range = m.tile.as_ref().map(|t| t.range.clone());
                Terrain::generate_tile(&m.heightmap, &m.config, range).ground(
                    ids[i],
                    "tile",
                    &m.config,
                    corner(i),
                    splat(i),
                )
            })
            .collect();
        let stand_ins = (0..4).map(|i| {
            let m = &made[i];
            crate::stand_in::ground(
                &m.heightmap,
                &m.config,
                m.tile.as_ref().map(|t| &t.range),
                ids[i],
                "tile",
                corner(i),
                splat(i),
            )
        });
        let ground = SceneGround::one(tiles[0].clone()).with_stand_ins(stand_ins);
        let before = SceneGround::one(tiles[0].clone());

        // Each tile's coarse error: the most its stand-in parts from one
        // of its own vertices
        let error: Vec<f32> = (0..4)
            .map(|k| {
                let (t, s) = (&tiles[k], &ground.stand_ins[k]);
                let g = &t.grid;
                let mut most = 0f32;
                for r in 0..g.rows {
                    for c in 0..g.columns {
                        let x = t.origin[0] + c as f32 * g.width / (g.columns - 1) as f32;
                        let z = t.origin[2] + r as f32 * g.depth / (g.rows - 1) as f32;
                        most = most.max((s.height(x, z) - t.height(x, z)).abs());
                    }
                }
                most
            })
            .collect();

        let (mut sum, mut sum_before, mut n) = (0f32, 0f32, 0);
        let (mut agree, mut agree_before) = (0u32, 0u32);
        for i in 0..64 {
            for j in 0..64 {
                let (x, z) = (-128.0 + i as f32 * 4.0 + 1.3, -128.0 + j as f32 * 4.0 + 1.7);
                let k = tiles.iter().position(|t| t.distance(x, z) <= 0.0).unwrap();
                let (truth, read) = (tiles[k].at(x, z), ground.at(x, z));
                if k == 0 {
                    assert_eq!(read, truth, "({x}, {z}) on the tile in");
                    assert!(!ground.stands_in(x, z));
                    continue;
                }
                assert!(ground.stands_in(x, z), "({x}, {z})");
                let off = (read.height - truth.height).abs();
                assert!(
                    off <= error[k] + 1e-3,
                    "({x}, {z}) on tile {k}: {off} m off, its stand-in {} at most",
                    error[k]
                );
                // The surface's kind, against the tile's
                agree += (read.layer() == truth.layer()) as u32;
                agree_before += (before.at(x, z).layer() == truth.layer()) as u32;
                assert!(read.normal[1] > 0.3, "({x}, {z}): {read:?}");
                sum += off;
                sum_before += (before.height(x, z) - truth.height).abs();
                n += 1;
            }
        }
        // On this 60 m ridged, eroded relief of 128 m tiles a ridge parts
        // up to 19 m from its 32 m stand-in cells; on the mean (measured
        // 2026-12-12) 3.1 m off, where the nearest edge read 10.7
        let (mean, mean_before) = (sum / n as f32, sum_before / n as f32);
        assert!(
            mean_before > 3.0 * mean,
            "stand-ins {mean} m, nearest edge {mean_before} m"
        );
        // Its weights are the tile's averaged over 4 x 4 texels: on this
        // speckled map (slope rules on eroded ridges at 4 m) they part by
        // 0.33 a point summed over the four layers, but the surface's kind
        // is the tile's at 86% of the points (measured 2026-12-12), where
        // the nearest edge's was right at 63%
        let (agree, agree_before) = (agree as f32 / n as f32, agree_before as f32 / n as f32);
        assert!(
            agree > 0.8 && agree > agree_before + 0.1,
            "the layer agrees at {agree} of the points, the edge's at {agree_before}"
        );
    }

    /// A tile's scatter keeps to its own area: the four tiles' trees are the
    /// range's, each on one tile, none twice.
    #[test]
    fn the_tiles_trees_are_the_ranges_each_on_one_tile() {
        let (dir, project, mut world, ids) = range_world(true);
        let made: Vec<_> = ids
            .iter()
            .map(|&id| made(&world, id, &project, &dir))
            .collect();
        let mut spawned = Vec::new();
        for (i, (id, m)) in ids.iter().zip(&made).take(4).enumerate() {
            let name = format!("t{i}");
            let ids = crate::scatter::scatter_made(&mut world, *id, &name, m, &dir, None)
                .expect("the rule places")
                .spawned
                .ids;
            for tree in ids {
                let p = world
                    .view(tree, flint_core::components::TRANSFORM)
                    .vec3("position", [0.0; 3]);
                let offset = m.tile.as_ref().unwrap().offset;
                // On its own tile, in the range's frame
                assert!(
                    (offset[0]..=offset[0] + 128.0).contains(&p[0])
                        && (offset[1]..=offset[1] + 128.0).contains(&p[2]),
                    "{p:?} off tile {i}"
                );
                let cell = world
                    .get_name(tree)
                    .unwrap()
                    .split("__")
                    .nth(1)
                    .unwrap()
                    .to_string();
                spawned.push((cell, p));
            }
        }
        let whole = crate::scatter::place(
            &made[4].recipe.as_ref().unwrap().source.spec,
            &crate::scatter::Tested::bake(&made[4].recipe.as_ref().unwrap().maps),
            &made[4].heightmap,
            &made[4].config,
            made[4].recipe.as_ref().unwrap().seed,
        );
        let _ = std::fs::remove_dir_all(&dir);
        let mut cells: Vec<_> = spawned.iter().map(|(c, _)| c.clone()).collect();
        cells.sort();
        let count = cells.len();
        cells.dedup();
        assert_eq!(cells.len(), count, "a tree on two tiles");
        assert!(count > 20, "{count}");
        let mut range: Vec<_> = whole.placements.iter().map(|p| p.name.clone()).collect();
        range.sort();
        assert_eq!(cells, range);
    }

    /// The range placed once and shared out (#1893: the far trees of every
    /// tile not in, at the bind; #2143: every tile's `placed`, kept a bake)
    /// is the range placed afresh and cut, to the tree.
    #[test]
    fn each_tiles_share_of_the_range_placed_once_is_its_own() {
        let (dir, project, world, ids) = range_world(false);
        let made: Vec<_> = ids
            .iter()
            .map(|&id| made(&world, id, &project, &dir))
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        let afresh = placed_afresh(&made[0]);
        let all = crate::scatter::range_placed(&made[0]).expect("a range with a rule");
        assert_eq!(all, afresh);
        let mut total = 0;
        for m in &made {
            let own = crate::scatter::placed(m, None).unwrap();
            assert_eq!(
                own.placements,
                crate::scatter::share_of(&afresh, m).placements
            );
            assert_eq!(own, crate::scatter::share_of(&all, m));
            total += own.placements.len();
        }
        assert_eq!(total, all.placements.len());
        assert!(total > 20, "{total}");
    }

    /// The whole range tile `m` is cut from, placed with nothing kept.
    fn placed_afresh(m: &crate::source::MadeTerrain) -> crate::scatter::Scattered {
        let recipe = m.recipe.as_ref().unwrap();
        let tile = m.tile.as_ref().unwrap();
        crate::scatter::place_range(&recipe.source.spec, recipe, m, tile)
    }

    /// A streamed tile's trees (#2143) are its share of the range placed
    /// afresh, to the placement, whichever tile of the range comes in
    /// first: the worker hands each its share of one placing.
    #[test]
    fn a_streamed_tiles_trees_are_its_share_of_the_range_placed_afresh() {
        use crate::stream::{TileOrder, TileWork};
        let (dir, project, world, ids) = range_world(false);
        let afresh = placed_afresh(&made(&world, ids[0], &project, &dir));
        let mut total = 0;
        // The last tile first: no tile's placing is another's
        for (i, &id) in ids.iter().enumerate().rev() {
            let order = TileOrder {
                entity: id,
                name: format!("tile{i}"),
                component: world
                    .get_component(id, crate::components::TERRAIN)
                    .unwrap()
                    .clone(),
                position: [-128.0, 5.0, -128.0],
                project: project.clone(),
                scene_dir: dir.clone(),
            };
            let bake = TileWork::run(order).unwrap();
            let (trees, _) = bake.scatter.as_ref().expect("the range has a rule");
            let share = crate::scatter::share_of(&afresh, &bake.made);
            assert_eq!(*trees, share, "tile {i}");
            total += trees.placements.len();
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(total, afresh.placements.len());
        assert!(total > 20, "{total}");
    }

    /// A range is placed once a bake (#2143): every tile of it after the
    /// first takes the same placing, and another seed, other rules or
    /// another bake of the same recipe places its own (the same trees for
    /// the bake).
    #[test]
    fn a_ranges_trees_are_placed_once_a_bake() {
        let (dir, project, world, ids) = range_world(false);
        let mut made: Vec<_> = ids
            .iter()
            .map(|&id| made(&world, id, &project, &dir))
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        // Tests side by side can evict the bake cache between two tiles'
        // makes: hand every tile the first's bake, the same maps
        let maps = made[0].recipe.as_ref().unwrap().maps.clone();
        for m in &mut made {
            m.recipe.as_mut().unwrap().maps = maps.clone();
        }
        let range = |m: &crate::source::MadeTerrain| {
            let recipe = m.recipe.as_ref().unwrap();
            let tile = m.tile.as_ref().unwrap();
            crate::scatter::range_placements(&recipe.source.spec, recipe, m, tile)
        };
        let first = range(&made[0]);
        for m in &made[1..] {
            assert!(std::sync::Arc::ptr_eq(&first, &range(m)), "placed again");
        }
        // Another bake of the same recipe: placed anew, the same trees
        let mut other = made[1].clone();
        other.recipe.as_mut().unwrap().maps = std::sync::Arc::new((*maps).clone());
        let again = range(&other);
        assert!(!std::sync::Arc::ptr_eq(&first, &again));
        assert_eq!(*first, *again);
        // Another seed, other rules: their own
        let mut seeded = made[1].clone();
        seeded.recipe.as_mut().unwrap().seed += 1;
        assert!(!std::sync::Arc::ptr_eq(&first, &range(&seeded)));
        let mut denser = made[1].clone();
        denser.recipe.as_mut().unwrap().source.spec.scatter[0].density *= 2.0;
        let denser = range(&denser);
        assert!(denser.placements.len() > first.placements.len());
    }

    /// A stand-in (#1893) cut from a tile stands where the tile does: its
    /// grid is the tile's every fourth vertex, normals and uvs included, so
    /// where it meets a neighbour that is in, its edge vertices are that
    /// neighbour's own.
    #[test]
    fn a_tiles_stand_in_meets_its_neighbours_edge() {
        use crate::Terrain;
        let (dir, project, world, ids) = range_world(false);
        let made: Vec<_> = ids
            .iter()
            .map(|&id| made(&world, id, &project, &dir))
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        // The south-west tile as its stand-in, the south-east one in
        let (sw, se) = (&made[0], &made[1]);
        let stand = crate::stand_in::stand_in(
            &sw.heightmap,
            &sw.config,
            sw.tile.as_ref().map(|t| &t.range),
        );
        let east = se.tile.as_ref().unwrap();
        let terrain = Terrain::generate_tile(&se.heightmap, &se.config, Some(east.range.clone()));
        let mut met = 0;
        for chunk in terrain.chunks.iter().filter(|c| c.grid_pos.0 == 0) {
            for (p, n) in chunk.positions.iter().zip(&chunk.normals) {
                if p[0] != 0.0 {
                    continue;
                }
                // The neighbour's west edge, in the stand-in's frame
                let at = [p[0] + east.offset[0], p[1], p[2] + east.offset[1]];
                if let Some(k) = stand.positions.iter().position(|q| *q == at) {
                    assert_eq!(stand.normals[k], *n, "at {at:?}");
                    met += 1;
                }
            }
        }
        // Every fourth of the edge's 33 vertices, the chunks' shared ones
        // twice
        assert!(met >= 9, "{met}");
    }

    /// A streamed tile's work (#1889) makes the tile the bind makes, to the
    /// bit: its chunks, its levels, its ground and its trees, whether it
    /// runs at once (a thread, a capture) or a sliver a call (the web's
    /// slices on the main thread).
    #[test]
    fn a_streamed_tiles_work_is_the_binds_tile_to_the_bit() {
        use crate::stream::{TileOrder, TileWork};
        let (dir, project, mut world, ids) = range_world(false);
        let id = ids[3];
        // Distance LOD on, so the levels are made too
        let mut t = world
            .get_component(id, crate::components::TERRAIN)
            .unwrap()
            .clone();
        t.as_table_mut()
            .unwrap()
            .insert("lod_distance".into(), toml::Value::Float(40.0));
        world
            .set_component(id, crate::components::TERRAIN, t.clone())
            .unwrap();
        let m = made(&world, id, &project, &dir);
        let range = m.tile.as_ref().map(|t| t.range.clone());
        let beside = range.as_ref().map_or(0, |r| r.neighbours());
        let whole = crate::Terrain::generate_tile(&m.heightmap, &m.config, range);
        let order = TileOrder {
            entity: id,
            name: "ne".into(),
            component: t,
            position: [-128.0, 5.0, -128.0],
            project: project.clone(),
            scene_dir: dir.clone(),
        };
        let at_once = TileWork::run(order.clone()).unwrap();
        let mut sliced = TileWork::new(order);
        let mut calls = 0;
        let sliced = loop {
            calls += 1;
            if let Some(done) = sliced.step(Some(0.0)) {
                break done.unwrap();
            }
        };
        let _ = std::fs::remove_dir_all(&dir);
        // One chunk a call, then the levels one a call, and the end
        assert!(calls > whole.chunks.len(), "{calls}");
        for bake in [&at_once, &sliced] {
            assert_eq!(bake.terrain.chunks.len(), whole.chunks.len());
            for (a, b) in bake.terrain.chunks.iter().zip(&whole.chunks) {
                assert_eq!(a.grid_pos, b.grid_pos);
                assert_eq!(a.positions, b.positions);
                assert_eq!(a.normals, b.normals);
                assert_eq!(a.uvs, b.uvs);
                assert_eq!(a.indices, b.indices);
            }
            let grid = (whole.chunks_x, whole.chunks_z);
            let levels = bake.levels.as_ref().expect("lod is on");
            for (l, chunk) in levels.iter().zip(&whole.chunks) {
                let want = crate::chunk::chunk_levels_beside(chunk, grid, beside);
                assert_eq!(
                    (&l.positions, &l.levels, l.inner),
                    (&want.positions, &want.levels, want.inner)
                );
            }
            assert_eq!(bake.position, [0.0, 5.0, 0.0]);
            assert_eq!(bake.ground.grid.heights, whole.height_grid().heights);
            let trees = &bake.scatter.as_ref().expect("the range has a rule").0;
            assert_eq!(*trees, crate::scatter::placed(&m, None).unwrap());
        }
    }

    /// The footprint streaming measures to (#1889) is where the tile is
    /// made, read with nothing baked.
    #[test]
    fn a_tiles_footprint_is_where_it_stands() {
        let (dir, project, world, ids) = range_world(false);
        for (&id, want) in
            ids.iter()
                .zip([[-128.0, -128.0], [0.0, -128.0], [-128.0, 0.0], [0.0, 0.0]])
        {
            let view = world.view(id, crate::components::TERRAIN);
            let f = crate::source::footprint(&view, &project, &dir, [-128.0, 5.0, -128.0]).unwrap();
            assert_eq!(f.min, want);
            assert_eq!(f.max, [want[0] + 128.0, want[1] + 128.0]);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a tile can't be is said, and nothing is made of it.
    #[test]
    fn a_tile_that_cant_be_cut_is_said() {
        let (dir, project, mut world, ids) = range_world(false);
        let say = |world: &flint_ecs::FlintWorld, id| {
            crate::source::make_terrain(&world.view(id, crate::components::TERRAIN), &project, &dir)
                .err()
                .unwrap_or_default()
        };
        let set = |world: &mut flint_ecs::FlintWorld, text: &str| {
            let t: toml::Value = toml::from_str(text).unwrap();
            world
                .set_component(ids[0], crate::components::TERRAIN, t)
                .unwrap();
        };
        set(&mut world, "spec = \"range.terrain.toml\"\ntile = [2, 0]");
        assert!(
            say(&world, ids[0]).contains("outside"),
            "{}",
            say(&world, ids[0])
        );
        set(&mut world, "spec = \"range.terrain.toml\"\ntile = [0]");
        assert!(
            say(&world, ids[0]).contains("[column, row]"),
            "{}",
            say(&world, ids[0])
        );
        set(&mut world, "heightmap = \"h.png\"\ntile = [0, 0]");
        assert!(say(&world, ids[0]).contains("no `spec`"));
        set(
            &mut world,
            "spec = \"range.terrain.toml\"\nheightmap = \"h.png\"\ntile = [0, 0]",
        );
        assert!(say(&world, ids[0]).contains("no `heightmap`"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With distance LOD a tile's chunks hang skirts on the edges it shares
    /// with its neighbours (so either may draw any level there), and none
    /// on the range's own border.
    #[test]
    fn a_tiles_border_with_a_neighbour_hangs_skirts_and_the_ranges_border_none() {
        let (dir, project, world, ids) = range_world(false);
        let m = made(&world, ids[0], &project, &dir);
        let _ = std::fs::remove_dir_all(&dir);
        let range = m.tile.as_ref().unwrap().range.clone();
        let beside = range.neighbours();
        let terrain = crate::Terrain::generate_tile(&m.heightmap, &m.config, Some(range));
        let grid = (terrain.chunks_x, terrain.chunks_z);
        for chunk in &terrain.chunks {
            let (c, r) = chunk.grid_pos;
            let levels = crate::chunk::chunk_levels_beside(chunk, grid, beside);
            // -z and -x are the range's border; +z and +x a neighbour's or
            // another chunk's
            let want = (r > 0) as u8 | 1 << 1 | ((c > 0) as u8) << 2 | 1 << 3;
            assert_eq!(levels.inner, want, "chunk {c}, {r}");
            let alone = crate::chunk::chunk_levels(chunk, grid);
            assert_eq!(
                alone.inner & 0b1010 == 0b1010,
                r + 1 < grid.1 && c + 1 < grid.0
            );
        }
    }
}
