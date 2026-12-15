//! The sprite package's player part (#1665): what a launcher lists
//! ([`PACKAGE`]).
//!
//! | when | what |
//! |---|---|
//! | every renderer a host builds from the package list (the player, `flint render` and its captures, `flint edit`) | [`SpriteFeature`](crate::SpriteFeature), the renderer's sprite feature (`Registry::render_feature`) |
//! | the scene's build | a subsystem that enables the `sprite` and `screen_ui` modules, in every scene |
//!
//! A project that leaves the package out hears once that its sprites draw
//! nothing.

mod module;
mod screen_ui;

use crate::components as comp;
use crate::components::{PARALLAX, SCREEN_ANCHOR, UI_FILL};
use crate::PACKAGE_NAME;
use flint_package::{Package, Registry, SceneCtx, Subsystem};

pub use module::{SpriteModule, MODULE, SPRITE_MODULE};
pub use screen_ui::{ScreenUiModule, SCREEN_UI_MODULE};

/// The `sprite` package (`packages/sprite/package.toml`).
pub static PACKAGE: SpritePackage = SpritePackage;

pub struct SpritePackage;

impl Package for SpritePackage {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// Its render feature, the subsystem that enables its modules (every
    /// scene has one), its modules and its line for a project that leaves
    /// it out.
    fn register(&self, registry: &mut Registry) {
        registry
            .render_feature(crate::SpriteFeature::make)
            .named_subsystem(PACKAGE_NAME, for_scene)
            .when_left_out(left_out)
            .script_modules(&[&SPRITE_MODULE, &SCREEN_UI_MODULE]);
    }
}

/// Enables the `sprite` and `screen_ui` modules; the drawing is the render
/// feature's.
struct Sprites;

impl Subsystem for Sprites {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    fn script_modules(&self) -> &[&'static str] {
        &[module::MODULE, screen_ui::MODULE]
    }
}

fn for_scene(_ctx: &mut SceneCtx) -> Option<Box<dyn Subsystem>> {
    Some(Box::new(Sprites))
}

/// What a scene with sprites hears when the project's `[packages]` leaves
/// `sprite` out.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    let in_use = ctx.packages?;
    let uses: Vec<&str> = [
        comp::SPRITE,
        comp::UI_TEXT,
        SCREEN_ANCHOR,
        UI_FILL,
        PARALLAX,
    ]
    .into_iter()
    .filter(|c| !ctx.world.entities_with_component(c).is_empty())
    .collect();
    flint_package::left_out_line(in_use, PACKAGE_NAME, &uses, "draw nothing")
}
