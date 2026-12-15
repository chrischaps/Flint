//! The cave package's player part: what the game's flint-player lists.
//!
//! [`PACKAGE`] registers the render feature for every host's renderer (the
//! player, `flint render`, `flint edit`), a subsystem for a scene with a
//! `cave`, which stands each cave's wall in the physics world as one solid,
//! and the `cave` script module, which answers from the cave's own field:
//! how far the nearest wall is, which way it lies, and where the recipe's
//! named places are.

mod module;

use crate::bake::Baked;
use flint_core::project::AssetKind;
use flint_package::{Package, Registry, SceneCtx, Subsystem};
use std::path::Path;
use std::sync::Arc;

pub use module::{CaveModule, CAVE_MODULE, MODULE};

/// The `cave` package (`packages/cave/package.toml`).
pub static PACKAGE: CavePackage = CavePackage;

pub struct CavePackage;

impl Package for CavePackage {
    fn name(&self) -> &'static str {
        crate::PACKAGE_NAME
    }

    fn register(&self, registry: &mut Registry) {
        registry
            .render_feature(crate::render::CaveFeature::make)
            .named_subsystem(crate::PACKAGE_NAME, for_scene)
            .when_left_out(left_out)
            .script_modules(&[&CAVE_MODULE]);
    }
}

/// What the module's functions read: the scene's cave.
#[derive(Default)]
pub(crate) struct SceneCave(pub Option<Arc<Baked>>);

/// A subsystem for a scene with a `cave`: each cave's bake stood in the
/// physics world, and the first handed to the script module.
pub fn for_scene(ctx: &mut SceneCtx) -> Option<Box<dyn Subsystem>> {
    let entities: Vec<_> = ctx
        .world
        .entities_with_component(crate::CAVE)
        .iter()
        .copied()
        .collect();
    if entities.is_empty() {
        ctx.script.set_module_state(SceneCave(None));
        return None;
    }
    let scene_dir = Path::new(ctx.scene_path)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let mut first = None;
    let mut stood = 0;
    for entity in entities {
        let name = ctx.world.get_name(entity).unwrap_or("?").to_string();
        let view = ctx.world.view(entity, crate::CAVE);
        let recipe = view.str("recipe", "").to_string();
        let solid = view.bool("solid", true);
        let friction = view.f32("friction", 0.6);
        let restitution = view.f32("restitution", 0.0);
        if recipe.is_empty() {
            continue;
        }
        let baked = ctx
            .project
            .resolve(AssetKind::Files, &recipe, &scene_dir)
            .map_err(|e| e.to_string())
            .and_then(|path| crate::bake::of_file(&path));
        let baked = match baked {
            Ok(baked) => baked,
            Err(e) => {
                tracing::warn!("Cave '{name}': {e}");
                continue;
            }
        };
        if solid {
            if let Some(physics) = flint_physics::of_mut(ctx.resources) {
                let (positions, triangles) = baked.collider.clone();
                physics.register_static_solid(entity, positions, triangles, friction, restitution);
                stood += 1;
            }
        }
        first.get_or_insert(baked);
    }
    ctx.script.set_module_state(SceneCave(first.clone()));
    first.map(|_| Box::new(Caves { stood }) as Box<dyn Subsystem>)
}

/// The line a scene with a `cave` hears from a project that leaves the
/// package out.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    let in_use = ctx.packages?;
    let uses: Vec<&str> = [crate::CAVE]
        .into_iter()
        .filter(|name| !ctx.world.entities_with_component(name).is_empty())
        .collect();
    flint_package::left_out_line(
        in_use,
        crate::PACKAGE_NAME,
        &uses,
        "draws no cave and stands no wall",
    )
}

/// The scene's caves: nothing moves, so the subsystem only says it is
/// there and turns the module on.
pub struct Caves {
    /// How many stand in the physics world
    pub stood: usize,
}

impl Subsystem for Caves {
    fn name(&self) -> &'static str {
        crate::PACKAGE_NAME
    }

    fn script_modules(&self) -> &[&'static str] {
        &[MODULE]
    }
}
