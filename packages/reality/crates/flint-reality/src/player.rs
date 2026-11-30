//! The reality package's player part (#1971): what a launcher lists
//! ([`PACKAGE`]).
//!
//! | when | what |
//! |---|---|
//! | once a run, before any scene binds | the five styles, on the Package API (`Registry::style`), which every host's base style registry holds; and the render modes' styles (`render_mode::set_mode_styles`), which the deprecated `--render-mode` and Rhai's `set_render_mode` draw through |
//! | a scene that draws one, in a project whose `[packages]` leaves it out | one line naming its tables |

use crate::{MODE_STYLES, PACKAGE_NAME, STYLES};
use flint_package::{Package, Registry, SceneCtx};

/// The `reality` package (`packages/reality/package.toml`).
pub static PACKAGE: RealityPackage = RealityPackage;

pub struct RealityPackage;

impl Package for RealityPackage {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// Its five styles and the render modes' style half, and its line for
    /// a project that leaves it out.
    fn register(&self, registry: &mut Registry) {
        for style in STYLES {
            registry.style(style);
        }
        flint_render::render_mode::set_mode_styles(MODE_STYLES);
        registry.when_left_out(left_out);
    }
}

/// What a scene with one of the five's `[post_process.styles.<name>]`
/// tables hears when the project's `[packages]` leaves `reality` out.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    let in_use = ctx.packages?;
    let tables = ctx
        .tables
        .get("post_process")
        .and_then(|p| p.get("styles"))
        .and_then(|s| s.as_table());
    let uses: Vec<String> = STYLES
        .iter()
        .filter(|d| tables.is_some_and(|t| t.contains_key(d.name)))
        .map(|d| format!("[post_process.styles.{}]", d.name))
        .collect();
    let uses: Vec<&str> = uses.iter().map(String::as_str).collect();
    let and_so = if uses.len() == 1 {
        "draws as the plain scene"
    } else {
        "draw as the plain scene"
    };
    flint_package::left_out_line(in_use, PACKAGE_NAME, &uses, and_so)
}
