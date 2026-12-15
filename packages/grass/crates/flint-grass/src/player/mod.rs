//! The grass package's player part (#1742): what a launcher lists
//! ([`PACKAGE`]).
//!
//! | when | what |
//! |---|---|
//! | every host's renderer | [`GrassFeature`](crate::render::GrassFeature), its render feature (the command line's points copy it from here) |
//! | the scene's bind | the feature's own `bind_scene` grows a `grass_ground`; with the terrain (`[with.terrain]`) a ground grower grows a terrain's grass on the ground its binder made |
//! | the scene's build | the [`GrassSubsystem`], for every scene: a game may grow grass on its own ground at any frame (#1864); the player's benders, and a terrain's live `grass.*` |
//! | `Stage::MadeAssets` | the camera, which bends the grass where it stands (the player's, not a capture's), on a frame the renderer holds grass |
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
            .named_subsystem(PACKAGE_NAME, for_scene)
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

/// What a scene with a `grass_ground`, or a ground that writes the grass's
/// keys (its manifest's `[provides] fields`, a terrain's `grass.*`, #1896),
/// hears when the project's `[packages]` leaves `grass` out.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    let in_use = ctx.packages?;
    let components = [comp::GRASS_GROUND]
        .into_iter()
        .filter(|c| !ctx.world.entities_with_component(c).is_empty());
    let manifest = in_use.left_out.iter().find(|p| p.name == PACKAGE_NAME);
    let fields = manifest
        .map(|m| m.provides.fields.as_slice())
        .unwrap_or_default()
        .iter()
        .map(String::as_str)
        .filter(|entry| writes_field(ctx.world, entry));
    let uses: Vec<&str> = components.chain(fields).collect();
    flint_package::left_out_line(in_use, PACKAGE_NAME, &uses, "grow no grass")
}

/// Whether an entity of `world` writes a field the `[provides] fields`
/// entry names (`terrain.grass.*`): only those with its component are asked.
fn writes_field(world: &flint_ecs::FlintWorld, entry: &str) -> bool {
    let Some((component, _)) = flint_core::package::field_of(entry) else {
        return false;
    };
    world
        .entities_with_component(component)
        .iter()
        .any(|&id| flint_core::package::writes_field(entry, |c| world.get_component(id, c)))
}

/// The subsystem, for every scene the grass package is in (#1864): a
/// scene's grass grows at its bind, but a game may grow its own later, from
/// a `PlayerExtension`'s update (`GrassFeature::set_grass_ground`), and
/// that grass bends as a scene's does. A frame with no grass lends nothing
/// ([`GrassSubsystem::bend`]).
pub fn for_scene(ctx: &mut SceneCtx) -> Option<Box<dyn Subsystem>> {
    let grown = ctx
        .renderer
        .as_deref()
        .and_then(|r| r.feature::<GrassFeature>())
        .and_then(GrassFeature::grass_config)
        .cloned();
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
        #[cfg(feature = "terrain")]
        live,
        ..GrassSubsystem::new(ctx.capture.is_some(), scene_dir)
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

impl GrassSubsystem {
    /// One with no benders yet and no terrain's live grass.
    fn new(capture: bool, scene_dir: PathBuf) -> Self {
        Self {
            input: GrassInput::default(),
            capture,
            scene_dir,
            #[cfg(feature = "terrain")]
            live: None,
        }
    }

    /// The frame's benders: the camera where it stands, while the renderer
    /// holds grass (`grass`, its grass feature), whoever grew it and
    /// whenever (#1864). None in a capture, nor on a frame with no grass,
    /// so a scene without any lends the frame nothing.
    fn bend(&mut self, grass: Option<&GrassFeature>, camera: [f32; 3]) {
        self.input.benders.clear();
        if self.capture || grass.and_then(GrassFeature::grass_config).is_none() {
            return;
        }
        self.input.benders.push(GrassEntityPosition {
            position: camera,
            _pad: 0.0,
        });
    }
}

impl Subsystem for GrassSubsystem {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// The camera is final for the frame by `Stage::MadeAssets`: the grass
    /// bends where it stands. At `Stage::Sync`, after every script of the
    /// frame, a terrain's grass as they left it.
    fn update(&mut self, stage: Stage, ctx: &mut StageCtx) {
        if stage == Stage::MadeAssets {
            let grass = ctx
                .renderer
                .as_deref()
                .and_then(|r| r.feature::<GrassFeature>());
            self.bend(grass, ctx.camera.position_array());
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::GrassConfig;

    fn benders(subsystem: &GrassSubsystem) -> Vec<[f32; 3]> {
        subsystem.input.benders.iter().map(|b| b.position).collect()
    }

    /// #1864: a scene with no grass at its build still has the subsystem,
    /// and grass a game grows on a later frame (its extension's update,
    /// through the feature) bends round the camera from that frame on.
    #[test]
    fn grass_grown_after_the_build_bends_round_the_camera() {
        let mut grass = GrassFeature::default();
        let mut subsystem = GrassSubsystem::new(false, PathBuf::new());

        // No grass yet: nothing lent, the frame is free of it
        subsystem.bend(Some(&grass), [1.0, 2.0, 3.0]);
        assert!(benders(&subsystem).is_empty());
        subsystem.bend(None, [1.0, 2.0, 3.0]);
        assert!(benders(&subsystem).is_empty(), "no renderer, no grass");

        // The game grows its grass: the camera bends it, where it stands
        grass.set_grass_config(GrassConfig {
            enabled: true,
            ..Default::default()
        });
        subsystem.bend(Some(&grass), [1.0, 2.0, 3.0]);
        assert_eq!(benders(&subsystem), [[1.0, 2.0, 3.0]]);
        subsystem.bend(Some(&grass), [4.0, 0.5, -6.0]);
        assert_eq!(benders(&subsystem), [[4.0, 0.5, -6.0]], "one bender, moved");

        // The game takes its grass away: the camera stops bending
        grass.unload_grass();
        subsystem.bend(Some(&grass), [1.0, 2.0, 3.0]);
        assert!(benders(&subsystem).is_empty(), "unloaded, nothing lent");

        // A capture bends nothing, as before #1742
        let mut capture = GrassSubsystem::new(true, PathBuf::new());
        grass.set_grass_config(GrassConfig::default());
        capture.bend(Some(&grass), [1.0, 2.0, 3.0]);
        assert!(benders(&capture).is_empty());
    }
}
