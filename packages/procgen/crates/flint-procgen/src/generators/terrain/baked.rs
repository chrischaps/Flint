//! `terrain_v1`'s body, the procgen package's `[with.terrain]` part
//! (#1623): the terrain package's bake as a procgen generator (#1168).
//!
//! The maps are `flint_terrain::bake`'s, the one bake the terrain editor and
//! `flint gen` run, so this generator adds nothing to what a terrain looks
//! like: it puts terrain inside the procgen system, where the parameter
//! schema, `flint gen --describe`, `--register`, `--validate`, the disk
//! cache and the AI steps already are.
//!
//! **Two spellings of one spec.** A `.terrain.toml` (the terrain editor's
//! file: `[meta]`, `[seed]`, `[geometry]`, `[[height_layers]]`,
//! `[[splat_rules]]`, `[textures]`, `[grass]`) loads as a `terrain_v1`
//! [`ProcGenSpec`] through [`from_terrain_toml`]: `[meta]` and `[seed]` stay
//! where they are and every other table moves under `[params]`. A
//! `*.procgen.toml` with `generator = "terrain_v1"` is written that way
//! already. [`terrain_spec`] maps either back to the `TerrainSpec` the bake
//! takes.
//!
//! **The output** is an image set of two: the heightmap as 16-bit grey
//! ([`PixelFormat::L16`](crate::PixelFormat), the samples
//! [`flint_terrain::height_samples`] makes, so its PNG is
//! `flint_terrain::encode_heightmap_png`'s byte for byte) with
//! [`ChannelSemantics::Height`], then the RGBA8 splat map with
//! [`ChannelSemantics::Splat`]. `flint gen` writes them as `<stem>_height.png`
//! and `<stem>_splat.png`.
//!
//! `[textures]` is the terrain component's, not the bake's: the schema
//! describes it, so a typo in it is still reported, but nothing here reads
//! it. `[grass]` is the grass package's (#1863), which this crate doesn't
//! link: the schema takes it as an open table, and `flint check` holds its
//! keys to the grass package's schema part.

use flint_terrain::TerrainSpec;
use serde_json::{json, Value as Json};

use super::TERRAIN_GENERATOR;
use crate::generator::{GenerationCost, Generator};
use crate::output::{GeneratorOutput, OutputKind};
use crate::spec::{ProcGenSpec, SeedConfig, SeedMode, SpecMeta};
use crate::types::{ChannelSemantics, ImageData};
use crate::{ProcGenError, Result, SeededRng};

/// The terrain generator. See the module docs.
pub struct TerrainGenerator;

/// The widest map a spec may ask for: 4097² is 32 MB of heights and 64 MB
/// of splat, and an agent's typo shouldn't ask for more. One more than a
/// power of two, so a range of it cuts into 2, 4, 8 or 16 tiles a side
/// (`resolution - 1` must divide by `tiles`, #1888).
const MAX_RESOLUTION: u32 = 4097;

/// The `[params]` keys a terrain spec has, besides `[meta]` and `[seed]`.
const PARAM_TABLES: [&str; 8] = [
    "geometry",
    "height_layers",
    "splat_rules",
    "splat",
    "textures",
    "grass",
    "scatter",
    "rock",
];

/// A `.terrain.toml`'s text as a `terrain_v1` spec: `[meta]` and `[seed]`
/// as a procgen spec has them (a terrain spec's seed defaults to fixed 42,
/// its version to 1.0.0), every other top-level key under `[params]`, where
/// the schema reports any it doesn't know.
pub fn from_terrain_toml(text: &str) -> Result<ProcGenSpec> {
    let parse = |e: String| ProcGenError::SpecParseError(e);
    let raw: toml::Table = toml::from_str(text).map_err(|e| parse(e.to_string()))?;
    let mut meta = None;
    let mut seed = None;
    let mut params = toml::Table::new();
    for (key, value) in raw {
        match key.as_str() {
            "meta" => meta = Some(value),
            "seed" => seed = Some(value),
            _ => {
                params.insert(key, value);
            }
        }
    }

    // What the terrain format itself says of the two, read by its own types
    let terrain_meta: flint_terrain::spec::MetaConfig = meta
        .ok_or_else(|| parse("missing table `[meta]`".into()))?
        .try_into()
        .map_err(|e: toml::de::Error| parse(format!("[meta]: {e}")))?;
    let terrain_seed: flint_terrain::spec::SeedConfig = match seed {
        Some(s) => s
            .try_into()
            .map_err(|e: toml::de::Error| parse(format!("[seed]: {e}")))?,
        None => Default::default(),
    };
    let fixed = terrain_seed.mode == flint_terrain::spec::SeedMode::Fixed;
    Ok(ProcGenSpec {
        meta: SpecMeta {
            name: terrain_meta.name,
            description: None,
            version: terrain_meta.version,
            tags: vec!["terrain".to_string()],
        },
        generator: TERRAIN_GENERATOR.to_string(),
        seed: SeedConfig {
            mode: if fixed {
                SeedMode::Fixed
            } else {
                SeedMode::Random
            },
            value: fixed.then_some(terrain_seed.value),
            derive_from: None,
        },
        params: toml::Value::Table(params),
        lod: None,
        living: None,
    })
}

/// Everything `flint gen` would say of a `.terrain.toml`'s params: each key
/// the bake won't read and each value it can't use, by path. What the
/// terrain editor shows in its status bar, so the two say the same.
pub fn check_terrain_toml(text: &str) -> Result<Vec<crate::ParamIssue>> {
    let spec = from_terrain_toml(text)?;
    Ok(crate::validate_params(&param_schema(), &spec.params))
}

/// The `TerrainSpec` a `terrain_v1` spec bakes: its params' tables under the
/// terrain format's own names, with `seed` as its fixed seed. A value the
/// terrain types can't hold (a wrong type, an unknown `op`) is
/// [`ProcGenError::InvalidParameter`]; [`crate::validate_params`] names the
/// same problems by path first.
pub fn terrain_spec(spec: &ProcGenSpec, seed: u64) -> Result<TerrainSpec> {
    let mut table = toml::Table::new();
    if let Some(params) = spec.params.as_table() {
        for key in PARAM_TABLES {
            if let Some(v) = params.get(key) {
                table.insert(key.to_string(), v.clone());
            }
        }
    }
    let mut meta = toml::Table::new();
    meta.insert("name".into(), spec.meta.name.clone().into());
    meta.insert("version".into(), spec.meta.version.clone().into());
    table.insert("meta".into(), toml::Value::Table(meta));
    let mut terrain: TerrainSpec =
        toml::Value::Table(table)
            .try_into()
            .map_err(|e: toml::de::Error| ProcGenError::InvalidParameter {
                name: "params".into(),
                reason: e.message().to_string(),
            })?;
    terrain.seed.mode = flint_terrain::spec::SeedMode::Fixed;
    terrain.seed.value = seed;
    Ok(terrain)
}

/// How much of a baked terrain no splat rule covers, and what its
/// `[splat] fallback` painted there (#1696): what `flint gen` adds to a
/// splat map's coverage. Measured by running the spec's splat rules again
/// over `height`, the heightmap the bake wrote (16-bit, as the runtime
/// reads it), so it costs the splat pass and none of the height layers.
/// `None` for a spec that isn't `terrain_v1`'s or a height that isn't L16.
pub fn uncovered_of(spec: &ProcGenSpec, height: &ImageData) -> Option<super::Uncovered> {
    if spec.generator != TERRAIN_GENERATOR || height.width != height.height {
        return None;
    }
    let seed = spec.resolve_seed().ok()?;
    let terrain = terrain_spec(spec, seed).ok()?;
    let heights: Vec<f32> = height
        .grey16_samples()?
        .iter()
        .map(|&s| f32::from(s) / 65535.0)
        .collect();
    let res = height.width;
    let map = flint_terrain::generate_splat_map(&heights, res, res, &terrain, seed);
    Some(super::Uncovered {
        share: map.uncovered as f64 / (heights.len().max(1)) as f64,
        fallback: terrain.splat.fallback.layer(),
    })
}

/// The resolution a spec bakes at, as the bake clamps it, without baking.
fn resolution_of(spec: &ProcGenSpec) -> u32 {
    let asked = spec
        .params
        .get("geometry")
        .and_then(|g| g.get("resolution"))
        .and_then(toml::Value::as_integer)
        .unwrap_or(256);
    asked.clamp(2, i64::from(u32::MAX)) as u32
}

impl Generator for TerrainGenerator {
    fn type_name(&self) -> &str {
        TERRAIN_GENERATOR
    }

    fn revision(&self) -> u32 {
        // 2: hydraulic erosion is droplets, counted by `rainfall` (#1693)
        // 3: slopes are rise over run, an unset slope_max is no ceiling,
        // and a band reaching 0 or 1 paints the map's extremes (#1696)
        3
    }

    fn output_kind(&self) -> OutputKind {
        OutputKind::Image
    }

    fn generate(&self, spec: &ProcGenSpec, rng: &mut SeededRng) -> Result<GeneratorOutput> {
        let seed = rng.seed();
        let terrain = terrain_spec(spec, seed)?;
        let res = flint_terrain::bake::map_resolution(&terrain);
        if res > MAX_RESOLUTION {
            return Err(ProcGenError::BudgetExceeded(format!(
                "geometry.resolution {res} is over {MAX_RESOLUTION}"
            )));
        }
        let maps = flint_terrain::bake(&terrain, seed);
        let height = ImageData::grey16(
            res,
            res,
            &flint_terrain::height_samples(&maps.heights),
            ChannelSemantics::Height,
        );
        let mut splat = ImageData::new(res, res, ChannelSemantics::Splat);
        splat.pixels = maps.splat;
        height.validate()?;
        splat.validate()?;
        Ok(GeneratorOutput::ImageSet(vec![height, splat]))
    }

    fn param_schema(&self) -> Json {
        param_schema()
    }

    fn estimate_cost(&self, spec: &ProcGenSpec) -> GenerationCost {
        let res = u64::from(resolution_of(spec));
        let texels = res * res;
        // Release build, rolling_meadow's recipe: about 0.25 us a texel for
        // each noise octave, 0.02 us for each thermal pass, and 1.5 us for
        // each droplet a texel of hydraulic rainfall (#1693; 513²: 0.4 s).
        let mut ns_per_texel = 30.0; // the splat rules and normalizing
        for layer in spec
            .params
            .get("height_layers")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
        {
            let int = |k: &str, d: i64| layer.get(k).and_then(toml::Value::as_integer).unwrap_or(d);
            let hydraulic = layer.get("kind").and_then(toml::Value::as_str) == Some("hydraulic");
            ns_per_texel += match layer.get("op").and_then(toml::Value::as_str) {
                Some("noise") => 250.0 * int("octaves", 6) as f64,
                Some("erosion") if hydraulic => {
                    let rain = layer
                        .get("rainfall")
                        .and_then(flint_core::toml_util::toml_f64);
                    1500.0 * rain.unwrap_or(1.0)
                }
                Some("erosion") => 20.0 * int("iterations", 50) as f64,
                _ => 2.0,
            };
        }
        GenerationCost {
            estimated_vertices: 0,
            estimated_triangles: 0,
            estimated_texture_bytes: texels * 6,
            estimated_generation_ms: texels as f64 * ns_per_texel * 1e-6,
        }
    }
}

/// A closed table of `properties`, titled for the validator's messages.
fn table(title: &str, description: &str, properties: Json) -> Json {
    json!({
        "type": "object",
        "title": title,
        "description": description,
        "properties": properties,
        "additionalProperties": false
    })
}

/// One `[[height_layers]]` op: its `op` tag and its own keys, closed.
fn height_op(op: &str, description: &str, mut properties: Json) -> Json {
    properties["op"] = json!({ "type": "string", "const": op, "description": description });
    json!({
        "type": "object",
        "title": format!("{op} layer"),
        "properties": properties,
        "required": ["op"],
        "additionalProperties": false
    })
}

/// A falloff's keys (#1694), a `falloff` height layer's and a scatter
/// rule's `[[scatter.falloff]]` (#1989) alike.
fn falloff_keys() -> Json {
    json!({
        "shape": { "type": "string", "enum": ["island", "edge", "radial", "gradient", "line"], "default": "island", "description": "island: a disc that also fades out at the border, so the land never reaches the edge for any seed; edge: only the border fades; radial: a disc that may cross the border; gradient: land rises toward `direction`; line: a band along `points` (with a negative add, a gully or a couloir; with a positive one, a ridge)" },
        "center": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2, "default": [0.5, 0.5], "description": "[u, v]: the disc's middle (island, radial) or the line the gradient rises from" },
        "radius": { "type": "number", "minimum": 0.0, "default": 0.25, "description": "How far from center the land is kept whole (island, radial)" },
        "width": { "type": "number", "minimum": 0.0, "default": 0.2, "description": "How far the shape fades out: past radius, in from the border (island, edge) or past the line (gradient)" },
        "curve": { "type": "number", "minimum": 0.0, "default": 1.0, "description": "The fade's exponent: above 1 shrinks the land toward where it is whole (steeper shores), below 1 widens it" },
        "direction": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2, "default": [0.0, -1.0], "description": "[u, v] the gradient rises toward; [0, -1] is toward -Z" },
        "invert": { "type": "boolean", "default": false, "description": "Keep the land outside the shape instead: a crater, a lake, a bay" },
        "blend": { "type": "string", "enum": ["sink", "multiply", "add"], "default": "sink", "description": "sink pulls the heights toward the lowest of them where the shape is 0, whatever the noise's sign; multiply scales them by the shape; add raises them by the shape times amplitude (a plateau)" },
        "amplitude": { "type": "number", "default": 1.0, "description": "What add raises the shape by, in the heights' units so far; only add reads it" },
        "points": { "type": "array", "items": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }, "description": "[[u, v], ...]: the line a line shape follows, in order; whole within radius of it, fading over width past that" },
        "radii": { "type": "array", "items": { "type": "number", "minimum": 0.0 }, "description": "Each point's own radius (line), eased between points; unset: radius at every point" },
        "weights": { "type": "array", "items": { "type": "number", "minimum": 0.0 }, "description": "Each point's share of the shape (line), eased between points, so a gully fades out where it opens; unset: 1 at every point" }
    })
}

/// One `[[splat_rules]]` entry: closed, and its `layer` required.
fn splat_rule(properties: Json) -> Json {
    let mut rule = table(
        "splat rule",
        "One layer's band of height and slope",
        properties,
    );
    rule["required"] = json!(["layer"]);
    rule
}

/// `[grass]`: the grass package's table (#1863), open here. Its keys are
/// the grass package's to know, and this crate links no grass: a typo in
/// one is `flint check`'s to report, against the `grass.*` fields that
/// package adds to the terrain's schema. The bake never reads it.
fn grass_schema() -> Json {
    json!({
        "type": "object",
        "title": "grass table",
        "description": "The grass package's grass on this terrain (see the book's Terrain page): each key is the terrain component's grass.<key>, which `flint schema terrain` lists. Not read by the bake; leave it out unless the terrain should grow grass",
        "additionalProperties": true
    })
}

/// `terrain_v1`'s parameter schema: the terrain format's tables, every key
/// with its default and range.
pub fn param_schema() -> Json {
    let texture_layer = json!({
        "type": "object",
        "title": "texture layer",
        "properties": {
            "path": { "type": "string", "description": "The layer's albedo texture" },
            "label": { "type": "string", "description": "What the layer is (grass, rock); names its share of the splat map" },
            "normal": { "type": "string", "description": "The layer's tangent-space normal map (green up, as glTF's), from the spec's folder, blended by the splat weights (#1823)" },
            "roughness": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "The layer's own roughness, blended by the splat weights: low for ice, high for powder (#1823). Unset: `[textures] roughness`" },
            "triplanar": { "type": "boolean", "default": false, "description": "Sample the layer from all three world axes, so it doesn't stretch on cliffs (#1823)" },
            "sparkle": { "type": "number", "minimum": 0.0, "maximum": 4.0, "default": 0.0, "description": "How much the layer glitters in the sun: crystals that flash where they face between the sun and the eye, 0 none, 1 sunlit snow's worth (#2425)" }
        },
        "additionalProperties": false
    });
    json!({
        "type": "object",
        "description": "A heightmap terrain: height layers run in order over a square grid, then splat rules paint four surface layers by height, slope and noise. Heights are normalized to 0..1 after the last layer, so a recipe's shape matters more than its absolute numbers",
        "properties": {
            "geometry": table("geometry table", "The terrain's size and the maps' resolution", json!({
                "width": { "type": "number", "exclusiveMinimum": 0.0, "default": 256.0, "description": "Metres across (x)" },
                "depth": { "type": "number", "exclusiveMinimum": 0.0, "default": 256.0, "description": "Metres deep (z)" },
                "height_scale": { "type": "number", "minimum": 0.0, "default": 50.0, "description": "Metres from height 0 to height 1; also how steep the splat rules' slopes are" },
                "resolution": { "type": "integer", "minimum": 2, "maximum": MAX_RESOLUTION, "default": 256, "description": "Texels a side of both maps" },
                "chunk_resolution": { "type": "integer", "minimum": 1, "default": 64, "description": "Quads a side of each mesh chunk the runtime builds; not read by the bake" },
                "tiles": { "type": "integer", "minimum": 2, "description": "A range cut in tiles (#1888): the maps are baked whole, then cut tiles x tiles, each a terrain whose component names its place (`tile = [column, row]`); tiles share their edge's samples, so `resolution - 1` must divide by it. Unset: one terrain" }
            })),
            "height_layers": {
                "type": "array",
                "description": "The height recipe, run in order on a grid starting at 0: `noise` adds fractal noise, `flatten` pulls heights toward a level, `erosion` wears them, `falloff` says where the land is (an island, a coast)",
                "items": {
                    "type": "object",
                    "required": ["op"],
                    "discriminator": { "propertyName": "op" },
                    "oneOf": [
                        height_op("noise", "Fractal noise, octaves summed and blended into the heights", json!({
                            "noise_type": { "type": "string", "enum": ["perlin", "simplex", "value", "ridged"], "default": "perlin", "description": "perlin and simplex roll; value is blockier; ridged makes sharp crests (mountain ridges). Raw range: perlin, simplex and value -1..1 (signed), ridged 0..1; `range` remaps it" },
                            "octaves": { "type": "integer", "minimum": 1, "maximum": 16, "default": 6, "description": "Noise layers summed, each finer than the last; more adds small detail" },
                            "frequency": { "type": "number", "exclusiveMinimum": 0.0, "default": 2.0, "description": "Features across the whole terrain in the first octave: 1 to 2 is one or two big hills, 8 is many small ones" },
                            "lacunarity": { "type": "number", "exclusiveMinimum": 0.0, "default": 2.0, "description": "Frequency multiplier from one octave to the next" },
                            "persistence": { "type": "number", "minimum": 0.0, "maximum": 1.0, "default": 0.5, "description": "Amplitude multiplier from one octave to the next; lower is smoother" },
                            "amplitude": { "type": "number", "default": 1.0, "description": "Scale of this layer's noise before it is blended in: of its raw range, or of `range` when it has one" },
                            "range": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2, "description": "[from, to]: the noise's raw range mapped onto it and held inside, before amplitude; [1.0, 0.0] inverts. Give a multiply layer [0.0, 1.0]: raw perlin is negative over about half the map, and multiplying by it turns that land upside down. Unset blends the raw values" },
                            "blend": { "type": "string", "enum": ["add", "multiply", "max", "min", "overlay"], "default": "add", "description": "How the noise combines with the heights so far. multiply, max, min and overlay read the noise's sign: shape a region with multiply and range = [0.0, 1.0]" }
                        })),
                        height_op("flatten", "Pull heights below (or above) a level toward it: valley floors, plateaus, lake beds", json!({
                            "height": { "type": "number", "default": 0.1, "description": "The level, in the heights' units so far (normalizing comes after the last layer)" },
                            "falloff": { "type": "number", "minimum": 0.0, "default": 0.05, "description": "Distance from the level over which the pull fades in; 0 cuts flat" },
                            "mode": { "type": "string", "enum": ["below", "above"], "default": "below", "description": "below raises what is under the level (a flat floor); above lowers what is over it (a plateau)" }
                        })),
                        height_op("erosion", "Wear the heights: thermal slumps steep slopes, hydraulic rolls seeded droplets downhill to carve branching gullies and lay fans", json!({
                            "kind": { "type": "string", "enum": ["thermal", "hydraulic"], "default": "thermal", "description": "thermal softens slopes steeper than talus_angle (reads iterations, talus_angle); hydraulic carves gullies and fans (reads rainfall, radius, rain_min_height)" },
                            "iterations": { "x-when": { "kind": ["thermal"] }, "type": "integer", "minimum": 0, "default": 50, "description": "Passes over the whole map; the bake's cost grows with it" },
                            "talus_angle": { "x-when": { "kind": ["thermal"] }, "type": "number", "minimum": 0.0, "default": 0.6, "description": "The steepest slope left alone" },
                            "strength": { "type": "number", "minimum": 0.0, "maximum": 1.0, "default": 0.3, "description": "Thermal: the share of the excess each pass moves. Hydraulic: how fast a droplet picks up soil" },
                            "rainfall": { "x-when": { "kind": ["hydraulic"] }, "type": "number", "minimum": 0.0, "default": 1.0, "description": "Droplets rained for each texel of the map (1.0 is one per texel, so a value wears any resolution alike); 0.3 is light wear, 1 clear gullies, 3 badlands; the bake's cost grows with it" },
                            "radius": { "x-when": { "kind": ["hydraulic"] }, "type": "number", "minimum": 0.5, "default": 3.0, "description": "The radius in texels a droplet erodes over; wider is broader, softer gullies" },
                            "rain_min_height": { "x-when": { "kind": ["hydraulic"] }, "type": "number", "description": "Droplets start only where the height is at least this, in the heights' units so far (as flatten's height), so the rain falls on land and not the sea floor. Unset: anywhere" }
                        })),
                        height_op("falloff", "Say where the land is: a shape over the map keeps the heights so far where it is 1 and sinks them where it is 0. Map coordinates run 0..1, u along +X and v along +Z. Put it after the noise and before erosion; a noise layer after it brings land back to the border", falloff_keys())
                    ]
                }
            },
            "splat_rules": {
                "type": "array",
                "description": "Paint the four surface layers: each texel takes every rule whose height and slope it fits, weighted toward the middle of the rule's band, and the weights are normalized. A texel no rule covers is `[splat] fallback`'s (layer 0 unless it says)",
                "items": splat_rule(json!({
                    "layer": { "type": "integer", "minimum": 0, "maximum": 3, "description": "The layer painted: 0 to 3 (the splat map's R, G, B, A)" },
                    "height_min": { "type": "number", "minimum": 0.0, "maximum": 1.0, "default": 0.0, "description": "Lowest normalized height the rule paints" },
                    "height_max": { "type": "number", "minimum": 0.0, "maximum": 1.0, "default": 1.0, "description": "Highest normalized height the rule paints" },
                    "slope_min": { "type": "number", "minimum": 0.0, "description": "Gentlest slope (rise over run: 1 is 45 degrees) the rule paints; its weight fades in above it, as 1 - slope_min / slope. Unset: no floor" },
                    "slope_max": { "type": "number", "minimum": 0.0, "description": "Steepest slope (rise over run: 1 is 45 degrees) the rule paints; its weight fades out toward it, as 1 - slope / slope_max. Unset: no ceiling" },
                    "noise_amount": { "type": "number", "minimum": 0.0, "maximum": 1.0, "default": 0.0, "description": "How much seeded noise breaks up the rule's edges" },
                    "noise_scale": { "type": "number", "exclusiveMinimum": 0.0, "default": 4.0, "description": "Noise features across the terrain" }
                }))
            },
            "splat": table("splat table", "What the splat rules leave undecided", json!({
                "fallback": { "anyOf": [{ "type": "integer", "minimum": 0, "maximum": 3 }, { "type": "string", "enum": ["none"] }], "default": 0, "description": "What a texel no rule covers is painted: a layer, 0 to 3, at full weight, or \"none\" for no layer (weights of 0: no grass grows there, and the terrain draws it black). `flint gen` says how much of the map it took" }
            })),
            "textures": table("textures table", "The terrain component's surface textures and material; not read by the bake", json!({
                "texture_tile": { "type": "number", "exclusiveMinimum": 0.0, "default": 16.0, "description": "Times each layer's texture repeats across the terrain" },
                "metallic": { "type": "number", "minimum": 0.0, "maximum": 1.0, "default": 0.0, "description": "Metallic factor" },
                "roughness": { "type": "number", "minimum": 0.0, "maximum": 1.0, "default": 0.85, "description": "Roughness factor" },
                "layers": table("layers table", "Each splat layer's texture", json!({
                    "layer0": texture_layer.clone(),
                    "layer1": texture_layer.clone(),
                    "layer2": texture_layer.clone(),
                    "layer3": texture_layer
                }))
            })),
            "grass": grass_schema(),
            "scatter": {
                "type": "array",
                "description": "What grows on the terrain (#1825): each rule places a model over the ground where its height, slope and layer allow, no two closer than `spacing`, spawned as the terrain's children when the scene loads. The terrain's seed and the rule's name decide every placement. Not read by the bake",
                "items": scatter_rule()
            },
            "rock": {
                "type": "array",
                "description": "Rock set into the terrain (#1988): each rule stands convex pieces along a line (a ledge's wall, a slot's two, a fin), the ground lowered under them and banked against their feet, each a static hull to stand against, spawned as the terrain's children when the scene loads. The terrain's seed and the rule's name decide every piece. Not read by the bake: `flint gen`'s heightmap is the land before rock",
                "items": rock_rule()
            }
        },
        "additionalProperties": false
    })
}

/// One `[[scatter]]` rule (#1825): closed, and its `name` required. A
/// model is a `model` name, or `models`: each a name or `{ asset, weight }`.
fn scatter_rule() -> Json {
    let model = json!({ "anyOf": [
        { "type": "string" },
        table("weighted model", "A model and how often it is picked against the rule's others", json!({
            "asset": { "type": "string", "description": "The model, found as the rule's `model` is" },
            "weight": { "type": "number", "exclusiveMinimum": 0.0, "default": 1.0, "description": "Its share of the picks" }
        }))
    ]});
    let mut rule = table(
        "scatter rule",
        "A model placed over the ground by height, slope and layer",
        json!({
            "name": { "type": "string", "description": "The rule's name: its seed, and its placements' names (`<terrain>__<name>_<column>_<row>`)" },
            "model": { "type": "string", "description": format!("The model each placement draws: {}", flint_terrain::scatter::MODEL_LOOKUP) },
            "models": { "type": "array", "items": model, "description": "Several models, each a name or `{ asset, weight }` (each found as `model` is), picked by weight (with `model` at weight 1)" },
            "density": { "type": "number", "exclusiveMinimum": 0.0, "default": 0.01, "description": "Placements a square metre where every test passes in full; a fading test thins it, and `spacing` caps it" },
            "spacing": { "type": "number", "exclusiveMinimum": 0.0, "default": 2.0, "description": "No two of the rule's placements closer than this, in metres" },
            "height_min": { "type": "number", "minimum": 0.0, "maximum": 1.0, "default": 0.0, "description": "Lowest normalized height the rule places at" },
            "height_max": { "type": "number", "minimum": 0.0, "maximum": 1.0, "default": 1.0, "description": "Highest normalized height the rule places at" },
            "height_fade": { "type": "number", "minimum": 0.0, "maximum": 1.0, "default": 0.1, "description": "The share of the height band each inner end fades over: 0.1 (a splat rule's) is a sharp treeline, 0.5 a forest that thins all the way up" },
            "slope_min": { "type": "number", "minimum": 0.0, "description": "Gentlest slope (rise over run) the rule places on, fading as a splat rule's. Unset: no floor" },
            "slope_max": { "type": "number", "minimum": 0.0, "description": "Steepest slope (rise over run) the rule places on, fading as a splat rule's. Unset: no ceiling" },
            "layer": { "type": "integer", "minimum": 0, "maximum": 3, "description": "The splat layer the ground must be painted. Unset: any" },
            "layer_min": { "type": "number", "minimum": 0.0, "maximum": 1.0, "default": 0.5, "description": "The least share of the texel `layer` must have" },
            "noise_amount": { "type": "number", "minimum": 0.0, "default": 0.0, "description": "How much seeded noise breaks the density into clumps and glades" },
            "noise_scale": { "type": "number", "exclusiveMinimum": 0.0, "default": 4.0, "description": "Noise features across the terrain" },
            "falloff": { "type": "array", "items": table("scatter falloff", "A shape over the map, as a falloff height layer's, shaping the rule's density", falloff_keys()), "description": "Where the rule grows by design (#1989): falloffs run in order on a factor of `density` that starts at 1. sink and multiply multiply it by the shape (a stand fading out over its width; inverted, a gap through one: an inverted line is a route's way through, no trunk within its radius); add raises it by the shape times amplitude (a stand denser than the forest round it). Map coordinates run 0..1, u along +X and v along +Z; spacing still caps what fits" },
            "scale": { "type": "array", "items": { "type": "number", "exclusiveMinimum": 0.0 }, "minItems": 2, "maxItems": 2, "default": [1.0, 1.0], "description": "The uniform scale, picked between the two" },
            "yaw": { "type": "number", "minimum": 0.0, "default": 360.0, "description": "Turned about Y by up to this many degrees" },
            "sink": { "type": "number", "default": 0.0, "description": "Sunk into the ground this many metres (times the scale)" },
            "collider": { "anyOf": [
                { "type": "boolean", "const": false },
                table("trunk collider", "A static capsule standing on the ground, in the model's metres, scaled with it", json!({
                    "radius": { "type": "number", "exclusiveMinimum": 0.0, "description": "The capsule's radius" },
                    "height": { "type": "number", "exclusiveMinimum": 0.0, "description": "The capsule's height, from the ground up" }
                }))
            ], "default": false, "description": "A static collider on each placement: `{ radius, height }`, or `false` (the default) for none" },
            "rock_clearance": { "type": "number", "minimum": 0.0, "default": 2.0, "description": "Metres of snow kept between a trunk (its collider's radius, when it has one) and the recipe's rock (#2280): no placement in a piece, in the way between a wall's line and its face, or within this of either. 0 lets a tree stand against a face" },
            "max": { "type": "integer", "minimum": 0, "description": "At most this many placements; the rest are left out. A terrain places at most 100,000, with a warning past it" },
            "impostor": table("impostor", "Past a distance each placement draws as its impostor (#1892): a card baked from the model, all of a kind in one draw. Unset: a mesh at every distance", json!({
                "distance": { "type": "number", "exclusiveMinimum": 0.0, "default": 250.0, "description": "Metres from the camera to a tree where its card starts to take over from its mesh (times the draw-distance scale)" },
                "fade": { "type": "number", "minimum": 0.0, "default": 40.0, "description": "Metres over which mesh and card trade pixels (a dither), so neither pops" },
                "mesh": { "type": "boolean", "default": true, "description": "false: only ever a card, with no entity, mesh or collider; such trees count toward their own limit of 1,000,000, not the 100,000" },
                "thin": { "type": "number", "minimum": 0.0, "default": 0.0, "description": "Past this many metres the cards thin out: a tree is kept while its rank is under thin / distance, shrinking away as it goes, the rest widened (up to 1.5 times) to cover. 0: never" },
                "tile": { "type": "number", "minimum": 0.0, "default": 0.0, "description": "Past this many metres from the camera to a tile's centre a square of ground's trees are one canopy laid over their crowns, so the far forest costs the same however many trees; the cards give way to it over a quarter of this again, a tile at a time. A far ring grows the rule's forest this way to the horizon. 0: never" }
            }))
        }),
    );
    rule["required"] = json!(["name"]);
    rule
}

/// One `[[rock]]` rule (#1988): closed, and its `name` required.
fn rock_rule() -> Json {
    let mut rule = table(
        "rock rule",
        "Pieces of rock along a line, facing it",
        json!({
            "name": { "type": "string", "description": "The rule's name: its seed, and its pieces' names (`<terrain>__rock_<name>_<n>`)" },
            "points": { "type": "array", "items": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }, "description": "The line, `[u, v]` map points in order (u along +X, v along +Z, 0 to 1): a `line` falloff's own. At least two" },
            "side": { "type": "string", "enum": ["left", "right", "both", "fin"], "default": "left", "description": "Where the rock stands: left or right of the line going from its first point, both (a slot between two walls), or fin (a blade astride it, a face each side)" },
            "offset": { "type": "number", "minimum": 0.0, "default": 0.0, "description": "Metres from the line to each face, never nearer round a bend: half a slot's width, half a fin's thickness" },
            "height": { "type": "number", "minimum": 0.0, "default": 8.0, "description": "How high the face stands, in metres over the ground at its foot (`from = \"foot\"`, varied 0.8 to 1.15) or over the ground on the line (`from = \"line\"`: 0 is a lip flush with a shelf)" },
            "from": { "type": "string", "enum": ["foot", "line"], "default": "foot", "description": "What `height` is measured from" },
            "depth": { "type": "number", "exclusiveMinimum": 0.0, "default": 4.0, "description": "How far each piece reaches back from its face, in metres (a fin's is twice `offset`)" },
            "piece": { "type": "number", "exclusiveMinimum": 0.0, "default": 5.0, "description": "Each piece's length along the line, in metres (evened out over the line)" },
            "sink": { "type": "number", "minimum": 0.0, "default": 1.5, "description": "How far under the lowest ground beneath it a piece reaches" },
            "bank": { "type": "number", "minimum": 0.0, "default": 0.3, "description": "How far up the face the snow banks against it, in metres. 0: none" },
            "bank_width": { "type": "number", "exclusiveMinimum": 0.0, "default": 2.5, "description": "How far out from the face the bank reaches, in metres" },
            "straight": { "type": "number", "minimum": 0.0, "default": 2.0, "description": "How high the face stays one plane over its foot, in metres: the band a skier slides along meets no edge. Above it the face falls back, broken" },
            "color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3, "default": [0.42, 0.42, 0.45], "description": "The rock's colour, sRGB: what its textured face averages to" },
            "snow": { "type": "number", "minimum": 0.0, "maximum": 1.0, "default": 0.7, "description": "How much snow its ledges hold: 0 bare, 1 every ledge white. It lies by how much a face looks up, toward the back of a ledge and high on a piece, in patches" },
            "strata": { "type": "number", "exclusiveMinimum": 0.0, "default": 1.0, "description": "How thick the rock's beds are, a scale: 1 is beds 0.25 to 2.2 m thick. The beds lie at the same heights in every rule, so neighbouring pieces read as one face" },
            "dip": { "type": "number", "minimum": -45.0, "maximum": 45.0, "default": 0.0, "description": "How steeply the beds tilt along the line, in degrees: rising from its first point to its last, falling if under 0" },
            "overhang": { "type": "number", "minimum": 0.0, "maximum": 1.0, "default": 0.4, "description": "The share of a band's runs of pieces with a roof jutting over the face, always a metre and a half above `straight`. A fin has none, nor a line's ends" },
            "roughness": { "type": "number", "minimum": 0.0, "maximum": 1.0, "default": 0.85, "description": "The rock's roughness" },
            "collider": { "type": "boolean", "default": true, "description": "A static collider on each piece, its hull. false: drawn only" }
        }),
    );
    rule["required"] = json!(["name"]);
    rule
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{validate_params, GeneratorRegistry, ParamIssue};

    const MEADOW: &str = include_str!(
        "../../../../../../../tests/fixtures/scenes/terrain/rolling_meadow.terrain.toml"
    );
    const ISLAND: &str =
        include_str!("../../../../../../../tests/fixtures/scenes/terrain/island.terrain.toml");
    const LINES: &str =
        include_str!("../../../../../../../tests/fixtures/scenes/terrain/lines.terrain.toml");
    /// `fnv` of the line recipe's height and splat pixels, as SkiMountain's
    /// subtree bakes them (#1986): its `flint gen`'s two PNGs, decoded
    /// (heights as little-endian samples), give these.
    const LINES_HEIGHT: u64 = 0x17ea_ec25_7698_fede;
    const LINES_SPLAT: u64 = 0x4504_c121_e128_21ba;

    fn small() -> &'static str {
        r#"
[meta]
name = "small"

[seed]
mode = "fixed"
value = 7

[geometry]
resolution = 24

[[height_layers]]
op = "noise"
octaves = 3

[[height_layers]]
op = "erosion"
kind = "hydraulic"
rainfall = 0.5

[[splat_rules]]
layer = 0
height_max = 0.5
noise_amount = 0.2

[[splat_rules]]
layer = 2
height_min = 0.4
"#
    }

    fn generate(spec: &ProcGenSpec) -> Vec<ImageData> {
        GeneratorRegistry::with_built_ins()
            .generate_from_spec(spec)
            .unwrap()
            .into_image_set()
            .unwrap()
    }

    /// Done-when: the heightmap stays 16-bit and is the bake's, byte for byte.
    #[test]
    fn the_maps_are_the_bakes_byte_for_byte() {
        for text in [small(), MEADOW] {
            let (terrain, _) = TerrainSpec::parse_checked(text).unwrap();
            let maps = flint_terrain::bake(&terrain, terrain.seed.value);
            let images = generate(&from_terrain_toml(text).unwrap());
            assert_eq!(images.len(), 2);
            let (height, splat) = (&images[0], &images[1]);
            assert_eq!(height.format, crate::PixelFormat::L16);
            assert_eq!(height.channel_semantics, ChannelSemantics::Height);
            assert_eq!(splat.channel_semantics, ChannelSemantics::Splat);
            assert_eq!(
                height.to_png_bytes().unwrap(),
                maps.heightmap_png().unwrap()
            );
            assert_eq!(splat.to_png_bytes().unwrap(), maps.splat_png().unwrap());
        }
    }

    #[test]
    fn the_written_heightmap_reads_back_as_16_bit() {
        let images = generate(&from_terrain_toml(small()).unwrap());
        let dir = std::env::temp_dir().join(format!("flint_terrain_v1_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("h.png");
        images[0].save_png(&file).unwrap();
        let back = crate::read_png(&file, ChannelSemantics::Height).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(back, images[0]);
    }

    #[test]
    fn a_terrain_file_maps_its_meta_and_seed() {
        let spec = from_terrain_toml(small()).unwrap();
        assert_eq!(spec.generator, "terrain_v1");
        assert_eq!(spec.meta.name, "small");
        assert_eq!(spec.meta.version, "1.0.0");
        assert_eq!(
            (spec.seed.mode, spec.seed.value),
            (SeedMode::Fixed, Some(7))
        );
        let keys: Vec<&String> = spec.params.as_table().unwrap().keys().collect();
        assert_eq!(keys, ["geometry", "height_layers", "splat_rules"]);

        let random =
            from_terrain_toml("[meta]\nname = \"r\"\n[seed]\nmode = \"random\"\n").unwrap();
        assert_eq!(
            (random.seed.mode, random.seed.value),
            (SeedMode::Random, None)
        );
        let unseeded = from_terrain_toml("[meta]\nname = \"u\"\n").unwrap();
        assert_eq!(
            unseeded.seed.value,
            Some(42),
            "a terrain spec's seed defaults to 42"
        );
        assert!(from_terrain_toml("[geometry]\nresolution = 8\n").is_err());
    }

    /// A terrain spec written either way bakes the same maps.
    #[test]
    fn the_procgen_spelling_bakes_the_same_maps() {
        let from_file = from_terrain_toml(small()).unwrap();
        let text = toml::to_string(&from_file).unwrap();
        let reparsed = ProcGenSpec::parse(&text).unwrap();
        assert_eq!(generate(&reparsed), generate(&from_file));
    }

    #[test]
    fn the_fixture_and_the_editors_default_have_nothing_unread() {
        let default = toml::to_string(&TerrainSpec::default_spec("d")).unwrap();
        for text in [MEADOW, ISLAND, LINES, small(), default.as_str()] {
            let spec = from_terrain_toml(text).unwrap();
            let issues = validate_params(&param_schema(), &spec.params);
            assert!(issues.is_empty(), "{issues:?}");
        }
    }

    /// The schema knows every key the terrain types read, at every depth: a
    /// spec with every field written (grass and four texture layers too)
    /// validates clean, so a field added to the terrain format without a
    /// schema entry fails here.
    #[test]
    fn the_schema_covers_every_field_of_the_format() {
        let mut full = TerrainSpec::default_spec("full");
        full.height_layers = vec![
            toml::from_str("op = \"noise\"").unwrap(),
            toml::from_str("op = \"flatten\"").unwrap(),
            toml::from_str("op = \"erosion\"").unwrap(),
            // An erosion layer writes only its kind's keys (#1693)
            toml::from_str("op = \"erosion\"\nkind = \"hydraulic\"\nrain_min_height = 0.1")
                .unwrap(),
            toml::from_str("op = \"falloff\"").unwrap(),
        ];
        full.splat_rules =
            vec![toml::from_str("layer = 1\nslope_min = 0.5\nslope_max = 2.0").unwrap()];
        full.grass = Some(toml::from_str("enabled = true\ndensity = 12.0").unwrap());
        // Every scatter key written, both model forms and the collider's
        // table (#1825)
        full.scatter = vec![toml::from_str(
            "name = \"pines\"\nmodel = \"pine\"\n\
             models = [\"fir\", { asset = \"spruce\", weight = 2.0 }]\n\
             slope_min = 0.1\nslope_max = 0.9\nlayer = 0\nmax = 100\n\
             collider = { radius = 0.3, height = 5.0 }\n\
             falloff = [{ shape = \"line\", points = [[0.1, 0.5], [0.9, 0.5]], \
             radii = [0.02, 0.03], weights = [1.0, 0.5], invert = true }, \
             { shape = \"radial\", blend = \"add\", amplitude = 2.0 }]",
        )
        .unwrap()];
        // Every rock key written (#1988)
        full.rock = vec![toml::from_str(
            "name = \"slot\"\npoints = [[0.2, 0.5], [0.8, 0.5]]\nside = \"both\"\n\
             from = \"line\"\ncollider = false",
        )
        .unwrap()];
        let layer = || {
            Some(flint_terrain::spec::TextureLayer {
                path: "t.png".into(),
                label: "t".into(),
                normal: Some("t_normal.png".into()),
                roughness: Some(0.2),
                triplanar: Some(true),
                sparkle: Some(0.5),
            })
        };
        let l = &mut full.textures.layers;
        (l.layer0, l.layer1, l.layer2, l.layer3) = (layer(), layer(), layer(), layer());
        let spec = from_terrain_toml(&toml::to_string(&full).unwrap()).unwrap();
        let issues = validate_params(&param_schema(), &spec.params);
        assert!(issues.is_empty(), "{issues:?}");
    }

    /// What `parse_checked` reported as unread, the schema reports too.
    /// `[grass]` is the grass package's (#1863), whose keys `flint check`
    /// holds: open here.
    #[test]
    fn typos_are_named_by_path() {
        let text = format!(
            "{}\n[grass]\nwind_sped = 2.0\n[[height_layers]]\nop = \"noise\"\noctave = 8\n",
            small()
        );
        let spec = from_terrain_toml(&text).unwrap();
        let keys: Vec<String> = validate_params(&param_schema(), &spec.params)
            .iter()
            .map(|i| i.key().to_string())
            .collect();
        assert_eq!(keys, ["height_layers[2].octave"]);

        // A top-level key goes before the first table, or a table holds it
        let spec = from_terrain_toml(&format!("heigth_layers = []\n{}", small())).unwrap();
        let issues = validate_params(&param_schema(), &spec.params);
        assert!(
            matches!(&issues[..], [ParamIssue::Unknown { key, suggestion: Some(s), .. }]
                if key == "heigth_layers" && s == "height_layers"),
            "{issues:?}"
        );
    }

    /// #1693: hydraulic erosion counts `rainfall`, so an old recipe's
    /// `iterations` on it is said to do nothing, here as in `parse_checked`.
    #[test]
    fn an_erosion_key_of_the_other_kind_is_inapplicable() {
        let spec = from_terrain_toml(
            "[meta]\nname = \"x\"\n\
             [[height_layers]]\nop = \"erosion\"\nkind = \"hydraulic\"\niterations = 120000\n\
             [[height_layers]]\nop = \"erosion\"\nrainfall = 2.0\n",
        )
        .unwrap();
        let issues = validate_params(&param_schema(), &spec.params);
        let found: Vec<(&str, &str)> = issues
            .iter()
            .map(|i| match i {
                ParamIssue::Inapplicable { key, actual, .. } => (key.as_str(), actual.as_str()),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            found,
            [
                ("height_layers[0].iterations", "hydraulic"),
                ("height_layers[1].rainfall", "thermal")
            ]
        );
    }

    #[test]
    fn values_it_cant_use_are_errors() {
        let spec = from_terrain_toml(
            "[meta]\nname = \"x\"\n[[height_layers]]\nop = \"sculpt\"\n[[splat_rules]]\nlayer = 4\n",
        )
        .unwrap();
        let issues = validate_params(&param_schema(), &spec.params);
        let keys: Vec<&str> = issues
            .iter()
            .filter(|i| i.is_error())
            .map(|i| i.key())
            .collect();
        assert_eq!(keys, ["height_layers[0].op", "splat_rules[0].layer"]);
    }

    /// Done-when of #1696: a spec whose rules miss a band says what takes
    /// it, and the share `flint gen` reports is the bake's.
    #[test]
    fn the_uncovered_share_is_the_bakes() {
        for fallback in ["2", "\"none\""] {
            // Only layer 2 above 0.4: the low ground is no rule's
            let rules = small().replace(
                "[[splat_rules]]\nlayer = 0\nheight_max = 0.5\nnoise_amount = 0.2\n",
                "",
            );
            let text = format!("{rules}\n[splat]\nfallback = {fallback}\n");
            let spec = from_terrain_toml(&text).unwrap();
            assert!(validate_params(&param_schema(), &spec.params).is_empty());
            let (terrain, _) = TerrainSpec::parse_checked(&text).unwrap();
            let maps = flint_terrain::bake(&terrain, 7);
            assert!(maps.uncovered > 0, "the low ground is covered");
            let images = generate(&spec);
            let got = uncovered_of(&spec, &images[0]).unwrap();
            assert_eq!(got.share, maps.uncovered_share(), "{fallback}");
            assert_eq!(got.fallback, terrain.splat.fallback.layer());
        }
        let images = generate(&from_terrain_toml(small()).unwrap());
        let full = uncovered_of(&from_terrain_toml(small()).unwrap(), &images[0]).unwrap();
        assert_eq!(full.share, 0.0, "small()'s rules cover everything");
    }

    /// `[splat] fallback` is a layer or "none", and the schema says which
    /// is wrong and how.
    #[test]
    fn the_fallback_is_checked_as_a_layer_or_none() {
        let issues = |v: &str| {
            let spec =
                from_terrain_toml(&format!("[meta]\nname = \"x\"\n[splat]\nfallback = {v}\n"))
                    .unwrap();
            validate_params(&param_schema(), &spec.params)
        };
        for good in ["0", "3", "\"none\""] {
            assert!(issues(good).is_empty(), "{good}: {:?}", issues(good));
        }
        assert!(
            matches!(&issues("5")[..], [ParamIssue::OutOfRange { key, .. }] if key == "splat.fallback"),
            "{:?}",
            issues("5")
        );
        assert!(
            matches!(&issues("\"sand\"")[..], [ParamIssue::NotInEnum { key, .. }] if key == "splat.fallback"),
            "{:?}",
            issues("\"sand\"")
        );
        assert!(
            matches!(&issues("true")[..], [ParamIssue::WrongType { .. }]),
            "{:?}",
            issues("true")
        );
    }

    /// FNV-1a over bytes: a fingerprint of a map to pin a bake to.
    fn fnv(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// #1986's done-when: a recipe of line falloffs (a cliff band with a
    /// break masked out, a gully that narrows and fades, an arête) bakes the
    /// heights and splat SkiMountain's subtree baked from it: its `flint
    /// gen` (the engine at SkiMountain d001e1a0) wrote PNGs byte for byte
    /// this branch's, and these are their maps' fingerprints. Also a fixed
    /// point for the line shape: a change to how it reads moves them.
    #[test]
    fn a_line_recipe_bakes_skimountains_heights() {
        let spec = from_terrain_toml(LINES).unwrap();
        assert!(validate_params(&param_schema(), &spec.params).is_empty());
        let images = generate(&spec);
        let (height, splat) = (&images[0], &images[1]);
        assert_eq!((height.width, height.height), (257, 257));
        assert_eq!(
            (fnv(&height.pixels), fnv(&splat.pixels)),
            (LINES_HEIGHT, LINES_SPLAT),
            "the line recipe's bake moved: {:#x} {:#x}",
            fnv(&height.pixels),
            fnv(&splat.pixels)
        );
    }

    /// #1986's done-when: the widest map is 4097 samples, one more than a
    /// power of two, so a range of it cuts into 2, 4, 8 or 16 tiles a side
    /// (`resolution - 1` must divide by `tiles`): 4 km at 1 m in 4 x 4,
    /// as SkiMountain's run is. 4096 couldn't be cut at all.
    #[test]
    fn a_4097_sample_range_in_4_x_4_tiles_bakes() {
        let spec = from_terrain_toml(
            "[meta]\nname = \"wide\"\n[geometry]\nwidth = 4096.0\ndepth = 4096.0\n\
             resolution = 4097\ntiles = 4\n\
             [[height_layers]]\nop = \"falloff\"\nshape = \"gradient\"\n\
             center = [0.5, 0.0]\ndirection = [0.0, 1.0]\nwidth = 1.0\nblend = \"add\"\n",
        )
        .unwrap();
        let images = generate(&spec);
        assert_eq!((images[0].width, images[0].height), (4097, 4097));
        for tiles in [2, 4, 8, 16] {
            assert_eq!(
                flint_terrain::tile::tile_samples(4097, tiles),
                Ok(4096 / tiles + 1)
            );
            assert!(flint_terrain::tile::tile_samples(4096, tiles).is_err());
        }
    }

    #[test]
    fn an_oversized_map_is_refused_before_baking() {
        let spec =
            from_terrain_toml("[meta]\nname = \"x\"\n[geometry]\nresolution = 9000\n").unwrap();
        let err = GeneratorRegistry::with_built_ins()
            .generate_from_spec(&spec)
            .unwrap_err();
        assert!(err.to_string().contains("4097"), "{err}");
    }

    #[test]
    fn the_estimate_grows_with_the_recipe() {
        let g = TerrainGenerator;
        let small = g.estimate_cost(&from_terrain_toml(small()).unwrap());
        let meadow = g.estimate_cost(&from_terrain_toml(MEADOW).unwrap());
        assert_eq!(small.estimated_texture_bytes, 24 * 24 * 6);
        assert!(meadow.estimated_generation_ms > small.estimated_generation_ms);
    }

    /// #1695: `--describe terrain_v1` prints the noise layer's keys, `range`
    /// among them, and each noise type's raw range as the bake has it.
    #[test]
    fn describe_gives_each_noise_types_raw_range() {
        use flint_terrain::spec::NoiseType;
        let schema = param_schema();
        let branches = crate::tagged_branches(&schema);
        let noise = branches
            .iter()
            .find(|b| b.key == "height_layers" && b.value == "noise")
            .expect("the noise layer is a tagged branch");
        let text = crate::param_reference_text(noise.schema);
        assert!(text.contains("range        list of numbers"), "{text}");
        let shown = |t: NoiseType| {
            let [lo, hi] = t.raw_range();
            format!("{lo}..{hi}")
        };
        let signed = [NoiseType::Perlin, NoiseType::Simplex, NoiseType::Value];
        assert!(signed.iter().all(|&t| shown(t) == shown(NoiseType::Perlin)));
        let said = format!(
            "perlin, simplex and value {} (signed), ridged {}",
            shown(NoiseType::Perlin),
            shown(NoiseType::Ridged)
        );
        assert!(text.contains(&said), "{said} not in:\n{text}");
        // Every op is a branch, so flatten, erosion and falloff print their
        // keys too
        let ops: Vec<&str> = branches.iter().map(|b| b.value).collect();
        assert_eq!(ops, ["noise", "flatten", "erosion", "falloff"]);
    }

    /// A layer's `range` reaches the bake: the procgen spelling with it
    /// bakes what the terrain types do, and differently from without.
    #[test]
    fn a_range_reaches_the_bake() {
        let ranged = format!(
            "{}\n[[height_layers]]\nop = \"noise\"\nblend = \"multiply\"\nrange = [0.0, 1.0]\n",
            small()
        );
        let raw = ranged.replace("range = [0.0, 1.0]\n", "");
        let spec = from_terrain_toml(&ranged).unwrap();
        assert!(validate_params(&param_schema(), &spec.params).is_empty());
        let terrain = terrain_spec(&spec, 3).unwrap();
        let flint_terrain::spec::HeightLayer::Noise(n) = terrain.height_layers.last().unwrap()
        else {
            panic!("the last layer is noise")
        };
        assert_eq!(n.range, Some([0.0, 1.0]));
        assert_ne!(
            generate(&spec),
            generate(&from_terrain_toml(&raw).unwrap()),
            "range changed nothing"
        );
    }
}
