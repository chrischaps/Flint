//! Curve and gradient editors: a small egui painter widget over
//! `(t, value)` keys in `t ∈ [0, 1]`.
//!
//! Interaction:
//! - drag a key to move it (t clamped between its neighbours, value to the range)
//! - double-click empty space to add a key
//! - right-click a key to remove it (never below two keys)
//! - hold Shift while dragging to lock t
//! - the wheel zooms `t` about the pointer, Ctrl+wheel or a pinch zooms both
//!   axes; a drag in empty space (or a middle drag anywhere) pans, and the
//!   `×n` chip in the corner puts the whole curve back (#1360)
//!
//! The zoom is the editor's own [`CurveView`], not an `egui::Scene`: a Scene
//! scales what it holds, so keys, strokes and text would grow with the zoom,
//! where here only the data spreads out and every key stays a key's size.
//! A key is placed through the view and read back through it, so it drags to
//! the value under the pointer at any zoom.
//!
//! Pure egui; no engine dependencies, so the particle editor, the scene
//! inspector and game debug panels can all share it (ADR 0068).

use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2};

/// What happened this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct CurveResponse {
    /// Keys changed (dragging counts every frame).
    pub changed: bool,
    /// A drag ended or a key was added/removed — a good moment to push undo.
    pub committed: bool,
}

/// Curve sampling callback: `(keys, t) -> value`.
pub type Sampler = dyn Fn(&[[f32; 2]], f32) -> f32;

const KEY_RADIUS: f32 = 5.0;
const HIT_RADIUS: f32 = 9.0;

/// How far in a view can go: a 256th of the domain across the widget.
pub const MAX_ZOOM: f32 = 256.0;

/// How much one point of wheel zooms: a notch (40 points) is about 17%.
const WHEEL_ZOOM: f32 = 0.004;

/// One axis of what an editor shows: the stretch `lo..hi` of its domain
/// laid across the widget (#1360). `lo < hi`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub lo: f32,
    pub hi: f32,
}

impl Span {
    pub const fn new(lo: f32, hi: f32) -> Self {
        Self { lo, hi }
    }

    pub fn len(&self) -> f32 {
        self.hi - self.lo
    }

    /// Where `x` is across the span: 0 at `lo`, 1 at `hi`.
    pub fn to_unit(&self, x: f32) -> f32 {
        (x - self.lo) / self.len()
    }

    /// The value at `u` across the span.
    pub fn from_unit(&self, u: f32) -> f32 {
        self.lo + u * self.len()
    }

    /// Zoom by `factor` (over 1: in) about the value at `u` across, so that
    /// value stays where it is; never wider than `full` nor narrower than a
    /// [`MAX_ZOOM`]th of it, and never past its ends.
    pub fn zoom_about(&mut self, u: f32, factor: f32, full: Span) {
        let at = self.from_unit(u);
        let len = (self.len() / factor).clamp(full.len() / MAX_ZOOM, full.len());
        self.lo = at - u * len;
        self.hi = self.lo + len;
        self.keep_in(full);
    }

    /// Move the content `du` of the widget's width along (a drag right is
    /// positive): the span slides the other way, stopping at `full`'s ends.
    pub fn pan(&mut self, du: f32, full: Span) {
        let d = du * self.len();
        self.lo -= d;
        self.hi -= d;
        self.keep_in(full);
    }

    fn keep_in(&mut self, full: Span) {
        let len = self.len().min(full.len());
        let lo = self.lo.clamp(full.lo, full.hi - len);
        *self = Span::new(lo, lo + len);
    }

    /// How many times narrower than `full` this is.
    pub fn zoom(&self, full: Span) -> f32 {
        full.len() / self.len()
    }
}

/// What part of a curve's domain the editor shows: `t` across, the value up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CurveView {
    pub t: Span,
    pub v: Span,
}

impl CurveView {
    /// The whole domain: `t` 0 to 1, the value over `range`.
    pub fn full(range: &std::ops::RangeInclusive<f32>) -> Self {
        let lo = range.start().min(*range.end());
        let hi = range.start().max(*range.end()).max(lo + 1e-6);
        Self {
            t: Span::new(0.0, 1.0),
            v: Span::new(lo, hi),
        }
    }

    /// Where `(t, v)` is drawn in `inner`; off it when the view doesn't
    /// hold the point.
    pub fn to_screen(&self, inner: Rect, t: f32, v: f32) -> Pos2 {
        Pos2::new(
            inner.left() + self.t.to_unit(t) * inner.width(),
            inner.bottom() - self.v.to_unit(v) * inner.height(),
        )
    }

    /// The `[t, v]` drawn at `p` in `inner`: [`Self::to_screen`]'s inverse.
    pub fn from_screen(&self, inner: Rect, p: Pos2) -> [f32; 2] {
        [
            self.t.from_unit((p.x - inner.left()) / inner.width()),
            self.v.from_unit((inner.bottom() - p.y) / inner.height()),
        ]
    }

    /// Zoom both axes by `factor` about the point drawn at `p`.
    pub fn zoom_about(&mut self, inner: Rect, p: Pos2, factor: Vec2, full: CurveView) {
        let u = (p.x - inner.left()) / inner.width();
        let w = (inner.bottom() - p.y) / inner.height();
        self.t.zoom_about(u, factor.x, full.t);
        self.v.zoom_about(w, factor.y, full.v);
    }

    /// Move the content by a drag of `delta` points.
    pub fn pan(&mut self, inner: Rect, delta: Vec2, full: CurveView) {
        self.t.pan(delta.x / inner.width(), full.t);
        self.v.pan(-delta.y / inner.height(), full.v);
    }

    /// How far in the view is, the more zoomed axis's.
    pub fn zoom(&self, full: CurveView) -> f32 {
        self.t.zoom(full.t).max(self.v.zoom(full.v))
    }
}

/// The zoom this frame over a hovered editor, across and up, or `None`
/// with nothing to do. The wheel zooms `t` alone: keys crowded in time are
/// what it is for, and the whole range of values stays in sight. Ctrl+wheel
/// or a pinch (egui's zoom) zooms both axes, for fine work on values; `up`
/// is `None` for an editor with no value axis. The wheel is taken from the
/// panel's scroll only when it zooms: one that would zoom out past the
/// whole curve, or in past [`MAX_ZOOM`], is left for the panel to scroll.
fn wheel_zoom(ui: &egui::Ui, across: f32, up: Option<f32>) -> Option<Vec2> {
    let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
    let factor = Vec2::new((scroll * WHEEL_ZOOM).exp() * pinch, pinch);
    let moves = |f: f32, now: f32| (f > 1.0 && now < MAX_ZOOM) || (f < 1.0 && now > 1.0);
    if !moves(factor.x, across) && !up.is_some_and(|now| moves(factor.y, now)) {
        return None;
    }
    if scroll != 0.0 {
        ui.ctx().input_mut(|i| i.smooth_scroll_delta.y = 0.0);
    }
    Some(factor)
}

/// The grid's step on an axis: a quarter of the domain, halved each time
/// the zoom doubles, so the unzoomed grid is the quarters it always was and
/// a zoomed one keeps four to eight lines across.
fn grid_step(full: Span, zoom: f32) -> f32 {
    full.len() / 4.0 / 2f32.powi(zoom.max(1.0).log2().floor() as i32)
}

/// The `×n` chip that says the view is zoomed, in `rect`'s top right
/// corner; a click on it gives back the whole domain. `true` on that click.
fn reset_chip(ui: &egui::Ui, rect: Rect, id: egui::Id, zoom: f32) -> bool {
    if zoom <= 1.0001 {
        return false;
    }
    let text = if zoom < 10.0 {
        format!("×{zoom:.1}")
    } else {
        format!("×{zoom:.0}")
    };
    let font = egui::FontId::proportional(10.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text, font, ui.visuals().text_color());
    let size = galley.size() + Vec2::new(8.0, 2.0);
    let chip = Rect::from_min_size(
        Pos2::new(rect.right() - size.x - 3.0, rect.top() + 3.0),
        size,
    );
    let response = ui
        .interact(chip, id.with("reset_view"), Sense::click())
        .on_hover_text("show the whole curve");
    // Opaque, with a hairline, so a curve running under it never shows
    // through the number
    let painter = ui.painter_at(rect);
    let widgets = &ui.visuals().widgets;
    let (back, edge) = if response.hovered() {
        (widgets.hovered.bg_fill, widgets.hovered.bg_stroke)
    } else {
        (
            widgets.noninteractive.bg_fill,
            widgets.noninteractive.bg_stroke,
        )
    };
    painter.rect_filled(chip, 3.0, back);
    painter.rect_stroke(chip, 3.0, edge, egui::StrokeKind::Inside);
    painter.galley(
        chip.min + Vec2::new(4.0, 1.0),
        galley,
        ui.visuals().text_color(),
    );
    response.clicked()
}

/// Editor for a scalar curve of `[t, v]` keys.
pub struct CurveEditor<'a> {
    keys: &'a mut Vec<[f32; 2]>,
    range: std::ops::RangeInclusive<f32>,
    height: f32,
    id: egui::Id,
    /// Sample the curve as the user will see it (smoothstep, step...).
    sampler: Option<&'a Sampler>,
    accent: Color32,
}

impl<'a> CurveEditor<'a> {
    pub fn new(
        id_salt: impl std::hash::Hash + std::fmt::Debug,
        keys: &'a mut Vec<[f32; 2]>,
    ) -> Self {
        Self {
            keys,
            range: 0.0..=1.0,
            height: 90.0,
            id: egui::Id::new(id_salt),
            sampler: None,
            accent: Color32::from_rgb(255, 176, 88),
        }
    }

    pub fn range(mut self, range: std::ops::RangeInclusive<f32>) -> Self {
        self.range = range;
        self
    }

    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }

    /// Use the engine's interpolation for the drawn polyline; default is
    /// linear between keys.
    pub fn sampler(mut self, f: &'a Sampler) -> Self {
        self.sampler = Some(f);
        self
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = c;
        self
    }

    /// The view the editor `id_salt` names shows now; the whole curve
    /// until it is zoomed.
    pub fn view(
        ctx: &egui::Context,
        id_salt: impl std::hash::Hash + std::fmt::Debug,
        range: &std::ops::RangeInclusive<f32>,
    ) -> CurveView {
        let id = egui::Id::new(id_salt).with("view");
        ctx.data(|d| d.get_temp(id))
            .unwrap_or_else(|| CurveView::full(range))
    }

    pub fn show(self, ui: &mut egui::Ui) -> CurveResponse {
        let CurveEditor {
            keys,
            range,
            height,
            id,
            sampler,
            accent,
        } = self;
        let mut resp = CurveResponse::default();
        if keys.is_empty() {
            keys.push([0.0, *range.start()]);
            keys.push([1.0, *range.end()]);
            resp.changed = true;
        }
        keys.sort_by(|a, b| a[0].partial_cmp(&b[0]).unwrap_or(std::cmp::Ordering::Equal));

        let width = ui.available_width().max(120.0);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let inner = rect.shrink2(Vec2::new(KEY_RADIUS + 2.0, KEY_RADIUS + 2.0));
        let full = CurveView::full(&range);
        let view_id = id.with("view");
        let pan_id = id.with("pan");
        let mut view: CurveView = ui.data(|d| d.get_temp(view_id)).unwrap_or(full);

        // Zoom about the pointer, before anything is placed, so this frame
        // draws and drags in the view it ends with
        if response.hovered() {
            let zoom = wheel_zoom(ui, view.t.zoom(full.t), Some(view.v.zoom(full.v)));
            if let (Some(p), Some(factor)) = (response.hover_pos(), zoom) {
                view.zoom_about(inner, p, factor, full);
            }
        }

        // A key's value, held to the domain
        let clamp =
            |t: f32, v: f32| -> [f32; 2] { [t.clamp(0.0, 1.0), v.clamp(full.v.lo, full.v.hi)] };
        let to_screen = |view: &CurveView, t: f32, v: f32| -> Pos2 {
            let [t, v] = clamp(t, v);
            view.to_screen(inner, t, v)
        };
        let from_screen = |view: &CurveView, p: Pos2| -> [f32; 2] {
            let [t, v] = view.from_screen(inner, p);
            clamp(t, v)
        };

        // Keys, with interaction: the key within reach of a point, nearest first
        let key_at = |p: Pos2| -> Option<usize> {
            let mut best = HIT_RADIUS * HIT_RADIUS;
            let mut found = None;
            for (i, k) in keys.iter().enumerate() {
                let d = to_screen(&view, k[0], k[1]).distance_sq(p);
                if d < best {
                    best = d;
                    found = Some(i);
                }
            }
            found
        };
        let pointer = response.hover_pos();
        let hovered = pointer.and_then(key_at);

        // Drag state persisted across frames.
        let drag_key: Option<usize> = ui.data(|d| d.get_temp(id));
        let primary_down = ui.input(|i| i.pointer.primary_down());
        let shift = ui.input(|i| i.modifiers.shift);

        let mut active = drag_key;
        let mut panning: bool = ui.data(|d| d.get_temp(pan_id)).unwrap_or(false);
        if active.is_none() && response.drag_started() {
            // The key the press was on: by the time the pointer has moved
            // far enough to be a drag it may be off the key
            let pressed = ui.input(|i| i.pointer.press_origin()).or(pointer);
            match pressed.and_then(key_at) {
                Some(h) if response.drag_started_by(egui::PointerButton::Primary) => {
                    active = Some(h);
                    ui.data_mut(|d| d.insert_temp(id, h));
                }
                _ => panning = true,
            }
        }
        if panning {
            if response.dragged() {
                view.pan(inner, response.drag_delta(), full);
            } else {
                panning = false;
            }
            ui.data_mut(|d| d.insert_temp(pan_id, panning));
        }
        if let Some(i) = active {
            if primary_down {
                if let Some(p) = ui.input(|inp| inp.pointer.interact_pos()) {
                    let [mut t, v] = from_screen(&view, p);
                    if shift {
                        t = keys[i][0];
                    }
                    // Keep order: clamp between neighbours.
                    let lo_t = if i > 0 { keys[i - 1][0] + 1e-4 } else { 0.0 };
                    let hi_t = if i + 1 < keys.len() {
                        keys[i + 1][0] - 1e-4
                    } else {
                        1.0
                    };
                    let t = t.clamp(lo_t.min(hi_t), hi_t.max(lo_t));
                    if keys[i] != [t, v] {
                        keys[i] = [t, v];
                        resp.changed = true;
                    }
                }
            } else {
                ui.data_mut(|d| d.remove::<usize>(id));
                resp.committed = true;
            }
        }

        // Add / remove
        if response.double_clicked() && drag_key.is_none() {
            if let Some(p) = response.interact_pointer_pos() {
                if hovered.is_none() {
                    keys.push(from_screen(&view, p));
                    keys.sort_by(|a, b| {
                        a[0].partial_cmp(&b[0]).unwrap_or(std::cmp::Ordering::Equal)
                    });
                    resp.changed = true;
                    resp.committed = true;
                }
            }
        }
        if response.secondary_clicked() {
            if let Some(h) = hovered {
                if keys.len() > 2 {
                    keys.remove(h);
                    resp.changed = true;
                    resp.committed = true;
                }
            }
        }

        // Background + grid: the domain's quarters, halved as the zoom
        // doubles; the quarters stay the stronger lines
        let painter = ui.painter_at(rect);
        let visuals = ui.visuals();
        painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);
        let major = visuals.weak_text_color().linear_multiply(0.25);
        let minor = visuals.weak_text_color().linear_multiply(0.11);
        for (axis, full_axis, across) in [(view.t, full.t, true), (view.v, full.v, false)] {
            let step = grid_step(full_axis, axis.zoom(full_axis));
            let quarter = full_axis.len() / 4.0;
            let first = ((axis.lo - full_axis.lo) / step).floor() as i64;
            let last = ((axis.hi - full_axis.lo) / step).ceil() as i64;
            for n in first..=last {
                let x = full_axis.lo + n as f32 * step;
                let q = (x - full_axis.lo) / quarter;
                let colour = if (q - q.round()).abs() < 1e-3 {
                    major
                } else {
                    minor
                };
                let u = axis.to_unit(x);
                let line = if across {
                    let x = inner.left() + u * inner.width();
                    [Pos2::new(x, inner.top()), Pos2::new(x, inner.bottom())]
                } else {
                    let y = inner.bottom() - u * inner.height();
                    [Pos2::new(inner.left(), y), Pos2::new(inner.right(), y)]
                };
                painter.line_segment(line, Stroke::new(1.0f32, colour));
            }
        }

        // Sampled polyline, across the t the view shows (finer as it zooms)
        let samples = 64;
        let mut pts = Vec::with_capacity(samples + 1);
        for i in 0..=samples {
            let t = view.t.from_unit(i as f32 / samples as f32);
            let v = match sampler {
                Some(f) => f(keys, t),
                None => linear_sample(keys, t),
            };
            pts.push(to_screen(&view, t, v));
        }
        painter.add(egui::Shape::line(pts, Stroke::new(2.0f32, accent)));

        for (i, k) in keys.iter().enumerate() {
            let p = to_screen(&view, k[0], k[1]);
            let is_active = active == Some(i) || hovered == Some(i);
            let fill = if is_active { Color32::WHITE } else { accent };
            painter.circle_filled(p, KEY_RADIUS, fill);
            painter.circle_stroke(p, KEY_RADIUS, Stroke::new(1.0f32, visuals.extreme_bg_color));
        }

        if reset_chip(ui, rect, id, view.zoom(full)) {
            view = full;
        }
        ui.data_mut(|d| d.insert_temp(view_id, view));

        if let Some(h) = hovered {
            let k = keys[h];
            response
                .clone()
                .on_hover_text(format!("t = {:.3}   v = {:.3}", k[0], k[1]));
        } else if response.hovered() {
            response.clone().on_hover_text(
                "double-click: add key · right-click: remove · shift-drag: lock t\n\
                 wheel: zoom time · ctrl-wheel: zoom both · drag empty space: pan",
            );
        }

        resp
    }
}

/// Linear sample of `[t, v]` keys (sorted by t).
pub fn linear_sample(keys: &[[f32; 2]], t: f32) -> f32 {
    if keys.is_empty() {
        return 0.0;
    }
    if t <= keys[0][0] {
        return keys[0][1];
    }
    let last = keys[keys.len() - 1];
    if t >= last[0] {
        return last[1];
    }
    for w in keys.windows(2) {
        let (a, b) = (w[0], w[1]);
        if t >= a[0] && t <= b[0] {
            let span = (b[0] - a[0]).max(1e-6);
            let u = (t - a[0]) / span;
            return a[1] + (b[1] - a[1]) * u;
        }
    }
    last[1]
}

/// Editor for an RGBA gradient of `(t, rgba)` keys.
pub struct GradientEditor<'a> {
    keys: &'a mut Vec<(f32, [f32; 4])>,
    id: egui::Id,
    height: f32,
}

impl<'a> GradientEditor<'a> {
    pub fn new(
        id_salt: impl std::hash::Hash + std::fmt::Debug,
        keys: &'a mut Vec<(f32, [f32; 4])>,
    ) -> Self {
        Self {
            keys,
            id: egui::Id::new(id_salt),
            height: 26.0,
        }
    }

    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }

    pub fn show(self, ui: &mut egui::Ui) -> CurveResponse {
        let GradientEditor { keys, id, height } = self;
        let mut resp = CurveResponse::default();
        if keys.is_empty() {
            keys.push((0.0, [1.0, 1.0, 1.0, 1.0]));
            keys.push((1.0, [1.0, 1.0, 1.0, 0.0]));
            resp.changed = true;
        }
        keys.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

        let width = ui.available_width().max(120.0);
        let handle_h = 14.0;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height + handle_h), Sense::click_and_drag());
        let bar = Rect::from_min_size(rect.min, Vec2::new(rect.width(), height));
        let margin = 6.0;
        let full = Span::new(0.0, 1.0);
        let view_id = id.with("view");
        let pan_id = id.with("pan");
        let mut view: Span = ui.data(|d| d.get_temp(view_id)).unwrap_or(full);
        let track = bar.width() - 2.0 * margin;
        let unit_of = |x: f32| (x - bar.left() - margin) / track;

        if response.hovered() {
            if let (Some(p), Some(factor)) =
                (response.hover_pos(), wheel_zoom(ui, view.zoom(full), None))
            {
                view.zoom_about(unit_of(p.x), factor.x, full);
            }
        }

        // Handles
        let handle_at = |p: Pos2| -> Option<usize> {
            let mut best = HIT_RADIUS * HIT_RADIUS * 1.5;
            let mut found = None;
            for (i, k) in keys.iter().enumerate() {
                let hp = Pos2::new(
                    bar.left() + margin + view.to_unit(k.0) * track,
                    bar.bottom() + handle_h * 0.5,
                );
                let d = hp.distance_sq(p);
                if d < best {
                    best = d;
                    found = Some(i);
                }
            }
            found
        };
        let pointer = response.hover_pos();
        let hovered = pointer.and_then(handle_at);
        let drag_key: Option<usize> = ui.data(|d| d.get_temp(id));
        let primary_down = ui.input(|i| i.pointer.primary_down());
        let mut active = drag_key;
        let mut panning: bool = ui.data(|d| d.get_temp(pan_id)).unwrap_or(false);
        if active.is_none() && response.drag_started() {
            let pressed = ui.input(|i| i.pointer.press_origin()).or(pointer);
            match pressed.and_then(handle_at) {
                Some(h) if response.drag_started_by(egui::PointerButton::Primary) => {
                    active = Some(h);
                    ui.data_mut(|d| d.insert_temp(id, h));
                }
                _ => panning = true,
            }
        }
        if panning {
            if response.dragged() {
                view.pan(response.drag_delta().x / track, full);
            } else {
                panning = false;
            }
            ui.data_mut(|d| d.insert_temp(pan_id, panning));
        }

        let x_of = |t: f32| bar.left() + margin + view.to_unit(t.clamp(0.0, 1.0)) * track;
        let t_of = |x: f32| view.from_unit(unit_of(x)).clamp(0.0, 1.0);
        if let Some(i) = active {
            if primary_down {
                if let Some(p) = ui.input(|inp| inp.pointer.interact_pos()) {
                    let lo_t = if i > 0 { keys[i - 1].0 + 1e-4 } else { 0.0 };
                    let hi_t = if i + 1 < keys.len() {
                        keys[i + 1].0 - 1e-4
                    } else {
                        1.0
                    };
                    let t = t_of(p.x).clamp(lo_t.min(hi_t), hi_t.max(lo_t));
                    if keys[i].0 != t {
                        keys[i].0 = t;
                        resp.changed = true;
                    }
                }
            } else {
                ui.data_mut(|d| d.remove::<usize>(id));
                resp.committed = true;
            }
        }
        if response.double_clicked() && drag_key.is_none() && hovered.is_none() {
            if let Some(p) = response.interact_pointer_pos() {
                let t = t_of(p.x);
                let c = sample_gradient(keys, t);
                keys.push((t, c));
                keys.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                resp.changed = true;
                resp.committed = true;
            }
        }
        if response.secondary_clicked() {
            if let Some(h) = hovered {
                if keys.len() > 2 {
                    keys.remove(h);
                    resp.changed = true;
                    resp.committed = true;
                }
            }
        }

        // Alpha checker under the bar
        let painter = ui.painter_at(rect);
        let cell = 6.0;
        let mut x = bar.left();
        let mut row = 0;
        while x < bar.right() {
            let mut y = bar.top();
            let mut col = row;
            while y < bar.bottom() {
                let c = if col % 2 == 0 {
                    Color32::from_gray(70)
                } else {
                    Color32::from_gray(110)
                };
                let r = Rect::from_min_max(
                    Pos2::new(x, y),
                    Pos2::new((x + cell).min(bar.right()), (y + cell).min(bar.bottom())),
                );
                painter.rect_filled(r, 0.0, c);
                y += cell;
                col += 1;
            }
            x += cell;
            row += 1;
        }

        // Sampled gradient strips, each the colour at its middle through the
        // view, so the colour over a handle is the handle's at any zoom
        let steps = 96;
        for i in 0..steps {
            let x0 = bar.left() + i as f32 / steps as f32 * bar.width();
            let x1 = bar.left() + (i + 1) as f32 / steps as f32 * bar.width();
            let c = sample_gradient(keys, t_of((x0 + x1) * 0.5));
            let col = Color32::from_rgba_unmultiplied(
                (c[0].clamp(0.0, 1.0) * 255.0) as u8,
                (c[1].clamp(0.0, 1.0) * 255.0) as u8,
                (c[2].clamp(0.0, 1.0) * 255.0) as u8,
                (c[3].clamp(0.0, 1.0) * 255.0) as u8,
            );
            let r = Rect::from_min_max(Pos2::new(x0, bar.top()), Pos2::new(x1, bar.bottom()));
            painter.rect_filled(r, 0.0, col);
        }
        painter.rect_stroke(
            bar,
            3.0,
            Stroke::new(1.0f32, ui.visuals().weak_text_color()),
            egui::StrokeKind::Outside,
        );

        for (i, k) in keys.iter().enumerate() {
            let hp = Pos2::new(x_of(k.0), bar.bottom() + handle_h * 0.5);
            let fill = Color32::from_rgba_unmultiplied(
                (k.1[0].clamp(0.0, 1.0) * 255.0) as u8,
                (k.1[1].clamp(0.0, 1.0) * 255.0) as u8,
                (k.1[2].clamp(0.0, 1.0) * 255.0) as u8,
                255,
            );
            let outline = if active == Some(i) || hovered == Some(i) {
                Color32::WHITE
            } else {
                Color32::from_gray(30)
            };
            let tri = vec![
                Pos2::new(hp.x, bar.bottom()),
                Pos2::new(hp.x - 6.0, bar.bottom() + handle_h),
                Pos2::new(hp.x + 6.0, bar.bottom() + handle_h),
            ];
            painter.add(egui::Shape::convex_polygon(
                tri,
                fill,
                Stroke::new(1.0f32, outline),
            ));
        }

        if reset_chip(ui, bar, id, view.zoom(full)) {
            view = full;
        }
        ui.data_mut(|d| d.insert_temp(view_id, view));

        // Colour pickers for each key, in a compact row below the bar.
        ui.horizontal_wrapped(|ui| {
            for (i, k) in keys.iter_mut().enumerate() {
                let before = k.1;
                ui.label(format!("{:.2}", k.0));
                ui.push_id((id, i), |ui| {
                    ui.color_edit_button_rgba_unmultiplied(&mut k.1);
                });
                if k.1 != before {
                    resp.changed = true;
                    resp.committed = true;
                }
            }
        });

        if response.hovered() && hovered.is_none() {
            response.clone().on_hover_text(
                "double-click: add key · right-click handle: remove · drag handle: move\n\
                 wheel: zoom · drag the bar: pan",
            );
        }
        resp
    }
}

/// Linear RGBA gradient sample.
pub fn sample_gradient(keys: &[(f32, [f32; 4])], t: f32) -> [f32; 4] {
    if keys.is_empty() {
        return [1.0; 4];
    }
    if t <= keys[0].0 {
        return keys[0].1;
    }
    let last = keys[keys.len() - 1];
    if t >= last.0 {
        return last.1;
    }
    for w in keys.windows(2) {
        let (a, b) = (w[0], w[1]);
        if t >= a.0 && t <= b.0 {
            let span = (b.0 - a.0).max(1e-6);
            let u = (t - a.0) / span;
            let mut out = [0.0; 4];
            for (o, (x, y)) in out.iter_mut().zip(a.1.iter().zip(b.1.iter())) {
                *o = x + (y - x) * u;
            }
            return out;
        }
    }
    last.1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_sample_interpolates_and_clamps() {
        let keys = vec![[0.0, 0.0], [0.5, 1.0], [1.0, 0.0]];
        assert_eq!(linear_sample(&keys, -1.0), 0.0);
        assert!((linear_sample(&keys, 0.25) - 0.5).abs() < 1e-6);
        assert!((linear_sample(&keys, 0.5) - 1.0).abs() < 1e-6);
        assert!((linear_sample(&keys, 0.75) - 0.5).abs() < 1e-6);
        assert_eq!(linear_sample(&keys, 2.0), 0.0);
    }

    #[test]
    fn gradient_sample_midpoint() {
        let keys = vec![(0.0, [1.0, 0.0, 0.0, 1.0]), (1.0, [0.0, 0.0, 1.0, 0.0])];
        let c = sample_gradient(&keys, 0.5);
        assert!(
            (c[0] - 0.5).abs() < 1e-6 && (c[2] - 0.5).abs() < 1e-6 && (c[3] - 0.5).abs() < 1e-6
        );
    }

    fn inner() -> Rect {
        Rect::from_min_size(Pos2::new(17.0, 40.0), Vec2::new(300.0, 80.0))
    }

    fn close(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4
    }

    /// The whole view maps as the editor did before it could zoom: `t`
    /// across `inner`, the range up it.
    #[test]
    fn the_whole_view_is_the_unzoomed_mapping() {
        let range = -2.0..=6.0;
        let view = CurveView::full(&range);
        let r = inner();
        for [t, v] in [[0.0, -2.0], [1.0, 6.0], [0.3, 1.5], [0.875, 0.25]] {
            let old = Pos2::new(
                r.left() + t * r.width(),
                r.bottom() - (v + 2.0) / 8.0 * r.height(),
            );
            assert!(view.to_screen(r, t, v).distance(old) < 1e-3);
            assert!(close(view.from_screen(r, old), [t, v]));
        }
    }

    /// #1360: a key dragged to a point at any zoom gets the value that
    /// point shows, the one it would get unzoomed where that value is drawn.
    #[test]
    fn a_key_drags_to_the_same_value_at_any_zoom() {
        let range = 0.0..=4.0;
        let full = CurveView::full(&range);
        let r = inner();
        let mut views = Vec::new();
        for (at, factor, pan) in [
            (Pos2::new(20.0, 115.0), 8.0, Vec2::ZERO),
            (Pos2::new(200.0, 60.0), 3.5, Vec2::new(-40.0, 12.0)),
            (Pos2::new(310.0, 45.0), 200.0, Vec2::new(5.0, -3.0)),
            (Pos2::new(160.0, 80.0), 1.25, Vec2::new(999.0, 999.0)),
        ] {
            let mut view = full;
            view.zoom_about(r, at, Vec2::splat(factor), full);
            view.pan(r, pan, full);
            views.push(view);
        }
        for view in views {
            assert!(view.zoom(full) > 1.0);
            // Points the view shows: the value drawn there is what a drag
            // there reads back, and the unzoomed editor draws that value
            // where its own drag would read it the same
            for (u, w) in [(0.0, 0.0), (0.5, 0.5), (0.1, 0.9), (1.0, 1.0)] {
                let target = [view.t.from_unit(u), view.v.from_unit(w)];
                let zoomed = view.to_screen(r, target[0], target[1]);
                assert!(close(view.from_screen(r, zoomed), target), "{view:?}");
                let unzoomed = full.to_screen(r, target[0], target[1]);
                assert!(close(full.from_screen(r, unzoomed), target));
            }
        }
    }

    /// The point under the pointer stays under it as the wheel zooms, and
    /// the view never leaves the domain or goes past its zoom limit.
    #[test]
    fn zoom_keeps_the_point_under_the_pointer_and_stays_in_the_domain() {
        let full = CurveView::full(&(0.0..=1.0));
        let r = inner();
        let p = Pos2::new(110.0, 70.0);
        let mut view = full;
        let before = view.from_screen(r, p);
        view.zoom_about(r, p, Vec2::splat(4.0), full);
        assert!(close(view.from_screen(r, p), before));
        assert!((view.zoom(full) - 4.0).abs() < 1e-3);

        // Out past the whole curve is the whole curve
        view.zoom_about(r, p, Vec2::splat(0.01), full);
        assert_eq!(view, full);

        // In past the limit stops at it; a pan to the far end stops there:
        // the content dragged left and down shows the late t, the high values
        view.zoom_about(r, p, Vec2::splat(1e6), full);
        assert!((view.zoom(full) - MAX_ZOOM).abs() < 0.5);
        view.pan(r, Vec2::new(-1e7, 1e7), full);
        assert!((view.t.hi - 1.0).abs() < 1e-5 && (view.v.hi - 1.0).abs() < 1e-5);
        assert!(view.t.lo >= 0.0 && view.v.lo >= 0.0);
    }

    /// The unzoomed grid is the quarters; each doubling halves the step.
    #[test]
    fn the_grid_halves_as_the_zoom_doubles() {
        let full = Span::new(0.0, 8.0);
        assert_eq!(grid_step(full, 1.0), 2.0);
        assert_eq!(grid_step(full, 1.9), 2.0);
        assert_eq!(grid_step(full, 2.0), 1.0);
        assert_eq!(grid_step(full, 9.0), 0.25);
    }

    /// One frame of an editor alone in a panel: what it said, and the rect
    /// it drew in (where the layout put it, the panel's width, 90 high).
    fn frame(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        keys: &mut Vec<[f32; 2]>,
    ) -> (CurveResponse, Rect) {
        // A 60 Hz clock, so the wheel's smoothing plays out over frames
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0))),
            events,
            time: Some(ctx.input(|i| i.time) + 1.0 / 60.0),
            ..Default::default()
        };
        let mut out = (CurveResponse::default(), Rect::NOTHING);
        crate::run_headless_frame(ctx, input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let at = ui.cursor().min;
                let width = ui.available_width();
                out.0 = CurveEditor::new("zoomed", keys).range(0.0..=2.0).show(ui);
                out.1 = Rect::from_min_size(at, Vec2::new(width, 90.0));
            });
        });
        out
    }

    /// The wheel zooms time alone, about the pointer: keys crowded in `t`
    /// spread out while the whole range of values stays in sight. Turned
    /// back past the whole curve, it is the panel's to scroll again.
    #[test]
    fn the_wheel_zooms_time_and_keeps_every_value_in_sight() {
        let ctx = egui::Context::default();
        let mut keys = vec![[0.0, 0.0], [0.05, 2.0], [1.0, 1.0]];
        let (_, outer) = frame(&ctx, vec![], &mut keys);
        let inner = outer.shrink2(Vec2::splat(KEY_RADIUS + 2.0));
        let range = 0.0..=2.0;
        let full = CurveView::full(&range);
        let at = full.to_screen(inner, 0.05, 1.0);
        let wheel = |notches: f32| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: Vec2::new(0.0, notches),
            phase: egui::TouchPhase::Move,
            modifiers: Default::default(),
        };
        frame(
            &ctx,
            vec![egui::Event::PointerMoved(at), wheel(3.0)],
            &mut keys,
        );
        for _ in 0..60 {
            frame(&ctx, vec![], &mut keys);
        }
        let view = CurveEditor::view(&ctx, "zoomed", &range);
        assert!(view.t.zoom(full.t) > 1.5, "{view:?}");
        assert_eq!(view.v, full.v, "the wheel zoomed the values");
        let [t, _] = view.from_screen(inner, at);
        assert!(
            (t - 0.05).abs() < 1e-3,
            "t {t} moved from under the pointer"
        );

        // Back out, far past the whole curve: the whole curve, and no further
        frame(
            &ctx,
            vec![egui::Event::PointerMoved(at), wheel(-40.0)],
            &mut keys,
        );
        for _ in 0..90 {
            frame(&ctx, vec![], &mut keys);
        }
        assert_eq!(CurveEditor::view(&ctx, "zoomed", &range), full);
    }

    fn button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }
    }

    /// Through egui: a pinch over the editor zooms it about the pointer, and
    /// a key dragged in the zoomed view lands on the value under the pointer.
    #[test]
    fn a_zoomed_editor_drags_a_key_to_the_value_under_the_pointer() {
        let ctx = egui::Context::default();
        let mut keys = vec![[0.0, 0.0], [0.5, 1.0], [1.0, 2.0]];
        let (_, outer) = frame(&ctx, vec![], &mut keys);
        let inner = outer.shrink2(Vec2::splat(KEY_RADIUS + 2.0));
        let range = 0.0..=2.0;
        let full = CurveEditor::view(&ctx, "zoomed", &range);
        assert_eq!(full, CurveView::full(&range));
        let middle = full.to_screen(inner, keys[1][0], keys[1][1]);

        // Zoom 3x about the middle key: it stays under the pointer
        frame(
            &ctx,
            vec![egui::Event::PointerMoved(middle), egui::Event::Zoom(3.0)],
            &mut keys,
        );
        let view = CurveEditor::view(&ctx, "zoomed", &range);
        assert!((view.zoom(full) - 3.0).abs() < 1e-3, "{view:?}");
        let middle_now = view.to_screen(inner, keys[1][0], keys[1][1]);
        assert!(
            middle_now.distance(middle) < 0.01,
            "{middle_now:?} vs {middle:?}"
        );

        // Drag it 30 points right and 12 up, in the zoomed view
        let to = middle + Vec2::new(30.0, -12.0);
        frame(&ctx, vec![button(middle, true)], &mut keys);
        frame(
            &ctx,
            vec![egui::Event::PointerMoved(middle + Vec2::new(10.0, -4.0))],
            &mut keys,
        );
        frame(&ctx, vec![egui::Event::PointerMoved(to)], &mut keys);
        let (done, _) = frame(&ctx, vec![button(to, false)], &mut keys);
        assert!(done.committed);
        assert_eq!(
            CurveEditor::view(&ctx, "zoomed", &range),
            view,
            "a key drag panned"
        );
        let want = view.from_screen(inner, to);
        assert!(close(keys[1], want), "{:?} vs {want:?}", keys[1]);
        // A 30-point move in a 3x view goes a third as far as unzoomed
        let unzoomed = full.from_screen(inner, to);
        assert!(((keys[1][0] - 0.5) * 3.0 - (unzoomed[0] - 0.5)).abs() < 1e-3);

        // A drag in empty space pans, by the points dragged, and moves no key
        let moved = keys.clone();
        let empty = middle + Vec2::new(-60.0, 25.0);
        frame(&ctx, vec![button(empty, true)], &mut keys);
        frame(
            &ctx,
            vec![egui::Event::PointerMoved(empty + Vec2::new(-20.0, 0.0))],
            &mut keys,
        );
        frame(
            &ctx,
            vec![egui::Event::PointerMoved(empty + Vec2::new(-40.0, 0.0))],
            &mut keys,
        );
        frame(
            &ctx,
            vec![button(empty + Vec2::new(-40.0, 0.0), false)],
            &mut keys,
        );
        assert_eq!(keys, moved);
        let panned = CurveEditor::view(&ctx, "zoomed", &range);
        let slid = (panned.t.lo - view.t.lo) / view.t.len() * inner.width();
        assert!((slid - 40.0).abs() < 1e-2, "slid {slid} points");
        assert_eq!(panned.v, view.v);
    }
}
