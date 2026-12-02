//! The rig-2d package's player part: what a launcher lists ([`PACKAGE`]).
//!
//! It owns no subsystem. The cutout kind goes on the animation package's
//! `ClipKinds` point (so each scene's animation, and each capture's, plays
//! its rigs at [`SLOT_CUTOUT`](crate::kind::SLOT_CUTOUT)), and a scene
//! binder, which every host runs as a scene comes up, puts the deform draw
//! on the sprite feature's 2D-draw point (once a renderer) and loads the
//! meshes' textures, which the kernel doesn't know to.

use crate::kind::{CutoutKind, KIND};
use crate::render::DeformDraw;
use crate::{CUTOUT, PACKAGE_NAME, SPRITE_MESH};
use flint_animation::player::{ClipKinds, KindCtx, KindEntry, Say};
use flint_animation::ClipKind;
use flint_package::bind::{BindCtx, SceneGround};
use flint_package::{Package, Registry, SceneCtx};
use flint_render::model_loader::{load_textures_named, ModelLoadConfig};
use flint_sprite::SpriteFeature;

/// The `rig-2d` package (`packages/rig-2d/package.toml`).
pub static PACKAGE: Rig2dPackage = Rig2dPackage;

pub struct Rig2dPackage;

impl Package for Rig2dPackage {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// Its kind on animation's point (animation and rig register first: it
    /// requires them), its scene binder, and its line for a project that
    /// leaves it out.
    fn register(&self, registry: &mut Registry) {
        match registry.point_mut::<ClipKinds>() {
            Some(kinds) => kinds.0.push(KindEntry {
                package: PACKAGE_NAME,
                name: KIND,
                make,
                late: None,
                skins: None,
            }),
            None => tracing::warn!(
                "rig-2d: the animation package isn't in this run, so cutout rigs play no clips"
            ),
        }
        registry.scene_binder(bind).when_left_out(left_out);
    }
}

/// The scene's cutout kind: it reads each root's clip file when it meets
/// the root.
fn make(ctx: &KindCtx, _say: &mut Say) -> Box<dyn ClipKind> {
    Box::new(CutoutKind::new(ctx.project, ctx.scene_path))
}

/// The deform draw on this renderer's sprite feature, cleared for the new
/// scene, and the meshes' textures loaded.
pub fn bind(ctx: &mut BindCtx) -> Option<SceneGround> {
    let meshes: Vec<_> = ctx
        .world
        .entities_with_component(SPRITE_MESH)
        .iter()
        .copied()
        .collect();
    let renderer = &mut *ctx.gpu.renderer;
    let sprites = renderer.feature_mut::<SpriteFeature>()?;
    match sprites.layered_mut::<DeformDraw>() {
        Some(draw) => draw.clear(),
        None => sprites.add_layered(Box::new(DeformDraw::new())),
    }
    let names: Vec<String> = meshes
        .iter()
        .map(|&id| {
            ctx.world
                .view(id, SPRITE_MESH)
                .str("texture", "")
                .to_string()
        })
        .filter(|n| !n.is_empty())
        .collect();
    if !names.is_empty() {
        let scope = renderer.asset_scope();
        let config = ModelLoadConfig {
            project: scope.project.clone(),
            scene_dir: scope.scene_dir.clone(),
            overrides: Default::default(),
            asked_first: Vec::new(),
        };
        load_textures_named(
            names.iter().map(String::as_str),
            renderer,
            ctx.gpu.device,
            ctx.gpu.queue,
            &config,
        );
    }
    None
}

/// What a scene with cutout rigs or meshes hears when the project's
/// `[packages]` leaves `rig-2d` out.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    let in_use = ctx.packages?;
    let uses: Vec<&str> = [CUTOUT, SPRITE_MESH]
        .into_iter()
        .filter(|c| !ctx.world.entities_with_component(c).is_empty())
        .collect();
    flint_package::left_out_line(
        in_use,
        PACKAGE_NAME,
        &uses,
        "stand in their setup pose, and their meshes draw nothing",
    )
}
