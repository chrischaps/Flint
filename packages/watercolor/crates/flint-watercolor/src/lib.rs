//! The watercolor package (#1973, epic #1909, ADR 0143): the watercolor
//! style, the picture as transparent pigment on paper, with its per-entity
//! component `watercolor_style` and its look `watercolor`. The sixth of the
//! built-in style families to leave the kernel, and the first with a
//! component of its own: the component's schema is the package's
//! (`packages/watercolor/schemas/components/watercolor_style.toml`), so a
//! game that leaves the package out has no such component, and a scene that
//! paints an entity with it hears which package it was.
//!
//! The style ([`STYLE`]) is a value the kernel's style frame draws: a
//! descriptor and a pass, built through the frame's kit over its public
//! WGSL prelude, reading the frame's variant table and paper images, with
//! no render feature and no subsystem (ADR 0143 decision 5). The `player`
//! part registers it and its look on the Package API (`Registry::style`,
//! `Registry::look`); every host puts the package list's styles under its
//! base style registry before a scene binds, so `--style watercolor`,
//! `[post_process.styles.watercolor]`, a `watercolor_style` entity,
//! `--look watercolor` and F4's Styles rows find them as they did when they
//! were built in.

mod style;

pub use style::{shaders, COMPONENT, LOOK, ORDER, PACKAGE_NAME, SCOPES, STYLE};

#[cfg(feature = "player")]
pub mod player;
