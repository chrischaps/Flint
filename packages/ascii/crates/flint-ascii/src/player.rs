//! The ascii package's player part (#1982): what a launcher lists
//! ([`PACKAGE`]).
//!
//! | when | what |
//! |---|---|
//! | once a run, before any scene binds | the style and its two looks, on the Package API (`Registry::style`, `Registry::look`), which every host's base style registry and look search hold |
//! | a scene that draws with it, in a project whose `[packages]` leaves it out | one line naming its table, its entities' component, a `style_mask` naming it and its look |

use crate::{COMPONENT, LOOKS, PACKAGE_NAME, STYLE};
use flint_package::{Package, Registry, SceneCtx};

/// The `ascii` package (`packages/ascii/package.toml`).
pub static PACKAGE: AsciiPackage = AsciiPackage;

pub struct AsciiPackage;

impl Package for AsciiPackage {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// Its style and looks, and its line for a project that leaves it out.
    fn register(&self, registry: &mut Registry) {
        registry.style(&STYLE);
        for (name, text) in LOOKS {
            registry.look(name, text);
        }
        registry.when_left_out(left_out);
    }
}

/// What a scene with a `[post_process.styles.ascii]` table, an entity
/// carrying `ascii_style` or a `style_mask` naming ascii, or one of the two
/// looks hears when the project's `[packages]` leaves `ascii` out.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    let in_use = ctx.packages?;
    let post = ctx.tables.get("post_process");
    let styled = post
        .and_then(|p| p.get("styles"))
        .and_then(|s| s.get(STYLE.name))
        .is_some();
    let glyphed = !ctx.world.entities_with_component(COMPONENT).is_empty();
    let masked = ctx
        .world
        .entities_with_component("style_mask")
        .into_iter()
        .any(|id| {
            ctx.world
                .get_component(*id, "style_mask")
                .and_then(|m| m.get("style"))
                .and_then(|s| s.as_str())
                == Some(STYLE.name)
        });
    let look = post
        .and_then(|p| p.get("look"))
        .and_then(|l| l.as_str())
        .filter(|l| LOOKS.iter().any(|(name, _)| name == l));
    let mut uses: Vec<String> = Vec::new();
    if styled {
        uses.push("[post_process.styles.ascii]".into());
    }
    if glyphed {
        uses.push(COMPONENT.into());
    }
    if masked {
        uses.push("style_mask \"ascii\"".into());
    }
    if let Some(look) = look {
        uses.push(format!("look \"{look}\""));
    }
    let uses: Vec<&str> = uses.iter().map(String::as_str).collect();
    let and_so = if uses.len() == 1 {
        "draws as the plain scene"
    } else {
        "draw as the plain scene"
    };
    flint_package::left_out_line(in_use, PACKAGE_NAME, &uses, and_so)
}
