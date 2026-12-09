//! The palette-style package (#1916, epic #1909, ADR 0143): the palette
//! style, the whole frame quantized to a palette's colours, the second of
//! the built-in style families to leave the kernel and the first that
//! reads the kernel's palettes (`flint_render::palette`).
//!
//! The style ([`STYLE`]) is a value the kernel's style frame draws: a
//! descriptor and a pass, built through the frame's kit over its public
//! WGSL prelude and the frame's palette matcher (`prelude::PALETTE`), with
//! no render feature and no subsystem (ADR 0143 decision 5). The `player`
//! part registers it on the Package API (`Registry::style`); every host
//! puts the package list's styles under its base style registry before a
//! scene binds, so `--style palette`, `[post_process.styles.palette]` and
//! F4's Styles rows find it as they did when it was built in. The package
//! is called `palette-style` because the kernel keeps palettes; the style
//! is still `palette`.

mod style;

pub use style::{block_pixels, shader, DEFAULT_PALETTE, ORDER, PACKAGE_NAME, STYLE, TABLE_SLOTS};

#[cfg(feature = "player")]
pub mod player;
