//! The contour package (#1916, epic #1909, ADR 0143): the contour style,
//! ink lines over the scene from the shared edges' depth steps and the
//! picture's luminance, which can boil on the wooze field's clock. The
//! third of the built-in style families to leave the kernel, and the
//! first that reads the frame's shared edges from a package and gives the
//! kernel two descriptor answers it used to know by name: its old flat
//! `contour_*` keys (`legacy_keys`) and its `boil` as the shading boil's
//! ink (`StyleParam::shading_boil`).
//!
//! The style ([`STYLE`]) is a value the kernel's style frame draws: a
//! descriptor and a pass, built through the frame's kit over its public
//! WGSL prelude, with no render feature and no subsystem (ADR 0143
//! decision 5). The `player` part registers it on the Package API
//! (`Registry::style`); every host puts the package list's styles under
//! its base style registry before a scene binds, so `--style contour`,
//! `[post_process.styles.contour]`, the old flat keys and F4's Styles rows
//! find it as they did when it was built in.

mod style;

pub use style::{shader, ContourUniforms, LEGACY_KEYS, ORDER, PACKAGE_NAME, STYLE};

#[cfg(feature = "player")]
pub mod player;
