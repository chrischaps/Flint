//! The `[post_process]` configuration (moved out of `postprocess.rs` by
//! #1912): every built-in effect key as a field (#741), the renderer's own
//! fields, and the copy from a scene's block. It holds the styles' tables
//! (`styles`), which the style frame reads; the post chain reads only the
//! effects' fields, so the chain's code names no style type.

/// The macro [`flint_schema::post_effects!`] calls to make
/// [`PostProcessConfig`] (#741): one field a built-in effect's key, named
/// and defaulted as the scene's, then the renderer's own fields (what a
/// script or the game sets, never a scene), passed through with their
/// defaults; and the copy from a scene's [`flint_scene::PostProcessDef`].
macro_rules! post_process_config {
    (
        {
            $(
                $(#[$xmeta:meta])*
                pub $xfield:ident : $xtype:ty = $xdefault:expr
            ),* $(,)?
        }
        $(
            $effect:ident $elabel:literal $ehelp:literal {
                $(
                    $key:ident : $kind:ident = $default:expr,
                    $([$min:literal, $max:literal])? $widget:ident $(($speed:literal))?;
                    $label:literal, $help:literal
                )*
            }
        )*
    ) => {
        /// Post-processing configuration (runtime-adjustable parameters).
        ///
        /// Every built-in effect key of a scene's `[post_process]` is a
        /// field here of the same name and default, made from the effects'
        /// descriptors ([`flint_schema::post_effects`], #741); the fields
        /// after them are the renderer's own.
        #[derive(Debug, Clone)]
        pub struct PostProcessConfig {
            $($(
                #[doc = $help]
                pub $key: flint_schema::post_type!($kind),
            )*)*
            $(
                $(#[$xmeta])*
                pub $xfield: $xtype,
            )*
        }

        impl Default for PostProcessConfig {
            fn default() -> Self {
                Self {
                    $($( $key: $default, )*)*
                    $( $xfield: $xdefault, )*
                }
            }
        }

        impl PostProcessConfig {
            /// The built-in effect key `key`'s field, to read or set by name
            /// (the F4 panel's widgets, `--sweep post.<key>`). `None` for a
            /// key that is no effect's.
            pub fn param_mut(&mut self, key: &str) -> Option<flint_schema::post_effects::PostParamMut<'_>> {
                match key {
                    $($( stringify!($key) => Some(flint_schema::post_param_mut!($kind, &mut self.$key)), )*)*
                    _ => None,
                }
            }

            /// The built-in effect key `key`'s value. `None` for a key that
            /// is no effect's.
            pub fn param(&self, key: &str) -> Option<flint_schema::post_effects::PostValue> {
                match key {
                    $($( stringify!($key) => Some(flint_schema::post_value!($kind, self.$key)), )*)*
                    _ => None,
                }
            }

            /// Every built-in effect key from a scene's block.
            fn copy_params(&mut self, def: &flint_scene::PostProcessDef) {
                $($( self.$key = def.$key; )*)*
            }
        }
    };
}

flint_schema::post_effects!(post_process_config {
    pub enabled: bool = true,
    /// Ground fog (ADR 0106): fog on floors of its own, read from the map
    /// set with `SceneRenderer::set_ground_fog`, so a mist can fill hollows
    /// at many heights. Its density per metre at a texel's floor where the
    /// texel's amount is 1; 0 (the default) is off, as is a renderer with
    /// no map. Unlit and in `ground_fog_color` (linear), it lies under the
    /// distance fog and the aerial tint, and rides `enabled`, not
    /// `fog_enabled`.
    pub ground_fog_density: f32 = 0.0,
    pub ground_fog_color: [f32; 3] = [0.8, 0.82, 0.86],
    /// It falls by e every `1 / ground_fog_falloff` metres over the floor.
    pub ground_fog_falloff: f32 = 0.5,
    /// Steps each view ray marches through it, 1..=64 (clamped at upload).
    pub ground_fog_steps: u32 = 24,
    /// SSAO drawn at half resolution (#1976): the quality key
    /// `ssao_half_res`, never a scene's. Off is the full-resolution pass,
    /// byte for byte.
    pub ssao_half_res: bool = false,
    /// This frame's drawing, from the wooze field. Whoever owns the clock stamps
    /// it each frame with `SceneRenderer::set_boil`; a scene with no field never
    /// does, and its amount of 0 turns both boils off.
    pub boil: flint_core::field_frame::BoilFrame = Default::default(),
    /// Registered stylize passes' settings by style name (#262), from a
    /// scene's `[post_process.styles.<name>]` (Kuwahara's included, #298:
    /// a scene's old `kuwahara_*` keys are folded in on the way).
    pub styles: crate::stylize::StyleSettings = Default::default(),
});

impl PostProcessConfig {
    /// True when any grade component deviates from neutral. The shader
    /// gates the grade block on this (uploaded as grade_enabled) so the
    /// neutral path is the original code verbatim — pow(x, 1.0) is not
    /// trusted to be bit-exact across drivers.
    pub fn grade_active(&self) -> bool {
        self.grade_lift != [0.0; 3] || self.grade_gamma != [1.0; 3] || self.grade_gain != [1.0; 3]
    }

    /// The shading boil's two amounts (#214), the paint's and the ink's:
    /// each the param a style marks as that part
    /// ([`StyleParam::shading_boil`](crate::stylize::StyleParam::shading_boil),
    /// ADR 0143 decision 4; Kuwahara's and contour's `boil`, #599), 0 when
    /// no style here has it.
    pub fn boil_amounts(&self) -> (f32, f32) {
        let amount = |part| {
            crate::stylize::shading_boil(part).map_or(0.0, |(d, param)| d.param(self, param))
        };
        (
            amount(crate::stylize::ShadingBoil::Paint),
            amount(crate::stylize::ShadingBoil::Ink),
        )
    }

    /// Set the shading boil's two amounts ([`boil_amounts`](Self::boil_amounts)).
    /// Neither style is switched on or off, and an amount already held
    /// writes nothing, so a style with no table doesn't get one. A part no
    /// style here has is dropped.
    pub fn set_boil_amounts(&mut self, paint: f32, ink: f32) {
        use crate::stylize::ShadingBoil;
        for (part, amount) in [(ShadingBoil::Paint, paint), (ShadingBoil::Ink, ink)] {
            if let Some((d, param)) = crate::stylize::shading_boil(part) {
                if amount != d.param(self, param) {
                    self.styles.set_param(d.name, param, amount);
                }
            }
        }
    }
}

/// Convert a `PostProcessDef` (scene TOML) to a `PostProcessConfig` (renderer).
///
/// Every built-in effect key is copied by the code its descriptor makes
/// (#741), so a new key can't be forgotten here.
/// Lives here (not in the player) so every front end that renders a scene —
/// player, CLI render, viewer — applies the authored `[post_process]` block
/// through one function. The style tables are read against `styles`, the
/// registry the scene is drawn with (#742): a table naming a style it
/// doesn't hold is dropped with a warning.
pub fn post_process_config_from_def(
    pp_def: &flint_scene::PostProcessDef,
    styles: &crate::stylize::StyleRegistry,
) -> PostProcessConfig {
    let mut config = PostProcessConfig::default();
    config.copy_params(pp_def);
    // The old `kuwahara_*` (#298) and `contour_*` (#599) keys arrive folded
    // into their styles' tables
    let (styles, warnings) =
        crate::stylize::StyleSettings::from_tables(&pp_def.style_tables(), styles);
    for warning in warnings {
        tracing::warn!("{warning}");
    }
    config.styles = styles;
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #741: every built-in effect key is a field of the scene's block and
    /// of the config, each defaulting to its descriptor's default, and a
    /// scene's value reaches the config by the generated copy.
    #[test]
    fn every_effect_key_is_a_scene_key_and_a_config_field() {
        use flint_schema::post_effects;
        let mut def = flint_scene::PostProcessDef::default();
        let mut config = PostProcessConfig::default();
        for p in post_effects::params() {
            assert_eq!(def.param(p.key), Some(p.default), "{} in the scene", p.key);
            assert_eq!(
                config.param(p.key),
                Some(p.default),
                "{} in the config",
                p.key
            );
            assert!(config.param_mut(p.key).is_some(), "{}", p.key);
            // A value off the default, set by name, comes through the copy
            let end = match p.default.numbers().first() {
                Some(&n) if n == p.max => p.min,
                _ => p.max,
            };
            let changed = match p.default {
                post_effects::PostValue::Bool(b) => toml::Value::Boolean(!b),
                post_effects::PostValue::U32(_) => toml::Value::Integer(end as i64),
                post_effects::PostValue::F32(_) => toml::Value::Float(end as f64),
                post_effects::PostValue::Rgb(_) => {
                    toml::Value::Array(vec![toml::Value::Float(end as f64); 3])
                }
            };
            def.param_mut(p.key).unwrap().set(&changed).unwrap();
        }
        config = post_process_config_from_def(&def, &crate::stylize::StyleRegistry::new());
        for p in post_effects::params() {
            assert_eq!(config.param(p.key), def.param(p.key), "{} copied", p.key);
            assert_ne!(config.param(p.key), Some(p.default), "{} changed", p.key);
        }
        assert!(config.param("styles").is_none() && config.param("boil").is_none());
    }

    /// A registered style's old flat keys (its descriptor's `legacy_keys`,
    /// ADR 0143 decision 4) make the config its table does.
    #[test]
    fn old_flat_keys_make_the_same_config_as_the_table() {
        let styles = crate::style_swatch::registry();
        let old: flint_scene::PostProcessDef =
            toml::from_str("hdr_swatch_enabled = true\nhdr_swatch_radius = 4").unwrap();
        let table: flint_scene::PostProcessDef =
            toml::from_str("[styles.hdr_swatch]\nradius = 4").unwrap();
        let old = post_process_config_from_def(&old, &styles);
        assert!(old.styles.is_enabled("hdr_swatch"));
        assert_eq!(old.styles.param("hdr_swatch", "radius"), Some(4.0));
        assert_eq!(
            old.styles,
            post_process_config_from_def(&table, &styles).styles
        );
    }

    /// Boil is opt-in twice over: a scene asks for it, and has a field.
    #[test]
    fn boil_and_contour_default_off() {
        // The kernel's own styles mark no part of the shading boil: the
        // paint is Kuwahara's and the ink contour's, their packages' (#1955,
        // #1957), whose tests hold them. Alone, both amounts are 0 and a
        // write names no style
        use crate::stylize::{shading_boil, ShadingBoil};
        assert!(shading_boil(ShadingBoil::Paint).is_none());
        assert!(shading_boil(ShadingBoil::Ink).is_none());
        let mut config = PostProcessConfig::default();
        assert_eq!(config.boil_amounts(), (0.0, 0.0));
        config.set_boil_amounts(0.5, 1.0);
        assert!(config.styles.iter().next().is_none(), "no style to write");
        assert_eq!(config.boil, Default::default());
    }

    /// Grade neutrality is a CPU decision (grade_enabled), never float-math
    /// identity: defaults must read as inactive.
    #[test]
    fn grade_defaults_are_inactive() {
        let config = PostProcessConfig::default();
        assert!(!config.grade_active());
        assert_eq!(config.film_grain, 0.0);
        let mut warm = config.clone();
        warm.grade_gain = [1.05, 1.0, 0.95];
        assert!(warm.grade_active());
    }
}
