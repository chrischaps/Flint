//! The ascii package (#1982, epic #1909, ADR 0143): the ASCII style, the
//! frame drawn in glyphs, with its per-entity component `ascii_style` and
//! its two looks (`ascii_noir`, `matrix`). The last of the built-in style
//! families to leave the kernel, and the largest: it reads the frame's
//! glyph atlas, palettes, history and held targets, the shared edges, the
//! variant table and the style mask, all of which stay the frame's (ADR
//! 0143 decision 1), and it answers what the kernel used to ask of it by
//! name: it draws the `edges` debug view with its legend
//! (`StyleDescriptor::debug_view`) and keeps its glyph grid as text
//! (`keeps_text`), which `--ascii-text`, flip counts, text goldens and look
//! measures read.
//!
//! The style ([`STYLE`]) is a value the kernel's style frame draws: a
//! descriptor and its passes, built through the frame's kit over its
//! public WGSL prelude, with no render feature and no subsystem (decision
//! 5). The `player` part registers it and its looks on the Package API
//! (`Registry::style`, `Registry::look`).

mod ascii;

pub use ascii::*;

#[cfg(feature = "player")]
pub mod player;
