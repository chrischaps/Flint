//! The user-styles package's player part (#1929): what a launcher lists
//! ([`PACKAGE`]).
//!
//! | when | what |
//! |---|---|
//! | once a run, before any scene binds | the style source ([`SOURCE`]), on the Package API (`Registry::style_source`), which every host's base style registry holds |
//! | a scene beside a `.shader.toml`, in a project whose `[packages]` leaves it out | one line naming its style files, and its styles named as this package's where a scene names one (the kernel's `note_missing_source`) |

use crate::SOURCE;
use flint_core::project::AssetKind;
use flint_package::{Package, Registry, SceneCtx};

/// The package's name, as its manifest says.
pub const PACKAGE_NAME: &str = "user-styles";

/// The `user-styles` package (`packages/user-styles/package.toml`).
pub static PACKAGE: UserStylesPackage = UserStylesPackage;

pub struct UserStylesPackage;

impl Package for UserStylesPackage {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// Its style source. A project that leaves the package out hears of it
    /// through the base registry (`PackageStyles::install`), which names
    /// the package for every style file a scene can see.
    fn register(&self, registry: &mut Registry) {
        registry.style_source(&SOURCE).when_left_out(left_out);
    }
}

/// What a scene whose search lists style files hears when the project's
/// `[packages]` leaves `user-styles` out: the files, which load nothing.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    let in_use = ctx.packages?;
    let files = style_files(ctx);
    let uses: Vec<&str> = files.iter().map(String::as_str).collect();
    flint_package::left_out_line(in_use, PACKAGE_NAME, &uses, LOAD_NOTHING)
}

/// What the scene's style files do without the package: the manifest's
/// `[without] does`.
const LOAD_NOTHING: &str = "load nothing, so the scene draws without them";

/// `3 style files (hologram, inkline, neon)`: the scene's search's
/// `.shader.toml` files, as one use, or none.
fn style_files(ctx: &SceneCtx) -> Option<String> {
    let scene_dir = std::path::Path::new(ctx.scene_path)
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let names: std::collections::BTreeSet<String> = ctx
        .project
        .list(AssetKind::Styles, scene_dir)
        .into_iter()
        .filter(|listed| flint_render::stylize::source::is_style_file(&listed.path))
        .filter_map(|listed| AssetKind::Styles.info().name_of(&listed.path))
        .collect();
    let list = names.iter().cloned().collect::<Vec<_>>().join(", ");
    match names.len() {
        0 => None,
        1 => Some(format!("style files ({list})")),
        n => Some(format!("{n} style files ({list})")),
    }
}
