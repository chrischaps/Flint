//! The terrain package's player part (#1623, ADR 0138 decision 5): what a
//! launcher lists ([`PACKAGE`]).
//!
//! | when | what |
//! |---|---|
//! | the scene's bind (the kernel's scene binder, every host) | [`scene::bind_terrain`](crate::scene::bind_terrain): the first `terrain`'s chunks and material built into the renderer, and its [`SceneGround`] handed back (its grass the grass package's, grown on that ground, #1742) |
//! | a scene no renderer binds (`flint playtest` without `--render`, #1343) | [`scene::read_ground`](crate::scene::read_ground), the kernel's ground reader (`Registry::ground_reader`): the same [`SceneGround`] made with no GPU |
//! | the player, after the bind or the read | physics' static heightfield over the ground's grid (the physics package's, #1617) |
//! | the scene's build | the [`TerrainSubsystem`], which hands the `terrain` module (`terrain_height`, `terrain_normal`, `terrain_slope`, `terrain_surface`) the ground the host kept in its resources |
//! | a package's fixed step (#1819) | the same ground, `ctx.resources.get::<SceneGround>()`: [`SceneGround::at`] is height, normal and layer weights at a point in one call |
//!
//! Every scene builds the subsystem, so `terrain_height` answers 0.0 in a
//! scene without a terrain, as it always did. A capture keeps its bind's
//! ground (#1731), so it reads what the player reads.

mod live;
mod module;
mod watch;

use crate::scene::bind_terrain;
use flint_core::components as comp;
use flint_package::bind::{BindCtx, GroundCtx, SceneGround};
use flint_package::{Package, Registry, SceneCtx, Stage, StageCtx, Subsystem};
use std::path::{Path, PathBuf};

pub use crate::TerrainLiveFields;
pub use live::live_fields;
pub use module::{TerrainGround, TerrainModule, TERRAIN_MODULE};

pub use crate::PACKAGE_NAME;

/// The `terrain` package (`packages/terrain/package.toml`).
pub static PACKAGE: TerrainPackage = TerrainPackage;

pub struct TerrainPackage;

impl Package for TerrainPackage {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// Its scene binder, its subsystem (every scene has one), its line for
    /// a project that leaves it out, its script module and its render
    /// feature (#1740: every host's renderer draws the terrain through it;
    /// the command line's points copy it from here).
    fn register(&self, registry: &mut Registry) {
        registry
            .scene_binder(bind)
            .ground_reader(read_ground)
            .scene_subsystem(for_scene)
            .when_left_out(left_out)
            .script_modules(&[&TERRAIN_MODULE])
            .render_feature(crate::render::TerrainFeature::make)
            .render_feature(crate::render::impostor::ImpostorFeature::make);
    }
}

/// The scene binder: the scene's first terrain built into the renderer the
/// scene was just bound into, and its ground for the host.
pub fn bind(ctx: &mut BindCtx) -> Option<SceneGround> {
    let loaded = bind_terrain(
        ctx.gpu.renderer,
        ctx.gpu.device,
        ctx.gpu.queue,
        ctx.world,
        ctx.bound,
    )?;
    Some(loaded.ground())
}

/// The ground reader (#1343): the ground [`bind`] would hand back, for a
/// host with no renderer (`flint playtest` without `--render`), so its
/// player stands on the terrain and `terrain_height` answers as in a window.
pub fn read_ground(ctx: &mut GroundCtx) -> Option<SceneGround> {
    crate::scene::read_ground(ctx.world, &ctx.scope.project, &ctx.scope.scene_dir)
}

/// What a scene with a terrain hears when the project's `[packages]` leaves
/// `terrain` out.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    let in_use = ctx.packages?;
    let uses: Vec<&str> = [comp::TERRAIN]
        .into_iter()
        .filter(|c| !ctx.world.entities_with_component(c).is_empty())
        .collect();
    flint_package::left_out_line(
        in_use,
        PACKAGE_NAME,
        &uses,
        "draw nothing and hold nothing up",
    )
}

/// Every scene has one: `terrain_height` is any scene's. In the player,
/// one whose terrain is made from its recipe watches it (#1697).
pub fn for_scene(ctx: &mut SceneCtx) -> Option<Box<dyn Subsystem>> {
    let height = TerrainGround::of(ctx.resources.get::<SceneGround>());
    ctx.script.set_module_state(height);
    // The fields other packages' parts make live (#1863: the grass's)
    let others = ctx.resources.get::<TerrainLiveFields>().cloned();
    ctx.script.set_module_state(others.unwrap_or_default());
    let scene_dir = Path::new(ctx.scene_path).parent().unwrap_or(Path::new(""));
    let live = live::LiveTerrain::of(ctx.world, ctx.project, scene_dir);
    let watch = if ctx.capture.is_none() {
        watch::SpecWatch::of(ctx)
    } else {
        None
    };
    Some(Box::new(TerrainSubsystem {
        live,
        watch,
        scene_dir: scene_dir.to_path_buf(),
    }))
}

/// The scene's terrain, as its scripts read it (the `terrain` module) and
/// change it: what they set on its material reaches the renderer
/// at the frame's sync (#1698, [`live`]); and, in the player, the watch on
/// its recipe, which rebakes it when the recipe is saved (#1697, [`watch`]).
pub struct TerrainSubsystem {
    live: Option<live::LiveTerrain>,
    watch: Option<watch::SpecWatch>,
    scene_dir: PathBuf,
}

impl Subsystem for TerrainSubsystem {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    fn script_modules(&self) -> &[&'static str] {
        &[module::MODULE]
    }

    /// Before the scripts, the recipe (#1697): a rebake lands here, before
    /// physics' frame, which takes the new ground the same frame, and the
    /// live reread takes the new recipe as its base. After every script of
    /// the frame, before it is drawn, what they changed on the terrain goes
    /// to the renderer (#1698).
    fn update(&mut self, stage: Stage, ctx: &mut StageCtx) {
        if stage == Stage::PreScripts {
            let rebuilt = self.watch.as_mut().and_then(|watch| watch.poll(ctx));
            if let (Some(recipe), Some(live)) = (rebuilt, &mut self.live) {
                live.rebase(ctx.world, Some(&recipe), &self.scene_dir);
            }
            return;
        }
        if stage != Stage::Sync {
            return;
        }
        if let Some(live) = &mut self.live {
            live.sync(ctx.world, ctx.renderer.as_deref_mut(), ctx.gpu);
        }
    }

    /// The scene's heights go with it.
    fn scene_unloading(&mut self, ctx: &mut SceneCtx) {
        ctx.script.set_module_state(TerrainGround::default());
        self.watch = None;
    }
}
