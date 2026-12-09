//! The pencil package (#1980, epic #1909, ADR 0143): the pencil style, a
//! sketch in hatching and contour on paper, with its per-entity component
//! `pencil_style` and its five looks (`graphite`, `coloured_pencil`,
//! `blueprint`, `charcoal`, `rotoscope`). The seventh of the built-in style
//! families to leave the kernel, and the one that reads most of the frame
//! at once: the shared edges, the style albedo, the variant table and the
//! style images (papers and stroke strips), all of which stay the frame's
//! (ADR 0143 decision 1).
//!
//! The style ([`STYLE`]) is a value the kernel's style frame draws: a
//! descriptor and its passes (prep, the tensor flow's blur, the draw),
//! built through the frame's kit over its public WGSL prelude, with no
//! render feature and no subsystem (decision 5). The `player` part
//! registers it and its looks on the Package API (`Registry::style`,
//! `Registry::look`); every host puts the package list's styles under its
//! base style registry before a scene binds, so `--style pencil`,
//! `[post_process.styles.pencil]`, a `pencil_style` entity, a `style_mask`
//! naming it, `--look graphite` and F4's Styles rows find them as they did
//! when they were built in.

mod style;

pub use style::{
    draw_on_shader, draw_shader, flow_shader, prep_shader, COMPONENT, DIRECTIONS, LOOKS, ORDER,
    PACKAGE_NAME, SCOPES, STYLE,
};

#[cfg(feature = "player")]
pub mod player;
