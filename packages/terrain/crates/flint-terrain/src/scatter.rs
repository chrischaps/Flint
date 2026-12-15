//! What grows on a terrain (#1825): a recipe's `[[scatter]]` rules placed
//! over its bake and spawned as the terrain's children.
//!
//! **Placement** ([`place`]) needs no world or GPU. Each rule throws one
//! dart into each cell of a grid `spacing / sqrt(2)` on a side (so a cell
//! holds at most one placement), jittered in its cell, in row order. A dart
//! is kept with the chance `density * cell area * weight`, where the weight
//! is the splat rules' own height and slope bands ([`Bands`], with the
//! rule's `height_fade`), its noise, its `[[scatter.falloff]]` (#1989,
//! [`falloff_factor`]: a stand where the recipe says, a gap through it),
//! and its layer's share of the splat
//! texel, and only when no placement of the rule already lies within
//! `spacing`. The bands and the layer read the maps the terrain is drawn
//! with ([`Tested`]): the bake's, or the `heightmap` and `splat_map` a
//! scene's `terrain` names in their place. Every draw comes from a generator seeded by the terrain's
//! seed, the rule's name and the cell, so a rule places the same trees
//! every load, on every machine, and an edit to one rule moves no other
//! rule's.
//!
//! **Spawning** ([`spawn`]) makes each placement an entity named
//! `<terrain>__<rule>_<column>_<row>` (by its cell, so a tree keeps its
//! name while the forest around it changes), a child of the terrain at its
//! place on the drawn surface: a `transform`, a `model`, and with the
//! rule's `collider` a static `rigidbody` and a `capsule` collider standing
//! on the ground. The hosts spawn them at the terrain's bind (and its
//! ground read, for a host with no renderer), after the scene's own
//! entities, so the scene's ids are what they were (#688) and the
//! placements' come after them in one order every load.
//!
//! **Where a model is looked for** ([`MODEL_LOOKUP`], #1880): a rule's
//! model written as a file (`../models/pine.glb`) is the recipe's own path,
//! found from the recipe's folder as its layer textures are, so a recipe
//! named from a scene in another folder still draws its forest; a bare
//! name (`pine`) is the scene's search's. [`ModelAssets`] makes each into
//! the `model.asset` the placements write, which the loader finds from the
//! scene.

use crate::bake::TerrainMaps;
use crate::spec::{FalloffBlend, FalloffLayer, ScatterRule, TerrainSpec};
use crate::splatgen::{compute_slope, noise_factor, sample_bilinear, Bands};
use crate::{Heightmap, TerrainConfig};
use flint_core::components as comp;
use flint_core::EntityId;

/// Physics' components, by their names (`flint_physics::components`): a
/// scatter rule's bodies are written for physics, which terrain doesn't
/// link (#1688).
const RIGIDBODY: &str = "rigidbody";
const COLLIDER: &str = "collider";
use flint_ecs::FlintWorld;
use flint_geometry::ground::SplatWeights;
use noise::Perlin;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The most placements one terrain spawns, whatever its rules ask: past it
/// the rest are left out and said.
pub const SCATTER_LIMIT: usize = 100_000;

/// The most placements one terrain draws only as cards (#1892: a rule
/// with `impostor.mesh = false`), which spawn nothing and so don't count
/// toward [`SCATTER_LIMIT`]: each is 32 bytes on the GPU and six vertices.
pub const IMPOSTOR_LIMIT: usize = 1_000_000;

/// One placement, in the terrain's own frame (its first corner at the
/// origin, +X along its width, +Z along its depth).
#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    /// The rule it is of, by index into the spec's `scatter`.
    pub rule: usize,
    /// `<rule>_<column>_<row>`: the entity is the terrain's name, `__`,
    /// and this.
    pub name: String,
    /// The model as the rule writes it ([`ModelAssets`] makes it the
    /// entity's `model.asset`).
    pub model: String,
    /// On the drawn surface, less the rule's `sink`.
    pub position: [f32; 3],
    /// Degrees about Y.
    pub yaw: f32,
    /// Uniform.
    pub scale: f32,
}

/// What [`place`] made of a recipe's rules.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scattered {
    pub placements: Vec<Placement>,
    /// Each rule that reached its `max` or the terrain's
    /// [`SCATTER_LIMIT`]: its name, how many it kept, and whether it was
    /// the limit (a rule's own `max` is the author's word, and unwarned).
    pub capped: Vec<Capped>,
}

/// A rule [`place`] stopped.
#[derive(Debug, Clone, PartialEq)]
pub struct Capped {
    pub rule: String,
    pub kept: usize,
    /// The terrain's [`SCATTER_LIMIT`] (or, for cards alone,
    /// [`IMPOSTOR_LIMIT`]) stopped it, not its `max`.
    pub by_limit: bool,
}

impl Scattered {
    /// How many of rule `rule`'s placements there are.
    pub fn count_of(&self, rule: usize) -> usize {
        self.placements.iter().filter(|p| p.rule == rule).count()
    }
}

/// SplitMix64: a small, well-mixed generator that is the same on every
/// platform, seeded per cell.
struct Draws(u64);

impl Draws {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// In [0, 1), from the top 24 bits (exact in an f32).
    fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// How far under its rank a thinned card's keep falls, as a share, while
/// it shrinks away (the impostor shader's `THIN_SHRINK`, #1892): whole while
/// the keep is at least its rank, gone at rank / 1.3.
pub const THIN_SHRINK: f32 = 0.3;

/// A placement's rank among its kind (0 to 1), from its name: what thins
/// its card (#1892), so a tree keeps it while the forest round it changes.
pub fn rank_of(name: &str) -> f32 {
    let h = name.bytes().fold(0xCBF2_9CE4_8422_2325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01B3)
    });
    let h = (h ^ (h >> 33)).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    let rank = ((h ^ (h >> 33)) >> 32) as u32;
    (rank as f64 / u32::MAX as f64) as f32
}

/// Where a far ring's forest stands (#1944): on the ring's drawn
/// `surface`, off the playable ground (`footprint`, in the ring's frame)
/// and within `reach` of it.
pub struct FarGround<'a> {
    pub surface: &'a crate::far::FarSurface,
    pub footprint: crate::far::Footprint,
    pub reach: f32,
}

impl FarGround<'_> {
    /// Whether a card of rank `rank`, `thin` (its rule's) and `d` metres
    /// off the playable ground is ever drawn: the camera is on the playable
    /// ground, so never nearer than `d`, and past it the shader keeps a
    /// card while its rank is under `(1 + THIN_SHRINK) * thin / distance`;
    /// over the last half of `reach` the forest thins away by the same rank.
    /// A rule whose canopy takes over (#1936) has its cards out to `cut`
    /// ([`far_cut`]) and none past it, unthinned by the reach: its canopy is
    /// the forest there.
    fn shown(&self, rank: f32, thin: f32, d: f32, cut: f32) -> bool {
        // The shader's sum, so a card past its rank is the one it hides
        let kept = if thin > 0.0 {
            (1.0 + THIN_SHRINK) * (thin / d.max(1e-3)).min(1.0)
        } else {
            1.0 + THIN_SHRINK
        };
        if cut > 0.0 {
            return d <= cut && rank < kept;
        }
        let t = ((d - 0.5 * self.reach) / (0.5 * self.reach).max(1e-3)).clamp(0.0, 1.0);
        rank < kept * (1.0 - t * t * (3.0 - 2.0 * t))
    }

    /// How far off the playable ground a rule's darts are thrown: to its
    /// [`far_cut`] when it has a canopy, within the reach.
    fn reach_of(&self, rule: &ScatterRule) -> f32 {
        match far_cut(rule) {
            c if c > 0.0 => c.min(self.reach),
            _ => self.reach,
        }
    }
}

/// A far ring's tile side (#1944): its cards stand kilometres off, where a
/// 128 m square is a few pixels. Its canopy's tiles too (#1936).
pub const FAR_TILE: f32 = 512.0;

/// A canopy's handover band past a rule's `impostor.tile` (#1936), as a
/// share of it: the cards give way from 1,200 m to 1,500 m for 1,200.
pub const CANOPY_FADE_SHARE: f32 = 0.25;

/// A rule's canopy handover band (#1936): `[tile, tile * 1.25]` metres
/// from the camera to a tile's centre; `[0, 0]` (none) with no `tile`.
pub fn canopy_band(rule: &ScatterRule) -> [f32; 2] {
    band_of(rule.impostor.map_or(0.0, |i| i.tile))
}

/// The canopy band of a `tile` distance (0: none).
pub fn band_of(tile: f32) -> [f32; 2] {
    if tile > 0.0 {
        [tile, tile * (1.0 + CANOPY_FADE_SHARE)]
    } else {
        [0.0, 0.0]
    }
}

/// How far off the playable ground a far ring still needs a rule's cards
/// (#1936): a card in a tile whose centre is past the band's end is the
/// canopy's, and a tree is at most a tile's side from its tile's centre.
/// 0 with no canopy.
pub fn far_cut(rule: &ScatterRule) -> f32 {
    match canopy_band(rule)[1] {
        e if e > 0.0 => e + FAR_TILE,
        _ => 0.0,
    }
}

/// The share of a dart grid's cells that keep a placement when each dart
/// is kept with the chance `p` before the spacing test (cells `spacing /
/// sqrt(2)` a side, as [`place_rule`] throws them): measured once over a
/// grid of darts thrown as a rule throws them, at every twentieth of `p`,
/// and read between. The far canopy's expected density (#1936).
pub fn kept_share(p: f32) -> f32 {
    static TABLE: std::sync::OnceLock<[f32; 21]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        const SIDE: usize = 96;
        let mut table = [0.0; 21];
        for (k, share) in table.iter_mut().enumerate() {
            let p = k as f32 / 20.0;
            let mut taken: Vec<Option<[f32; 2]>> = vec![None; SIDE * SIDE];
            let mut kept = 0;
            for row in 0..SIDE {
                for column in 0..SIDE {
                    let mut draws = cell_draws(0x1936, column as u32, row as u32);
                    let x = column as f32 + draws.unit();
                    let z = row as f32 + draws.unit();
                    if draws.unit() >= p {
                        continue;
                    }
                    // A cell is spacing / sqrt(2): the spacing is sqrt(2)
                    let crowded = (row.saturating_sub(2)..=(row + 2).min(SIDE - 1)).any(|r| {
                        (column.saturating_sub(2)..=(column + 2).min(SIDE - 1)).any(|c| {
                            taken[r * SIDE + c].is_some_and(|[px, pz]| {
                                (px - x) * (px - x) + (pz - z) * (pz - z) < 2.0
                            })
                        })
                    });
                    if !crowded {
                        taken[row * SIDE + column] = Some([x, z]);
                        kept += 1;
                    }
                }
            }
            *share = kept as f32 / (SIDE * SIDE) as f32;
        }
        table
    });
    let at = p.clamp(0.0, 1.0) * 20.0;
    let i = (at.floor() as usize).min(19);
    let f = at - i as f32;
    table[i] * (1.0 - f) + table[i + 1] * f
}

/// The forest a far ring's rules grow, as a density rather than darts
/// (#1936): what the ring's canopy reads where no placement was made. Each
/// rule as [`place_rule`] tests a dart (its height band and slope on the
/// ring's drawn surface, its layer, its noise), and the chance it would
/// keep one turned into trees a square metre by [`kept_share`].
pub struct FarForest<'a> {
    maps: &'a TerrainMaps,
    config: &'a TerrainConfig,
    far: &'a FarGround<'a>,
    rules: Vec<FarRule<'a>>,
}

/// One rule's share of a [`FarForest`].
struct FarRule<'a> {
    rule: &'a ScatterRule,
    bands: Bands,
    noise: Perlin,
    /// The keep chance at full weight, and the dart cell's area
    chance: f32,
    area: f32,
    /// The share of its trees that are the kind's, and their mean scale
    /// and mean squared scale
    share: f32,
    scale: f32,
    square: f32,
}

/// What a [`FarForest`] grows at a point.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Grown {
    /// The drawn ground's height over the ring's origin
    pub ground: f32,
    /// Trees a square metre, their scales summed a square metre, and their
    /// squared scales (the canopy's area density)
    pub trees: f32,
    pub scales: f32,
    pub squares: f32,
    /// Their sink below the ground, scaled, summed a square metre
    pub sunk: f32,
}

impl<'a> FarForest<'a> {
    /// The forest of the rules of `spec` that `pick` names, each by the
    /// share of its trees it gives (a rule picking among several models
    /// gives each model its weight's share; 0 leaves the rule out).
    pub fn new(
        spec: &'a TerrainSpec,
        maps: &'a TerrainMaps,
        config: &'a TerrainConfig,
        seed: u64,
        far: &'a FarGround<'a>,
        pick: impl Fn(&ScatterRule) -> f32,
    ) -> Self {
        let rules = spec
            .scatter
            .iter()
            .filter_map(|rule| {
                let share = pick(rule);
                if share <= 0.0 || !(rule.spacing > 0.0 && rule.density > 0.0) {
                    return None;
                }
                let cell = rule.spacing / std::f32::consts::SQRT_2;
                let rule_seed = seed ^ name_hash(&rule.name);
                let [lo, hi] = rule.scale;
                Some(FarRule {
                    rule,
                    bands: Bands {
                        height_min: rule.height_min,
                        height_max: rule.height_max,
                        height_fade: rule.height_fade.clamp(0.0, 1.0),
                        slope_min: rule.slope_min,
                        slope_max: rule.slope_max,
                    },
                    noise: Perlin::new((rule_seed & 0xFFFF_FFFF) as u32),
                    chance: rule.density * cell * cell,
                    area: cell * cell,
                    share,
                    scale: 0.5 * (lo + hi),
                    square: (lo * lo + lo * hi + hi * hi) / 3.0,
                })
            })
            .collect();
        Self {
            maps,
            config,
            far,
            rules,
        }
    }

    /// Whether any rule grows here at all.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// What grows at `(x, z)` in the ring's frame: `None` off the ring's
    /// drawn surface; no trees on the playable ground.
    pub fn at(&self, x: f32, z: f32) -> Option<Grown> {
        let (width, depth) = (self.config.width, self.config.depth);
        if !(0.0..=width).contains(&x) || !(0.0..=depth).contains(&z) {
            return None;
        }
        let ground = self.far.surface.height(x, z)?;
        let mut grown = Grown {
            ground,
            ..Default::default()
        };
        if self.far.footprint.distance(x, z) <= 0.0 {
            return Some(grown);
        }
        let Some(slope) = self.far.surface.slope(x, z) else {
            return Some(grown);
        };
        let h = ground / self.config.height_scale.max(f32::EPSILON);
        let (u, v) = (x / width, z / depth);
        for r in &self.rules {
            let Some(mut weight) = r.bands.weight(h, slope) else {
                continue;
            };
            if let Some(layer) = r.rule.layer.filter(|&l| l <= 3) {
                if splat_share(self.maps, u, v, layer) < r.rule.layer_min {
                    continue;
                }
            }
            weight *= noise_factor(r.rule.noise_amount, r.rule.noise_scale, u, v, &r.noise);
            if !r.rule.falloff.is_empty() {
                weight *= falloff_factor(&r.rule.falloff, u, v);
            }
            let p = (r.chance * weight).min(1.0);
            if p <= 0.0 {
                continue;
            }
            let trees = kept_share(p) / r.area * r.share;
            grown.trees += trees;
            grown.scales += trees * r.scale;
            grown.squares += trees * r.square;
            grown.sunk += trees * r.rule.sink * r.scale;
        }
        Some(grown)
    }
}

/// What a rule's `[[scatter.falloff]]` make of its density at map point
/// `(u, v)` (#1989): a factor that starts at 1, each falloff in order
/// multiplying it by its shape (`sink`, `multiply`) or raising it by the
/// shape times `amplitude` (`add`), never under 0. 1 with none.
pub fn falloff_factor(falloffs: &[FalloffLayer], u: f32, v: f32) -> f32 {
    let (u, v) = (u as f64, v as f64);
    falloffs
        .iter()
        .fold(1.0f64, |factor, layer| {
            let m = crate::procgen::falloff_mask(layer, u, v);
            match layer.blend {
                FalloffBlend::Sink | FalloffBlend::Multiply => factor * m,
                FalloffBlend::Add => factor + m * layer.amplitude,
            }
        })
        .max(0.0) as f32
}

/// The most [`falloff_factor`] reaches anywhere: what each `add` raises
/// it by at its shape's whole, multiplied by nothing past 1.
pub fn falloff_peak(falloffs: &[FalloffLayer]) -> f32 {
    falloffs
        .iter()
        .fold(1.0f64, |peak, layer| match layer.blend {
            FalloffBlend::Sink | FalloffBlend::Multiply => peak,
            FalloffBlend::Add => peak + layer.amplitude.max(0.0),
        }) as f32
}

/// FNV-1a of a rule's name: its share of every seed.
fn name_hash(name: &str) -> u64 {
    name.bytes().fold(0xCBF2_9CE4_8422_2325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

/// The generator of one cell of one rule.
fn cell_draws(rule_seed: u64, column: u32, row: u32) -> Draws {
    let mut mix = Draws(rule_seed ^ ((column as u64) << 32 | row as u64));
    Draws(mix.next_u64())
}

/// The heights a rule's bands test.
#[derive(Debug, Clone, Copy)]
pub enum TestedHeights<'a> {
    /// The recipe's bake, as the splat rules read it (f32, unquantized).
    Bake(&'a TerrainMaps),
    /// A heightmap the scene names in the bake's place: the drawn one.
    Drawn(&'a Heightmap),
}

/// The splat a rule's `layer` tests.
#[derive(Debug, Clone, Copy)]
pub enum TestedSplat<'a> {
    /// The recipe's bake: the nearest texel.
    Bake(&'a TerrainMaps),
    /// A splat map the scene names in the bake's place, read as the
    /// renderer and the ground read it (bilinear between texel centres).
    Drawn(&'a SplatWeights),
    /// A splat map that didn't read: no layer has any share.
    None,
}

/// What a recipe's rules test (SkiMountain#10): the maps the terrain is
/// drawn with. A terrain made from its recipe alone tests the bake, as
/// every recipe always has, tree for tree; one whose component names a
/// `heightmap` or a `splat_map` tests that instead, so a hand-drawn slope
/// plants on its own slopes and lanes.
#[derive(Debug, Clone, Copy)]
pub struct Tested<'a> {
    pub heights: TestedHeights<'a>,
    pub splat: TestedSplat<'a>,
}

impl<'a> Tested<'a> {
    /// The bake's heights and splat.
    pub fn bake(maps: &'a TerrainMaps) -> Self {
        Self {
            heights: TestedHeights::Bake(maps),
            splat: TestedSplat::Bake(maps),
        }
    }

    /// A terrain's own: the drawn `heightmap` when its component names one
    /// (`config.heightmap_path`), else the bake's heights; `splat` when the
    /// component names a splat map (`Some(None)`: it didn't read), else
    /// the bake's.
    pub fn of(
        maps: &'a TerrainMaps,
        heightmap: &'a Heightmap,
        config: &TerrainConfig,
        splat: Option<Option<&'a SplatWeights>>,
    ) -> Self {
        Self {
            heights: if config.heightmap_path.is_empty() {
                TestedHeights::Bake(maps)
            } else {
                TestedHeights::Drawn(heightmap)
            },
            splat: match splat {
                None => TestedSplat::Bake(maps),
                Some(Some(weights)) => TestedSplat::Drawn(weights),
                Some(None) => TestedSplat::None,
            },
        }
    }

    /// Whether there are heights enough to test (two samples a side).
    fn usable(&self) -> bool {
        match self.heights {
            TestedHeights::Bake(maps) => {
                let res = maps.resolution as usize;
                res >= 2 && maps.heights.len() >= res * res
            }
            TestedHeights::Drawn(hm) => hm.width >= 2 && hm.depth >= 2,
        }
    }

    /// The normalized height at (u, v).
    fn height(&self, u: f32, v: f32) -> f32 {
        match self.heights {
            TestedHeights::Bake(maps) => {
                sample_bilinear(&maps.heights, maps.resolution as usize, u, v)
            }
            TestedHeights::Drawn(hm) => hm.sample(u, v),
        }
    }

    /// The slope at (u, v), rise over run, on the terrain `config` sizes.
    fn slope(&self, u: f32, v: f32, config: &TerrainConfig) -> f32 {
        let (width, depth, scale) = (config.width, config.depth, config.height_scale);
        match self.heights {
            TestedHeights::Bake(maps) => compute_slope(
                &maps.heights,
                maps.resolution as usize,
                u,
                v,
                width,
                depth,
                scale,
            ),
            // `compute_slope`'s differences, a sample apart on each axis
            // of a map that needn't be square
            TestedHeights::Drawn(hm) => {
                let (eu, ev) = (1.0 / hm.width as f32, 1.0 / hm.depth as f32);
                let (u0, u1) = ((u - eu).max(0.0), (u + eu).min(1.0));
                let (v0, v1) = ((v - ev).max(0.0), (v + ev).min(1.0));
                let dx = (hm.sample(u1, v) - hm.sample(u0, v)) * scale
                    / ((u1 - u0) * width).max(f32::EPSILON);
                let dz = (hm.sample(u, v1) - hm.sample(u, v0)) * scale
                    / ((v1 - v0) * depth).max(f32::EPSILON);
                (dx * dx + dz * dz).sqrt()
            }
        }
    }

    /// Layer `layer`'s share (0 to 1) of the ground at (u, v).
    fn share(&self, u: f32, v: f32, layer: u8) -> f32 {
        match self.splat {
            TestedSplat::Bake(maps) => splat_share(maps, u, v, layer),
            TestedSplat::Drawn(weights) => weights.sample(u, v)[layer as usize],
            TestedSplat::None => 0.0,
        }
    }
}

/// What a range's rules place on one tile of it (#1888): every placement
/// over the whole range, as a terrain of its own made from the recipe would
/// make them, kept where it lies on the tile. A placement on a border is
/// the tile's past it only on the range's far edges (each tile holds
/// `[start, end)` of x and z, the last ones the end too), so no tree stands
/// on two tiles and none is two trees. Positions stay in the range's frame,
/// the tiles' entity's transform. A tile places at most what
/// [`SCATTER_LIMIT`] lets the range place, a tile's share each. The range
/// is placed once a bake ([`range_placements`], #2143), so the range's
/// other tiles, streamed in or left out at the bind, take their shares of
/// the same placing.
fn tile_placements(
    spec: &TerrainSpec,
    recipe: &crate::source::Recipe,
    made: &crate::source::MadeTerrain,
    tile: &crate::tile::MadeTile,
) -> Scattered {
    share_of(&range_placements(spec, recipe, made, tile), made)
}

/// What a range's placing reads past its bake (#2143): the rules, the
/// rock's (the range's rock is placed from the bake, those and the
/// size), the seed, the range's drawn size (width, depth and height scale,
/// as bits) and its tiles (the limit is a tile's times their count).
#[derive(PartialEq)]
struct RangeKey {
    scatter: Vec<ScatterRule>,
    rock: Vec<crate::rock::RockRule>,
    seed: u64,
    size: [u32; 3],
    tiles: u32,
}

/// How many ranges' placements are kept: a scene's few recipes. A range's
/// is about 14 MB for the Range's 66,000 trees.
const RANGE_PLACED_KEPT: usize = 4;

/// The ranges placed last, beside their bakes.
static RANGES_PLACED: crate::source::KeptByBake<RangeKey, Scattered> =
    crate::source::KeptByBake::new(RANGE_PLACED_KEPT);

/// Every placement over the whole range `tile` is cut from: what
/// [`tile_placements`] keeps a tile's share of. Placed once a bake
/// (#2143): the same bake (by `Arc`) under the same [`RangeKey`] hands
/// back what it placed, since the placing reads nothing else (its heights
/// and splat are the bake's, its rock placed once from them too).
pub(crate) fn range_placements(
    spec: &TerrainSpec,
    recipe: &crate::source::Recipe,
    made: &crate::source::MadeTerrain,
    tile: &crate::tile::MadeTile,
) -> Arc<Scattered> {
    let range = range_config(made, tile);
    let key = RangeKey {
        scatter: spec.scatter.clone(),
        rock: spec.rock.clone(),
        seed: recipe.seed,
        size: [
            range.width.to_bits(),
            range.depth.to_bits(),
            range.height_scale.to_bits(),
        ],
        tiles: tile.range.tiles,
    };
    RANGES_PLACED.get_or(&recipe.maps, key, || {
        Arc::new(place_range(spec, recipe, made, tile))
    })
}

/// The drawn config of the whole range tile `made` is cut from: the
/// tile's, its width and depth times the tiles a side.
fn range_config(made: &crate::source::MadeTerrain, tile: &crate::tile::MadeTile) -> TerrainConfig {
    let tiles = tile.range.tiles as f32;
    let mut range = made.config.clone();
    range.width *= tiles;
    range.depth *= tiles;
    range
}

/// [`range_placements`]' placing, kept nowhere: the range's rules over its
/// bake at its size, with its rock.
pub(crate) fn place_range(
    spec: &TerrainSpec,
    recipe: &crate::source::Recipe,
    made: &crate::source::MadeTerrain,
    tile: &crate::tile::MadeTile,
) -> Scattered {
    flint_core::scope!("terrain::scatter::range");
    let maps = &recipe.maps;
    let tiles = tile.range.tiles;
    let heights = Heightmap::from_raw(maps.png_heights(), maps.resolution, maps.resolution);
    let limit = SCATTER_LIMIT.saturating_mul((tiles * tiles) as usize);
    let config = range_config(made, tile);
    let rocks = made.rocks.as_deref();
    // Each tree on the range's heights as the whole range draws them, its
    // rock carved in (#2304), read at the samples under it alone: the
    // whole range's carved would cost a 4097² range 16.7 M carves a bake
    let surface = match rocks {
        Some(rocks) => Surface::Carved {
            heights: &heights,
            grid: crate::rock::Grid {
                samples: maps.resolution,
                width: config.width,
                depth: config.depth,
                scale: config.height_scale,
            },
            rocks,
        },
        None => Surface::Drawn(&heights),
    };
    place_up_to(
        spec,
        &Tested::bake(maps),
        surface,
        &config,
        recipe.seed,
        limit,
        None,
        rocks,
    )
}

/// Forget every range placed (#2143): the next tile of each places its
/// range again. For a bench timing the placing, and tests.
pub fn forget_range_placements() {
    RANGES_PLACED.forget();
}

/// Whether a placement at `position` stands on `tile` of `made`'s range:
/// on its `[start, end)` of x and z, the range's far edges' tiles the end
/// too.
fn on_tile(
    made: &crate::source::MadeTerrain,
    tile: &crate::tile::MadeTile,
) -> impl Fn(&Placement) -> bool {
    let tiles = tile.range.tiles;
    let [c, r] = tile.range.tile;
    let holds = move |at: f32, i: u32, size: f32| {
        let (from, to) = (i as f32 * size, (i + 1) as f32 * size);
        at >= from && (at < to || (i + 1 == tiles && at <= to))
    };
    let (w, d) = (made.config.width, made.config.depth);
    move |p: &Placement| holds(p.position[0], c, w) && holds(p.position[2], r, d)
}

/// What a range's rules place over the whole range a tile `made` is cut
/// from (#1893), with no world: every tile's [`placed`] by [`share_of`].
/// Placed once a bake, as `placed` places a tile's (#2143), so the bind's
/// out tiles and the streamer's take the one placing. `None` for a
/// terrain that isn't a tile, has no recipe, or whose recipe has no rule.
pub fn range_placed(made: &crate::source::MadeTerrain) -> Option<Scattered> {
    let recipe = made.recipe.as_ref()?;
    let spec = &recipe.source.spec;
    let tile = made.tile.as_ref()?;
    if spec.scatter.is_empty() {
        return None;
    }
    Some(Scattered::clone(&range_placements(
        spec, recipe, made, tile,
    )))
}

/// The share of `all` (a [`range_placed`]) that tile `made` holds: its
/// [`placed`], to the placement. All of it for a terrain that isn't a
/// tile.
pub fn share_of(all: &Scattered, made: &crate::source::MadeTerrain) -> Scattered {
    let Some(tile) = &made.tile else {
        return all.clone();
    };
    let on = on_tile(made, tile);
    Scattered {
        placements: all.placements.iter().filter(|p| on(p)).cloned().collect(),
        capped: all.capped.clone(),
    }
}

/// Every placement `spec`'s scatter rules make over `tested` (the maps
/// the terrain is drawn with, whose heights and splat the rules test) at
/// `seed` (the bake's), on the surface `heightmap` draws at `config`'s size
/// (the terrain's, a component's keys over the recipe's).
pub fn place(
    spec: &TerrainSpec,
    tested: &Tested<'_>,
    heightmap: &Heightmap,
    config: &TerrainConfig,
    seed: u64,
) -> Scattered {
    place_up_to(
        spec,
        tested,
        Surface::Drawn(heightmap),
        config,
        seed,
        SCATTER_LIMIT,
        None,
        None,
    )
}

/// [`place`] beside the recipe's placed `rocks` (#2280): a dart whose
/// trunk would stand in a piece, in the way between a wall's line and its
/// face, or within its rule's `rock_clearance` of either is dropped, as one
/// its tests refuse. No rock, or none near, places what [`place`] does.
pub fn place_beside_rock(
    spec: &TerrainSpec,
    tested: &Tested<'_>,
    heightmap: &Heightmap,
    config: &TerrainConfig,
    seed: u64,
    rocks: Option<&crate::rock::Rocks>,
) -> Scattered {
    place_up_to(
        spec,
        tested,
        Surface::Drawn(heightmap),
        config,
        seed,
        SCATTER_LIMIT,
        None,
        rocks,
    )
}

/// What a far ring's `[[scatter]]` places (#1944): every rule's trees as
/// cards alone, whatever its `impostor` says (a rule with none is cards
/// with no thinning), off the playable ground and within `far.reach` of it
/// (`far.footprint`, in the ring's frame), standing on the ring's drawn
/// `far.surface`. Each rule's tests read that surface: its height band in
/// the recipe's terms (metres over the ring's origin over `height_scale`),
/// its slope the land's; its layer test and noise the recipe's maps as
/// any terrain's. A card no camera on the playable ground would draw
/// ([`FarGround::shown`]) isn't placed. Positions are in the ring's frame,
/// heights over its origin; the darts are the ones the recipe's own
/// terrain would throw, so a placement keeps its name and rank.
pub fn far_placed(
    spec: &TerrainSpec,
    maps: &TerrainMaps,
    config: &TerrainConfig,
    seed: u64,
    far: &FarGround<'_>,
) -> Scattered {
    flint_core::scope!("terrain::scatter::far");
    let unused = Heightmap::from_raw(Vec::new(), 0, 0);
    place_up_to(
        spec,
        &Tested::bake(maps),
        Surface::Drawn(&unused),
        config,
        seed,
        SCATTER_LIMIT,
        Some(far),
        None,
    )
}

/// [`place`] with `limit` in place of [`SCATTER_LIMIT`]: a range's, which
/// is the limit once a tile (#1888). With `far`, a far ring's
/// ([`far_placed`]): every rule cards alone. With `rocks`, beside them
/// ([`place_beside_rock`]).
#[allow(clippy::too_many_arguments)]
fn place_up_to(
    spec: &TerrainSpec,
    tested: &Tested<'_>,
    surface: Surface<'_>,
    config: &TerrainConfig,
    seed: u64,
    limit: usize,
    far: Option<&FarGround<'_>>,
    rocks: Option<&crate::rock::Rocks>,
) -> Scattered {
    let mut out = Scattered::default();
    // Spawned placements and cards alone count toward their own limits
    let (mut spawned, mut cards) = (0, 0);
    let card_limit = IMPOSTOR_LIMIT.saturating_mul((limit / SCATTER_LIMIT).max(1));
    for (index, rule) in spec.scatter.iter().enumerate() {
        // Spawned trees against `limit` (a range's, once a tile, #1888),
        // cards alone against theirs, scaled for a range the same way
        let spawns = rule.spawns() && far.is_none();
        let room = if spawns {
            limit.saturating_sub(spawned)
        } else {
            card_limit.saturating_sub(cards)
        };
        let cap = rule.max.map_or(room, |m| (m as usize).min(room));
        let kept = place_rule(
            index,
            rule,
            tested,
            &surface,
            config,
            seed,
            cap,
            far,
            rocks.filter(|r| !r.is_empty()),
            &mut out.placements,
        );
        let n = kept.unwrap_or(0);
        if spawns {
            spawned += n;
        } else {
            cards += n;
        }
        if kept.is_some_and(|n| n >= cap) {
            out.capped.push(Capped {
                rule: rule.name.clone(),
                kept: cap,
                by_limit: rule.max.is_none_or(|m| m as usize > room),
            });
        }
    }
    out
}

/// One rule's placements, pushed onto `out`; how many, or `None` when the
/// rule can place nothing (no model, no room, a band that is empty).
#[allow(clippy::too_many_arguments)]
fn place_rule(
    index: usize,
    rule: &ScatterRule,
    tested: &Tested<'_>,
    surface: &Surface<'_>,
    config: &TerrainConfig,
    seed: u64,
    cap: usize,
    far: Option<&FarGround<'_>>,
    rocks: Option<&crate::rock::Rocks>,
    out: &mut Vec<Placement>,
) -> Option<usize> {
    let choices = rule.choices();
    let total_weight: f32 = choices.iter().map(|(_, w)| w).sum();
    let (width, depth) = (config.width, config.depth);
    if choices.is_empty()
        || cap == 0
        || !(rule.spacing > 0.0 && rule.density > 0.0 && width > 0.0 && depth > 0.0)
        || !tested.usable()
    {
        return None;
    }
    let cell = rule.spacing / std::f32::consts::SQRT_2;
    let columns = (width / cell).ceil() as u32;
    let rows = (depth / cell).ceil() as u32;
    let chance = rule.density * cell * cell;
    let bands = Bands {
        height_min: rule.height_min,
        height_max: rule.height_max,
        height_fade: rule.height_fade.clamp(0.0, 1.0),
        slope_min: rule.slope_min,
        slope_max: rule.slope_max,
    };
    let rule_seed = seed ^ name_hash(&rule.name);
    let noise = Perlin::new((rule_seed & 0xFFFF_FFFF) as u32);
    let layer = rule.layer.filter(|&l| l <= 3);
    let spacing2 = rule.spacing * rule.spacing;
    // The cells darts are thrown in: all, or on a far ring those within its
    // reach of the playable ground (#1944), each the same dart
    let (cols, rws) = match far {
        None => (0..columns, 0..rows),
        Some(far) => {
            let fp = far.footprint;
            let reach = far.reach_of(rule);
            let span = |lo: f32, hi: f32, n: u32| {
                let a = ((lo - reach) / cell).floor().max(0.0) as u32;
                let b = (((hi + reach) / cell).ceil().max(0.0) as u32).min(n);
                a.min(b)..b
            };
            (
                span(fp.min[0], fp.max[0], columns),
                span(fp.min[1], fp.max[1], rows),
            )
        }
    };
    let (c0, r0) = (cols.start, rws.start);
    let window = (cols.len(), rws.len());
    // Each cell's placement, if it has one, for the spacing test
    let mut taken: Vec<Option<[f32; 2]>> = vec![None; window.0 * window.1];
    let reach = (rule.spacing / cell).ceil() as i64;
    let thin = rule.impostor.map_or(0.0, |i| i.thin);
    let [lo, hi] = rule.scale;
    // How far a trunk keeps off rock (#2280): its rule's clearance and its
    // collider's radius at its scale
    let trunk = rule.collider.capsule().map_or(0.0, |(radius, _)| radius);
    let clearance = rule.rock_clearance.max(0.0);
    let mut kept = 0;

    for row in rws {
        for column in cols.clone() {
            let mut draws = cell_draws(rule_seed, column, row);
            let x = (column as f32 + draws.unit()) * cell;
            let z = (row as f32 + draws.unit()) * cell;
            let keep = draws.unit();
            let pick = draws.unit();
            let size = draws.unit();
            let turn = draws.unit();
            if x > width || z > depth {
                continue;
            }
            let (u, v) = (x / width, z / depth);
            // The ground the rule's tests read: the recipe's, or a far
            // ring's drawn surface off the playable ground (#1944)
            let (h, slope, off) = match far {
                None => (tested.height(u, v), tested.slope(u, v, config), 0.0),
                Some(far) => {
                    let off = far.footprint.distance(x, z);
                    if off <= 0.0 || off > far.reach_of(rule) {
                        continue;
                    }
                    let (Some(h), Some(slope)) =
                        (far.surface.height(x, z), far.surface.slope(x, z))
                    else {
                        continue;
                    };
                    (h / config.height_scale.max(f32::EPSILON), slope, off)
                }
            };
            let Some(mut weight) = bands.weight(h, slope) else {
                continue;
            };
            if let Some(layer) = layer {
                let share = tested.share(u, v, layer);
                if share < rule.layer_min {
                    continue;
                }
            }
            weight *= noise_factor(rule.noise_amount, rule.noise_scale, u, v, &noise);
            // Where the recipe grows it (#1989): no falloff, no change
            if !rule.falloff.is_empty() {
                weight *= falloff_factor(&rule.falloff, u, v);
            }
            if keep >= (chance * weight).min(1.0) {
                continue;
            }
            // Off the rock (#2280): it draws nothing, so with none near the
            // forest is the one it always was
            let scale = lo + (hi - lo) * size;
            if rocks.is_some_and(|rocks| rocks.keeps(x, z, clearance + trunk * scale)) {
                continue;
            }
            let (wc, wr) = ((column - c0) as i64, (row - r0) as i64);
            let crowded = (-reach..=reach).any(|dz| {
                (-reach..=reach).any(|dx| {
                    let (c, r) = (wc + dx, wr + dz);
                    if c < 0 || r < 0 || c >= window.0 as i64 || r >= window.1 as i64 {
                        return false;
                    }
                    taken[(r as usize) * window.0 + c as usize].is_some_and(|[px, pz]| {
                        let (ex, ez) = (px - x, pz - z);
                        ex * ex + ez * ez < spacing2
                    })
                })
            });
            if crowded {
                continue;
            }
            taken[wr as usize * window.0 + wc as usize] = Some([x, z]);
            let name = format!("{}_{column}_{row}", rule.name);
            // On a far ring, a card no camera on the playable ground draws
            // isn't placed; it still keeps its neighbours off, as it does
            // for a camera beside it, so the forest is the same forest
            if far.is_some_and(|far| !far.shown(rank_of(&name), thin, off, far_cut(rule))) {
                continue;
            }

            let mut at = pick * total_weight;
            let model = choices
                .iter()
                .find(|(_, w)| {
                    at -= w;
                    at < 0.0
                })
                .unwrap_or(choices.last().expect("not empty"))
                .0;
            let ground = match far {
                None => surface.sample(u, v) * config.height_scale,
                Some(_) => h * config.height_scale,
            };
            out.push(Placement {
                rule: index,
                name,
                model: model.to_string(),
                position: [x, ground - rule.sink * scale, z],
                yaw: turn * rule.yaw,
                scale,
            });
            kept += 1;
            if kept >= cap {
                return Some(kept);
            }
        }
    }
    Some(kept)
}

/// The surface a placement stands on: the heights the terrain is drawn
/// with, which its rules' tests ([`Tested`]) needn't read.
#[derive(Clone, Copy)]
enum Surface<'a> {
    /// A heightmap as drawn: a terrain's own (its rock carved in, #1988).
    Drawn(&'a Heightmap),
    /// A range's heights before its rock, carved where a placement reads
    /// them (#2304): each of the four samples under it set in as the whole
    /// range's carve sets it ([`crate::rock::Grid::carve`]), so a tile's
    /// tree stands where the whole range's does, to the bit, with no
    /// sample but those carved.
    Carved {
        heights: &'a Heightmap,
        grid: crate::rock::Grid,
        rocks: &'a crate::rock::Rocks,
    },
}

impl Surface<'_> {
    /// The normalized height at (u, v), bilinear between samples.
    fn sample(&self, u: f32, v: f32) -> f32 {
        match self {
            Surface::Drawn(heightmap) => heightmap.sample(u, v),
            Surface::Carved {
                heights,
                grid,
                rocks,
            } => {
                let n = heights.width as usize;
                heights.sample_with(u, v, |c, r, h| {
                    grid.carve(rocks, r as usize * n + c as usize, h)
                })
            }
        }
    }
}

/// Layer `layer`'s share (0 to 1) of the splat texel nearest (u, v).
fn splat_share(maps: &TerrainMaps, u: f32, v: f32, layer: u8) -> f32 {
    let res = maps.resolution as usize;
    let px = ((u * (res - 1) as f32).round() as usize).min(res - 1);
    let py = ((v * (res - 1) as f32).round() as usize).min(res - 1);
    maps.splat
        .get((py * res + px) * 4 + layer as usize)
        .map_or(0.0, |&w| w as f32 / 255.0)
}

/// Where a scatter rule's model is looked for (#1880): what `flint check`
/// and `flint gen --describe terrain_v1` say, and what [`model_asset`] does.
pub const MODEL_LOOKUP: &str = "a model written as a file (with its extension: `../models/pine.glb`) is looked for from the recipe's folder, as its layer textures are, then by the scene's search; a bare name (`pine`) is a `models/` file or a procgen spec's name, found by the scene's search";

/// The file beside the recipe at `recipe` that a model written as a file
/// names: `None` for a bare name (no extension) or an absolute path, which
/// the scene's search takes as written.
pub fn beside_recipe(name: &str, recipe: &Path) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.extension().is_none() || path.is_absolute() || path.has_root() {
        return None;
    }
    Some(recipe.parent().unwrap_or(Path::new("")).join(path))
}

/// The `model.asset` a placement of the model `name` writes, for the recipe
/// at `recipe` named from a scene in `scene_dir` ([`MODEL_LOOKUP`]): a
/// file the recipe's folder holds, as a path from the scene's folder
/// beginning `./` (which the loader's search takes as written), made as
/// the recipe's layer textures are ([`crate::source::from_scene_dir`]);
/// else `name`, which the scene's search finds as before.
pub fn model_asset(name: &str, recipe: &Path, scene_dir: &Path) -> String {
    match beside_recipe(name, recipe) {
        Some(file) if flint_core::vfs::is_file(&file) => {
            crate::source::from_scene_dir(&file, scene_dir)
        }
        _ => name.to_string(),
    }
}

/// Each model a recipe's rules name, as the `model.asset` its placements
/// write ([`model_asset`]). Empty ([`Default`]): every model as written.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelAssets(HashMap<String, String>);

impl ModelAssets {
    /// Every model of `spec`'s rules, for its recipe at `recipe` named from
    /// a scene in `scene_dir`.
    pub fn of(spec: &TerrainSpec, recipe: &Path, scene_dir: &Path) -> Self {
        let mut assets = HashMap::new();
        for rule in &spec.scatter {
            for (name, _) in rule.choices() {
                assets
                    .entry(name.to_string())
                    .or_insert_with(|| model_asset(name, recipe, scene_dir));
            }
        }
        Self(assets)
    }

    /// The `model.asset` for the model a rule writes as `name`.
    pub fn get<'a>(&'a self, name: &'a str) -> &'a str {
        self.0.get(name).map_or(name, String::as_str)
    }
}

/// What [`spawn`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spawned {
    /// The entities made, in the placements' order.
    pub ids: Vec<EntityId>,
    /// Placements whose name an entity already had: left out.
    pub taken_names: Vec<String>,
}

/// Each placement made an entity under `terrain` (named `terrain_name`):
/// its transform, model (its `model.asset` from `models`) and, with its
/// rule's `collider`, a static body and a capsule standing on the ground.
/// A rule with an `impostor` gives its trees a `lod` that dithers the mesh
/// away from `distance` to `distance + fade` (#1892), where the card takes
/// over; one whose trees are only cards (`impostor.mesh = false`) spawns
/// nothing.
pub fn spawn(
    world: &mut FlintWorld,
    terrain: EntityId,
    terrain_name: &str,
    spec: &TerrainSpec,
    placements: &[Placement],
    models: &ModelAssets,
) -> Spawned {
    let mut spawned = Spawned::default();
    for p in placements {
        let rule = spec.scatter.get(p.rule);
        if rule.is_some_and(|r| !r.spawns()) {
            continue;
        }
        let name = format!("{terrain_name}__{}", p.name);
        let Ok(id) = world.spawn(&name) else {
            spawned.taken_names.push(name);
            continue;
        };
        let _ = world.set_parent(id, terrain);
        let vec3 = |v: [f32; 3]| {
            toml::Value::Array(v.iter().map(|&c| toml::Value::Float(c as f64)).collect())
        };
        let table = |pairs: Vec<(&str, toml::Value)>| {
            toml::Value::Table(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
        };
        let _ = world.set_component(
            id,
            comp::TRANSFORM,
            table(vec![
                ("position", vec3(p.position)),
                ("rotation", vec3([0.0, p.yaw, 0.0])),
                ("scale", vec3([p.scale; 3])),
            ]),
        );
        let _ = world.set_component(
            id,
            comp::MODEL,
            table(vec![(
                "asset",
                toml::Value::String(models.get(&p.model).into()),
            )]),
        );
        if let Some(imp) = rule.and_then(|r| r.impostor) {
            let fade = imp.fade.max(0.0);
            let _ = world.set_component(
                id,
                "lod",
                table(vec![
                    (
                        "draw_distance",
                        toml::Value::Float((imp.distance + fade) as f64),
                    ),
                    ("fade", toml::Value::Float(fade as f64)),
                ]),
            );
        }
        let capsule = rule
            .and_then(|rule| rule.collider.capsule())
            .filter(|&(r, h)| r > 0.0 && h > 0.0);
        if let Some((radius, height)) = capsule {
            let _ = world.set_component(
                id,
                RIGIDBODY,
                table(vec![("body_type", toml::Value::String("static".into()))]),
            );
            let _ = world.set_component(
                id,
                COLLIDER,
                table(vec![
                    ("shape", toml::Value::String("capsule".into())),
                    ("size", vec3([radius * 2.0, height, radius * 2.0])),
                    ("offset", vec3([0.0, height * 0.5, 0.0])),
                ]),
            );
        }
        spawned.ids.push(id);
    }
    spawned
}

/// The terrain's scattered children (named `<terrain_name>__...`), with
/// everything under them: what a rebake removes before it spawns again.
pub fn scattered_children(
    world: &FlintWorld,
    terrain: EntityId,
    terrain_name: &str,
) -> Vec<EntityId> {
    let prefix = format!("{terrain_name}__");
    world
        .children(terrain)
        .iter()
        .copied()
        .filter(|&id| world.get_name(id).is_some_and(|n| n.starts_with(&prefix)))
        .collect()
}

/// A terrain's scatter, placed and spawned: what the bind, the ground
/// read and a rebake each do with a recipe. `None` when the terrain has no
/// recipe or its recipe no rule.
pub struct ScatterReport {
    pub scattered: Scattered,
    pub spawned: Spawned,
    /// The placing and spawning's time, in milliseconds.
    pub ms: f64,
}

impl ScatterReport {
    /// `scatter: pines 1840, rocks 212 in 14 ms`, for the load line.
    pub fn words(&self, spec: &TerrainSpec) -> String {
        let counts: Vec<String> = spec
            .scatter
            .iter()
            .enumerate()
            .map(|(i, rule)| {
                let at_max = self.scattered.capped.iter().any(|c| c.rule == rule.name);
                let note = if at_max { " (its max)" } else { "" };
                format!("{} {}{note}", rule.name, self.scattered.count_of(i))
            })
            .collect();
        format!("scatter: {} in {:.0} ms", counts.join(", "), self.ms)
    }
}

/// Whether any of `spec`'s rules keeps to a layer, so reads the splat.
pub fn reads_layers(spec: &TerrainSpec) -> bool {
    spec.scatter.iter().any(|rule| rule.layer.is_some())
}

/// The splat map `made`'s component names, decoded for its rules to test
/// (SkiMountain#10), found from `scene_dir` as the renderer finds it:
/// `None` when it names none, isn't made from a recipe, or no rule keeps to
/// a layer ([`reads_layers`]); `Some(None)`, warned, when it didn't read,
/// so no rule with a layer plants on it. A tile's splat is its range's
/// bake, which its rules test already.
pub fn drawn_splat(
    made: &crate::source::MadeTerrain,
    project: &flint_core::project::Project,
    scene_dir: &Path,
    name: &str,
) -> Option<Option<SplatWeights>> {
    let reads_file = matches!(made.splat, crate::source::SplatMap::File(_))
        && made
            .recipe
            .as_ref()
            .is_some_and(|r| reads_layers(&r.source.spec));
    reads_file.then(|| {
        made.splat.weights(project, scene_dir).unwrap_or_else(|e| {
            // Said where a player runs (`render` brings `tracing`)
            #[cfg(feature = "render")]
            tracing::warn!(
                "Terrain '{name}': its splat map didn't read ({e}): no scatter rule with a layer plants on it"
            );
            #[cfg(not(feature = "render"))]
            let _ = (e, name);
            None
        })
    })
}

/// What a terrain made from its recipe places, with no world (#1889: a
/// streamed tile's are placed on its worker, then spawned a share a frame):
/// [`place`]'s, or a tile's share of its range's. `None` when the terrain
/// has no recipe or its recipe no rule. The rules test the maps the
/// terrain is drawn with (SkiMountain#10): `drawn_splat` is the splat map
/// its component names, decoded ([`drawn_splat`]: `None` when it names
/// none or no rule keeps to a layer; `Some(None)` when it didn't read). A
/// tile tests its range's bake.
pub fn placed(
    made: &crate::source::MadeTerrain,
    drawn_splat: Option<Option<&SplatWeights>>,
) -> Option<Scattered> {
    let recipe = made.recipe.as_ref()?;
    let spec = &recipe.source.spec;
    if spec.scatter.is_empty() {
        return None;
    }
    flint_core::scope!("terrain::scatter");
    Some(match &made.tile {
        None => place_beside_rock(
            spec,
            &Tested::of(&recipe.maps, &made.heightmap, &made.config, drawn_splat),
            &made.heightmap,
            &made.config,
            recipe.seed,
            made.rocks.as_deref(),
        ),
        Some(tile) => tile_placements(spec, recipe, made, tile),
    })
}

/// [`place`] and [`spawn`] for a terrain made from its recipe, named from
/// a scene in `scene_dir` (its models are looked for from both), its rules
/// testing `drawn_splat` ([`placed`]).
pub fn scatter_made(
    world: &mut FlintWorld,
    terrain: EntityId,
    terrain_name: &str,
    made: &crate::source::MadeTerrain,
    scene_dir: &Path,
    drawn_splat: Option<Option<&SplatWeights>>,
) -> Option<ScatterReport> {
    let start = web_time::Instant::now();
    let scattered = placed(made, drawn_splat)?;
    let recipe = made.recipe.as_ref()?;
    let spec = &recipe.source.spec;
    let models = ModelAssets::of(spec, &recipe.source.path, scene_dir);
    let spawned = spawn(
        world,
        terrain,
        terrain_name,
        spec,
        &scattered.placements,
        &models,
    );
    Some(ScatterReport {
        scattered,
        spawned,
        ms: start.elapsed().as_secs_f64() * 1000.0,
    })
}

#[cfg(test)]
#[path = "scatter/rock_tests.rs"]
mod rock_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::{ScatterCollider, ScatterModel};

    /// A 64 m square, `res` texels a side, rising from 0 at x = 0 to 1 at
    /// x = 64, flat in z except a cliff band at x in 40..44.
    fn ramp(res: u32) -> (TerrainSpec, TerrainMaps, Heightmap, TerrainConfig) {
        let mut spec = TerrainSpec::default_spec("ramp");
        spec.geometry.width = 64.0;
        spec.geometry.depth = 64.0;
        spec.geometry.height_scale = 10.0;
        spec.geometry.resolution = res;
        let n = res as usize;
        let mut heights = vec![0.0; n * n];
        for z in 0..n {
            for x in 0..n {
                let t = x as f32 / (n - 1) as f32;
                // a gentle ramp, and a steep step between 0.62 and 0.69
                let h = if t < 0.625 {
                    t * 0.4
                } else if t < 0.6875 {
                    0.25 + (t - 0.625) / 0.0625 * 0.5
                } else {
                    0.75 + (t - 0.6875) * 0.8
                };
                heights[z * n + x] = h.min(1.0);
            }
        }
        let maps = TerrainMaps {
            heights: heights.clone(),
            splat: [255, 0, 0, 0].repeat(n * n),
            resolution: res,
            uncovered: 0,
            seed: 7,
        };
        let heightmap = Heightmap::from_raw(heights, res, res);
        let config = TerrainConfig {
            width: 64.0,
            depth: 64.0,
            height_scale: 10.0,
            ..Default::default()
        };
        (spec, maps, heightmap, config)
    }

    /// FNV-1a over every placement's name, rule, position, yaw and scale,
    /// to the bit.
    fn fingerprint(placements: &[Placement]) -> u64 {
        let mut h: u64 = 0xCBF2_9CE4_8422_2325;
        let mut eat = |bytes: &[u8]| {
            for b in bytes {
                h = (h ^ *b as u64).wrapping_mul(0x0000_0100_0000_01B3);
            }
        };
        for p in placements {
            eat(p.name.as_bytes());
            eat(&(p.rule as u32).to_le_bytes());
            for f in [p.position[0], p.position[1], p.position[2], p.yaw, p.scale] {
                eat(&f.to_bits().to_le_bytes());
            }
        }
        h
    }

    /// #1989's third done-when: a rule with no falloff plants tree for
    /// tree what it did before falloffs. The golden `terrain-forest`'s
    /// recipe (height band, fade, slope, noise) and a ramp's rule with a
    /// layer test, each pinned to the fingerprint main's code placed
    /// before #1989.
    #[test]
    fn a_rule_with_no_falloff_plants_what_it_did_before() {
        let text = include_str!("../../../goldens/scenes/forest.terrain.toml");
        let spec: TerrainSpec = toml::from_str(text).unwrap();
        let maps = crate::bake(&spec, 11);
        let heightmap = Heightmap::from_raw(maps.png_heights(), maps.resolution, maps.resolution);
        let config = TerrainConfig {
            width: 160.0,
            depth: 160.0,
            height_scale: 42.0,
            ..Default::default()
        };
        let forest = place(&spec, &Tested::bake(&maps), &heightmap, &config, 11).placements;
        assert_eq!(
            (forest.len(), fingerprint(&forest)),
            (FOREST_COUNT, FOREST_PRINT)
        );
        // #2280's second done-when: a recipe with no rock, or rock that
        // placed nothing, scatters tree for tree as before
        for rocks in [None, Some(&crate::rock::Rocks::default())] {
            let tested = Tested::bake(&maps);
            let beside = place_beside_rock(&spec, &tested, &heightmap, &config, 11, rocks);
            let beside = beside.placements;
            assert_eq!(
                (beside.len(), fingerprint(&beside)),
                (FOREST_COUNT, FOREST_PRINT)
            );
        }

        let (mut spec, maps, hm, config) = ramp(129);
        let mut rule = pines(0.3);
        rule.height_max = 0.9;
        rule.height_fade = 0.5;
        rule.slope_max = Some(0.6);
        rule.layer = Some(0);
        rule.noise_amount = 0.4;
        rule.scale = [0.8, 1.2];
        spec.scatter.push(rule);
        let ramp = place(&spec, &Tested::bake(&maps), &hm, &config, 5).placements;
        assert_eq!((ramp.len(), fingerprint(&ramp)), (RAMP_COUNT, RAMP_PRINT));
    }
    const FOREST_COUNT: usize = 391;
    const FOREST_PRINT: u64 = 3857497719140969330;
    const RAMP_COUNT: usize = 326;
    const RAMP_PRINT: u64 = 1581487199334021099;

    /// A flat 200 m square, `res` texels a side: every height and slope
    /// test passes in full, so only the falloffs shape the forest.
    fn flat(res: u32) -> (TerrainSpec, TerrainMaps, Heightmap, TerrainConfig) {
        let mut spec = TerrainSpec::default_spec("flat");
        spec.geometry.width = 200.0;
        spec.geometry.depth = 200.0;
        spec.geometry.resolution = res;
        let n = res as usize;
        let heights = vec![0.5; n * n];
        let maps = TerrainMaps {
            heights: heights.clone(),
            splat: [255, 0, 0, 0].repeat(n * n),
            resolution: res,
            uncovered: 0,
            seed: 7,
        };
        let config = TerrainConfig {
            width: 200.0,
            depth: 200.0,
            height_scale: 10.0,
            ..Default::default()
        };
        (spec, maps, Heightmap::from_raw(heights, res, res), config)
    }

    /// Trees a hectare in each ring `[r, r + step)` metres round the
    /// square's middle.
    fn by_ring(placements: &[Placement], step: f32, rings: usize) -> Vec<f32> {
        let mut counts = vec![0usize; rings];
        for p in placements {
            let d = ((p.position[0] - 100.0).powi(2) + (p.position[2] - 100.0).powi(2)).sqrt();
            if let Some(c) = counts.get_mut((d / step) as usize) {
                *c += 1;
            }
        }
        counts
            .iter()
            .enumerate()
            .map(|(i, &c)| {
                let (a, b) = (i as f32 * step, (i + 1) as f32 * step);
                c as f32 / (std::f32::consts::PI * (b * b - a * a)) * 10_000.0
            })
            .collect()
    }

    /// #1989's first done-when: a disc falloff plants a stand whole within
    /// its radius (20 m), fading over its width (40 m) to nothing 60 m out,
    /// counted ring by ring.
    #[test]
    fn a_disc_falloff_plants_a_stand_that_fades_over_its_width() {
        let (mut spec, maps, hm, config) = flat(129);
        let mut rule = pines(0.08);
        rule.falloff = vec![toml::from_str(
            "shape = \"radial\"\ncenter = [0.5, 0.5]\nradius = 0.1\nwidth = 0.2",
        )
        .unwrap()];
        let falloff = rule.falloff.clone();
        spec.scatter.push(rule);
        let p = place(&spec, &Tested::bake(&maps), &hm, &config, 3).placements;
        // 10 m rings: two whole, four fading, then none
        let ha = by_ring(&p, 10.0, 9);
        for (i, &density) in ha.iter().enumerate() {
            // The trees the falloff asks for in the ring: a dart kept at
            // 0.08 a m² times its shape, over the 2 m² dart cell, then the
            // spacing test (`kept_share`), summed over the ring a 10 cm
            // step at a time
            let expected: f32 = (0..100)
                .map(|k| {
                    let d = i as f32 * 10.0 + (k as f32 + 0.5) * 0.1;
                    let m = falloff_factor(&falloff, 0.5 + d / 200.0, 0.5);
                    kept_share(0.16 * m) / 2.0 * std::f32::consts::TAU * d * 0.1
                })
                .sum();
            let area = std::f32::consts::PI * (((i + 1) * (i + 1) - i * i) as f32) * 100.0;
            let counted = density * area / 10_000.0;
            assert!(
                (counted - expected).abs() <= 3.0 * expected.sqrt() + 1.0,
                "ring {i} ({}-{} m): {counted} trees, {expected} expected",
                i * 10,
                i * 10 + 10
            );
        }
        // Fading: the width's outer rings each thinner than the one inside
        for i in 4..6 {
            assert!(ha[i] < ha[i - 1], "ring {i}: {} after {}", ha[i], ha[i - 1]);
        }
        // Nothing past radius + width
        assert!(
            p.iter().all(|q| {
                let d = ((q.position[0] - 100.0).powi(2) + (q.position[2] - 100.0).powi(2)).sqrt();
                d < 60.0
            }),
            "a tree past 60 m"
        );
        assert_eq!(&ha[6..], &[0.0; 3]);
    }

    /// An `add` falloff raises the rule's density past its `density`: a
    /// stand three times as thick as the forest round it, which stands as
    /// the rule alone would there.
    #[test]
    fn an_add_falloff_makes_a_stand_denser_than_the_forest_round_it() {
        let (mut spec, maps, hm, config) = flat(129);
        let mut rule = pines(0.04);
        spec.scatter.push(rule.clone());
        let plain = place(&spec, &Tested::bake(&maps), &hm, &config, 3).placements;
        rule.falloff = vec![toml::from_str(
            "shape = \"radial\"\nradius = 0.1\nwidth = 0.05\nblend = \"add\"\namplitude = 2.0",
        )
        .unwrap()];
        spec.scatter[0] = rule;
        let stand = place(&spec, &Tested::bake(&maps), &hm, &config, 3).placements;
        let ha = by_ring(&stand, 20.0, 5);
        let three = kept_share(0.24) / kept_share(0.08);
        assert!(
            ha[0] > 0.85 * three * ha[3] && ha[0] < 1.15 * three * ha[3],
            "the stand {} a hectare, the forest round it {}",
            ha[0],
            ha[3]
        );
        // Past the falloff (30 m), the forest is the rule's own
        let round = by_ring(&plain, 20.0, 5);
        for i in 2..5 {
            assert!(
                (ha[i] - round[i]).abs() < 0.1 * round[i],
                "ring {i}: {} beside the stand, {} without it",
                ha[i],
                round[i]
            );
        }
    }

    /// Distance from (u, v) to the polyline `points`.
    fn to_line(points: &[[f32; 2]], u: f32, v: f32) -> f32 {
        points
            .windows(2)
            .map(|s| {
                let ([au, av], [bu, bv]) = (s[0], s[1]);
                let (eu, ev) = (bu - au, bv - av);
                let t = (((u - au) * eu + (v - av) * ev) / (eu * eu + ev * ev)).clamp(0.0, 1.0);
                ((u - au - t * eu).powi(2) + (v - av - t * ev).powi(2)).sqrt()
            })
            .fold(f32::INFINITY, f32::min)
    }

    /// #1989's second done-when: an inverted line falloff cuts a gap of
    /// its radius (4 m) through a stand, with no trunk in it: the route's
    /// way through. The stand round it stands again past radius + width.
    #[test]
    fn an_inverted_line_falloff_leaves_a_gap_of_its_radius() {
        let (mut spec, maps, hm, config) = flat(129);
        let line = [[0.1, 0.2], [0.5, 0.55], [0.9, 0.5]];
        let mut rule = pines(0.3);
        rule.falloff = vec![
            toml::from_str("shape = \"radial\"\nradius = 0.3\nwidth = 0.1").unwrap(),
            toml::from_str(
                "shape = \"line\"\npoints = [[0.1, 0.2], [0.5, 0.55], [0.9, 0.5]]\n\
                 radius = 0.02\nwidth = 0.01\ninvert = true",
            )
            .unwrap(),
        ];
        spec.scatter.push(rule);
        let p = place(&spec, &Tested::bake(&maps), &hm, &config, 9).placements;
        assert!(p.len() > 1500, "{}", p.len());
        let off: Vec<f32> = p
            .iter()
            .map(|q| to_line(&line, q.position[0] / 200.0, q.position[2] / 200.0))
            .collect();
        let nearest = off.iter().copied().fold(f32::INFINITY, f32::min);
        assert!(
            nearest >= 0.02,
            "a trunk {} m from the line",
            nearest * 200.0
        );
        // Either side of the gap, past its fade (6 m), the stand stands as
        // thick as it does further off: 4 m strips against the next 4 m
        let strip = |lo: f32| {
            off.iter()
                .filter(|&&d| (lo..lo + 0.02).contains(&d))
                .count()
        };
        let (beside, further) = (strip(0.03), strip(0.05));
        assert!(
            beside > 100 && beside as f32 > 0.8 * further as f32,
            "{beside} trees beside the gap, {further} further off"
        );
    }

    #[test]
    fn a_recipes_scatter_falloffs_parse_and_read_back_clean() {
        let text = "[meta]\nname = \"stand\"\n\n[[scatter]]\nname = \"pines\"\nmodel = \"pine\"\n\
                    \n[[scatter.falloff]]\nshape = \"radial\"\nradius = 0.1\nblend = \"add\"\namplitude = 2.0\n\
                    \n[[scatter.falloff]]\nshape = \"line\"\npoints = [[0.1, 0.5], [0.9, 0.5]]\nradius = 0.02\nwidth = 0.01\ninvert = true\n";
        let (spec, issues) = TerrainSpec::parse_checked(text).unwrap();
        assert!(issues.is_empty(), "{issues:?}");
        let f = &spec.scatter[0].falloff;
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].blend, FalloffBlend::Add);
        assert!(f[1].invert);
        // At the stand's middle, on the line: the gap wins
        assert_eq!(falloff_factor(f, 0.5, 0.5), 0.0);
        assert_eq!(falloff_factor(f, 0.5, 0.45), 3.0);
        assert_eq!(falloff_peak(f), 3.0);
        assert_eq!(falloff_factor(&[], 0.3, 0.7), 1.0);
    }

    /// `flint check` says a line with no points, a key no falloff reads,
    /// and a stand asked thicker than its spacing fits.
    #[test]
    fn check_names_a_falloff_that_does_nothing_or_asks_past_the_spacing() {
        let text = "[meta]\nname = \"stand\"\n\n[[scatter]]\nname = \"pines\"\nmodel = \"pine\"\n\
                    density = 0.2\nspacing = 2.0\n\
                    \n[[scatter.falloff]]\nshape = \"line\"\n\
                    \n[[scatter.falloff]]\nshape = \"radial\"\nblend = \"add\"\namplitude = 3.0\nraduis = 0.1\n";
        let (_, issues) = TerrainSpec::parse_checked(text).unwrap();
        let said = |path: &str| {
            issues
                .iter()
                .find(|i| i.path == path)
                .map(|i| i.message.clone())
                .unwrap_or_else(|| panic!("nothing at {path}: {issues:?}"))
        };
        assert!(said("scatter[0].falloff[0].points").contains("places nothing"));
        assert!(said("scatter[0].falloff[1].raduis").contains("radius"));
        // 0.2 raised to 0.8 a m², where one dart a 2 m² cell is 0.5
        assert!(said("scatter[0].falloff").contains("0.8"));
        assert_eq!(issues.len(), 3, "{issues:?}");
    }

    fn pines(density: f32) -> ScatterRule {
        let mut rule: ScatterRule = toml::from_str(&format!(
            "name = \"pines\"\nmodel = \"pine\"\ndensity = {density}"
        ))
        .unwrap();
        rule.spacing = 2.0;
        rule
    }

    #[test]
    fn the_same_recipe_places_the_same_trees_and_another_seed_others() {
        let (mut spec, maps, hm, config) = ramp(65);
        spec.scatter.push(pines(0.05));
        let a = place(&spec, &Tested::bake(&maps), &hm, &config, 7);
        let b = place(&spec, &Tested::bake(&maps), &hm, &config, 7);
        let c = place(&spec, &Tested::bake(&maps), &hm, &config, 8);
        assert!(a.placements.len() > 50, "{}", a.placements.len());
        assert_eq!(a, b);
        assert_ne!(a.placements, c.placements);
    }

    #[test]
    fn no_two_placements_are_closer_than_the_spacing() {
        let (mut spec, maps, hm, config) = ramp(65);
        let mut rule = pines(10.0);
        rule.spacing = 3.0;
        spec.scatter.push(rule);
        let p = place(&spec, &Tested::bake(&maps), &hm, &config, 1).placements;
        assert!(p.len() > 150, "{}", p.len());
        for (i, a) in p.iter().enumerate() {
            for b in &p[i + 1..] {
                let d = ((a.position[0] - b.position[0]).powi(2)
                    + (a.position[2] - b.position[2]).powi(2))
                .sqrt();
                assert!(d >= 3.0, "{} and {} are {d} m apart", a.name, b.name);
            }
        }
    }

    #[test]
    fn the_forest_thins_with_height_and_keeps_off_the_cliff() {
        let (mut spec, maps, hm, config) = ramp(129);
        let mut rule = pines(0.2);
        rule.height_max = 0.9;
        rule.height_fade = 0.9;
        // The cliff's rise over run is 5 m over 4 m; the ramp's under 0.1
        rule.slope_max = Some(0.6);
        spec.scatter.push(rule);
        let p = place(&spec, &Tested::bake(&maps), &hm, &config, 3).placements;
        let count_in = |lo: f32, hi: f32| {
            p.iter()
                .filter(|q| q.position[0] >= lo && q.position[0] < hi)
                .count()
        };
        let low = count_in(0.0, 16.0);
        let mid = count_in(16.0, 32.0);
        assert!(low > mid, "low {low}, mid {mid}");
        assert_eq!(count_in(40.5, 43.5), 0, "trees on the cliff");
        // Every tree stands on the drawn surface
        for q in &p {
            let ground = hm.sample(q.position[0] / 64.0, q.position[2] / 64.0) * 10.0;
            assert!((q.position[1] - ground).abs() < 1e-5);
        }
    }

    #[test]
    fn a_layer_rule_keeps_to_its_layer() {
        let (mut spec, mut maps, hm, config) = ramp(65);
        // Layer 1 on the half z > 32
        let n = 65;
        for z in 33..n {
            for x in 0..n {
                let i = (z * n + x) * 4;
                maps.splat[i..i + 4].copy_from_slice(&[0, 255, 0, 0]);
            }
        }
        let mut rule = pines(0.2);
        rule.layer = Some(1);
        spec.scatter.push(rule);
        let p = place(&spec, &Tested::bake(&maps), &hm, &config, 3).placements;
        assert!(!p.is_empty());
        assert!(p.iter().all(|q| q.position[2] > 32.0));
    }

    /// A scene's own maps over a flat, all-layer-0 bake (SkiMountain#10):
    /// a heightmap 33 x 65 samples (not square, not the bake's size) that is
    /// flat for z < 32 and pitched at rise over run 0.5 below, and a splat
    /// map 16 x 32 texels that is layer 3 for x < 32 m.
    fn drawn_over_flat_bake() -> (
        TerrainSpec,
        TerrainMaps,
        Heightmap,
        SplatWeights,
        TerrainConfig,
    ) {
        let (spec, mut maps, _, mut config) = ramp(65);
        maps.heights.iter_mut().for_each(|h| *h = 0.0);
        let (w, d) = (33u32, 65u32);
        let heights = (0..d)
            .flat_map(|row| {
                let z = row as f32 / (d - 1) as f32 * 64.0;
                // 0.5 m a metre below z = 32, as a share of height_scale 16
                (0..w).map(move |_| ((z - 32.0).max(0.0) * 0.5) / 16.0)
            })
            .collect();
        let drawn = Heightmap::from_raw(heights, w, d);
        config.height_scale = 16.0;
        config.heightmap_path = "drawn.png".into();
        let (sw, sh) = (16u32, 32u32);
        let rgba = (0..sh)
            .flat_map(|_| {
                (0..sw).flat_map(move |col| {
                    if col < sw / 2 {
                        [0, 0, 0, 255]
                    } else {
                        [255, 0, 0, 0]
                    }
                })
            })
            .collect();
        let splat = SplatWeights::new(sw, sh, rgba).unwrap();
        (spec, maps, drawn, splat, config)
    }

    #[test]
    fn a_rule_tests_the_heightmap_and_splat_map_a_scene_draws_in_the_bakes_place() {
        let (mut spec, maps, drawn, splat, config) = drawn_over_flat_bake();
        let mut rule = pines(0.3);
        rule.layer = Some(3);
        rule.slope_min = Some(0.3);
        spec.scatter.push(rule);

        // The bake is flat and all layer 0: nothing passes there
        let on_bake = place(&spec, &Tested::bake(&maps), &drawn, &config, 4);
        assert!(
            on_bake.placements.is_empty(),
            "{}",
            on_bake.placements.len()
        );

        // The drawn maps: the forest stands on the pitch, on layer 3
        let tested = Tested::of(&maps, &drawn, &config, Some(Some(&splat)));
        let p = place(&spec, &tested, &drawn, &config, 4).placements;
        assert!(p.len() > 40, "{}", p.len());
        for q in &p {
            let [x, y, z] = q.position;
            assert!(x < 32.5, "{} off its layer at x {x}", q.name);
            assert!(z > 31.0, "{} on the flat at z {z}", q.name);
            let ground = drawn.sample(x / 64.0, z / 64.0) * 16.0;
            assert!(
                (y - ground).abs() < 1e-4,
                "{} at y {y}, ground {ground}",
                q.name
            );
        }
        // Each side of the lane edge and the break of slope has trees
        assert!(p.iter().any(|q| q.position[0] < 8.0));
        assert!(p.iter().any(|q| q.position[0] > 24.0));
        assert!(p.iter().any(|q| q.position[2] > 56.0));

        // A splat map that didn't read plants no layer rule
        let unread = Tested::of(&maps, &drawn, &config, Some(None));
        assert!(place(&spec, &unread, &drawn, &config, 4)
            .placements
            .is_empty());
    }

    #[test]
    fn a_terrain_that_names_no_maps_of_its_own_tests_its_bake_tree_for_tree() {
        let (mut spec, maps, hm, config) = ramp(65);
        let mut rule = pines(0.2);
        rule.slope_max = Some(0.6);
        rule.layer = Some(0);
        spec.scatter.push(rule);
        let bake = place(&spec, &Tested::bake(&maps), &hm, &config, 9);
        let own = place(
            &spec,
            &Tested::of(&maps, &hm, &config, None),
            &hm,
            &config,
            9,
        );
        assert!(!bake.placements.is_empty());
        assert_eq!(bake, own);
    }

    #[test]
    fn one_rules_edit_moves_no_other_rules_trees_and_max_caps() {
        let (mut spec, maps, hm, config) = ramp(65);
        spec.scatter.push(pines(0.05));
        let mut rocks = pines(0.02);
        rocks.name = "rocks".into();
        rocks.model = None;
        rocks.models = vec![
            ScatterModel::Name("rock_a".into()),
            ScatterModel::Weighted {
                asset: "rock_b".into(),
                weight: 3.0,
            },
        ];
        spec.scatter.push(rocks);
        let before = place(&spec, &Tested::bake(&maps), &hm, &config, 5);
        spec.scatter[0].density = 0.2;
        let after = place(&spec, &Tested::bake(&maps), &hm, &config, 5);
        let rocks_of = |s: &Scattered| -> Vec<Placement> {
            s.placements
                .iter()
                .filter(|p| p.rule == 1)
                .cloned()
                .collect()
        };
        assert_eq!(rocks_of(&before), rocks_of(&after));
        let r = rocks_of(&after);
        let b = r.iter().filter(|p| p.model == "rock_b").count();
        assert!(b > r.len() / 2, "{b} of {}", r.len());

        spec.scatter[0].max = Some(10);
        let capped = place(&spec, &Tested::bake(&maps), &hm, &config, 5);
        assert_eq!(capped.count_of(0), 10);
        assert_eq!(
            capped.capped,
            vec![Capped {
                rule: "pines".to_string(),
                kept: 10,
                by_limit: false
            }]
        );
    }

    /// An impostor rule's trees carry the handover (#1892): a `lod` whose
    /// draw distance is where the card has taken over and whose fade is
    /// the band; a rule of cards alone spawns nothing, and its count
    /// isn't the terrain's spawn limit's.
    #[test]
    fn an_impostor_rules_trees_hand_over_and_cards_alone_spawn_nothing() {
        let (mut spec, maps, hm, config) = ramp(33);
        let mut near = pines(0.05);
        near.impostor = Some(crate::spec::ScatterImpostor {
            distance: 300.0,
            fade: 40.0,
            mesh: true,
            thin: 0.0,
            tile: 0.0,
        });
        let mut far = pines(0.05);
        far.name = "far".into();
        far.impostor = Some(crate::spec::ScatterImpostor {
            mesh: false,
            ..Default::default()
        });
        spec.scatter.push(near);
        spec.scatter.push(far);
        let placed = place(&spec, &Tested::bake(&maps), &hm, &config, 2);
        assert!(placed.count_of(0) > 0 && placed.count_of(1) > 0);
        let mut world = FlintWorld::new();
        let hill = world.spawn("hill").unwrap();
        let spawned = spawn(
            &mut world,
            hill,
            "hill",
            &spec,
            &placed.placements,
            &ModelAssets::default(),
        );
        assert_eq!(
            spawned.ids.len(),
            placed.count_of(0),
            "cards alone spawn nothing"
        );
        let lod = world.view(spawned.ids[0], "lod");
        assert_eq!(lod.f32("draw_distance", 0.0), 340.0);
        assert_eq!(lod.f32("fade", 0.0), 40.0);
        assert!(!spec.scatter[1].spawns() && spec.scatter[0].spawns());
    }

    #[test]
    fn cards_alone_count_toward_their_own_limit() {
        let (mut spec, maps, hm, config) = ramp(65);
        let mut spawned = pines(10.0);
        spawned.max = Some(30);
        let mut cards = pines(10.0);
        cards.name = "cards".into();
        cards.impostor = Some(crate::spec::ScatterImpostor {
            mesh: false,
            ..Default::default()
        });
        spec.scatter.push(spawned);
        spec.scatter.push(cards);
        let placed = place(&spec, &Tested::bake(&maps), &hm, &config, 4);
        // The cards rule isn't stopped by what the first spawned
        assert_eq!(placed.count_of(0), 30);
        assert!(placed.count_of(1) > 30, "{}", placed.count_of(1));
        const { assert!(IMPOSTOR_LIMIT > SCATTER_LIMIT) };
    }

    #[test]
    fn a_spawned_tree_is_the_terrains_child_with_a_capsule_on_the_ground() {
        let (mut spec, maps, hm, config) = ramp(33);
        let mut rule = pines(0.05);
        rule.collider = ScatterCollider::Capsule {
            radius: 0.3,
            height: 6.0,
        };
        spec.scatter.push(rule);
        let placed = place(&spec, &Tested::bake(&maps), &hm, &config, 2);
        let mut world = FlintWorld::new();
        let hill = world.spawn("hill").unwrap();
        let spawned = spawn(
            &mut world,
            hill,
            "hill",
            &spec,
            &placed.placements,
            &ModelAssets::default(),
        );
        assert_eq!(spawned.ids.len(), placed.placements.len());
        let id = spawned.ids[0];
        assert_eq!(world.get_parent(id), Some(hill));
        assert!(world.get_name(id).unwrap().starts_with("hill__pines_"));
        let col = world.view(id, COLLIDER);
        assert_eq!(col.str("shape", ""), "capsule");
        assert_eq!(col.vec3("size", [0.0; 3]), [0.6, 6.0, 0.6]);
        assert_eq!(col.vec3("offset", [0.0; 3]), [0.0, 3.0, 0.0]);
        assert_eq!(world.view(id, comp::MODEL).str("asset", ""), "pine");
        assert_eq!(
            scattered_children(&world, hill, "hill").len(),
            spawned.ids.len()
        );
        // Again: every name is taken, nothing is made twice
        let again = spawn(
            &mut world,
            hill,
            "hill",
            &spec,
            &placed.placements,
            &ModelAssets::default(),
        );
        assert!(again.ids.is_empty());
        assert_eq!(again.taken_names.len(), placed.placements.len());
    }
}
