//! Terrain configuration and orchestration

use crate::chunk::{generate_tile_chunk, TerrainChunk};
use crate::heightmap::{Heightmap, HeightmapFiles};

/// Configuration for terrain generation, parsed from the `terrain` component
/// (over its recipe's settings when it names one: #1697)
#[derive(Debug, Clone)]
pub struct TerrainConfig {
    /// Path to the heightmap PNG
    pub heightmap_path: String,
    /// The `.terrain.toml` the terrain is made from (#1697); empty for none
    pub spec_path: String,
    /// The seed the recipe bakes at, when the component writes one
    pub seed: Option<u64>,
    /// World-space X extent
    pub width: f32,
    /// World-space Z extent
    pub depth: f32,
    /// Maximum Y height (heightmap 1.0 maps to this)
    pub height_scale: f32,
    /// Number of quads per chunk edge (vertices = resolution + 1)
    pub chunk_resolution: u32,
    /// UV tiling factor for layer textures
    pub texture_tile: f32,
    /// Path to the RGBA splat map
    pub splat_map_path: String,
    /// Paths to 4 layer textures (R, G, B, A channels of splat map)
    pub layer_textures: [String; 4],
    /// PBR metallic factor
    pub metallic: f32,
    /// PBR roughness factor
    pub roughness: f32,
    /// What each layer is past its colour (#1823): a normal map, its own
    /// roughness, triplanar. All plain, the terrain draws as it always did.
    pub layer_surfaces: [LayerSurface; 4],
    /// Distance LOD (#1822): metres from the camera within which a chunk
    /// draws every vertex; out to twice it every second, past that every
    /// fourth, each with skirts so no seam opens. 0 draws every chunk whole.
    pub lod_distance: f32,
}

/// A splat layer's surface past its colour (#1823): what lets a skier tell
/// powder from ice, and keeps a rock band from smearing down a cliff.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayerSurface {
    /// Its tangent-space normal map (green up, as glTF's), a name the
    /// project's search finds; empty for none.
    pub normal: String,
    /// Its roughness; `None` is the terrain's `roughness`.
    pub roughness: Option<f32>,
    /// Sampled from all three world axes, blended by the surface's
    /// normal, so it doesn't stretch on steep ground.
    pub triplanar: bool,
    /// How much it glitters in the sun (#2425): 0 none, 1 a sunlit
    /// snow's worth of crystals flashing. Read at load, not live.
    pub sparkle: f32,
}

/// Each layer's sparkle key on the component, `layerN_sparkle`.
pub const LAYER_SPARKLE_KEYS: [&str; 4] = [
    "layer0_sparkle",
    "layer1_sparkle",
    "layer2_sparkle",
    "layer3_sparkle",
];

/// Each layer's roughness key on the component, `layerN_roughness`.
pub const LAYER_ROUGHNESS_KEYS: [&str; 4] = [
    "layer0_roughness",
    "layer1_roughness",
    "layer2_roughness",
    "layer3_roughness",
];

/// Each layer's triplanar key on the component, `layerN_triplanar`.
pub const LAYER_TRIPLANAR_KEYS: [&str; 4] = [
    "layer0_triplanar",
    "layer1_triplanar",
    "layer2_triplanar",
    "layer3_triplanar",
];

impl LayerSurface {
    /// Whether it asks for nothing: the layer draws through the plain
    /// shader, byte for byte what it drew before #1823.
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    /// Layer `layer`'s roughness and triplanar as the component writes them
    /// over `base`'s (#1856): the two a script changes while the game runs,
    /// read again each frame with no string made. Its normal map is a
    /// texture load, so the bind's alone reads it.
    pub fn live_over(
        view: &flint_ecs::ComponentView<'_>,
        layer: usize,
        base: &Self,
    ) -> (Option<f32>, bool) {
        (
            view.opt_f32(LAYER_ROUGHNESS_KEYS[layer]).or(base.roughness),
            view.bool(LAYER_TRIPLANAR_KEYS[layer], base.triplanar),
        )
    }
}

impl Default for TerrainConfig {
    /// What a component that writes nothing draws: the numbers the
    /// component's schema gave as defaults until #1697 took them out, so
    /// that a key a scene leaves out can be its recipe's.
    fn default() -> Self {
        Self {
            heightmap_path: String::new(),
            spec_path: String::new(),
            seed: None,
            width: 256.0,
            depth: 256.0,
            height_scale: 50.0,
            chunk_resolution: 64,
            texture_tile: 16.0,
            splat_map_path: String::new(),
            layer_textures: Default::default(),
            metallic: 0.0,
            roughness: 0.85,
            layer_surfaces: Default::default(),
            lod_distance: 0.0,
        }
    }
}

/// The component's keys a recipe also sets (#1697): each with the spec's
/// place for it, which `flint check` names when the two disagree.
pub const SPEC_KEYS: [(&str, &str); 27] = [
    ("width", "[geometry] width"),
    ("depth", "[geometry] depth"),
    ("height_scale", "[geometry] height_scale"),
    ("chunk_resolution", "[geometry] chunk_resolution"),
    ("texture_tile", "[textures] texture_tile"),
    ("metallic", "[textures] metallic"),
    ("roughness", "[textures] roughness"),
    ("layer0_texture", "[textures.layers.layer0] path"),
    ("layer1_texture", "[textures.layers.layer1] path"),
    ("layer2_texture", "[textures.layers.layer2] path"),
    ("layer3_texture", "[textures.layers.layer3] path"),
    ("layer0_normal", "[textures.layers.layer0] normal"),
    ("layer1_normal", "[textures.layers.layer1] normal"),
    ("layer2_normal", "[textures.layers.layer2] normal"),
    ("layer3_normal", "[textures.layers.layer3] normal"),
    ("layer0_roughness", "[textures.layers.layer0] roughness"),
    ("layer1_roughness", "[textures.layers.layer1] roughness"),
    ("layer2_roughness", "[textures.layers.layer2] roughness"),
    ("layer3_roughness", "[textures.layers.layer3] roughness"),
    ("layer0_triplanar", "[textures.layers.layer0] triplanar"),
    ("layer1_triplanar", "[textures.layers.layer1] triplanar"),
    ("layer2_triplanar", "[textures.layers.layer2] triplanar"),
    ("layer3_triplanar", "[textures.layers.layer3] triplanar"),
    ("layer0_sparkle", "[textures.layers.layer0] sparkle"),
    ("layer1_sparkle", "[textures.layers.layer1] sparkle"),
    ("layer2_sparkle", "[textures.layers.layer2] sparkle"),
    ("layer3_sparkle", "[textures.layers.layer3] sparkle"),
];

impl TerrainConfig {
    /// Read a `terrain` component through the typed view (ADR 0115): a
    /// wrong type reads as the default and is reported once by entity,
    /// component and field. Its `grass.*` keys are the grass package's to read
    /// (#1863).
    pub fn from_component(view: &flint_ecs::ComponentView<'_>) -> Self {
        Self::over(view, Self::default())
    }

    /// The component's keys over `base` (#1697): each key it writes wins,
    /// each it leaves out is `base`'s (a recipe's settings, or the
    /// defaults).
    pub fn over(view: &flint_ecs::ComponentView<'_>, base: Self) -> Self {
        let text = |key: &str, base: &str| view.opt_str(key).unwrap_or(base).to_string();
        let [l0, l1, l2, l3] = &base.layer_textures;
        let [texture_tile, metallic, roughness] = Self::material_over(view, base.material());
        Self {
            heightmap_path: text("heightmap", &base.heightmap_path),
            spec_path: text("spec", &base.spec_path),
            seed: view.opt_i64("seed").map(|s| s as u64).or(base.seed),
            width: view.f32("width", base.width),
            depth: view.f32("depth", base.depth),
            height_scale: view.f32("height_scale", base.height_scale),
            chunk_resolution: view.i64("chunk_resolution", base.chunk_resolution as i64) as i32
                as u32,
            texture_tile,
            splat_map_path: text("splat_map", &base.splat_map_path),
            layer_textures: [
                text("layer0_texture", l0),
                text("layer1_texture", l1),
                text("layer2_texture", l2),
                text("layer3_texture", l3),
            ],
            metallic,
            roughness,
            layer_surfaces: std::array::from_fn(|i| {
                let base = &base.layer_surfaces[i];
                let (roughness, triplanar) = LayerSurface::live_over(view, i, base);
                LayerSurface {
                    normal: text(&format!("layer{i}_normal"), &base.normal),
                    roughness,
                    triplanar,
                    sparkle: view.f32(LAYER_SPARKLE_KEYS[i], base.sparkle),
                }
            }),
            lod_distance: view.f32("lod_distance", base.lod_distance),
        }
    }

    /// A recipe's settings as a terrain's (#1697): its `[geometry]`, its
    /// `[textures]` (each path, which is from the spec's folder as the
    /// terrain editor reads it, made a name the project's search takes from
    /// `scene_dir`). Not its `[grass]`, which the grass package reads
    /// (#1863). No heightmap or splat map: the bake
    /// is the terrain's.
    pub fn from_spec(source: &crate::source::SpecSource, scene_dir: &std::path::Path) -> Self {
        let spec = &source.spec;
        let (geo, tex) = (&spec.geometry, &spec.textures);
        let layer = |path: String| {
            if path.is_empty() {
                path
            } else {
                crate::source::from_scene_dir(&source.dir().join(path), scene_dir)
            }
        };
        let [l0, l1, l2, l3] = spec.layer_paths();
        let layer_surfaces = spec.layer_surfaces().map(|s| LayerSurface {
            normal: layer(s.normal.clone()),
            ..s
        });
        Self {
            width: geo.width,
            depth: geo.depth,
            height_scale: geo.height_scale,
            chunk_resolution: geo.chunk_resolution,
            texture_tile: tex.texture_tile,
            layer_textures: [layer(l0), layer(l1), layer(l2), layer(l3)],
            metallic: tex.metallic,
            roughness: tex.roughness,
            layer_surfaces,
            ..Self::default()
        }
    }

    /// The material's three numbers, `[texture_tile, metallic, roughness]`,
    /// with the defaults the bind draws: what the terrain package's
    /// subsystem reads again each frame for a script's change (#1698),
    /// without the strings [`from_component`](Self::from_component) copies.
    pub fn material_of(view: &flint_ecs::ComponentView<'_>) -> [f32; 3] {
        let base = Self::default();
        Self::material_over(view, [base.texture_tile, base.metallic, base.roughness])
    }

    /// [`material_of`](Self::material_of) over `base` (#1697): a terrain
    /// made from its recipe takes the recipe's `[textures]` numbers for a
    /// key the component leaves out, at the bind and in the frame's reread.
    pub fn material_over(view: &flint_ecs::ComponentView<'_>, base: [f32; 3]) -> [f32; 3] {
        [
            view.f32("texture_tile", base[0]),
            view.f32("metallic", base[1]),
            view.f32("roughness", base[2]),
        ]
    }

    /// This config's material numbers, as [`material_over`](Self::material_over) takes them.
    pub fn material(&self) -> [f32; 3] {
        [self.texture_tile, self.metallic, self.roughness]
    }
}

/// A complete terrain composed of chunks
pub struct Terrain {
    /// The source heightmap
    pub heightmap: Heightmap,
    /// Number of chunks along X axis
    pub chunks_x: u32,
    /// Number of chunks along Z axis
    pub chunks_z: u32,
    /// All generated chunks
    pub chunks: Vec<TerrainChunk>,
    /// Where it lies in the range it was cut from (#1888), `None` for a
    /// terrain of its own.
    pub range: Option<flint_geometry::ground::RangeTile>,
}

impl Terrain {
    /// Generate all terrain chunks from a heightmap and config.
    ///
    /// The chunk grid is sized so that each chunk covers approximately
    /// `chunk_resolution` quads, with the heightmap distributed across
    /// all chunks. For small heightmaps, a single chunk is used.
    pub fn generate(heightmap: &Heightmap, config: &TerrainConfig) -> Self {
        Self::generate_tile(heightmap, config, None)
    }

    /// [`generate`](Self::generate) for a tile cut from a range (#1888):
    /// its chunks' normals read `range`'s ring past its edge and their uvs
    /// its splat window ([`crate::chunk::generate_tile_chunk`]). `None` is
    /// a terrain of its own.
    pub fn generate_tile(
        heightmap: &Heightmap,
        config: &TerrainConfig,
        range: Option<flint_geometry::ground::RangeTile>,
    ) -> Self {
        flint_core::scope!("terrain::generate");
        let res = config.chunk_resolution.max(2);

        // Determine how many chunks we need based on heightmap resolution
        // Each chunk covers `res` quads, so we need ceil(hm_pixels / res) chunks
        let chunks_x = ((heightmap.width - 1) as f32 / res as f32).ceil().max(1.0) as u32;
        let chunks_z = ((heightmap.depth - 1) as f32 / res as f32).ceil().max(1.0) as u32;

        let mut chunks = Vec::with_capacity((chunks_x * chunks_z) as usize);

        for row in 0..chunks_z {
            for col in 0..chunks_x {
                let chunk = generate_tile_chunk(
                    heightmap,
                    config,
                    col,
                    row,
                    res,
                    chunks_x,
                    chunks_z,
                    range.as_ref(),
                );
                chunks.push(chunk);
            }
        }

        Self {
            heightmap: Heightmap::from_raw(
                // Clone the heightmap data so Terrain owns it
                heightmap.clone_heights(),
                heightmap.width,
                heightmap.depth,
            ),
            chunks_x,
            chunks_z,
            chunks,
            range,
        }
    }

    /// Sample world-space height at (x, z).
    /// Returns the interpolated Y value at that position.
    pub fn sample_height(&self, x: f32, z: f32, config: &TerrainConfig) -> f32 {
        self.heightmap.sample_world(x, z, config)
    }

    /// Export all terrain geometry as a single trimesh for physics.
    /// Returns (vertices, triangle_indices) suitable for Rapier's TriMesh collider.
    pub fn trimesh_data(&self) -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
        let total_verts: usize = self.chunks.iter().map(|c| c.positions.len()).sum();
        let total_tris: usize = self.chunks.iter().map(|c| c.indices.len() / 3).sum();

        let mut vertices = Vec::with_capacity(total_verts);
        let mut triangles = Vec::with_capacity(total_tris);
        let mut base_index: u32 = 0;

        for chunk in &self.chunks {
            vertices.extend_from_slice(&chunk.positions);

            for tri in chunk.indices.chunks(3) {
                triangles.push([
                    tri[0] + base_index,
                    tri[1] + base_index,
                    tri[2] + base_index,
                ]);
            }

            base_index += chunk.positions.len() as u32;
        }

        (vertices, triangles)
    }

    /// The kernel's ground tile (#1623, #1888) for this terrain, made from `config`, of
    /// the entity `entity` named `name`, its grid's first corner at
    /// `origin`, painted with `splat`: what a host stands the scene on
    /// (physics' heightfield) and the `terrain` module samples. The
    /// renderer's bind and a host without one (#1343) both make it here, so
    /// the two are one surface.
    pub fn ground(
        &self,
        entity: flint_core::EntityId,
        name: &str,
        config: &TerrainConfig,
        origin: [f32; 3],
        splat: Option<flint_geometry::ground::SplatWeights>,
    ) -> flint_geometry::ground::GroundTile {
        flint_geometry::ground::GroundTile {
            entity,
            name: name.to_string(),
            grid: self.height_grid(),
            origin,
            heightmap: self.heightmap.clone(),
            size: [config.width, config.depth],
            height_scale: config.height_scale,
            chunks: self.chunks.len(),
            splat,
            range: self.range.clone(),
        }
    }

    /// The chunks' vertices as one grid of heights, for a physics
    /// heightfield (#1219). Neighbouring chunks share their edge vertices,
    /// so the grid is `chunks_x * resolution + 1` columns (along X) by
    /// `chunks_z * resolution + 1` rows (along Z), each height exactly the
    /// one [`trimesh_data`](Self::trimesh_data) puts there. Each quad of the
    /// mesh is split along the diagonal from its (x0, z0) corner to its
    /// (x1, z1) corner, which a heightfield must do too to match it.
    pub fn height_grid(&self) -> HeightGrid {
        let Some(first) = self.chunks.first() else {
            return HeightGrid {
                columns: 0,
                rows: 0,
                heights: Vec::new(),
                width: 0.0,
                depth: 0.0,
            };
        };
        let edge = (first.positions.len() as f64).sqrt().round() as usize;
        let res = edge - 1;
        let columns = self.chunks_x as usize * res + 1;
        let rows = self.chunks_z as usize * res + 1;
        let mut heights = vec![0.0; columns * rows];
        let (mut width, mut depth) = (0.0f32, 0.0f32);
        for chunk in &self.chunks {
            let (col, row) = (chunk.grid_pos.0 as usize, chunk.grid_pos.1 as usize);
            for (k, p) in chunk.positions.iter().enumerate() {
                let (vx, vz) = (k % edge, k / edge);
                heights[(row * res + vz) * columns + col * res + vx] = p[1];
                width = width.max(p[0]);
                depth = depth.max(p[2]);
            }
        }
        HeightGrid {
            columns,
            rows,
            heights,
            width,
            depth,
        }
    }
}

/// The grid's type is flint-geometry's since #1623, the plain data physics'
/// heightfield and the kernel's [`SceneGround`](flint_geometry::ground::SceneGround) carry.
pub use flint_geometry::heightmap::HeightGrid;

#[cfg(test)]
mod height_grid_tests {
    use super::*;

    fn config(res: u32) -> TerrainConfig {
        TerrainConfig {
            heightmap_path: String::new(),
            spec_path: String::new(),
            seed: None,
            width: 40.0,
            depth: 30.0,
            height_scale: 8.0,
            chunk_resolution: res,
            texture_tile: 1.0,
            splat_map_path: String::new(),
            layer_textures: Default::default(),
            metallic: 0.0,
            roughness: 1.0,
            layer_surfaces: Default::default(),
            lod_distance: 0.0,
        }
    }

    #[test]
    fn the_grid_holds_every_trimesh_vertex_where_the_chunks_put_it() {
        let (w, d) = (13u32, 9u32);
        let heights = (0..w * d)
            .map(|i| ((i * 37 % 101) as f32) / 100.0)
            .collect();
        let hm = Heightmap::from_raw(heights, w, d);
        let cfg = config(4);
        let terrain = Terrain::generate(&hm, &cfg);
        assert_eq!((terrain.chunks_x, terrain.chunks_z), (3, 2));

        let grid = terrain.height_grid();
        assert_eq!((grid.columns, grid.rows), (13, 9));
        assert_eq!((grid.width, grid.depth), (40.0, 30.0));
        let (verts, _) = terrain.trimesh_data();
        for v in verts {
            let column = (v[0] / grid.width * (grid.columns - 1) as f32).round() as usize;
            let row = (v[2] / grid.depth * (grid.rows - 1) as f32).round() as usize;
            assert_eq!(grid.heights[row * grid.columns + column], v[1], "{v:?}");
        }
    }
}
