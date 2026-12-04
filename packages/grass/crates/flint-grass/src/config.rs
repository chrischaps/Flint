//! Grass configuration — parsed from `[grass]` TOML section.
//!
//! The grass package's settings (#1863; flint-geometry's from #1615 until
//! then): plain data, in this crate with no feature on, so a reader links
//! no renderer. A `grass_ground`'s `grass.*` fields, and with the terrain
//! (the package's `[with.terrain]` part) a terrain's `grass.*` fields and
//! its recipe's `[grass]`, which the terrain carries unread.
//!
//! **Every key is one line of `grass_keys!`** at the foot of this file
//! (#1788): its field, default, the range its panel row drags over, its
//! label and what it means. [`GRASS_KEYS`] is that list as data, which the
//! readers ([`GrassConfig::over`], a `.terrain.toml`'s `[grass]`), the
//! terrain package's live keys, the F4 panel and the schemas' tests all
//! walk. A new key is its line there, its uniform and its WGSL.
//!
//! **What the grass is** (#1788): an instance is a *tuft*, `blades` slim
//! curved blades fanned from one root. `density` is tufts a square metre.
//! Past `lod_distance` tufts thin out while the ones left widen, so the
//! cover holds as the triangles fall, and from `fade_start` to
//! `max_distance` they sink into the ground. `preset` names a bundle of
//! keys, from a natural meadow to a toon field ([`GrassPreset`]).

use flint_core::toml_util::{toml_f32, toml_vec3};
use flint_ecs::ComponentView;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DensitySource {
    #[default]
    Splat,
    Map,
}

impl DensitySource {
    pub const NAMES: &'static [&'static str] = &["splat", "map"];

    pub fn name(self) -> &'static str {
        match self {
            Self::Splat => "splat",
            Self::Map => "map",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "splat" => Some(Self::Splat),
            "map" => Some(Self::Map),
            _ => None,
        }
    }
}

/// The most blades a tuft can hold: the blade mesh has this many.
pub const MAX_BLADES: u32 = 8;

/// A bundle of grass keys by name (`grass.preset`), from natural to
/// stylized. A preset is laid first and every key written beside it wins,
/// so it is a starting point, never a lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GrassPreset {
    /// The defaults: a soft natural meadow, knee-high, lightly curved.
    #[default]
    Meadow,
    /// Short, dense and even, with little wind in it.
    Lawn,
    /// Tall, bent over, patchy and half dry: an unmown field.
    Wild,
    /// Separate tight tufts of pointed blades, softly shaded.
    Tufts,
    /// Broad blunt blades in flat bands of colour, shaded as one surface.
    Toon,
}

impl GrassPreset {
    pub const ALL: &'static [GrassPreset] = &[
        Self::Meadow,
        Self::Lawn,
        Self::Wild,
        Self::Tufts,
        Self::Toon,
    ];
    pub const NAMES: &'static [&'static str] = &["meadow", "lawn", "wild", "tufts", "toon"];

    pub fn name(self) -> &'static str {
        match self {
            Self::Meadow => "meadow",
            Self::Lawn => "lawn",
            Self::Wild => "wild",
            Self::Tufts => "tufts",
            Self::Toon => "toon",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|p| p.name() == name)
    }

    /// The keys this preset sets over the defaults. `meadow` sets none: it
    /// is the defaults, so naming it over a recipe's wild grass gives a
    /// meadow ([`GrassConfig::lay_preset`] puts every look key back first).
    pub fn keys(self) -> &'static [(&'static str, GrassValue)] {
        use GrassValue::{F32, U32};
        match self {
            Self::Meadow => &[],
            Self::Lawn => &[
                ("density", F32(60.0)),
                ("blades", U32(4)),
                ("spread", F32(1.0)),
                ("blade_width", F32(0.022)),
                ("blade_height", F32(0.11)),
                ("height_variation", F32(0.2)),
                ("blade_taper", F32(0.35)),
                ("blade_curve", F32(0.3)),
                ("blade_lean", F32(0.3)),
                ("patchiness", F32(0.3)),
                ("dry_amount", F32(0.05)),
                ("wind_strength", F32(0.02)),
                ("lod_distance", F32(8.0)),
                ("shadow_distance", F32(0.0)),
            ],
            Self::Wild => &[
                ("blades", U32(6)),
                ("spread", F32(0.7)),
                ("blade_width", F32(0.035)),
                ("blade_height", F32(0.8)),
                ("height_variation", F32(0.55)),
                ("blade_taper", F32(0.55)),
                ("blade_curve", F32(0.9)),
                ("blade_lean", F32(0.55)),
                ("patchiness", F32(0.9)),
                ("dry_amount", F32(0.5)),
                ("wind_strength", F32(0.3)),
                ("gloss", F32(0.35)),
            ],
            Self::Tufts => &[
                ("blades", U32(7)),
                ("spread", F32(0.12)),
                ("blade_width", F32(0.07)),
                ("blade_height", F32(0.45)),
                ("blade_taper", F32(0.85)),
                ("blade_curve", F32(0.35)),
                ("blade_lean", F32(0.75)),
                ("soft_shading", F32(0.85)),
                ("gloss", F32(0.0)),
                ("translucency", F32(0.3)),
                ("root_shade", F32(0.65)),
            ],
            Self::Toon => &[
                ("blades", U32(3)),
                ("spread", F32(0.55)),
                ("blade_width", F32(0.13)),
                ("blade_height", F32(0.42)),
                ("height_variation", F32(0.2)),
                ("blade_taper", F32(0.08)),
                ("blade_curve", F32(0.45)),
                ("blade_lean", F32(0.4)),
                ("soft_shading", F32(1.0)),
                ("color_bands", U32(3)),
                ("gloss", F32(0.0)),
                ("translucency", F32(0.0)),
                ("root_shade", F32(0.35)),
                ("patchiness", F32(1.0)),
                ("dry_amount", F32(0.25)),
            ],
        }
    }
}

/// What one grass key holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrassKind {
    F32,
    U32,
    Bool,
    /// A direction: three numbers
    Vec3,
    /// A linear RGB colour
    Rgb,
}

/// One grass key's value, out of or into a [`GrassConfig`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GrassValue {
    F32(f32),
    U32(u32),
    Bool(bool),
    Vec3([f32; 3]),
}

impl GrassValue {
    /// As a scene writes it.
    pub fn to_toml(self) -> toml::Value {
        // Through the shortest decimal that reads back the same f32, so
        // 0.08 is written 0.08 and not 0.07999999821186066
        let float = |v: f32| toml::Value::Float(v.to_string().parse::<f64>().unwrap_or(v as f64));
        match self {
            Self::F32(v) => float(v),
            Self::U32(v) => toml::Value::Integer(i64::from(v)),
            Self::Bool(v) => toml::Value::Boolean(v),
            Self::Vec3(v) => toml::Value::Array(v.iter().map(|c| float(*c)).collect()),
        }
    }

    /// A written value as a key of `kind` holds it, or what the key wanted.
    pub fn from_toml(kind: GrassKind, value: &toml::Value) -> Result<Self, &'static str> {
        match kind {
            GrassKind::F32 => toml_f32(value).map(Self::F32).ok_or("a number"),
            GrassKind::U32 => toml_f32(value)
                .filter(|f| f.fract() == 0.0 && *f >= 0.0)
                .map(|f| Self::U32(f as u32))
                .ok_or("a whole number, 0 or more"),
            GrassKind::Bool => value.as_bool().map(Self::Bool).ok_or("true or false"),
            GrassKind::Vec3 | GrassKind::Rgb => toml_vec3(value).map(Self::Vec3).ok_or("3 numbers"),
        }
    }
}

/// One `grass.<name>` key: what it is, the range its panel row drags over
/// (a scene may write past it), and how to read and write it on a config.
pub struct GrassKey {
    /// The key after `grass.`
    pub name: &'static str,
    pub kind: GrassKind,
    pub min: f32,
    pub max: f32,
    /// The panel section it sits in.
    pub group: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub get: fn(&GrassConfig) -> GrassValue,
    pub set: fn(&mut GrassConfig, GrassValue),
}

impl GrassKey {
    /// The key as a component writes it: `grass.<name>`.
    pub fn field(&self) -> String {
        format!("grass.{}", self.name)
    }

    /// The key called `name` (the part after `grass.`).
    pub fn named(name: &str) -> Option<&'static GrassKey> {
        GRASS_KEYS.iter().find(|k| k.name == name)
    }
}

impl std::fmt::Debug for GrassKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "grass.{}", self.name)
    }
}

macro_rules! grass_keys {
    (@ty F32) => { f32 };
    (@ty U32) => { u32 };
    (@ty Bool) => { bool };
    (@ty Vec3) => { [f32; 3] };
    (@ty Rgb) => { [f32; 3] };
    (@get F32, $v:expr) => { GrassValue::F32($v) };
    (@get U32, $v:expr) => { GrassValue::U32($v) };
    (@get Bool, $v:expr) => { GrassValue::Bool($v) };
    (@get Vec3, $v:expr) => { GrassValue::Vec3($v) };
    (@get Rgb, $v:expr) => { GrassValue::Vec3($v) };
    (@set F32, $slot:expr, $v:expr) => { if let GrassValue::F32(v) = $v { $slot = v; } };
    (@set U32, $slot:expr, $v:expr) => { if let GrassValue::U32(v) = $v { $slot = v; } };
    (@set Bool, $slot:expr, $v:expr) => { if let GrassValue::Bool(v) = $v { $slot = v; } };
    (@set Vec3, $slot:expr, $v:expr) => { if let GrassValue::Vec3(v) = $v { $slot = v; } };
    (@set Rgb, $slot:expr, $v:expr) => { if let GrassValue::Vec3(v) = $v { $slot = v; } };
    ($(
        $group:literal {
            $( $name:ident : $kind:ident = $default:expr, [$min:expr, $max:expr], $label:literal, $help:literal; )*
        }
    )*) => {
        /// A grass field's settings: `enabled`, the `preset` it started
        /// from, where its density is read, and every key of
        /// [`GRASS_KEYS`] (the list at the foot of this file says what
        /// each means).
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(try_from = "toml::Table", into = "toml::Table")]
        pub struct GrassConfig {
            pub enabled: bool,
            pub preset: GrassPreset,
            pub density_source: DensitySource,
            $($( #[doc = $help] pub $name: grass_keys!(@ty $kind), )*)*
        }

        impl Default for GrassConfig {
            fn default() -> Self {
                Self {
                    enabled: false,
                    preset: GrassPreset::default(),
                    density_source: DensitySource::default(),
                    $($( $name: $default, )*)*
                }
            }
        }

        /// Every `grass.*` key but `enabled`, `preset` and
        /// `density_source`, in the panel's order.
        pub const GRASS_KEYS: &[GrassKey] = &[
            $($( GrassKey {
                name: stringify!($name),
                kind: GrassKind::$kind,
                min: $min,
                max: $max,
                group: $group,
                label: $label,
                help: $help,
                get: |c| grass_keys!(@get $kind, c.$name),
                set: |c, v| grass_keys!(@set $kind, c.$name, v),
            }, )*)*
        ];
    };
}

/// The three keys the list doesn't hold, as a component writes them.
pub const ENABLED_FIELD: &str = "grass.enabled";
pub const PRESET_FIELD: &str = "grass.preset";
pub const DENSITY_SOURCE_FIELD: &str = "grass.density_source";

impl GrassConfig {
    /// Every key a component can write: `grass.enabled`, `grass.preset`,
    /// `grass.density_source` and each of [`GRASS_KEYS`].
    pub fn fields() -> Vec<String> {
        [ENABLED_FIELD, PRESET_FIELD, DENSITY_SOURCE_FIELD]
            .into_iter()
            .map(str::to_string)
            .chain(GRASS_KEYS.iter().map(GrassKey::field))
            .collect()
    }

    /// The defaults with `preset` laid over them.
    pub fn of_preset(preset: GrassPreset) -> Self {
        let mut config = Self::default();
        config.lay_preset(preset);
        config
    }

    /// Lay `preset` over this config: every look key goes back to its
    /// default and then takes the preset's, so one preset never shows
    /// through another. Where the grass grows (the density's source, layer
    /// and threshold), its reach, colours, wind direction, what bends it
    /// and its wooze stay.
    pub fn lay_preset(&mut self, preset: GrassPreset) {
        let fresh = Self::default();
        for key in GRASS_KEYS {
            if PRESET_KEEPS.contains(&key.name) {
                continue;
            }
            (key.set)(self, (key.get)(&fresh));
        }
        for (name, value) in preset.keys() {
            let key = GrassKey::named(name).expect("a preset names a grass key");
            (key.set)(self, *value);
        }
        self.preset = preset;
    }

    /// What woozy grass's clock combs the tips with, `(amplitude, wavelength)`
    /// as authored, when the grass is on and asks for the field (#252). `None`
    /// keeps the wall clock. `flint_wooze::shallow::GrassWooze` takes this.
    pub fn wooze_comb(&self) -> Option<(f32, f32)> {
        (self.enabled && self.wooze).then_some((self.wooze_amplitude, self.wooze_wavelength))
    }

    pub fn max_instances(&self, terrain_width: f32, terrain_depth: f32) -> u32 {
        let area = terrain_width * terrain_depth;
        (self.density * area * 0.5).ceil() as u32
    }

    /// The share of tufts kept at `distance` from the camera (#1788): all
    /// of them out to `lod_distance`, then fewer by the distance, each one
    /// left drawn wider. The compute shader's `lod_keep` is this.
    pub fn lod_keep(&self, distance: f32) -> f32 {
        if self.lod_distance <= 0.0 || distance <= self.lod_distance {
            return 1.0;
        }
        (self.lod_distance / distance).powf(LOD_FALLOFF)
    }

    /// How many instances the grass buffer holds for ground this size.
    ///
    /// Tufts grow only within `max_distance` of the camera, so a big
    /// ground needs no more than that disc holds, thinned as
    /// [`lod_keep`](Self::lod_keep) thins it, with a margin for the jitter.
    /// A small one needs no more than [`max_instances`](Self::max_instances).
    pub fn instance_capacity(&self, width: f32, depth: f32) -> u32 {
        let pi = std::f32::consts::PI;
        let reach = self.max_distance.max(0.0);
        let area = if self.lod_distance <= 0.0 || self.lod_distance >= reach {
            pi * reach * reach
        } else {
            // Whole out to `near`, then the integral of keep(r) 2 pi r dr
            let near = self.lod_distance;
            let p = 2.0 - LOD_FALLOFF;
            pi * near * near
                + 2.0 * pi * near.powf(LOD_FALLOFF) * (reach.powf(p) - near.powf(p)) / p
        };
        let disc = (self.density * area * 1.1).ceil() as u32;
        self.max_instances(width, depth).min(disc).max(1)
    }

    /// Read the `grass.*` fields of a `terrain` or `grass_ground` component,
    /// through the typed view (ADR 0115): a wrong type reads as the default
    /// and is reported once. `enabled_default` is what a missing
    /// `grass.enabled` means.
    pub fn from_component(view: &ComponentView<'_>, enabled_default: bool) -> Self {
        let base = Self {
            enabled: enabled_default,
            ..Self::default()
        };
        Self::over(view, &base)
    }

    /// The component's `grass.*` keys over `base` (#1697: a terrain's
    /// recipe's `[grass]`): `grass.preset`, when written, is laid over
    /// `base` first; then each key written wins, each left out is what
    /// that left, and `grass.enabled` left out is `base.enabled`. Grass
    /// that isn't enabled is the defaults, as
    /// [`from_component`](Self::from_component)'s.
    pub fn over(view: &ComponentView<'_>, base: &Self) -> Self {
        if !view.bool(ENABLED_FIELD, base.enabled) {
            return Self::default();
        }
        let mut gc = base.clone();
        gc.enabled = true;
        if let Some(preset) = view
            .opt_choice(PRESET_FIELD, GrassPreset::NAMES)
            .and_then(GrassPreset::from_name)
        {
            gc.lay_preset(preset);
        }
        if let Some(source) = view
            .opt_choice(DENSITY_SOURCE_FIELD, DensitySource::NAMES)
            .and_then(DensitySource::from_name)
        {
            gc.density_source = source;
        }
        for key in GRASS_KEYS {
            let field = key.field();
            let read = match (key.get)(&gc) {
                GrassValue::F32(v) => GrassValue::F32(view.f32(&field, v)),
                GrassValue::U32(v) => GrassValue::U32(view.i64(&field, i64::from(v)).max(0) as u32),
                GrassValue::Bool(v) => GrassValue::Bool(view.bool(&field, v)),
                GrassValue::Vec3(v) => GrassValue::Vec3(view.vec3(&field, v)),
            };
            (key.set)(&mut gc, read);
        }
        gc.settle();
        gc
    }

    /// Hold the keys a shader would misread to what it can draw: a tuft
    /// has 1 to [`MAX_BLADES`] blades, and no size is negative or nothing.
    pub fn settle(&mut self) {
        self.blades = self.blades.clamp(1, MAX_BLADES);
        self.wooze_amplitude = self.wooze_amplitude.max(0.0);
        self.spread = self.spread.max(0.0);
        self.patch_size = self.patch_size.max(0.05);
        self.gust_size = self.gust_size.max(0.05);
    }
}

/// How fast tufts thin past `lod_distance`: the share kept is
/// `(lod_distance / distance) ^ LOD_FALLOFF`. The compute shader is handed
/// the same number. At 1 the share falls as one over the distance, and
/// since each tuft left is drawn wider by one over the share, a blade
/// past `lod_distance` keeps the width on screen it had there: it never
/// shrinks under a pixel into noise, and never swells into a paddle.
pub const LOD_FALLOFF: f32 = 1.0;

/// The keys a preset leaves alone: where and how far the grass grows, its
/// colours (a scene's palette), the wind's direction, what bends it and
/// the wooze. Everything else is the look a preset names.
const PRESET_KEEPS: &[&str] = &[
    "max_distance",
    "fade_start",
    "density_layer",
    "density_threshold",
    "color_base",
    "color_tip",
    "color_dry",
    "wind_direction",
    "bend_radius",
    "bend_strength",
    "wooze",
    "wooze_amplitude",
    "wooze_wavelength",
];

/// A `[grass]` table (a `.terrain.toml`'s) as a config: `preset` first,
/// then each key written over it. A key it doesn't know is left alone, as
/// before; one of the wrong type is an error naming it.
impl TryFrom<toml::Table> for GrassConfig {
    type Error = String;

    fn try_from(table: toml::Table) -> Result<Self, String> {
        let mut gc = Self::default();
        if let Some(value) = table.get("enabled") {
            gc.enabled = value
                .as_bool()
                .ok_or_else(|| format!("grass.enabled: expected true or false, got {value}"))?;
        }
        if let Some(value) = table.get("preset") {
            let preset = value
                .as_str()
                .and_then(GrassPreset::from_name)
                .ok_or_else(|| {
                    format!(
                        "grass.preset: expected one of {}, got {value}",
                        GrassPreset::NAMES.join(", ")
                    )
                })?;
            gc.lay_preset(preset);
        }
        if let Some(value) = table.get("density_source") {
            gc.density_source = value
                .as_str()
                .and_then(DensitySource::from_name)
                .ok_or_else(|| {
                    format!("grass.density_source: expected splat or map, got {value}")
                })?;
        }
        for key in GRASS_KEYS {
            if let Some(value) = table.get(key.name) {
                let read = GrassValue::from_toml(key.kind, value).map_err(|wanted| {
                    format!("grass.{}: expected {wanted}, got {value}", key.name)
                })?;
                (key.set)(&mut gc, read);
            }
        }
        gc.settle();
        Ok(gc)
    }
}

impl From<GrassConfig> for toml::Table {
    fn from(gc: GrassConfig) -> Self {
        let mut table = toml::Table::new();
        table.insert("enabled".into(), toml::Value::Boolean(gc.enabled));
        table.insert(
            "preset".into(),
            toml::Value::String(gc.preset.name().into()),
        );
        table.insert(
            "density_source".into(),
            toml::Value::String(gc.density_source.name().into()),
        );
        for key in GRASS_KEYS {
            table.insert(key.name.into(), (key.get)(&gc).to_toml());
        }
        table
    }
}

grass_keys! {
    "Distribution" {
        density: F32 = 16.0, [0.1, 80.0], "Density",
            "Tufts per square meter";
        max_distance: F32 = 80.0, [10.0, 500.0], "Max Distance",
            "Meters from the camera where the grass ends";
        fade_start: F32 = 60.0, [5.0, 500.0], "Fade Start",
            "Meters from the camera where tufts start sinking into the ground, gone by max_distance";
        lod_distance: F32 = 10.0, [0.0, 200.0], "LOD Distance",
            "Meters from the camera where tufts start thinning out, the ones left drawn wider so the cover holds; 0 never thins";
        density_layer: U32 = 0, [0.0, 3.0], "Density Layer",
            "Which splat layer drives grass density, 0=R";
        density_threshold: F32 = 0.1, [0.0, 1.0], "Density Threshold",
            "Min splat weight to spawn grass 0..1";
    }
    "Tuft" {
        blades: U32 = 4, [1.0, 8.0], "Blades",
            "Blades in a tuft, 1 to 8";
        spread: F32 = 0.85, [0.0, 1.5], "Spread",
            "How far a tuft's blades stand from its root, as a share of the room between tufts: 0 a tight tuft, 1 an even field";
        blade_width: F32 = 0.03, [0.005, 0.3], "Blade Width",
            "A blade's width at its widest, in meters";
        blade_height: F32 = 0.4, [0.02, 2.0], "Blade Height",
            "Base blade height in meters";
        height_variation: F32 = 0.35, [0.0, 1.0], "Height Variation",
            "Random height scale variation 0..1";
        blade_taper: F32 = 0.35, [0.0, 1.0], "Taper",
            "Where a blade narrows: 0 parallel sides and a blunt round tip, 1 a straight taper from root to point";
        blade_curve: F32 = 0.6, [0.0, 1.0], "Curve",
            "How a blade leans: 0 straight as a spike, 1 upright at the root and curling over at the tip";
        blade_lean: F32 = 0.4, [0.0, 1.5], "Lean",
            "How far blades lean out from their tuft, 0 bolt upright";
    }
    "Colors" {
        color_base: Rgb = [0.05, 0.16, 0.03], [0.0, 1.0], "Base Color",
            "Dark base color (RGB linear)";
        color_tip: Rgb = [0.17, 0.4, 0.08], [0.0, 1.0], "Tip Color",
            "Bright tip color (RGB linear)";
        color_dry: Rgb = [0.4, 0.34, 0.13], [0.0, 1.0], "Dry Color",
            "Dry/dead tint (RGB linear)";
        dry_amount: F32 = 0.15, [0.0, 1.0], "Dry Amount",
            "Dry grass mix amount 0..1";
        patch_size: F32 = 3.0, [0.2, 30.0], "Patch Size",
            "Meters across a patch of taller or drier grass";
        tone_variation: F32 = 0.35, [0.0, 1.0], "Tone Variation",
            "How much tufts differ in brightness, 0 all one green";
        patchiness: F32 = 0.6, [0.0, 1.0], "Patchiness",
            "How much height, dryness and tone gather in patches rather than varying tuft by tuft, 0..1";
        color_bands: U32 = 0, [0.0, 8.0], "Color Bands",
            "Flat steps of colour and light, for a toon look; 0 shades smoothly";
    }
    "Shading" {
        soft_shading: F32 = 0.5, [0.0, 1.0], "Soft Shading",
            "0 each blade catches the light on its own face, 1 the field is lit as one smooth surface";
        root_shade: F32 = 0.5, [0.0, 1.0], "Root Shade",
            "How dark the grass is down among its roots, 0..1";
        translucency: F32 = 0.5, [0.0, 1.0], "Translucency",
            "Light glowing through blades with the sun behind them, 0..1";
        gloss: F32 = 0.2, [0.0, 1.0], "Gloss",
            "Sheen where blades catch the sun, 0 matt";
        shadow_distance: F32 = 25.0, [0.0, 200.0], "Shadow Distance",
            "Meters from the camera within which blades cast shadows; 0 casts none";
    }
    "Wind" {
        wind_direction: Vec3 = [1.0, 0.0, 0.3], [-1.0, 1.0], "Wind Direction",
            "Wind direction (XZ plane)";
        wind_speed: F32 = 1.0, [0.0, 10.0], "Wind Speed",
            "How fast gusts cross the field and blades flutter";
        wind_strength: F32 = 0.15, [0.0, 1.0], "Wind Strength",
            "Max sway displacement in meters";
        gust_size: F32 = 7.0, [0.5, 60.0], "Gust Size",
            "Meters from one gust to the next";
    }
    "Bend" {
        bend_radius: F32 = 2.0, [0.1, 20.0], "Bend Radius",
            "Entity bend influence radius in meters";
        bend_strength: F32 = 0.8, [0.0, 5.0], "Bend Strength",
            "Entity bend amount 0..1";
    }
    "Wooze" {
        wooze: Bool = false, [0.0, 1.0], "Sway on the wooze field",
            "Sway on the scene's [wooze] field: hold and glide with the trees, and comb the tips with the field's noise each beat (#252)";
        wooze_amplitude: F32 = 0.12, [0.0, 0.6], "Amplitude",
            "Meters the tips lean at full swing on a woozy field, times the field's amplitude; 0 keeps only the clock";
        wooze_wavelength: F32 = 2.5, [0.5, 20.0], "Wavelength",
            "Meters from one combed patch of grass to the next";
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use flint_core::components as comp;
    use flint_ecs::FlintWorld;

    fn world_with(component: &str, text: &str) -> (FlintWorld, flint_core::EntityId) {
        let mut world = FlintWorld::new();
        let id = world.spawn("hills").unwrap();
        let data: toml::Value = toml::from_str(text).unwrap();
        world.set_component(id, component, data).unwrap();
        (world, id)
    }

    #[test]
    fn only_grass_that_is_on_and_asks_has_a_wooze_comb() {
        let asks = GrassConfig {
            enabled: true,
            wooze: true,
            wooze_amplitude: 0.2,
            wooze_wavelength: 3.0,
            ..Default::default()
        };
        assert_eq!(asks.wooze_comb(), Some((0.2, 3.0)));
        let off = GrassConfig {
            enabled: false,
            ..asks.clone()
        };
        assert_eq!(off.wooze_comb(), None);
        let plain = GrassConfig {
            wooze: false,
            ..asks
        };
        assert_eq!(plain.wooze_comb(), None);
    }

    #[test]
    fn a_grass_ground_is_on_unless_it_says_otherwise() {
        let (world, id) = world_with(comp::GRASS_GROUND, "\"grass.density\" = 3");
        let grass = GrassConfig::from_component(&world.view(id, comp::GRASS_GROUND), true);
        assert!(grass.enabled);
        assert_eq!(grass.density, 3.0, "an integer is a number");
        assert!(world.read_reports().is_empty());
    }

    #[test]
    fn default_config_has_grass_disabled() {
        let cfg = GrassConfig::default();
        assert!(!cfg.enabled);
        assert_eq!(cfg.density, 16.0);
        assert_eq!(cfg.density_source, DensitySource::Splat);
        assert_eq!(cfg.preset, GrassPreset::Meadow);
    }

    #[test]
    fn capacity_is_the_smaller_of_ground_and_thinned_view_disc() {
        let cfg = GrassConfig::default(); // density 16, max_distance 80, lod 10
                                          // A small ground: half its area, as before
        assert_eq!(
            cfg.instance_capacity(64.0, 64.0),
            cfg.max_instances(64.0, 64.0)
        );
        // A ground kilometres wide: only the disc round the camera, and
        // of that only what the thinning keeps
        let whole = (16.0 * std::f32::consts::PI * 80.0 * 80.0 * 1.1).ceil() as u32;
        let thinned = cfg.instance_capacity(6000.0, 6000.0);
        assert!(thinned < whole / 3, "{thinned} of {whole}");
        // ...which a sum of rings agrees with
        let mut rings = 0.0f64;
        let step = 0.01f32;
        let mut r = 0.0f32;
        while r < 80.0 {
            let mid = r + step * 0.5;
            rings += f64::from(cfg.lod_keep(mid) * 2.0 * std::f32::consts::PI * mid * step);
            r += step;
        }
        let summed = (16.0 * rings * 1.1) as f32;
        assert!(
            (thinned as f32 - summed).abs() < summed * 0.01,
            "{thinned} against {summed}"
        );
        // Never thinning is the whole disc
        let never = GrassConfig {
            lod_distance: 0.0,
            ..cfg
        };
        assert_eq!(never.instance_capacity(6000.0, 6000.0), whole);
    }

    #[test]
    fn tufts_thin_past_the_lod_distance_and_never_before_it() {
        let cfg = GrassConfig::default();
        assert_eq!(cfg.lod_keep(0.0), 1.0);
        assert_eq!(cfg.lod_keep(10.0), 1.0);
        let far = cfg.lod_keep(40.0);
        assert!((far - 0.25f32.powf(LOD_FALLOFF)).abs() < 1e-6);
        assert!(cfg.lod_keep(20.0) > far);
    }

    #[test]
    fn parse_minimal_grass_config() {
        let toml_str = r#"enabled = true"#;
        let cfg: GrassConfig = toml::from_str(toml_str).unwrap();
        assert!(cfg.enabled);
        // All other fields should be defaults
        assert_eq!(
            cfg,
            GrassConfig {
                enabled: true,
                ..Default::default()
            }
        );
        assert_eq!(cfg.density, 16.0);
        assert_eq!(cfg.max_distance, 80.0);
        assert_eq!(cfg.fade_start, 60.0);
        assert_eq!(cfg.blade_height, 0.4);
    }

    #[test]
    fn parse_full_grass_config() {
        let toml_str = r#"
enabled = true
density = 12
max_distance = 100.0
fade_start = 75.0
blade_width = 0.1
blade_height = 0.6
height_variation = 0.5
color_base = [0.1, 0.4, 0.05]
color_tip = [0.2, 0.6, 0.1]
color_dry = [0.6, 0.55, 0.25]
dry_amount = 0.2
wind_direction = [0.7, 0.0, 0.7]
wind_speed = 1.5
wind_strength = 0.2
bend_radius = 3.0
bend_strength = 0.9
density_source = "map"
density_layer = 2
density_threshold = 0.2
blades = 3
color_bands = 4
some_key_of_a_later_engine = 1
"#;
        let cfg: GrassConfig = toml::from_str(toml_str).unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.density, 12.0, "an integer is a number");
        assert_eq!(cfg.max_distance, 100.0);
        assert_eq!(cfg.fade_start, 75.0);
        assert_eq!(cfg.blade_width, 0.1);
        assert_eq!(cfg.blade_height, 0.6);
        assert_eq!(cfg.height_variation, 0.5);
        assert_eq!(cfg.color_base, [0.1, 0.4, 0.05]);
        assert_eq!(cfg.color_tip, [0.2, 0.6, 0.1]);
        assert_eq!(cfg.color_dry, [0.6, 0.55, 0.25]);
        assert_eq!(cfg.dry_amount, 0.2);
        assert_eq!(cfg.wind_direction, [0.7, 0.0, 0.7]);
        assert_eq!(cfg.wind_speed, 1.5);
        assert_eq!(cfg.wind_strength, 0.2);
        assert_eq!(cfg.bend_radius, 3.0);
        assert_eq!(cfg.bend_strength, 0.9);
        assert_eq!(cfg.density_source, DensitySource::Map);
        assert_eq!(cfg.density_layer, 2);
        assert_eq!(cfg.density_threshold, 0.2);
        assert_eq!((cfg.blades, cfg.color_bands), (3, 4));
    }

    #[test]
    fn a_table_key_of_the_wrong_type_is_an_error_naming_it() {
        let err = toml::from_str::<GrassConfig>("density = \"thick\"").unwrap_err();
        assert!(
            err.to_string()
                .contains("grass.density: expected a number, got \"thick\""),
            "{err}"
        );
        let err = toml::from_str::<GrassConfig>("preset = \"jungle\"").unwrap_err();
        assert!(
            err.to_string()
                .contains("grass.preset: expected one of meadow, lawn, wild, tufts, toon"),
            "{err}"
        );
        let err = toml::from_str::<GrassConfig>("blades = 2.5").unwrap_err();
        assert!(err.to_string().contains("a whole number"), "{err}");
    }

    #[test]
    fn max_instances_estimate() {
        let cfg = GrassConfig::default(); // density = 16.0
                                          // 256 * 256 * 16 * 0.5 = 524288
        assert_eq!(cfg.max_instances(256.0, 256.0), 524288);
    }

    #[test]
    fn a_config_written_out_reads_back_the_same() {
        let mut original = GrassConfig::of_preset(GrassPreset::Wild);
        original.enabled = true;
        original.density = 10.0;
        original.max_distance = 90.0;
        original.density_source = DensitySource::Map;
        original.density_layer = 1;
        original.color_tip = [0.31, 0.62, 0.07];
        let toml_str = toml::to_string_pretty(&original).unwrap();
        assert!(toml_str.contains("blade_width = 0.035\n"), "{toml_str}");
        let parsed: GrassConfig = toml::from_str(&toml_str).unwrap();
        assert_eq!(parsed, original);
    }

    #[test]
    fn every_preset_names_keys_of_the_list_with_values_of_their_kind() {
        for preset in GrassPreset::ALL {
            assert_eq!(GrassPreset::from_name(preset.name()), Some(*preset));
            for (name, value) in preset.keys() {
                let key = GrassKey::named(name)
                    .unwrap_or_else(|| panic!("{}: no grass key {name}", preset.name()));
                assert!(
                    !PRESET_KEEPS.contains(name),
                    "{}: {name} is a key presets leave alone",
                    preset.name()
                );
                let held = (key.get)(&GrassConfig::default());
                assert_eq!(
                    std::mem::discriminant(&held),
                    std::mem::discriminant(value),
                    "{}: {name}",
                    preset.name()
                );
                // The value lies in the range the panel drags over
                let n = match value {
                    GrassValue::F32(v) => *v,
                    GrassValue::U32(v) => *v as f32,
                    _ => key.min,
                };
                assert!(
                    (key.min..=key.max).contains(&n),
                    "{}: {name} = {n} is outside {}..{}",
                    preset.name(),
                    key.min,
                    key.max
                );
            }
        }
        assert_eq!(GrassPreset::NAMES.len(), GrassPreset::ALL.len());
        for (name, preset) in GrassPreset::NAMES.iter().zip(GrassPreset::ALL) {
            assert_eq!(*name, preset.name());
        }
        assert_eq!(
            GrassConfig::of_preset(GrassPreset::Meadow),
            GrassConfig::default()
        );
    }

    #[test]
    fn every_keys_default_lies_in_its_range_and_keeps_names_exist() {
        let cfg = GrassConfig::default();
        for key in GRASS_KEYS {
            let values: Vec<f32> = match (key.get)(&cfg) {
                GrassValue::F32(v) => vec![v],
                GrassValue::U32(v) => vec![v as f32],
                GrassValue::Bool(_) => vec![],
                GrassValue::Vec3(v) => v.to_vec(),
            };
            for v in values {
                assert!((key.min..=key.max).contains(&v), "{key:?} = {v}");
            }
        }
        for name in PRESET_KEEPS {
            assert!(GrassKey::named(name).is_some(), "{name}");
        }
        let mut names: Vec<&str> = GRASS_KEYS.iter().map(|k| k.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), GRASS_KEYS.len());
    }

    #[test]
    fn a_preset_is_laid_first_and_every_key_written_beside_it_wins() {
        let (world, id) = world_with(
            comp::GRASS_GROUND,
            "\"grass.preset\" = \"toon\"\n\"grass.blades\" = 2\n\"grass.color_tip\" = [1, 0, 0]",
        );
        let grass = GrassConfig::from_component(&world.view(id, comp::GRASS_GROUND), true);
        let toon = GrassConfig::of_preset(GrassPreset::Toon);
        assert_eq!(grass.preset, GrassPreset::Toon);
        assert_eq!(grass.blades, 2, "the key written beside the preset");
        assert_eq!(grass.color_bands, toon.color_bands);
        assert_eq!(grass.blade_width, toon.blade_width);
        assert_eq!(grass.color_tip, [1.0, 0.0, 0.0]);
        assert!(world.read_reports().is_empty());
    }

    #[test]
    fn a_preset_over_a_recipe_replaces_its_look_and_keeps_its_palette_and_reach() {
        // The recipe: wild grass with its own colours, reach and curve
        let mut recipe = GrassConfig::of_preset(GrassPreset::Wild);
        recipe.enabled = true;
        recipe.color_tip = [0.9, 0.8, 0.1];
        recipe.max_distance = 33.0;
        recipe.blade_curve = 0.11;
        recipe.density_layer = 2;

        let (world, id) = world_with(crate::components::TERRAIN, "\"grass.preset\" = \"lawn\"");
        let grass = GrassConfig::over(&world.view(id, crate::components::TERRAIN), &recipe);
        let lawn = GrassConfig::of_preset(GrassPreset::Lawn);
        assert_eq!(grass.blade_height, lawn.blade_height);
        assert_eq!(grass.blade_curve, lawn.blade_curve, "not the recipe's");
        assert_eq!(grass.dry_amount, lawn.dry_amount, "nor half dry, as wild");
        assert_eq!(grass.color_tip, [0.9, 0.8, 0.1]);
        assert_eq!(grass.max_distance, 33.0);
        assert_eq!(grass.density_layer, 2);

        // With no preset written, the recipe's grass is the component's
        let (world, id) = world_with(crate::components::TERRAIN, "\"grass.blades\" = 2");
        let grass = GrassConfig::over(&world.view(id, crate::components::TERRAIN), &recipe);
        assert_eq!(grass.blade_curve, 0.11);
        assert_eq!(grass.blades, 2);
        assert_eq!(grass.preset, GrassPreset::Wild);
    }

    #[test]
    fn an_unknown_preset_is_reported_and_reads_as_none() {
        let (world, id) = world_with(comp::GRASS_GROUND, "\"grass.preset\" = \"tofts\"");
        let grass = GrassConfig::from_component(&world.view(id, comp::GRASS_GROUND), true);
        assert_eq!(grass.preset, GrassPreset::Meadow);
        assert!(!world.read_reports().is_empty());
    }

    fn schema_fields(text: &str, component: &str) -> toml::Table {
        let schema: toml::Table = toml::from_str(text).unwrap();
        schema["component"][component]["fields"]
            .as_table()
            .unwrap()
            .clone()
    }

    fn ground_schema_fields() -> toml::Table {
        schema_fields(
            include_str!("../../../schemas/components/grass_ground.toml"),
            comp::GRASS_GROUND,
        )
    }

    /// `grass_ground`'s schema lists every grass key (but the two a
    /// one-channel mask has no use for), none with a `default`: the loader
    /// writes a schema default into the component, where it would beat a
    /// preset. Each description ends with the reader's default instead.
    #[test]
    fn the_grass_grounds_schema_is_the_key_list_with_the_readers_defaults() {
        let mut expected = GrassConfig::fields();
        expected.retain(|f| f != DENSITY_SOURCE_FIELD && f != "grass.density_layer");
        holds_the_keys(&ground_schema_fields(), expected, "true");
    }

    /// The package's `[with.terrain]` part of the schema (#1863: the
    /// terrain's own file until then) adds every grass key to the
    /// `terrain` component, so `flint render --set`, `flint schema` and
    /// `flint check` know each, and says only that: it extends the
    /// terrain's component, and declares nothing else. A terrain's grass is
    /// off unless it says otherwise (or its recipe does).
    #[test]
    fn the_terrains_grass_part_is_the_key_list_with_the_readers_defaults() {
        let text = include_str!("../../../schemas/with/terrain/components/terrain.toml");
        let schema: toml::Table = toml::from_str(text).unwrap();
        assert_eq!(schema.keys().collect::<Vec<_>>(), ["component"]);
        let parts = schema["component"].as_table().unwrap();
        assert_eq!(
            parts.keys().collect::<Vec<_>>(),
            [crate::components::TERRAIN]
        );
        assert_eq!(
            parts[crate::components::TERRAIN]["extend"].as_bool(),
            Some(true)
        );
        let fields = schema_fields(text, crate::components::TERRAIN);
        assert!(fields.keys().all(|k| k.starts_with("grass.")), "{fields:?}");
        holds_the_keys(&fields, GrassConfig::fields(), "false");
    }

    /// `fields` lists exactly the `expected` grass keys, none with a
    /// `default`, each description ending with the reader's default
    /// (`grass.enabled`'s `enabled`).
    fn holds_the_keys(fields: &toml::Table, expected: Vec<String>, enabled: &str) {
        let defaults = toml::Table::from(GrassConfig::default());
        let listed: Vec<&String> = fields.keys().filter(|k| k.starts_with("grass.")).collect();
        for field in &expected {
            assert!(listed.contains(&field), "the schema has no `{field}`");
        }
        assert_eq!(listed.len(), expected.len(), "{listed:?}");
        for field in expected {
            let entry = &fields[&field];
            assert!(entry.get("default").is_none(), "{field} has a default");
            let text = entry["description"].as_str().unwrap();
            let said = text
                .rsplit_once("(default ")
                .and_then(|(_, rest)| rest.strip_suffix(')'))
                .unwrap_or_else(|| panic!("{field}: no (default ..) in `{text}`"));
            if field == ENABLED_FIELD {
                assert_eq!(said, enabled, "what a missing grass.enabled means");
                continue;
            }
            let said: toml::Value = toml::from_str::<toml::Table>(&format!("v = {said}"))
                .map(|t| t["v"].clone())
                .unwrap_or_else(|_| toml::Value::String(said.to_string()));
            let reads = &defaults[field.strip_prefix("grass.").unwrap()];
            assert!(
                flint_core::toml_util::reads_same(&said, reads),
                "{field}: the schema says {said}, the reader {reads}"
            );
        }
    }

    /// A scene loaded with the engine's schemas keeps a preset's keys: the
    /// loader writes no grass default in over them.
    #[test]
    fn a_loaded_grass_ground_takes_its_preset() {
        // What the loader does to a listed component: each schema default
        // for a field the scene left out
        let mut component = toml::Table::new();
        component.insert(PRESET_FIELD.into(), toml::Value::String("toon".into()));
        for (name, field) in ground_schema_fields() {
            if let Some(default) = field.get("default") {
                component.entry(name).or_insert(default.clone());
            }
        }
        let (world, id) = world_with(comp::GRASS_GROUND, &toml::to_string(&component).unwrap());
        let grass = GrassConfig::from_component(&world.view(id, comp::GRASS_GROUND), true);
        let mut toon = GrassConfig::of_preset(GrassPreset::Toon);
        toon.enabled = true;
        assert_eq!(grass, toon);
    }

    #[test]
    fn a_tuft_holds_one_to_eight_blades() {
        let (world, id) = world_with(comp::GRASS_GROUND, "\"grass.blades\" = 40");
        let grass = GrassConfig::from_component(&world.view(id, comp::GRASS_GROUND), true);
        assert_eq!(grass.blades, MAX_BLADES);
        let (world, id) = world_with(comp::GRASS_GROUND, "\"grass.blades\" = 0");
        let grass = GrassConfig::from_component(&world.view(id, comp::GRASS_GROUND), true);
        assert_eq!(grass.blades, 1);
    }
}
