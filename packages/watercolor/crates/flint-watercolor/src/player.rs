//! The watercolor package's player part (#1973): what a launcher lists
//! ([`PACKAGE`]).
//!
//! | when | what |
//! |---|---|
//! | once a run, before any scene binds | the style and its look `watercolor`, on the Package API (`Registry::style`, `Registry::look`), which every host's base style registry and look search hold |
//! | a scene that paints with it, in a project whose `[packages]` leaves it out | one line naming its table, its entities' component and its look |

use crate::{COMPONENT, LOOK, PACKAGE_NAME, STYLE};
use flint_package::{Package, Registry, SceneCtx};

/// The `watercolor` package (`packages/watercolor/package.toml`).
pub static PACKAGE: WatercolorPackage = WatercolorPackage;

pub struct WatercolorPackage;

impl Package for WatercolorPackage {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// Its style and look, and its line for a project that leaves it out.
    fn register(&self, registry: &mut Registry) {
        registry
            .style(&STYLE)
            .look(LOOK.0, LOOK.1)
            .when_left_out(left_out);
    }
}

/// What a scene with a `[post_process.styles.watercolor]` table, an entity
/// carrying `watercolor_style` or the `watercolor` look hears when the
/// project's `[packages]` leaves `watercolor` out.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    let in_use = ctx.packages?;
    let post = ctx.tables.get("post_process");
    let styled = post
        .and_then(|p| p.get("styles"))
        .and_then(|s| s.get(STYLE.name))
        .is_some();
    let painted = !ctx.world.entities_with_component(COMPONENT).is_empty();
    let look = post
        .and_then(|p| p.get("look"))
        .and_then(|l| l.as_str())
        .is_some_and(|l| l == LOOK.0);
    let mut uses: Vec<String> = Vec::new();
    if styled {
        uses.push("[post_process.styles.watercolor]".into());
    }
    if painted {
        uses.push(COMPONENT.into());
    }
    if look {
        uses.push(format!("look \"{}\"", LOOK.0));
    }
    let uses: Vec<&str> = uses.iter().map(String::as_str).collect();
    let and_so = if uses.len() == 1 {
        "draws unpainted"
    } else {
        "draw unpainted"
    };
    flint_package::left_out_line(in_use, PACKAGE_NAME, &uses, and_so)
}
