//! Terrain spec format — `.terrain.toml` parsing and serialization

use flint_core::vfs;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Top-level terrain specification
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainSpec {
    pub meta: MetaConfig,
    #[serde(default)]
    pub seed: SeedConfig,
    #[serde(default)]
    pub geometry: GeometryConfig,
    #[serde(default)]
    pub textures: TextureConfig,
    #[serde(default)]
    pub height_layers: Vec<HeightLayer>,
    #[serde(default)]
    pub splat_rules: Vec<SplatRule>,
    #[serde(default)]
    pub splat: SplatConfig,
    /// `[grass]`: the grass package's table (#1863), carried as written.
    /// The terrain reads none of it: the grass package's `[with.terrain]`
    /// part grows the terrain's grass from it, and `flint check` holds its
    /// keys to the `grass.*` fields that part adds to the terrain's schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grass: Option<toml::Table>,
    /// What grows on the ground (#1825): trees and rocks placed by the
    /// splat rules' height and slope tests and by layer, spawned as the
    /// terrain's children at its bind ([`crate::scatter`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scatter: Vec<ScatterRule>,
    /// Rock set into the ground (#1988): cliffs, ledges, slots and fins a
    /// heightfield can't draw, laid along lines of map points
    /// ([`crate::rock`]). Placed after the bake, as scatter is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rock: Vec<crate::rock::RockRule>,
}

/// One `[[scatter]]` rule (#1825): a model (or a few, weighted) placed over
/// the terrain where its height, slope and layer allow, no two closer than
/// `spacing`. Its `name` and the terrain's seed decide every placement, so
/// a scene places the same trees every load and an edit to one rule moves
/// no other rule's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScatterRule {
    /// The rule's name: its seed, and its placements' names
    /// (`<terrain>__<name>_<column>_<row>`).
    pub name: String,
    /// The model each placement draws: a bare name (`pine`) as a
    /// `model.asset`, or a file from the recipe's folder
    /// (`../models/pine.glb`; [`crate::scatter::MODEL_LOOKUP`], #1880).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Several models, each a name or `{ asset, weight }`, picked by weight.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ScatterModel>,
    /// Placements a square metre where every test passes in full (a
    /// fading test thins it); capped by what `spacing` lets fit.
    #[serde(default = "default_density")]
    pub density: f32,
    /// No two placements of the rule closer than this, in metres.
    #[serde(default = "default_spacing")]
    pub spacing: f32,
    /// The height band, normalized as a splat rule's (0 the lowest texel,
    /// 1 the summit).
    #[serde(default)]
    pub height_min: f32,
    #[serde(default = "default_1f32")]
    pub height_max: f32,
    /// How much of the band, from each end that isn't 0 or 1, the density
    /// fades over: 0.1 (a splat rule's edge) gives a sharp treeline, 0.5 a
    /// forest that thins all the way up.
    #[serde(default = "default_height_fade")]
    pub height_fade: f32,
    /// Slope limits, rise over run, fading as a splat rule's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slope_min: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slope_max: Option<f32>,
    /// The splat layer (0 to 3) the ground must be painted, at least
    /// `layer_min` of its weight. Unset: any layer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<u8>,
    #[serde(default = "default_layer_min")]
    pub layer_min: f32,
    /// Noise over the density (clumps and glades), as a splat rule's.
    #[serde(default)]
    pub noise_amount: f32,
    #[serde(default = "default_4f32")]
    pub noise_scale: f32,
    /// Where the rule grows by design (#1989): `[[scatter.falloff]]` tables,
    /// each a falloff as the heights' (`shape`, `center`, `radius`, `width`,
    /// `curve`, `invert`, a line's `points`), in map coordinates, run in
    /// order on a factor of the rule's `density` that starts at 1. `sink`
    /// (the default) and `multiply` multiply it by the shape: a stand that
    /// fades to nothing over its `width`, or, inverted, a gap through one
    /// (an inverted `line` is a route's way through, no trunk within its
    /// `radius`). `add` raises it by the shape times `amplitude`: a stand
    /// denser than the forest round it. `spacing` still caps what fits.
    /// None: the rule's density everywhere its tests pass.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub falloff: Vec<FalloffLayer>,
    /// The uniform scale, picked between the two.
    #[serde(default = "default_scale")]
    pub scale: [f32; 2],
    /// Turned about Y by up to this many degrees (360: any way).
    #[serde(default = "default_yaw")]
    pub yaw: f32,
    /// Sunk into the ground this many metres, so a trunk on a slope shows
    /// no gap under its downhill side.
    #[serde(default)]
    pub sink: f32,
    /// A static collider on each placement: `{ radius, height }` (a
    /// capsule standing on the ground, in the model's metres, scaled with
    /// it), or `false` (the default) for none.
    #[serde(default)]
    pub collider: ScatterCollider,
    /// Metres of snow kept between a trunk (its collider's radius, when it
    /// has one) and the recipe's `[[rock]]` (#2280): no placement stands in
    /// a piece, in the way between a wall's line and its face (a slot, a
    /// shelf), or within this of either. 0 lets a tree stand against a face.
    #[serde(default = "default_rock_clearance")]
    pub rock_clearance: f32,
    /// At most this many placements: the rest are left out (a terrain
    /// places at most [`crate::scatter::SCATTER_LIMIT`], warned).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
    /// Past a distance each placement draws as its impostor (#1892): a
    /// card baked from the model, all of a kind in one draw. `None`: a mesh
    /// at every distance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impostor: Option<ScatterImpostor>,
}

/// A scatter rule's `impostor` (#1892): `{ distance, fade, mesh }`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ScatterImpostor {
    /// Metres from the camera to a tree's origin where its card starts to
    /// take over from its mesh (times the renderer's draw-distance scale).
    #[serde(default = "default_impostor_distance")]
    pub distance: f32,
    /// Metres over which the two trade pixels (a dither), so neither pops:
    /// past `distance + fade` the tree is its card alone.
    #[serde(default = "default_impostor_fade")]
    pub fade: f32,
    /// `false`: the trees are only ever cards, with no entity, mesh or
    /// collider: a forest on far hillsides no one reaches, which a terrain
    /// places up to [`crate::scatter::IMPOSTOR_LIMIT`] of, past
    /// [`crate::scatter::SCATTER_LIMIT`]'s count.
    #[serde(default = "default_true")]
    pub mesh: bool,
    /// Past this many metres from the camera the cards thin out (#1892,
    /// grass's rule): a tree is kept while its rank is under `thin /
    /// distance`, shrinking away as it goes, and the ones left widen (up to
    /// 1.5 times) to cover the ground they did. 0, the default: never.
    #[serde(default)]
    pub thin: f32,
    /// Past this many metres from the camera to a tile's centre (#1936) a
    /// square of ground's trees are one proxy, a canopy laid over their
    /// crowns, so the far forest costs the same however many trees it
    /// holds; the cards give way to it a tile at a time over a quarter of
    /// this again. A far ring grows such a rule's forest as canopy to the
    /// horizon, from the rule's density with no placement. 0, the default:
    /// never.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tile: f32,
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

impl Default for ScatterImpostor {
    fn default() -> Self {
        Self {
            distance: default_impostor_distance(),
            fade: default_impostor_fade(),
            mesh: true,
            thin: 0.0,
            tile: 0.0,
        }
    }
}

fn default_impostor_distance() -> f32 {
    250.0
}

fn default_impostor_fade() -> f32 {
    40.0
}

fn default_true() -> bool {
    true
}

impl ScatterRule {
    /// Whether its placements are spawned as entities: not when they are
    /// only cards (`impostor.mesh = false`).
    pub fn spawns(&self) -> bool {
        self.impostor.is_none_or(|i| i.mesh)
    }
}

/// One of a scatter rule's `models`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ScatterModel {
    /// `"pine"`: weight 1.
    Name(String),
    /// `{ asset = "pine_tall", weight = 2 }`.
    Weighted {
        asset: String,
        #[serde(default = "default_1f32")]
        weight: f32,
    },
}

impl ScatterModel {
    pub fn asset(&self) -> &str {
        match self {
            Self::Name(name) => name,
            Self::Weighted { asset, .. } => asset,
        }
    }
    pub fn weight(&self) -> f32 {
        match self {
            Self::Name(_) => 1.0,
            Self::Weighted { weight, .. } => *weight,
        }
    }
}

/// A scatter rule's `collider`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ScatterCollider {
    /// `false` (or `true`, which needs a size and so is refused).
    Switch(bool),
    /// `{ radius = 0.3, height = 6 }`: a capsule from the ground up.
    Capsule { radius: f32, height: f32 },
}

impl Default for ScatterCollider {
    fn default() -> Self {
        Self::Switch(false)
    }
}

impl ScatterCollider {
    /// The capsule's radius and height, when the rule has one.
    pub fn capsule(self) -> Option<(f32, f32)> {
        match self {
            Self::Capsule { radius, height } => Some((radius, height)),
            Self::Switch(_) => None,
        }
    }
}

impl ScatterRule {
    /// Every model the rule draws, with its weight: `model`, then `models`.
    pub fn choices(&self) -> Vec<(&str, f32)> {
        self.model
            .iter()
            .map(|m| (m.as_str(), 1.0))
            .chain(self.models.iter().map(|m| (m.asset(), m.weight())))
            .filter(|(_, w)| *w > 0.0)
            .collect()
    }
}

fn default_density() -> f32 {
    0.01
}
fn default_spacing() -> f32 {
    2.0
}
fn default_height_fade() -> f32 {
    0.1
}
/// A skier's width of snow along a face: a traverse at a wall's foot stays
/// open.
fn default_rock_clearance() -> f32 {
    2.0
}
fn default_layer_min() -> f32 {
    0.5
}
fn default_scale() -> [f32; 2] {
    [1.0, 1.0]
}
fn default_yaw() -> f32 {
    360.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetaConfig {
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
}

fn default_version() -> String {
    "1.0.0".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeedConfig {
    #[serde(default = "default_seed_mode")]
    pub mode: SeedMode,
    #[serde(default = "default_seed_value")]
    pub value: u64,
}

impl Default for SeedConfig {
    fn default() -> Self {
        Self {
            mode: SeedMode::Fixed,
            value: 42,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SeedMode {
    Fixed,
    Random,
}

fn default_seed_mode() -> SeedMode {
    SeedMode::Fixed
}

fn default_seed_value() -> u64 {
    42
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeometryConfig {
    #[serde(default = "default_256f")]
    pub width: f32,
    #[serde(default = "default_256f")]
    pub depth: f32,
    #[serde(default = "default_50f")]
    pub height_scale: f32,
    #[serde(default = "default_256u")]
    pub resolution: u32,
    #[serde(default = "default_64u")]
    pub chunk_resolution: u32,
    /// A range cut in tiles (#1888): the recipe is baked whole, `width` by
    /// `depth` at `resolution`, then cut `tiles` x `tiles`, each a terrain
    /// of its own that names its place (`tile = [column, row]`). Tiles
    /// share their edge's samples, so `resolution - 1` must divide by it.
    /// Unset: one terrain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tiles: Option<u32>,
}

impl GeometryConfig {
    /// The tiles a side the range is cut in: 1 for a recipe of one terrain.
    pub fn tiles(&self) -> u32 {
        self.tiles.unwrap_or(1).max(1)
    }
}

impl Default for GeometryConfig {
    fn default() -> Self {
        Self {
            width: 256.0,
            depth: 256.0,
            height_scale: 50.0,
            resolution: 256,
            chunk_resolution: 64,
            tiles: None,
        }
    }
}

fn default_256f() -> f32 {
    256.0
}
fn default_50f() -> f32 {
    50.0
}
fn default_256u() -> u32 {
    256
}
fn default_64u() -> u32 {
    64
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextureConfig {
    #[serde(default = "default_texture_tile")]
    pub texture_tile: f32,
    #[serde(default)]
    pub metallic: f32,
    #[serde(default = "default_roughness")]
    pub roughness: f32,
    #[serde(default)]
    pub layers: TextureLayers,
}

impl Default for TextureConfig {
    fn default() -> Self {
        Self {
            texture_tile: 16.0,
            metallic: 0.0,
            roughness: 0.85,
            layers: TextureLayers::default(),
        }
    }
}

fn default_texture_tile() -> f32 {
    16.0
}
fn default_roughness() -> f32 {
    0.85
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TextureLayers {
    pub layer0: Option<TextureLayer>,
    pub layer1: Option<TextureLayer>,
    pub layer2: Option<TextureLayer>,
    pub layer3: Option<TextureLayer>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TextureLayer {
    pub path: String,
    #[serde(default)]
    pub label: String,
    /// The layer's tangent-space normal map (#1823), from the spec's
    /// folder: green up (OpenGL's, glTF's), sampled linear.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal: Option<String>,
    /// The layer's own roughness (#1823); unset, `[textures] roughness`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f32>,
    /// Sample the layer from all three world axes (#1823), so it doesn't
    /// stretch on a cliff; unset or false, from above only. An `Option`
    /// so a written `false` is read back, not reported unread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triplanar: Option<bool>,
    /// How much the layer glitters in the sun (#2425): 0 none, 1
    /// a sunlit snow's worth of crystals flashing; unset, none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sparkle: Option<f32>,
}

/// A procedural height generation layer
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum HeightLayer {
    Noise(NoiseLayer),
    Flatten(FlattenLayer),
    Erosion(ErosionLayer),
    Falloff(FalloffLayer),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoiseLayer {
    #[serde(default = "default_noise_type")]
    pub noise_type: NoiseType,
    #[serde(default = "default_6u")]
    pub octaves: u32,
    #[serde(default = "default_2f")]
    pub frequency: f64,
    #[serde(default = "default_2f")]
    pub lacunarity: f64,
    #[serde(default = "default_half")]
    pub persistence: f64,
    #[serde(default = "default_1f")]
    pub amplitude: f64,
    #[serde(default)]
    pub blend: BlendMode,
    /// Where the noise lies before it blends (#1695): its raw range
    /// ([`NoiseType::raw_range`]) mapped linearly onto `[from, to]` and held
    /// there, then scaled by `amplitude`. `None` blends the raw, signed
    /// values, which is what `add` wants and what `multiply` by a perlin
    /// layer must not have: a negative multiplier turns the land upside
    /// down. `[1.0, 0.0]` inverts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<[f64; 2]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoiseType {
    Perlin,
    Simplex,
    Value,
    Ridged,
}

impl NoiseType {
    /// The values a noise layer of this type lies in before `range` and
    /// `amplitude`: perlin, simplex and value are signed, ridged
    /// (`1 - |perlin|`) is not. Octaves don't widen it, since the sum is
    /// divided by the octaves' total weight. A test samples each type and
    /// holds every sample inside.
    pub fn raw_range(self) -> [f64; 2] {
        match self {
            Self::Perlin | Self::Simplex | Self::Value => [-1.0, 1.0],
            Self::Ridged => [0.0, 1.0],
        }
    }
}

fn default_noise_type() -> NoiseType {
    NoiseType::Perlin
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlendMode {
    #[default]
    Add,
    Multiply,
    Max,
    Min,
    Overlay,
}

fn default_6u() -> u32 {
    6
}
fn default_2f() -> f64 {
    2.0
}
fn default_half() -> f64 {
    0.5
}
fn default_1f() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlattenLayer {
    #[serde(default = "default_flatten_height")]
    pub height: f64,
    #[serde(default = "default_flatten_falloff")]
    pub falloff: f64,
    #[serde(default)]
    pub mode: FlattenMode,
}

fn default_flatten_height() -> f64 {
    0.1
}
fn default_flatten_falloff() -> f64 {
    0.05
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FlattenMode {
    #[default]
    Below,
    Above,
}

/// Wear on the heights so far. Thermal reads `iterations` and `talus_angle`;
/// hydraulic reads `rainfall`, `radius` and `rain_min_height` (#1693).
/// `strength` is both kinds'. It writes only its kind's keys, so a saved
/// spec says nothing the bake won't read, and [`ErosionLayer::kind_issues`]
/// names a key set for the other kind.
#[derive(Debug, Clone, Deserialize)]
pub struct ErosionLayer {
    #[serde(default)]
    pub kind: ErosionKind,
    /// Thermal: passes over the whole map.
    #[serde(default = "default_erosion_iterations")]
    pub iterations: u32,
    /// Thermal: the steepest slope left alone.
    #[serde(default = "default_talus")]
    pub talus_angle: f64,
    /// Thermal: the share of the excess each pass moves. Hydraulic: how fast
    /// a droplet picks up soil (0.3 is the classic droplet model's rate).
    #[serde(default = "default_erosion_strength")]
    pub strength: f64,
    /// Hydraulic: droplets rained for each texel of the map, so one value
    /// wears a 256² map and a 2048² one alike. 1.0 rains one per texel.
    #[serde(default = "default_rainfall")]
    pub rainfall: f64,
    /// Hydraulic: the radius in texels a droplet erodes over.
    #[serde(default = "default_erosion_radius")]
    pub radius: f64,
    /// Hydraulic: droplets start only where the height is at least this,
    /// in the heights' units so far (as `flatten`'s `height`), so the rain
    /// falls on the land and not the sea floor. Unset: anywhere.
    #[serde(default)]
    pub rain_min_height: Option<f64>,
}

impl Default for ErosionLayer {
    fn default() -> Self {
        Self {
            kind: ErosionKind::default(),
            iterations: default_erosion_iterations(),
            talus_angle: default_talus(),
            strength: default_erosion_strength(),
            rainfall: default_rainfall(),
            radius: default_erosion_radius(),
            rain_min_height: None,
        }
    }
}

impl Serialize for ErosionLayer {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut out = s.serialize_struct("ErosionLayer", 5)?;
        out.serialize_field("kind", &self.kind)?;
        match self.kind {
            ErosionKind::Thermal => {
                out.serialize_field("iterations", &self.iterations)?;
                out.serialize_field("talus_angle", &self.talus_angle)?;
            }
            ErosionKind::Hydraulic => {
                out.serialize_field("rainfall", &self.rainfall)?;
                out.serialize_field("radius", &self.radius)?;
                match self.rain_min_height {
                    Some(h) => out.serialize_field("rain_min_height", &h)?,
                    None => out.skip_field("rain_min_height")?,
                }
            }
        }
        out.serialize_field("strength", &self.strength)?;
        out.end()
    }
}

impl ErosionLayer {
    /// The keys `layer` (this layer's raw TOML) sets that only the other kind
    /// reads, as `(key, message)`. The fields are one struct, so the
    /// unknown-key walk can't see them.
    pub fn kind_issues(&self, layer: &toml::Value) -> Vec<(&'static str, String)> {
        let (others, reads): (&[&'static str], &str) = match self.kind {
            ErosionKind::Thermal => (
                &["rainfall", "radius", "rain_min_height"],
                "thermal erosion reads `iterations`, `talus_angle` and `strength`",
            ),
            ErosionKind::Hydraulic => (
                &["iterations", "talus_angle"],
                "hydraulic erosion reads `rainfall` (droplets per texel), `radius`, \
                 `rain_min_height` and `strength`",
            ),
        };
        others
            .iter()
            .filter(|k| layer.get(**k).is_some())
            .map(|&k| (k, format!("nothing reads it: {reads}")))
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ErosionKind {
    #[default]
    Thermal,
    Hydraulic,
}

fn default_erosion_iterations() -> u32 {
    50
}
fn default_talus() -> f64 {
    0.6
}
fn default_erosion_strength() -> f64 {
    0.3
}
fn default_rainfall() -> f64 {
    1.0
}
fn default_erosion_radius() -> f64 {
    3.0
}

/// Where the land is (#1694): a shape over the map, 1 where the heights so
/// far are kept and 0 where they go, applied by `blend`. Map coordinates run
/// 0 to 1: `[u, v]`, u along +X (the terrain's width), v along +Z (its depth),
/// `[0, 0]` the corner at the terrain's origin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FalloffLayer {
    #[serde(default)]
    pub shape: FalloffShape,
    /// The shape's middle (`island`, `radial`) or the line the land rises
    /// from (`gradient`), in map coordinates.
    #[serde(default = "default_falloff_center")]
    pub center: [f64; 2],
    /// How far from `center` the land is kept whole (`island`, `radial`).
    #[serde(default = "default_falloff_radius")]
    pub radius: f64,
    /// How far the shape fades from whole to nothing: past `radius`, in from
    /// the border (`island`, `edge`), or past the line (`gradient`).
    #[serde(default = "default_falloff_width")]
    pub width: f64,
    /// The fade's exponent: 1 is a smooth S, above 1 shrinks the land toward
    /// where it is whole (steeper shores), below 1 widens it.
    #[serde(default = "default_1f")]
    pub curve: f64,
    /// Which way the land rises (`gradient`), as `[u, v]`; `[0, -1]` is
    /// toward -Z.
    #[serde(default = "default_falloff_direction")]
    pub direction: [f64; 2],
    /// Keep the land outside the shape instead: a crater, a lake, a bay.
    #[serde(default)]
    pub invert: bool,
    #[serde(default)]
    pub blend: FalloffBlend,
    /// What `add` raises the whole shape by, in the heights' units so far.
    #[serde(default = "default_1f")]
    pub amplitude: f64,
    /// The line a `line` shape follows, as `[u, v]` map points in order:
    /// the shape is whole within `radius` of it and fades over `width`
    /// past that. A negative `add` along it carves a gully or a couloir, a
    /// positive one raises a ridge or a spine. Unset (and for every other
    /// shape): none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<[f64; 2]>,
    /// Each point's own `radius` (`line`), eased between points, so a
    /// couloir narrows at its neck. Unset: `radius` at every point.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub radii: Vec<f64>,
    /// Each point's share of the shape (`line`), eased between points, so
    /// a gully fades out where it opens instead of ending in a wall.
    /// Unset: 1 at every point.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weights: Vec<f64>,
}

impl Default for FalloffLayer {
    fn default() -> Self {
        Self {
            shape: FalloffShape::default(),
            center: default_falloff_center(),
            radius: default_falloff_radius(),
            width: default_falloff_width(),
            curve: 1.0,
            direction: default_falloff_direction(),
            invert: false,
            blend: FalloffBlend::default(),
            amplitude: 1.0,
            points: Vec::new(),
            radii: Vec::new(),
            weights: Vec::new(),
        }
    }
}

fn default_falloff_center() -> [f64; 2] {
    [0.5, 0.5]
}
fn default_falloff_radius() -> f64 {
    0.25
}
fn default_falloff_width() -> f64 {
    0.2
}
fn default_falloff_direction() -> [f64; 2] {
    [0.0, -1.0]
}

/// A falloff's shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FalloffShape {
    /// A disc that also fades to nothing at the map's border, whatever its
    /// center and radius: the land never reaches the edge.
    #[default]
    Island,
    /// Only the border, faded in over `width`: the land fills the map but
    /// stops short of its edge.
    Edge,
    /// A disc around `center`, which may cross the border (a corner
    /// mountain).
    Radial,
    /// A straight rise toward `direction` from the line through `center`:
    /// mountains in the north, a coast along one side.
    Gradient,
    /// A band along `points`, `radius` (or `radii`) either side of it and
    /// fading over `width`, each point's share `weights`: with `add`, a
    /// gully, a couloir, a ridge or a spine where the author draws it.
    Line,
}

/// How a falloff's shape meets the heights so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FalloffBlend {
    /// Pull the heights toward the lowest of them where the shape is 0: the
    /// border lands on the map's floor whatever the noise's sign.
    #[default]
    Sink,
    /// Multiply the heights by the shape (0 is height 0, not the floor).
    Multiply,
    /// Raise the heights by the shape times `amplitude`: a plateau, a ridge.
    Add,
}

/// Rule for automatic splat map generation based on height/slope.
///
/// Slopes are rise over run: 0 is flat, 1 is 45 degrees, and a cliff runs
/// toward infinity (#1696; until then the generator measured the sine of
/// the angle, which never passes 1, while the docs said rise over run).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplatRule {
    pub layer: u8,
    #[serde(default)]
    pub height_min: f32,
    #[serde(default = "default_1f32")]
    pub height_max: f32,
    /// The gentlest slope the rule paints; its weight fades in above it,
    /// as `1 - slope_min / slope`. None (the default): no floor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slope_min: Option<f32>,
    /// The steepest slope the rule paints; its weight fades out toward it,
    /// as `1 - slope / slope_max`. None (the default): no ceiling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slope_max: Option<f32>,
    #[serde(default)]
    pub noise_amount: f32,
    #[serde(default = "default_4f32")]
    pub noise_scale: f32,
}

/// The spec's `[splat]` table: what the splat rules don't decide (#1696).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SplatConfig {
    /// What a texel that no rule covers is painted.
    #[serde(default)]
    pub fallback: SplatFallback,
}

/// What a texel no splat rule covers gets: one layer at full weight (layer
/// 0 by default, what every bake did before #1696), or `"none"`: weights
/// of 0, which grass reads as no grass and the terrain shader draws black.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplatFallback {
    /// `fallback = 2`: that layer at full weight.
    Layer(u8),
    /// `fallback = "none"`: no layer at all.
    None,
}

impl Default for SplatFallback {
    fn default() -> Self {
        Self::Layer(0)
    }
}

impl SplatFallback {
    /// The layer an uncovered texel is painted, if any.
    pub fn layer(self) -> Option<u8> {
        match self {
            Self::Layer(l) => Some(l),
            Self::None => None,
        }
    }
}

impl Serialize for SplatFallback {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Layer(l) => s.serialize_u8(*l),
            Self::None => s.serialize_str("none"),
        }
    }
}

impl<'de> Deserialize<'de> for SplatFallback {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = SplatFallback;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a layer (0 to 3) or \"none\"")
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
                // Past 3 is refused here, not reported and skipped: a
                // fallback that paints nothing is spelled "none"
                match u8::try_from(v) {
                    Ok(l @ 0..=3) => Ok(SplatFallback::Layer(l)),
                    _ => Err(E::custom(format!(
                        "fallback {v} is not a layer (0 to 3) or \"none\""
                    ))),
                }
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                self.visit_i64(i64::try_from(v).unwrap_or(i64::MAX))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                match v {
                    "none" => Ok(SplatFallback::None),
                    _ => Err(E::custom(format!(
                        "fallback \"{v}\" is not \"none\" or a layer (0 to 3)"
                    ))),
                }
            }
        }
        d.deserialize_any(V)
    }
}

fn default_1f32() -> f32 {
    1.0
}
fn default_4f32() -> f32 {
    4.0
}

/// Something in a spec that parses but does nothing: a key no part of the
/// spec reads, or a value the generator skips (#719).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecIssue {
    /// Where it is: `geometry.resolutoin`, `height_layers[1].octave`.
    pub path: String,
    /// What is wrong, and what was probably meant.
    pub message: String,
}

impl std::fmt::Display for SpecIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

impl TerrainSpec {
    /// Load a terrain spec from a `.terrain.toml` file.
    pub fn from_file(path: &Path) -> Result<Self, String> {
        Self::from_file_checked(path).map(|(spec, _)| spec)
    }

    /// Load a terrain spec and say what in it would be ignored.
    pub fn from_file_checked(path: &Path) -> Result<(Self, Vec<SpecIssue>), String> {
        let content = vfs::read_to_string(path)
            .map_err(|e| format!("Failed to read '{}': {}", path.display(), e))?;
        Self::parse_checked(&content)
            .map_err(|e| format!("Failed to parse '{}': {}", path.display(), e))
    }

    /// Parse a spec from TOML text, with every key no field reads and every
    /// value the generator skips. Serde drops an unknown key without a word,
    /// so a typo (`octave = 8`) would quietly give the default.
    pub fn parse_checked(text: &str) -> Result<(Self, Vec<SpecIssue>), String> {
        let spec: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        let raw: toml::Value = toml::from_str(text).map_err(|e| e.to_string())?;
        // What the spec keeps of the text: every field it has, filled with
        // its defaults. A key the text has and this lacks was read by nothing.
        let kept = toml::Value::try_from(&spec).map_err(|e| e.to_string())?;
        let mut issues = Vec::new();
        unread_keys(&raw, &kept, "", &mut issues);
        let raw_layers = raw.get("height_layers").and_then(toml::Value::as_array);
        for (i, layer) in spec.height_layers.iter().enumerate() {
            let (HeightLayer::Erosion(erosion), Some(raw)) =
                (layer, raw_layers.and_then(|l| l.get(i)))
            else {
                continue;
            };
            for (key, message) in erosion.kind_issues(raw) {
                // The walk found it unknown too (the layer doesn't write
                // it); this says why
                let path = format!("height_layers[{i}].{key}");
                match issues.iter_mut().find(|issue| issue.path == path) {
                    Some(issue) => issue.message = message,
                    None => issues.push(SpecIssue { path, message }),
                }
            }
        }
        for (i, rule) in spec.splat_rules.iter().enumerate() {
            if rule.layer > 3 {
                issues.push(SpecIssue {
                    path: format!("splat_rules[{i}].layer"),
                    message: format!(
                        "layer {} is past the splat map's four (0 to 3); the rule paints nothing",
                        rule.layer
                    ),
                });
            }
            if let (Some(lo), Some(hi)) = (rule.slope_min, rule.slope_max) {
                if lo >= hi {
                    issues.push(SpecIssue {
                        path: format!("splat_rules[{i}].slope_min"),
                        message: format!(
                            "slope_min {lo} is not under slope_max {hi}; the rule paints nothing"
                        ),
                    });
                }
            }
        }
        scatter_issues(&spec.scatter, &mut issues);
        // Each rock rule's, by its place (#1988); a name twice shares names
        for (i, rule) in spec.rock.iter().enumerate() {
            let path = format!("rock[{i}]");
            if spec.rock[..i].iter().any(|r| r.name == rule.name) {
                issues.push(SpecIssue {
                    path: format!("{path}.name"),
                    message: format!(
                        "another rock rule is named \"{}\"; their pieces would share names",
                        rule.name
                    ),
                });
            }
            for message in crate::rock::rule_issues(rule) {
                issues.push(SpecIssue {
                    path: path.clone(),
                    message,
                });
            }
        }
        Ok((spec, issues))
    }

    /// Save the spec to a `.terrain.toml` file.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let content =
            toml::to_string_pretty(self).map_err(|e| format!("Failed to serialize: {}", e))?;
        std::fs::write(path, content)
            .map_err(|e| format!("Failed to write '{}': {}", path.display(), e))
    }

    /// Create a minimal default spec.
    pub fn default_spec(name: &str) -> Self {
        Self {
            meta: MetaConfig {
                name: name.to_string(),
                version: "1.0.0".to_string(),
            },
            seed: SeedConfig::default(),
            geometry: GeometryConfig::default(),
            textures: TextureConfig::default(),
            height_layers: vec![HeightLayer::Noise(NoiseLayer {
                noise_type: NoiseType::Perlin,
                octaves: 6,
                frequency: 2.0,
                lacunarity: 2.0,
                persistence: 0.5,
                amplitude: 1.0,
                blend: BlendMode::Add,
                range: None,
            })],
            splat_rules: Vec::new(),
            splat: SplatConfig::default(),
            grass: None,
            scatter: Vec::new(),
            rock: Vec::new(),
        }
    }

    /// The four layers' tables, `None` where the spec has none.
    pub fn layers(&self) -> [Option<&TextureLayer>; 4] {
        let l = &self.textures.layers;
        [
            l.layer0.as_ref(),
            l.layer1.as_ref(),
            l.layer2.as_ref(),
            l.layer3.as_ref(),
        ]
    }

    /// Get layer texture paths as a 4-element array.
    pub fn layer_paths(&self) -> [String; 4] {
        self.layers()
            .map(|l| l.map(|l| l.path.clone()).unwrap_or_default())
    }

    /// Each layer's surface past its colour (#1823): its normal map's path
    /// as the spec writes it (from the spec's folder), its roughness and
    /// whether it is triplanar.
    pub fn layer_surfaces(&self) -> [crate::terrain::LayerSurface; 4] {
        self.layers().map(|l| {
            l.map(|l| crate::terrain::LayerSurface {
                normal: l.normal.clone().unwrap_or_default(),
                roughness: l.roughness,
                triplanar: l.triplanar.unwrap_or(false),
                sparkle: l.sparkle.unwrap_or(0.0),
            })
            .unwrap_or_default()
        })
    }
}

/// Over 0, and so not NaN.
fn over_zero(v: f32) -> bool {
    v > 0.0
}

/// What in the scatter rules parses but places nothing, or places it
/// wrong (#1825): a rule with no model, a name two rules share (their
/// placements' names would clash), a layer past the four, empty bands.
fn scatter_issues(rules: &[ScatterRule], issues: &mut Vec<SpecIssue>) {
    let mut push = |i: usize, key: &str, message: String| {
        issues.push(SpecIssue {
            path: format!("scatter[{i}].{key}"),
            message,
        })
    };
    for (i, rule) in rules.iter().enumerate() {
        if rule.name.is_empty() {
            push(
                i,
                "name",
                "a scatter rule needs a name: it seeds and names what it places".into(),
            );
        } else if rules[..i].iter().any(|r| r.name == rule.name) {
            push(
                i,
                "name",
                format!(
                    "another scatter rule is named \"{}\"; their placements would share names",
                    rule.name
                ),
            );
        }
        if rule.choices().is_empty() {
            push(
                i,
                "model",
                "the rule names no model (`model` or `models`); it places nothing".into(),
            );
        }
        if let Some(imp) = rule.impostor {
            if imp.mesh && !over_zero(imp.distance) {
                push(
                    i,
                    "impostor.distance",
                    format!(
                        "impostor distance {} is not over 0; give it the metres where its card takes over, or `mesh = false` for cards alone",
                        imp.distance
                    ),
                );
            }
            if imp.mesh && (imp.fade < 0.0 || imp.fade.is_nan()) {
                push(
                    i,
                    "impostor.fade",
                    format!("impostor fade {} is under 0", imp.fade),
                );
            }
            if imp.thin < 0.0 {
                push(
                    i,
                    "impostor.thin",
                    format!("impostor thin {} is under 0", imp.thin),
                );
            } else if imp.mesh && imp.thin > 0.0 && imp.thin < imp.distance + imp.fade.max(0.0) {
                push(
                    i,
                    "impostor.thin",
                    format!(
                        "impostor thin {} starts before the cards have taken over (distance + fade = {}): trees near the handover would thin",
                        imp.thin,
                        imp.distance + imp.fade.max(0.0)
                    ),
                );
            }
            if imp.tile < 0.0 || imp.tile.is_nan() {
                push(
                    i,
                    "impostor.tile",
                    format!("impostor tile {} is under 0", imp.tile),
                );
            } else if imp.mesh && imp.tile > 0.0 && imp.tile < imp.distance + imp.fade.max(0.0) {
                push(
                    i,
                    "impostor.tile",
                    format!(
                        "impostor tile {} starts before the cards have taken over (distance + fade = {}): a tile's meshes would hand over to its canopy with no cards between",
                        imp.tile,
                        imp.distance + imp.fade.max(0.0)
                    ),
                );
            }
            if !imp.mesh && rule.collider.capsule().is_some() {
                push(
                    i,
                    "collider",
                    "a rule whose trees are only cards (`impostor.mesh = false`) spawns no entity, so no collider".into(),
                );
            }
        }
        if rule.rock_clearance < 0.0 || rule.rock_clearance.is_nan() {
            push(
                i,
                "rock_clearance",
                format!(
                    "rock_clearance {} is under 0; 0 lets a tree stand against a face",
                    rule.rock_clearance
                ),
            );
        }
        if !over_zero(rule.spacing) {
            push(
                i,
                "spacing",
                format!(
                    "spacing {} is not over 0; the rule places nothing",
                    rule.spacing
                ),
            );
        }
        if !over_zero(rule.density) {
            push(
                i,
                "density",
                format!(
                    "density {} is not over 0; the rule places nothing",
                    rule.density
                ),
            );
        }
        if rule.height_min > rule.height_max {
            push(
                i,
                "height_min",
                format!(
                    "height_min {} is over height_max {}; the rule places nothing",
                    rule.height_min, rule.height_max
                ),
            );
        }
        if let (Some(lo), Some(hi)) = (rule.slope_min, rule.slope_max) {
            if lo >= hi {
                push(
                    i,
                    "slope_min",
                    format!("slope_min {lo} is not under slope_max {hi}; the rule places nothing"),
                );
            }
        }
        if let Some(layer) = rule.layer.filter(|&l| l > 3) {
            push(
                i,
                "layer",
                format!(
                    "layer {layer} is past the splat map's four (0 to 3); the rule places nothing"
                ),
            );
        }
        if rule.scale[0] > rule.scale[1] || !over_zero(rule.scale[0]) {
            push(
                i,
                "scale",
                format!(
                    "scale [{}, {}] is no range of sizes over 0 (the smaller first)",
                    rule.scale[0], rule.scale[1]
                ),
            );
        }
        match rule.collider {
            ScatterCollider::Switch(true) => push(
                i,
                "collider",
                "`collider = true` has no size: write `{ radius = .., height = .. }`, or `false`"
                    .into(),
            ),
            ScatterCollider::Capsule { radius, height }
                if !(over_zero(radius) && over_zero(height)) =>
            {
                push(
                    i,
                    "collider",
                    format!(
                    "a collider of radius {radius} and height {height} is no capsule; none is made"
                ),
                )
            }
            _ => {}
        }
        // Where the rule grows by design (#1989)
        for (j, f) in rule.falloff.iter().enumerate() {
            if f.shape == FalloffShape::Line && f.points.is_empty() {
                let does = match (f.invert, f.blend) {
                    (true, _) => "cuts no gap",
                    (false, FalloffBlend::Add) => "adds nothing",
                    (false, _) => "is 0 everywhere: the rule places nothing",
                };
                push(
                    i,
                    &format!("falloff[{j}].points"),
                    format!("a line falloff with no `points` {does}"),
                );
            }
        }
        let peak = crate::scatter::falloff_peak(&rule.falloff);
        let cell2 = rule.spacing * rule.spacing / 2.0;
        if peak > 1.0 && over_zero(rule.spacing) && rule.density * peak * cell2 > 1.0 {
            push(
                i,
                "falloff",
                format!(
                    "the falloffs raise density {} to {} a square metre, past the most spacing {} fits (one dart a {} m² cell, {:.3} a square metre): the stand is no thicker than that",
                    rule.density,
                    rule.density * peak,
                    rule.spacing,
                    cell2,
                    1.0 / cell2
                ),
            );
        }
    }
}

/// Every key under `raw` with no counterpart under `kept`, walking tables by
/// key and arrays by index.
fn unread_keys(raw: &toml::Value, kept: &toml::Value, at: &str, out: &mut Vec<SpecIssue>) {
    match (raw, kept) {
        (toml::Value::Table(raw), toml::Value::Table(kept)) => {
            for (key, value) in raw {
                let path = if at.is_empty() {
                    key.clone()
                } else {
                    format!("{at}.{key}")
                };
                match kept.get(key) {
                    Some(k) => unread_keys(value, k, &path, out),
                    None => {
                        let near = flint_core::diagnostic::did_you_mean(
                            key,
                            kept.keys().map(String::as_str),
                        );
                        let place = if at.is_empty() {
                            "a terrain spec".to_string()
                        } else {
                            format!("`{at}`")
                        };
                        out.push(SpecIssue {
                            path,
                            message: match near {
                                Some(near) => format!("unknown key in {place}; {near}"),
                                None => format!("unknown key in {place}; nothing reads it"),
                            },
                        });
                    }
                }
            }
        }
        (toml::Value::Array(raw), toml::Value::Array(kept)) => {
            for (i, (r, k)) in raw.iter().zip(kept).enumerate() {
                unread_keys(r, k, &format!("{at}[{i}]"), out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_keys_are_named_with_their_path() {
        let (spec, issues) = TerrainSpec::parse_checked(
            r#"
colour = "green"

[meta]
name = "typos"

[geometry]
resolutoin = 64

[[height_layers]]
op = "noise"
octave = 8

[[height_layers]]
op = "erosion"
talus_angle = 0.4

[[splat_rules]]
layer = 4
"#,
        )
        .unwrap();
        // The typo gave the default, which is why it has to be said
        assert_eq!(spec.geometry.resolution, 256);
        let paths: Vec<&str> = issues.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "colour",
                "geometry.resolutoin",
                "height_layers[0].octave",
                "splat_rules[0].layer"
            ]
        );
        assert!(issues[1].message.contains("`resolution`"), "{}", issues[1]);
        assert!(issues[2].message.contains("`octaves`"), "{}", issues[2]);
        assert!(
            issues[0].message.contains("nothing reads it"),
            "{}",
            issues[0]
        );
    }

    #[test]
    fn the_fallback_is_a_layer_or_none() {
        let parse = |t: &str| {
            TerrainSpec::parse_checked(&format!("[meta]\nname = \"x\"\n{t}")).map(|(s, i)| {
                assert!(i.is_empty(), "{i:?}");
                s.splat.fallback
            })
        };
        assert_eq!(parse("").unwrap(), SplatFallback::Layer(0));
        assert_eq!(
            parse("[splat]\nfallback = 3").unwrap(),
            SplatFallback::Layer(3)
        );
        assert_eq!(
            parse("[splat]\nfallback = \"none\"").unwrap(),
            SplatFallback::None
        );
        for bad in ["4", "-1", "\"sand\""] {
            let err = parse(&format!("[splat]\nfallback = {bad}")).unwrap_err();
            assert!(err.contains("\"none\""), "{bad}: {err}");
        }
        // It writes back as it was written
        let mut spec = TerrainSpec::default_spec("x");
        spec.splat.fallback = SplatFallback::None;
        let text = toml::to_string(&spec).unwrap();
        assert!(text.contains("fallback = \"none\""), "{text}");
        let back: TerrainSpec = toml::from_str(&text).unwrap();
        assert_eq!(back.splat.fallback, SplatFallback::None);
    }

    #[test]
    fn a_slope_band_that_holds_nothing_is_said() {
        let (_, issues) = TerrainSpec::parse_checked(
            "[meta]\nname = \"x\"\n[[splat_rules]]\nlayer = 2\nslope_min = 1.5\nslope_max = 1.0\n",
        )
        .unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].path, "splat_rules[0].slope_min");
    }

    #[test]
    fn a_key_of_another_layer_kind_is_unknown_here() {
        let (_, issues) = TerrainSpec::parse_checked(
            "[meta]\nname = \"x\"\n[[height_layers]]\nop = \"noise\"\niterations = 9\n",
        )
        .unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].path, "height_layers[0].iterations");
    }

    #[test]
    fn an_erosion_key_of_the_other_kind_is_named() {
        // #1693: hydraulic erosion counts `rainfall`, so an old spec's
        // `iterations` on it would quietly do nothing
        let (_, issues) = TerrainSpec::parse_checked(
            r#"
[meta]
name = "x"

[[height_layers]]
op = "erosion"
kind = "hydraulic"
iterations = 120000
rainfall = 0.5

[[height_layers]]
op = "erosion"
rain_min_height = 0.1
iterations = 5
"#,
        )
        .unwrap();
        let paths: Vec<&str> = issues.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "height_layers[0].iterations",
                "height_layers[1].rain_min_height"
            ]
        );
        assert!(issues[0].message.contains("`rainfall`"), "{}", issues[0]);
        assert!(issues[1].message.contains("thermal"), "{}", issues[1]);
    }

    #[test]
    fn a_saved_erosion_layer_writes_only_its_kinds_keys() {
        let mut spec = TerrainSpec::default_spec("saved");
        for kind in [ErosionKind::Thermal, ErosionKind::Hydraulic] {
            spec.height_layers.push(HeightLayer::Erosion(ErosionLayer {
                kind,
                rain_min_height: Some(0.2),
                ..ErosionLayer::default()
            }));
        }
        let text = toml::to_string_pretty(&spec).unwrap();
        let (back, issues) = TerrainSpec::parse_checked(&text).unwrap();
        assert!(issues.is_empty(), "{issues:?}\n{text}");
        let saved = |i: usize| match &back.height_layers[i] {
            HeightLayer::Erosion(e) => e.clone(),
            _ => panic!("not erosion"),
        };
        assert_eq!(saved(1).rain_min_height, None, "thermal wrote it");
        assert_eq!(saved(2).rain_min_height, Some(0.2));
        // One layer of each kind: each key written once
        for key in ["iterations", "talus_angle", "rainfall", "radius"] {
            assert_eq!(
                text.matches(&format!("{key} =")).count(),
                1,
                "{key}\n{text}"
            );
        }
    }

    #[test]
    #[allow(clippy::disallowed_methods)] // a test walking the checkout's fixtures
    fn the_fixtures_have_nothing_unread() {
        // The fixtures, and the package's goldens' (#1825: the forest's
        // `[[scatter]]`)
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        for (dir, at_least) in [
            (root.join("../../../../tests/fixtures/scenes/terrain"), 1),
            (root.join("../../goldens/scenes"), 1),
        ] {
            let mut seen = 0;
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.to_string_lossy().ends_with(".terrain.toml") {
                    let (_, issues) = TerrainSpec::from_file_checked(&path).unwrap();
                    assert!(issues.is_empty(), "{}: {issues:?}", path.display());
                    seen += 1;
                }
            }
            assert!(seen >= at_least, "no .terrain.toml in {}", dir.display());
        }
    }

    #[test]
    fn round_trip_serialize() {
        let spec = TerrainSpec::default_spec("test_hills");
        let toml_str = toml::to_string_pretty(&spec).unwrap();
        let parsed: TerrainSpec = toml::from_str(&toml_str).unwrap();

        assert_eq!(parsed.meta.name, "test_hills");
        assert_eq!(parsed.geometry.width, 256.0);
        assert_eq!(parsed.height_layers.len(), 1);
    }

    #[test]
    fn parse_minimal_spec() {
        let toml_str = r#"
[meta]
name = "minimal"

[[height_layers]]
op = "noise"
"#;
        let spec: TerrainSpec = toml::from_str(toml_str).unwrap();
        assert_eq!(spec.meta.name, "minimal");
        assert_eq!(spec.geometry.resolution, 256); // default
        assert_eq!(spec.height_layers.len(), 1);
    }

    #[test]
    fn parse_all_layer_types() {
        let toml_str = r#"
[meta]
name = "all_layers"

[[height_layers]]
op = "noise"
noise_type = "ridged"
octaves = 4
frequency = 3.0

[[height_layers]]
op = "flatten"
height = 0.2
mode = "above"

[[height_layers]]
op = "erosion"
kind = "hydraulic"
rainfall = 0.5

[[splat_rules]]
layer = 0
height_min = 0.0
height_max = 0.5
"#;
        let spec: TerrainSpec = toml::from_str(toml_str).unwrap();
        assert_eq!(spec.height_layers.len(), 3);
        assert_eq!(spec.splat_rules.len(), 1);

        match &spec.height_layers[0] {
            HeightLayer::Noise(n) => {
                assert_eq!(n.noise_type, NoiseType::Ridged);
                assert_eq!(n.octaves, 4);
            }
            _ => panic!("Expected noise layer"),
        }
        match &spec.height_layers[1] {
            HeightLayer::Flatten(f) => assert_eq!(f.mode, FlattenMode::Above),
            _ => panic!("Expected flatten layer"),
        }
        match &spec.height_layers[2] {
            HeightLayer::Erosion(e) => assert_eq!(e.kind, ErosionKind::Hydraulic),
            _ => panic!("Expected erosion layer"),
        }
    }

    #[test]
    fn a_falloff_reads_its_fields_and_defaults_the_rest() {
        let (spec, issues) = TerrainSpec::parse_checked(
            r#"
[meta]
name = "coast"

[[height_layers]]
op = "falloff"
shape = "gradient"
direction = [1.0, 0.0]
invert = true

[[height_layers]]
op = "falloff"
"#,
        )
        .unwrap();
        assert!(issues.is_empty(), "{issues:?}");
        let HeightLayer::Falloff(coast) = &spec.height_layers[0] else {
            panic!("not a falloff: {:?}", spec.height_layers[0]);
        };
        assert_eq!(coast.shape, FalloffShape::Gradient);
        assert_eq!(coast.direction, [1.0, 0.0]);
        assert!(coast.invert);
        assert_eq!(coast.blend, FalloffBlend::Sink);
        let HeightLayer::Falloff(island) = &spec.height_layers[1] else {
            panic!("not a falloff");
        };
        assert_eq!(island, &FalloffLayer::default());
        assert_eq!(island.shape, FalloffShape::Island);
    }

    #[test]
    fn parse_spec_with_grass() {
        let toml_str = r#"
[meta]
name = "grassy_hills"

[grass]
enabled = true
density = 12.0
max_distance = 100.0
blade_height = 0.6
wind_strength = 0.2
density_source = "splat"
density_layer = 0
density_threshold = 0.15
"#;
        let (spec, issues) = TerrainSpec::parse_checked(toml_str).unwrap();
        // The grass package's table, kept as written and read by nothing
        // here (#1863): no key of it is the terrain's to call unread
        assert!(issues.is_empty(), "{issues:?}");
        let grass = spec.grass.clone().expect("grass section should be present");
        assert_eq!(grass.len(), 8);
        assert_eq!(grass["enabled"].as_bool(), Some(true));
        assert_eq!(
            flint_core::toml_util::toml_f64(&grass["density"]),
            Some(12.0)
        );
        assert_eq!(grass["density_source"].as_str(), Some("splat"));
        // And written back as it was, not filled with every default
        let back = toml::to_string(&spec).unwrap();
        let again: TerrainSpec = toml::from_str(&back).unwrap();
        assert_eq!(again.grass.as_ref(), Some(&grass));
    }

    #[test]
    fn spec_without_grass_has_none() {
        let spec = TerrainSpec::default_spec("no_grass");
        assert!(spec.grass.is_none());
    }

    #[test]
    fn save_and_load_round_trip() {
        let spec = TerrainSpec::default_spec("save_test");
        let tmp = std::env::temp_dir().join("flint_test_spec.terrain.toml");
        spec.save(&tmp).unwrap();

        let loaded = TerrainSpec::from_file(&tmp).unwrap();
        assert_eq!(loaded.meta.name, "save_test");
        assert_eq!(loaded.seed.value, 42);

        let _ = std::fs::remove_file(&tmp);
    }
}
