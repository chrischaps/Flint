//! The `terrain` module: what the scene's terrain is at a point (ADR 0116):
//! its height, its normal and slope, and the layers its splat map paints
//! there (#1819); and a streamed range's ground held in round a point, and
//! whether it is in there (#1990, [`super::hold`]). The terrain package's
//! since #1623 (ADR 0138 decision 3): it was flint-script's, reading a
//! sampler the player installed.

use super::hold::TerrainHolds;
use flint_package::bind::SceneGround;
use flint_package::bind::{GroundTracks, Stamp};
use flint_package::surfaces::GroundGaps;
use flint_script::api::builder::kind::{Array, Bool, Int, Map, Num};
use flint_script::api::{CallResult, Module};
use flint_script::ScriptModule;
use rhai::Dynamic;
use std::sync::Arc;

/// The module's name.
pub const MODULE: &str = "terrain";

/// The `terrain` module, declared by the package and enabled by its
/// subsystem, which every scene has.
pub struct TerrainModule;

pub static TERRAIN_MODULE: TerrainModule = TerrainModule;

impl ScriptModule for TerrainModule {
    fn name(&self) -> &'static str {
        MODULE
    }

    fn enabled_when(&self) -> &'static str {
        "the terrain package is in the build (every scene)"
    }

    fn declare(&self, m: &mut Module<'_>) {
        m.func(
            "terrain_height",
            "The world-space height of the terrain's drawn surface at world (x, z), wherever its transform puts it. On a streamed tile that isn't in, its stand-in's: the coarse shape drawn there (terrain_ready_at says when the tile is in).",
        )
        .arg("x", Num)
        .arg("z", Num)
        .returns(Num, "metres; 0.0 when no terrain is loaded")
        .run(|call, (x, z)| {
            call.ctx()
                .module_state
                .get_mut::<TerrainGround>()
                .height(x as f32, z as f32) as f64
        });

        m.func(
            "terrain_normal",
            "The terrain surface's unit normal at world (x, z): the drawn mesh's vertex normals blended across the triangle the point is in, as the GPU shades it. Off the map, the nearest edge's.",
        )
        .arg("x", Num)
        .arg("z", Num)
        .returns(
            Map,
            "#{x, y, z}, unit length, pointing up; straight up when no terrain is loaded",
        )
        .run(|call, (x, z)| {
            let n = call
                .ctx()
                .module_state
                .get_mut::<TerrainGround>()
                .normal(x as f32, z as f32);
            let mut map = rhai::Map::new();
            for (key, c) in ["x", "y", "z"].into_iter().zip(n) {
                map.insert(key.into(), Dynamic::from(c as f64));
            }
            map
        });

        m.func(
            "terrain_slope",
            "How steep the terrain is at world (x, z): the angle between terrain_normal and straight up.",
        )
        .arg("x", Num)
        .arg("z", Num)
        .returns(
            Num,
            "degrees: 0 on level ground, 45 where it rises a metre a metre; 0.0 when no terrain is loaded",
        )
        .run(|call, (x, z)| {
            call.ctx()
                .module_state
                .get_mut::<TerrainGround>()
                .slope_degrees(x as f32, z as f32) as f64
        });

        m.func(
            "terrain_surface",
            "What the terrain's splat map paints at world (x, z): the four layers' weights (red, green, blue, alpha; each 0..1, a baked or painted map's summing to about 1), bilinear between its texels as the renderer samples them, and the layer that weighs most (the first of a tie). A terrain with no splat map is all layer 0.",
        )
        .arg("x", Num)
        .arg("z", Num)
        .returns(
            Map,
            "#{weights: [w0, w1, w2, w3], layer: 0..3}; weights all 0.0 and layer -1 when no terrain is loaded",
        )
        .run(|call, (x, z)| {
            let (weights, layer) = call
                .ctx()
                .module_state
                .get_mut::<TerrainGround>()
                .surface(x as f32, z as f32);
            let weights: rhai::Array = weights
                .into_iter()
                .map(|w| Dynamic::from(w as f64))
                .collect();
            let mut map = rhai::Map::new();
            map.insert("weights".into(), Dynamic::from(weights));
            map.insert("layer".into(), Dynamic::from(layer));
            map
        });

        m.func(
            "terrain_hold",
            "Hold a streamed range's ground in round world (x, z) (#1990): every tile within radius metres of the point streams in and stays in whatever the camera does, beside the camera's own load radius, and comes first in the bake queue. The event terrain_ready (data #{handle, x, z}) says when the point's ground is in; a hold on ground already in hears it next frame. The hold lasts until terrain_release, the end of the entity whose script made it, or the scene's. In a scene that doesn't stream, ground is always in and a hold keeps nothing.",
        )
        .arg("x", Num)
        .arg("z", Num)
        .arg("radius", Num)
        .returns(Int, "the hold's handle, for terrain_release")
        .run(|call, (x, z, radius)| -> CallResult<i64> {
            if !(x.is_finite() && z.is_finite() && radius.is_finite()) {
                return Err(call.error(format!(
                    "terrain_hold({x}, {z}, {radius}): the point and radius must be numbers"
                )));
            }
            let owner = call.ctx().current_entity;
            Ok(call
                .ctx()
                .module_state
                .get_mut::<TerrainHolds>()
                .hold(x as f32, z as f32, radius as f32, owner))
        });

        m.func(
            "terrain_release",
            "Let a terrain_hold go: its tiles stream by the camera's distance again.",
        )
        .arg("handle", Int)
        .returns(Bool, "whether there was such a hold")
        .run(|call, (handle,)| {
            call.ctx()
                .module_state
                .get_mut::<TerrainHolds>()
                .release(handle)
        });

        m.func(
            "terrain_ready_at",
            "Whether the ground at world (x, z) is in (#1990): no streamed tile under the point is out or still being made, so its collider stands before this frame's physics steps and a body put there lands on it (terrain_height reads it at once; a raycast meets it once physics has stepped, which in a free-running frame may be the next). Off every streamed tile, or in a scene that doesn't stream, it is.",
        )
        .arg("x", Num)
        .arg("z", Num)
        .returns(Bool, "true where a body put there has ground under it")
        .run(|call, (x, z)| {
            !call
                .resource::<GroundGaps>()
                .is_some_and(|gaps| gaps.holds(x as f32, z as f32))
        });

        m.func(
            "terrain_stamp",
            "Press a track into the snow (#1987): a groove `width` metres wide and `depth` deep along the `length` metres through world (x, z) that `heading` points along (degrees about +y, 0 facing -z, as forward_from_yaw), its ends rounded, deepest down its middle and churning the snow a little past its edges. Stamps keep the deepest any gave, so a ski stamping each step from where it was leaves one groove. Drawn from the next frame on every terrain under it; the field is the whole world's, so it reaches every tile of a range, and one streamed out and back in shows its tracks again.",
        )
        .arg("x", Num)
        .arg("z", Num)
        .arg("heading", Num)
        .arg("width", Num)
        .arg("length", Num)
        .arg("depth", Num)
        .returns(Bool, "false, and nothing marked, when a number isn't finite or the width or depth isn't over 0")
        .run(|call, (x, z, heading, width, length, depth)| {
            let stamp = Stamp {
                x: x as f32,
                z: z as f32,
                heading: heading as f32,
                width: width as f32,
                length: length as f32,
                depth: depth as f32,
            };
            call.ctx().module_state.get_mut::<GroundTracks>().stamp(&stamp)
        });

        m.func(
            "terrain_stamp_between",
            "terrain_stamp from world (x0, z0) to (x1, z1) (#1987): the groove a ski leaves from where it was last step to where it is now, `width` wide and `depth` deep.",
        )
        .arg("x0", Num)
        .arg("z0", Num)
        .arg("x1", Num)
        .arg("z1", Num)
        .arg("width", Num)
        .arg("depth", Num)
        .returns(Bool, "as terrain_stamp")
        .run(|call, (x0, z0, x1, z1, width, depth)| {
            let stamp = Stamp::between(
                [x0 as f32, z0 as f32],
                [x1 as f32, z1 as f32],
                width as f32,
                depth as f32,
            );
            call.ctx().module_state.get_mut::<GroundTracks>().stamp(&stamp)
        });

        m.func(
            "terrain_track",
            "The tracks at world (x, z) (#1987): how deep the snow is pressed there and how churned it is, bilinear between the track field's texels as the terrain draws them.",
        )
        .arg("x", Num)
        .arg("z", Num)
        .returns(
            Map,
            "#{depth, disturbance}: metres down, and 0 to 1; both 0.0 where no track is",
        )
        .run(|call, (x, z)| {
            let p = call
                .ctx()
                .module_state
                .get_mut::<GroundTracks>()
                .at(x as f32, z as f32);
            let mut map = rhai::Map::new();
            map.insert("depth".into(), Dynamic::from(p.depth as f64));
            map.insert("disturbance".into(), Dynamic::from(p.disturbance as f64));
            map
        });

        m.func(
            "terrain_clear_tracks",
            "Every track in the snow gone (#1987): what a restart calls. Drawn from the next frame.",
        )
        .run(|call, ()| {
            call.ctx().module_state.get_mut::<GroundTracks>().clear();
        });

        m.func(
            "terrain_live_fields",
            "The terrain fields a script can change while the game runs, with set_field(id, \"terrain\", field, v) or tween(id, \"terrain.<field>\", v, seconds): texture_tile, metallic and roughness, each layer's layerN_roughness and layerN_triplanar (not layerN_normal, a texture read at load), and with the grass package every grass.* key (grass.enabled false stops the grass, true brings it back). They reach the next frame drawn.",
        )
        .returns(Array, "the field names, as a scene file writes them")
        .run(|call, ()| -> rhai::Array {
            let others = call.ctx().module_state.get_mut::<super::TerrainLiveFields>();
            super::live_fields(others)
                .into_iter()
                .map(rhai::Dynamic::from)
                .collect()
        });
    }
}

/// The module's state: the scene's ground, set by the subsystem at the
/// scene's build from the one the host kept, and cleared at its unload.
/// Its answers are [`SceneGround`]'s, the query a package asks of the
/// ground in the run's resources (#1819), so a script and a package read
/// one surface.
#[derive(Default, Clone)]
pub struct TerrainGround(Option<Arc<SceneGround>>);

impl TerrainGround {
    /// `ground`, or none.
    pub fn of(ground: Option<&SceneGround>) -> Self {
        Self(ground.map(|g| Arc::new(g.clone())))
    }

    /// The terrain's height at world (x, z); 0.0 with no terrain.
    ///
    /// The drawn surface (#1691): (x, z) is taken into the terrain's own
    /// frame by its transform's position, sampled as `sample_world` and the
    /// mesh sample it, and the position's y added. A point off the map reads
    /// the nearest edge's height. Until #1691 it read world (x, z) from the
    /// map's corner, right only for a terrain at the origin.
    pub fn height(&self, x: f32, z: f32) -> f32 {
        self.0.as_ref().map_or(0.0, |g| g.height(x, z))
    }

    /// The surface's unit normal at world (x, z); straight up with no
    /// terrain.
    pub fn normal(&self, x: f32, z: f32) -> [f32; 3] {
        self.0.as_ref().map_or([0.0, 1.0, 0.0], |g| g.normal(x, z))
    }

    /// The slope at world (x, z), in degrees; 0.0 with no terrain.
    pub fn slope_degrees(&self, x: f32, z: f32) -> f32 {
        self.0.as_ref().map_or(0.0, |g| g.at(x, z).slope_degrees())
    }

    /// The four layer weights at world (x, z) and the layer that weighs
    /// most; all 0.0 and -1 with no terrain.
    pub fn surface(&self, x: f32, z: f32) -> ([f32; 4], i64) {
        match &self.0 {
            Some(g) => {
                let w = g.weights(x, z);
                (w, flint_geometry::ground::dominant(&w) as i64)
            }
            None => ([0.0; 4], -1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Terrain, TerrainConfig};
    use flint_geometry::ground::SplatWeights;
    use flint_geometry::heightmap::{HeightGrid, Heightmap};

    fn ground(heights: Vec<f32>, n: u32, size: f32, scale: f32) -> SceneGround {
        placed(heights, n, size, scale, [0.0; 3])
    }

    fn placed(heights: Vec<f32>, n: u32, size: f32, scale: f32, origin: [f32; 3]) -> SceneGround {
        SceneGround::one(flint_geometry::ground::GroundTile {
            entity: flint_core::EntityId::from_raw(1),
            name: "hills".into(),
            grid: HeightGrid {
                columns: 0,
                rows: 0,
                heights: Vec::new(),
                width: size,
                depth: size,
            },
            origin,
            heightmap: Heightmap::from_raw(heights, n, n),
            size: [size, size],
            height_scale: scale,
            chunks: 1,
            splat: None,
            range: None,
        })
    }

    fn config(size: f32, scale: f32, chunk_resolution: u32) -> TerrainConfig {
        TerrainConfig {
            heightmap_path: String::new(),
            spec_path: String::new(),
            seed: None,
            width: size,
            depth: size,
            height_scale: scale,
            chunk_resolution,
            texture_tile: 1.0,
            splat_map_path: String::new(),
            layer_textures: Default::default(),
            layer_surfaces: Default::default(),
            metallic: 0.0,
            roughness: 1.0,
            lod_distance: 0.0,
        }
    }

    fn close(a: [f32; 3], b: [f32; 3], within: f32) -> bool {
        (0..3).all(|k| (a[k] - b[k]).abs() < within)
    }

    #[test]
    fn no_terrain_is_level_ground() {
        let none = TerrainGround::default();
        assert_eq!(none.height(3.0, -4.0), 0.0);
        assert_eq!(none.normal(3.0, -4.0), [0.0, 1.0, 0.0]);
        assert_eq!(none.slope_degrees(3.0, -4.0), 0.0);
        assert_eq!(none.surface(3.0, -4.0), ([0.0; 4], -1));
    }

    #[test]
    fn a_terrain_is_sampled_from_its_corner_over_its_world_size() {
        // 3x3 samples over 10 x 10 m, 0 at the corner rising to 1 across x
        let heights = vec![0.0, 0.5, 1.0, 0.0, 0.5, 1.0, 0.0, 0.5, 1.0];
        let h = TerrainGround::of(Some(&ground(heights, 3, 10.0, 20.0)));
        assert_eq!(h.height(0.0, 0.0), 0.0);
        assert_eq!(h.height(10.0, 5.0), 20.0);
        assert!((h.height(2.5, 7.0) - 5.0).abs() < 1e-5);
    }

    /// A terrain away from the origin, centred and sunk as a game puts an
    /// island (#1691): `terrain_height` is the drawn surface there, which is
    /// `sample_world` in the terrain's own frame, moved by its transform.
    #[test]
    fn a_placed_terrain_reads_the_surface_its_transform_puts_there() {
        use crate::HeightmapFiles;
        let n = 9u32;
        let heights: Vec<f32> = (0..n * n)
            .map(|i| ((i * 37 % 101) as f32) / 100.0)
            .collect();
        let (size, scale, origin) = (64.0, 20.0, [-32.0, -5.0, -32.0]);
        let h = TerrainGround::of(Some(&placed(heights.clone(), n, size, scale, origin)));
        let config = config(size, scale, 4);
        let map = Heightmap::from_raw(heights, n, n);
        let drawn =
            |x: f32, z: f32| map.sample_world(x - origin[0], z - origin[2], &config) + origin[1];
        for (x, z) in [
            (0.0, 0.0),
            (-31.0, -17.5),
            (-3.25, 12.0),
            (20.0, -30.0),
            (31.9, 31.9),
            (-32.0, 32.0),
        ] {
            let (got, want) = (h.height(x, z), drawn(x, z));
            assert!(
                (got - want).abs() < 1e-4,
                "({x}, {z}): {got} vs the surface's {want}"
            );
        }
        // Every vertex of the drawn mesh, where the transform puts it
        let terrain = Terrain::generate(&map, &config);
        for p in terrain.chunks.iter().flat_map(|c| &c.positions) {
            let (x, y, z) = (p[0] + origin[0], p[1] + origin[1], p[2] + origin[2]);
            let got = h.height(x, z);
            assert!((got - y).abs() < 1e-4, "vertex ({x}, {y}, {z}): {got}");
        }
        // Off the map, the edge's height: the drawn surface ends there
        assert!((h.height(-100.0, 0.0) - drawn(-32.0, 0.0)).abs() < 1e-4);
        assert!((h.height(0.0, 500.0) - drawn(0.0, 32.0)).abs() < 1e-4);
    }

    /// #1819's done-when, in Rust: a fixture terrain with a known slope and
    /// splat. A ramp rising 32 m over 32 m along +x is 45 degrees, its
    /// normal leaning back down the slope; its splat map paints layer 0 on
    /// the low half and layer 2 on the high half, and both halves meet
    /// between the two middle texels' centres.
    #[test]
    fn a_ramp_reads_its_slope_its_normal_and_its_layers() {
        let n = 17u32;
        let heights: Vec<f32> = (0..n * n)
            .map(|i| (i % n) as f32 / (n - 1) as f32)
            .collect();
        let hm = Heightmap::from_raw(heights, n, n);
        let config = config(32.0, 32.0, 8);
        let origin = [-16.0, 2.0, -16.0];
        // 4 x 4 texels: columns 0-1 layer 0, columns 2-3 layer 2
        let mut rgba = Vec::new();
        for _row in 0..4 {
            for col in 0..4 {
                rgba.extend_from_slice(if col < 2 {
                    &[255, 0, 0, 0]
                } else {
                    &[0, 0, 255, 0]
                });
            }
        }
        let splat = SplatWeights::new(4, 4, rgba);
        let mut made = Terrain::generate(&hm, &config).ground(
            flint_core::EntityId::from_raw(1),
            "ramp",
            &config,
            origin,
            splat,
        );
        let g = TerrainGround::of(Some(&SceneGround::one(made.clone())));
        let down = [-(0.5f32.sqrt()), 0.5f32.sqrt(), 0.0];
        // Inside the map: the edge's normals are one-sided, as the mesh's
        for (x, z) in [(0.0, 0.0), (-9.3, 4.1), (11.0, -12.5), (5.5, 5.5)] {
            assert!(
                close(g.normal(x, z), down, 1e-5),
                "({x}, {z}): {:?}",
                g.normal(x, z)
            );
            assert!((g.slope_degrees(x, z) - 45.0).abs() < 1e-3, "({x}, {z})");
            assert!(
                (g.height(x, z) - (x + 16.0 + 2.0)).abs() < 1e-4,
                "({x}, {z})"
            );
        }
        // The low half's texel centres are at u = 1/8 and 3/8
        assert_eq!(g.surface(-12.0, 0.0), ([1.0, 0.0, 0.0, 0.0], 0));
        assert_eq!(g.surface(-4.0, 7.0), ([1.0, 0.0, 0.0, 0.0], 0));
        assert_eq!(g.surface(12.0, -3.0), ([0.0, 0.0, 1.0, 0.0], 2));
        // Halfway between the middle texels: an even mix, the first wins
        let (w, layer) = g.surface(0.0, 0.0);
        assert!(
            (w[0] - 0.5).abs() < 1e-6 && (w[2] - 0.5).abs() < 1e-6,
            "{w:?}"
        );
        assert_eq!(layer, 0);
        // A quarter of the way on, three quarters layer 2
        let (w, layer) = g.surface(2.0, 0.0);
        assert!(
            (w[0] - 0.25).abs() < 1e-6 && (w[2] - 0.75).abs() < 1e-6,
            "{w:?}"
        );
        assert_eq!(layer, 2);
        // Off the map, the edge's texels, not the other side's
        assert_eq!(g.surface(-100.0, 0.0).1, 0);
        assert_eq!(g.surface(100.0, 0.0).1, 2);

        // The package's one call answers the same
        let p = made.at(-9.3, 4.1);
        assert_eq!(p.normal, g.normal(-9.3, 4.1));
        assert_eq!(p.height, g.height(-9.3, 4.1));
        assert_eq!(p.weights, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(p.layer(), 0);
        // With no splat map, all layer 0
        made.splat = None;
        assert_eq!(
            TerrainGround::of(Some(&SceneGround::one(made.clone()))).surface(12.0, -3.0),
            ([1.0, 0.0, 0.0, 0.0], 0)
        );
    }

    /// The normal is the drawn mesh's (#1819): at any point, the chunk
    /// vertices' normals blended by the point's weights in the triangle the
    /// chunks put it in, then normalized as the shader does. Tested on
    /// bumpy ground whose heightmap isn't the mesh's grid (11 samples, 3
    /// chunks of 4 quads: 13 vertices a side).
    #[test]
    fn the_normal_is_the_drawn_meshs_interpolated_vertex_normal() {
        let n = 11u32;
        let heights: Vec<f32> = (0..n * n)
            .map(|i| ((i * 37 % 101) as f32) / 100.0)
            .collect();
        let hm = Heightmap::from_raw(heights, n, n);
        let config = config(40.0, 9.0, 4);
        let origin = [100.0, -3.0, -60.0];
        let terrain = Terrain::generate(&hm, &config);
        assert_eq!(terrain.chunks.len(), 9);
        let g = TerrainGround::of(Some(&SceneGround::one(terrain.ground(
            flint_core::EntityId::from_raw(1),
            "bumps",
            &config,
            origin,
            None,
        ))));

        let mut checked = 0;
        for i in 0..23 {
            for j in 0..19 {
                let (lx, lz) = (0.3 + i as f32 * 1.73, 0.2 + j as f32 * 2.09);
                let want = mesh_normal(&terrain, lx, lz).expect("on the mesh");
                let got = g.normal(lx + origin[0], lz + origin[2]);
                assert!(close(got, want, 2e-5), "({lx}, {lz}): {got:?} vs {want:?}");
                checked += 1;
            }
        }
        assert_eq!(checked, 23 * 19);
    }

    /// The mesh's normal at local (x, z): found by walking every chunk
    /// triangle, as the rasterizer would cover the point.
    fn mesh_normal(terrain: &Terrain, x: f32, z: f32) -> Option<[f32; 3]> {
        for chunk in &terrain.chunks {
            for tri in chunk.indices.chunks(3) {
                let [a, b, c] = [0, 1, 2].map(|k| tri[k] as usize);
                let (pa, pb, pc) = (chunk.positions[a], chunk.positions[b], chunk.positions[c]);
                let det = (pb[2] - pc[2]) * (pa[0] - pc[0]) + (pc[0] - pb[0]) * (pa[2] - pc[2]);
                let wa = ((pb[2] - pc[2]) * (x - pc[0]) + (pc[0] - pb[0]) * (z - pc[2])) / det;
                let wb = ((pc[2] - pa[2]) * (x - pc[0]) + (pa[0] - pc[0]) * (z - pc[2])) / det;
                let wc = 1.0 - wa - wb;
                if wa < -1e-6 || wb < -1e-6 || wc < -1e-6 {
                    continue;
                }
                let (na, nb, nc) = (chunk.normals[a], chunk.normals[b], chunk.normals[c]);
                let m: [f32; 3] = std::array::from_fn(|k| na[k] * wa + nb[k] * wb + nc[k] * wc);
                let len = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
                return Some(m.map(|c| c / len));
            }
        }
        None
    }
}
