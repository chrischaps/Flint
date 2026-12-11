//! Runtime quality settings (FlintKart#55): the renderer's load levers as one
//! value a game can change while it runs, from a script (`set_quality`), the
//! command line (`--quality`), a page's `?quality=` or an Android dev
//! profile. The renderer applies them at a frame boundary
//! (`SceneRenderer::set_quality`); the player keeps the render scale.
//!
//! The post-process switches are caps, not settings: `ssao = false` turns
//! the scene's SSAO off, `ssao = true` leaves it as the scene authored it
//! (a scene with no SSAO still has none). So a quality tier can't add an
//! effect a scene's look didn't ask for, and a scene load keeps its own look
//! under the tier.
//!
//! Every value is clamped to what the renderer draws, so whatever a script
//! asks for, [`QualitySettings`] holds something drawable.
//!
//! A render feature's quality knobs are keys too (ADR 0141 section 10,
//! #1783), spelled `<package>.<key>` (`grass.density=0.5`) in every place a
//! core key goes. [`QualitySettings::features`] holds them, and the
//! renderer fills it from its features (`SceneRenderer::quality`), so the
//! keys a set of settings knows are the ones its renderer draws: any other
//! is refused, with the feature keys listed. The renderer clamps a feature
//! key to its knob's range as it applies it.

use std::collections::BTreeMap;
use std::fmt;

/// The smallest render scale, as `flint_render::MIN_RENDER_SCALE`.
pub const MIN_RENDER_SCALE: f32 = 0.25;
/// The renderer's shadow cascades at most.
pub const MAX_SHADOW_CASCADES: u32 = 3;
/// Shadow-map sizes per cascade, texels on a side.
pub const MIN_SHADOW_RESOLUTION: u32 = 256;
pub const MAX_SHADOW_RESOLUTION: u32 = 4096;
/// How far shadows reach from the camera, metres.
pub const MIN_SHADOW_DISTANCE: f32 = 10.0;
pub const MAX_SHADOW_DISTANCE: f32 = 500.0;
/// The reach before quality settings existed: the cascades covered 0.1 to
/// 200 m of view depth.
pub const DEFAULT_SHADOW_DISTANCE: f32 = 200.0;
/// The smallest LOD and draw-distance scale: zero would draw only a model's
/// last level and nothing with a draw distance (#56).
pub const MIN_DISTANCE_SCALE: f32 = 0.05;

/// The renderer's load levers; see the module docs.
#[derive(Debug, Clone, PartialEq)]
pub struct QualitySettings {
    /// The scene is drawn at this fraction of the surface on each side,
    /// `0.25..=1`. A ceiling: on the web the pixel-ratio cap can lower it
    /// further, and with `render_scale_auto` the player steps under it.
    pub render_scale: f32,
    /// Step under `render_scale` to hold the frame rate (`--render-scale auto`).
    pub render_scale_auto: bool,
    /// MSAA samples for the scene passes: 1 (off) or 4.
    pub msaa: u32,
    /// The shadow pass at all.
    pub shadows: bool,
    /// Each cascade's map, texels on a side: a power of two, 256 to 4096.
    pub shadow_resolution: u32,
    /// Cascades drawn, 1 to 3. Each is a draw of every shadow caster, so
    /// this is the shadow pass's cost (FlintKart#54), more than its size.
    pub shadow_cascades: u32,
    /// How far shadows reach from the camera, metres, 10 to 500.
    pub shadow_distance: f32,
    /// The whole post-process chain (bloom, SSAO, fog, vignette, grade...).
    /// Off draws the scene straight to the screen.
    pub post_process: bool,
    /// Caps: off turns the scene's effect off, on leaves it as authored.
    pub bloom: bool,
    pub ssao: bool,
    /// SSAO's hemisphere samples at most, 1 to 64 (a scene asking for fewer
    /// keeps its own).
    pub ssao_samples: u32,
    /// SSAO at half resolution (#1976): the depth taken down to a quarter
    /// of the pixels, the occlusion looked for there, blurred, and brought
    /// back up by depth. About a quarter of the pass's work, for a softer
    /// shadow at fine edges. Off by default, so a frame is the full pass's;
    /// the player turns it on where the GPU is integrated.
    pub ssao_half_res: bool,
    pub fog: bool,
    pub volumetric: bool,
    /// Multiplies every LOD switch distance, at least 0.05 (#56): under 1
    /// a model drops to its simpler levels sooner, 1000 holds full detail.
    pub lod_scale: f32,
    /// Multiplies every entity's draw distance, at least 0.05: under 1 far
    /// things stop drawing sooner.
    pub draw_distance_scale: f32,
    /// The render features' quality keys, `<package>.<key>`, each at its
    /// value (ADR 0141 section 10). The renderer's settings hold every key
    /// its features have; [`Self::set`] refuses one it doesn't hold. Empty
    /// by default: the renderer with no feature.
    pub features: BTreeMap<String, QualityValue>,
}

impl Default for QualitySettings {
    /// Everything as the scene asks: the renderer as it drew before
    /// quality settings existed.
    fn default() -> Self {
        Self {
            render_scale: 1.0,
            render_scale_auto: false,
            msaa: 1,
            shadows: true,
            shadow_resolution: 2048,
            shadow_cascades: MAX_SHADOW_CASCADES,
            shadow_distance: DEFAULT_SHADOW_DISTANCE,
            post_process: true,
            bloom: true,
            ssao: true,
            ssao_samples: 64,
            ssao_half_res: false,
            fog: true,
            volumetric: true,
            lod_scale: 1.0,
            draw_distance_scale: 1.0,
            features: BTreeMap::new(),
        }
    }
}

/// A value for one key, from a script, a TOML table or a `key=value` string.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum QualityValue {
    Bool(bool),
    Int(i64),
    Float(f64),
}

impl QualityValue {
    fn as_f64(self) -> Option<f64> {
        match self {
            Self::Int(i) => Some(i as f64),
            Self::Float(f) if f.is_finite() => Some(f),
            _ => None,
        }
    }

    fn as_bool(self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(b),
            // 0 / 1 too, so `--quality ssao=0` reads as it looks.
            Self::Int(0) => Some(false),
            Self::Int(1) => Some(true),
            _ => None,
        }
    }

    /// `value` as a value of this one's kind, as a feature key takes it:
    /// a bool from a bool (or 0 / 1), a whole number rounded from any
    /// number, a float from any number. `None` when it can't be.
    fn of_kind(self, value: Self) -> Option<Self> {
        match self {
            Self::Bool(_) => value.as_bool().map(Self::Bool),
            Self::Int(_) => value.as_f64().map(|n| Self::Int(n.round() as i64)),
            Self::Float(_) => value.as_f64().map(Self::Float),
        }
    }

    /// Read `true`, `off`, `4`, `0.75`... from text.
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        match t.to_ascii_lowercase().as_str() {
            "true" | "on" | "yes" => return Some(Self::Bool(true)),
            "false" | "off" | "no" => return Some(Self::Bool(false)),
            _ => {}
        }
        if let Ok(i) = t.parse::<i64>() {
            return Some(Self::Int(i));
        }
        t.parse::<f64>()
            .ok()
            .filter(|f| f.is_finite())
            .map(Self::Float)
    }
}

impl fmt::Display for QualityValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bool(b) => write!(f, "{b}"),
            Self::Int(i) => write!(f, "{i}"),
            Self::Float(x) => write!(f, "{x}"),
        }
    }
}

/// Why a key wasn't taken.
#[derive(Debug, Clone, PartialEq)]
pub enum QualityError {
    /// A key neither the core's nor one of `features`, the render feature
    /// keys the settings held (ADR 0141 section 10).
    UnknownKey {
        key: String,
        features: Vec<String>,
    },
    WrongType {
        key: String,
        value: QualityValue,
    },
    Malformed(String),
}

impl QualityError {
    /// A `<package>.<key>` the settings didn't hold. A host reading
    /// `--quality` before its renderer exists can't know the features'
    /// keys yet, so it leaves these to the renderer's settings.
    pub fn is_unknown_feature_key(&self) -> bool {
        matches!(self, Self::UnknownKey { key, .. } if key.contains('.'))
    }
}

impl fmt::Display for QualityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownKey { key, features } => {
                let features = if features.is_empty() {
                    "no render feature here has a quality key".to_string()
                } else {
                    format!("feature keys: {}", features.join(", "))
                };
                if key.contains('.') {
                    write!(f, "unknown feature quality key `{key}` ({features})")
                } else {
                    write!(
                        f,
                        "unknown quality setting `{key}` (known: {}; {features})",
                        QualitySettings::KEYS.join(", ")
                    )
                }
            }
            Self::WrongType { key, value } => {
                write!(f, "quality setting `{key}` can't be {value}")
            }
            Self::Malformed(s) => write!(f, "`{s}` isn't key=value"),
        }
    }
}

impl std::error::Error for QualityError {}

/// An f32 as the f64 its decimal text reads as: 0.6, not 0.6000000238.
fn f32_to_f64(x: f32) -> f64 {
    x.to_string().parse().unwrap_or(x as f64)
}

/// `n` to the nearest power of two in `lo..=hi` (by ratio, so 1400 is 1024
/// and 1500 is 2048: the midpoint is 1448).
fn nearest_power_of_two(n: f64, lo: u32, hi: u32) -> u32 {
    let n = n.max(1.0).log2().round().clamp(0.0, 31.0) as u32;
    (1u32 << n).clamp(lo, hi)
}

impl QualitySettings {
    /// Every key, in the order [`Self::entries`] lists them.
    pub const KEYS: [&'static str; 16] = [
        "render_scale",
        "render_scale_auto",
        "msaa",
        "shadows",
        "shadow_resolution",
        "shadow_cascades",
        "shadow_distance",
        "post_process",
        "bloom",
        "ssao",
        "ssao_samples",
        "ssao_half_res",
        "fog",
        "volumetric",
        "lod_scale",
        "draw_distance_scale",
    ];

    /// The defaults under the environment's aliases for four keys (#1149):
    /// `FLINT_SHADOWS` (`shadows`), `FLINT_SHADOW_RES`
    /// (`shadow_resolution`), `FLINT_LOD_SCALE` (`lod_scale`) and
    /// `FLINT_DRAW_DISTANCE_SCALE` (`draw_distance_scale`). A host starts
    /// from this and lays `--quality` over it, so the key wins.
    pub fn from_env() -> Self {
        use crate::env;
        let mut q = Self::default();
        if let Some(on) = env::SHADOWS.flag() {
            q.shadows = on;
        }
        if let Some(res) = env::SHADOW_RES.u32() {
            q.shadow_resolution = res;
        }
        if let Some(v) = env::LOD_SCALE.f32() {
            q.lod_scale = v;
        }
        if let Some(v) = env::DRAW_DISTANCE_SCALE.f32() {
            q.draw_distance_scale = v;
        }
        q.clamped()
    }

    /// A copy with every value clamped to what the renderer draws.
    pub fn clamped(&self) -> Self {
        let mut q = self.clone();
        q.clamp();
        q
    }

    /// Clamp every core value to what the renderer draws (a feature key is
    /// its renderer's to clamp, to its knob's range).
    pub fn clamp(&mut self) {
        self.render_scale = if self.render_scale.is_finite() {
            self.render_scale.clamp(MIN_RENDER_SCALE, 1.0)
        } else {
            1.0
        };
        self.msaa = if self.msaa >= 4 { 4 } else { 1 };
        self.shadow_resolution = nearest_power_of_two(
            self.shadow_resolution as f64,
            MIN_SHADOW_RESOLUTION,
            MAX_SHADOW_RESOLUTION,
        );
        self.shadow_cascades = self.shadow_cascades.clamp(1, MAX_SHADOW_CASCADES);
        self.shadow_distance = if self.shadow_distance.is_finite() {
            self.shadow_distance
                .clamp(MIN_SHADOW_DISTANCE, MAX_SHADOW_DISTANCE)
        } else {
            DEFAULT_SHADOW_DISTANCE
        };
        self.ssao_samples = self.ssao_samples.clamp(1, 64);
        let scale = |v: f32| {
            if v.is_finite() {
                v.max(MIN_DISTANCE_SCALE)
            } else {
                1.0
            }
        };
        self.lod_scale = scale(self.lod_scale);
        self.draw_distance_scale = scale(self.draw_distance_scale);
    }

    /// Set one key, clamped. Numbers round where the setting is whole
    /// (`msaa = 3.7` is 4); `msaa` takes 1 or 4, anything from 4 up is 4.
    /// A feature key (`<package>.<key>`) must be one [`Self::features`]
    /// holds, and takes a value of the kind it holds; the renderer clamps
    /// it to its knob's range.
    pub fn set(&mut self, key: &str, value: QualityValue) -> Result<(), QualityError> {
        let wrong = || QualityError::WrongType {
            key: key.to_string(),
            value,
        };
        if let Some(held) = self.features.get_mut(key) {
            *held = held.of_kind(value).ok_or_else(wrong)?;
            return Ok(());
        }
        let num = || value.as_f64().ok_or_else(wrong);
        let flag = || value.as_bool().ok_or_else(wrong);
        let whole = |n: f64| n.round().clamp(0.0, u32::MAX as f64) as u32;
        match key {
            "render_scale" => self.render_scale = num()? as f32,
            "render_scale_auto" => self.render_scale_auto = flag()?,
            "msaa" => self.msaa = whole(num()?),
            "shadows" => self.shadows = flag()?,
            "shadow_resolution" => self.shadow_resolution = whole(num()?),
            "shadow_cascades" => self.shadow_cascades = whole(num()?),
            "shadow_distance" => self.shadow_distance = num()? as f32,
            "post_process" => self.post_process = flag()?,
            "bloom" => self.bloom = flag()?,
            "ssao" => self.ssao = flag()?,
            "ssao_samples" => self.ssao_samples = whole(num()?),
            "ssao_half_res" => self.ssao_half_res = flag()?,
            "fog" => self.fog = flag()?,
            "volumetric" => self.volumetric = flag()?,
            "lod_scale" => self.lod_scale = num()? as f32,
            "draw_distance_scale" => self.draw_distance_scale = num()? as f32,
            _ => {
                return Err(QualityError::UnknownKey {
                    key: key.to_string(),
                    features: self.features.keys().cloned().collect(),
                })
            }
        }
        self.clamp();
        Ok(())
    }

    /// One key's value, a core key's or a feature key's.
    pub fn get(&self, key: &str) -> Option<QualityValue> {
        if let Some(v) = self.features.get(key) {
            return Some(*v);
        }
        self.core_entries()
            .into_iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v)
    }

    /// Every key and its value: the core's in [`Self::KEYS`] order, then
    /// the feature keys by name.
    pub fn entries(&self) -> Vec<(&str, QualityValue)> {
        let mut all: Vec<(&str, QualityValue)> = self.core_entries().into();
        all.extend(self.features.iter().map(|(k, v)| (k.as_str(), *v)));
        all
    }

    /// The core's keys and values, in [`Self::KEYS`] order.
    fn core_entries(&self) -> [(&'static str, QualityValue); 16] {
        use QualityValue::{Bool, Float, Int};
        [
            ("render_scale", Float(f32_to_f64(self.render_scale))),
            ("render_scale_auto", Bool(self.render_scale_auto)),
            ("msaa", Int(self.msaa as i64)),
            ("shadows", Bool(self.shadows)),
            ("shadow_resolution", Int(self.shadow_resolution as i64)),
            ("shadow_cascades", Int(self.shadow_cascades as i64)),
            ("shadow_distance", Float(f32_to_f64(self.shadow_distance))),
            ("post_process", Bool(self.post_process)),
            ("bloom", Bool(self.bloom)),
            ("ssao", Bool(self.ssao)),
            ("ssao_samples", Int(self.ssao_samples as i64)),
            ("ssao_half_res", Bool(self.ssao_half_res)),
            ("fog", Bool(self.fog)),
            ("volumetric", Bool(self.volumetric)),
            ("lod_scale", Float(f32_to_f64(self.lod_scale))),
            (
                "draw_distance_scale",
                Float(f32_to_f64(self.draw_distance_scale)),
            ),
        ]
    }

    /// Apply `key=value` pairs separated by commas or spaces, as
    /// `--quality msaa=4,shadow_cascades=2,ssao=off` gives them. Every
    /// good pair is applied; the errors are the pairs that weren't.
    pub fn apply_str(&mut self, text: &str) -> Vec<QualityError> {
        let mut errors = Vec::new();
        for pair in text
            .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .filter(|p| !p.is_empty())
        {
            let Some((key, value)) = pair.split_once('=') else {
                errors.push(QualityError::Malformed(pair.to_string()));
                continue;
            };
            let key = key.trim();
            match QualityValue::parse(value) {
                Some(v) => {
                    if let Err(e) = self.set(key, v) {
                        errors.push(e);
                    }
                }
                None => errors.push(QualityError::Malformed(pair.to_string())),
            }
        }
        errors
    }

    /// Apply a TOML table's keys (an Android dev profile's `[quality]`).
    /// A feature key is written as TOML writes a dotted key:
    /// `grass.density = 0.5` (a `grass` table) or `"grass.density" = 0.5`.
    pub fn apply_toml(&mut self, table: &toml::Table) -> Vec<QualityError> {
        let mut errors = Vec::new();
        for (key, value) in flat_toml(table) {
            let v = match value {
                toml::Value::Boolean(b) => QualityValue::Bool(*b),
                toml::Value::Integer(i) => QualityValue::Int(*i),
                toml::Value::Float(f) => QualityValue::Float(*f),
                toml::Value::String(s) => match QualityValue::parse(s) {
                    Some(v) => v,
                    None => {
                        errors.push(QualityError::Malformed(format!("{key}={s}")));
                        continue;
                    }
                },
                _ => {
                    errors.push(QualityError::Malformed(format!("{key}={value}")));
                    continue;
                }
            };
            if let Err(e) = self.set(&key, v) {
                errors.push(e);
            }
        }
        errors
    }

    /// A TOML table as `key=value,...` with only the keys it sets, so a
    /// config's `[quality]` can travel the `--quality` path (Android's dev
    /// profile) without pinning the keys it leaves out. A feature's table
    /// (`grass.density = 0.5`) travels as its dotted keys.
    pub fn query_from_toml(table: &toml::Table) -> String {
        flat_toml(table)
            .into_iter()
            .map(|(k, v)| match v {
                toml::Value::String(s) => format!("{k}={s}"),
                other => format!("{k}={other}"),
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    /// The settings as `key=value,...`, which [`Self::apply_str`] reads back.
    pub fn to_query(&self) -> String {
        self.entries()
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// A `[quality]` table's keys, a feature's table as its dotted keys
/// (`[quality.grass] density = 0.5` is `grass.density`). A table inside
/// that is kept as one value, which no key takes.
fn flat_toml(table: &toml::Table) -> Vec<(String, &toml::Value)> {
    let mut keys = Vec::new();
    for (key, value) in table {
        match value {
            toml::Value::Table(inner) => {
                keys.extend(inner.iter().map(|(k, v)| (format!("{key}.{k}"), v)));
            }
            _ => keys.push((key.clone(), value)),
        }
    }
    keys
}

/// What the GPU is, for a game choosing a starting tier (FlintKart#58).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GpuInfo {
    /// The adapter's name ("NVIDIA GeForce RTX 4070", "Mali-G715"). Often
    /// empty in a browser, which hides it.
    pub name: String,
    /// The vendor, from its PCI id: "nvidia", "amd", "intel", "arm",
    /// "qualcomm", "apple", "imagination", "microsoft" or "unknown".
    pub vendor: String,
    /// wgpu's device type: "discrete", "integrated", "virtual", "cpu" or "other".
    pub device_type: String,
    /// The graphics API: "vulkan", "dx12", "metal", "gl", "webgpu".
    pub backend: String,
    /// The driver's own description, where it gives one.
    pub driver: String,
    /// The class a game picks a tier from: "desktop" (a discrete GPU),
    /// "integrated" (a laptop's or desktop's on-chip GPU), "mobile" (a
    /// phone's or tablet's), "software" (a CPU rasteriser) or "unknown".
    pub class: String,
    /// Where the game runs: "windows", "macos", "linux", "android", "ios" or "web".
    pub platform: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_the_renderer_before_quality_settings() {
        let q = QualitySettings::default();
        assert_eq!(q, q.clamped());
        assert_eq!(q.shadow_cascades, 3);
        assert_eq!(q.shadow_distance, 200.0);
        assert_eq!(q.msaa, 1);
    }

    #[test]
    fn values_clamp_to_what_draws() {
        let mut q = QualitySettings::default();
        q.set("render_scale", QualityValue::Float(0.1)).unwrap();
        assert_eq!(q.render_scale, MIN_RENDER_SCALE);
        q.set("render_scale", QualityValue::Int(3)).unwrap();
        assert_eq!(q.render_scale, 1.0);
        q.set("msaa", QualityValue::Int(2)).unwrap();
        assert_eq!(q.msaa, 1);
        q.set("msaa", QualityValue::Int(8)).unwrap();
        assert_eq!(q.msaa, 4);
        q.set("shadow_resolution", QualityValue::Int(1400)).unwrap();
        assert_eq!(q.shadow_resolution, 1024);
        q.set("shadow_resolution", QualityValue::Int(100_000))
            .unwrap();
        assert_eq!(q.shadow_resolution, 4096);
        q.set("shadow_cascades", QualityValue::Int(0)).unwrap();
        assert_eq!(q.shadow_cascades, 1);
        q.set("shadow_cascades", QualityValue::Float(9.0)).unwrap();
        assert_eq!(q.shadow_cascades, 3);
        q.set("shadow_distance", QualityValue::Float(-5.0)).unwrap();
        assert_eq!(q.shadow_distance, MIN_SHADOW_DISTANCE);
        q.set("ssao_samples", QualityValue::Int(1000)).unwrap();
        assert_eq!(q.ssao_samples, 64);
        q.set("lod_scale", QualityValue::Float(0.0)).unwrap();
        assert_eq!(q.lod_scale, MIN_DISTANCE_SCALE);
        q.set("lod_scale", QualityValue::Int(1000)).unwrap();
        assert_eq!(q.lod_scale, 1000.0, "no ceiling: 1000 holds full detail");
        q.set("draw_distance_scale", QualityValue::Float(-2.0))
            .unwrap();
        assert_eq!(q.draw_distance_scale, MIN_DISTANCE_SCALE);
        assert!(q.set("lod_scale", QualityValue::Bool(true)).is_err());
    }

    /// The issue's second box, as a string: both distance levers are keys
    #[test]
    fn the_distance_levers_are_quality_keys() {
        let mut q = QualitySettings::default();
        assert!(q
            .apply_str("lod_scale=0.5,draw_distance_scale=2")
            .is_empty());
        assert_eq!((q.lod_scale, q.draw_distance_scale), (0.5, 2.0));
        assert!(q
            .to_query()
            .ends_with("lod_scale=0.5,draw_distance_scale=2"));
        let mut back = QualitySettings::default();
        assert!(back.apply_str(&q.to_query()).is_empty());
        assert_eq!(back, q);
    }

    #[test]
    fn a_bad_key_or_type_changes_nothing() {
        let mut q = QualitySettings::default();
        let before = q.clone();
        assert!(matches!(
            q.set("sharpness", QualityValue::Int(1)),
            Err(QualityError::UnknownKey { .. })
        ));
        assert!(matches!(
            q.set("msaa", QualityValue::Bool(true)),
            Err(QualityError::WrongType { .. })
        ));
        assert!(q.set("ssao", QualityValue::Float(0.5)).is_err());
        assert_eq!(q, before);
    }

    #[test]
    fn a_query_string_round_trips() {
        let mut q = QualitySettings::default();
        let errors = q.apply_str("msaa=4, shadow_cascades=2 ssao=off;render_scale=0.75");
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(q.msaa, 4);
        assert_eq!(q.shadow_cascades, 2);
        assert!(!q.ssao);
        assert_eq!(q.render_scale, 0.75);

        let mut back = QualitySettings::default();
        assert!(back.apply_str(&q.to_query()).is_empty());
        assert_eq!(back, q);
    }

    #[test]
    fn a_query_string_keeps_its_good_pairs() {
        let mut q = QualitySettings::default();
        let errors = q.apply_str("bloom=0,nonsense,fov=90,msaa=lots");
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert!(!q.bloom);
    }

    #[test]
    fn a_toml_table_applies() {
        let table: toml::Table = toml::from_str(
            "msaa = 4\nshadows = false\nrender_scale = \"0.6\"\nssao_samples = 16.0",
        )
        .unwrap();
        let mut q = QualitySettings::default();
        assert!(q.apply_toml(&table).is_empty());
        assert_eq!(q.msaa, 4);
        assert!(!q.shadows);
        assert!((q.render_scale - 0.6).abs() < 1e-6);
        assert_eq!(q.ssao_samples, 16);
    }

    #[test]
    fn a_table_travels_as_a_query_with_only_its_keys() {
        let table: toml::Table =
            toml::from_str("msaa = 4\nssao = false\nrender_scale = 0.75\nfog = \"off\"").unwrap();
        let query = QualitySettings::query_from_toml(&table);
        let mut q = QualitySettings {
            shadow_cascades: 1,
            ..QualitySettings::default()
        };
        assert!(q.apply_str(&query).is_empty(), "{query}");
        assert_eq!(q.msaa, 4);
        assert!(!q.ssao && !q.fog);
        assert_eq!(q.render_scale, 0.75);
        assert_eq!(q.shadow_cascades, 1, "a key the table leaves out is kept");
    }

    #[test]
    fn every_key_reads_back() {
        let q = QualitySettings::default();
        for key in QualitySettings::KEYS {
            assert!(q.get(key).is_some(), "{key}");
        }
        assert_eq!(q.get("nope"), None);
    }

    /// The settings a renderer with two features' quality knobs hands out
    fn with_features() -> QualitySettings {
        let mut q = QualitySettings::default();
        q.features
            .insert("toy.glow".into(), QualityValue::Float(1.0));
        q.features
            .insert("toy.casts".into(), QualityValue::Bool(true));
        q.features
            .insert("grass.blades".into(), QualityValue::Int(8));
        q
    }

    /// ADR 0141 section 10 (#1783): `<package>.<key>` in every reader
    #[test]
    fn a_feature_key_is_set_in_its_kind_through_every_reader() {
        let mut q = with_features();
        assert!(q
            .apply_str("toy.glow=2,toy.casts=off,grass.blades=3.6,msaa=4")
            .is_empty());
        assert_eq!(q.get("toy.glow"), Some(QualityValue::Float(2.0)));
        assert_eq!(q.get("toy.casts"), Some(QualityValue::Bool(false)));
        assert_eq!(q.get("grass.blades"), Some(QualityValue::Int(4)));
        assert_eq!(q.msaa, 4);

        // TOML's dotted keys are tables: both spellings are the one key
        let table: toml::Table =
            toml::from_str("msaa = 4\ntoy.glow = 3\n\"toy.casts\" = 0\ngrass.blades.x = 1")
                .unwrap();
        let mut t = with_features();
        let errors = t.apply_toml(&table);
        assert_eq!(t.get("toy.glow"), Some(QualityValue::Float(3.0)));
        assert_eq!(t.get("toy.casts"), Some(QualityValue::Bool(false)));
        assert_eq!(
            errors.len(),
            1,
            "a table under a key is no value: {errors:?}"
        );
        let query = QualitySettings::query_from_toml(&table);
        assert!(
            query.contains("toy.glow=3") && query.contains("toy.casts=0"),
            "{query}"
        );

        // An int where a float is held is that float; a float where a
        // bool is held is refused, and changes nothing
        let before = q.clone();
        assert!(matches!(
            q.set("toy.casts", QualityValue::Float(0.5)),
            Err(QualityError::WrongType { .. })
        ));
        assert_eq!(q, before);
    }

    #[test]
    fn an_unknown_feature_key_is_refused_naming_the_feature_keys() {
        let mut q = with_features();
        let before = q.clone();
        let errors = q.apply_str("nope.x=1");
        assert_eq!(errors.len(), 1);
        assert!(errors[0].is_unknown_feature_key());
        assert_eq!(
            errors[0].to_string(),
            "unknown feature quality key `nope.x` \
             (feature keys: grass.blades, toy.casts, toy.glow)"
        );
        assert_eq!(q, before);
        // A core key's refusal names them too; with no feature it says so
        let e = q.set("sharpness", QualityValue::Int(1)).unwrap_err();
        assert!(!e.is_unknown_feature_key());
        assert!(e
            .to_string()
            .ends_with("feature keys: grass.blades, toy.casts, toy.glow)"));
        let e = QualitySettings::default()
            .set("toy.glow", QualityValue::Int(2))
            .unwrap_err();
        assert!(
            e.to_string()
                .contains("no render feature here has a quality key"),
            "{e}"
        );
    }

    #[test]
    fn feature_keys_list_after_the_cores_and_round_trip() {
        let mut q = with_features();
        assert!(q.apply_str("toy.glow=2.5").is_empty());
        let keys: Vec<_> = q.entries().into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys.len(), QualitySettings::KEYS.len() + 3);
        let core = QualitySettings::KEYS.len();
        assert_eq!(&keys[..core], &QualitySettings::KEYS[..]);
        assert_eq!(&keys[core..], ["grass.blades", "toy.casts", "toy.glow"]);
        assert!(q
            .to_query()
            .ends_with("grass.blades=8,toy.casts=true,toy.glow=2.5"));
        let mut back = with_features();
        assert!(back.apply_str(&q.to_query()).is_empty());
        assert_eq!(back, q);
    }
}
