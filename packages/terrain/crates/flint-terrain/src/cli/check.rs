//! What `flint check` and `flint validate` hold a terrain to beyond its
//! schema (#1697): the recipe its `spec` names, read as the binder reads it.
//! A spec that doesn't parse is a `bad-terrain-spec` error, and a key in it
//! nothing reads a warning of the same code, on the spec's file. A key the
//! component writes with another value than its recipe's is an
//! `overrides-spec` warning: the component's wins at load, so the scene
//! still plays, but the two copies have drifted, which is what naming the
//! recipe was meant to end. So is a `heightmap` or `splat_map` beside a
//! `spec`, which draws in place of the bake.
//!
//! A recipe's `[grass]` is the grass package's (#1863): the terrain carries
//! it unread, so its keys are held here to the `grass.*` fields that
//! package's `[with.terrain]` schema part adds to the `terrain` component,
//! each `[grass] key` as the component's `grass.key` (`grass_keys`). With
//! no grass package in the project the schema has none, and the table is
//! said to grow nothing.
//!
//! A spec the search can't find is the asset pass's `missing-asset`
//! (`terrain.spec` is one of its fields), so it isn't said again here.
//! Registered on the kernel's `SceneChecks` point ([`super::extensions`]).

use crate::components as comp;
use crate::scatter::{beside_recipe, model_asset, MODEL_LOOKUP};
use crate::source::{spec_path, SpecSource};
use crate::terrain::SPEC_KEYS;
use crate::TerrainConfig;
use flint_core::diagnostic::codes;
use flint_core::project::{AssetKind, Project};
use flint_core::toml_util::reads_same;
use flint_core::Diagnostic;
use flint_ecs::ComponentView;
use flint_package::cli::TableCheck;
use std::path::Path;

/// Every terrain of the scene that names a recipe, against it.
pub fn check(at: &TableCheck) -> Vec<Diagnostic> {
    let Some(world) = at.world else {
        return Vec::new();
    };
    let scene_dir = at.scene.parent().unwrap_or(Path::new(""));
    let mut out = Vec::new();
    // A range's tiles share a recipe: its rules are said once
    let mut seen_far = std::collections::HashSet::new();
    for entity in world.all_entities() {
        let view = world.view(entity.id, comp::TERRAIN);
        let on_terrain = |d: Diagnostic, field: &str| {
            d.file(at.scene)
                .entity(entity.name.clone())
                .component(comp::TERRAIN)
                .field(field.to_string())
        };
        let spec = spec_path(&view, at.project, scene_dir);
        // A tile with no recipe to be cut from (#1888)
        if spec.is_none() && view.has("tile") {
            out.push(
                on_terrain(
                    Diagnostic::error(
                        codes::BAD_TERRAIN_SPEC,
                        "names a `tile` but no `spec`: a tile is cut from its recipe's range",
                    ),
                    "tile",
                )
                .hint("the terrain isn't drawn"),
            );
        }
        let Some(Ok(path)) = spec else {
            continue;
        };
        let source = match SpecSource::read(&path) {
            Ok(source) => source,
            Err(e) => {
                out.push(
                    on_terrain(Diagnostic::error(codes::BAD_TERRAIN_SPEC, e), "spec")
                        .hint("the terrain isn't drawn until its recipe parses"),
                );
                continue;
            }
        };
        for issue in &source.issues {
            out.push(
                Diagnostic::warning(codes::BAD_TERRAIN_SPEC, issue.message.clone())
                    .file(&path)
                    .field(issue.path.clone())
                    .hint(format!(
                        "the recipe of entity '{}' in {}",
                        entity.name,
                        flint_core::project::shown(at.scene)
                    )),
            );
        }
        out.extend(tile_problems(&view, &source).into_iter().map(|e| {
            on_terrain(Diagnostic::error(codes::BAD_TERRAIN_SPEC, e), "tile")
                .hint("the terrain isn't drawn")
        }));
        out.extend(missing_models(&source, &path, &entity.name, at, scene_dir));
        if crate::stream::streams(&view) {
            out.extend(
                streamed_without_cards(&source, &path, &entity.name, at, scene_dir)
                    .into_iter()
                    .filter(|d| seen_far.insert((path.clone(), d.field.clone()))),
            );
        }
        out.extend(grass_keys(&source, at.registry).into_iter().map(|d| {
            // A near name the schema found says more than whose recipe
            match d.hint {
                Some(_) => d.file(&path),
                None => d.file(&path).hint(format!(
                    "the recipe of entity '{}' in {}",
                    entity.name,
                    flint_core::project::shown(at.scene)
                )),
            }
        }));
        let spec = TerrainConfig::from_spec(&source, scene_dir);
        // The recipe as the scene names it, not the path the search made
        let shown = view.str("spec", "").to_string();
        for (key, place) in SPEC_KEYS {
            let Some(written) = view.raw(key) else {
                continue;
            };
            let Some(theirs) = spec_value(&spec, key) else {
                continue;
            };
            if agrees(key, written, &theirs, at.project, scene_dir) {
                continue;
            }
            out.push(
                on_terrain(
                    Diagnostic::warning(
                        codes::OVERRIDES_SPEC,
                        format!(
                            "terrain.{key} = {} overrides {shown}'s {place} = {theirs}",
                            written
                        ),
                    ),
                    key,
                )
                .hint("the component's key wins; leave it out to take the recipe's, or change the recipe"),
            );
        }
        out.extend(
            grass_overrides(&view, &source, &shown)
                .into_iter()
                .map(|(key, d)| on_terrain(d, &key)),
        );
        for (key, what) in [("heightmap", "height layers"), ("splat_map", "splat rules")] {
            if view.opt_str(key).is_some_and(|s| !s.is_empty()) {
                out.push(
                    on_terrain(
                        Diagnostic::warning(
                            codes::OVERRIDES_SPEC,
                            format!(
                                "terrain.{key} stands in for the bake of {shown}: its {what} aren't drawn"
                            ),
                        ),
                        key,
                    )
                    .hint(format!("leave `{key}` out to draw what the recipe bakes")),
                );
            }
        }
    }
    out
}

/// Each `[[scatter]]` rule of a streamed terrain's recipe (#1979) whose
/// props draw nothing on a tile that isn't in: one with no `impostor` that
/// the load can't give the default to, a model of it having no glTF file
/// to bake a card of ([`crate::stream::bakes_cards`]: a procgen spec's
/// name). A warning on the recipe, at the rule. A model not found at all is
/// [`missing_models`]'s.
fn streamed_without_cards(
    source: &SpecSource,
    recipe: &Path,
    terrain: &str,
    at: &TableCheck,
    scene_dir: &Path,
) -> Vec<Diagnostic> {
    source
        .spec
        .scatter
        .iter()
        .enumerate()
        .filter(|(_, rule)| {
            let found = |name: &str| {
                let asset = model_asset(name, recipe, scene_dir);
                at.project
                    .resolve(AssetKind::Models, &asset, scene_dir)
                    .is_ok()
                    || at.project.resolve(AssetKind::Specs, name, scene_dir).is_ok()
            };
            rule.impostor.is_none()
                && rule.choices().iter().all(|(name, _)| found(name))
                && !crate::stream::bakes_cards(rule, recipe, at.project, scene_dir)
        })
        .map(|(i, rule)| {
            Diagnostic::warning(
                codes::BAD_TERRAIN_SPEC,
                format!(
                    "scatter rule '{}' has no `impostor` and no model file to bake one of: on a streamed range its props draw only within `load_radius`",
                    rule.name
                ),
            )
            .file(recipe)
            .field(format!("scatter[{i}]"))
            .hint(format!(
                "the recipe of entity '{terrain}' in {}: a tile that isn't in draws its stand-in and its far trees' cards; draw the rule with a `.glb` model to give it cards",
                flint_core::project::shown(at.scene),
            ))
        })
        .collect()
}

/// Each model a `[[scatter]]` rule names that is found neither as a model
/// file nor as a procgen spec's name, looked for where the spawn looks
/// (#1825, #1880: [`MODEL_LOOKUP`]): a `missing-asset` error on the recipe,
/// at the rule, with the paths tried. Each name once, however many rules
/// name it.
/// What keeps a `tile` from being cut from its recipe's range (#1888), as
/// `source::made_from` would refuse it, with no bake: the key's form, a
/// recipe that isn't a range or can't share its edges, a tile outside it, a
/// map of its own beside it.
fn tile_problems(view: &ComponentView<'_>, source: &SpecSource) -> Vec<String> {
    let Some(tile) = crate::tile::tile_key(view) else {
        return Vec::new();
    };
    let [c, r] = match tile {
        Ok(tile) => tile,
        Err(e) => return vec![e],
    };
    let mut out = Vec::new();
    let tiles = source.spec.geometry.tiles();
    if let Err(e) = crate::tile::tile_samples(crate::bake::map_resolution(&source.spec), tiles) {
        out.push(format!("tile [{c}, {r}]: {e}"));
    } else if c >= tiles || r >= tiles {
        out.push(format!(
            "tile [{c}, {r}] is outside its range of {tiles} x {tiles} (columns and rows from 0 to {})",
            tiles - 1
        ));
    }
    for key in ["heightmap", "splat_map"] {
        if !view.str(key, "").is_empty() {
            out.push(format!(
                "a tile is cut from its recipe's bake: it takes no `{key}`"
            ));
        }
    }
    out
}

fn missing_models(
    source: &SpecSource,
    recipe: &Path,
    terrain: &str,
    at: &TableCheck,
    scene_dir: &Path,
) -> Vec<Diagnostic> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (i, rule) in source.spec.scatter.iter().enumerate() {
        for (name, _) in rule.choices() {
            if !seen.insert(name.to_string()) {
                continue;
            }
            let asset = model_asset(name, recipe, scene_dir);
            let model = at.project.explain(AssetKind::Models, &asset, scene_dir);
            if model.found.is_some()
                || at
                    .project
                    .explain(AssetKind::Specs, name, scene_dir)
                    .found
                    .is_some()
            {
                continue;
            }
            // Beside the recipe first, for a model written as a file
            let mut tried: Vec<_> = beside_recipe(name, recipe).into_iter().collect();
            tried.extend(model.tried);
            out.push(
                Diagnostic::error(
                    codes::MISSING_ASSET,
                    format!("scatter rule '{}' names model '{name}', which isn't found", rule.name),
                )
                .file(recipe)
                .field(format!("scatter[{i}].model"))
                .hint(format!(
                    "the recipe of entity '{terrain}' in {}: neither a model file nor a procgen spec's name; its placements draw nothing. Where: {MODEL_LOOKUP}",
                    flint_core::project::shown(at.scene),
                ))
                .tried(tried),
            );
        }
    }
    out
}

/// The recipe's value of one of [`SPEC_KEYS`], as TOML. A texture layer
/// the recipe names none for is no disagreement: the component adds one.
fn spec_value(spec: &TerrainConfig, key: &str) -> Option<toml::Value> {
    let float = |v: f32| Some(toml::Value::Float(v as f64));
    match key {
        "width" => float(spec.width),
        "depth" => float(spec.depth),
        "height_scale" => float(spec.height_scale),
        "chunk_resolution" => Some(toml::Value::Integer(spec.chunk_resolution as i64)),
        "texture_tile" => float(spec.texture_tile),
        "metallic" => float(spec.metallic),
        "roughness" => float(spec.roughness),
        _ => {
            let (layer, what) = key.strip_prefix("layer")?.split_once('_')?;
            let layer = layer.parse::<usize>().ok()?;
            let surface = spec.layer_surfaces.get(layer)?;
            let path = |p: &String| (!p.is_empty()).then(|| toml::Value::String(p.clone()));
            match what {
                "texture" => path(&spec.layer_textures[layer]),
                "normal" => path(&surface.normal),
                // A layer the recipe gives no roughness takes the terrain's:
                // the component's is then no second copy
                "roughness" => surface.roughness.and_then(float),
                "triplanar" => Some(toml::Value::Boolean(surface.triplanar)),
                // A layer the recipe gives no sparkle has none
                "sparkle" => (surface.sparkle != 0.0)
                    .then_some(surface.sparkle)
                    .and_then(float),
                _ => None,
            }
        }
    }
}

/// Whether the component's value says what the recipe's does: numbers as
/// a file reads them back, texture paths by the file each finds.
fn agrees(
    key: &str,
    written: &toml::Value,
    theirs: &toml::Value,
    project: &Project,
    scene_dir: &Path,
) -> bool {
    if !key.ends_with("_texture") && !key.ends_with("_normal") {
        return reads_same(written, theirs);
    }
    let (Some(a), Some(b)) = (written.as_str(), theirs.as_str()) else {
        return reads_same(written, theirs);
    };
    let found = |name: &str| project.resolve(AssetKind::Files, name, scene_dir).ok();
    match (found(a), found(b)) {
        (Some(a), Some(b)) => flint_core::project::same_path(&a, &b),
        _ => a == b,
    }
}

/// The recipe's `[grass]` against the schema's `grass.*` fields of the
/// `terrain` component (#1863): each key as the field `grass.<key>`, so a
/// typo or a wrong type is named as the scene's would be. With no such
/// field (no grass package in the project) the whole table is one
/// warning: it grows nothing. A diagnostic's field is the component's
/// spelling, `grass.<key>`; the caller names the file.
fn grass_keys(source: &SpecSource, registry: &flint_schema::SchemaRegistry) -> Vec<Diagnostic> {
    let Some(table) = source.spec.grass.as_ref().filter(|t| !t.is_empty()) else {
        return Vec::new();
    };
    let Some(schema) = registry.get_component(comp::TERRAIN) else {
        return Vec::new();
    };
    let field = |key: &str| format!("grass.{key}");
    if !schema.fields.keys().any(|k| k.starts_with("grass.")) {
        return vec![Diagnostic::warning(
            codes::BAD_TERRAIN_SPEC,
            "[grass] grows nothing: this project has no grass package",
        )
        .field("grass")];
    }
    let as_component: toml::Table = table
        .iter()
        .map(|(key, value)| (field(key), value.clone()))
        .collect();
    flint_schema::validate_component(schema, &toml::Value::Table(as_component))
        .into_iter()
        .filter(|d| d.field.as_deref().is_some_and(|f| f.starts_with("grass.")))
        .map(|mut d| {
            let key = d
                .field
                .as_deref()
                .unwrap_or("grass.")
                .trim_start_matches("grass.");
            d.message = format!("[grass] {key}: {}", d.message);
            d
        })
        .collect()
}

/// Each `grass.<key>` the component writes with another value than the
/// recipe's `[grass]` (when it has one: grass that lives only in the scene
/// is no second copy).
fn grass_overrides(
    view: &ComponentView<'_>,
    source: &SpecSource,
    shown: &str,
) -> Vec<(String, Diagnostic)> {
    let Some(theirs) = &source.spec.grass else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, value) in theirs {
        let field = format!("grass.{key}");
        let Some(written) = view.raw(&field) else {
            continue;
        };
        if reads_same(written, value) {
            continue;
        }
        out.push((
            field.clone(),
            Diagnostic::warning(
                codes::OVERRIDES_SPEC,
                format!("terrain.{field} = {written} overrides {shown}'s [grass] {key} = {value}"),
            )
            .hint(
                "the component's key wins; leave it out to take the recipe's, or change the recipe",
            ),
        ));
    }
    out
}
