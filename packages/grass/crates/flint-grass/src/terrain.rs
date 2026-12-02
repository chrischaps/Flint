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
//!   the `grass.*` keys a script changed (#1698), and the grass grown again
//!   on a rebaked ground (#1697: the terrain's watch puts a new ground in).
//!
//! One grass field a scene (ADR 0089): a `grass_ground`, which the grass
//! feature grew at the bind, replaces a terrain's grass.

use crate::config::GrassConfig;
use crate::render::{BoundGrass, GrassFeature};
use flint_core::components as comp;
use flint_core::project::Project;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_package::bind::{BindCtx, GroundTile, SceneGround};
use flint_render::SceneRenderer;
use flint_terrain::source::{spec_path, SpecSource};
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

/// The ground grower: the terrain's grass on the ground its binder made,
/// when it's on and no `grass_ground` holds the scene's grass. One grass
/// field a scene (ADR 0089): of a scene's several terrains (#1888), the
/// first's.
pub fn grow(ctx: &mut BindCtx, ground: &SceneGround) {
    let ground = ground.first();
    let renderer = &mut *ctx.gpu.renderer;
    let scope = renderer.asset_scope();
    if !ctx
        .world
        .view(ground.entity, crate::components::TERRAIN)
        .exists()
    {
        return;
    }
    let grass = config_of(ctx.world, ground.entity, &scope.project, &scope.scene_dir);
    let Some(feature) = renderer.feature_mut::<GrassFeature>() else {
        if grass.enabled {
            tracing::warn!(
                "terrain '{}': this renderer has no grass feature, so its grass isn't drawn",
                ground.name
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
    if grass.enabled {
        grow_on(feature, ctx.gpu.device, ctx.gpu.queue, &grass, ground);
    }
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
    let grew = feature.grass_config().is_some();
    feature.set_bound(grew.then(|| BoundGrass {
        config: grass.clone(),
        entity_name: ground.name.clone(),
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
    entity: EntityId,
    grass: GrassConfig,
    /// What a key the component leaves out reads as: its recipe's.
    base_grass: GrassConfig,
    /// A `grass_ground` holds the scene's one grass field (ADR 0089).
    yields: bool,
    /// Said once that a change to the terrain's grass reaches nothing.
    said_yields: bool,
    /// The ground grown on, by its heights' address: a rebake puts in
    /// another, and the grass grows again on it.
    ground_at: usize,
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
        let ground = ground.map(SceneGround::first);
        let entity = match ground {
            Some(ground) => ground.entity,
            None => world.all_entities().into_iter().find_map(|e| {
                let view = world.view(e.id, crate::components::TERRAIN);
                let names = |key| !view.str(key, "").is_empty();
                (view.exists() && (names("heightmap") || names("spec"))).then_some(e.id)
            })?,
        };
        let base_grass = base_of(world, entity, project, scene_dir);
        Some(Self {
            entity,
            grass: GrassConfig::over(&world.view(entity, crate::components::TERRAIN), &base_grass),
            base_grass,
            yields: !world.entities_with_component(comp::GRASS_GROUND).is_empty(),
            said_yields: false,
            ground_at: ground.map_or(0, ground_id),
        })
    }

    /// Hand the renderer whatever a script changed since the last frame,
    /// and grow the grass again on a rebaked ground. A host lending no
    /// renderer keeps the change for the frame that does.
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
        // A rebake (#1697): the new recipe's grass, grown on the new ground
        let ground = ground.and_then(|g| g.tile_of(self.entity));
        if let Some(ground) = ground {
            if ground_id(ground) != self.ground_at {
                self.ground_at = ground_id(ground);
                self.base_grass = base_of(world, self.entity, project, scene_dir);
                self.grass = GrassConfig::over(&view, &self.base_grass);
                if !self.yields {
                    if self.grass.enabled {
                        grow_on(feature, device, queue, &self.grass, ground);
                    } else if feature.grass_config().is_some() {
                        // Its recipe's grass was turned off since
                        feature.unload_grass();
                        feature.set_bound(None);
                    }
                }
                return;
            }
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
            if let Some(ground) = ground {
                grow_on(feature, device, queue, &grass, ground);
            }
        }
        self.grass = grass;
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
