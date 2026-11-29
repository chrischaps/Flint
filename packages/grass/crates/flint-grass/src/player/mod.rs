//! The grass package's player part (#1742): what a launcher lists
//! ([`PACKAGE`]).
//!
//! | when | what |
//! |---|---|
//! | every host's renderer | [`GrassFeature`](crate::render::GrassFeature), its render feature (the command line's points copy it from here) |
//! | the scene's bind | the feature's own `bind_scene` grows a `grass_ground`; with the terrain (`[with.terrain]`) a ground grower grows a terrain's grass on the ground its binder made |
//! | the scene's build | the [`GrassSubsystem`] for a scene that may grow grass: the player's benders, and a terrain's live `grass.*` |
//! | `Stage::MadeAssets` | the camera, which bends the grass where it stands (the player's, not a capture's) |
//! | `Stage::Sync` | a terrain's `grass.*` a script changed, and its grass grown again on a rebaked ground |
//! | before `prepare` | [`GrassInput`](crate::render::GrassInput), lent |
//! | a scene's panels | the F3 Grass panel, at the kernel's `ScenePanels` point |

mod panel;

pub use panel::GrassDebugPanel;

use crate::render::{GrassEntityPosition, GrassFeature, GrassInput};
use crate::PACKAGE_NAME;
use flint_core::components as comp;
use flint_package::{FrameCtx, Package, Registry, SceneCtx, Stage, StageCtx, Subsystem};
use flint_render::FrameInputs;
use std::path::{Path, PathBuf};

/// The `grass` package (`packages/grass/package.toml`).
pub static PACKAGE: GrassPackage = GrassPackage;

pub struct GrassPackage;

impl Package for GrassPackage {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// Its render feature, its subsystem, its line for a project that
    /// leaves it out, its F3 panel, and with the terrain what grows on the
    /// terrain's ground.
    fn register(&self, registry: &mut Registry) {
        registry
            .render_feature(GrassFeature::make)
            .scene_subsystem(for_scene)
            .when_left_out(left_out);
        #[cfg(feature = "terrain")]
        registry
            .ground_grower(crate::terrain::grow)
            .run_resources(crate::terrain::lend_live_fields);
        if let Some(panels) = registry.point_mut::<flint_package::panels::ScenePanels>() {
            panels.0.push((PACKAGE_NAME, panel::for_scene));
        }
    }
}

/// What a scene with a `grass_ground` hears when the project's
/// `[packages]` leaves `grass` out.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    let in_use = ctx.packages?;
    let uses: Vec<&str> = [comp::GRASS_GROUND]
        .into_iter()
        .filter(|c| !ctx.world.entities_with_component(c).is_empty())
        .collect();
    flint_package::left_out_line(in_use, PACKAGE_NAME, &uses, "grow no grass")
}

/// The subsystem for a scene that may grow grass: one with a
/// `grass_ground` or a `terrain`, or whose renderer already grew some.
pub fn for_scene(ctx: &mut SceneCtx) -> Option<Box<dyn Subsystem>> {
    let has = |c: &str| !ctx.world.entities_with_component(c).is_empty();
    let grown = ctx
        .renderer
        .as_deref()
        .and_then(|r| r.feature::<GrassFeature>())
        .and_then(GrassFeature::grass_config)
        .cloned();
    if !(has(comp::GRASS_GROUND) || has(comp::TERRAIN) || grown.is_some()) {
        return None;
    }
    // Woozy grass (#252) sways on the living package's field: said once
    // when there's none
    let asks = grown.as_ref().and_then(|c| c.wooze_comb()).is_some();
    #[cfg(feature = "living")]
    crate::living::warn_without_a_field(asks, ctx.tables);
    #[cfg(not(feature = "living"))]
    if asks {
        tracing::warn!(
            "grass.wooze is on, but this build has no living package, so the grass keeps the wall clock"
        );
    }
    let scene_dir = Path::new(ctx.scene_path)
        .parent()
        .unwrap_or(Path::new(""))
        .to_path_buf();
    #[cfg(feature = "terrain")]
    let live = crate::terrain::LiveGrass::of(
        ctx.world,
        ctx.project,
        &scene_dir,
        ctx.resources.get::<flint_package::bind::SceneGround>(),
    );
    Some(Box::new(GrassSubsystem {
        input: GrassInput::default(),
        capture: ctx.capture.is_some(),
        scene_dir,
        #[cfg(feature = "terrain")]
        live,
    }))
}

/// The grass's share of a scene's frames.
pub struct GrassSubsystem {
    /// What the frame's grass reads: the benders.
    input: GrassInput,
    /// A headless capture: nothing bends its grass, as before #1742.
    capture: bool,
    scene_dir: PathBuf,
    #[cfg(feature = "terrain")]
    live: Option<crate::terrain::LiveGrass>,
}

impl Subsystem for GrassSubsystem {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// The camera is final for the frame by `Stage::MadeAssets`: the grass
    /// bends where it stands. At `Stage::Sync`, after every script of the
    /// frame, a terrain's grass as they left it.
    fn update(&mut self, stage: Stage, ctx: &mut StageCtx) {
        if stage == Stage::MadeAssets && !self.capture {
            self.input.benders.clear();
            self.input.benders.push(GrassEntityPosition {
                position: ctx.camera.position_array(),
                _pad: 0.0,
            });
        }
        #[cfg(feature = "terrain")]
        if stage == Stage::Sync {
            if let Some(live) = &mut self.live {
                let ground = ctx.resources.get::<flint_package::bind::SceneGround>();
                live.sync(
                    ctx.world,
                    ctx.renderer.as_deref_mut(),
                    ctx.gpu,
                    ground,
                    ctx.project,
                    &self.scene_dir,
                );
            }
        }
        let _ = &self.scene_dir;
    }

    fn frame_inputs<'s>(&'s self, _: &FrameCtx, inputs: &mut FrameInputs<'s>) {
        if !self.input.benders.is_empty() {
            inputs.features.give(&self.input);
        }
    }
}
