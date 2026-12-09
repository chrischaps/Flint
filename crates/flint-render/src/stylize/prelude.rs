//! The style frame's WGSL pieces, public (#1915, #1939; ADR 0143
//! section 1): what a style in a package of its own composes its shader
//! from, beside its own file, as a built-in lists them in its
//! [`wgsl!`](super::dev_shader).
//!
//! ```ignore
//! use flint_render::stylize::{kit, prelude::{self, Piece}};
//!
//! const OWN: Piece = Piece::own("invert", "invert.wgsl", include_str!("invert.wgsl"));
//! let shader = kit::shader(device, "Invert Shader", kit::Wgsl::compose(&[prelude::CORE, OWN]));
//! ```
//!
//! The composed text is the files' bytes in order, the same a built-in's
//! `concat!` makes, so a style that moves out of the kernel builds the
//! same pipeline. Each piece keeps its file name, so with
//! `FLINT_STYLE_SHADER_DIR` set the frame's pieces are read from that
//! folder and a package's own from `<dir>/<package>/` (or the folder
//! itself) and hot-reload ([`super::dev_shader`]).
//!
//! These are the only definitions of what they declare: a style never
//! pastes `flint_luma`, `flint_mask_load`, the tear's `hash2` or `fbm`,
//! an `img_*` or a `pal_*`, which `shared_wgsl_tests.rs` holds over this
//! crate and every package crate's WGSL, every function of every piece
//! but its entry points (#1939). The invert package's
//! `tests/invert.rs` is a style package's GPU test drawing such a shader.

/// One file of a shader: its name (as hot reload reads it) and its text.
#[derive(Clone, Copy, Debug)]
pub struct Piece {
    /// The file, relative to the styles' shader folder.
    pub file: &'static str,
    pub text: &'static str,
    /// The package whose own file it is; `None` for the frame's.
    pub package: Option<&'static str>,
}

impl Piece {
    /// A package's own file: `include_str!` it beside the style's module.
    pub const fn own(package: &'static str, file: &'static str, text: &'static str) -> Self {
        Self {
            file,
            text,
            package: Some(package),
        }
    }

    /// The name hot reload reads it by ([`super::dev_shader::file_path`]):
    /// the frame's file as it is, a package's `<package>:<file>`.
    pub fn file_name(&self) -> String {
        match self.package {
            Some(package) => format!("{package}:{}", self.file),
            None => self.file.to_string(),
        }
    }
}

macro_rules! piece {
    ($file:literal) => {
        Piece {
            file: $file,
            text: include_str!($file),
            package: None,
        }
    };
}

/// Colour, luma and depth-to-world helpers: `flint_to_display`,
/// `flint_to_linear`, `flint_luma`, `flint_unproject`, `flint_unproject_h`,
/// `flint_safe_w` (#743).
pub const CORE: Piece = piece!("prelude_core.wgsl");

/// The one hash and value noise: `flint_pcg`, `flint_unit`, `flint_hash1`,
/// `flint_hash3`, `flint_vnoise`, `flint_hash` (#1256).
pub const NOISE: Piece = piece!("noise.wgsl");

/// The shared edges' readers (#743): `flint_edge_texel`, `flint_edge_step`
/// (a depth step as a share of the distance) and `flint_edge_turn`, over
/// the texture [`StyleNeed::Edges`](super::StyleNeed) gives (ASCII, pencil
/// and the contour package read it, #1916). It names no binding.
pub const EDGES_READ: Piece = piece!("edges_read.wgsl");

/// The style mask's reader: `flint_mask_load`, `flint_mask_texel`,
/// `flint_mask_texel_of`, `flint_mask_id`, `flint_mask_blend` (#1256). It
/// names no binding: declare `flint_mask_texture` at your own.
pub const MASK_READ: Piece = piece!("mask_read.wgsl");

/// The slot table's reader, `flint_slot` (#1256); declare `flint_slots`
/// at your own binding.
pub const MASK_SLOT: Piece = piece!("mask_slot.wgsl");

/// A style image's reader (papers and strokes, #390, #547).
pub const STYLE_IMAGE: Piece = piece!("style_image.wgsl");

/// The style image layers' table (`LayerInfo`), put before the uniform
/// that holds it.
pub const STYLE_IMAGE_LAYER: Piece = piece!("style_image_layer.wgsl");

/// The frame's full-screen blit.
pub const BLIT: Piece = piece!("blit.wgsl");

/// The tear's blend of a style's input back over its output (#397).
pub const BLEND_TEAR: Piece = piece!("blend_tear.wgsl");

/// The tear's mask (`tear_mask_at`, `hash2`, `value_noise`, `fbm`), which
/// the composite and the style mask read too (#1912's `wgsl::TEAR_MASK`).
pub const TEAR_MASK: Piece = Piece {
    file: "../tear_mask.wgsl",
    text: crate::wgsl::TEAR_MASK,
    package: None,
};

/// The frame's palette matcher (#320, #1916; ADR 0143 decision 1):
/// `pal_pick` and its helpers, which every palette reader picks a nearest
/// ink with (ASCII's `color = "palette"`, the palette-style package). It
/// names no ink table: put it after your own `palette_ink(i)` and
/// `palette_ink_lab(i)`. Its CPU twin is `Palette::pick`.
pub const PALETTE: Piece = Piece {
    file: "../palette.wgsl",
    text: crate::palette::PALETTE_WGSL,
    package: None,
};

/// Every piece, for tests and tools.
pub const ALL: &[Piece] = &[
    CORE,
    NOISE,
    EDGES_READ,
    MASK_READ,
    MASK_SLOT,
    STYLE_IMAGE,
    STYLE_IMAGE_LAYER,
    BLIT,
    BLEND_TEAR,
    TEAR_MASK,
    PALETTE,
];

#[cfg(test)]
mod tests {
    use super::*;

    /// A composed shader is the files' bytes, as a built-in's `concat!`,
    /// and keeps each one's name, a package's under its package.
    #[test]
    fn a_composed_shader_is_its_pieces_bytes_and_names() {
        const OWN: Piece = Piece::own("toy", "toy.wgsl", "fn toy() {}\n");
        let wgsl = crate::stylize::kit::Wgsl::compose(&[CORE, OWN]);
        assert_eq!(wgsl.text, format!("{}fn toy() {{}}\n", CORE.text));
        assert_eq!(wgsl.files, ["prelude_core.wgsl", "toy:toy.wgsl"]);
        let again = crate::stylize::kit::Wgsl::compose(&[CORE, OWN]);
        assert!(std::ptr::eq(wgsl.text, again.text), "interned once");
    }
}
