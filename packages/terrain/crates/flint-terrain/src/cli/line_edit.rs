//! A line falloff's points, drawn and edited over the ground (#2267).
//!
//! `shape = "line"` (#1986) puts a gully, an arête or a cliff band's break
//! where the recipe's `points` say, as `[u, v]` map coordinates, and until
//! now the editor only counted them: an author worked the numbers out by
//! hand or by script. Here the line chosen in the panel (its **Draw over the
//! ground** box, or `flint edit x.terrain.toml --line 5`) is painted over
//! the editor's ground through the host's
//! [`Editor::overlay`](flint_viewer::host::Editor::overlay): its polyline,
//! each point's `radius` (where the shape is whole) as a ring and the band's
//! edges between, and `radius + width` (where it has faded to nothing)
//! dashed beyond. A point's fill is its weight.
//!
//! A point is dragged over the ground; a click on a segment adds one there
//! (its radius and weight eased as the bake eases them, so adding a point
//! moves no height until it moves); Shift+click adds one at the nearer end;
//! Ctrl+click or Delete takes one away; the wheel over a point sets its
//! radius and Shift+wheel its weight; Ctrl+Z and Ctrl+Y undo and redo. Each
//! is an edit of the spec, so the bake follows and the save patches
//! `points`, `radii` and `weights` into the file as it lies (#1855).

use super::scatter_view::{project, Ground};
use crate::spec::{FalloffBlend, FalloffLayer, FalloffShape, HeightLayer, TerrainSpec};
use flint_render::Camera;
use std::time::{Duration, Instant};

/// Which falloff a line is: a height layer's, or a scatter rule's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Which {
    /// `height_layers[i]`
    Height(usize),
    /// `scatter[rule].falloff[falloff]` (#1989)
    Scatter { rule: usize, falloff: usize },
}

impl Which {
    /// `--line`'s words: a height layer's index (`5`, or `height_layers.5`),
    /// or a scatter rule's falloff (`scatter.0.1`).
    pub fn parse(words: &str) -> Result<Self, String> {
        let words = words.trim();
        let index = |s: &str| s.parse::<usize>().ok();
        let parts: Vec<&str> = words.split('.').collect();
        let which = match parts.as_slice() {
            [i] => index(i).map(Which::Height),
            ["height_layers", i] => index(i).map(Which::Height),
            ["scatter", r, f] => index(r)
                .zip(index(f))
                .map(|(rule, falloff)| Which::Scatter { rule, falloff }),
            _ => None,
        };
        which.ok_or_else(|| {
            format!(
                "`{words}` names no falloff: a height layer's index (`5`) or a scatter \
                 rule's falloff (`scatter.0.1`, rule then falloff)"
            )
        })
    }

    /// The line it names in `spec`; `None` when it names nothing or a
    /// falloff of another shape.
    pub fn of(self, spec: &TerrainSpec) -> Option<&FalloffLayer> {
        let f = match self {
            Which::Height(i) => match spec.height_layers.get(i)? {
                HeightLayer::Falloff(f) => f,
                _ => return None,
            },
            Which::Scatter { rule, falloff } => spec.scatter.get(rule)?.falloff.get(falloff)?,
        };
        (f.shape == FalloffShape::Line).then_some(f)
    }

    /// [`Which::of`], to change.
    pub fn of_mut(self, spec: &mut TerrainSpec) -> Option<&mut FalloffLayer> {
        let f = match self {
            Which::Height(i) => match spec.height_layers.get_mut(i)? {
                HeightLayer::Falloff(f) => f,
                _ => return None,
            },
            Which::Scatter { rule, falloff } => {
                spec.scatter.get_mut(rule)?.falloff.get_mut(falloff)?
            }
        };
        (f.shape == FalloffShape::Line).then_some(f)
    }

    /// Where it is in the recipe, as the file's tables say it.
    pub fn label(self, spec: &TerrainSpec) -> String {
        match self {
            Which::Height(i) => format!("height_layers[{i}]"),
            Which::Scatter { rule, falloff } => {
                let name = spec.scatter.get(rule).map_or("", |r| r.name.as_str());
                format!("scatter[{rule}] ({name}) falloff[{falloff}]")
            }
        }
    }

    /// Why `spec` has no line here, for `--line`: what is there instead.
    pub fn check(self, spec: &TerrainSpec) -> Result<(), String> {
        if self.of(spec).is_some() {
            return Ok(());
        }
        let there = match self {
            Which::Height(i) => match spec.height_layers.get(i) {
                None => format!("the recipe has {} height layers", spec.height_layers.len()),
                Some(HeightLayer::Falloff(f)) => format!("a {:?} falloff", f.shape),
                Some(HeightLayer::Noise(_)) => "a noise layer".into(),
                Some(HeightLayer::Flatten(_)) => "a flatten layer".into(),
                Some(HeightLayer::Erosion(_)) => "an erosion layer".into(),
            },
            Which::Scatter { rule, falloff } => match spec.scatter.get(rule) {
                None => format!("the recipe has {} scatter rules", spec.scatter.len()),
                Some(r) => match r.falloff.get(falloff) {
                    None => format!("`{}` has {} falloffs", r.name, r.falloff.len()),
                    Some(f) => format!("a {:?} falloff", f.shape),
                },
            },
        };
        let lines = lines_of(spec)
            .iter()
            .map(|w| match w {
                Which::Height(i) => i.to_string(),
                Which::Scatter { rule, falloff } => format!("scatter.{rule}.{falloff}"),
            })
            .collect::<Vec<_>>();
        Err(format!(
            "{} is no line falloff ({there}); {}",
            self.label(spec),
            if lines.is_empty() {
                "the recipe has none".to_string()
            } else {
                format!("its lines: {}", lines.join(", "))
            }
        ))
    }
}

/// Every line falloff in `spec`, height layers first.
pub(super) fn lines_of(spec: &TerrainSpec) -> Vec<Which> {
    let heights = (0..spec.height_layers.len()).map(Which::Height);
    let scatter = spec.scatter.iter().enumerate().flat_map(|(rule, r)| {
        (0..r.falloff.len()).map(move |falloff| Which::Scatter { rule, falloff })
    });
    heights
        .chain(scatter)
        .filter(|w| w.of(spec).is_some())
        .collect()
}

// ─── The edits ──────────────────────────────────────────────────────────────

/// A map coordinate as the save writes it: on the map, to 1e-4 (half a
/// texel of a 4097² bake, 0.2 m of a 2 km one), so a dragged point is
/// `0.6234`, not seventeen digits.
pub(super) fn round_uv(x: f64) -> f64 {
    (x.clamp(0.0, 1.0) * 1e4).round() / 1e4
}

fn round_to(x: f64, scale: f64) -> f64 {
    (x * scale).round() / scale
}

/// Point `i`'s radius, as the bake reads it (`procgen::line_shape`).
pub(super) fn radius_of(f: &FalloffLayer, i: usize) -> f64 {
    f.radii.get(i).copied().unwrap_or(f.radius).max(0.0)
}

/// Point `i`'s weight, as the bake reads it.
pub(super) fn weight_of(f: &FalloffLayer, i: usize) -> f64 {
    f.weights.get(i).copied().unwrap_or(1.0).max(0.0)
}

/// `list` grown to `n` entries of what a missing one reads as.
fn pad(list: &mut Vec<f64>, n: usize, reads_as: f64) {
    if list.len() < n {
        list.resize(n, reads_as);
    }
}

/// Point `i` moved to `uv`.
pub(super) fn move_point(f: &mut FalloffLayer, i: usize, uv: [f64; 2]) {
    if let Some(p) = f.points.get_mut(i) {
        *p = [round_uv(uv[0]), round_uv(uv[1])];
    }
}

/// A new point `t` along segment `seg` (from point `seg` to the next), its
/// radius and weight eased between theirs as the bake eases them, so the
/// shape is the same until it moves. Its index.
pub(super) fn insert_point(f: &mut FalloffLayer, seg: usize, t: f64) -> usize {
    let (Some(&a), Some(&b)) = (f.points.get(seg), f.points.get(seg + 1)) else {
        return seg;
    };
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: f64, y: f64| x + (y - x) * t;
    let n = f.points.len();
    // Its own entries only in a list the recipe writes
    if !f.radii.is_empty() {
        let r = lerp(radius_of(f, seg), radius_of(f, seg + 1));
        pad(&mut f.radii, n, f.radius);
        f.radii.insert(seg + 1, round_to(r, 1e5));
    }
    if !f.weights.is_empty() {
        let w = lerp(weight_of(f, seg), weight_of(f, seg + 1));
        pad(&mut f.weights, n, 1.0);
        f.weights.insert(seg + 1, round_to(w, 1e3));
    }
    let at = [lerp(a[0], b[0]), lerp(a[1], b[1])];
    f.points.insert(seg + 1, [round_uv(at[0]), round_uv(at[1])]);
    seg + 1
}

/// A new point at `uv` on the line's nearer end (its first with none),
/// taking that end's radius and weight. Its index.
pub(super) fn extend(f: &mut FalloffLayer, uv: [f64; 2]) -> usize {
    let uv = [round_uv(uv[0]), round_uv(uv[1])];
    let n = f.points.len();
    let dist = |p: [f64; 2]| (p[0] - uv[0]).hypot(p[1] - uv[1]);
    let at_start = n >= 2 && dist(f.points[0]) < dist(f.points[n - 1]);
    let (end, at) = if at_start {
        (0, 0)
    } else {
        (n.saturating_sub(1), n)
    };
    if !f.radii.is_empty() && n > 0 {
        let r = radius_of(f, end);
        pad(&mut f.radii, n, f.radius);
        f.radii.insert(at, r);
    }
    if !f.weights.is_empty() && n > 0 {
        let w = weight_of(f, end);
        pad(&mut f.weights, n, 1.0);
        f.weights.insert(at, w);
    }
    f.points.insert(at, uv);
    at
}

/// Point `i` taken away, with its radius and weight.
pub(super) fn remove_point(f: &mut FalloffLayer, i: usize) {
    if i >= f.points.len() {
        return;
    }
    f.points.remove(i);
    if i < f.radii.len() {
        f.radii.remove(i);
    }
    if i < f.weights.len() {
        f.weights.remove(i);
    }
}

/// Point `i`'s own radius: `radii` written for every point (each as it
/// reads now), then `i`'s.
pub(super) fn set_radius(f: &mut FalloffLayer, i: usize, r: f64) {
    if i >= f.points.len() {
        return;
    }
    pad(&mut f.radii, f.points.len(), f.radius);
    f.radii[i] = round_to(r.clamp(0.0, 1.0), 1e5);
}

/// Point `i`'s own weight, as [`set_radius`].
pub(super) fn set_weight(f: &mut FalloffLayer, i: usize, w: f64) {
    if i >= f.points.len() {
        return;
    }
    pad(&mut f.weights, f.points.len(), 1.0);
    f.weights[i] = round_to(w.clamp(0.0, 8.0), 1e3);
}

/// How the wheel moves a radius: a notch is an eighth more or less, and a
/// radius of nothing grows from this share of the map.
const WHEEL_RADIUS_STEP: f64 = 1.125;
const WHEEL_RADIUS_FLOOR: f64 = 0.002;
/// How the wheel moves a weight: a notch a twentieth, held to 0..1.
const WHEEL_WEIGHT_STEP: f64 = 0.05;

/// Point `i`'s radius after `notches` of the wheel.
pub(super) fn wheel_radius(f: &FalloffLayer, i: usize, notches: f32) -> f64 {
    let r = radius_of(f, i);
    if notches > 0.0 && r < WHEEL_RADIUS_FLOOR {
        return WHEEL_RADIUS_FLOOR;
    }
    let r = r * WHEEL_RADIUS_STEP.powf(notches as f64);
    if r < WHEEL_RADIUS_FLOOR * 0.5 {
        0.0
    } else {
        r
    }
}

/// Point `i`'s weight after `notches` of the wheel.
pub(super) fn wheel_weight(f: &FalloffLayer, i: usize, notches: f32) -> f64 {
    (weight_of(f, i) + WHEEL_WEIGHT_STEP * notches as f64).clamp(0.0, 1.0)
}

// ─── Undo ───────────────────────────────────────────────────────────────────

/// A line's three lists, as they were before an edit.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Snapshot {
    which: Which,
    points: Vec<[f64; 2]>,
    radii: Vec<f64>,
    weights: Vec<f64>,
}

impl Snapshot {
    fn of(which: Which, f: &FalloffLayer) -> Self {
        Self {
            which,
            points: f.points.clone(),
            radii: f.radii.clone(),
            weights: f.weights.clone(),
        }
    }

    /// Laid back into `spec`; false when its line is gone.
    fn lay(&self, spec: &mut TerrainSpec) -> bool {
        let Some(f) = self.which.of_mut(spec) else {
            return false;
        };
        f.points.clone_from(&self.points);
        f.radii.clone_from(&self.radii);
        f.weights.clone_from(&self.weights);
        true
    }
}

/// What kind of edit a step is: a run of one kind close together (the
/// wheel's notches, a panel field dragged) is one step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Gesture {
    Drag,
    Add,
    Remove,
    /// The wheel over `point`: its radius, or its weight
    Wheel {
        point: usize,
        weight: bool,
    },
    Panel,
}

impl Gesture {
    fn runs_on(self) -> bool {
        matches!(self, Gesture::Wheel { .. } | Gesture::Panel)
    }
}

/// How close together a run's edits are.
const RUN_GAP: Duration = Duration::from_millis(700);
/// The most steps kept.
const MOST_STEPS: usize = 200;

// ─── The state ──────────────────────────────────────────────────────────────

/// What the pointer is over.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Hover {
    Nothing,
    Point(usize),
    /// `t` along segment `seg`, from point `seg` to the next.
    Segment {
        seg: usize,
        t: f64,
    },
}

/// The line being drawn, its chosen point, the drag under way, and the
/// undo steps.
pub(super) struct LineEdit {
    pub which: Option<Which>,
    pub selected: Option<usize>,
    pub hover: Hover,
    /// The point being dragged, and whether it has moved yet
    drag: Option<(usize, bool)>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_step: Option<(Gesture, Which, Instant)>,
    /// The overlay's last shapes and what they were made from
    drawn: Option<(DrawnKey, Drawn)>,
}

impl LineEdit {
    pub fn new(which: Option<Which>) -> Self {
        Self {
            which,
            selected: None,
            hover: Hover::Nothing,
            drag: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last_step: None,
            drawn: None,
        }
    }

    /// Draw `which` over the ground (or none), its points unchosen.
    pub fn choose(&mut self, which: Option<Which>) {
        if self.which != which {
            self.which = which;
            self.selected = None;
            self.hover = Hover::Nothing;
            self.drag = None;
        }
    }

    /// The chosen line, while it is still a line of `spec` (an edit of the
    /// height layers may have taken it away).
    pub fn line<'a>(&self, spec: &'a TerrainSpec) -> Option<(Which, &'a FalloffLayer)> {
        let which = self.which?;
        which.of(spec).map(|f| (which, f))
    }

    pub fn dragging(&self) -> Option<usize> {
        self.drag.map(|(i, _)| i)
    }

    /// A drag of point `i` begins (its undo step taken by the caller).
    pub fn grab(&mut self, i: usize) {
        self.selected = Some(i);
        self.drag = Some((i, false));
    }

    /// The drag moved its point.
    pub fn moved(&mut self) {
        if let Some((_, m)) = &mut self.drag {
            *m = true;
        }
    }

    /// The drag ends; whether it moved anything.
    pub fn release(&mut self) -> bool {
        self.drag.take().is_some_and(|(_, m)| m)
    }

    /// Keep what the line was before an edit of kind `gesture`, unless it
    /// carries on a run of the same kind. Clears the redo steps.
    pub fn step(&mut self, gesture: Gesture, which: Which, f: &FalloffLayer) {
        let now = Instant::now();
        let runs_on = self.last_step.is_some_and(|(g, w, at)| {
            g == gesture && w == which && gesture.runs_on() && now.duration_since(at) < RUN_GAP
        });
        self.last_step = Some((gesture, which, now));
        if runs_on {
            return;
        }
        self.undo.push(Snapshot::of(which, f));
        if self.undo.len() > MOST_STEPS {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// `spec` with the last step undone, and the line chosen again; `None`
    /// with nothing to undo.
    pub fn undo(&mut self, spec: &TerrainSpec) -> Option<TerrainSpec> {
        Self::swap(&mut self.undo, &mut self.redo, spec).map(|(s, which)| {
            self.after_swap(which);
            s
        })
    }

    /// `spec` with the last undone step done again.
    pub fn redo(&mut self, spec: &TerrainSpec) -> Option<TerrainSpec> {
        Self::swap(&mut self.redo, &mut self.undo, spec).map(|(s, which)| {
            self.after_swap(which);
            s
        })
    }

    fn after_swap(&mut self, which: Which) {
        self.choose(Some(which));
        self.last_step = None;
        self.selected = None;
    }

    fn swap(
        from: &mut Vec<Snapshot>,
        to: &mut Vec<Snapshot>,
        spec: &TerrainSpec,
    ) -> Option<(TerrainSpec, Which)> {
        while let Some(step) = from.pop() {
            let mut out = spec.clone();
            let Some(now) = step.which.of(spec) else {
                // Its line is gone: the step with it
                continue;
            };
            to.push(Snapshot::of(step.which, now));
            step.lay(&mut out);
            return Some((out, step.which));
        }
        None
    }

    /// The file was read again: steps of the old recipe go.
    pub fn forget(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.last_step = None;
        self.drag = None;
        self.selected = None;
    }

    /// The overlay's shapes of `f` over `ground` through `camera` on a
    /// screen of `size` points, kept until any of them moves. `ground_rev`
    /// moves whenever the drawn heights do.
    pub fn drawn(
        &mut self,
        f: &FalloffLayer,
        ground: &Ground<'_>,
        ground_rev: u64,
        camera: &Camera,
        size: egui::Vec2,
    ) -> &Drawn {
        let key = DrawnKey {
            view: camera.view_projection_matrix(),
            size: [size.x, size.y],
            ground_rev,
            line: f.clone(),
        };
        if self.drawn.as_ref().is_none_or(|(k, _)| *k != key) {
            let made = drawn(f, ground, camera, size);
            self.drawn = Some((key, made));
        }
        &self.drawn.as_ref().expect("made above").1
    }
}

// ─── Over the ground ────────────────────────────────────────────────────────

/// What the shapes were made from.
#[derive(Debug, Clone, PartialEq)]
struct DrawnKey {
    view: [[f32; 4]; 4],
    size: [f32; 2],
    ground_rev: u64,
    line: FalloffLayer,
}

/// How far over the drawn ground the line and its rings sit, metres.
const LIFT: f32 = 0.25;
/// Samples round a ring.
const RING_SAMPLES: usize = 72;
/// The most samples along a segment or an edge.
const MOST_ALONG: usize = 160;
/// How near a point the pointer is over it, points.
pub(super) const POINT_PICK: f32 = 11.0;
/// How near a segment the pointer is over it, points.
pub(super) const SEGMENT_PICK: f32 = 7.0;

/// A sample of a path over the ground: where on the screen (`None` off it
/// or off the map) and whether the eye sees it over the ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Sample {
    pub at: Option<egui::Pos2>,
    pub seen: bool,
}

/// The overlay's shapes on the screen.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Drawn {
    /// Each segment's samples, with how far along it each is
    pub segments: Vec<Vec<(Sample, f64)>>,
    /// The band's whole edge: each point's `radius` ring, and the edges
    /// along each segment either side
    pub whole: Vec<Vec<Sample>>,
    /// Where it has faded to nothing: `radius + width`, the same way
    pub gone: Vec<Vec<Sample>>,
    /// Each point, as a sample
    pub points: Vec<Sample>,
    /// Points a metre at one unit of depth, and each point's depth: the
    /// size of things at a point
    pub metre_at: Vec<f32>,
}

/// `uv` on the ground, lifted, through `camera`.
fn sample(uv: [f64; 2], ground: &Ground<'_>, camera: &Camera, size: egui::Vec2) -> Sample {
    let nothing = Sample {
        at: None,
        seen: false,
    };
    if !(0.0..=1.0).contains(&uv[0]) || !(0.0..=1.0).contains(&uv[1]) {
        return nothing;
    }
    let (x, z) = (uv[0] as f32 * ground.width, uv[1] as f32 * ground.depth);
    let Some(h) = ground.at(x, z) else {
        return nothing;
    };
    let p = [x, h + LIFT, z];
    match project(camera, size, p) {
        Some((at, _)) => Sample {
            at: Some(at),
            seen: ground.sees(camera.position_array(), p, ground.top()),
        },
        None => nothing,
    }
}

/// How many samples a path of `len` (map units) takes: one a cell and a
/// half of the ground.
fn samples_along(len: f64, ground: &Ground<'_>) -> usize {
    let metres = len * ground.width.max(ground.depth) as f64;
    ((metres / (ground.cell() as f64 * 1.5)).ceil() as usize).clamp(1, MOST_ALONG)
}

/// A ring of `r` (map units) round `c`; none smaller than half a cell.
fn ring(
    c: [f64; 2],
    r: f64,
    ground: &Ground<'_>,
    camera: &Camera,
    size: egui::Vec2,
) -> Option<Vec<Sample>> {
    let cell = ground.cell() as f64 / ground.width.max(ground.depth) as f64;
    if r < cell * 0.5 {
        return None;
    }
    Some(
        (0..=RING_SAMPLES)
            .map(|k| {
                let a = k as f64 / RING_SAMPLES as f64 * std::f64::consts::TAU;
                sample(
                    [c[0] + r * a.cos(), c[1] + r * a.sin()],
                    ground,
                    camera,
                    size,
                )
            })
            .collect(),
    )
}

/// The shapes of line `f` over `ground` through `camera` on a screen of
/// `size` points.
pub(super) fn drawn(
    f: &FalloffLayer,
    ground: &Ground<'_>,
    camera: &Camera,
    size: egui::Vec2,
) -> Drawn {
    let mut out = Drawn::default();
    let width = f.width.max(0.0);
    let focal = camera.projection_matrix()[1][1] * size.y * 0.5;
    for (i, &p) in f.points.iter().enumerate() {
        out.points.push(sample(p, ground, camera, size));
        let (x, z) = (p[0] as f32 * ground.width, p[1] as f32 * ground.depth);
        let h = ground.at(x, z).unwrap_or(0.0);
        out.metre_at.push(
            project(camera, size, [x, h + LIFT, z]).map_or(0.0, |(_, w)| focal / w.max(1e-3)),
        );
        let r = radius_of(f, i);
        out.whole.extend(ring(p, r, ground, camera, size));
        if width > 0.0 {
            out.gone.extend(ring(p, r + width, ground, camera, size));
        }
    }
    for (seg, pair) in f.points.windows(2).enumerate() {
        let (a, b) = (pair[0], pair[1]);
        let e = [b[0] - a[0], b[1] - a[1]];
        let len = e[0].hypot(e[1]);
        let n = samples_along(len, ground);
        let at = |t: f64, off: f64| {
            let normal = if len > 1e-12 {
                [-e[1] / len, e[0] / len]
            } else {
                [0.0, 0.0]
            };
            [
                a[0] + e[0] * t + normal[0] * off,
                a[1] + e[1] * t + normal[1] * off,
            ]
        };
        out.segments.push(
            (0..=n)
                .map(|k| {
                    let t = k as f64 / n as f64;
                    (sample(at(t, 0.0), ground, camera, size), t)
                })
                .collect(),
        );
        if len < 1e-9 {
            continue;
        }
        let (ra, rb) = (radius_of(f, seg), radius_of(f, seg + 1));
        let edge = |side: f64, grow: f64| -> Vec<Sample> {
            (0..=n)
                .map(|k| {
                    let t = k as f64 / n as f64;
                    let r = ra + (rb - ra) * t + grow;
                    sample(at(t, side * r), ground, camera, size)
                })
                .collect()
        };
        let cell = ground.cell() as f64 / ground.width.max(ground.depth) as f64;
        if ra.max(rb) >= cell * 0.5 {
            out.whole.push(edge(1.0, 0.0));
            out.whole.push(edge(-1.0, 0.0));
        }
        if width > 0.0 {
            out.gone.push(edge(1.0, width));
            out.gone.push(edge(-1.0, width));
        }
    }
    out
}

/// The point or segment under `at` (points on the screen): the nearest
/// point within [`POINT_PICK`], seen ones first, else the nearest seen
/// stretch of a segment within [`SEGMENT_PICK`].
pub(super) fn pick(drawn: &Drawn, at: egui::Pos2) -> Hover {
    let mut best: Option<(f32, usize)> = None;
    for (i, s) in drawn.points.iter().enumerate() {
        let Some(p) = s.at else { continue };
        // A hidden point is picked only where no seen one is near
        let d = (p - at).length() + if s.seen { 0.0 } else { POINT_PICK };
        if d <= POINT_PICK * 2.0 && (p - at).length() <= POINT_PICK && best.is_none_or(|b| d < b.0)
        {
            best = Some((d, i));
        }
    }
    if let Some((_, i)) = best {
        return Hover::Point(i);
    }
    let mut near: Option<(f32, usize, f64)> = None;
    for (seg, samples) in drawn.segments.iter().enumerate() {
        for pair in samples.windows(2) {
            let ((s0, t0), (s1, t1)) = (pair[0], pair[1]);
            let (Some(p0), Some(p1)) = (s0.at, s1.at) else {
                continue;
            };
            if !(s0.seen && s1.seen) {
                continue;
            }
            let e = p1 - p0;
            let k = if e.length_sq() > 1e-6 {
                ((at - p0).dot(e) / e.length_sq()).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let d = (at - (p0 + e * k)).length();
            if d <= SEGMENT_PICK && near.is_none_or(|n| d < n.0) {
                near = Some((d, seg, t0 + (t1 - t0) * k as f64));
            }
        }
    }
    match near {
        Some((_, seg, t)) => Hover::Segment { seg, t },
        None => Hover::Nothing,
    }
}

// ─── Painting ───────────────────────────────────────────────────────────────

/// What a line does to the land, as its colour: a gully or a couloir it
/// carves (cold), a ridge or a spine it raises (warm), a mask it cuts out
/// or keeps (chalk).
pub(super) fn tint_of(f: &FalloffLayer) -> egui::Color32 {
    match f.blend {
        FalloffBlend::Add if f.amplitude < 0.0 => egui::Color32::from_rgb(112, 196, 255),
        FalloffBlend::Add => egui::Color32::from_rgb(255, 184, 86),
        _ if f.invert => egui::Color32::from_rgb(255, 132, 140),
        _ => egui::Color32::from_rgb(238, 236, 228),
    }
}

fn with_alpha(c: egui::Color32, a: f32) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8)
}

/// The runs of `samples` that can be drawn (on the screen), each seen or
/// hidden, a hidden run joined to its seen neighbours.
fn runs(samples: impl Iterator<Item = Sample>) -> Vec<(Vec<egui::Pos2>, bool)> {
    let mut out: Vec<(Vec<egui::Pos2>, bool)> = Vec::new();
    let mut open = false;
    for s in samples {
        let Some(p) = s.at else {
            open = false;
            continue;
        };
        match out.last_mut() {
            Some((pts, seen)) if open && *seen == s.seen => pts.push(p),
            Some((pts, _)) if open => {
                let last = *pts.last().expect("a run has a point");
                out.push((vec![last, p], s.seen));
            }
            _ => out.push((vec![p], s.seen)),
        }
        open = true;
    }
    out.retain(|(pts, _)| pts.len() >= 2);
    out
}

/// Paint `f`'s shapes `drawn` with `painter` over a screen at `origin`:
/// what the ground hides faint, `selected` and `hover` marked, and a
/// caption naming the line.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint(
    painter: &egui::Painter,
    rect: egui::Rect,
    f: &FalloffLayer,
    drawn: &Drawn,
    selected: Option<usize>,
    hover: Hover,
    caption: &str,
    metres_a_unit: f32,
) {
    let off = rect.min.to_vec2();
    let tint = tint_of(f);
    let ink = egui::Color32::from_rgb(244, 242, 236);
    let halo = egui::Color32::from_rgba_unmultiplied(12, 16, 22, 170);
    let stroke_runs = |samples: &[Sample], stroke: f32, colour: egui::Color32, dashed: bool| {
        for (pts, seen) in runs(samples.iter().copied()) {
            let pts: Vec<egui::Pos2> = pts.into_iter().map(|p| p + off).collect();
            let c = if seen {
                colour
            } else {
                with_alpha(colour, 0.28)
            };
            let s = egui::Stroke::new(stroke, c);
            if dashed || !seen {
                painter.extend(egui::Shape::dashed_line(&pts, s, 5.0, 4.0));
            } else {
                painter.add(egui::Shape::line(pts, s));
            }
        }
    };

    // Where it fades to nothing, then where it is whole
    for g in &drawn.gone {
        stroke_runs(g, 1.0, with_alpha(tint, 0.55), true);
    }
    for w in &drawn.whole {
        stroke_runs(w, 1.4, with_alpha(tint, 0.9), false);
    }
    // The line itself: a dark halo under a bright core
    for (seg, samples) in drawn.segments.iter().enumerate() {
        let plain: Vec<Sample> = samples.iter().map(|(s, _)| *s).collect();
        let lit = matches!(hover, Hover::Segment { seg: s, .. } if s == seg);
        stroke_runs(&plain, if lit { 6.0 } else { 4.5 }, halo, false);
        stroke_runs(&plain, if lit { 3.0 } else { 2.0 }, ink, false);
    }
    // Where a click on the segment would add a point
    if let Hover::Segment { seg, t } = hover {
        if let Some(at) = drawn.segments.get(seg).and_then(|s| at_along(s, t)) {
            let at = at + off;
            painter.circle(at, 4.5, halo, egui::Stroke::new(1.5, ink));
            painter.text(
                at + egui::vec2(9.0, -9.0),
                egui::Align2::LEFT_BOTTOM,
                "+",
                egui::FontId::proportional(14.0),
                ink,
            );
        }
    }

    // The points, filled by weight, numbered
    let font = egui::FontId::proportional(11.5);
    for (i, s) in drawn.points.iter().enumerate() {
        let Some(at) = s.at else { continue };
        let at = at + off;
        let chosen = selected == Some(i);
        let over = hover == Hover::Point(i);
        let r = if chosen || over { 7.5 } else { 6.0 };
        let fade = if s.seen { 1.0 } else { 0.4 };
        let w = weight_of(f, i).min(1.0) as f32;
        painter.circle_filled(at, r + 1.6, with_alpha(halo, 0.85 * fade));
        painter.circle(
            at,
            r,
            with_alpha(tint, w * 0.9 * fade),
            egui::Stroke::new(1.6, with_alpha(if chosen { ink } else { tint }, fade)),
        );
        if chosen {
            painter.circle_stroke(at, r + 4.0, egui::Stroke::new(1.2, with_alpha(ink, 0.8)));
        }
        let label = at + egui::vec2(r + 4.0, -r - 1.0);
        painter.text(
            label + egui::vec2(1.0, 1.0),
            egui::Align2::LEFT_BOTTOM,
            i.to_string(),
            font.clone(),
            halo,
        );
        painter.text(
            label,
            egui::Align2::LEFT_BOTTOM,
            i.to_string(),
            font.clone(),
            with_alpha(ink, fade),
        );
    }

    // The chosen or hovered point's numbers, in metres
    let tagged = match hover {
        Hover::Point(i) => Some(i),
        _ => selected,
    };
    if let Some(i) = tagged {
        if let Some(at) = drawn.points.get(i).and_then(|s| s.at) {
            let text = format!(
                "{i}   r {:.1} m   w {:.2}",
                radius_of(f, i) as f32 * metres_a_unit,
                weight_of(f, i)
            );
            tag(painter, at + off + egui::vec2(14.0, 10.0), &text);
        }
    }
    caption_box(painter, rect, caption);
}

/// The screen point `t` along a segment's samples.
fn at_along(samples: &[(Sample, f64)], t: f64) -> Option<egui::Pos2> {
    samples.windows(2).find_map(|pair| {
        let ((s0, t0), (s1, t1)) = (pair[0], pair[1]);
        if !(t0..=t1).contains(&t) {
            return None;
        }
        let (p0, p1) = (s0.at?, s1.at?);
        let k = if t1 > t0 {
            ((t - t0) / (t1 - t0)) as f32
        } else {
            0.0
        };
        Some(p0 + (p1 - p0) * k)
    })
}

/// A small dark label at `at`.
fn tag(painter: &egui::Painter, at: egui::Pos2, text: &str) {
    let galley = painter.layout_no_wrap(
        text.to_string(),
        egui::FontId::proportional(12.0),
        egui::Color32::from_rgb(236, 238, 242),
    );
    let frame = egui::Rect::from_min_size(at, galley.size() + egui::vec2(12.0, 6.0));
    painter.rect_filled(
        frame,
        4.0,
        egui::Color32::from_rgba_unmultiplied(18, 22, 28, 210),
    );
    painter.galley(
        at + egui::vec2(6.0, 3.0),
        galley,
        egui::Color32::from_rgb(236, 238, 242),
    );
}

/// The line's name and what the pointer does, at the top of the screen.
fn caption_box(painter: &egui::Painter, rect: egui::Rect, caption: &str) {
    let galley = painter.layout(
        caption.to_string(),
        egui::FontId::proportional(13.0),
        egui::Color32::from_rgb(236, 238, 242),
        (rect.width() - 40.0).max(120.0),
    );
    let size = galley.size() + egui::vec2(20.0, 12.0);
    let frame = egui::Rect::from_min_size(
        egui::pos2(rect.center().x - size.x * 0.5, rect.min.y + 12.0),
        size,
    );
    painter.rect_filled(
        frame,
        6.0,
        egui::Color32::from_rgba_unmultiplied(18, 22, 28, 200),
    );
    painter.galley(
        frame.min + egui::vec2(10.0, 6.0),
        galley,
        egui::Color32::from_rgb(236, 238, 242),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(points: &[[f64; 2]]) -> FalloffLayer {
        FalloffLayer {
            shape: FalloffShape::Line,
            points: points.to_vec(),
            radius: 0.02,
            width: 0.03,
            ..FalloffLayer::default()
        }
    }

    /// The bake's mask of `f` over a 65² grid.
    fn mask(f: &FalloffLayer) -> Vec<f64> {
        (0..65 * 65)
            .map(|i| {
                let (u, v) = ((i % 65) as f64 / 64.0, (i / 65) as f64 / 64.0);
                crate::procgen::falloff_mask(f, u, v)
            })
            .collect()
    }

    #[test]
    fn a_line_is_named_by_its_index_or_its_rule_and_falloff() {
        assert_eq!(Which::parse("5"), Ok(Which::Height(5)));
        assert_eq!(Which::parse("height_layers.2"), Ok(Which::Height(2)));
        assert_eq!(
            Which::parse("scatter.0.1"),
            Ok(Which::Scatter {
                rule: 0,
                falloff: 1
            })
        );
        assert!(Which::parse("scatter.1").is_err());
        assert!(Which::parse("gully").is_err());
    }

    /// A point added on a segment takes the radius and weight the bake
    /// eases to there, so the mask is the same until it moves.
    #[test]
    fn a_point_added_on_a_segment_moves_no_height() {
        let mut f = line(&[[0.2, 0.2], [0.8, 0.3], [0.7, 0.9]]);
        f.radii = vec![0.01, 0.04, 0.02];
        f.weights = vec![1.0, 0.5, 0.0];
        let before = mask(&f);
        let i = insert_point(&mut f, 1, 0.5);
        assert_eq!(i, 2);
        assert_eq!(f.points[2], [0.75, 0.6]);
        assert_eq!(f.radii, vec![0.01, 0.04, 0.03, 0.02]);
        assert_eq!(f.weights, vec![1.0, 0.5, 0.25, 0.0]);
        let after = mask(&f);
        let worst = before
            .iter()
            .zip(&after)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        assert!(worst < 1e-6, "the mask moved by {worst}");
    }

    /// A line with no radii writes none for a point added: the list the
    /// recipe left out stays out.
    #[test]
    fn a_point_added_writes_no_list_the_recipe_left_out() {
        let mut f = line(&[[0.2, 0.2], [0.8, 0.3]]);
        insert_point(&mut f, 0, 0.25);
        assert_eq!(f.points.len(), 3);
        assert!(f.radii.is_empty() && f.weights.is_empty());
        extend(&mut f, [0.1, 0.1]);
        assert_eq!(f.points[0], [0.1, 0.1], "the nearer end is the first");
        extend(&mut f, [0.95, 0.35]);
        assert_eq!(f.points[4], [0.95, 0.35]);
        assert!(f.radii.is_empty() && f.weights.is_empty());
    }

    #[test]
    fn a_points_radius_writes_every_points_as_it_reads() {
        let mut f = line(&[[0.2, 0.2], [0.5, 0.5], [0.8, 0.3]]);
        set_radius(&mut f, 1, 0.0123456);
        assert_eq!(f.radii, vec![0.02, 0.01235, 0.02]);
        set_weight(&mut f, 2, 0.3333);
        assert_eq!(f.weights, vec![1.0, 1.0, 0.333]);
        remove_point(&mut f, 1);
        assert_eq!(f.points, vec![[0.2, 0.2], [0.8, 0.3]]);
        assert_eq!(f.radii, vec![0.02, 0.02]);
        assert_eq!(f.weights, vec![1.0, 0.333]);
    }

    #[test]
    fn the_wheel_grows_a_radius_from_nothing_and_shrinks_it_back() {
        let mut f = line(&[[0.5, 0.5]]);
        f.radius = 0.0;
        let r = wheel_radius(&f, 0, 1.0);
        assert_eq!(r, WHEEL_RADIUS_FLOOR);
        set_radius(&mut f, 0, r);
        assert!(wheel_radius(&f, 0, 2.0) > r);
        assert_eq!(wheel_radius(&f, 0, -8.0), 0.0);
        assert!((wheel_weight(&f, 0, -3.0) - 0.85).abs() < 1e-9);
        assert_eq!(wheel_weight(&f, 0, 3.0), 1.0);
    }

    #[test]
    fn a_step_undone_and_done_again() {
        let mut spec = TerrainSpec::default_spec("t");
        spec.height_layers
            .push(HeightLayer::Falloff(line(&[[0.2, 0.2], [0.8, 0.3]])));
        let which = Which::Height(spec.height_layers.len() - 1);
        let mut edit = LineEdit::new(Some(which));
        let before = spec.clone();
        edit.step(Gesture::Drag, which, which.of(&spec).unwrap());
        move_point(which.of_mut(&mut spec).unwrap(), 0, [0.3, 0.4]);
        let edited = spec.clone();

        let undone = edit.undo(&spec).expect("a step");
        assert_eq!(which.of(&undone), which.of(&before));
        assert!(edit.undo(&undone).is_none());
        let redone = edit.redo(&undone).expect("a step undone");
        assert_eq!(which.of(&redone), which.of(&edited));
    }

    #[test]
    fn the_wheels_notches_are_one_step() {
        let f = line(&[[0.2, 0.2]]);
        let mut edit = LineEdit::new(Some(Which::Height(0)));
        let notch = Gesture::Wheel {
            point: 0,
            weight: false,
        };
        for _ in 0..5 {
            edit.step(notch, Which::Height(0), &f);
        }
        edit.step(Gesture::Drag, Which::Height(0), &f);
        edit.step(Gesture::Drag, Which::Height(0), &f);
        assert_eq!(edit.undo.len(), 3);
    }

    #[test]
    fn check_names_what_is_there_instead() {
        let spec: TerrainSpec = toml::from_str(include_str!(
            "../../../../../../tests/fixtures/scenes/terrain/lines.terrain.toml"
        ))
        .unwrap();
        assert!(Which::Height(2).check(&spec).is_ok());
        let err = Which::Height(0).check(&spec).unwrap_err();
        assert!(
            err.contains("Gradient falloff") && err.contains("its lines: 2, 5, 6"),
            "{err}"
        );
        assert!(Which::Height(40)
            .check(&spec)
            .unwrap_err()
            .contains("8 height layers"));
    }
}
