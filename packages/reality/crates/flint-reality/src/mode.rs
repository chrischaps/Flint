//! The deprecated render modes' style half (#746; the reality package's
//! since #1971, ADR 0143 decision 4): which of the five styles a mode
//! switches on, and how. The kernel's `flint_render::render_mode` keeps the
//! rest (`RenderMode`, the tear, the shim that saves and puts back), and
//! asks this through the [`ModeStyles`] the player part registers.
//!
//! | mode | its style |
//! |---|---|
//! | 1 Matrix | `matrix`, following the tear, `rate` = z (0 reads 6) |
//! | 2 blood | `blood`, following the tear |
//! | 3 drunk | `drunk` at `blend` = mix |
//! | 4 Tron | `tron`, following the tear |
//! | 5 underwater | `underwater` (`depth`, `churn`, `daylight`, `glow` = x, y, z, w; `blend` = mix) |

use flint_render::render_mode::{ModeStyles, RenderMode};
use flint_render::stylize::StyleSettings;

/// The render modes' styles, as the shim saves them and writes them.
pub static MODE_STYLES: ModeStyles = ModeStyles {
    styles: &["matrix", "blood", "drunk", "tron", "underwater"],
    apply: apply_mode,
};

/// Write `mode`'s style into `styles`: what `RenderMode::apply` did for
/// the styles before #1971, after the kernel's tear.
pub fn apply_mode(mode: &RenderMode, styles: &mut StyleSettings) {
    let [x, y, z, w] = mode.params;
    let mix = mode.mix.clamp(0.0, 1.0);
    let tear_look = |styles: &mut StyleSettings, name: &str| {
        styles.set_enabled(name, true);
        styles.set_follows_tear(name, true);
        styles.set_blend(name, None);
    };
    match mode.mode {
        1 => {
            tear_look(styles, "matrix");
            styles.set_param("matrix", "rate", if z < 0.01 { 6.0 } else { z });
        }
        2 => tear_look(styles, "blood"),
        3 => {
            styles.set_enabled("drunk", true);
            styles.set_blend("drunk", Some(mix));
        }
        4 => tear_look(styles, "tron"),
        5 => {
            styles.set_enabled("underwater", true);
            styles.set_blend("underwater", Some(mix));
            styles.set_param("underwater", "depth", x);
            styles.set_param("underwater", "churn", y.clamp(0.0, 1.0));
            styles.set_param("underwater", "daylight", z.clamp(0.0, 1.0));
            styles.set_param("underwater", "glow", w.clamp(0.0, 1.0));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_render::postprocess::PostProcessConfig;
    use flint_render::render_mode::{set_mode_styles, RenderModeShim};

    fn mode(mode: u32, mix: f32, params: [f32; 4]) -> Option<RenderMode> {
        Some(RenderMode { mode, mix, params })
    }

    /// Each mode is its style and the kernel's tear (the kernel's own
    /// `render_mode` test, from before #1971, with the package's styles).
    #[test]
    fn each_mode_is_its_style_and_the_tear() {
        set_mode_styles(MODE_STYLES);
        let mut config = PostProcessConfig::default();
        mode(1, 0.5, [3.0, 0.0, 0.0, 0.0])
            .unwrap()
            .apply(&mut config);
        assert_eq!(
            (config.tear, config.tear_scale, config.tear_iris),
            (0.5, 3.0, false)
        );
        assert!(config.styles.is_enabled("matrix") && config.styles.follows_tear("matrix"));
        assert_eq!(
            config.styles.param("matrix", "rate"),
            Some(6.0),
            "0 reads as 6"
        );

        let mut config = PostProcessConfig::default();
        mode(5, 0.7, [0.4, 0.3, 0.9, 0.2])
            .unwrap()
            .apply(&mut config);
        assert_eq!(config.tear, 0.0, "underwater is no tear");
        assert_eq!(config.styles.blend("underwater"), 0.7);
        assert_eq!(config.styles.param("underwater", "depth"), Some(0.4));
        assert_eq!(config.styles.param("underwater", "glow"), Some(0.2));
        assert!(!config.styles.follows_tear("underwater"));

        let mut config = PostProcessConfig::default();
        mode(6, 0.5, [0.0, 1.0, 0.0, 0.0])
            .unwrap()
            .apply(&mut config);
        assert!(config.tear_iris);
        assert!(
            MODE_STYLES
                .styles
                .iter()
                .all(|s| !config.styles.is_enabled(s)),
            "the tear alone"
        );
    }

    /// Transient, as the mode was: a switch from one mode to another leaves
    /// nothing of the first, and the scene's own settings come back.
    #[test]
    fn the_shim_puts_back_what_the_styles_overwrote() {
        set_mode_styles(MODE_STYLES);
        let mut config = PostProcessConfig {
            tear: 0.2,
            ..Default::default()
        };
        config.styles.set_enabled("tron", true);
        config.styles.set_param("tron", "spacing", 4.0);
        let authored = config.clone();
        let mut shim = RenderModeShim::default();
        assert!(shim.stamp(&mut config, mode(4, 0.8, [0.0; 4])));
        assert!(config.styles.follows_tear("tron"));
        assert!(shim.stamp(&mut config, mode(1, 0.5, [0.0; 4])));
        assert!(
            !config.styles.follows_tear("tron"),
            "the first mode's writes are gone"
        );
        assert!(config.styles.is_enabled("matrix"));
        assert!(shim.stamp(&mut config, None));
        assert_eq!(config.styles, authored.styles);
        assert_eq!(config.tear, 0.2);
    }
}
