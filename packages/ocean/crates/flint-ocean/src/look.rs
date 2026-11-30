//! The sea's look (#1741, from flint-render's `ocean_pipeline.rs`): what
//! an `ocean` component says besides its waves, as plain data. Its waves
//! are flint-geometry's [`OceanParams`](flint_geometry::ocean::OceanParams);
//! the render half lays both into the shader's uniforms.

/// The sea's grid resolution (cells per side). 256 → 66k vertices, ~0.5 MB.
pub const OCEAN_GRID_CELLS: u32 = 256;

/// The uniform's `tint_flags`: tint only the surface seen from
/// below (the ceiling over a submerged eye).
pub const TINT_BELOW: u32 = 1;
/// The uniform's `tint_flags`: scale the tint's deep and shallow by
/// the palette's own brightness, so a night sea stays dark.
pub const TINT_KEEP_LIGHT: u32 = 2;

/// A tint the sea's palette moves toward (#746): the `ocean` component's
/// `tint*` fields, which a game drives (a storm greying the sea, a dye
/// spreading in pools, the surface seen from below). It was two looks of
/// one game in the ocean shader; now it is one general recolour with named
/// settings. Applied to the palette before any use, so
/// bands, subsurface, foam and reflections agree, and after a script's
/// palette lands, so it can't race one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OceanTint {
    /// How far the palette moves to the tint's, 0..1. With `pools` above
    /// 0 it is also how much of the sea the pools cover.
    pub amount: f32,
    pub deep: [f32; 3],
    pub shallow: [f32; 3],
    pub sss: [f32; 3],
    /// The foam's, and the shore foam's.
    pub foam: [f32; 3],
    /// What the sky's reflection is multiplied by.
    pub sky: [f32; 3],
    /// The cel bands the tinted water takes (0 = the sea's own).
    pub ramp_steps: f32,
    /// Added to the bands' wobble where tinted.
    pub band_wobble: f32,
    /// World-anchored pools, this many per metre (the fbm's frequency),
    /// spreading to full cover as `amount` rises; 0 tints evenly.
    pub pools: f32,
    /// Scale deep and shallow by the palette's own brightness.
    pub keep_light: bool,
    /// Only the surface seen from below.
    pub below: bool,
}

/// The default sea's palette (bold flat blues per the stylized
/// references): `OceanVisuals`' and so the `ocean` schema's defaults, and
/// the palette a default tint moves toward.
const SEA_DEEP: [f32; 4] = [0.055, 0.22, 0.53, 1.0];
const SEA_SHALLOW: [f32; 4] = [0.16, 0.51, 0.83, 1.0];
const SEA_FOAM: [f32; 4] = [0.96, 0.99, 1.0, 1.0];
const SEA_SSS: [f32; 4] = [0.10, 0.75, 0.75, 1.0];

const fn rgb(c: [f32; 4]) -> [f32; 3] {
    [c[0], c[1], c[2]]
}

impl Default for OceanTint {
    /// Off, and a palette that is the default sea's own: a tint names the
    /// colours it moves toward, so one that names none changes nothing
    /// however far it goes (#1041).
    fn default() -> Self {
        Self {
            amount: 0.0,
            deep: rgb(SEA_DEEP),
            shallow: rgb(SEA_SHALLOW),
            sss: rgb(SEA_SSS),
            foam: rgb(SEA_FOAM),
            sky: [1.0, 1.0, 1.0],
            ramp_steps: 0.0,
            band_wobble: 0.0,
            pools: 0.0,
            keep_light: false,
            below: false,
        }
    }
}

impl OceanTint {
    /// A sea of blood: pools that spread with `amount`, night-dark,
    /// viscous (two wobbling bands). One of the presets `tint_preset` names.
    pub fn blood(amount: f32) -> Self {
        Self {
            amount,
            deep: [0.10, 0.005, 0.01],
            shallow: [0.45, 0.04, 0.05],
            sss: [0.85, 0.05, 0.03],
            foam: [0.95, 0.78, 0.76],
            sky: [1.1, 0.3, 0.32],
            ramp_steps: 2.0,
            band_wobble: 0.15,
            pools: 0.08,
            keep_light: true,
            below: false,
        }
    }

    /// The surface seen from under it: murk blues and flat white foam
    /// panes on the underside only, two bands. One of the presets
    /// `tint_preset` names.
    pub fn underside(amount: f32) -> Self {
        Self {
            amount,
            deep: [0.02, 0.12, 0.26],
            shallow: [0.07, 0.30, 0.46],
            sss: [0.10, 0.45, 0.55],
            foam: [0.94, 0.98, 1.0],
            sky: [1.0, 1.0, 1.0],
            ramp_steps: 2.0,
            band_wobble: 0.0,
            pools: 0.0,
            keep_light: false,
            below: true,
        }
    }

    /// The presets `tint_preset` names, in the schema's order.
    pub const PRESETS: [&'static str; 2] = ["blood", "underside"];

    /// A preset by name at `amount`: `blood` or `underside` (#1035).
    pub fn preset(name: &str, amount: f32) -> Option<Self> {
        match name {
            "blood" => Some(Self::blood(amount)),
            "underside" => Some(Self::underside(amount)),
            _ => None,
        }
    }

    /// The tint from an `ocean` component's `tint*` fields, each falling
    /// back on the preset `tint_preset` names, so a script switches between
    /// two tints with one string (#1035) and a written field still wins
    /// over its preset. With no preset (#1041) a tint names the colours it
    /// moves toward: one it leaves out is the component's own (its
    /// `deep_color`...) and every other setting changes nothing, so `tint`
    /// alone moves the sea toward itself. Read through the typed view (ADR
    /// 0115): a wrong type or an unknown preset reads as the default and is
    /// reported once.
    pub fn from_component(view: &flint_ecs::ComponentView<'_>) -> Self {
        let preset = view
            .opt_choice("tint_preset", &Self::PRESETS)
            .and_then(|name| Self::preset(name, 0.0));
        let d = preset.unwrap_or_default();
        let f = |name: &str, dv: f32| view.f32(name, dv);
        let c = |name: &str, dv: [f32; 3]| {
            let c = view.color(name, [dv[0], dv[1], dv[2], 1.0]);
            [c[0], c[1], c[2]]
        };
        let b = |name: &str, dv: bool| view.bool(name, dv);
        // A preset names its colours; with none, the sea's own stand in
        let own = |sea_field: &str, dv: [f32; 3]| {
            if preset.is_some() {
                dv
            } else {
                c(sea_field, dv)
            }
        };
        Self {
            amount: f("tint", d.amount).clamp(0.0, 1.0),
            deep: c("tint_deep_color", own("deep_color", d.deep)),
            shallow: c("tint_shallow_color", own("shallow_color", d.shallow)),
            sss: c("tint_sss_color", own("sss_color", d.sss)),
            foam: c("tint_foam_color", own("foam_color", d.foam)),
            sky: c("tint_sky", d.sky),
            ramp_steps: f("tint_ramp_steps", d.ramp_steps).clamp(0.0, 8.0),
            band_wobble: f("tint_band_wobble", d.band_wobble).clamp(0.0, 1.0),
            pools: f("tint_pools", d.pools).clamp(0.0, 4.0),
            keep_light: b("tint_keep_light", d.keep_light),
            below: b("tint_below", d.below),
        }
    }

    /// Its share of the shader's uniform: (amount, flags, deep, shallow,
    /// sss, foam, sky).
    pub fn to_gpu(self) -> (f32, u32, [[f32; 4]; 5]) {
        let row = |c: [f32; 3], w: f32| [c[0], c[1], c[2], w];
        let flags = if self.below { TINT_BELOW } else { 0 }
            | if self.keep_light { TINT_KEEP_LIGHT } else { 0 };
        (
            self.amount.clamp(0.0, 1.0),
            flags,
            [
                row(self.deep, self.pools),
                row(self.shallow, self.ramp_steps),
                row(self.sss, self.band_wobble),
                row(self.foam, 0.0),
                row(self.sky, 0.0),
            ],
        )
    }

    /// The tint a deprecated render mode drew over the sea (#746, the
    /// `set_render_mode` shim): blood's pools for mode 2, the underside
    /// for mode 5, at the mode's mix. A host lends the mode it drew to the
    /// frame's features, and the ocean's reads it here (#1741).
    pub fn of_render_mode(mode: u32, mix: f32) -> Option<Self> {
        let mix = mix.clamp(0.0, 1.0);
        match mode {
            2 => Some(Self::blood(mix)),
            5 => Some(Self::underside(mix)),
            _ => None,
        }
    }
}

/// Visual (non-simulation) parameters of the `ocean` component.
/// Its waves are `flint_geometry::ocean::OceanParams`.
#[derive(Debug, Clone, PartialEq)]
pub struct OceanVisuals {
    pub deep_color: [f32; 4],
    pub shallow_color: [f32; 4],
    pub foam_color: [f32; 4],
    pub sss_color: [f32; 4],
    pub grid_scale: f32,
    pub fade_start: f32,
    pub fade_end: f32,
    pub foam_threshold: f32,
    pub foam_noise_scale: f32,
    pub ramp_steps: f32,
    pub specular_strength: f32,
    /// Water cloudiness: 0 = glass-clear, higher = murk sooner (1/m-ish).
    pub turbidity: f32,
    /// Screen-space refraction distortion strength.
    pub refraction_strength: f32,
    /// Per-channel absorption tint (red absorbs first in seawater).
    pub absorption_color: [f32; 3],
    /// Fresnel-weighted analytic sky reflection amount (0 disables).
    pub sky_reflection_strength: f32,
    /// Contact foam overall gain (0 disables).
    pub splash_strength: f32,
    /// Max contact foam band width at full churn (m).
    pub splash_width: f32,
    /// Contact foam lapping/flicker animation rate.
    pub splash_flicker_speed: f32,
    /// World-space frequency of the contact foam scalloped edge.
    pub splash_noise_scale: f32,
    /// Churn floor on calm water (0 = foam vanishes when flat).
    pub splash_baseline: f32,
    /// Impact speed → churn gain (s/m).
    pub splash_response: f32,
    /// Cel ramp edge wobble amplitude (0 = razor band contours).
    pub band_wobble: f32,
    /// Halftone dither width at band edges (0 = hard line).
    pub band_dither: f32,
    /// Halftone dot grid frequency (dots per meter).
    pub band_dither_scale: f32,
    /// Rain impact-ring density (0 = none). A game's weather sets it.
    pub rain_ripple: f32,
    /// Bioluminescent foam glow color (emissive; unlit by design: it IS a
    /// light source).
    pub foam_glow_color: [f32; 4],
    /// Bioluminescent glow strength (0 = off). A game's clock sets it.
    pub foam_glow: f32,
    /// Shoreline foam band: where the opaque scene behind the water lies
    /// within this many metres below the surface (0 = off, the default).
    pub shore_foam_width: f32,
    /// Shoreline foam opacity gain.
    pub shore_foam_strength: f32,
    /// Shoreline foam lapping rate (0 = still).
    pub shore_foam_speed: f32,
    /// Shoreline foam colour (RGBA linear).
    pub shore_foam_color: [f32; 4],
    /// Screen-space shore search (ADR 0091): a solid on screen standing up
    /// to this many metres above the surface is the shore, and the band is
    /// measured across the water to it, so it keeps its width from any
    /// angle. 0 = off: depth along the view ray only (ADR 0088).
    pub shore_foam_reach: f32,
    /// The palette's tint (#746), off at amount 0.
    pub tint: OceanTint,
}

impl Default for OceanVisuals {
    fn default() -> Self {
        Self {
            deep_color: SEA_DEEP,
            shallow_color: SEA_SHALLOW,
            foam_color: SEA_FOAM,
            sss_color: SEA_SSS,
            grid_scale: 60.0,
            fade_start: 90.0,
            fade_end: 170.0,
            foam_threshold: 0.62,
            foam_noise_scale: 0.35,
            ramp_steps: 3.0,
            specular_strength: 1.0,
            turbidity: 0.8,
            refraction_strength: 0.6,
            absorption_color: [0.9, 0.35, 0.22],
            sky_reflection_strength: 0.8,
            splash_strength: 1.0,
            splash_width: 0.35,
            splash_flicker_speed: 1.6,
            splash_noise_scale: 1.8,
            splash_baseline: 0.15,
            splash_response: 1.0,
            band_wobble: 0.20,
            band_dither: 0.0,
            band_dither_scale: 1.5,
            rain_ripple: 0.0,
            // Teal-green sea sparkle (dinoflagellate blue-green).
            foam_glow_color: [0.35, 0.95, 0.75, 1.0],
            foam_glow: 0.0,
            shore_foam_width: 0.0,
            shore_foam_strength: 1.0,
            shore_foam_speed: 1.0,
            shore_foam_color: [0.96, 0.99, 1.0, 1.0],
            shore_foam_reach: 0.0,
            tint: OceanTint::default(),
        }
    }
}

impl OceanVisuals {
    /// Read an `ocean` component's look through the typed view (ADR 0115):
    /// a wrong type reads as the default and is reported once.
    pub fn from_component(view: &flint_ecs::ComponentView<'_>) -> Self {
        let d = Self::default();
        let f = |name: &str, dv: f32| view.f32(name, dv);
        let c = |name: &str, dv: [f32; 4]| view.color(name, dv);
        Self {
            deep_color: c("deep_color", d.deep_color),
            shallow_color: c("shallow_color", d.shallow_color),
            foam_color: c("foam_color", d.foam_color),
            sss_color: c("sss_color", d.sss_color),
            grid_scale: f("grid_scale", d.grid_scale).clamp(10.0, 500.0),
            fade_start: f("fade_start", d.fade_start).max(5.0),
            fade_end: f("fade_end", d.fade_end).max(10.0),
            foam_threshold: f("foam_threshold", d.foam_threshold),
            foam_noise_scale: f("foam_noise_scale", d.foam_noise_scale).max(0.001),
            ramp_steps: f("ramp_steps", d.ramp_steps).clamp(1.0, 8.0),
            specular_strength: f("specular_strength", d.specular_strength).max(0.0),
            turbidity: f("turbidity", d.turbidity).max(0.0),
            refraction_strength: f("refraction_strength", d.refraction_strength).max(0.0),
            absorption_color: view.vec3("absorption_color", d.absorption_color),
            sky_reflection_strength: f("sky_reflection_strength", d.sky_reflection_strength)
                .clamp(0.0, 2.0),
            splash_strength: f("splash_strength", d.splash_strength).clamp(0.0, 4.0),
            splash_width: f("splash_width", d.splash_width).max(0.01),
            splash_flicker_speed: f("splash_flicker_speed", d.splash_flicker_speed).max(0.0),
            splash_noise_scale: f("splash_noise_scale", d.splash_noise_scale).max(0.01),
            splash_baseline: f("splash_baseline", d.splash_baseline).clamp(0.0, 1.0),
            splash_response: f("splash_response", d.splash_response).clamp(0.0, 8.0),
            band_wobble: f("band_wobble", d.band_wobble).clamp(0.0, 1.0),
            band_dither: f("band_dither", d.band_dither).clamp(0.0, 1.0),
            band_dither_scale: f("band_dither_scale", d.band_dither_scale).clamp(0.05, 32.0),
            rain_ripple: f("rain_ripple", d.rain_ripple).clamp(0.0, 1.0),
            foam_glow_color: c("foam_glow_color", d.foam_glow_color),
            foam_glow: f("foam_glow", d.foam_glow).clamp(0.0, 2.0),
            shore_foam_width: f("shore_foam_width", d.shore_foam_width).clamp(0.0, 50.0),
            shore_foam_strength: f("shore_foam_strength", d.shore_foam_strength).clamp(0.0, 2.0),
            shore_foam_speed: f("shore_foam_speed", d.shore_foam_speed).clamp(0.0, 10.0),
            shore_foam_color: c("shore_foam_color", d.shore_foam_color),
            shore_foam_reach: f("shore_foam_reach", d.shore_foam_reach).clamp(0.0, 50.0),
            tint: OceanTint::from_component(view),
        }
    }

    /// The world-space snap quantum for grid_offset: one inner grid cell.
    /// Snapping the offset to cell multiples keeps wave sampling positions
    /// world-anchored (no "swimming" as the camera moves).
    pub fn snap_quantum(&self) -> f32 {
        // Inner cell size ≈ grid_scale * (2 / cells) / 1.02 at the center.
        self.grid_scale * 2.0 / OCEAN_GRID_CELLS as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #746: the component's `tint*` fields, and off with no `tint`. #1041:
    /// a colour the tint leaves out is the sea's own, so a tint that names
    /// none moves the sea toward itself.
    #[test]
    fn the_tint_reads_from_the_component() {
        let reports = flint_ecs::ReadReports::new();
        let view = |v| flint_ecs::ComponentView::of("sea", "ocean", Some(v), &reports);
        let none: toml::Value = toml::from_str("deep_color = [0.1, 0.2, 0.3, 1.0]").unwrap();
        let t = OceanTint::from_component(&view(&none));
        assert_eq!(t.amount, 0.0);
        assert_eq!(t.deep, [0.1, 0.2, 0.3], "the sea's own deep colour");
        assert_eq!(t.to_gpu().0, 0.0, "off with no tint");

        // `tint` alone: the sea's own palette, flat, no pools, the sky left
        let alone: toml::Value = toml::from_str("tint = 0.5").unwrap();
        let t = OceanTint::from_component(&view(&alone));
        let sea = OceanVisuals::default();
        assert_eq!(t.amount, 0.5);
        assert_eq!(t.deep, sea.deep_color[..3]);
        assert_eq!(t.shallow, sea.shallow_color[..3]);
        assert_eq!(t.sss, sea.sss_color[..3]);
        assert_eq!(t.foam, sea.foam_color[..3]);
        assert_eq!(t.sky, [1.0; 3]);
        assert_eq!((t.ramp_steps, t.band_wobble, t.pools), (0.0, 0.0, 0.0));
        assert!(!t.keep_light && !t.below);

        let some: toml::Value = toml::from_str(
            "tint = 0.6\ntint_deep_color = [0.0, 0.1, 0.0, 1.0]\ntint_ramp_steps = 2.0\n\
             tint_keep_light = true\ntint_below = true",
        )
        .unwrap();
        let t = OceanTint::from_component(&view(&some));
        assert_eq!(t.amount, 0.6);
        assert_eq!(t.deep, [0.0, 0.1, 0.0]);
        assert_eq!(t.pools, 0.0);
        assert!(t.below && t.keep_light);
        let (amount, flags, rows) = t.to_gpu();
        assert_eq!((amount, flags), (0.6, TINT_BELOW | TINT_KEEP_LIGHT));
        assert_eq!(rows[0], [0.0, 0.1, 0.0, 0.0]);
        assert_eq!(rows[1][3], 2.0, "the bands ride the shallow row");
        assert!(reports.is_empty());

        // #802: a wrong type is the default, and said once
        let wrong: toml::Value = toml::from_str("tint = \"red\"\ntint_below = 1").unwrap();
        for _ in 0..3 {
            let t = OceanTint::from_component(&view(&wrong));
            assert_eq!(t, OceanTint::default());
        }
        let fields: Vec<_> = reports
            .snapshot()
            .into_iter()
            .map(|d| d.field.unwrap())
            .collect();
        assert_eq!(fields, ["tint", "tint_below"]);
    }

    /// #1035: `tint_preset` picks the fields' fallbacks, and a written
    /// field still wins. #1041: an unknown preset is no preset (the sea's
    /// own palette, every setting neutral), said once.
    #[test]
    fn the_tint_preset_is_what_unwritten_fields_read() {
        let reports = flint_ecs::ReadReports::new();
        let view = |v| flint_ecs::ComponentView::of("sea", "ocean", Some(v), &reports);
        let under: toml::Value = toml::from_str("tint_preset = \"underside\"\ntint = 0.8").unwrap();
        assert_eq!(
            OceanTint::from_component(&view(&under)),
            OceanTint::underside(0.8)
        );
        let blood: toml::Value = toml::from_str("tint_preset = \"blood\"\ntint = 0.3").unwrap();
        assert_eq!(
            OceanTint::from_component(&view(&blood)),
            OceanTint::blood(0.3)
        );
        let mixed: toml::Value =
            toml::from_str("tint_preset = \"underside\"\ntint = 1.0\ntint_pools = 0.5").unwrap();
        let t = OceanTint::from_component(&view(&mixed));
        assert_eq!(t.pools, 0.5, "a written field wins");
        assert_eq!(t.deep, OceanTint::underside(1.0).deep);
        assert!(t.below);
        assert!(reports.is_empty());
        for name in OceanTint::PRESETS {
            assert!(OceanTint::preset(name, 1.0).is_some(), "{name}");
        }

        let wrong: toml::Value = toml::from_str("tint_preset = \"bloood\"").unwrap();
        assert_eq!(
            OceanTint::from_component(&view(&wrong)),
            OceanTint::default()
        );
        let said = reports.snapshot();
        assert_eq!(said.len(), 1);
        assert_eq!(said[0].field.as_deref(), Some("tint_preset"));
    }

    /// #1035: the loader writes a schema default into the component, so a
    /// `tint_*` field with one would beat the preset (and since #1041 so
    /// would a `tint_preset` default: an unwritten preset is none). Through the engine's
    /// own schemas, a loaded `tint_preset = "underside"` is the underside,
    /// and a script's one `set_field` of it switches a loaded sea over.
    #[test]
    #[allow(clippy::disallowed_methods)] // reads the engine's schema files from the checkout
    fn a_loaded_sea_takes_its_preset() {
        // The engine's schemas under the package's own (#1741)
        let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let registry = flint_schema::SchemaRegistry::load_from_directories(&[
            here.join("../../../../schemas"),
            here.join("../../schemas"),
        ])
        .unwrap();
        let scene = |ocean: &str| {
            format!("[scene]\nname = \"t\"\n\n[entities.sea.ocean]\nseed = 7\n{ocean}\n")
        };
        let tint_of = |world: &flint_ecs::FlintWorld| {
            let id = world.get_id("sea").unwrap();
            OceanTint::from_component(&world.view(id, "ocean"))
        };

        let (world, _) = flint_scene::load_scene_string(
            &scene("tint_preset = \"underside\"\ntint = 0.6"),
            &registry,
        )
        .unwrap();
        assert_eq!(tint_of(&world), OceanTint::underside(0.6));

        // #1041: no preset written is none, so `tint` alone is the sea's own
        let (world, _) = flint_scene::load_scene_string(&scene("tint = 0.5"), &registry).unwrap();
        let t = tint_of(&world);
        assert_eq!(
            t,
            OceanTint {
                amount: 0.5,
                ..OceanTint::default()
            },
            "no red"
        );

        let (mut world, _) = flint_scene::load_scene_string(&scene(""), &registry).unwrap();
        assert_eq!(tint_of(&world), OceanTint::default(), "off, the sea's own");
        let id = world.get_id("sea").unwrap();
        {
            let mut components = world.get_components_mut(id).unwrap();
            components.set_field("ocean", "tint_preset", toml::Value::from("underside"));
            components.set_field("ocean", "tint", toml::Value::from(1.0));
        }
        assert_eq!(tint_of(&world), OceanTint::underside(1.0));
        assert!(world.read_reports().is_empty());
    }

    #[test]
    fn a_render_mode_tints_the_sea_as_the_shim_did() {
        assert_eq!(
            OceanTint::of_render_mode(2, 0.4),
            Some(OceanTint::blood(0.4))
        );
        assert_eq!(
            OceanTint::of_render_mode(5, 1.0),
            Some(OceanTint::underside(1.0))
        );
        assert_eq!(
            OceanTint::of_render_mode(5, 3.0),
            Some(OceanTint::underside(1.0))
        );
        assert_eq!(OceanTint::of_render_mode(1, 1.0), None);
    }
}
