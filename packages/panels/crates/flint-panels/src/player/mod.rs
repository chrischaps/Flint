//! The panels package's player part (#1739, ADR 0141 section 13): what a
//! launcher lists ([`PACKAGE`]).
//!
//! | when | what |
//! |---|---|
//! | every renderer a host builds from the package list (the player, `flint render` and its captures) | [`PanelComposer`], the kernel's view composer (`Registry::view_composer`): the scene's `[panels]` read at `bind_scene_views`, the views and the page each frame |
//! | the scene's build | the [`PanelsSubsystem`], which enables the `panels` module and lays its edits on the renderer's composer |
//!
//! Every scene builds the subsystem, so a script may lay out panels in a
//! scene that has no `[panels]` table, as it always could.

mod module;

use crate::composer::{edit, PanelComposer, PanelEdit};
use flint_package::{Package, Registry, SceneCtx, StageCtx, Subsystem};
use flint_script::context::ScriptCommand;

pub use module::{PanelsModule, MODULE, PANELS_MODULE};

/// The `panels` package (`packages/panels/package.toml`).
pub static PACKAGE: PanelsPackage = PanelsPackage;

pub struct PanelsPackage;

impl Package for PanelsPackage {
    fn name(&self) -> &'static str {
        crate::PACKAGE_NAME
    }

    /// Its view composer, its subsystem (every scene has one) and its
    /// script module.
    fn register(&self, registry: &mut Registry) {
        registry
            .view_composer(PanelComposer::make)
            .named_subsystem(crate::PACKAGE_NAME, for_scene)
            .script_modules(&[&PANELS_MODULE]);
    }
}

/// The scene's subsystem: every scene has one.
pub fn for_scene(_ctx: &mut SceneCtx) -> Option<Box<dyn Subsystem>> {
    Some(Box::new(PanelsSubsystem))
}

/// Enables the `panels` module and lays its edits on the renderer's
/// composer. Without a renderer (a headless playtest) there is no page.
pub struct PanelsSubsystem;

impl Subsystem for PanelsSubsystem {
    fn name(&self) -> &'static str {
        crate::PACKAGE_NAME
    }

    fn script_modules(&self) -> &[&'static str] {
        &[MODULE]
    }

    fn script_command(&mut self, command: &ScriptCommand, ctx: &mut StageCtx) -> bool {
        let ScriptCommand::Module(command) = command else {
            return false;
        };
        let Some(panel) = command.payload::<PanelEdit>() else {
            return false;
        };
        if let Some(renderer) = ctx.renderer.as_deref_mut() {
            edit(renderer, command.function(), panel);
        }
        true
    }
}
