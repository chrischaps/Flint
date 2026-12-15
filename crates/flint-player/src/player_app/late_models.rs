//! Models of entities that arrive after their scene (#1107): a chunk's
//! (`load_chunk`) and a script's (`spawn_entity`, then `set_field(id,
//! "model", "asset", ..)`). A scene's entry loads its own models once
//! (`stage_scene`); before this, nothing loaded a model that came later, and
//! such an entity drew nothing.
//!
//! Entity ids are never given out twice (#688), so what arrived since the
//! last look is the ids from where it stopped to the world's
//! [`next_id`](flint_ecs::FlintWorld::next_id): a frame that spawned nothing
//! costs one comparison, and no walk of the world. A cached mesh is drawn as
//! it is, unless its file expanded into nodes: then the new entity gets
//! children of its own, from the import kept the first time a late load
//! read the file (`model_loader::Expansions`), so a script spawning one a
//! frame reads it once. A model that wasn't found is not looked for again
//! this scene (it would warn a frame).

use super::scene_loading::build_model_load_config_of;
use super::PlayerApp;
use flint_core::project::AssetKind;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_render::model_loader::{self, Expansions, ModelLoadResult};
use flint_render::SceneRenderer;
use std::collections::HashSet;

/// What the player remembers between late loads, for one scene.
#[derive(Default)]
pub(super) struct LateModels {
    /// The first id not yet looked at.
    from: u64,
    /// Assets that expanded into nodes, with the imports they expanded
    /// from once a late load has read one.
    expansions: Expansions,
    /// Assets looked for and not found (or not loaded) this scene.
    missing: HashSet<String>,
}

impl LateModels {
    /// A scene is coming in: everything spawned so far is the scene's, and
    /// the memory of the last scene's files goes. Its entry then says what
    /// it expanded ([`remember_expanded`](Self::remember_expanded)) and
    /// moves past what its loading spawned ([`skip_to`](Self::skip_to)).
    pub(super) fn enter_scene(&mut self, world: &FlintWorld) {
        self.expansions.clear();
        self.missing.clear();
        self.from = world.next_id().raw();
    }

    /// The live entities spawned since the last look, and the look moved
    /// past them.
    fn take_new(&mut self, world: &FlintWorld) -> Vec<EntityId> {
        let to = world.next_id().raw();
        let new = (self.from..to)
            .map(EntityId::from_raw)
            .filter(|&id| world.contains(id))
            .collect();
        self.from = to;
        new
    }

    /// Past what a load itself spawned (an expanded model's nodes, a
    /// scene's procgen).
    pub(super) fn skip_to(&mut self, world: &FlintWorld) {
        self.from = self.from.max(world.next_id().raw());
    }

    pub(super) fn remember_expanded(&mut self, loaded: &ModelLoadResult) {
        self.expansions.remember(loaded);
    }

    /// Of `ids`, those with an asset to load: a model not known missing, or
    /// a texture or font a field its schemas type `asset` names (#1852).
    fn wanting_assets(&self, world: &FlintWorld, ids: &[EntityId]) -> Vec<EntityId> {
        ids.iter()
            .copied()
            .filter(|&id| {
                let model = model_loader::model_assets_of(world, &[id]);
                let model = model.iter().any(|(_, a)| !self.missing.contains(a));
                let texture = [AssetKind::Textures, AssetKind::Fonts]
                    .into_iter()
                    .any(|kind| world.asset_names(id, kind).next().is_some());
                model || texture
            })
            .collect()
    }
}

impl PlayerApp {
    /// Load the models of the entities spawned since the last call: once a
    /// frame after the scripts, and at the end of `load_chunk`, so a chunk's
    /// models load inside its chunk note and load report. A host with no
    /// renderer draws none of them, but makes the triangles their `mesh`
    /// and `convex` colliders name (#1769), as at the scene's load.
    pub(super) fn load_late_models(&mut self) {
        let new = self.late_models.take_new(&self.core.world);
        if new.is_empty() {
            return;
        }
        if self.scene_renderer.is_none() {
            let config = build_model_load_config_of(
                &self.core.project,
                &self.core.scene_path,
                &self.core.world,
                &new,
                self.assets.of(&self.core.project),
            );
            self.core.make_collider_meshes(&config, Some(&new));
            return;
        }
        let ids = self.late_models.wanting_assets(&self.core.world, &new);
        if ids.is_empty() {
            return;
        }
        let context = self.render_context.take();
        let mut renderer = self.scene_renderer.take();
        let gpu = context.as_ref().map(|c| (&c.device, &c.queue));
        let gpu = gpu.or(self.windowless_gpu().map(|g| (&g.device, &g.queue)));
        if let (Some(renderer), Some((device, queue))) = (renderer.as_mut(), gpu) {
            let mut world = std::mem::take(&mut self.core.world);
            let loaded = self.load_models_of(&mut world, &ids, renderer, device, queue);
            self.core.world = world;
            // What the models brought (a skinned one's skeleton, clips) to
            // the subsystems: the animation package's (#1620), before the
            // frame's animation sees them
            self.core
                .subsystems
                .late_models(&mut self.core.world, &loaded);
        }
        self.render_context = context;
        self.scene_renderer = renderer;
        self.late_models.skip_to(&self.core.world);
    }

    /// [`load_late_models`](Self::load_late_models)' load of `ids` in
    /// `world` (the game's, or a preload's scratch world), as `stage_scene`
    /// loads a scene's: the catalog, then procgen, then the file (#32).
    fn load_models_of(
        &mut self,
        world: &mut FlintWorld,
        ids: &[EntityId],
        renderer: &mut SceneRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> ModelLoadResult {
        let mut config = build_model_load_config_of(
            &self.core.project,
            &self.core.scene_path,
            world,
            ids,
            self.assets.of(&self.core.project),
        );
        super::scene_loading::say_makers_asked(&mut config, !self.core.asset_makers().is_empty());

        // The asset makers before the file (procgen, for the names it has a
        // spec of), each mesh's triangles kept for the colliders naming it
        let makers = self.core.asset_makers();
        let mut made = if makers.is_empty() {
            Default::default()
        } else {
            self.core
                .resources
                .remove::<flint_package::surfaces::MadeTriangles>()
                .unwrap_or_default()
        };
        for &maker in &makers {
            maker.spawned(
                &mut flint_package::assets::MakeCtx {
                    world: &mut *world,
                    scene_path: &self.core.scene_path,
                    tables: &self.scene.tables,
                    config: &config,
                    gpu: flint_package::assets::Gpu {
                        renderer: &mut *renderer,
                        device,
                        queue,
                    },
                    colliders: &mut made,
                    resources: &mut self.core.resources,
                    registry: crate::packages::registry(),
                    packages: self.core.packages.as_ref(),
                    mode: self.launch.procgen_mode,
                },
                ids,
            );
        }
        if !makers.is_empty() {
            self.core.resources.insert(made);
        }

        let wanted = model_loader::model_assets_of(world, ids);
        let loaded = model_loader::load_models_of(
            world,
            ids,
            renderer,
            device,
            queue,
            &config,
            &mut self.late_models.expansions,
        );
        for (_, asset) in wanted {
            if !renderer.has_model(&asset) {
                self.late_models.missing.insert(asset);
            }
        }
        loaded
    }

    /// A script's `preload_prefab` (#2347): the prefab laid out in a world
    /// of its own and its models loaded as a spawn's would be (the cache, an
    /// expansion's import, a made mesh), so the first `spawn_prefab` of it
    /// finds them ready and only copies. The scratch world goes with what
    /// it spawned; nothing reaches the game's world or its subsystems. A
    /// host with no renderer has nothing to read ahead.
    pub(super) fn preload_prefab(&mut self, name: &str, prefab: &flint_scene::PrefabFile) {
        if self.scene_renderer.is_none() {
            return;
        }
        let registry = self
            .schemas
            .held_or_read(&self.schema_dirs.dirs, self.schema_dirs.packages.as_ref());
        let mut scratch = FlintWorld::new();
        let placement = flint_scene::Placement::default();
        let ids = match flint_scene::spawn_prefab(&mut scratch, prefab, name, &placement, &registry)
        {
            Ok(spawned) => spawned.entities,
            Err(e) => {
                tracing::warn!(target: "script", "preload_prefab(\"{name}\"): {e}");
                return;
            }
        };
        let ids = self.late_models.wanting_assets(&scratch, &ids);
        if ids.is_empty() {
            return;
        }
        let context = self.render_context.take();
        let mut renderer = self.scene_renderer.take();
        let gpu = context.as_ref().map(|c| (&c.device, &c.queue));
        let gpu = gpu.or(self.windowless_gpu().map(|g| (&g.device, &g.queue)));
        if let (Some(renderer), Some((device, queue))) = (renderer.as_mut(), gpu) {
            self.load_models_of(&mut scratch, &ids, renderer, device, queue);
        }
        self.render_context = context;
        self.scene_renderer = renderer;
    }
}
