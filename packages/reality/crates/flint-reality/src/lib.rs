//! The reality package (#1971, epic #1909, ADR 0143): the five reality
//! styles, `matrix`, `blood`, `drunk`, `tron` and `underwater` (#746, the
//! looks that were the composite's render modes 1-5), their shared pass,
//! and the deprecated render-mode shim's style half. The sixth of the
//! built-in style families to leave the kernel, and the first that brings
//! several styles in one package.
//!
//! Each style ([`STYLES`]) is a value the kernel's style frame draws: a
//! descriptor and the shared [`reality`] pass, built through the frame's
//! kit over its public WGSL prelude (the tear's noise among it), with no
//! render feature and no subsystem (ADR 0143 decision 5). The `player`
//! part registers the five on the Package API (`Registry::style`) and the
//! render modes' styles ([`MODE_STYLES`], `flint_render::render_mode`), so
//! `--style matrix`, `[post_process.styles.tron]`, `--render-mode 1` and
//! Rhai's `set_render_mode` draw as they did when the styles were built in.

mod blood;
mod drunk;
mod matrix;
mod mode;
pub mod reality;
mod tron;
mod underwater;

pub use mode::{apply_mode, MODE_STYLES};
pub use reality::{ORDER, PACKAGE_NAME};

use flint_render::stylize::StyleDescriptor;

/// The five styles, in the order they were registered (ties at
/// [`ORDER`] keep it).
pub static STYLES: [&StyleDescriptor; 5] = [
    &matrix::STYLE,
    &blood::STYLE,
    &drunk::STYLE,
    &tron::STYLE,
    &underwater::STYLE,
];

#[cfg(feature = "player")]
pub mod player;

#[cfg(test)]
mod tests {
    use super::*;
    use flint_render::postprocess::PostProcessConfig;
    use flint_render::stylize::{StyleRegistry, StyleStage};

    fn registry() -> StyleRegistry {
        let mut styles = StyleRegistry::new();
        for style in STYLES {
            styles.register_from(PACKAGE_NAME, style).unwrap();
        }
        styles
    }

    /// #746: the five reality styles are display styles, and run first of
    /// the display chain, where the composite drew them (their
    /// `default_order`, kept from when they were built in, #1971).
    #[test]
    fn the_reality_styles_run_first_of_the_display_chain() {
        let config = PostProcessConfig::default();
        let chain: Vec<&str> = registry()
            .stage_chain(StyleStage::Display, &config)
            .iter()
            .map(|(d, _)| d.name)
            .collect();
        assert_eq!(
            chain[..5],
            ["matrix", "blood", "drunk", "tron", "underwater"]
        );
        for d in STYLES {
            assert_eq!(d.stage, StyleStage::Display, "{}", d.name);
            assert!(
                !d.yields,
                "{} draws over every pixel, as the composite did",
                d.name
            );
            assert!(!d.is_enabled(&config), "{} is off until asked for", d.name);
            assert_eq!(d.default_order, Some(ORDER));
        }
        assert_eq!(
            MODE_STYLES.styles,
            STYLES.map(|d| d.name),
            "the shim saves and puts back the five"
        );
    }
}
