//! Rock set into the terrain (#1988, ADR 0146): cliffs, ledges, slots and
//! fins a heightfield can't draw.
//!
//! A recipe's `[[rock]]` rule lays convex pieces of rock along a line of
//! map points (the points its `line` falloff draws the slot or the shelf
//! with), on one side of it facing it, on both (a slot), or astride it (a
//! fin). Each piece is a block cut by a few planes (a sloped top, chamfered
//! edges, fractures), so its faces are flat and crisp, and its face toward
//! the line stays one plane from below the ground to `straight` metres up:
//! a skier sliding along the foot of a wall meets one face, piece after
//! piece, never a corner. Pieces are cut a segment of the line at a time,
//! each face `offset` metres from its segment, and where the line turns
//! into the rock the pieces either side are trimmed to each other's face:
//! a crease, never a step, and never nearer the line than `offset`, so a
//! slot written `offset = 3.5` measures 7 m between its rocks.
//!
//! The ground stays the heightfield: the floor a skier stands on is never
//! rock. Under a piece the heights are lowered to its top ([`Rocks::carve`]);
//! in front of a face they rise in a bank of snow against its foot, and
//! within a cell and a half behind the face they are the bank's height
//! there, so the cells across a face neither rise into it nor drop.
//! The carve is a function of a point and its height, so a range's tiles
//! carve their shared samples alike.
//!
//! Placed after the bake, as scatter is ([`crate::source::made_from`]):
//! `flint gen`'s heightmap is the land before its rocks.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

type V3 = [f32; 3];

/// One `[[rock]]` rule: pieces of rock along a line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RockRule {
    /// The rule's name: its seed, and its pieces' names
    /// (`<terrain>__rock_<name>_<n>`).
    pub name: String,
    /// The line the rock follows, as `[u, v]` map points in order (u along
    /// +X, v along +Z, 0 to 1 over the terrain): a `line` falloff's own.
    #[serde(default)]
    pub points: Vec<[f64; 2]>,
    /// Which side of the line the rock stands on, facing it.
    #[serde(default)]
    pub side: RockSide,
    /// Metres from the line to the rock's face: half a slot's width. A
    /// fin's faces are this far either side of the line.
    #[serde(default = "default_offset")]
    pub offset: f32,
    /// How high the face stands, in metres above the ground at its foot
    /// (`from = "foot"`), or above the ground on the line (`from = "line"`:
    /// 0 is a lip flush with a shelf, over a drop).
    #[serde(default = "default_height")]
    pub height: f32,
    #[serde(default)]
    pub from: RockFrom,
    /// How far each piece reaches back from its face, in metres.
    #[serde(default = "default_depth")]
    pub depth: f32,
    /// Each piece's length along the line, in metres.
    #[serde(default = "default_piece")]
    pub piece: f32,
    /// How far under the lowest ground beneath it a piece reaches.
    #[serde(default = "default_sink")]
    pub sink: f32,
    /// How far up its face the snow banks against it, in metres (0: none).
    #[serde(default = "default_bank")]
    pub bank: f32,
    /// How far out from the face the bank reaches.
    #[serde(default = "default_bank_width")]
    pub bank_width: f32,
    /// How high the face stays one plane, in metres over its foot: the
    /// band a skier slides along. Above it the face falls back, broken.
    #[serde(default = "default_straight")]
    pub straight: f32,
    /// The rock's colour, sRGB: what its face averages to (#2281).
    #[serde(default = "default_color")]
    pub color: [f32; 3],
    /// How much snow its ledges hold: 0 bare, 1 every ledge white. The
    /// snow lies by how much a face looks up, more toward the back of a
    /// ledge than at its lip and more high on a piece, in patches.
    #[serde(default = "default_snow")]
    pub snow: f32,
    #[serde(default = "default_rock_roughness")]
    pub roughness: f32,
    /// How thick the rock's beds are (#2281), a scale of the drawn
    /// texture's: 1 is beds 0.25 to 2.2 m thick, 2 twice that. The beds
    /// lie at the same heights in every rule, so a slot's two walls and a
    /// wall and its lip show the same strata.
    #[serde(default = "default_strata")]
    pub strata: f32,
    /// How steeply the beds tilt along the line, in degrees: rising going
    /// from its first point to its last, falling if under 0.
    #[serde(default)]
    pub dip: f32,
    /// The share of a band's runs of pieces with a roof jutting out over
    /// the face, 0 to 1 (#2281): always above `straight` (and a metre and
    /// a half more), so the band a skier slides along is one plane still.
    /// A fin has none, nor a line's ends, nor a band with no room for one.
    #[serde(default = "default_overhang")]
    pub overhang: f32,
    /// A static collider on each piece: its hull. `false`: drawn only.
    #[serde(default = "default_true")]
    pub collider: bool,
}

/// Which side of its line a rule's rock stands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RockSide {
    /// Left of the line, going from its first point to its last.
    #[default]
    Left,
    Right,
    /// Both: a slot between two walls.
    Both,
    /// Astride the line: a blade with a face each side.
    Fin,
}

/// What a rule's `height` is measured from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RockFrom {
    /// The ground at the foot of the face.
    #[default]
    Foot,
    /// The ground on the line: a ledge's lip at the shelf's height.
    Line,
}

fn default_offset() -> f32 {
    0.0
}
fn default_height() -> f32 {
    8.0
}
fn default_depth() -> f32 {
    4.0
}
fn default_piece() -> f32 {
    5.0
}
fn default_sink() -> f32 {
    1.5
}
fn default_bank() -> f32 {
    0.3
}
fn default_bank_width() -> f32 {
    2.5
}
fn default_straight() -> f32 {
    2.0
}
fn default_color() -> [f32; 3] {
    [0.42, 0.42, 0.45]
}
fn default_snow() -> f32 {
    0.7
}
fn default_rock_roughness() -> f32 {
    0.85
}
fn default_true() -> bool {
    true
}
fn default_strata() -> f32 {
    1.0
}
fn default_overhang() -> f32 {
    0.4
}

/// What's wrong with a rule, said before it is placed: an empty list is a
/// rule that places.
pub fn rule_issues(rule: &RockRule) -> Vec<String> {
    let mut issues = Vec::new();
    if rule.name.is_empty() {
        issues.push("a rock rule needs a name: it seeds and names its pieces".into());
    }
    if rule.points.len() < 2 {
        issues.push(format!(
            "rock '{}' has {} point(s): a line needs two",
            rule.name,
            rule.points.len()
        ));
    }
    for (key, value) in [
        ("piece", rule.piece),
        ("depth", rule.depth),
        ("bank_width", rule.bank_width),
        ("strata", rule.strata),
    ] {
        if value.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
            issues.push(format!(
                "rock '{}': `{key}` must be over 0, not {value}",
                rule.name
            ));
        }
    }
    if rule.offset < 0.0 || (rule.side == RockSide::Fin && rule.offset <= 0.0) {
        issues.push(format!(
            "rock '{}': `offset` {} is {}",
            rule.name,
            rule.offset,
            if rule.side == RockSide::Fin {
                "a fin's half thickness, which must be over 0"
            } else {
                "under 0"
            }
        ));
    }
    if !(0.0..=1.0).contains(&rule.overhang) {
        issues.push(format!(
            "rock '{}': `overhang` {} is a share, 0 to 1",
            rule.name, rule.overhang
        ));
    }
    if rule.dip.is_nan() || rule.dip.abs() > 45.0 {
        issues.push(format!(
            "rock '{}': `dip` {} is past 45 degrees either way",
            rule.name, rule.dip
        ));
    }
    issues
}

/// The terrain a rule's rock is set into: its size and its ground before
/// any rock, in metres, the corner at the origin (a range's, for a tile).
pub struct Ground<'a> {
    pub width: f32,
    pub depth: f32,
    /// Metres between samples: what a face's near band is measured in.
    pub cell: f32,
    /// The height at world (x, z) from the corner, in metres.
    pub height: &'a dyn Fn(f32, f32) -> f32,
}

/// Samples of the ground along a piece's face, from one end to the other.
const FOOT_SAMPLES: usize = 5;

/// Lowered this far under a piece's top, so its top face wins the depth
/// test against the ground it was set into.
const UNDER_TOP: f32 = 0.05;

/// One piece of rock: a convex solid, its faces wound counter-clockwise
/// seen from outside, in the terrain's frame (metres from its corner).
#[derive(Debug, Clone)]
pub struct Piece {
    /// Its rule's index in the recipe's `[[rock]]`.
    pub rule: usize,
    /// Its place in its rule's line.
    pub index: usize,
    /// The faces, each a convex polygon.
    pub faces: Vec<Vec<V3>>,
    /// Its frame: the foot of its face's middle, along the line and away
    /// from it (in plan).
    origin: [f32; 2],
    along: [f32; 2],
    out: [f32; 2],
    /// Half its length, metres back from the face, and whether it is a fin
    /// (a face at each side).
    half: f32,
    depth: f32,
    fin: bool,
    /// Metres from its line to its face: the way in front of it (a slot's
    /// half, a shelf), which scatter keeps off (#2280). 0 for a fin, whose
    /// line is inside it.
    way: f32,
    /// Its cut planes in its own frame (x along, y up, z out): n . p <= d.
    planes: Vec<(V3, f32)>,
    /// The ground at the foot of its face, end to end ([`FOOT_SAMPLES`]).
    foot: [f32; FOOT_SAMPLES],
    /// The ground at the foot of a fin's other face.
    back_foot: [f32; FOOT_SAMPLES],
    bank: f32,
    bank_width: f32,
    /// A shade of its rule's colour, its own (linear).
    tint: V3,
    /// How far along its rule's line its middle is, metres: what the beds'
    /// dip is measured along.
    arc: f32,
    /// Its nominal top, metres: how high on the piece a ledge is.
    top: f32,
    /// A roof jutting over the face (#2281): it stands on the piece below
    /// it, so the ground isn't carved for it.
    roof: bool,
}

/// A run of triangles to draw, three corners each, flat: positions,
/// normals, colours (linear RGB, and alpha) and texture coordinates in
/// metres of the texture's ([`RockMesh`] says which).
#[derive(Debug, Clone, Default)]
pub struct MeshPart {
    pub positions: Vec<V3>,
    pub normals: Vec<V3>,
    pub colors: Vec<[f32; 4]>,
    pub uvs: Vec<[f32; 2]>,
}

impl MeshPart {
    fn push(&mut self, p: V3, n: V3, c: [f32; 4], uv: [f32; 2]) {
        self.positions.push(p);
        self.normals.push(n);
        self.colors.push(c);
        self.uvs.push(uv);
    }

    /// Its triangles.
    pub fn triangles(&self) -> usize {
        self.positions.len() / 3
    }
}

/// How far the snow lies proud of the rock it covers, metres.
const SNOW_LIFT: f32 = 0.03;
/// The snow's cells, metres a side: where its share is read again.
const SNOW_CELL: f32 = 0.75;
/// The share of snow its edge lies at.
const SNOW_EDGE: f32 = 0.5;

impl Piece {
    /// Whether it is a roof over a face (#2281), standing on the pieces
    /// below it, not on the ground.
    pub fn is_roof(&self) -> bool {
        self.roof
    }

    /// Its corners, each once: the hull a collider is made of.
    pub fn points(&self) -> Vec<V3> {
        let mut points: Vec<V3> = Vec::new();
        for face in &self.faces {
            for p in face {
                if !points.iter().any(|q| dist2(*p, *q) < 1e-6) {
                    points.push(*p);
                }
            }
        }
        points
    }

    /// The middle of its corners.
    pub fn centre(&self) -> V3 {
        let points = self.points();
        let n = points.len().max(1) as f32;
        let sum = points.iter().fold([0.0; 3], |s, p| add(s, *p));
        scale(sum, 1.0 / n)
    }

    /// Its faces as its rule's mesh draws them (#2281): each into `rock`,
    /// flat, its colour the piece's shade and its texture laid by the face
    /// itself ([`Piece::face_uv`]); and where a face looks up, the snow on
    /// it into `snow`, a skin lying [`SNOW_LIFT`] proud of it. The face is
    /// cut in [`SNOW_CELL`] squares of the world's plan, its share of snow
    /// ([`Piece::snow_at`]) read at each corner, and each triangle kept
    /// where that share, straight across it, is past [`SNOW_EDGE`]: so the
    /// snow's edge is ragged, and the mesh draws it opaque, with no texture
    /// to cut it.
    pub fn mesh(&self, rule: &RockRule, rock: &mut MeshPart, snow: &mut MeshPart) {
        for face in &self.faces {
            let n = newell(face);
            // Undersides sit in shade; each face a grain of its own
            let shade = if n[1] < -0.2 { 0.75 } else { 1.0 };
            let c = scale(self.tint, (0.95 + 0.1 * face_hash(face)) * shade);
            let colour = [c[0], c[1], c[2], 1.0];
            for i in 1..face.len() - 1 {
                for p in [face[0], face[i], face[i + 1]] {
                    rock.push(p, n, colour, self.face_uv(rule, n, p));
                }
            }
            if n[1] <= 0.3 || rule.snow <= 0.0 {
                continue;
            }
            let (low, high) = face
                .iter()
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(l, h), p| {
                    (l.min(p[1]), h.max(p[1]))
                });
            for cell in snow_cells(face) {
                let shares: Vec<f32> = cell
                    .iter()
                    .map(|&p| self.snow_at(rule, p, n, low, high))
                    .collect();
                if shares.iter().all(|&s| s < SNOW_EDGE) {
                    continue;
                }
                // Each triangle of the cell where its share, read straight
                // across it, is past the edge: a ragged line a cell at a time
                for i in 1..cell.len() - 1 {
                    let tri = [
                        (cell[0], shares[0]),
                        (cell[i], shares[i]),
                        (cell[i + 1], shares[i + 1]),
                    ];
                    let lying = over_edge(&tri);
                    for k in 1..lying.len().saturating_sub(1) {
                        for (p, s) in [lying[0], lying[k], lying[k + 1]] {
                            // Deeper snow whiter; at its edge a little blue
                            let deep = ((s - SNOW_EDGE) / 0.3).clamp(0.0, 1.0);
                            let white = 0.82 + 0.18 * deep;
                            snow.push(
                                add(p, scale(n, SNOW_LIFT)),
                                n,
                                [0.9 * white, 0.93 * white, white, 1.0],
                                [p[0], p[2]],
                            );
                        }
                    }
                }
            }
        }
    }

    /// Where on the rock's texture `p`, on a face with normal `n`, lies, in
    /// metres of the texture at `strata = 1`: a face's own triplanar pick
    /// (it is flat, so it needs no blend). A face that looks up or down
    /// takes the plan; any other is unrolled along its level line, `v` down
    /// its height, so a bed is one height all along a wall and in every
    /// rule, tilted by `dip` along the line.
    fn face_uv(&self, rule: &RockRule, n: V3, p: V3) -> [f32; 2] {
        let strata = rule.strata.max(1e-3);
        if n[1].abs() > 0.75 {
            return [p[0] / strata, p[2] / strata];
        }
        let level = normalize([n[2], 0.0, -n[0]]);
        let along = self.arc
            + (p[0] - self.origin[0]) * self.along[0]
            + (p[2] - self.origin[1]) * self.along[1];
        let rise = rule.dip.to_radians().tan() * along;
        [dot(p, level) / strata, -(p[1] - rise) / strata]
    }

    /// How much snow lies at `p` on a face with normal `n` reaching from
    /// `low` to `high` metres, 0 to 1: as much as the face looks up, more
    /// toward its upper edge (the back of a ledge, against the rock above)
    /// than at its lip, more high on the piece than low, in patches a few
    /// metres across that are the world's, so neighbours agree.
    fn snow_at(&self, rule: &RockRule, p: V3, n: V3, low: f32, high: f32) -> f32 {
        let up = smoothstep(0.4, 0.85, n[1]);
        let foot = self.foot.iter().sum::<f32>() / FOOT_SAMPLES as f32;
        let on_piece = ((p[1] - foot) / (self.top - foot).max(0.5)).clamp(0.0, 1.0);
        let back = if high - low > 0.3 {
            0.55 + 0.45 * (p[1] - low) / (high - low)
        } else {
            1.0
        };
        let patch = 0.45 * (patchy(p[0] / 3.0, p[2] / 3.0) - 0.5)
            + 0.2 * (patchy(p[0] / 0.9 + 17.0, p[2] / 0.9) - 0.5);
        (rule.snow.clamp(0.0, 1.0) * up * (0.8 + 0.3 * on_piece) * back + patch).clamp(0.0, 1.0)
    }

    /// (along, out) of world (x, z) in its frame.
    fn local(&self, x: f32, z: f32) -> (f32, f32) {
        let d = [x - self.origin[0], z - self.origin[1]];
        (
            d[0] * self.along[0] + d[1] * self.along[1],
            d[0] * self.out[0] + d[1] * self.out[1],
        )
    }

    fn foot_at(foot: &[f32; FOOT_SAMPLES], half: f32, a: f32) -> f32 {
        let f = ((a + half) / (2.0 * half)).clamp(0.0, 1.0) * (FOOT_SAMPLES - 1) as f32;
        let i = (f as usize).min(FOOT_SAMPLES - 2);
        let t = f - i as f32;
        foot[i] * (1.0 - t) + foot[i + 1] * t
    }

    /// The top of the solid over (a, o) in its frame: the least of its
    /// upward planes.
    fn top_at(&self, a: f32, o: f32) -> f32 {
        let mut top = f32::INFINITY;
        for (n, d) in &self.planes {
            if n[1] > 1e-4 {
                top = top.min((d - n[0] * a - n[2] * o) / n[1]);
            }
        }
        top
    }

    /// Metres in plan from world (x, z) to the ground the piece keeps
    /// (#2280): what it stands on, and in front of a wall's face the way
    /// back to its line. 0 within it. Its box in its own frame, which every
    /// cut only takes from, so never further than its solid.
    fn kept_from(&self, x: f32, z: f32) -> f32 {
        let (a, o) = self.local(x, z);
        let past_a = (a.abs() - self.half).max(0.0);
        let past_o = (-self.way - o).max(o - self.depth).max(0.0);
        past_a.hypot(past_o)
    }

    /// Whether the solid stands over (a, o), tested just above the ground
    /// (or just under its top, where that is lower).
    fn over(&self, a: f32, o: f32) -> bool {
        if a.abs() > self.half || o < 0.0 || o > self.depth {
            return false;
        }
        let top = self.top_at(a, o);
        let y = (Self::foot_at(&self.foot, self.half, a) + 0.3).min(top - UNDER_TOP);
        self.planes
            .iter()
            .all(|(n, d)| n[0] * a + n[1] * y + n[2] * o <= d + 1e-4)
    }
}

/// A recipe's rock, placed over its ground: every rule's pieces, and an
/// index of where they stand for the carve.
#[derive(Debug, Clone, Default)]
pub struct Rocks {
    pub pieces: Vec<Piece>,
    /// What a rule said wrong, each a line.
    pub issues: Vec<String>,
    /// Metres between the ground's samples.
    cell: f32,
    /// Pieces by `GRID` square of what they reach (their banks included).
    grid: HashMap<(i32, i32), Vec<u32>>,
    /// Pieces by `GRID` square of the ground they keep ([`Piece::kept_from`]).
    kept: HashMap<(i32, i32), Vec<u32>>,
}

/// The carve's index's square, in metres.
const GRID: f32 = 16.0;

impl Rocks {
    /// Whether there is no rock.
    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// The pieces of rule `rule`.
    pub fn of_rule(&self, rule: usize) -> impl Iterator<Item = &Piece> {
        self.pieces.iter().filter(move |p| p.rule == rule)
    }

    /// Whether something standing at world (x, z) from the terrain's
    /// corner is within `margin` metres, in plan, of ground the rock keeps
    /// (#2280): a piece, or the way between a wall's line and its face (a
    /// slot, a shelf). What scatter keeps its trunks off.
    pub fn keeps(&self, x: f32, z: f32, margin: f32) -> bool {
        let margin = margin.max(0.0);
        let square = |v: f32| (v / GRID).floor() as i32;
        (square(z - margin)..=square(z + margin)).any(|gz| {
            (square(x - margin)..=square(x + margin)).any(|gx| {
                self.kept.get(&(gx, gz)).is_some_and(|near| {
                    near.iter()
                        .any(|&i| self.pieces[i as usize].kept_from(x, z) <= margin)
                })
            })
        })
    }

    /// The height at world (x, z) from the terrain's corner once its rock
    /// is set in, from `h`, the height there before (metres): under a
    /// piece, at most its top (and the floor at its face, near the face);
    /// in front of a face, banked up against it. Elsewhere `h`.
    pub fn carve(&self, x: f32, z: f32, h: f32) -> f32 {
        let key = ((x / GRID).floor() as i32, (z / GRID).floor() as i32);
        let Some(near) = self.grid.get(&key) else {
            return h;
        };
        let near_face = 1.5 * self.cell;
        let mut raise = 0.0f32;
        let mut cap = f32::INFINITY;
        for &i in near {
            let piece = &self.pieces[i as usize];
            let (a, o) = piece.local(x, z);
            if piece.over(a, o) {
                // Under the rock, under its top; within a cell and a half of
                // a face, no higher than the snow banked against it, carried
                // on flat into the rock: so the cells across the face slope
                // neither up into it (a hillside behind) nor down (a bank
                // dropping to the foot), and a body sliding along the face
                // rolls on level snow
                let mut target = piece.top_at(a, o) - UNDER_TOP;
                if o < near_face {
                    target = target.min(Piece::foot_at(&piece.foot, piece.half, a) + piece.bank);
                    raise = raise.max(piece.bank);
                }
                if piece.fin && o > piece.depth - near_face {
                    target =
                        target.min(Piece::foot_at(&piece.back_foot, piece.half, a) + piece.bank);
                    raise = raise.max(piece.bank);
                }
                cap = cap.min(target);
                continue;
            }
            // The bank: a snowdrift against the face, easing out to nothing
            let w = piece.bank_width;
            let gap = if o < 0.0 {
                -o
            } else if piece.fin && o > piece.depth {
                o - piece.depth
            } else {
                continue;
            };
            if piece.bank <= 0.0 || gap >= w {
                continue;
            }
            let past_end = (a.abs() - piece.half).max(0.0);
            if past_end >= w {
                continue;
            }
            let across = (1.0 - gap / w).powi(2);
            let along = (1.0 - past_end / w).powi(2);
            raise = raise.max(piece.bank * across * along);
        }
        (h + raise).min(cap)
    }
}

/// One rule's rock as a mesh to draw: every piece a terrain spawned, in its
/// frame, each face flat ([`Piece::mesh`]), in two parts.
#[derive(Debug, Clone)]
pub struct RockMesh {
    /// The runtime mesh's name, its entity's `model.asset`
    /// (`<terrain>__rocks_<rule>`).
    pub name: String,
    /// The rock: its colour the rule's, shaded, alpha 1; its texture
    /// coordinates in metres of a rock texture repeating every
    /// `flint_pixels::rock::ROCK_METRES`.
    pub rock: MeshPart,
    /// The snow on its ledges: opaque, white where it lies deep and a
    /// little blue at its edge; its coordinates the plan's metres.
    pub snow: MeshPart,
    pub roughness: f32,
}

impl RockMesh {
    /// Its triangles, both parts.
    pub fn triangles(&self) -> usize {
        self.rock.triangles() + self.snow.triangles()
    }
}

/// What [`spawn`] made.
#[derive(Debug, Default)]
pub struct Spawned {
    /// The pieces spawned, each an entity with its hull for a collider.
    pub pieces: usize,
    /// A mesh a rule, for a host with a renderer to upload by its name.
    pub meshes: Vec<RockMesh>,
    /// Names already taken, so left out.
    pub taken_names: Vec<String>,
}

/// Spawn a terrain's rock as its children: each piece `keep` keeps (by its
/// centre, in the terrain's frame) an entity `<terrain>__rock_<rule>_<n>`
/// at its centre with a static body whose collider is its hull (unless the
/// rule says `collider = false`), and each rule an entity
/// `<terrain>__rocks_<rule>` drawing the runtime mesh of the same name,
/// returned for the host to upload. Their names start as scatter's do, so
/// a rebake's despawn takes them too. A rule's mesh entity already
/// standing is left as it is and not returned again.
pub fn spawn(
    world: &mut flint_ecs::FlintWorld,
    terrain: flint_core::EntityId,
    terrain_name: &str,
    rules: &[RockRule],
    rocks: &Rocks,
    keep: &dyn Fn(V3) -> bool,
) -> Spawned {
    spawn_parts(world, terrain, terrain_name, rules, rocks, keep, true).0
}

/// [`spawn`], and the pieces' entities in the rules' and pieces' order:
/// what a streamed tile despawns when it goes (#2279). With `pieces` false
/// only the meshes: a streamed tile the bind left out draws its rock from
/// the load, and its pieces come with it, when the meshes already stand.
pub fn spawn_parts(
    world: &mut flint_ecs::FlintWorld,
    terrain: flint_core::EntityId,
    terrain_name: &str,
    rules: &[RockRule],
    rocks: &Rocks,
    keep: &dyn Fn(V3) -> bool,
    pieces: bool,
) -> (Spawned, Vec<flint_core::EntityId>) {
    use flint_core::components as comp;
    let floats =
        |v: V3| toml::Value::Array(v.iter().map(|&c| toml::Value::Float(c as f64)).collect());
    let table = |pairs: Vec<(&str, toml::Value)>| {
        toml::Value::Table(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    };
    let mut spawned = Spawned::default();
    let mut piece_ids = Vec::new();
    for (r, rule) in rules.iter().enumerate() {
        let (mut rock, mut snow) = (MeshPart::default(), MeshPart::default());
        for piece in rocks.of_rule(r) {
            let centre = piece.centre();
            if !keep(centre) {
                continue;
            }
            piece.mesh(rule, &mut rock, &mut snow);
            if !pieces {
                continue;
            }
            let name = format!("{terrain_name}__rock_{}_{}", rule.name, piece.index);
            let Ok(id) = world.spawn(&name) else {
                spawned.taken_names.push(name);
                continue;
            };
            let _ = world.set_parent(id, terrain);
            let _ = world.set_component(
                id,
                comp::TRANSFORM,
                table(vec![("position", floats(centre))]),
            );
            if rule.collider {
                // Its hull about its centre, to the millimetre
                let points = piece
                    .points()
                    .into_iter()
                    .map(|p| floats(sub(p, centre).map(|c| (c * 1000.0).round() / 1000.0)))
                    .collect();
                let _ = world.set_component(
                    id,
                    "rigidbody",
                    table(vec![("body_type", toml::Value::String("static".into()))]),
                );
                let _ = world.set_component(
                    id,
                    "collider",
                    table(vec![
                        ("shape", toml::Value::String("convex".into())),
                        ("points", toml::Value::Array(points)),
                    ]),
                );
            }
            spawned.pieces += 1;
            piece_ids.push(id);
        }
        if rock.positions.is_empty() {
            continue;
        }
        let name = format!("{terrain_name}__rocks_{}", rule.name);
        let standing = world.get_id(&name).is_some_and(|id| {
            world.get_parent(id) == Some(terrain)
                && world.view(id, comp::MODEL).str("asset", "") == name
        });
        if standing {
            continue;
        }
        let Ok(id) = world.spawn(&name) else {
            spawned.taken_names.push(name);
            continue;
        };
        let _ = world.set_parent(id, terrain);
        let _ = world.set_component(
            id,
            comp::TRANSFORM,
            table(vec![("position", floats([0.0; 3]))]),
        );
        let _ = world.set_component(
            id,
            comp::MODEL,
            table(vec![
                ("asset", toml::Value::String(name.clone())),
                ("runtime", toml::Value::Boolean(true)),
            ]),
        );
        spawned.meshes.push(RockMesh {
            name,
            rock,
            snow,
            roughness: rule.roughness,
        });
    }
    (spawned, piece_ids)
}

/// Whether a piece whose centre is `c` (in the terrain's frame: a range's,
/// for a tile) is `made`'s to spawn: every piece for a terrain drawn
/// whole; for a tile, those on its `[start, end)`, the range's outer edges
/// its own past them, so each piece is one tile's, wherever the tiles are
/// made (the bind, a streamed tile's arrival).
pub fn on_its_tile(made: &crate::source::MadeTerrain, c: V3) -> bool {
    let Some(tile) = &made.tile else {
        return true;
    };
    let tiles = made
        .recipe
        .as_ref()
        .map_or(1, |r| r.source.spec.geometry.tiles())
        .max(1);
    let within = |v: f32, start: f32, size: f32| {
        let k = (start / size).round() as u32;
        (k == 0 || v >= start) && (k + 1 >= tiles || v < start + size)
    };
    within(c[0], tile.offset[0], made.config.width)
        && within(c[2], tile.offset[1], made.config.depth)
}

/// What of a terrain's rock a child's name is, by `rules`: the part of
/// the name after `<terrain>__`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RockPart {
    /// `rock_<rule>_<n>`: a piece, its collider.
    Piece,
    /// `rocks_<rule>`: a rule's mesh.
    Mesh,
}

/// Whether `suffix` (a terrain's child's name after `<terrain>__`) names
/// one of `rules`' pieces or meshes, and which: `None` for anything else,
/// a tree among them. Read by the rules' own names, so a scatter rule
/// called `rocks` (`rocks_3_4`) is a tree, not rock; a streamed tile keeps
/// its rock apart from its trees by it (#2279).
pub fn part_of(rules: &[RockRule], suffix: &str) -> Option<RockPart> {
    if let Some(rule) = suffix.strip_prefix("rocks_") {
        if rules.iter().any(|r| r.name == rule) {
            return Some(RockPart::Mesh);
        }
    }
    let rest = suffix.strip_prefix("rock_")?;
    rules
        .iter()
        .any(|r| {
            rest.strip_prefix(r.name.as_str())
                .and_then(|n| n.strip_prefix('_'))
                .is_some_and(|n| n.parse::<u32>().is_ok())
        })
        .then_some(RockPart::Piece)
}

/// A square grid of heights a recipe's rock is set into: `samples` a side
/// over `width` x `depth` metres, each normalized height times `scale`.
#[derive(Debug, Clone, Copy)]
pub struct Grid {
    pub samples: u32,
    pub width: f32,
    pub depth: f32,
    pub scale: f32,
}

impl Grid {
    /// Where sample `i` (row by row) lies, from the corner.
    pub fn at(&self, i: usize) -> (f32, f32) {
        let n = self.samples.max(2) as usize;
        let (col, row) = (i % n, i / n);
        (
            col as f32 / (n - 1) as f32 * self.width,
            row as f32 / (n - 1) as f32 * self.depth,
        )
    }

    /// The rock's pieces over the normalized heights `height(i)` (before
    /// any rock), read bilinearly between samples.
    pub fn place(&self, rules: &[RockRule], seed: u64, height: &dyn Fn(usize) -> f32) -> Rocks {
        let n = self.samples.max(2) as usize;
        let sample = |x: f32, z: f32| -> f32 {
            let fx = (x / self.width).clamp(0.0, 1.0) * (n - 1) as f32;
            let fz = (z / self.depth).clamp(0.0, 1.0) * (n - 1) as f32;
            let (x0, z0) = ((fx as usize).min(n - 2), (fz as usize).min(n - 2));
            let (tx, tz) = (fx - x0 as f32, fz - z0 as f32);
            let h = |c: usize, r: usize| height(r * n + c);
            let top = h(x0, z0) * (1.0 - tx) + h(x0 + 1, z0) * tx;
            let bottom = h(x0, z0 + 1) * (1.0 - tx) + h(x0 + 1, z0 + 1) * tx;
            (top * (1.0 - tz) + bottom * tz) * self.scale
        };
        place(
            rules,
            &Ground {
                width: self.width,
                depth: self.depth,
                cell: self.width / (n - 1) as f32,
                height: &sample,
            },
            seed,
        )
    }

    /// Sample `i`'s normalized height `h` with `rocks` set in.
    pub fn carve(&self, rocks: &Rocks, i: usize, h: f32) -> f32 {
        if rocks.is_empty() || self.scale == 0.0 {
            return h;
        }
        let (x, z) = self.at(i);
        rocks.carve(x, z, h * self.scale) / self.scale
    }
}

/// Every rule's pieces over `ground`, each rule seeded by `seed` and its
/// name. A rule with an issue places nothing and is said in `issues`.
pub fn place(rules: &[RockRule], ground: &Ground, seed: u64) -> Rocks {
    let mut rocks = Rocks {
        cell: ground.cell,
        ..Default::default()
    };
    for (r, rule) in rules.iter().enumerate() {
        let issues = rule_issues(rule);
        if !issues.is_empty() {
            rocks.issues.extend(issues);
            continue;
        }
        let line: Vec<[f32; 2]> = rule
            .points
            .iter()
            .map(|p| [p[0] as f32 * ground.width, p[1] as f32 * ground.depth])
            .collect();
        let sides: &[f32] = match rule.side {
            RockSide::Left | RockSide::Fin => &[1.0],
            RockSide::Right => &[-1.0],
            RockSide::Both => &[1.0, -1.0],
        };
        let mut index = 0;
        for &side in sides {
            for piece in place_side(rule, r, &line, side, ground, seed, &mut index) {
                rocks.pieces.push(piece);
            }
        }
    }
    // The indexes: each piece in every square its solid or its bank
    // reaches, for the carve, and every square of the ground it keeps. A
    // roof stands on its piece, not the ground: it carves nothing, but the
    // ground under its jut is kept from trees all the same
    for (i, piece) in rocks.pieces.iter().enumerate() {
        if !piece.roof {
            let reach = piece.bank_width + piece.half;
            let banked = [-piece.bank_width, piece.depth + piece.bank_width];
            index_piece(&mut rocks.grid, piece, i, reach, banked);
        }
        let kept = [-piece.way, piece.depth];
        index_piece(&mut rocks.kept, piece, i, piece.half, kept);
    }
    rocks
}

/// `piece` (number `i`) put in every `GRID` square of `index` its frame's
/// box `[-a, a]` along by `o` out reaches.
fn index_piece(
    index: &mut HashMap<(i32, i32), Vec<u32>>,
    piece: &Piece,
    i: usize,
    a: f32,
    o: [f32; 2],
) {
    let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for a in [-a, a] {
        for o in o {
            let x = piece.origin[0] + a * piece.along[0] + o * piece.out[0];
            let z = piece.origin[1] + a * piece.along[1] + o * piece.out[1];
            lo = [lo[0].min(x), lo[1].min(z)];
            hi = [hi[0].max(x), hi[1].max(z)];
        }
    }
    for gx in (lo[0] / GRID).floor() as i32..=(hi[0] / GRID).floor() as i32 {
        for gz in (lo[1] / GRID).floor() as i32..=(hi[1] / GRID).floor() as i32 {
            index.entry((gx, gz)).or_default().push(i as u32);
        }
    }
}

fn line_length(line: &[[f32; 2]]) -> f32 {
    line.windows(2).map(|w| dist2d(w[0], w[1])).sum()
}

/// The pieces of one side of a rule's line, `side` 1 its left, -1 its right.
fn place_side(
    rule: &RockRule,
    r: usize,
    line: &[[f32; 2]],
    side: f32,
    ground: &Ground,
    seed: u64,
    index: &mut usize,
) -> Vec<Piece> {
    let total = line_length(line);
    if total <= 0.0 {
        return Vec::new();
    }
    // Pieces are cut a segment at a time, so no piece is a chord across a
    // bend: each face lies on its own segment's offset line, and where two
    // segments meet the pieces either side are trimmed to each other's face
    // (below), so the face has a crease there and never a step
    let segments: Vec<([f32; 2], [f32; 2], f32)> = line
        .windows(2)
        .map(|w| {
            (
                w[0],
                norm2d([w[1][0] - w[0][0], w[1][1] - w[0][1]]),
                dist2d(w[0], w[1]),
            )
        })
        .filter(|&(_, _, l)| l > 1e-3)
        .collect();
    let fin = rule.side == RockSide::Fin;
    // A fin's near face is `offset` the other side of the line
    let face_offset = if fin { -rule.offset } else { rule.offset };
    let depth = if fin { 2.0 * rule.offset } else { rule.depth };
    let out_of = |along: [f32; 2]| -> [f32; 2] {
        // Left of the way the line goes: (dz, -dx), with +X right and +Z
        // towards the viewer looking down
        [along[1] * side, -along[0] * side]
    };
    // Where each piece is: (its middle on the line, its segment, its
    // length, how far along the line its middle is). A segment's pieces
    // vary in length about `piece` (#2281), the same each load
    let mut spots: Vec<([f32; 2], usize, f32, f32)> = Vec::new();
    let mut walked = 0.0f32;
    for (k, &(start, along, length)) in segments.iter().enumerate() {
        let count = (length / rule.piece).round().max(1.0) as usize;
        let mut lengths = Draws(
            seed ^ fnv(&rule.name) ^ 0x1e9a_7c35 ^ ((side.to_bits() as u64) << 40) ^ k as u64,
        );
        let weights: Vec<f32> = (0..count).map(|_| 0.6 + 0.8 * lengths.unit()).collect();
        let sum: f32 = weights.iter().sum();
        let mut from = 0.0;
        for w in weights {
            let len = length * w / sum;
            let s = from + 0.5 * len;
            spots.push((
                [start[0] + along[0] * s, start[1] + along[1] * s],
                k,
                len,
                walked + s,
            ));
            from += len;
        }
        walked += length;
    }
    let count = spots.len();
    let mut pieces = Vec::with_capacity(count);
    for (i, &(p, k, len, arc)) in spots.iter().enumerate() {
        let along = segments[k].1;
        let out = out_of(along);
        // Neighbours overlap, so a piece's chamfered ends are inside the next
        let overlap = (0.15 * len).min(0.6);
        // A segment's end piece reaches past its vertex to where the two
        // faces cross, on a bend away from the rock (its face's corner)
        let turn = |other: usize| -> f32 {
            let b = segments[other].1;
            (along[0] * b[0] + along[1] * b[1]).clamp(-1.0, 1.0).acos()
        };
        let mut reach = 0.0f32;
        if i > 0 && spots[i - 1].1 != k {
            reach = reach.max(rule.offset.max(0.0) * (0.5 * turn(spots[i - 1].1)).tan());
        }
        if i + 1 < count && spots[i + 1].1 != k {
            reach = reach.max(rule.offset.max(0.0) * (0.5 * turn(spots[i + 1].1)).tan());
        }
        let half = 0.5 * len + overlap + reach.min(len);
        let origin = [p[0] + out[0] * face_offset, p[1] + out[1] * face_offset];
        let at = |a: f32, o: f32| -> f32 {
            let x = origin[0] + a * along[0] + o * out[0];
            let z = origin[1] + a * along[1] + o * out[1];
            (ground.height)(x.clamp(0.0, ground.width), z.clamp(0.0, ground.depth))
        };
        let samples = |o: f32| -> [f32; FOOT_SAMPLES] {
            std::array::from_fn(|k| {
                let a = -half + 2.0 * half * k as f32 / (FOOT_SAMPLES - 1) as f32;
                at(a, o)
            })
        };
        let foot = samples(0.0);
        let back_foot = samples(depth);
        let mut lowest = f32::INFINITY;
        for a in [-half, 0.0, half] {
            for o in [0.0, 0.5 * depth, depth] {
                lowest = lowest.min(at(a, o));
            }
        }
        let foot_high = foot
            .iter()
            .chain(if fin { &back_foot[..] } else { &[] })
            .fold(f32::NEG_INFINITY, |m, h| m.max(*h));
        let mut draws = Draws(seed ^ fnv(&rule.name) ^ ((*index as u64) << 32 | i as u64));
        let top = match rule.from {
            // The band's skyline undulates along it, a value noise over
            // every third piece, so neighbours stand near one height and
            // the top reads as one rock, not a row of posts
            RockFrom::Foot => {
                let lattice = |n: usize| {
                    Draws(
                        seed ^ fnv(&rule.name)
                            ^ 0x7091_5c1e
                            ^ ((side.to_bits() as u64) << 40)
                            ^ n as u64,
                    )
                    .unit()
                };
                let t = i as f32 / 3.0;
                let n = t.floor() as usize;
                let f = t - n as f32;
                let f = f * f * (3.0 - 2.0 * f);
                let v = lattice(n) * (1.0 - f) + lattice(n + 1) * f;
                foot_high + rule.height * (0.82 + 0.3 * v)
            }
            RockFrom::Line => {
                (ground.height)(p[0].clamp(0.0, ground.width), p[1].clamp(0.0, ground.depth))
                    + rule.height
            }
        };
        let bottom = lowest - rule.sink;
        let top = top.max(bottom + 0.5);
        let straight = foot_high + rule.straight;
        let mut planes = cut_planes(
            &mut draws,
            half,
            overlap,
            depth,
            bottom,
            top,
            straight,
            fin,
            [i == 0, i + 1 == count],
            rule.from == RockFrom::Line,
        );
        // Trimmed to a neighbour's face across a vertex: where the line
        // turns towards the rock, each end piece would stand out past the
        // next segment's face, a step a body sliding along would catch on
        for j in [i.wrapping_sub(1), i + 1] {
            let Some(&(_, kj, _, _)) = spots.get(j) else {
                continue;
            };
            if kj == k {
                continue;
            }
            let b = segments[kj].1;
            let out_b = out_of(b);
            let vertex = if kj > k {
                segments[kj].0
            } else {
                segments[k].0
            };
            // In this piece's frame a point (a, o) is `o0 + a na + o no` from
            // the other's face, into its rock (`na`, `no`: the other's `out`
            // in this frame, a unit vector)
            let na = along[0] * out_b[0] + along[1] * out_b[1];
            let no = out[0] * out_b[0] + out[1] * out_b[1];
            let face_b = [
                vertex[0] + out_b[0] * face_offset,
                vertex[1] + out_b[1] * face_offset,
            ];
            let o0 = (origin[0] - face_b[0]) * out_b[0] + (origin[1] - face_b[1]) * out_b[1];
            // Whether the line turns into the rock at this vertex
            let towards = (b[0] * out[0] + b[1] * out[1]) * if kj > k { 1.0 } else { -1.0 };
            if towards > 1e-6 {
                planes.push(([-na, 0.0, -no], o0));
            } else if fin && towards < -1e-6 {
                // A fin's far face is on the inside of this turn
                planes.push(([na, 0.0, no], depth - o0));
            }
        }
        let solid = solid_of(half, depth, bottom, top, &planes);
        // A frame whose `out` is the line's left is a mirror of one whose
        // is its right: its faces are wound back the other way
        let mirrored = along[0] * out[1] - along[1] * out[0] < 0.0;
        let faces = solid
            .into_iter()
            .map(|face| {
                let mut face: Vec<V3> = face
                    .into_iter()
                    .map(|[a, y, o]| {
                        [
                            origin[0] + a * along[0] + o * out[0],
                            y,
                            origin[1] + a * along[1] + o * out[1],
                        ]
                    })
                    .collect();
                if mirrored {
                    face.reverse();
                }
                face
            })
            .collect();
        let base = srgb_to_linear(rule.color);
        // Near the rule's colour: the strata carry the rock's variety, and
        // a piece much darker than the next reads as a post (#2281)
        let shade = 0.93 + 0.12 * draws.unit();
        let warm = 0.985 + 0.03 * draws.unit();
        let tint = [
            base[0] * shade * warm,
            base[1] * shade,
            base[2] * shade / warm,
        ];
        pieces.push(Piece {
            rule: r,
            index: *index,
            faces,
            origin,
            along,
            out,
            half,
            depth,
            fin,
            way: if fin { 0.0 } else { rule.offset.max(0.0) },
            planes,
            foot,
            back_foot,
            bank: rule.bank,
            bank_width: rule.bank_width,
            tint,
            arc,
            top,
            roof: false,
        });
        *index += 1;
        // A roof over the face, where its run has one and there is room
        let inside_segment = i > 0 && i + 1 < count && spots[i - 1].1 == k && spots[i + 1].1 == k;
        if inside_segment && !fin && rule.from == RockFrom::Foot {
            let run = i / ROOF_RUN;
            let ends = [(i - 1) / ROOF_RUN != run, (i + 1) / ROOF_RUN != run];
            let roof = roof_of(
                rule,
                Draws(
                    seed ^ fnv(&rule.name)
                        ^ 0x2007_f00f
                        ^ ((side.to_bits() as u64) << 40)
                        ^ run as u64,
                ),
                &mut draws,
                half,
                depth,
                straight,
                top,
                ends,
            );
            if let Some((roof_planes, faces, back, roof_top)) = roof {
                // How far it juts in front of the face (out is -o): the
                // ground under it is kept from trees (#2280), as a wall's
                // own way is
                let jut = faces
                    .iter()
                    .flatten()
                    .fold(0.0f32, |most, &[_, _, o]| most.max(-o));
                let faces = faces
                    .into_iter()
                    .map(|face| {
                        let mut face: Vec<V3> = face
                            .into_iter()
                            .map(|[a, y, o]| {
                                [
                                    origin[0] + a * along[0] + o * out[0],
                                    y,
                                    origin[1] + a * along[1] + o * out[1],
                                ]
                            })
                            .collect();
                        if mirrored {
                            face.reverse();
                        }
                        face
                    })
                    .collect();
                pieces.push(Piece {
                    rule: r,
                    index: *index,
                    faces,
                    origin,
                    along,
                    out,
                    half,
                    depth: back,
                    way: jut,
                    fin: false,
                    planes: roof_planes,
                    foot,
                    back_foot,
                    bank: 0.0,
                    bank_width: rule.bank_width,
                    tint,
                    arc,
                    top: roof_top,
                    roof: true,
                });
                *index += 1;
            }
        }
    }
    pieces
}

/// Pieces a run of roofs is counted in: a run has one along all of it or
/// none, at one height over its pieces' feet.
const ROOF_RUN: usize = 4;
/// How far a roof's underside stays over `straight`, metres: a skier's
/// head under the lowest.
const ROOF_CLEAR: f32 = 1.5;

/// A roof jutting from the face of the piece cut by the rest (#2281): the
/// share `overhang` of runs has one, each run's `run` draws its height,
/// thickness and how far it juts, so its pieces' roofs meet. A slab in the
/// piece's frame from `ROOF_CLEAR` over `straight` up, its underside
/// rising outward, its top falling outward (a ledge that holds snow), its
/// front edges chamfered, its ends too where the run ends, and broken once
/// across its upper front. Its back reaches into the piece, which leans
/// back above `straight`, so it reads as the rock above standing out over
/// what has weathered back below it: an undercut. A convex solid of its
/// own: the piece stays one. `None`: no roof here, or no room under the
/// top. Returns its planes, its faces (in the frame), how far back it
/// reaches and its top.
/// A roof's planes, its faces (in the frame), how far back it reaches and
/// its top.
type Roof = (Vec<(V3, f32)>, Vec<Vec<V3>>, f32, f32);

#[allow(clippy::too_many_arguments)]
fn roof_of(
    rule: &RockRule,
    mut run: Draws,
    draws: &mut Draws,
    half: f32,
    depth: f32,
    straight: f32,
    top: f32,
    ends: [bool; 2],
) -> Option<Roof> {
    if run.unit() >= rule.overhang {
        return None;
    }
    let (at, thick, jut) = (run.unit(), 1.0 + 1.4 * run.unit(), 0.5 + 0.8 * run.unit());
    // Half a slot's width is a wall's own: a roof takes at most a quarter
    let jut = if rule.side == RockSide::Both {
        jut.min(0.25 * rule.offset)
    } else {
        jut
    };
    let low = straight + ROOF_CLEAR;
    let high = top - 1.3;
    let thick = thick.min(high - low);
    if thick < 0.8 || jut < 0.2 {
        return None;
    }
    let y0 = low + at * (high - low - thick);
    let y1 = y0 + thick;
    let back = ((y1 - straight) * 0.6 + 1.5).min(depth - 0.2);
    let mut planes: Vec<(V3, f32)> = Vec::new();
    let unit = |n: V3, d: f32| {
        let l = dot(n, n).sqrt();
        (scale(n, 1.0 / l), d / l)
    };
    // Underside rising outward (out is -z), top falling outward
    planes.push(unit([0.0, -1.0, -0.15], -y0));
    planes.push(unit([0.0, 1.0, -0.2], y1));
    // Its front edges chamfered
    let under_front = y0 + 0.15 * jut;
    let top_front = y1 - 0.2 * jut;
    let c = 0.15 + 0.25 * draws.unit();
    planes.push(unit([0.0, -1.0, -1.0], -(under_front + c) + jut));
    let c = 0.2 + 0.4 * draws.unit();
    planes.push(unit([0.0, 1.0, -1.0], top_front - c + jut));
    // Its front corners: a little where the next roof carries on, back to
    // the face where the run ends
    for (e, &last) in ends.iter().enumerate() {
        let sign = if e == 0 { -1.0 } else { 1.0 };
        let c = if last {
            (jut + 0.4).min(0.6 * half)
        } else {
            0.1
        };
        planes.push(unit([sign, 0.0, -1.0], half - c + jut));
    }
    // Broken once across its upper front
    let dir = normalize([
        2.0 * draws.unit() - 1.0,
        0.4 + 0.8 * draws.unit(),
        -(0.3 + 0.7 * draws.unit()),
    ]);
    let solid = |planes: &[(V3, f32)]| {
        let mut faces = box_faces([-half, y0, -jut], [half, y1, back]);
        for (n, d) in planes {
            faces = clip(faces, *n, *d);
        }
        faces
    };
    let corners: Vec<V3> = solid(&planes).into_iter().flatten().collect();
    let most = corners
        .iter()
        .map(|p| dot(dir, *p))
        .fold(f32::MIN, f32::max);
    let least = corners
        .iter()
        .map(|p| dot(dir, *p))
        .fold(f32::MAX, f32::min);
    planes.push((dir, most - (0.08 + 0.15 * draws.unit()) * (most - least)));
    let faces = solid(&planes);
    Some((planes, faces, back, y1))
}

/// The planes a piece is cut by, in its frame (x along, y up, z out from
/// its face): a sloped top, its edges chamfered, the face falling back
/// above `straight`, and two fractures, none of them reaching into the
/// face below `straight` (both faces, for a fin). `ends` says which ends
/// finish the line, chamfered deeper. A `flush` top lies level across the
/// face, at the shelf it meets.
#[allow(clippy::too_many_arguments)]
fn cut_planes(
    draws: &mut Draws,
    half: f32,
    overlap: f32,
    depth: f32,
    bottom: f32,
    top: f32,
    straight: f32,
    fin: bool,
    ends: [bool; 2],
    flush: bool,
) -> Vec<(V3, f32)> {
    let mut planes: Vec<(V3, f32)> = Vec::new();
    let rise = (top - bottom).max(0.5);
    // The top: tilted along and across (a flush top only along, a little)
    let (sx, sz) = if flush {
        (0.04 * (draws.unit() - 0.5), 0.0)
    } else {
        (0.3 * (draws.unit() - 0.5), -0.25 * draws.unit() + 0.05)
    };
    // y <= top0 + sx x + sz z, its offset scaled as its normal is
    let top0 = top - sz * 0.5 * depth;
    let k = 1.0 / (1.0 + sx * sx + sz * sz).sqrt();
    planes.push((normalize([-sx, 1.0, -sz]), top0 * k));
    // The face falling back above the skier's band
    let room = top - straight;
    let faces: &[f32] = if fin { &[1.0, -1.0] } else { &[1.0] };
    if room > 0.5 && !flush {
        for &f in faces {
            let lean = (0.08 + 0.35 * draws.unit()).min(0.6);
            // keep z >= (y - straight) lean (near face), mirrored for a fin's back
            if f > 0.0 {
                planes.push((normalize([0.0, lean, -1.0]), lean * straight * norm_k(lean)));
            } else {
                planes.push((
                    normalize([0.0, lean, 1.0]),
                    (lean * straight + depth) * norm_k(lean),
                ));
            }
        }
    }
    // Chamfered top edges, front and back
    let chamfer = |draws: &mut Draws, most: f32| (0.15 + draws.unit() * most).min(0.45 * rise);
    if !flush {
        let c = chamfer(draws, 0.8);
        planes.push((normalize([0.0, 1.0, -1.0]), (top0 - c) * norm_k(1.0)));
    }
    let top_back = top0 + sz * depth;
    let c = chamfer(draws, 1.4);
    planes.push((
        normalize([0.0, 1.0, 1.0]),
        (top_back + depth - c) * norm_k(1.0),
    ));
    // The ends: the back corners cut off; the face's own corners only
    // inside the overlap (the neighbour's face covers them), deeper where
    // the line ends
    for (e, &last) in ends.iter().enumerate() {
        let sign = if e == 0 { -1.0 } else { 1.0 };
        let c = (0.3 + draws.unit()) * depth.min(half) * 0.5;
        planes.push((
            normalize([sign, 0.0, 1.0]),
            (half + depth - c) * norm_k(1.0),
        ));
        let inner = if last {
            0.35 * depth.min(half)
        } else {
            0.7 * overlap
        };
        planes.push((normalize([sign, 0.0, -1.0]), (half - inner) * norm_k(1.0)));
        if fin {
            // A fin's back is a face too
            planes.pop();
            let inner = if last { 0.45 * depth } else { 0.7 * overlap };
            planes.push((normalize([sign, 0.0, -1.0]), (half - inner) * norm_k(1.0)));
            planes.push((
                normalize([sign, 0.0, 1.0]),
                (half - inner + depth) * norm_k(1.0),
            ));
        }
    }
    let solid = solid_of(half, depth, bottom, top + 2.0 + half, &planes);
    let corners: Vec<V3> = solid.iter().flatten().copied().collect();
    let guard: Vec<V3> = {
        let ys = [bottom, straight.min(top)];
        let mut g = Vec::new();
        for &a in &[-(half - overlap), half - overlap] {
            for &y in &ys {
                g.push([a, y, 0.0]);
                if fin {
                    g.push([a, y, depth]);
                }
            }
        }
        g
    };
    // Two to four fractures across the upper corners (#2281: two read as
    // a block's chamfers)
    let fractures = 3 + usize::from(draws.unit() < 0.5);
    for _ in 0..fractures {
        let dir = normalize([
            2.0 * draws.unit() - 1.0,
            0.3 + 0.9 * draws.unit(),
            if fin {
                2.0 * draws.unit() - 1.0
            } else {
                0.2 + draws.unit()
            },
        ]);
        let most = corners
            .iter()
            .map(|p| dot(dir, *p))
            .fold(f32::MIN, f32::max);
        let least = corners
            .iter()
            .map(|p| dot(dir, *p))
            .fold(f32::MAX, f32::min);
        let mut d = most - (0.06 + 0.16 * draws.unit()) * (most - least);
        for p in &guard {
            d = d.max(dot(dir, *p) + 0.01);
        }
        planes.push((dir, d));
    }
    planes
}

/// 1 / |(0, k, 1)|: what a plane's offset is scaled by once its normal is.
fn norm_k(k: f32) -> f32 {
    1.0 / (1.0 + k * k).sqrt()
}

/// The box `[-half, half] x [bottom, top] x [0, depth]` cut by `planes`:
/// its faces, each counter-clockwise seen from outside.
fn solid_of(half: f32, depth: f32, bottom: f32, top: f32, planes: &[(V3, f32)]) -> Vec<Vec<V3>> {
    let top = top + 4.0 * half + depth;
    let mut faces = box_faces([-half, bottom, 0.0], [half, top, depth]);
    for (n, d) in planes {
        faces = clip(faces, *n, *d);
    }
    faces
}

fn box_faces(lo: V3, hi: V3) -> Vec<Vec<V3>> {
    let c = |x: usize, y: usize, z: usize| -> V3 {
        [
            if x == 0 { lo[0] } else { hi[0] },
            if y == 0 { lo[1] } else { hi[1] },
            if z == 0 { lo[2] } else { hi[2] },
        ]
    };
    let mut faces = Vec::new();
    for (axis, normals) in [(0usize, [-1.0f32, 1.0]), (1, [-1.0, 1.0]), (2, [-1.0, 1.0])] {
        for (k, &s) in normals.iter().enumerate() {
            let mut corners = Vec::new();
            for i in 0..2 {
                for j in 0..2 {
                    let mut idx = [0usize; 3];
                    idx[axis] = k;
                    idx[(axis + 1) % 3] = i;
                    idx[(axis + 2) % 3] = j;
                    corners.push(c(idx[0], idx[1], idx[2]));
                }
            }
            let mut n = [0.0; 3];
            n[axis] = s;
            faces.push(around(corners, n));
        }
    }
    faces
}

/// A convex solid's faces cut by the plane n . p <= d, the cut closed by a
/// face of its own.
fn clip(faces: Vec<Vec<V3>>, n: V3, d: f32) -> Vec<Vec<V3>> {
    const EPS: f32 = 1e-5;
    if faces.iter().flatten().all(|p| dot(n, *p) - d <= EPS) {
        return faces;
    }
    let mut cut: Vec<V3> = Vec::new();
    let mut kept = Vec::with_capacity(faces.len() + 1);
    for face in faces {
        let mut out = Vec::with_capacity(face.len() + 1);
        for i in 0..face.len() {
            let a = face[i];
            let b = face[(i + 1) % face.len()];
            let da = dot(n, a) - d;
            let db = dot(n, b) - d;
            if da <= EPS {
                out.push(a);
                if da >= -EPS {
                    cut.push(a);
                }
            }
            if (da < -EPS && db > EPS) || (da > EPS && db < -EPS) {
                let t = da / (da - db);
                let p = add(a, scale(sub(b, a), t));
                out.push(p);
                cut.push(p);
            }
        }
        dedupe(&mut out);
        if out.len() >= 3 && area(&out) > 1e-6 {
            kept.push(out);
        }
    }
    let mut unique: Vec<V3> = Vec::new();
    for p in cut {
        if !unique.iter().any(|q| dist2(p, *q) < 1e-8) {
            unique.push(p);
        }
    }
    if unique.len() >= 3 {
        let cap = around(unique, n);
        if area(&cap) > 1e-6 {
            kept.push(cap);
        }
    }
    kept
}

/// `points` (on one plane) in order round their middle, counter-clockwise
/// seen from the side `n` points to.
fn around(points: Vec<V3>, n: V3) -> Vec<V3> {
    let c = scale(
        points.iter().fold([0.0; 3], |s, p| add(s, *p)),
        1.0 / points.len() as f32,
    );
    let u = normalize(if n[0].abs() < 0.9 {
        cross(n, [1.0, 0.0, 0.0])
    } else {
        cross(n, [0.0, 1.0, 0.0])
    });
    let w = cross(n, u);
    let mut keyed: Vec<(f32, V3)> = points
        .into_iter()
        .map(|p| {
            let r = sub(p, c);
            (dot(r, w).atan2(dot(r, u)), p)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
    keyed.into_iter().map(|(_, p)| p).collect()
}

fn dedupe(poly: &mut Vec<V3>) {
    let mut i = 0;
    while poly.len() > 1 && i < poly.len() {
        let j = (i + 1) % poly.len();
        if dist2(poly[i], poly[j]) < 1e-10 {
            poly.remove(j);
        } else {
            i += 1;
        }
    }
}

fn area(poly: &[V3]) -> f32 {
    let n = newell_raw(poly);
    0.5 * dot(n, n).sqrt()
}

fn newell_raw(poly: &[V3]) -> V3 {
    let mut n = [0.0; 3];
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    n
}

/// A polygon's normal, its winding's (counter-clockwise from the front).
fn newell(poly: &[V3]) -> V3 {
    normalize(newell_raw(poly))
}

/// The distance from p to the segment ab, in plan.
#[cfg(test)]
fn point_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let len2 = ab[0] * ab[0] + ab[1] * ab[1];
    let t = if len2 > 0.0 {
        (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    dist2d(p, [a[0] + ab[0] * t, a[1] + ab[1] * t])
}

/// SplitMix64, as scatter draws: the same on every platform.
struct Draws(u64);

impl Draws {
    fn unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xCBF2_9CE4_8422_2325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

/// 0 to 1 from a face's corners, so a face keeps its grain.
fn face_hash(face: &[V3]) -> f32 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for p in face {
        for c in p {
            h = (h ^ ((c * 64.0).round() as i64 as u64)).wrapping_mul(0x0000_0100_0000_01B3);
        }
    }
    ((h >> 40) as f32) / (1u64 << 24) as f32
}

fn srgb_to_linear(c: [f32; 3]) -> V3 {
    c.map(|v| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A face cut in [`SNOW_CELL`] squares of the world's plan, each piece a
/// convex polygon wound as the face is.
fn snow_cells(face: &[V3]) -> Vec<Vec<V3>> {
    let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for p in face {
        lo = [lo[0].min(p[0]), lo[1].min(p[2])];
        hi = [hi[0].max(p[0]), hi[1].max(p[2])];
    }
    let mut cells = Vec::new();
    let span = |lo: f32, hi: f32| (lo / SNOW_CELL).floor() as i32..=(hi / SNOW_CELL).floor() as i32;
    for gx in span(lo[0], hi[0]) {
        let x0 = gx as f32 * SNOW_CELL;
        let strip = clip_poly(
            &clip_poly(face, [1.0, 0.0, 0.0], x0 + SNOW_CELL),
            [-1.0, 0.0, 0.0],
            -x0,
        );
        if strip.len() < 3 {
            continue;
        }
        for gz in span(lo[1], hi[1]) {
            let z0 = gz as f32 * SNOW_CELL;
            let cell = clip_poly(
                &clip_poly(&strip, [0.0, 0.0, 1.0], z0 + SNOW_CELL),
                [0.0, 0.0, -1.0],
                -z0,
            );
            if cell.len() >= 3 && area(&cell) > 1e-4 {
                cells.push(cell);
            }
        }
    }
    cells
}

/// The part of a triangle, each corner with its share of snow, where the
/// share read straight across it is at least [`SNOW_EDGE`]: a convex
/// polygon, its new corners on the edge.
fn over_edge(tri: &[(V3, f32); 3]) -> Vec<(V3, f32)> {
    let mut out = Vec::with_capacity(4);
    for i in 0..3 {
        let (a, sa) = tri[i];
        let (b, sb) = tri[(i + 1) % 3];
        if sa >= SNOW_EDGE {
            out.push((a, sa));
        }
        if (sa >= SNOW_EDGE) != (sb >= SNOW_EDGE) {
            let t = (SNOW_EDGE - sa) / (sb - sa);
            out.push((add(a, scale(sub(b, a), t)), SNOW_EDGE));
        }
    }
    out
}

/// The part of a convex polygon where n . p <= d.
fn clip_poly(poly: &[V3], n: V3, d: f32) -> Vec<V3> {
    let mut out = Vec::with_capacity(poly.len() + 1);
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        let (da, db) = (dot(n, a) - d, dot(n, b) - d);
        if da <= 0.0 {
            out.push(a);
        }
        if (da < 0.0 && db > 0.0) || (da > 0.0 && db < 0.0) {
            out.push(add(a, scale(sub(b, a), da / (da - db))));
        }
    }
    dedupe(&mut out);
    out
}

/// Value noise over the world's plan, a lattice point a unit, 0 to 1: the
/// same wherever it is asked, so neighbouring pieces' snow lies alike.
fn patchy(x: f32, z: f32) -> f32 {
    let (x0, z0) = (x.floor(), z.floor());
    let at = |i: f32, j: f32| {
        Draws((i as i64 as u64).wrapping_mul(0x9E37_79B9) ^ ((j as i64 as u64) << 32) ^ 0x5a0e)
            .unit()
    };
    let (tx, tz) = (smoothstep(0.0, 1.0, x - x0), smoothstep(0.0, 1.0, z - z0));
    let top = at(x0, z0) + (at(x0 + 1.0, z0) - at(x0, z0)) * tx;
    let bottom = at(x0, z0 + 1.0) + (at(x0 + 1.0, z0 + 1.0) - at(x0, z0 + 1.0)) * tx;
    top + (bottom - top) * tz
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn normalize(a: V3) -> V3 {
    let l = dot(a, a).sqrt();
    if l > 0.0 {
        scale(a, 1.0 / l)
    } else {
        a
    }
}
fn dist2(a: V3, b: V3) -> f32 {
    let d = sub(a, b);
    dot(d, d)
}
fn dist2d(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}
fn norm2d(a: [f32; 2]) -> [f32; 2] {
    let l = (a[0] * a[0] + a[1] * a[1]).sqrt();
    if l > 0.0 {
        [a[0] / l, a[1] / l]
    } else {
        [1.0, 0.0]
    }
}

#[cfg(test)]
mod tests;
