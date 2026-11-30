//! The kuwahara package's player part (#1957): what a launcher lists
//! ([`PACKAGE`]).
//!
//! | when | what |
//! |---|---|
//! | once a run, before any scene binds | the style and its look `ink_wash`, on the Package API (`Registry::style`, `Registry::look`), which every host's base style registry and look search hold |
//! | a scene that paints with it, in a project whose `[packages]` leaves it out | one line saying it draws unpainted |

use crate::{INK_WASH, LEGACY_KEYS, PACKAGE_NAME, STYLE};
use flint_package::{Package, Registry, SceneCtx};

/// The `kuwahara` package (`packages/kuwahara/package.toml`).
pub static PACKAGE: KuwaharaPackage = KuwaharaPackage;

pub struct KuwaharaPackage;

impl Package for KuwaharaPackage {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// Its style and look, and its line for a project that leaves it out.
    fn register(&self, registry: &mut Registry) {
        registry
            .style(&STYLE)
            .look(INK_WASH.0, INK_WASH.1)
            .when_left_out(left_out);
    }
}

/// What a scene with a `[post_process.styles.kuwahara]` table, an old flat
/// `kuwahara_*` key or the `ink_wash` look hears when the project's
/// `[packages]` leaves `kuwahara` out.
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
    let look = post
        .and_then(|p| p.get("look"))
        .and_then(|l| l.as_str())
        .is_some_and(|l| l == INK_WASH.0);
    let mut uses: Vec<String> = Vec::new();
    if styled {
        uses.push("[post_process.styles.kuwahara]".into());
    }
    if let Some(old) = flat {
        uses.push(format!("[post_process] {old}"));
    }
    if look {
        uses.push(format!("look \"{}\"", INK_WASH.0));
    }
    let uses: Vec<&str> = uses.iter().map(String::as_str).collect();
    flint_package::left_out_line(in_use, PACKAGE_NAME, &uses, "draws unpainted")
}
