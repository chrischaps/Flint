//! What a scene's `[environment]` says of its water and its ambient, with
//! every key it leaves out filled in: the one reading the renderer binds
//! and scripts' `get_water` / `get_ambient` start from (#2317).

use crate::EnvironmentDef;

/// The hemisphere ambient's sky colour (linear) where a scene names none.
pub const DEFAULT_AMBIENT_SKY: [f32; 3] = [0.12, 0.13, 0.18];

/// The hemisphere ambient's ground colour (linear) where a scene names none.
pub const DEFAULT_AMBIENT_GROUND: [f32; 3] = [0.06, 0.05, 0.04];

/// The water a scene is under: what `[environment]` says of it (#2313).
/// Light that goes through it loses `absorption` of each colour a metre (a
/// lamp's on its way to a surface, the sun's from `surface` down), and under
/// `surface` the first sun's light carries the caustics a rippled surface
/// throws. The default is no water: every lit shader's arithmetic comes to
/// what it was.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Water {
    /// What a metre of the water takes of red, green and blue (water takes
    /// red first: about `[0.35, 0.06, 0.03]` for clear water)
    pub absorption: [f32; 3],
    /// The height of its surface. `None`: lamps lose light to the water,
    /// and the sun is as it was (no depth to measure, no caustics)
    pub surface: Option<f32>,
    /// The caustics' strength, 0 to 1
    pub caustics: f32,
    /// Metres across the pattern's longest ripple
    pub caustics_scale: f32,
    /// How fast the pattern moves; 1 is a light breeze
    pub caustics_speed: f32,
    /// Metres down at which the caustics are half gone and soft
    pub caustics_depth: f32,
}

impl Default for Water {
    fn default() -> Self {
        Self {
            absorption: [0.0; 3],
            surface: None,
            caustics: 0.0,
            caustics_scale: 2.5,
            caustics_speed: 1.0,
            caustics_depth: 12.0,
        }
    }
}

impl Water {
    /// Whether there is any: the default is none.
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }
}

impl EnvironmentDef {
    /// The scene's water: none unless it names `water_absorption` or
    /// `water_surface`; then each `caustics*` key it leaves out is the
    /// default's.
    pub fn water(&self) -> Water {
        let none = Water::default();
        if self.water_absorption.is_none() && self.water_surface.is_none() {
            return none;
        }
        Water {
            absorption: self.water_absorption.unwrap_or(none.absorption),
            surface: self.water_surface,
            caustics: self.caustics.unwrap_or(none.caustics),
            caustics_scale: self.caustics_scale.unwrap_or(none.caustics_scale),
            caustics_speed: self.caustics_speed.unwrap_or(none.caustics_speed),
            caustics_depth: self.caustics_depth.unwrap_or(none.caustics_depth),
        }
    }

    /// The scene's ambient `(sky, ground)`, when it names either colour
    /// (the other then the default's); `None` keeps the renderer's own.
    pub fn ambient(&self) -> Option<([f32; 3], [f32; 3])> {
        (self.ambient_sky.is_some() || self.ambient_ground.is_some()).then(|| {
            (
                self.ambient_sky.unwrap_or(DEFAULT_AMBIENT_SKY),
                self.ambient_ground.unwrap_or(DEFAULT_AMBIENT_GROUND),
            )
        })
    }
}
