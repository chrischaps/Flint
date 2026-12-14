//! One bake of a recipe, shared by everything that asks for it.
//!
//! The render feature draws the bake's chunks, the subsystem stands its
//! collider in the physics world, and the script module asks its field how
//! far the wall is. Each finds the cave by its recipe's path; the first to
//! ask bakes it and the rest are handed the same [`Baked`]. A recipe whose
//! text has changed is baked again.

use crate::field::Field;
use crate::nets::{self, Chunk, Detail};
use crate::recipe::{Look, Recipe};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

/// A cave, made: its field, its drawn wall and its collider's.
#[derive(Debug)]
pub struct Baked {
    pub field: Field,
    /// The drawn wall, a chunk at a time.
    pub chunks: Vec<Chunk>,
    /// The collider's wall: positions, and triangles whose faces look into
    /// the open.
    pub collider: (Vec<[f32; 3]>, Vec<[u32; 3]>),
    pub look: Look,
}

impl Baked {
    /// A recipe, baked.
    pub fn of(recipe: &Recipe) -> Baked {
        let field = Field::new(recipe);
        let chunks = nets::mesh(&field, recipe.cave.cell, Detail::Drawn);
        let coarse = recipe.cave.collider_cell.unwrap_or(recipe.cave.cell * 2.0);
        let collider = nets::merged(&nets::mesh(&field, coarse, Detail::Shape));
        Baked {
            field,
            chunks,
            collider,
            look: recipe.look.clone(),
        }
    }

    /// The drawn wall's triangles.
    pub fn triangles(&self) -> usize {
        self.chunks.iter().map(|c| c.indices.len() / 3).sum()
    }
}

/// The bakes kept: each recipe's path, its text's fingerprint and its bake.
type Kept = HashMap<String, (u64, Arc<Baked>)>;

fn kept() -> &'static Mutex<Kept> {
    static KEPT: OnceLock<Mutex<Kept>> = OnceLock::new();
    KEPT.get_or_init(Default::default)
}

/// FNV-1a over a recipe's text.
fn fingerprint(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The bake of the recipe at `path`: the one kept when its text is what
/// was baked, else a new one. An error names what is wrong with the file.
pub fn of_file(path: &Path) -> Result<Arc<Baked>, String> {
    let name = path.to_string_lossy().replace('\\', "/");
    let text = flint_core::vfs::read_to_string(path).map_err(|e| format!("{name}: {e}"))?;
    let mark = fingerprint(&text);
    if let Some((kept_mark, baked)) = kept().lock().unwrap().get(&name) {
        if *kept_mark == mark {
            return Ok(baked.clone());
        }
    }
    let recipe = Recipe::parse(&text).map_err(|e| format!("{name}: {e}"))?;
    let started = web_time::Instant::now();
    let baked = Arc::new(Baked::of(&recipe));
    tracing::info!(
        "Cave '{name}': {} triangles in {} chunks, {} formations, a collider of {} triangles, baked in {:.2} s",
        baked.triangles(),
        baked.chunks.len(),
        baked.field.formations(),
        baked.collider.1.len(),
        started.elapsed().as_secs_f32()
    );
    kept().lock().unwrap().insert(name, (mark, baked.clone()));
    Ok(baked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bake_has_a_drawn_wall_and_a_coarser_collider() {
        let recipe = Recipe::parse(
            r#"
            [cave]
            cell = 0.5
            [[room]]
            center = [0.0, 0.0, 0.0]
            size = [7.0, 5.0, 7.0]
            "#,
        )
        .unwrap();
        let baked = Baked::of(&recipe);
        assert!(baked.triangles() > 2000);
        let collider = baked.collider.1.len();
        assert!(collider > 300 && collider < baked.triangles() / 2);
        assert!(baked
            .chunks
            .iter()
            .all(|c| c.normals.len() == c.positions.len() && c.shade.len() == c.positions.len()));
    }
}
