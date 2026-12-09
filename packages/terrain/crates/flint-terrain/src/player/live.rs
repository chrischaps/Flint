//! The terrain's settings a script changes while the game runs (#1698).
//!
//! The bind builds the terrain's material once, from the component as the
//! scene wrote it. Until #1698 nothing read them again, so
//! `set_field(island, "terrain", "grass.wind_strength", 0.9)` was stored
//! and drawn nowhere. Now the subsystem reads them once a frame, at
//! [`Stage::Sync`](flint_package::Stage::Sync) (after every script of the
//! frame, before it is drawn), and hands the renderer what changed, as the
//! lights are read every frame:
//!
//! | field | reaches the renderer through |
//! |---|---|
//! | `texture_tile`, `metallic`, `roughness` | the terrain feature's `set_material`: one 12-byte write |
//! | `layerN_roughness`, `layerN_triplanar` (#1856) | its `set_layers`: the three again and the 32-byte layer tail; the first surface asking for something switches a plain terrain to the layered shader, and back once all four are plain |
//!
//! Comparing costs eleven table lookups a frame, and nothing is written
//! unless a value moved. A layer's `layerN_normal` is a texture load and
//! stays the bind's: a script's change to it waits for the next load. The terrain's `grass.*` keys are read again the
//! same way by the grass package's `[with.terrain]` part (#1742), which
//! grows the terrain's grass, and which names them live here (#1863:
//! [`TerrainLiveFields`]).

use crate::components as comp;
use crate::source::SpecSource;
use crate::terrain::{LayerSurface, LAYER_ROUGHNESS_KEYS, LAYER_TRIPLANAR_KEYS};
use crate::{TerrainConfig, TerrainLiveFields};
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_render::SceneRenderer;
use std::path::Path;

/// What scripts can change on a terrain while the game runs: the
/// `terrain` module's `terrain_live_fields()`, in the order a script
/// meets them in a scene file. The material's three, each layer's
/// roughness and triplanar (#1856), then what other
/// packages' parts read again each frame (`others`): with the grass
/// package, every grass key there is (#1788, #1863), since its part reads
/// the grass again whole.
pub fn live_fields(others: &TerrainLiveFields) -> Vec<String> {
    ["texture_tile", "metallic", "roughness"]
        .into_iter()
        .chain(LAYER_ROUGHNESS_KEYS)
        .chain(LAYER_TRIPLANAR_KEYS)
        .map(str::to_string)
        .chain(others.0.iter().cloned())
        .collect()
}

/// One of the scene's terrains as the renderer last drew it (#1888: each
/// terrain has its own, a range's every tile).
pub(super) struct LiveTerrain {
    entity: EntityId,
    material: [f32; 3],
    /// What a key the component leaves out reads as: its recipe's settings
    /// when it names one (#1697), else the defaults.
    base_material: [f32; 3],
    /// Each layer's surface as the renderer last drew it (#1856): its
    /// normal map the bind's, its roughness and triplanar reread.
    surfaces: [LayerSurface; 4],
    /// What a layer key the component leaves out reads as, as
    /// `base_material` is.
    base_surfaces: [LayerSurface; 4],
}

impl LiveTerrain {
    /// Every terrain of the scene `bind_terrain` builds (each entity with a
    /// `terrain` that names a heightmap or a recipe), as the bind drew it.
    pub(super) fn all(
        world: &FlintWorld,
        project: &flint_core::project::Project,
        scene_dir: &Path,
    ) -> Vec<Self> {
        world
            .all_entities()
            .into_iter()
            .filter(|e| {
                let view = world.view(e.id, comp::TERRAIN);
                let names = |key| !view.str(key, "").is_empty();
                view.exists() && (names("heightmap") || names("spec"))
            })
            .map(|e| Self::of(world, e.id, project, scene_dir))
            .collect()
    }

    /// The terrain of `entity`, as the bind drew it: the component over its
    /// recipe's settings when it names one (#1697; the spec read again, not
    /// baked).
    pub(super) fn of(
        world: &FlintWorld,
        entity: EntityId,
        project: &flint_core::project::Project,
        scene_dir: &Path,
    ) -> Self {
        let recipe =
            crate::source::spec_path(&world.view(entity, comp::TERRAIN), project, scene_dir)
                .and_then(Result::ok)
                .and_then(|path| SpecSource::read(&path).ok());
        let recipe = recipe.as_ref();
        let mut live = Self {
            entity,
            material: [0.0; 3],
            base_material: TerrainConfig::default().material(),
            surfaces: Default::default(),
            base_surfaces: Default::default(),
        };
        live.rebase(world, recipe, scene_dir);
        live
    }

    /// The entity it is.
    pub(super) fn entity(&self) -> EntityId {
        self.entity
    }

    /// The terrain was built again from `recipe` (its rebake, #1697): what a
    /// key the component leaves out reads as is the new recipe's, and what
    /// the renderer draws now is the component over it.
    pub(super) fn rebase(
        &mut self,
        world: &FlintWorld,
        recipe: Option<&SpecSource>,
        scene_dir: &Path,
    ) {
        let base = match recipe {
            Some(source) => TerrainConfig::from_spec(source, scene_dir),
            None => TerrainConfig::default(),
        };
        let view = world.view(self.entity, comp::TERRAIN);
        self.base_material = base.material();
        self.base_surfaces = base.layer_surfaces.clone();
        let drawn = TerrainConfig::over(&view, base);
        self.material = drawn.material();
        self.surfaces = drawn.layer_surfaces;
    }

    /// Hand the renderer whatever a script changed since the last frame. A
    /// host lending no renderer keeps the change for the frame that does.
    pub(super) fn sync(
        &mut self,
        world: &FlintWorld,
        renderer: Option<&mut SceneRenderer>,
        gpu: Option<(&wgpu::Device, &wgpu::Queue)>,
    ) {
        let (Some(renderer), Some((_, queue))) = (renderer, gpu) else {
            return;
        };
        let view = world.view(self.entity, comp::TERRAIN);
        if !view.exists() {
            return;
        }

        let material = TerrainConfig::material_over(&view, self.base_material);
        let mut layers_moved = false;
        for (i, drawn) in self.surfaces.iter_mut().enumerate() {
            let (roughness, triplanar) = LayerSurface::live_over(&view, i, &self.base_surfaces[i]);
            if (drawn.roughness, drawn.triplanar) != (roughness, triplanar) {
                drawn.roughness = roughness;
                drawn.triplanar = triplanar;
                layers_moved = true;
            }
        }
        if !layers_moved && material == self.material {
            return;
        }
        if let Some(terrain) = renderer.feature_mut::<crate::render::TerrainFeature>() {
            if layers_moved {
                terrain.set_layers(queue, self.entity, material, &self.surfaces);
            } else {
                let [tile, metallic, roughness] = material;
                terrain.set_material(queue, self.entity, tile, metallic, roughness);
            }
        }
        self.material = material;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terrain made from its recipe (#1697) is found, and the frame's
    /// reread starts from what the bind drew: the recipe's material under
    /// the component's own keys, not the defaults (which the
    /// first frame's sync would otherwise hand the renderer). A rebase onto
    /// a saved recipe takes its new settings.
    #[test]
    fn a_recipe_terrain_is_reread_over_its_recipe_and_rebased_on_a_new_one() {
        let dir = std::env::temp_dir().join(format!("flint-live-recipe-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("land")).unwrap();
        let recipe = |density: f32, tile: f32, ice: f32| {
            format!(
                "[meta]\nname = \"hill\"\n[textures]\ntexture_tile = {tile}\nroughness = 0.6\n\
                 [textures.layers.layer1]\npath = \"ice.png\"\nroughness = {ice}\n\
                 [grass]\nenabled = true\ndensity = {density}\nblade_height = 0.7\n"
            )
        };
        std::fs::write(dir.join("land/hill.terrain.toml"), recipe(30.0, 7.0, 0.2)).unwrap();
        let project = flint_core::project::Project::for_scene(&dir.join("hill.scene.toml"));

        let mut world = FlintWorld::new();
        let id = world.spawn("hill").unwrap();
        let terrain: toml::Value = toml::from_str(
            "spec = \"land/hill.terrain.toml\"\n\"grass.blade_height\" = 0.2\nmetallic = 0.5\n\
             layer2_triplanar = true",
        )
        .unwrap();
        world.set_component(id, comp::TERRAIN, terrain).unwrap();

        let mut live = LiveTerrain::all(&world, &project, &dir)
            .pop()
            .expect("found by its spec");
        assert_eq!(live.entity, id);
        assert_eq!(live.material, [7.0, 0.5, 0.6]);
        // The layers too (#1856): the recipe's ice, the component's rock
        let drawn =
            |live: &LiveTerrain| live.surfaces.each_ref().map(|s| (s.roughness, s.triplanar));
        assert_eq!(
            drawn(&live),
            [
                (None, false),
                (Some(0.2), false),
                (None, true),
                (None, false)
            ]
        );

        // Saved with a sparser field and a finer tile: the new base, the
        // component's keys still over it
        std::fs::write(dir.join("land/hill.terrain.toml"), recipe(5.0, 2.0, 0.1)).unwrap();
        let saved = SpecSource::read(&dir.join("land/hill.terrain.toml")).unwrap();
        live.rebase(&world, Some(&saved), &dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(live.material, [2.0, 0.5, 0.6]);
        assert_eq!(
            drawn(&live),
            [
                (None, false),
                (Some(0.1), false),
                (None, true),
                (None, false)
            ]
        );
    }
}
