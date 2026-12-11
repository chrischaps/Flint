//! A package's share of a scene the renderer binds (#1623, ADR 0138
//! decision 5).
//!
//! `SceneRenderer::bind_scene` draws only the plain data it is handed. A
//! package whose component the renderer draws builds it here, right after
//! the bind and before the scene's models, in every host that binds a scene:
//! the player (`stage_scene`), the scene viewer and `flint render`. The
//! terrain package is the one so far: its chunks and material, and the
//! ground it hands back ([`SceneGround`]), which the player gives physics'
//! heightfield and the terrain's own `terrain_height`. What grows on that
//! ground is a [`GrowOnGround`], run after every binder with the ground
//! they made (#1742: the grass package's `[with.terrain]` part grows a
//! terrain's grass), so no package's binder need run before another's.
//!
//! Not an [`AssetMaker`](crate::assets::AssetMaker): a maker runs only where
//! a host makes assets (the player, and `flint render` only with living
//! props or `--procgen`), and it is lent no [`BoundScene`], whose grass a
//! terrain's yields to a `grass_ground`'s.

use crate::assets::Gpu;
use flint_core::package::InUse;
use flint_ecs::FlintWorld;
/// The scene's ground, and what it is at a point (#1819): a package reads
/// it from its fixed step as `ctx.resources.get::<SceneGround>()` and asks
/// [`SceneGround::at`] for the height, normal and layer weights there.
pub use flint_geometry::ground::{GroundPoint, GroundTile, SceneGround, SplatWeights};
/// The scene's tracks in the snow (#1987): a package's fixed step stamps
/// them as `ctx.resources.get::<GroundTracks>()` and [`GroundTracks::stamp`]
/// (a [`Stamp`] a ski a step), and reads them back with
/// [`GroundTracks::at`]. The terrain package draws them.
pub use flint_geometry::tracks::{GroundTracks, Stamp, TrackPoint};
use flint_render::BoundScene;

/// What a binder is lent: the renderer the scene was just bound into, the
/// world, and what the bind made of it. The world is lent to write (#1825): a binder may spawn
/// what its component makes (the terrain's scatter), after the scene's own
/// entities and before the host loads the models, so they draw and stand.
pub struct BindCtx<'a> {
    pub gpu: Gpu<'a>,
    pub world: &'a mut FlintWorld,
    pub bound: &'a mut BoundScene,
    /// Where the host's camera stands as the scene comes up (#1889), when it
    /// knows: a binder of what streams by distance (the terrain's tiles)
    /// builds only what is near it. `None` (the viewer): build everything.
    pub focus: Option<[f32; 3]>,
}

/// A package's share of the bind: what it built into the renderer, and the
/// scene's ground when it built one.
pub type BindScene = fn(&mut BindCtx) -> Option<SceneGround>;

/// What a package grows on the scene's ground (#1742): run after every
/// [`BindScene`], with the ground they made, in every host that binds. The
/// grass package's `[with.terrain]` part grows a terrain's grass so, from
/// the heights and splat weights the ground carries.
pub type GrowOnGround = fn(&mut BindCtx, &SceneGround);

/// What a ground reader is lent (#1343): the world, and where the scene's
/// files are found. No renderer: a host binds none (`flint playtest`
/// without `--render`, a headless test), so the scene is drawn nowhere but
/// still has the ground its package would have bound, and what the binder
/// would have spawned (#1825: the terrain's scatter, its trunks' colliders).
pub struct GroundCtx<'a> {
    pub world: &'a mut FlintWorld,
    pub scope: &'a flint_core::project::AssetScope,
    /// Where the host's camera stands, as [`BindCtx::focus`] (#1889).
    pub focus: Option<[f32; 3]>,
}

/// A package's ground for a scene no renderer binds: the same
/// [`SceneGround`] its [`BindScene`] hands back, made with no GPU, so
/// physics' heightfield and `terrain_height` are what the player's are.
pub type ReadGround = fn(&mut GroundCtx) -> Option<SceneGround>;

/// `readers` of the packages `packages` lets in (`None`: every one), each
/// asked in turn; the last ground one hands back, as [`bind_with`] keeps.
pub fn read_with(
    readers: impl IntoIterator<Item = (&'static str, ReadGround)>,
    packages: Option<&InUse>,
    ctx: &mut GroundCtx,
) -> Option<SceneGround> {
    let mut ground = None;
    for (package, read) in readers {
        if packages.is_some_and(|in_use| !in_use.is_on(package)) {
            continue;
        }
        if let Some(made) = read(ctx) {
            ground = Some(made);
        }
    }
    ground
}

/// The binders a host that has no player registry asks (the scene viewer,
/// through `flint_package::cli::points()`): each with its package's name,
/// in the order the packages registered, then what grows on the ground
/// (#1742). The CLI fills it from the player's registry.
#[derive(Default, Clone)]
pub struct SceneBinders(
    pub Vec<(&'static str, BindScene)>,
    pub Vec<(&'static str, GrowOnGround)>,
);

impl SceneBinders {
    /// Every binder of a package `packages` lets in, run in turn on `ctx`,
    /// then every grower on the ground they made; the last ground one hands
    /// back.
    pub fn bind(&self, packages: Option<&InUse>, ctx: &mut BindCtx) -> Option<SceneGround> {
        bind_with(
            self.0.iter().copied(),
            self.1.iter().copied(),
            packages,
            ctx,
        )
    }
}

/// `binders` of the packages `packages` lets in (`None`: every one), run in
/// turn on `ctx`, then each of their `growers` on the ground they made; the
/// last ground one hands back.
pub fn bind_with(
    binders: impl IntoIterator<Item = (&'static str, BindScene)>,
    growers: impl IntoIterator<Item = (&'static str, GrowOnGround)>,
    packages: Option<&InUse>,
    ctx: &mut BindCtx,
) -> Option<SceneGround> {
    let mut ground = None;
    for (package, bind) in binders {
        if packages.is_some_and(|in_use| !in_use.is_on(package)) {
            continue;
        }
        if let Some(made) = bind(ctx) {
            ground = Some(made);
        }
    }
    if let Some(ground) = &ground {
        for (package, grow) in growers {
            if packages.is_some_and(|in_use| !in_use.is_on(package)) {
                continue;
            }
            grow(ctx, ground);
        }
    }
    ground
}
