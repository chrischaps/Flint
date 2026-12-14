//! A cave's recipe: the `*.cave.toml` a `cave` component names.
//!
//! ```toml
//! [cave]
//! seed = 7
//! cell = 0.4            # metres a mesh cell
//! blend = 2.0           # how far rooms and passages melt into each other
//! open_above = 1.5      # nothing is meshed above this height: a mouth
//!
//! [rock]
//! warp = 0.8            # metres the wall wanders, a wave every `scale`
//! scale = 6.0
//!
//! [[room]]
//! name = "cenote"
//! center = [0.0, -6.0, 0.0]
//! size = [10.0, 8.0, 9.0]   # an ellipsoid's radii
//! floor = -11.0             # a level floor: nothing is open below it
//!
//! [[passage]]
//! name = "throat"
//! points = [[6.0, -9.0, 0.0], [18.0, -14.0, 3.0], [30.0, -16.0, 0.0]]
//! radius = 2.0
//! squash = 0.6              # lower than it is wide
//!
//! [[formations]]
//! in = "gallery"
//! kind = "stalactite"
//! count = 40
//!
//! [[place]]
//! name = "first_light"
//! position = [30.0, -16.0, 0.0]
//! ```

use serde::Deserialize;

/// A recipe, as its file reads.
#[derive(Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    #[serde(default)]
    pub cave: Shape,
    #[serde(default)]
    pub rock: Rock,
    #[serde(default)]
    pub look: Look,
    #[serde(default, rename = "room")]
    pub rooms: Vec<Room>,
    #[serde(default, rename = "passage")]
    pub passages: Vec<Passage>,
    #[serde(default)]
    pub formations: Vec<Formations>,
    #[serde(default, rename = "place")]
    pub places: Vec<Place>,
}

/// The whole cave's settings.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Shape {
    /// What every wave of the rock and every scattered formation is drawn
    /// from.
    pub seed: u32,
    /// Metres a mesh cell: the smallest thing the drawn wall can show.
    pub cell: f32,
    /// Metres a cell of the collider's mesh; twice `cell` when unset.
    pub collider_cell: Option<f32>,
    /// Metres over which two openings that meet melt into one.
    pub blend: f32,
    /// Nothing is meshed above this height, so an opening that reaches it
    /// is a mouth open to the sky.
    pub open_above: Option<f32>,
}

impl Default for Shape {
    fn default() -> Self {
        Self {
            seed: 1,
            cell: 0.4,
            collider_cell: None,
            blend: 2.0,
            open_above: None,
        }
    }
}

/// The rock's character: how the wall departs from the smooth openings.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Rock {
    /// Metres the wall wanders in and out, slowly.
    pub warp: f32,
    /// Metres a wave of `warp`.
    pub scale: f32,
    /// Metres of finer roughness on top.
    pub detail: f32,
    /// Metres a wave of `detail`.
    pub detail_scale: f32,
    /// Metres the beds of the rock stand proud as ledges.
    pub strata: f32,
    /// Metres from one bed to the next.
    pub strata_height: f32,
}

impl Default for Rock {
    fn default() -> Self {
        Self {
            warp: 0.8,
            scale: 6.0,
            detail: 0.18,
            detail_scale: 1.4,
            strata: 0.22,
            strata_height: 1.7,
        }
    }
}

/// The rock's colours, linear RGB, for the cave's shader.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Look {
    /// The rock itself.
    pub rock: [f32; 3],
    /// What its darker beds lean toward.
    pub bed: [f32; 3],
    /// Stalactites, stalagmites and columns: flowstone.
    pub formation: [f32; 3],
    /// What settles on what faces up: silt.
    pub silt: [f32; 3],
    /// How rough the rock is to light, 0 to 1.
    pub roughness: f32,
    /// How deep the shader's own fine grain bites into the lit normal.
    pub grain: f32,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            rock: [0.30, 0.27, 0.23],
            bed: [0.16, 0.15, 0.15],
            formation: [0.52, 0.47, 0.38],
            silt: [0.36, 0.33, 0.27],
            roughness: 0.82,
            grain: 0.55,
        }
    }
}

/// A room: an ellipsoid of open space.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Room {
    #[serde(default)]
    pub name: String,
    pub center: [f32; 3],
    /// Its radii along x, y and z.
    pub size: [f32; 3],
    /// A level floor at this height: the room is closed below it.
    #[serde(default)]
    pub floor: Option<f32>,
}

/// A passage: a tube of open space along a line of points.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Passage {
    #[serde(default)]
    pub name: String,
    /// The points it runs through, curved between.
    pub points: Vec<[f32; 3]>,
    /// Its radius, the same all the way.
    #[serde(default = "default_radius")]
    pub radius: f32,
    /// A radius at each point, in place of `radius`.
    #[serde(default)]
    pub radii: Vec<f32>,
    /// Its height as a share of its width: under 1 a low bedding plane,
    /// over 1 a tall rift.
    #[serde(default = "one")]
    pub squash: f32,
}

fn default_radius() -> f32 {
    2.0
}

fn one() -> f32 {
    1.0
}

/// Which way a formation grows.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum FormationKind {
    /// Down from the ceiling.
    #[default]
    Stalactite,
    /// Up from the floor.
    Stalagmite,
    /// Both, meeting.
    Column,
}

/// A scatter of formations in a room, or round a point.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Formations {
    /// The room they stand in (its name); or `at` and `within`.
    #[serde(default, rename = "in")]
    pub room: Option<String>,
    #[serde(default)]
    pub at: Option<[f32; 3]>,
    /// Metres round `at` they are scattered over, on the level.
    #[serde(default)]
    pub within: Option<f32>,
    #[serde(default)]
    pub kind: FormationKind,
    /// How many are tried; one whose spot is solid rock is left out.
    #[serde(default = "default_count")]
    pub count: u32,
    /// The shortest and the longest, metres.
    #[serde(default = "default_length")]
    pub length: [f32; 2],
    /// The thinnest and the thickest at the root, metres.
    #[serde(default = "default_thickness")]
    pub radius: [f32; 2],
    /// Its own dice, over the cave's seed.
    #[serde(default)]
    pub seed: u32,
}

fn default_count() -> u32 {
    24
}

fn default_length() -> [f32; 2] {
    [0.6, 2.4]
}

fn default_thickness() -> [f32; 2] {
    [0.12, 0.38]
}

/// A named point, for scripts (`cave_place`).
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub name: String,
    pub position: [f32; 3],
}

impl Recipe {
    /// A recipe from its text, or what is wrong with it.
    pub fn parse(text: &str) -> Result<Recipe, String> {
        let recipe: Recipe = toml::from_str(text).map_err(|e| e.to_string())?;
        recipe.check()?;
        Ok(recipe)
    }

    /// What a recipe that parses can still have wrong: nothing to carve, a
    /// size no mesh can be made at.
    fn check(&self) -> Result<(), String> {
        if self.rooms.is_empty() && self.passages.is_empty() {
            return Err("a cave needs a [[room]] or a [[passage]]".into());
        }
        if !(0.05..=4.0).contains(&self.cave.cell) {
            return Err(format!(
                "cave.cell is {} m; it must be from 0.05 to 4",
                self.cave.cell
            ));
        }
        for room in &self.rooms {
            if room.size.iter().any(|r| *r <= 0.0) {
                return Err(format!("room '{}': every size must be over 0", room.name));
            }
        }
        for passage in &self.passages {
            if passage.points.len() < 2 {
                return Err(format!(
                    "passage '{}' needs two points or more",
                    passage.name
                ));
            }
            if !passage.radii.is_empty() && passage.radii.len() != passage.points.len() {
                return Err(format!(
                    "passage '{}' has {} radii for {} points",
                    passage.name,
                    passage.radii.len(),
                    passage.points.len()
                ));
            }
            if passage.squash <= 0.0 {
                return Err(format!("passage '{}': squash must be over 0", passage.name));
            }
        }
        for scatter in &self.formations {
            let named = scatter.room.as_ref();
            if let Some(name) = named {
                if !self.rooms.iter().any(|r| &r.name == name) {
                    return Err(format!("formations in '{name}': no room has that name"));
                }
            } else if scatter.at.is_none() {
                return Err("formations need `in = \"<room>\"` or `at = [x, y, z]`".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recipe_reads_its_rooms_passages_and_defaults() {
        let recipe = Recipe::parse(
            r#"
            [cave]
            seed = 3
            [[room]]
            name = "a"
            center = [0.0, 0.0, 0.0]
            size = [4.0, 3.0, 4.0]
            [[passage]]
            points = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]]
            [[formations]]
            in = "a"
            kind = "column"
            "#,
        )
        .unwrap();
        assert_eq!(recipe.cave.seed, 3);
        assert_eq!(recipe.cave.cell, 0.4);
        assert_eq!(recipe.passages[0].radius, 2.0);
        assert_eq!(recipe.formations[0].kind, FormationKind::Column);
    }

    #[test]
    fn a_recipe_with_nothing_to_carve_or_a_wrong_name_says_so() {
        assert!(Recipe::parse("[cave]\nseed = 1\n")
            .unwrap_err()
            .contains("needs a [[room]]"));
        let err = Recipe::parse(
            "[[room]]\ncenter=[0.0,0.0,0.0]\nsize=[1.0,1.0,1.0]\n[[formations]]\nin=\"x\"\n",
        )
        .unwrap_err();
        assert!(err.contains("no room has that name"), "{err}");
        assert!(Recipe::parse("[cave]\nsed = 1\n").is_err());
    }
}
