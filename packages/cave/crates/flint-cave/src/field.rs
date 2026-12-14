//! A cave as a signed distance field: [`Field::distance`] is about how many
//! metres a point is from the wall, negative in the open and positive in
//! the rock.
//!
//! The open space is the smooth union of the recipe's rooms (ellipsoids)
//! and passages (tubes along curved lines of points). The rock's character
//! is then added to the distance: a slow wander, a finer roughness, and
//! beds that stand proud as ledges. Formations are cones of rock taken back
//! out of the open space, each rooted where a ray up (or down) from its
//! spot meets the wall.

use crate::noise;
use crate::recipe::{FormationKind, Recipe, Rock};

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn len(a: V3) -> f32 {
    dot(a, a).sqrt()
}

/// The smaller of two distances, rounded where they meet over `k` metres.
fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
    if k <= 0.0 {
        return a.min(b);
    }
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}

/// The larger of two, the same way.
fn smooth_max(a: f32, b: f32, k: f32) -> f32 {
    -smooth_min(-a, -b, k)
}

/// One opening of the cave.
#[derive(Clone, Debug)]
enum Opening {
    Room {
        center: V3,
        size: V3,
        floor: Option<f32>,
    },
    /// A stretch of a passage: from `a` (radius `ra`) to `b` (radius `rb`),
    /// its height `squash` of its width.
    Tube {
        a: V3,
        b: V3,
        ra: f32,
        rb: f32,
        squash: f32,
    },
}

impl Opening {
    /// A sphere that holds it: its middle and radius.
    fn ball(&self) -> (V3, f32) {
        match *self {
            Opening::Room { center, size, .. } => (center, size[0].max(size[1]).max(size[2])),
            Opening::Tube {
                a,
                b,
                ra,
                rb,
                squash,
            } => {
                let mid = [
                    (a[0] + b[0]) * 0.5,
                    (a[1] + b[1]) * 0.5,
                    (a[2] + b[2]) * 0.5,
                ];
                (mid, len(sub(a, b)) * 0.5 + ra.max(rb) * squash.max(1.0))
            }
        }
    }

    fn distance(&self, p: V3) -> f32 {
        match *self {
            Opening::Room {
                center,
                size,
                floor,
            } => {
                // An ellipsoid's distance, near enough (Quilez): exact on
                // the surface, a bound away from it
                let q = sub(p, center);
                let k0 = len([q[0] / size[0], q[1] / size[1], q[2] / size[2]]);
                let k1 = len([
                    q[0] / (size[0] * size[0]),
                    q[1] / (size[1] * size[1]),
                    q[2] / (size[2] * size[2]),
                ]);
                let d = if k1 > 1e-6 {
                    k0 * (k0 - 1.0) / k1
                } else {
                    -size[0].min(size[1]).min(size[2])
                };
                match floor {
                    Some(y) => d.max(y - p[1]),
                    None => d,
                }
            }
            Opening::Tube {
                a,
                b,
                ra,
                rb,
                squash,
            } => {
                // Measured in a space where the tube is round: heights
                // stretched by 1 / squash. Scaled back by the smaller of
                // the two so the distance never overstates
                let s = 1.0 / squash;
                let (p, a, b) = (
                    [p[0], p[1] * s, p[2]],
                    [a[0], a[1] * s, a[2]],
                    [b[0], b[1] * s, b[2]],
                );
                let ab = sub(b, a);
                let t = (dot(sub(p, a), ab) / dot(ab, ab).max(1e-9)).clamp(0.0, 1.0);
                let on = [a[0] + ab[0] * t, a[1] + ab[1] * t, a[2] + ab[2] * t];
                (len(sub(p, on)) - (ra + (rb - ra) * t)) * squash.min(1.0)
            }
        }
    }
}

/// A formation: a cone of rock from its root on the wall to its tip.
#[derive(Clone, Debug)]
struct Cone {
    root: V3,
    tip: V3,
    radius: f32,
    /// Its own lumps
    seed: u32,
}

impl Cone {
    /// Metres from its surface, negative inside it.
    fn distance(&self, p: V3) -> f32 {
        let ab = sub(self.tip, self.root);
        let t = (dot(sub(p, self.root), ab) / dot(ab, ab).max(1e-9)).clamp(0.0, 1.0);
        let on = [
            self.root[0] + ab[0] * t,
            self.root[1] + ab[1] * t,
            self.root[2] + ab[2] * t,
        ];
        // Thick at the root, a blunt point at the tip, lumpy along the way
        let taper = 1.0 - t;
        let lump = 1.0 + 0.22 * noise::value3([t * 5.0, self.root[0], self.root[2]], self.seed);
        len(sub(p, on)) - (0.04 + self.radius * taper * taper.sqrt() * lump)
    }
}

/// The cones, found by where they stand: a grid on the level, each cell
/// listing the cones that reach into it.
#[derive(Clone, Debug, Default)]
struct ConeGrid {
    cones: Vec<Cone>,
    origin: [f32; 2],
    cell: f32,
    size: [usize; 2],
    cells: Vec<Vec<u32>>,
}

/// How far a cone's rock blends into the wall round its root.
const CONE_BLEND: f32 = 0.35;

impl ConeGrid {
    fn new(cones: Vec<Cone>) -> Self {
        if cones.is_empty() {
            return Self::default();
        }
        let cell = 2.0;
        let reach = |c: &Cone| c.radius * 1.3 + CONE_BLEND + 0.1;
        let mut lo = [f32::MAX; 2];
        let mut hi = [f32::MIN; 2];
        for c in &cones {
            let r = reach(c);
            for p in [c.root, c.tip] {
                lo = [lo[0].min(p[0] - r), lo[1].min(p[2] - r)];
                hi = [hi[0].max(p[0] + r), hi[1].max(p[2] + r)];
            }
        }
        let size = [
            ((hi[0] - lo[0]) / cell).ceil().max(1.0) as usize,
            ((hi[1] - lo[1]) / cell).ceil().max(1.0) as usize,
        ];
        let mut cells = vec![Vec::new(); size[0] * size[1]];
        for (i, c) in cones.iter().enumerate() {
            let r = reach(c);
            let x0 = ((c.root[0].min(c.tip[0]) - r - lo[0]) / cell)
                .floor()
                .max(0.0) as usize;
            let x1 =
                (((c.root[0].max(c.tip[0]) + r - lo[0]) / cell).floor() as usize).min(size[0] - 1);
            let z0 = ((c.root[2].min(c.tip[2]) - r - lo[1]) / cell)
                .floor()
                .max(0.0) as usize;
            let z1 =
                (((c.root[2].max(c.tip[2]) + r - lo[1]) / cell).floor() as usize).min(size[1] - 1);
            for z in z0..=z1 {
                for x in x0..=x1 {
                    cells[z * size[0] + x].push(i as u32);
                }
            }
        }
        Self {
            cones,
            origin: lo,
            cell,
            size,
            cells,
        }
    }

    /// The cones that may reach `p`.
    fn near(&self, p: V3) -> &[u32] {
        if self.cells.is_empty() {
            return &[];
        }
        let x = ((p[0] - self.origin[0]) / self.cell).floor();
        let z = ((p[2] - self.origin[1]) / self.cell).floor();
        if x < 0.0 || z < 0.0 || x as usize >= self.size[0] || z as usize >= self.size[1] {
            return &[];
        }
        &self.cells[z as usize * self.size[0] + x as usize]
    }
}

/// A cave's field, made once from its recipe.
#[derive(Clone, Debug)]
pub struct Field {
    openings: Vec<Opening>,
    /// Each opening's holding sphere, beside it
    balls: Vec<(V3, f32)>,
    cones: ConeGrid,
    rock: Rock,
    seed: u32,
    blend: f32,
    /// The box every wall is inside: its low and high corners.
    pub bounds: (V3, V3),
    /// Nothing is meshed above this height.
    pub open_above: Option<f32>,
    /// The named points: each room's middle, each passage's ends, and the
    /// recipe's own places.
    pub places: Vec<(String, V3)>,
}

/// A passage's points with a curve through them: every stretch cut into
/// pieces about `step` metres long (Catmull-Rom), each with its radius.
fn curved(points: &[V3], radii: &[f32], step: f32) -> Vec<(V3, f32)> {
    let n = points.len();
    let at = |i: isize| points[i.clamp(0, n as isize - 1) as usize];
    let mut out = Vec::new();
    for i in 0..n - 1 {
        let (p0, p1, p2, p3) = (
            at(i as isize - 1),
            at(i as isize),
            at(i as isize + 1),
            at(i as isize + 2),
        );
        let pieces = (len(sub(p2, p1)) / step).ceil().max(1.0) as usize;
        for s in 0..pieces {
            let t = s as f32 / pieces as f32;
            let (t2, t3) = (t * t, t * t * t);
            let mut p = [0.0; 3];
            for (a, slot) in p.iter_mut().enumerate() {
                *slot = 0.5
                    * ((2.0 * p1[a])
                        + (-p0[a] + p2[a]) * t
                        + (2.0 * p0[a] - 5.0 * p1[a] + 4.0 * p2[a] - p3[a]) * t2
                        + (-p0[a] + 3.0 * p1[a] - 3.0 * p2[a] + p3[a]) * t3);
            }
            out.push((p, radii[i] + (radii[i + 1] - radii[i]) * t));
        }
    }
    out.push((points[n - 1], radii[n - 1]));
    out
}

impl Field {
    /// The field of a recipe.
    pub fn new(recipe: &Recipe) -> Field {
        let mut openings = Vec::new();
        let mut places = Vec::new();
        for room in &recipe.rooms {
            openings.push(Opening::Room {
                center: room.center,
                size: room.size,
                floor: room.floor,
            });
            if !room.name.is_empty() {
                places.push((room.name.clone(), room.center));
            }
        }
        for passage in &recipe.passages {
            let radii: Vec<f32> = if passage.radii.is_empty() {
                vec![passage.radius; passage.points.len()]
            } else {
                passage.radii.clone()
            };
            let line = curved(&passage.points, &radii, 1.5);
            for pair in line.windows(2) {
                openings.push(Opening::Tube {
                    a: pair[0].0,
                    b: pair[1].0,
                    ra: pair[0].1,
                    rb: pair[1].1,
                    squash: passage.squash,
                });
            }
            if !passage.name.is_empty() {
                places.push((passage.name.clone(), passage.points[0]));
                places.push((
                    format!("{}_end", passage.name),
                    *passage.points.last().unwrap(),
                ));
            }
        }
        for place in &recipe.places {
            places.push((place.name.clone(), place.position));
        }

        let rock = recipe.rock.clone();
        let wander = rock.warp.abs() + rock.detail.abs() + rock.strata.abs();
        let pad = recipe.cave.blend.max(0.0) + wander + recipe.cave.cell * 3.0;
        let balls: Vec<(V3, f32)> = openings.iter().map(Opening::ball).collect();
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        for (c, r) in &balls {
            for a in 0..3 {
                lo[a] = lo[a].min(c[a] - r - pad);
                hi[a] = hi[a].max(c[a] + r + pad);
            }
        }
        if let Some(top) = recipe.cave.open_above {
            hi[1] = hi[1].min(top);
        }

        let mut field = Field {
            openings,
            balls,
            cones: ConeGrid::default(),
            rock,
            seed: recipe.cave.seed,
            blend: recipe.cave.blend.max(0.0),
            bounds: (lo, hi),
            open_above: recipe.cave.open_above,
            places,
        };
        field.cones = ConeGrid::new(field.grow_formations(recipe));
        field
    }

    /// The recipe's formations, each rooted where a ray from its spot
    /// meets the wall (the wall before any formation).
    fn grow_formations(&self, recipe: &Recipe) -> Vec<Cone> {
        let mut cones = Vec::new();
        for (s, scatter) in recipe.formations.iter().enumerate() {
            let (center, spread) = match &scatter.room {
                Some(name) => {
                    let room = recipe.rooms.iter().find(|r| &r.name == name).unwrap();
                    (room.center, [room.size[0] * 0.92, room.size[2] * 0.92])
                }
                None => {
                    let within = scatter.within.unwrap_or(4.0);
                    (scatter.at.unwrap_or_default(), [within, within])
                }
            };
            let seed = self
                .seed
                .wrapping_mul(977)
                .wrapping_add(scatter.seed.wrapping_mul(31))
                .wrapping_add(s as u32 * 7919);
            for i in 0..scatter.count as i32 {
                // A spot in the disc, even over its area
                let angle = noise::dice(i, 1, 0, seed) * std::f32::consts::TAU;
                let out = noise::dice(i, 2, 0, seed).sqrt();
                let x = center[0] + angle.cos() * out * spread[0];
                let z = center[2] + angle.sin() * out * spread[1];
                let length = scatter.length[0]
                    + (scatter.length[1] - scatter.length[0]) * noise::dice(i, 3, 0, seed).powi(2);
                let radius = scatter.radius[0]
                    + (scatter.radius[1] - scatter.radius[0]) * noise::dice(i, 4, 0, seed);
                let Some(start) = self.open_height(x, center[1], z) else {
                    continue;
                };
                let lumps = seed.wrapping_add(i as u32 * 13);
                let up = self.wall_along([x, start, z], 1.0);
                let down = self.wall_along([x, start, z], -1.0);
                let (Some(ceiling), Some(floor)) = (up, down) else {
                    continue;
                };
                let gap = ceiling - floor;
                // Rooted a little into the rock, so its base blends
                let sink = 0.25;
                match scatter.kind {
                    FormationKind::Stalactite => {
                        let l = length.min(gap * 0.7);
                        cones.push(Cone {
                            root: [x, ceiling + sink, z],
                            tip: [x, ceiling - l, z],
                            radius,
                            seed: lumps,
                        });
                    }
                    FormationKind::Stalagmite => {
                        let l = (length * 0.7).min(gap * 0.6);
                        cones.push(Cone {
                            root: [x, floor - sink, z],
                            tip: [x, floor + l, z],
                            radius: radius * 1.3,
                            seed: lumps,
                        });
                    }
                    FormationKind::Column => {
                        // Two that pass each other in the middle
                        let meet = floor + gap * (0.35 + 0.3 * noise::dice(i, 5, 0, seed));
                        cones.push(Cone {
                            root: [x, ceiling + sink, z],
                            tip: [x, meet - gap * 0.2, z],
                            radius: radius * 1.5,
                            seed: lumps,
                        });
                        cones.push(Cone {
                            root: [x, floor - sink, z],
                            tip: [x, meet + gap * 0.2, z],
                            radius: radius * 1.7,
                            seed: lumps.wrapping_add(1),
                        });
                    }
                }
            }
        }
        cones
    }

    /// A height at (x, z) that is in the open, looked for from `y`: `y`
    /// itself, else the nearest of a few steps above and below.
    fn open_height(&self, x: f32, y: f32, z: f32) -> Option<f32> {
        (0..24)
            .map(|i| y + (i as f32 * 0.5) * if i % 2 == 0 { 1.0 } else { -1.0 })
            .find(|&h| self.wall_distance([x, h, z]) < -0.3)
    }

    /// The height at which a ray from `p` (in the open) straight up
    /// (`dir` 1) or down (-1) meets the wall, within 60 m.
    fn wall_along(&self, p: V3, dir: f32) -> Option<f32> {
        let step = 0.25;
        let mut y = p[1];
        for _ in 0..240 {
            let next = y + dir * step;
            if self.wall_distance([p[0], next, p[2]]) >= 0.0 {
                // Halve the step onto the wall
                let (mut open, mut rock) = (y, next);
                for _ in 0..8 {
                    let mid = (open + rock) * 0.5;
                    if self.wall_distance([p[0], mid, p[2]]) >= 0.0 {
                        rock = mid;
                    } else {
                        open = mid;
                    }
                }
                return Some((open + rock) * 0.5);
            }
            y = next;
        }
        None
    }

    /// The smooth openings alone: the cave before its rock has character.
    fn openings_distance(&self, p: V3) -> f32 {
        let mut d = f32::MAX;
        for (opening, (center, radius)) in self.openings.iter().zip(&self.balls) {
            // An opening this far off can't change the answer
            if len(sub(p, *center)) - radius > d + self.blend {
                continue;
            }
            d = smooth_min(d, opening.distance(p), self.blend);
        }
        d
    }

    /// How far the rock's character moves the wall at `p`, metres toward
    /// the open.
    fn character(&self, p: V3) -> f32 {
        let r = &self.rock;
        let mut d = 0.0;
        if r.warp != 0.0 {
            let s = 1.0 / r.scale.max(0.01);
            d += r.warp * noise::fbm3([p[0] * s, p[1] * s, p[2] * s], self.seed, 3);
        }
        if r.detail != 0.0 {
            let s = 1.0 / r.detail_scale.max(0.01);
            d += r.detail * noise::fbm3([p[0] * s, p[1] * s, p[2] * s], self.seed ^ 0x5bd1, 2);
        }
        if r.strata != 0.0 {
            // Beds a little off the level, each a rounded step
            let s = 1.0 / (r.scale.max(0.01) * 1.6);
            let tilt =
                0.7 * noise::value3([p[0] * s, p[1] * s * 0.3, p[2] * s], self.seed ^ 0x9e37);
            let bed = p[1] / r.strata_height.max(0.01) + tilt;
            let saw = (bed - bed.floor() - 0.5).abs() * 2.0;
            d += r.strata * (saw * saw * (3.0 - 2.0 * saw) - 0.5);
        }
        d
    }

    /// The wall before any formation: openings and character.
    fn wall_distance(&self, p: V3) -> f32 {
        let open = self.openings_distance(p);
        // Far from the wall its exact place doesn't matter
        if open.abs() > self.reach() + 1.0 {
            return open;
        }
        open + self.character(p)
    }

    /// The most the rock's character can move the wall, metres.
    pub fn reach(&self) -> f32 {
        self.rock.warp.abs() + self.rock.detail.abs() + self.rock.strata.abs() * 0.5
    }

    /// Metres to the wall at `p`: negative in the open, positive in rock.
    pub fn distance(&self, p: V3) -> f32 {
        let mut d = self.wall_distance(p);
        for &i in self.cones.near(p) {
            let cone = self.cones.cones[i as usize].distance(p);
            d = smooth_max(d, -cone, CONE_BLEND);
        }
        d
    }

    /// How much of a formation `p` is: 1 on a stalactite, 0 on plain wall.
    pub fn formation(&self, p: V3) -> f32 {
        let mut nearest = f32::MAX;
        for &i in self.cones.near(p) {
            nearest = nearest.min(self.cones.cones[i as usize].distance(p));
        }
        (1.0 - nearest / 0.3).clamp(0.0, 1.0)
    }

    /// The way the distance grows at `p` (toward the rock), unit length;
    /// straight up where the field is flat.
    pub fn gradient(&self, p: V3) -> V3 {
        let e = 0.06;
        let g = [
            self.distance([p[0] + e, p[1], p[2]]) - self.distance([p[0] - e, p[1], p[2]]),
            self.distance([p[0], p[1] + e, p[2]]) - self.distance([p[0], p[1] - e, p[2]]),
            self.distance([p[0], p[1], p[2] + e]) - self.distance([p[0], p[1], p[2] - e]),
        ];
        let l = len(g);
        if l > 1e-9 {
            [g[0] / l, g[1] / l, g[2] / l]
        } else {
            [0.0, 1.0, 0.0]
        }
    }

    /// How many formations stand in the cave.
    pub fn formations(&self) -> usize {
        self.cones.cones.len()
    }

    /// A named place's position.
    pub fn place(&self, name: &str) -> Option<V3> {
        self.places.iter().find(|(n, _)| n == name).map(|(_, p)| *p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_rooms() -> Recipe {
        Recipe::parse(
            r#"
            [cave]
            seed = 5
            [[room]]
            name = "a"
            center = [0.0, 0.0, 0.0]
            size = [6.0, 4.0, 6.0]
            [[room]]
            name = "b"
            center = [30.0, -5.0, 0.0]
            size = [5.0, 4.0, 5.0]
            [[passage]]
            name = "way"
            points = [[0.0, 0.0, 0.0], [15.0, -1.0, 4.0], [30.0, -5.0, 0.0]]
            radius = 1.8
            [[formations]]
            in = "a"
            count = 30
            "#,
        )
        .unwrap()
    }

    #[test]
    fn the_rooms_and_the_way_between_are_open_and_the_rock_is_not() {
        let field = Field::new(&two_rooms());
        assert!(field.distance([0.0, -1.0, 0.0]) < -1.0, "room a's middle");
        assert!(field.distance([30.0, -5.0, 0.0]) < -1.0, "room b's middle");
        assert!(
            field.distance([15.0, -1.0, 4.0]) < 0.0,
            "the passage's bend"
        );
        assert!(field.distance([15.0, 12.0, -20.0]) > 5.0, "solid rock");
        let (lo, hi) = field.bounds;
        assert!(lo[0] < -6.0 && hi[0] > 35.0);
    }

    #[test]
    fn formations_stand_in_their_room_and_fill_part_of_it() {
        let recipe = two_rooms();
        let field = Field::new(&recipe);
        assert!(field.formations() > 10, "{} grew", field.formations());
        let mut bare = recipe.clone();
        bare.formations.clear();
        let plain = Field::new(&bare);
        // Somewhere in room a a point that was open is now rock
        let mut filled = 0;
        for i in 0..4000 {
            let p = [
                noise::dice(i, 0, 0, 1) * 10.0 - 5.0,
                noise::dice(i, 1, 0, 1) * 6.0 - 3.0,
                noise::dice(i, 2, 0, 1) * 10.0 - 5.0,
            ];
            if plain.distance(p) < 0.0 && field.distance(p) > 0.0 {
                filled += 1;
                assert!(field.formation(p) > 0.5);
            }
        }
        assert!(filled > 0, "no formation took any open space");
        assert_eq!(field.place("way_end"), Some([30.0, -5.0, 0.0]));
    }

    #[test]
    fn the_gradient_points_from_the_open_into_the_rock() {
        // Smooth rock: a wall with character leans every way at once
        let mut recipe = two_rooms();
        recipe.formations.clear();
        recipe.rock = Rock {
            warp: 0.0,
            detail: 0.0,
            strata: 0.0,
            ..Rock::default()
        };
        let field = Field::new(&recipe);
        // Near room a's east wall the rock is to the east
        let g = field.gradient([5.0, 0.0, 0.0]);
        assert!(g[0] > 0.5, "{g:?}");
    }
}
