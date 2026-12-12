//! Scatter beside rock (#2280): the Cliffs example (#1988) with an ordinary
//! forest rule added, the one the close-out of epic #1984 measured 10
//! trunks in the slot's walls and 5 in its way with.

use super::*;
use crate::rock::{Grid, Rocks};

/// The rule the close-out added, with `rock_clearance` as given.
fn forest(clearance: Option<f32>) -> ScatterRule {
    let clearance = clearance.map_or(String::new(), |c| format!("rock_clearance = {c}\n"));
    toml::from_str(&format!(
        "name = \"forest\"\nmodel = \"pine\"\ndensity = 0.02\nspacing = 4.0\n\
         slope_max = 1.2\nscale = [0.8, 1.2]\ncollider = {{ radius = 0.25, height = 6.0 }}\n\
         {clearance}"
    ))
    .unwrap()
}

/// The Cliffs as `source::made_from` makes them: baked, the rock placed
/// over the heights, the heights carved.
struct Cliffs {
    spec: TerrainSpec,
    maps: TerrainMaps,
    heightmap: Heightmap,
    config: TerrainConfig,
    rocks: Rocks,
}

const SEED: u64 = 1988;

fn cliffs() -> Cliffs {
    let text = include_str!("../../../../../terrain/examples/cliffs/cliffs.terrain.toml");
    let spec: TerrainSpec = toml::from_str(text).unwrap();
    let maps = crate::bake(&spec, SEED);
    let heights = maps.png_heights();
    let config = TerrainConfig {
        width: spec.geometry.width,
        depth: spec.geometry.depth,
        height_scale: spec.geometry.height_scale,
        ..Default::default()
    };
    let grid = Grid {
        samples: maps.resolution,
        width: config.width,
        depth: config.depth,
        scale: config.height_scale,
    };
    let rocks = grid.place(&spec.rock, SEED, &|i| heights[i]);
    let carved = (0..heights.len())
        .map(|i| grid.carve(&rocks, i, heights[i]))
        .collect();
    let heightmap = Heightmap::from_raw(carved, maps.resolution, maps.resolution);
    Cliffs {
        spec,
        maps,
        heightmap,
        config,
        rocks,
    }
}

impl Cliffs {
    fn place(&self, rule: ScatterRule, rocks: bool) -> Vec<Placement> {
        let mut spec = self.spec.clone();
        spec.scatter = vec![rule];
        place_beside_rock(
            &spec,
            &Tested::bake(&self.maps),
            &self.heightmap,
            &self.config,
            SEED,
            rocks.then_some(&self.rocks),
        )
        .placements
    }
}

/// The convex hull in plan of `points` (x, z), counter-clockwise.
fn hull(mut points: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
    points.sort_by(|a, b| a.partial_cmp(b).unwrap());
    points.dedup();
    let cross = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let mut lower: Vec<[f32; 2]> = Vec::new();
    for &p in &points {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<[f32; 2]> = Vec::new();
    for &p in points.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// Metres from `p` to the segment a..b.
fn to_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (ab, ap) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
    let t = ((ap[0] * ab[0] + ap[1] * ab[1]) / (ab[0] * ab[0] + ab[1] * ab[1])).clamp(0.0, 1.0);
    (ap[0] - t * ab[0]).hypot(ap[1] - t * ab[1])
}

/// Metres in plan from `p` to a convex polygon `poly` (counter-clockwise):
/// 0 inside it.
fn to_polygon(p: [f32; 2], poly: &[[f32; 2]]) -> f32 {
    let n = poly.len();
    let edges = (0..n).map(|i| (poly[i], poly[(i + 1) % n]));
    let inside = edges
        .clone()
        .all(|(a, b)| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) >= 0.0);
    if inside {
        return 0.0;
    }
    edges
        .map(|(a, b)| to_segment(p, a, b))
        .fold(f32::INFINITY, f32::min)
}

/// Every piece's solid in plan: the hull of its corners, its own geometry
/// rather than the box scatter tests.
fn plans(rocks: &Rocks) -> Vec<Vec<[f32; 2]>> {
    rocks
        .pieces
        .iter()
        .map(|piece| hull(piece.points().iter().map(|p| [p[0], p[2]]).collect()))
        .collect()
}

/// Metres from a trunk's middle to the nearest piece's solid, in plan.
fn to_rock(p: &Placement, plans: &[Vec<[f32; 2]>]) -> f32 {
    let at = [p.position[0], p.position[2]];
    plans
        .iter()
        .map(|plan| to_polygon(at, plan))
        .fold(f32::INFINITY, f32::min)
}

/// The slot's way: trunks whose middle is beside its line (between its
/// ends, in plan) within `within` metres of it.
fn in_slot(cliffs: &Cliffs, forest: &[Placement], within: f32) -> usize {
    let slot = cliffs.spec.rock.iter().find(|r| r.name == "slot").unwrap();
    let (w, d) = (cliffs.config.width, cliffs.config.depth);
    let line: Vec<[f32; 2]> = slot
        .points
        .iter()
        .map(|p| [p[0] as f32 * w, p[1] as f32 * d])
        .collect();
    forest
        .iter()
        .filter(|p| {
            let at = [p.position[0], p.position[2]];
            line.windows(2).any(|s| {
                let (a, b) = (s[0], s[1]);
                let ab = [b[0] - a[0], b[1] - a[1]];
                let len2 = ab[0] * ab[0] + ab[1] * ab[1];
                let t = ((at[0] - a[0]) * ab[0] + (at[1] - a[1]) * ab[1]) / len2;
                (0.0..=1.0).contains(&t) && to_segment(at, a, b) < within
            })
        })
        .count()
}

/// #2280's first done-when: on the Cliffs with a forest rule added, no
/// trunk stands within a piece of rock, within `rock_clearance` of one, or
/// in the slot's way. Every placement is measured against every piece's
/// own solid (the hull of its corners in plan), not the box scatter tests.
/// Without the rock the same rule puts trunks in the rock and the slot, so
/// the test bites.
#[test]
fn a_forest_beside_the_cliffs_keeps_off_their_rock() {
    let cliffs = cliffs();
    let plans = plans(&cliffs.rocks);
    assert!(
        plans.len() > 80,
        "the Cliffs place 91 pieces: {}",
        plans.len()
    );
    let rule = forest(None);
    let clearance = rule.rock_clearance;
    assert_eq!(clearance, 2.0, "the default");

    // Without the rock: trunks stand in it and in the slot, as measured
    let blind = cliffs.place(rule.clone(), false);
    let trunk = |p: &Placement| 0.25 * p.scale;
    let in_rock = blind
        .iter()
        .filter(|p| to_rock(p, &plans) < trunk(p))
        .count();
    let slot_way = in_slot(&cliffs, &blind, 3.5);
    assert!(
        in_rock > 0 && slot_way > 0,
        "in rock {in_rock}, in the slot {slot_way}"
    );

    // Beside it: every trunk is the clearance and its radius off every piece
    let forest = cliffs.place(rule, true);
    let mut nearest = f32::INFINITY;
    for p in &forest {
        let off = to_rock(p, &plans) - trunk(p);
        assert!(
            off >= clearance - 1e-3,
            "{} at ({:.1}, {:.1}) is {off:.2} m off the rock",
            p.name,
            p.position[0],
            p.position[2]
        );
        nearest = nearest.min(off);
    }
    // ...and none in the slot's way, or within the clearance of it
    assert_eq!(in_slot(&cliffs, &forest, 3.5 + clearance), 0);
    // The rest of the forest stands: only what's near the rock is gone
    assert!(
        forest.len() > blind.len() * 9 / 10,
        "{} of {}",
        forest.len(),
        blind.len()
    );
    eprintln!(
        "cliffs forest: {} trees blind ({in_rock} in rock, {slot_way} in the slot), \
         {} beside it, nearest {nearest:.2} m off",
        blind.len(),
        forest.len()
    );
}

/// `rock_clearance = 0` lets a tree stand against a face, never in it, nor
/// in the slot's way: the way is the rock's, whatever the clearance.
#[test]
fn a_clearance_of_nothing_lets_a_tree_stand_against_a_face() {
    let cliffs = cliffs();
    let plans = plans(&cliffs.rocks);
    let forest = cliffs.place(forest(Some(0.0)), true);
    let offs: Vec<f32> = forest
        .iter()
        .map(|p| to_rock(p, &plans) - 0.25 * p.scale)
        .collect();
    assert!(offs.iter().all(|&off| off >= -1e-3), "a trunk in the rock");
    let close = offs.iter().filter(|&&off| off < 2.0).count();
    assert!(close > 0, "no tree within 2 m of a face");
    assert_eq!(in_slot(&cliffs, &forest, 3.5), 0);
}

/// A rule's clearance is checked: under 0 is named.
#[test]
fn check_names_a_rock_clearance_under_nothing() {
    let text = "[meta]\nname = \"cliffs\"\n\n[[scatter]]\nname = \"pines\"\nmodel = \"pine\"\n\
                rock_clearance = -1.0\n";
    let (_, issues) = TerrainSpec::parse_checked(text).unwrap();
    assert!(
        issues.iter().any(|i| i.path == "scatter[0].rock_clearance"),
        "{issues:?}"
    );
}
