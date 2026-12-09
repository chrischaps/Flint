//! The grass package's `[with.terrain]` part (#1742, ADR 0141 section 8): a
//! terrain's grass. The terrain package's binder built it until this move
//! (`scene::bind_terrain`'s `load_terrain_grass`, its live reread's
//! `set_grass_config` and `grow_terrain_grass`); now the terrain names no
//! grass renderer and this part grows it:
//!
//! - at the bind, from the scene's ground the terrain's binder made
//!   ([`grow`], a ground grower, `Registry::ground_grower`: after every
//!   binder, so the order the packages register in doesn't matter): its
//!   heights, size, origin, height scale and splat weights, which the
//!   ground carries (#1819), and the terrain's `grass.*` over its recipe's
//!   `[grass]` (#1697): the terrain finds and reads the recipe, and carries
//!   its `[grass]` unread for this part to read (#1863);
//! - at run time ([`LiveGrass`], the grass subsystem's at `Stage::Sync`):
//!   the `grass.*` keys a script changed (#1698), the grass grown again on
//!   a rebaked ground (#1697: the terrain's watch puts a new ground in),
//!   and a streamed range's tile written into the field as it comes in
//!   (#1923).
//!
//! One grass field a scene (ADR 0089): a `grass_ground`, which the grass
//! feature grew at the bind, replaces a terrain's grass. Of a scene's
//! several terrains (#1888), the first that asks for grass grows it; when
//! that is a range's tile, the field is the whole range's, laid back
//! together from its tiles ([`range`], #1923), so every tile that asks
//! grows, with no line where two meet. Any other terrain asking for grass
//! is told, at the bind, that it grows none.

mod range;

use crate::config::GrassConfig;
use crate::render::{BoundGrass, GrassFeature};
use flint_core::components as comp;
use flint_core::project::Project;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_package::bind::{BindCtx, GroundTile, SceneGround};
use flint_render::SceneRenderer;
use flint_terrain::source::{spec_path, SpecSource};
use range::RangeField;
use std::path::Path;

/// The terrain `entity`'s grass as the bind reads it: its component's
/// `grass.*` over its recipe's `[grass]` when it names one, else the
/// defaults.
pub fn config_of(
    world: &FlintWorld,
    entity: EntityId,
    project: &Project,
    scene_dir: &Path,
) -> GrassConfig {
    GrassConfig::over(
        &world.view(entity, crate::components::TERRAIN),
        &base_of(world, entity, project, scene_dir),
    )
}

/// The recipe's `[grass]` (#1697), what a key the component leaves out
/// reads as: the spec read again, not baked. A table that doesn't read
/// (a key of the wrong type) is the defaults, said once a read.
fn base_of(
    world: &FlintWorld,
    entity: EntityId,
    project: &Project,
    scene_dir: &Path,
) -> GrassConfig {
    let Some((path, table)) = spec_path(
        &world.view(entity, crate::components::TERRAIN),
        project,
        scene_dir,
    )
    .and_then(Result::ok)
    .and_then(|path| Some((path.clone(), SpecSource::read(&path).ok()?.spec.grass?))) else {
        return GrassConfig::default();
    };
    GrassConfig::try_from(table).unwrap_or_else(|e| {
        tracing::warn!(
            "{}: [grass] {e}; the terrain grows the default grass",
            flint_core::project::shown(&path)
        );
        GrassConfig::default()
    })
}

/// The ground's terrains with the grass each asks for, in the ground's
/// order.
fn terrains_of<'g>(
    world: &FlintWorld,
    ground: &'g SceneGround,
    project: &Project,
    scene_dir: &Path,
) -> Vec<(&'g GroundTile, GrassConfig)> {
    ground
        .tiles
        .iter()
        .filter(|t| world.view(t.entity, crate::components::TERRAIN).exists())
        .map(|t| (&**t, config_of(world, t.entity, project, scene_dir)))
        .collect()
}

/// Which of `terrains` holds the scene's one grass field: the first that
/// asks for grass, else the first (whose grass a script may turn on).
fn lead_of(terrains: &[(&GroundTile, GrassConfig)]) -> Option<usize> {
    terrains
        .iter()
        .position(|(_, g)| g.enabled)
        .or((!terrains.is_empty()).then_some(0))
}

/// The ground grower: the terrain's grass on the ground its binder made,
/// when it's on and no `grass_ground` holds the scene's grass. One grass
/// field a scene (ADR 0089): of a scene's several terrains (#1888), the
/// first's that asks for grass, over its whole range when it is a range's
/// tile (#1923).
pub fn grow(ctx: &mut BindCtx, ground: &SceneGround) {
    let renderer = &mut *ctx.gpu.renderer;
    let scope = renderer.asset_scope();
    let terrains = terrains_of(ctx.world, ground, &scope.project, &scope.scene_dir);
    let Some(lead) = lead_of(&terrains) else {
        return;
    };
    let (tile, grass) = &terrains[lead];
    let Some(feature) = renderer.feature_mut::<GrassFeature>() else {
        if grass.enabled {
            tracing::warn!(
                "terrain '{}': this renderer has no grass feature, so its grass isn't drawn",
                tile.name
            );
        }
        return;
    };
    if let Some(bound) = feature.bound() {
        if grass.enabled {
            tracing::warn!(
                "grass_ground '{}' replaces the terrain's grass",
                bound.entity_name
            );
        }
        return;
    }
    if !grass.enabled {
        return;
    }
    let grows = |t: &GroundTile| {
        terrains
            .iter()
            .any(|(other, g)| other.entity == t.entity && g.enabled)
    };
    let field = grow_field(
        feature,
        ctx.gpu.device,
        ctx.gpu.queue,
        grass,
        tile,
        ground,
        &grows,
    );
    say_left_out(&terrains, lead, field.as_ref());
}

/// Tell each terrain asking for grass that the field doesn't reach that it
/// grows none, and each of the field's tiles whose other `grass.*` differ
/// from the lead's that the lead's settings grow it (one field, one set).
fn say_left_out(terrains: &[(&GroundTile, GrassConfig)], lead: usize, field: Option<&RangeField>) {
    let (lead_tile, lead_grass) = &terrains[lead];
    for (i, (tile, grass)) in terrains.iter().enumerate() {
        if i == lead || !grass.enabled {
            continue;
        }
        if field.is_some_and(|f| f.holds(tile)) {
            let as_lead = GrassConfig {
                enabled: lead_grass.enabled,
                ..grass.clone()
            };
            if &as_lead != lead_grass {
                tracing::warn!(
                    "terrain '{}': its grass grows with '{}''s settings, its range's one grass field's (ADR 0089)",
                    tile.name,
                    lead_tile.name
                );
            }
        } else {
            tracing::warn!(
                "terrain '{}' grows no grass: a scene grows one grass field (ADR 0089), and '{}''s holds it",
                tile.name,
                lead_tile.name
            );
        }
    }
}

/// Grow `grass` for `lead`: over its whole range when it is a range's tile
/// that fits in a texture, laying in every tile of `ground` from that
/// range (its splat where `grows` says that tile grows), else over `lead`
/// alone. The range's field when that's what grew.
fn grow_field(
    feature: &mut GrassFeature,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    grass: &GrassConfig,
    lead: &GroundTile,
    ground: &SceneGround,
    grows: &dyn Fn(&GroundTile) -> bool,
) -> Option<RangeField> {
    let Some(field) = RangeField::of(lead) else {
        grow_on(feature, device, queue, grass, lead);
        return None;
    };
    let most = device.limits().max_texture_dimension_2d;
    if field.samples[0].max(field.samples[1]).max(field.texels) > most {
        tracing::warn!(
            "terrain '{}': its range is {} samples a side, past this device's {most}, so its grass grows on this tile alone",
            lead.name,
            field.samples[0].max(field.samples[1]).max(field.texels)
        );
        grow_on(feature, device, queue, grass, lead);
        return None;
    }
    let tiles: Vec<&GroundTile> = ground
        .tiles
        .iter()
        .map(|t| &**t)
        .filter(|t| field.holds(t))
        .collect();
    let (heights, splat) = field.stitch(tiles.iter().map(|t| (*t, grows(t))));
    feature.load_grass(
        device,
        queue,
        grass,
        &heights,
        field.samples[0],
        field.samples[1],
        &splat,
        field.texels,
        field.texels,
        field.corner,
        field.size[0],
        field.size[1],
        field.height_scale,
    );
    let growing = tiles.iter().filter(|t| grows(t)).count();
    tracing::info!(
        "Grass enabled: density={}, max_dist={}, over the range of '{}': {growing} of its {} tiles in and growing",
        grass.density,
        grass.max_distance,
        lead.name,
        field.tiles * field.tiles
    );
    bind(feature, grass, lead);
    Some(field)
}

/// Grow `grass` over `ground`'s heights and splat weights, and say what
/// grew; a ground with no splat map grows none (warned). True when the
/// grass is in.
fn grow_on(
    feature: &mut GrassFeature,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    grass: &GrassConfig,
    ground: &GroundTile,
) -> bool {
    let Some(splat) = &ground.splat else {
        tracing::warn!("Grass enabled but the terrain has no splat map");
        return false;
    };
    let heightmap = &ground.heightmap;
    feature.load_grass(
        device,
        queue,
        grass,
        heightmap.heights(),
        heightmap.width,
        heightmap.depth,
        &splat.rgba,
        splat.width,
        splat.height,
        ground.origin,
        ground.size[0],
        ground.size[1],
        ground.height_scale,
    );
    tracing::info!(
        "Grass enabled: density={}, max_dist={}",
        grass.density,
        grass.max_distance
    );
    bind(feature, grass, ground)
}

/// Mark the grass grown as `lead`'s terrain's. True when it grew.
fn bind(feature: &mut GrassFeature, grass: &GrassConfig, lead: &GroundTile) -> bool {
    let grew = feature.grass_config().is_some();
    feature.set_bound(grew.then(|| BoundGrass {
        config: grass.clone(),
        entity_name: lead.name.clone(),
        component: crate::components::TERRAIN,
    }));
    grew
}

/// Each run's resources: the terrain's `grass.*` keys, which [`LiveGrass`]
/// reads again each frame, are live, so the terrain's
/// `terrain_live_fields()` lists them (#1863; the terrain names none).
pub fn lend_live_fields(resources: &mut flint_core::resources::Resources) {
    resources
        .get_or_insert_with(flint_terrain::TerrainLiveFields::default)
        .add(GrassConfig::fields());
}

/// The terrain's grass as the renderer last drew it, read again each frame.
pub(crate) struct LiveGrass {
    /// The terrain whose grass the field is (the lead, [`lead_of`]).
    entity: EntityId,
    grass: GrassConfig,
    /// What a key the component leaves out reads as: its recipe's.
    base_grass: GrassConfig,
    /// A `grass_ground` holds the scene's one grass field (ADR 0089).
    yields: bool,
    /// Said once that a change to the terrain's grass reaches nothing.
    said_yields: bool,
    /// The lead's whole range, when it is a range's tile (#1923).
    field: Option<RangeField>,
    /// The tiles in the field, each by its heights' address: the lead
    /// alone for a terrain of its own. A rebake puts in another address,
    /// and the grass grows again; a tile of the range not here is one
    /// that came in since, written into the field.
    laid: Vec<(EntityId, usize)>,
}

/// Which ground this is, by where its heights are.
fn ground_id(ground: &GroundTile) -> usize {
    ground.heightmap.heights().as_ptr() as usize
}

impl LiveGrass {
    /// The scene's terrain's grass as the bind drew it, `None` in a scene
    /// without a terrain.
    pub(crate) fn of(
        world: &FlintWorld,
        project: &Project,
        scene_dir: &Path,
        ground: Option<&SceneGround>,
    ) -> Option<Self> {
        let lead = ground.and_then(|g| {
            let terrains = terrains_of(world, g, project, scene_dir);
            lead_of(&terrains).map(|i| terrains[i].0)
        });
        let entity = match lead {
            Some(tile) => tile.entity,
            None => world.all_entities().into_iter().find_map(|e| {
                let view = world.view(e.id, crate::components::TERRAIN);
                let names = |key| !view.str(key, "").is_empty();
                (view.exists() && (names("heightmap") || names("spec"))).then_some(e.id)
            })?,
        };
        let base_grass = base_of(world, entity, project, scene_dir);
        let field = lead.and_then(RangeField::of);
        let mut live = Self {
            entity,
            grass: GrassConfig::over(&world.view(entity, crate::components::TERRAIN), &base_grass),
            base_grass,
            yields: !world.entities_with_component(comp::GRASS_GROUND).is_empty(),
            said_yields: false,
            field,
            laid: Vec::new(),
        };
        if let (Some(ground), Some(lead)) = (ground, lead) {
            live.laid = live.tiles_of(ground, lead);
        }
        Some(live)
    }

    /// The tiles of `ground` the field holds, by their heights' address.
    fn tiles_of(&self, ground: &SceneGround, lead: &GroundTile) -> Vec<(EntityId, usize)> {
        match &self.field {
            Some(field) => ground
                .tiles
                .iter()
                .filter(|t| field.holds(t))
                .map(|t| (t.entity, ground_id(t)))
                .collect(),
            None => vec![(lead.entity, ground_id(lead))],
        }
    }

    /// Whether `tile` grows grass: the lead as its live keys say, another
    /// tile of its range by its own keys over the range's recipe.
    fn grows(&self, world: &FlintWorld, tile: &GroundTile) -> bool {
        if tile.entity == self.entity {
            return self.grass.enabled;
        }
        let view = world.view(tile.entity, crate::components::TERRAIN);
        view.exists() && GrassConfig::over(&view, &self.base_grass).enabled
    }

    /// Hand the renderer whatever a script changed since the last frame,
    /// grow the grass again on a rebaked ground, and write a range's tile
    /// that came in into the field. A host lending no renderer keeps the
    /// change for the frame that does.
    pub(crate) fn sync(
        &mut self,
        world: &FlintWorld,
        renderer: Option<&mut SceneRenderer>,
        gpu: Option<(&wgpu::Device, &wgpu::Queue)>,
        ground: Option<&SceneGround>,
        project: &Project,
        scene_dir: &Path,
    ) {
        let (Some(renderer), Some((device, queue))) = (renderer, gpu) else {
            return;
        };
        let view = world.view(self.entity, crate::components::TERRAIN);
        if !view.exists() {
            return;
        }
        let Some(feature) = renderer.feature_mut::<GrassFeature>() else {
            return;
        };
        if let Some(ground) = ground {
            // A rebake (#1697): the new recipe's grass, grown on the new
            // ground (or the first ground, when the scene's build had none)
            let rebaked =
                self.laid.iter().any(|&(entity, at)| {
                    ground.tile_of(entity).is_some_and(|t| ground_id(t) != at)
                }) || (self.laid.is_empty() && ground.tile_of(self.entity).is_some());
            if rebaked {
                self.base_grass = base_of(world, self.entity, project, scene_dir);
                self.grass = GrassConfig::over(&view, &self.base_grass);
                if let Some(lead) = ground.tile_of(self.entity) {
                    self.field = RangeField::of(lead);
                    self.laid = self.tiles_of(ground, lead);
                    if !self.yields {
                        if self.grass.enabled {
                            self.grow(feature, device, queue, world, ground, lead);
                        } else if feature.grass_config().is_some() {
                            // Its recipe's grass was turned off since
                            feature.unload_grass();
                            feature.set_bound(None);
                        }
                    }
                } else {
                    // The lead is out: what's laid is laid again when it
                    // comes back
                    self.laid.clear();
                }
                return;
            }
            self.lay_arrivals(feature, queue, world, ground);
        }
        let grass = GrassConfig::over(&view, &self.base_grass);
        if grass == self.grass {
            return;
        }
        if self.yields {
            if !self.said_yields {
                tracing::warn!(
                    "a grass_ground holds the scene's grass, so the terrain's grass.* changes nothing"
                );
                self.said_yields = true;
            }
        } else if feature.grass_config().is_some() {
            feature.set_grass_config(grass.clone());
        } else if grass.enabled {
            // Turned on after a bind that grew none (#1698): on the ground
            // the host kept
            self.grass = grass.clone();
            if let Some(ground) = ground {
                if let Some(lead) = ground.tile_of(self.entity) {
                    self.grow(feature, device, queue, world, ground, lead);
                }
            }
        }
        self.grass = grass;
    }

    /// Grow the field again over `ground`, as the bind does.
    fn grow(
        &mut self,
        feature: &mut GrassFeature,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        world: &FlintWorld,
        ground: &SceneGround,
        lead: &GroundTile,
    ) {
        let grows = |t: &GroundTile| self.grows(world, t);
        let field = grow_field(feature, device, queue, &self.grass, lead, ground, &grows);
        self.field = field;
        self.laid = self.tiles_of(ground, lead);
    }

    /// A streamed range (#1889): a tile of the field's range that came in
    /// since the last frame is written into the field in place; one that
    /// went is forgotten (its part of the field stays, the range's own).
    fn lay_arrivals(
        &mut self,
        feature: &mut GrassFeature,
        queue: &wgpu::Queue,
        world: &FlintWorld,
        ground: &SceneGround,
    ) {
        let Some(field) = self.field.clone() else {
            return;
        };
        self.laid
            .retain(|&(entity, _)| ground.tile_of(entity).is_some());
        let grown = !self.yields && feature.grass_config().is_some();
        for tile in &ground.tiles {
            if self.laid.iter().any(|&(e, _)| e == tile.entity) || !field.holds(tile) {
                continue;
            }
            if grown {
                // Its heights always; its splat where it grows (else the
                // field's texels there stay bare, or its grown
                // neighbour's on the border they share)
                let splat = field.splat_of(tile).filter(|_| self.grows(world, tile));
                feature.write_grass_terrain(
                    queue,
                    field.heights_of(tile).as_written(),
                    splat.as_ref().map(range::Patch::as_written),
                );
            }
            self.laid.push((tile.entity, ground_id(tile)));
        }
    }
}

#[cfg(test)]
mod tests {
    /// Grass spells the terrain package's component itself, for a build
    /// with no terrain (#1680); where both are in, the two agree.
    #[test]
    fn the_terrain_component_is_flint_terrains() {
        assert_eq!(
            crate::components::TERRAIN,
            flint_terrain::components::TERRAIN
        );
    }
}
