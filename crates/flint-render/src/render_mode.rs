//! The render modes, as a deprecated shim (#746): `--render-mode N
//! --mode-mix M --mode-params x,y,z,w` and Rhai's `set_render_mode` /
//! `set_render_mode_params` for one release, mapped onto what replaced
//! them. Remove with them.
//!
//! | mode | what it is now |
//! |---|---|
//! | 1 Matrix | the `matrix` style, `blend_source = "tear"`, `rate` = z |
//! | 2 blood | the `blood` style following the tear, and the ocean's tint (the ocean package's blood tint, read from [`RenderModeShim::shown`]) |
//! | 3 drunk | the `drunk` style at `blend` = mix |
//! | 4 Tron | the `tron` style following the tear |
//! | 5 underwater | the `underwater` style (`depth`, `churn`, `daylight`, `glow` = x, y, z, w; `blend` = mix) and the ocean's underside tint (the ocean package's) |
//! | 6 tear | the tear alone |
//!
//! Modes 1-4 and 6 set `[post_process] tear` to the mix, `tear_scale` to x
//! and `tear_iris` to y >= 0.5, as their mask read them.
//!
//! A mode was transient: shown only the frames a script asks for it. So is
//! this: [`RenderModeShim::stamp`] saves what it overwrites the first frame
//! a mode is asked for and puts it back the first frame none is.
//!
//! The sea's half of modes 2 and 5 is the ocean package's (#1741): a host
//! lends the mode it drew ([`RenderModeShim::shown`]) to the frame's
//! render features (`FrameInputs::features`), and the ocean's feature
//! tints its sea by it.
//!
//! The style half is the reality package's (#1971, ADR 0143 decision 4):
//! which styles a mode switches on, and how, is its [`ModeStyles`],
//! registered on the Package API ([`set_mode_styles`]). The kernel keeps
//! [`RenderMode`] (plain data the ocean reads), the tear keys and the
//! shim's save and put back; without the package a mode draws its tear
//! alone.

use crate::postprocess::PostProcessConfig;
use crate::stylize::StyleSettings;

/// What a mode does to the styles, a style package's answer (#1971): the
/// styles a mode may switch on (which the shim saves and puts back) and
/// the writes for a mode, after the kernel's tear.
#[derive(Clone, Copy)]
pub struct ModeStyles {
    /// The styles a mode may switch on.
    pub styles: &'static [&'static str],
    /// Write `mode`'s styles into `styles`.
    pub apply: fn(&RenderMode, &mut StyleSettings),
}

static MODE_STYLES: std::sync::RwLock<Option<ModeStyles>> = std::sync::RwLock::new(None);

/// Make `styles` what every render mode in this run writes (the reality
/// package's player part does, as it registers, through the Package API).
/// A later call replaces an earlier one.
pub fn set_mode_styles(styles: ModeStyles) {
    *MODE_STYLES.write().unwrap_or_else(|e| e.into_inner()) = Some(styles);
}

/// The run's [`ModeStyles`], if a package gave one.
pub fn mode_styles() -> Option<ModeStyles> {
    *MODE_STYLES.read().unwrap_or_else(|e| e.into_inner())
}

/// The styles a mode may switch on in this run, none without the package.
fn mode_style_names() -> &'static [&'static str] {
    mode_styles().map_or(&[], |m| m.styles)
}

/// A mode the shim draws: 1-6 (0 and anything above 6 draw nothing).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderMode {
    pub mode: u32,
    pub mix: f32,
    pub params: [f32; 4],
}

impl RenderMode {
    /// Whether it draws anything.
    pub fn draws(&self) -> bool {
        (1..=6).contains(&self.mode) && self.mix > 0.0
    }

    /// Write it into `config`: the tear, then the mode's style through the
    /// run's [`ModeStyles`] (none without the reality package). The config
    /// must hold none of the shim's earlier writes (`RenderModeShim` puts
    /// them back first).
    pub fn apply(&self, config: &mut PostProcessConfig) {
        let [x, y, _, _] = self.params;
        let mix = self.mix.clamp(0.0, 1.0);
        if matches!(self.mode, 1..=4 | 6) {
            config.tear = mix;
            config.tear_scale = x;
            config.tear_iris = y >= 0.5;
        }
        if let Some(styles) = mode_styles() {
            (styles.apply)(self, &mut config.styles);
        }
    }
}

/// What the shim overwrote, to put back.
#[derive(Debug, Clone, PartialEq)]
struct Saved {
    tear: (f32, f32, bool),
    styles: StyleSettings,
}

/// The shim's memory between frames: what a mode overwrote in a config
/// that lives on (the player's and the headless game's are stamped, not
/// rebuilt, each frame).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RenderModeShim {
    saved: Option<Saved>,
    /// The mode drawn last, which a host lends the render features.
    shown: Option<RenderMode>,
}

impl RenderModeShim {
    /// Stamp this frame's mode (`None` when no script asked for one) over
    /// `config`: the first frame of a mode saves what it overwrites, each
    /// frame starts from that, and the first frame with none puts it back.
    /// Returns whether it changed `config`.
    pub fn stamp(&mut self, config: &mut PostProcessConfig, mode: Option<RenderMode>) -> bool {
        let mode = mode.filter(RenderMode::draws);
        if let Some(saved) = &self.saved {
            restore(config, saved);
        }
        self.shown = mode;
        match mode {
            Some(mode) => {
                if self.saved.is_none() {
                    self.saved = Some(save(config));
                }
                mode.apply(config);
                true
            }
            None => self.saved.take().is_some(),
        }
    }

    /// Whether a mode is on (its writes are in the config).
    pub fn active(&self) -> bool {
        self.saved.is_some()
    }

    /// The mode stamped last, if it draws: what a host lends the frame's
    /// render features (`FrameInputs::features`), so the ocean's tints its
    /// sea by modes 2 and 5 (#1741).
    pub fn shown(&self) -> Option<&RenderMode> {
        self.shown.as_ref()
    }

    /// Forget the mode without putting anything back: a scene load, whose
    /// config is the new scene's.
    pub fn forget(&mut self) {
        *self = Self::default();
    }
}

fn save(config: &PostProcessConfig) -> Saved {
    let mut styles = StyleSettings::default();
    for name in mode_style_names() {
        styles.restore(name, &config.styles);
    }
    Saved {
        tear: (config.tear, config.tear_scale, config.tear_iris),
        styles,
    }
}

fn restore(config: &mut PostProcessConfig, saved: &Saved) {
    (config.tear, config.tear_scale, config.tear_iris) = saved.tear;
    for name in mode_style_names() {
        config.styles.restore(name, &saved.styles);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(mode: u32, mix: f32, params: [f32; 4]) -> Option<RenderMode> {
        Some(RenderMode { mode, mix, params })
    }

    /// A style package's answer, as the reality package gives its five
    /// (#1971): mode 4 switches the swatch on, following the tear.
    fn toy(mode: &RenderMode, styles: &mut StyleSettings) {
        if mode.mode == 4 {
            styles.set_enabled("style_swatch", true);
            styles.set_follows_tear("style_swatch", true);
        }
    }

    /// The tear is the kernel's whatever package answers the styles: modes
    /// 1-4 and 6 tear by the mix, 5 doesn't.
    #[test]
    fn each_mode_tears_as_its_mask_read() {
        let mut config = PostProcessConfig::default();
        mode(1, 0.5, [3.0, 0.0, 0.0, 0.0])
            .unwrap()
            .apply(&mut config);
        assert_eq!(
            (config.tear, config.tear_scale, config.tear_iris),
            (0.5, 3.0, false)
        );
        let mut config = PostProcessConfig::default();
        mode(5, 0.7, [0.4, 0.3, 0.9, 0.2])
            .unwrap()
            .apply(&mut config);
        assert_eq!(config.tear, 0.0, "underwater is no tear");
        let mut config = PostProcessConfig::default();
        mode(6, 0.5, [0.0, 1.0, 0.0, 0.0])
            .unwrap()
            .apply(&mut config);
        assert!(config.tear_iris);
    }

    /// Transient, as the mode was: the scene's own settings come back the
    /// frame no script asks, a switch from one mode to another leaves
    /// nothing of the first, and a frame with none changes nothing.
    #[test]
    fn the_shim_puts_back_what_it_overwrote() {
        set_mode_styles(ModeStyles {
            styles: &["style_swatch"],
            apply: toy,
        });
        let mut config = PostProcessConfig {
            tear: 0.2,
            ..Default::default()
        };
        config.styles.set_enabled("style_swatch", true);
        config.styles.set_param("style_swatch", "amount", 0.25);
        let authored = config.clone();
        let same = |a: &PostProcessConfig, b: &PostProcessConfig| {
            (a.tear, a.tear_scale, a.tear_iris) == (b.tear, b.tear_scale, b.tear_iris)
                && a.styles == b.styles
        };
        let mut shim = RenderModeShim::default();

        assert!(!shim.stamp(&mut config, None), "nothing to do");
        assert!(shim.stamp(&mut config, mode(4, 0.8, [0.0; 4])));
        assert_eq!(config.tear, 0.8);
        assert!(config.styles.follows_tear("style_swatch"));
        assert!(shim.stamp(&mut config, mode(1, 0.5, [0.0; 4])));
        assert!(
            !config.styles.follows_tear("style_swatch"),
            "the first mode's writes are gone"
        );
        assert!(
            shim.stamp(&mut config, mode(1, 0.0, [0.0; 4])),
            "a mix of 0 heals"
        );
        assert!(same(&config, &authored));
        assert!(!shim.active());
        assert!(!shim.stamp(&mut config, None));
        assert!(same(&config, &authored));
    }
}
