//! The display-bloom package's player part (#1966): what a launcher lists
//! ([`PACKAGE`]).
//!
//! | when | what |
//! |---|---|
//! | once a run, before any scene binds | the style, on the Package API (`Registry::style`), which every host's base style registry holds |
//! | a scene that glows with it, in a project whose `[packages]` leaves it out | one line saying it draws no glow |

use crate::{PACKAGE_NAME, STYLE};
use flint_package::{Package, Registry, SceneCtx};

/// The `display-bloom` package (`packages/display-bloom/package.toml`).
pub static PACKAGE: DisplayBloomPackage = DisplayBloomPackage;

pub struct DisplayBloomPackage;

impl Package for DisplayBloomPackage {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// Its style, and its line for a project that leaves it out.
    fn register(&self, registry: &mut Registry) {
        registry.style(&STYLE).when_left_out(left_out);
    }
}

/// What a scene with a `[post_process.styles.display_bloom]` table hears
/// when the project's `[packages]` leaves `display-bloom` out.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    let in_use = ctx.packages?;
    let styled = ctx
        .tables
        .get("post_process")
        .and_then(|p| p.get("styles"))
        .and_then(|s| s.get(STYLE.name))
        .is_some();
    let uses: &[&str] = if styled {
        &["[post_process.styles.display_bloom]"]
    } else {
        &[]
    };
    flint_package::left_out_line(in_use, PACKAGE_NAME, uses, "draws no glow")
}
