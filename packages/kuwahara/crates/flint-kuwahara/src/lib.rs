//! The kuwahara package (#1957, epic #1909, ADR 0143): the anisotropic
//! Kuwahara style, the frame painted in brush pools, and its look
//! `ink_wash`. The fourth of the built-in style families to leave the
//! kernel, and the second to give the kernel its old flat keys
//! (`legacy_keys`) and its shading boil (`StyleParam::shading_boil`) as
//! answers, so with it gone the kernel names neither.
//!
//! The style ([`STYLE`]) is a value the kernel's style frame draws: a
//! descriptor and a pass, built through the frame's kit over its public
//! WGSL prelude, with no render feature and no subsystem (ADR 0143
//! decision 5). The `player` part registers it and its look on the Package
//! API (`Registry::style`, `Registry::look`); every host puts the package
//! list's styles under its base style registry before a scene binds, so
//! `--style kuwahara`, `[post_process.styles.kuwahara]`, the old flat keys,
//! `--look ink_wash` and F4's Styles rows find them as they did when they
//! were built in.

mod style;

pub use style::{shaders, INK_WASH, LEGACY_KEYS, ORDER, PACKAGE_NAME, STYLE};

#[cfg(feature = "player")]
pub mod player;
