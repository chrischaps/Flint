//! The contour package's player part (#1916): what a launcher lists
//! ([`PACKAGE`]).
//!
//! | when | what |
//! |---|---|
//! | once a run, before any scene binds | the style, on the Package API (`Registry::style`), which every host's base style registry holds |
//! | a scene that inks with it, in a project whose `[packages]` leaves it out | one line saying it draws no ink lines |

use crate::{LEGACY_KEYS, PACKAGE_NAME, STYLE};
use flint_package::{Package, Registry, SceneCtx};

/// The `contour` package (`packages/contour/package.toml`).
pub static PACKAGE: ContourPackage = ContourPackage;

pub struct ContourPackage;

impl Package for ContourPackage {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// Its style, and its line for a project that leaves it out.
    fn register(&self, registry: &mut Registry) {
        registry.style(&STYLE).when_left_out(left_out);
    }
}

/// What a scene with a `[post_process.styles.contour]` table, or an old
/// flat `contour_*` key, hears when the project's `[packages]` leaves
/// `contour` out.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    let in_use = ctx.packages?;
    let post = ctx.tables.get("post_process");
    let styled = post
        .and_then(|p| p.get("styles"))
        .and_then(|s| s.get(STYLE.name))
        .is_some();
    let flat = post.and_then(|p| p.as_table()).and_then(|p| {
        LEGACY_KEYS
            .iter()
            .map(|(old, _)| *old)
            .find(|old| p.contains_key(*old))
    });
    let mut uses: Vec<&str> = Vec::new();
    if styled {
        uses.push("[post_process.styles.contour]");
    }
    let flat_use;
    if let Some(old) = flat {
        flat_use = format!("[post_process] {old}");
        uses.push(&flat_use);
    }
    flint_package::left_out_line(in_use, PACKAGE_NAME, &uses, "draws no ink lines")
}
