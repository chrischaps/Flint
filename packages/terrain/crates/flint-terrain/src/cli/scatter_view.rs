//! Where each scatter rule grows, over the editor's ground (#2277).
//!
//! The editor draws no trees, so a stand's radius or a route's gap moved in
//! the Scatter section changed nothing on screen until a scene loaded the
//! recipe. This overlay is the rule's placements as a scene plants them
//! ([`scatter::place_beside_rock`] over the editor's bake at its seed), a dot a tree in
//! the rule's colour, painted over the view through the host's
//! [`Editor::overlay`](flint_viewer::host::Editor::overlay). A dot the
//! ground hides from the camera isn't painted, so a ridge's far side reads
//! as the view does. It is off by default (`--show-scatter`, G, or the
//! section's box), and an editor that paints nothing over its view gets no
//! egui pass in a still: with it off, the still is the bare view, byte for
//! byte.

use crate::scatter::{self, Scattered, Tested};
use crate::spec::TerrainSpec;
use crate::{Heightmap, TerrainConfig, TerrainMaps};
use flint_render::Camera;
use std::time::Instant;

/// Each rule's colour, by its index in the recipe (wrapping past the last):
/// saturated enough to read on snow, grass and rock alike, each ringed
/// darker.
pub(super) const RULE_COLOURS: [[u8; 3]; 6] = [
    [240, 138, 52], // ember
    [36, 186, 176], // teal
    [218, 80, 166], // magenta
    [84, 122, 236], // cobalt
    [230, 200, 60], // gold
    [146, 206, 70], // lime
];

/// Rule `rule`'s colour.
pub(super) fn colour_of(rule: usize) -> egui::Color32 {
    let [r, g, b] = RULE_COLOURS[rule % RULE_COLOURS.len()];
    egui::Color32::from_rgb(r, g, b)
}

/// A dot's radius on the ground as a share of its rule's `spacing` (times
/// the placement's scale): about a crown, so a stand at its spacing reads
/// as a canopy and a sparse forest as specks. Held to [`DOT_METRES`].
const DOT_SHARE: f32 = 0.3;
/// The most and least a dot spans on the ground, metres.
const DOT_METRES: [f32; 2] = [0.25, 3.0];
/// The most and least a dot spans on screen, points: never lost, never a
/// blot over a near tree.
const DOT_POINTS: [f32; 2] = [1.6, 7.0];
/// How far over the drawn ground a dot sits, metres: enough that the
/// ground's own triangles never hide it.
const LIFT: f32 = 0.3;

/// The most steps the walk toward the camera takes a dot: past it the
/// steps lengthen (8 m a step across the Mountain's 2 km).
const MOST_STEPS: usize = 256;

/// The overlay's state: whether it is shown, the placements while they
/// still hold (`None` once an edit, a bake or a sculpt moved them), and the
/// dots last drawn, kept while nothing they were made from moved.
#[derive(Default)]
pub(super) struct ScatterView {
    pub shown: bool,
    placed: Option<Placed>,
    /// Bumped whenever the placements or the ground move
    rev: u64,
    dots: Option<(DotsKey, Vec<Dot>)>,
}

/// What a frame's dots were made from: the camera's matrix, the screen and
/// [`ScatterView::rev`].
#[derive(Debug, Clone, Copy, PartialEq)]
struct DotsKey {
    view: [[f32; 4]; 4],
    size: [f32; 2],
    rev: u64,
}

/// The placements of every rule, as a scene plants them.
pub(super) struct Placed {
    pub scattered: Scattered,
    /// Each rule's count, by index.
    pub counts: Vec<usize>,
    /// How long [`scatter::place_beside_rock`] took, ms.
    pub took_ms: f64,
}

impl ScatterView {
    pub fn new(shown: bool) -> Self {
        Self {
            shown,
            ..Self::default()
        }
    }

    /// The placements no longer hold: they are made again the next time
    /// they are asked for.
    pub fn stale(&mut self) {
        self.placed = None;
        self.rev += 1;
    }

    /// The ground moved under the placements (a sculpt's stroke, under
    /// way): the dots stand on it again, the placements kept.
    pub fn ground_moved(&mut self) {
        self.rev += 1;
    }

    /// The dots of the placements through `camera` over `ground` on a
    /// screen of `size`: [`dots`], kept until the camera, the screen, the
    /// placements or the ground move.
    pub fn dots(
        &mut self,
        spec: &TerrainSpec,
        ground: &Ground<'_>,
        camera: &Camera,
        size: egui::Vec2,
    ) -> &[Dot] {
        let key = DotsKey {
            view: camera.view_projection_matrix(),
            size: [size.x, size.y],
            rev: self.rev,
        };
        let fresh = self.dots.as_ref().is_some_and(|(k, _)| *k == key);
        if !fresh {
            let made = match &self.placed {
                Some(placed) => dots(&placed.scattered, spec, ground, camera, size),
                None => Vec::new(),
            };
            self.dots = Some((key, made));
        }
        self.dots.as_ref().map_or(&[], |(_, d)| d.as_slice())
    }

    /// The placements, made now if they were stale; `None` while the
    /// overlay is hidden or there is no bake yet.
    pub fn placed(
        &mut self,
        spec: &TerrainSpec,
        maps: Option<&TerrainMaps>,
        heights: &[f32],
        config: &TerrainConfig,
        seed: u64,
    ) -> Option<&Placed> {
        if !self.shown {
            return None;
        }
        if self.placed.is_none() {
            let maps = maps?;
            self.placed = Some(place(spec, maps, heights, config, seed));
        }
        self.placed.as_ref()
    }

    /// The placements as last made, without making them.
    pub fn last(&self) -> Option<&Placed> {
        self.placed.as_ref()
    }
}

/// Every rule's placements over the bake `maps` at `seed`, standing on
/// `heights` (the drawn heights, `resolution`² of them): `scatter::place_beside_rock`,
/// as a scene made from the recipe alone calls it (`scatter::placed`:
/// `Tested::bake`, the PNG-quantized heights, the recipe's size, its rock).
pub(super) fn place(
    spec: &TerrainSpec,
    maps: &TerrainMaps,
    heights: &[f32],
    config: &TerrainConfig,
    seed: u64,
) -> Placed {
    let start = Instant::now();
    let res = maps.resolution;
    let scattered = if heights.len() == (res * res) as usize {
        let drawn = Heightmap::from_raw(heights.to_vec(), res, res);
        // The recipe's rock, placed as a scene places it (`source::rocks_of`
        // over the PNG heights at the recipe's size), so the dots keep off
        // it as the scene's trees do (#2280)
        let rocks = (!spec.rock.is_empty()).then(|| {
            crate::rock::Grid {
                samples: res,
                width: config.width,
                depth: config.depth,
                scale: config.height_scale,
            }
            .place(&spec.rock, seed, &|i| heights[i])
        });
        scatter::place_beside_rock(
            spec,
            &Tested::bake(maps),
            &drawn,
            config,
            seed,
            rocks.as_ref(),
        )
    } else {
        Scattered::default()
    };
    let mut counts = vec![0; spec.scatter.len()];
    for p in &scattered.placements {
        if let Some(c) = counts.get_mut(p.rule) {
            *c += 1;
        }
    }
    Placed {
        scattered,
        counts,
        took_ms: start.elapsed().as_secs_f64() * 1000.0,
    }
}

/// The drawn ground the dots stand on and hide behind: the editor's heights
/// (which a sculpt moves) at the terrain's size, its corner at the origin.
pub(super) struct Ground<'a> {
    pub heights: &'a [f32],
    pub resolution: u32,
    pub width: f32,
    pub depth: f32,
    pub height_scale: f32,
}

impl Ground<'_> {
    /// The ground's height at world (x, z), metres; `None` off the map.
    pub(super) fn at(&self, x: f32, z: f32) -> Option<f32> {
        let res = self.resolution as usize;
        if res < 2 || self.heights.len() < res * res {
            return None;
        }
        let (u, v) = (x / self.width, z / self.depth);
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return None;
        }
        // `Heightmap::sample`'s bilinear, over the slice
        let (fx, fz) = (u * (res - 1) as f32, v * (res - 1) as f32);
        let (x0, z0) = ((fx as usize).min(res - 2), (fz as usize).min(res - 2));
        let (tx, tz) = (fx - x0 as f32, fz - z0 as f32);
        let h = |c: usize, r: usize| self.heights[r * res + c];
        let near = h(x0, z0) * (1.0 - tx) + h(x0 + 1, z0) * tx;
        let far = h(x0, z0 + 1) * (1.0 - tx) + h(x0 + 1, z0 + 1) * tx;
        Some((near * (1.0 - tz) + far * tz) * self.height_scale)
    }

    /// The highest the ground reaches, metres.
    pub(super) fn top(&self) -> f32 {
        self.heights.iter().copied().fold(0.0, f32::max) * self.height_scale
    }

    /// The ground's cell, metres.
    pub(super) fn cell(&self) -> f32 {
        let cells = self.resolution.saturating_sub(1).max(1) as f32;
        (self.width / cells)
            .min(self.depth / cells)
            .max(f32::EPSILON)
    }

    /// Whether `eye` sees `point` over the ground: the segment between them
    /// walked a cell and a half at a time from the point (at most
    /// [`MOST_STEPS`]), until it rises over the ground's top or leaves the
    /// map, and never under the ground.
    pub(super) fn sees(&self, eye: [f32; 3], point: [f32; 3], top: f32) -> bool {
        let d = [eye[0] - point[0], eye[1] - point[1], eye[2] - point[2]];
        let across = (d[0] * d[0] + d[2] * d[2]).sqrt();
        let step = self.cell() * 1.5;
        let steps = ((across / step).ceil() as usize).clamp(1, MOST_STEPS);
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let q = [
                point[0] + d[0] * t,
                point[1] + d[1] * t,
                point[2] + d[2] * t,
            ];
            if q[1] > top {
                return true;
            }
            match self.at(q[0], q[2]) {
                Some(h) if q[1] < h - 0.05 => return false,
                Some(_) => {}
                None => return true,
            }
        }
        true
    }
}

/// `p` through `camera` onto a screen of `size` points: the point and its
/// depth (clip w), or `None` behind the camera or off the screen.
pub(super) fn project(camera: &Camera, size: egui::Vec2, p: [f32; 3]) -> Option<(egui::Pos2, f32)> {
    let m = camera.view_projection_matrix();
    let clip = |row: usize| m[0][row] * p[0] + m[1][row] * p[1] + m[2][row] * p[2] + m[3][row];
    let w = clip(3);
    if w <= 1e-3 {
        return None;
    }
    let (x, y, z) = (clip(0) / w, clip(1) / w, clip(2) / w);
    // Past the far plane the ground isn't drawn, so neither is its tree
    if !(-1.05..=1.05).contains(&x) || !(-1.05..=1.05).contains(&y) || !(0.0..=1.0).contains(&z) {
        return None;
    }
    Some((
        egui::pos2((x + 1.0) * 0.5 * size.x, (1.0 - y) * 0.5 * size.y),
        w,
    ))
}

/// A dot on the screen: where, how big, which rule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Dot {
    pub at: egui::Pos2,
    pub radius: f32,
    pub rule: usize,
}

/// The dots `placed` makes through `camera` over `ground` on a screen of
/// `size` points: each placement the camera sees, farthest first (so a
/// near dot is painted over a far one).
pub(super) fn dots(
    placed: &Scattered,
    spec: &TerrainSpec,
    ground: &Ground<'_>,
    camera: &Camera,
    size: egui::Vec2,
) -> Vec<Dot> {
    let eye = camera.position_array();
    let top = ground.top();
    // Points a metre at one unit of depth: the projection's vertical scale
    let focal = camera.projection_matrix()[1][1] * size.y * 0.5;
    let mut out: Vec<(f32, Dot)> = Vec::new();
    for p in &placed.placements {
        let [x, _, z] = p.position;
        let Some(h) = ground.at(x, z) else { continue };
        let point = [x, h + LIFT, z];
        let Some((at, w)) = project(camera, size, point) else {
            continue;
        };
        if !ground.sees(eye, point, top) {
            continue;
        }
        let spacing = spec.scatter.get(p.rule).map_or(1.0, |r| r.spacing);
        let metres = (DOT_SHARE * spacing * p.scale).clamp(DOT_METRES[0], DOT_METRES[1]);
        let radius = (metres * focal / w).clamp(DOT_POINTS[0], DOT_POINTS[1]);
        out.push((
            w,
            Dot {
                at,
                radius,
                rule: p.rule,
            },
        ));
    }
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    out.into_iter().map(|(_, d)| d).collect()
}

/// Paint `dots` and a legend of `placed`'s rules (each colour, name and
/// count) with `painter`, over a screen of `rect`.
pub(super) fn paint(
    painter: &egui::Painter,
    rect: egui::Rect,
    dots: &[Dot],
    spec: &TerrainSpec,
    placed: &Placed,
) {
    for d in dots {
        let fill = colour_of(d.rule);
        let ring = egui::Color32::from_rgb(fill.r() / 3, fill.g() / 3, fill.b() / 3);
        painter.circle(
            rect.min + d.at.to_vec2(),
            d.radius,
            fill,
            egui::Stroke::new((d.radius * 0.28).clamp(0.6, 1.4), ring),
        );
    }
    legend(painter, rect, spec, placed);
}

/// Each rule's swatch, name and count, in the screen's lower left.
fn legend(painter: &egui::Painter, rect: egui::Rect, spec: &TerrainSpec, placed: &Placed) {
    if spec.scatter.is_empty() {
        return;
    }
    let font = egui::FontId::proportional(13.0);
    let ink = egui::Color32::from_rgb(236, 238, 242);
    let rows: Vec<_> = spec
        .scatter
        .iter()
        .enumerate()
        .map(|(i, rule)| {
            let count = placed.counts.get(i).copied().unwrap_or(0);
            let text = format!("{}  {count}", rule.name);
            (i, painter.layout_no_wrap(text, font.clone(), ink))
        })
        .collect();
    let (pad, line, swatch) = (8.0, 18.0, 5.0);
    let text_w = rows.iter().map(|(_, g)| g.size().x).fold(0.0, f32::max);
    let size = egui::vec2(
        pad * 2.0 + swatch * 2.0 + 8.0 + text_w,
        pad * 2.0 + line * rows.len() as f32 - 4.0,
    );
    let frame = egui::Rect::from_min_size(
        egui::pos2(rect.min.x + 12.0, rect.max.y - 12.0 - size.y),
        size,
    );
    painter.rect_filled(
        frame,
        6.0,
        egui::Color32::from_rgba_unmultiplied(18, 22, 28, 200),
    );
    for (row, (i, galley)) in rows.into_iter().enumerate() {
        let y = frame.min.y + pad + line * row as f32;
        let centre = egui::pos2(frame.min.x + pad + swatch, y + line * 0.5 - 2.0);
        let fill = colour_of(i);
        painter.circle(
            centre,
            swatch,
            fill,
            egui::Stroke::new(
                1.0,
                egui::Color32::from_rgb(fill.r() / 3, fill.g() / 3, fill.b() / 3),
            ),
        );
        let at = egui::pos2(
            centre.x + swatch + 8.0,
            y + (line - 4.0 - galley.size().y) * 0.5,
        );
        painter.galley(at, galley, ink);
    }
}

/// What `--render` prints after the still: each rule's count, and how long
/// the placing took.
pub(super) fn note(spec: &TerrainSpec, placed: &Placed) -> String {
    let rules: Vec<String> = spec
        .scatter
        .iter()
        .enumerate()
        .map(|(i, r)| format!("{} {}", r.name, placed.counts.get(i).copied().unwrap_or(0)))
        .collect();
    format!(
        "scatter: {} (placed in {:.0} ms)",
        if rules.is_empty() {
            "no rule".to_string()
        } else {
            rules.join(", ")
        },
        placed.took_ms
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rock::Grid;

    /// The Cliffs example (#1988) with #2280's close-out forest rule: the
    /// overlay's dots keep off the rock as a scene's trees do, so no dot
    /// stands where the scene plants no tree.
    #[test]
    fn the_overlays_trees_keep_off_the_rock_as_a_scenes_do() {
        const SEED: u64 = 1988;
        let text = include_str!("../../../../../terrain/examples/cliffs/cliffs.terrain.toml");
        let mut spec: TerrainSpec = toml::from_str(text).unwrap();
        spec.scatter = vec![toml::from_str(
            "name = \"forest\"\nmodel = \"pine\"\ndensity = 0.02\nspacing = 4.0\n\
                 slope_max = 1.2\nscale = [0.8, 1.2]\n\
                 collider = { radius = 0.25, height = 6.0 }\n",
        )
        .unwrap()];
        let maps = crate::bake(&spec, SEED);
        let heights = maps.png_heights();
        let config = TerrainConfig {
            width: spec.geometry.width,
            depth: spec.geometry.depth,
            height_scale: spec.geometry.height_scale,
            ..Default::default()
        };
        let placed = place(&spec, &maps, &heights, &config, SEED);
        let rocks = Grid {
            samples: maps.resolution,
            width: config.width,
            depth: config.depth,
            scale: config.height_scale,
        }
        .place(&spec.rock, SEED, &|i| heights[i]);
        let drawn = Heightmap::from_raw(heights.clone(), maps.resolution, maps.resolution);
        let blind = scatter::place(&spec, &Tested::bake(&maps), &drawn, &config, SEED);

        let near = |p: &scatter::Placement| rocks.keeps(p.position[0], p.position[2], 2.0);
        assert!(
            blind.placements.iter().filter(|p| near(p)).count() > 10,
            "the recipe plants trees in its rock when blind to it"
        );
        let inside = placed
            .scattered
            .placements
            .iter()
            .filter(|p| near(p))
            .count();
        assert_eq!(inside, 0, "{inside} dots stand within 2 m of a rock piece");
        assert!(
            placed.counts[0] > 500,
            "the forest still grows: {:?}",
            placed.counts
        );
    }
}
