//! The `physics` debug view (#1770): `--debug-mode physics` in the player
//! and in `flint render`, and the F3 Physics panel's Draw switch.
//!
//! In the player it draws the run's simulation as it stands this frame.
//! In a capture no game runs, so it makes one from the world as authored:
//! the project's layers, the mesh colliders' triangles (the requests the
//! package's `scene_read` took before the models loaded), every body and
//! joint, then one step left unwritten, so bodies at rest show their
//! contacts while the picture keeps the authored poses. A capture has no
//! spline or terrain surfaces to hand over, so those colliders are left
//! out of a still.

use super::colliders::{self, Colliders};
use crate::debug_view::ViewParts;
use crate::{of, of_mut, CollisionLayers, PhysicsSystem};
use flint_package::debug_view::ViewCx;
use flint_package::surfaces::MadeTriangles;

/// What `--debug-mode` calls the view.
pub const VIEW: &str = "physics";

/// What the view shows, for the flag's list.
pub const DOES: &str = "every collider, joint and contact";

/// A still's one step, in seconds: long enough for Rapier's narrow phase,
/// too short for anything to move.
const STILL_STEP: f32 = 1.0e-6;

/// The view's draw: the simulation's lines into the frame's, and a line
/// saying what was drawn.
pub(crate) fn draw(cx: &mut ViewCx) -> Option<String> {
    if !cx.live {
        build_still(cx);
    }
    let parts = cx.resources.get::<ViewParts>().copied().unwrap_or_default();
    let physics = of(cx.resources)?;
    let drawn = physics.debug_lines(parts, cx.out);
    let stats = physics.stats();
    Some(format!(
        "physics view: {} colliders on {} static, {} kinematic and {} dynamic bodies \
         ({} asleep), {} joints, {} contact points, as {} lines",
        drawn.colliders,
        stats.static_bodies,
        stats.kinematic_bodies,
        stats.dynamic_bodies,
        stats.asleep,
        drawn.joints,
        drawn.contacts,
        drawn.segments,
    ))
}

/// A capture's simulation, made from the world (the module's docs). Made
/// anew at each draw, so a capture over time (`--scripts --time 0..4`)
/// draws each moment's poses; a mesh collider's triangles read for an
/// earlier draw are handed over again rather than read again.
fn build_still(cx: &mut ViewCx) {
    let requests = cx
        .resources
        .get::<Colliders>()
        .map(|c| c.requests.clone())
        .unwrap_or_default();
    let made = cx.resources.remove::<MadeTriangles>().unwrap_or_default();
    let before = cx.resources.insert(PhysicsSystem::new());
    let physics = of_mut(cx.resources).expect("just put in");
    if let Some(config) = cx.models {
        match CollisionLayers::new(&config.project.physics_layers) {
            Ok(layers) => physics.set_layers(layers),
            Err(e) => tracing::warn!("physics layers: {e}; only `default` is used"),
        }
        let (kept, unread): (Vec<_>, Vec<_>) = requests.into_iter().partition(|(entity, _)| {
            before
                .as_ref()
                .is_some_and(|b| b.collider_mesh_of(*entity).is_some())
        });
        if let Some(before) = &before {
            for (entity, _) in &kept {
                if let Some(mesh) = before.collider_mesh_of(*entity) {
                    physics.set_collider_mesh(*entity, mesh.clone());
                }
            }
        }
        colliders::hand_over(physics, &unread, config, &made);
    }
    if let Err(e) = physics.initialize(cx.world) {
        tracing::warn!("physics view: {e:#}");
    }
    // One step in Rapier alone, a microsecond long: the narrow phase finds
    // the contacts of bodies at rest, nothing moves a hair, and the
    // world's poses are never written
    physics.physics_world.step(STILL_STEP);
    cx.resources.insert(made);
}
