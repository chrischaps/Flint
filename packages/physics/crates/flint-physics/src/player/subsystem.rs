//! Physics' subsystem (#1617): built for every scene of a run with the
//! package, it does at the kernel's stages what the player's frame called
//! physics for by name until then, in the same order (the module's table,
//! `super`).

use super::colliders::Colliders;
use super::module::{BodyPush, SetGravity, PHYSICS, PHYSICS_2D};
use super::nav_module::NAV;
use crate::{of_mut, CollisionLayers, PhysicsSystem, StaticHeightfield};
use flint_core::frame_notes::{self, NoteKind};
use flint_core::EntityId;
use flint_package::surfaces::{GroundGaps, MadeTriangles, Surfaces};
use flint_package::{FixedCtx, SceneCtx, Stage, StageCtx, StepStage, Subsystem};
use flint_script::context::ScriptCommand;

/// The scene's physics at the kernel's stages.
#[derive(Default)]
pub struct PhysicsSubsystem {
    /// Built for a capture, which steps no physics: it only enables the
    /// modules
    capture: bool,
}

/// The subsystem for the scene being entered: always one, since a scene's
/// scripts may cast rays whatever it holds. In the player the scene's
/// bodies are made here; in a capture nothing is (the first-person
/// package says who the player is there, #1618).
pub(crate) fn for_scene(ctx: &mut SceneCtx) -> Option<Box<dyn Subsystem>> {
    if ctx.capture.is_some() {
        // No bodies are made, but the scripts still name the project's
        // layers: a ray's mask of one is a ray that meets nothing here, not
        // a script error saying the project declares none
        if let Ok(layers) = CollisionLayers::new(&ctx.project.physics_layers) {
            if let Some(physics) = of_mut(ctx.resources) {
                physics.set_layers(layers);
            }
        }
        return Some(Box::new(PhysicsSubsystem {
            capture: true,
            ..Default::default()
        }));
    }
    enter_scene(ctx);
    Some(Box::new(PhysicsSubsystem::default()))
}

/// The scene's bodies, in the order the player made them before #1617:
/// the host's static surfaces (the splines' swept meshes, then each
/// terrain's heightfield), the project's layers and the mesh colliders'
/// triangles, then every body and joint. Who the player is comes after,
/// from the first-person package's builder (#1618), which the registry
/// orders after physics'.
fn enter_scene(ctx: &mut SceneCtx) {
    let surfaces = ctx.resources.remove::<Surfaces>().unwrap_or_default();
    if let Some(physics) = of_mut(ctx.resources) {
        for mesh in surfaces.meshes {
            let register = if mesh.solid {
                PhysicsSystem::register_static_solid
            } else {
                PhysicsSystem::register_static_trimesh
            };
            register(
                physics,
                mesh.entity,
                mesh.vertices,
                mesh.triangles,
                mesh.friction,
                mesh.restitution,
            );
        }
        for grid in surfaces.grids {
            let field = StaticHeightfield {
                columns: grid.columns,
                rows: grid.rows,
                heights: grid.heights,
                width: grid.width,
                depth: grid.depth,
                origin: grid.origin,
            };
            physics.register_static_heightfield(
                grid.entity,
                &field,
                grid.friction,
                grid.restitution,
            );
        }
    }
    // The project's collision layers and the mesh colliders' triangles,
    // before physics makes the scene's bodies (each a frame note, #1092)
    frame_notes::timed(NoteKind::PhysicsBuild, String::new, || prepare(ctx, true));
    // The scene's gravity, over the project's, over Earth's (#1774): at the
    // entry only, so a chunk's load keeps what a script set since
    let project = ctx.project.physics_gravity.map(|g| g.get());
    let gravity = crate::gravity::of_scene(project, ctx.tables);
    let Some(physics) = of_mut(ctx.resources) else {
        return;
    };
    physics.set_gravity(gravity);
    frame_notes::timed(NoteKind::PhysicsBuild, String::new, || {
        if let Err(e) = physics.initialize(ctx.world) {
            tracing::warn!("Failed to initialize physics: {e:#}");
        }
    });
}

/// The project's layers, then the triangles of the mesh colliders the last
/// `scene_read` found: a made mesh's, else its model file's. A model a
/// maker is still making waits quietly for its triangles. The search is
/// kept for what spawns later (#1777); a scene's entry (`entering`) forgets
/// the last scene's files.
fn prepare(ctx: &mut SceneCtx, entering: bool) {
    let layers = CollisionLayers::new(&ctx.project.physics_layers).unwrap_or_else(|e| {
        // The manifest's reader refuses these first; a project made in
        // code might not have been
        tracing::warn!("physics layers: {e}; only `default` is used");
        CollisionLayers::default()
    });
    let Some(physics) = of_mut(ctx.resources) else {
        return;
    };
    physics.set_layers(layers);
    // A new scene's (or chunk's) colliders are walked at the next frame,
    // for the runtime meshes the renderer already holds
    let colliders = ctx.resources.get_or_insert_with(Colliders::default);
    colliders.walk_again();
    colliders.keep_search(ctx.model_config, entering);
    let requests = std::mem::take(&mut colliders.requests);
    if requests.is_empty() || ctx.model_config.is_none() {
        return;
    }
    // A model still being made (procgen's queue, `ProcGenMode::Deferred`)
    // has no triangles yet: they come when it's made
    let (queued, requests): (Vec<_>, Vec<_>) = {
        let resources: &flint_package::Resources = ctx.resources;
        let makers: Vec<_> = ctx.registry.asset_makers_in(ctx.packages).collect();
        requests
            .into_iter()
            .partition(|(_, asset)| makers.iter().any(|maker| maker.pending(resources, asset)))
    };
    let made = ctx.resources.remove::<MadeTriangles>().unwrap_or_default();
    if let Some((colliders, physics)) = ctx.resources.get_two_mut::<Colliders, PhysicsSystem>() {
        for (entity, _) in &queued {
            physics.expect_collider_mesh(*entity);
        }
        colliders.hand_over(physics, &requests, &made);
    }
    ctx.resources.insert(made);
}

/// A grid's heightfield shape, made wherever the grid is (#1889): the
/// physics package's [`ShapeMaker`](flint_package::surfaces::ShapeMaker),
/// lent in the run's resources. The shape `refresh_surfaces` makes on the
/// frame for a grid that has none.
pub(super) fn grid_shape(
    grid: &flint_package::surfaces::SurfaceGrid,
) -> Option<flint_package::surfaces::MadeShape> {
    let field = StaticHeightfield {
        columns: grid.columns,
        rows: grid.rows,
        heights: grid.heights.clone(),
        width: grid.width,
        depth: grid.depth,
        origin: grid.origin,
    };
    let shape = crate::sync::heightfield_shape(grid.entity, &field)?;
    Some(flint_package::surfaces::MadeShape(std::sync::Arc::new(
        shape,
    )))
}

impl PhysicsSubsystem {
    /// A ground that changed while the scene plays (#1697: the terrain
    /// package rebaked its recipe and put the kernel's `Surfaces` in
    /// again): each grid's entity's heightfield made again, the old one
    /// removed first. Nothing to do on nearly every frame, one map lookup.
    fn refresh_surfaces(ctx: &mut StageCtx) {
        let Some(surfaces) = ctx.resources.remove::<Surfaces>() else {
            return;
        };
        flint_core::scope!("physics::refresh_surfaces");
        let Some(physics) = of_mut(ctx.resources) else {
            return;
        };
        // What the change despawned (a rebake's old scatter, #1825); its
        // new entities' bodies are made at the next sync, as a spawn's are
        for id in &surfaces.gone {
            physics.remove_entity(*id);
        }
        for grid in surfaces.grids {
            physics.remove_entity(grid.entity);
            // Made already, off the frame (#1889): only its body to add
            let made = grid
                .shape
                .as_ref()
                .and_then(|m| m.0.downcast_ref::<crate::rapier::prelude::SharedShape>());
            if let Some(shape) = made {
                physics.register_static_heightfield_shape(
                    grid.entity,
                    shape.clone(),
                    [grid.width, grid.depth],
                    grid.origin,
                    grid.friction,
                    grid.restitution,
                );
                continue;
            }
            let field = StaticHeightfield {
                columns: grid.columns,
                rows: grid.rows,
                heights: grid.heights,
                width: grid.width,
                depth: grid.depth,
                origin: grid.origin,
            };
            physics.register_static_heightfield(
                grid.entity,
                &field,
                grid.friction,
                grid.restitution,
            );
        }
    }

    /// The made and runtime meshes' triangles that came since the last
    /// frame (a procgen model the queue finished, a mesh an extension
    /// uploaded), for the bodies whose `mesh` or `convex` collider names
    /// them (#1222). One comparison when nothing moved.
    fn refresh_meshes(ctx: &mut StageCtx) {
        let renderer = ctx.renderer.as_deref();
        let made_at = ctx
            .resources
            .get::<MadeTriangles>()
            .map_or(0, MadeTriangles::generation);
        let due = ctx
            .resources
            .get::<Colliders>()
            .is_some_and(|c| c.due(ctx.world, renderer, made_at));
        if !due {
            return;
        }
        let made = ctx.resources.remove::<MadeTriangles>().unwrap_or_default();
        if let Some((colliders, physics)) = ctx.resources.get_two_mut::<Colliders, PhysicsSystem>()
        {
            colliders.refresh(ctx.world, physics, renderer, &made);
        }
        ctx.resources.insert(made);
    }
}

impl Subsystem for PhysicsSubsystem {
    fn name(&self) -> &'static str {
        super::PACKAGE_NAME
    }

    fn script_modules(&self) -> &[&'static str] {
        &[PHYSICS, PHYSICS_2D, NAV]
    }

    fn update(&mut self, stage: Stage, ctx: &mut StageCtx) {
        match stage {
            // The frame's share before its steps, against the poses and
            // joint targets the scripts just wrote (a controller's look
            // comes after, at the same stage: first-person's, #1618)
            Stage::Scripts => {
                if !self.capture {
                    Self::refresh_meshes(ctx);
                    Self::refresh_surfaces(ctx);
                }
                let ratio = ctx.clock.pending_fixed_ratio();
                let Some(physics) = of_mut(ctx.resources) else {
                    return;
                };
                // What came in since the last step (a streamed tile's
                // ground, a rebake, a chunk's removals) is under the next
                // frame's rays even when no step runs this frame (#2269)
                physics.catch_up_queries();
                physics.begin_frame(ratio);
            }
            // The bodies drawn between the frame's last step and the next
            // (#1683), before the cameras that follow them blend by the
            // same share (first-person's and the vehicle's, after physics
            // in the order). A frame physics doesn't run (a paused state)
            // draws them where the last one did.
            Stage::View => {
                let runs = ctx
                    .policy
                    .is_none_or(|p| p.runs(flint_runtime::state::PHYSICS));
                if self.capture || !runs {
                    return;
                }
                let alpha = ctx.clock.interpolation_alpha();
                if let Some(physics) = of_mut(ctx.resources) {
                    physics.draw_between_steps(ctx.world, alpha);
                }
            }
            _ => {}
        }
    }

    fn step(&mut self, stage: StepStage, ctx: &mut FixedCtx) {
        let Some(physics) = of_mut(ctx.resources) else {
            return;
        };
        // A controller walks at `Control`, before the sync-in (first-person's,
        // #1618)
        match stage {
            StepStage::SyncIn => {
                flint_core::scope!("physics::fixed_update");
                physics.sync_in(ctx.world);
                // Bodies over a streamed tile that is out held still, and
                // let go once it is in (#1975): after the sync-in, so a
                // body made this step over one never falls
                if let Some((physics, gaps)) =
                    ctx.resources.get_two_mut::<PhysicsSystem, GroundGaps>()
                {
                    physics.hold_over_gaps(!gaps.gaps.is_empty(), |x, z| gaps.holds(x, z));
                }
            }
            StepStage::Integrate => {
                flint_core::scope!("physics::fixed_update");
                physics.step_and_publish(ctx.world, ctx.dt, ctx.events);
            }
            _ => {}
        }
    }

    /// A body's push (#1761: `apply_impulse`, `set_velocity`,
    /// `set_velocity_2d` ...), taken before the frame's steps (its command
    /// is marked `before_steps`, #1648) and applied at the next step's
    /// sync-in.
    fn script_command(&mut self, command: &ScriptCommand, ctx: &mut StageCtx) -> bool {
        let ScriptCommand::Module(command) = command else {
            return false;
        };
        if let Some(g) = command.payload::<SetGravity>() {
            if let Some(physics) = of_mut(ctx.resources) {
                physics.set_gravity(g.0);
            }
            return true;
        }
        let Some(p) = command.payload::<BodyPush>() else {
            return false;
        };
        if let Some(physics) = of_mut(ctx.resources) {
            physics.push(p.entity, p.push);
        }
        true
    }

    /// A chunk's bodies: its mesh colliders' triangles first (#729), then
    /// every new entity.
    fn chunk_loaded(&mut self, spawned: &[EntityId], ctx: &mut SceneCtx) {
        if self.capture {
            return;
        }
        prepare(ctx, false);
        if let Some(physics) = of_mut(ctx.resources) {
            physics.sync_new_entities(ctx.world, spawned);
        }
    }

    fn chunk_unloading(&mut self, ids: &[EntityId], ctx: &mut SceneCtx) {
        if let Some(physics) = of_mut(ctx.resources) {
            for id in ids {
                physics.remove_entity(*id);
            }
        }
    }

    /// The scene is going: its world and bodies, all at once.
    /// The run's layers and made triangles stay.
    fn scene_unloading(&mut self, ctx: &mut SceneCtx) {
        if let Some(physics) = of_mut(ctx.resources) {
            physics.clear();
        }
    }
}
