//! The world's gravity (#1774), from the nearest of four layers: a script's
//! `set_gravity` while the scene plays, the scene's `[physics] gravity`,
//! the project's `[project.physics] gravity`, and Earth's.
//!
//! The scene's entry sets it ([`of_scene`], then
//! [`PhysicsSystem::set_gravity`](crate::PhysicsSystem::set_gravity)); a
//! script's lasts until the next scene, whose [`clear`](crate::PhysicsSystem::clear)
//! makes the world Earth's again before its entry sets it.

/// Earth's gravity, metres a second a second: what a world is made with.
pub const EARTH: [f32; 3] = [0.0, -9.81, 0.0];

/// The scene table that holds a scene's physics settings.
pub const TABLE: &str = "physics";

/// A scene's gravity: its `[physics] gravity`, else the project's, else
/// Earth's. A value that isn't three finite numbers is the scene's
/// diagnostics' to name (`bad-type` against the table's schema, which
/// `flint check` and the load summary say); here it is warned once a scene
/// and passed over for the project's.
pub fn of_scene(project: Option<[f32; 3]>, tables: &toml::Table) -> [f32; 3] {
    let fallback = project.unwrap_or(EARTH);
    let Some(value) = tables.get(TABLE).and_then(|t| t.get("gravity")) else {
        return fallback;
    };
    match read(value) {
        Some(g) => g,
        None => {
            tracing::warn!(
                "[physics] gravity = {value} is not three finite numbers ([x, y, z] in m/s²): \
                 the scene falls at {fallback:?}"
            );
            fallback
        }
    }
}

/// Exactly three finite numbers, integers too.
fn read(value: &toml::Value) -> Option<[f32; 3]> {
    if value.as_array()?.len() != 3 {
        return None;
    }
    flint_core::toml_util::toml_vec3(value).filter(|g| g.iter().all(|v| v.is_finite()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables(text: &str) -> toml::Table {
        text.parse().unwrap()
    }

    #[test]
    fn the_scene_says_over_the_project_and_the_project_over_earth() {
        let moon = tables("[physics]\ngravity = [0, -1.62, 0]\n");
        let none = tables("[scene]\nname = \"x\"\n");
        let mars = Some([0.0, -3.71, 0.0]);
        assert_eq!(of_scene(None, &none), EARTH);
        assert_eq!(of_scene(mars, &none), [0.0, -3.71, 0.0]);
        assert_eq!(of_scene(None, &moon), [0.0, -1.62, 0.0]);
        assert_eq!(of_scene(mars, &moon), [0.0, -1.62, 0.0]);
        // A [physics] table that doesn't say gravity says nothing about it
        assert_eq!(of_scene(mars, &tables("[physics]\n")), [0.0, -3.71, 0.0]);
    }

    #[test]
    fn a_gravity_that_isnt_three_numbers_falls_back_to_the_project() {
        let mars = Some([0.0, -3.71, 0.0]);
        for bad in [
            "gravity = -1.62",
            "gravity = [0, -1.62]",
            "gravity = [0, -1.62, 0, 1]",
            "gravity = [0, \"down\", 0]",
            "gravity = [0, nan, 0]",
        ] {
            let t = tables(&format!("[physics]\n{bad}\n"));
            assert_eq!(of_scene(mars, &t), [0.0, -3.71, 0.0], "{bad}");
        }
    }
}
