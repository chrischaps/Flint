//! Pure 2D geometry helpers behind the script draw API.
//!
//! Kept free of egui so they can be unit-tested here; the player turns the
//! resulting point lists into `egui::Mesh` / `egui::Shape`s.

use rhai::{Array, Dynamic};

/// Tessellation steps for an annular sector: about one per 3°, clamped to
/// `[6, 180]` so tiny arcs still look round and full rings stay cheap.
pub fn ring_steps(start_deg: f32, end_deg: f32) -> usize {
    let sweep = ring_sweep(start_deg, end_deg);
    ((sweep / 3.0).ceil() as usize).clamp(6, 180)
}

/// Clamp a ring's sweep to `[0, 360]` degrees (`end < start` draws nothing).
pub fn ring_sweep(start_deg: f32, end_deg: f32) -> f32 {
    (end_deg - start_deg).clamp(0.0, 360.0)
}

/// Points of an annular sector as a triangle strip: `2 * (steps + 1)`
/// entries alternating inner, outer along the arc.
///
/// Angles are degrees measured from 12 o'clock, clockwise on screen
/// (0 = up, 90 = right, 180 = down). The sweep `end_deg - start_deg` is
/// clamped to 360; `r_inner` may be 0 for a pie slice.
pub fn ring_points(
    cx: f32,
    cy: f32,
    r_inner: f32,
    r_outer: f32,
    start_deg: f32,
    end_deg: f32,
    steps: usize,
) -> Vec<(f32, f32)> {
    let steps = steps.max(1);
    let sweep = ring_sweep(start_deg, end_deg);
    let mut out = Vec::with_capacity(2 * (steps + 1));
    for i in 0..=steps {
        let deg = start_deg + sweep * (i as f32 / steps as f32);
        let (s, c) = deg.to_radians().sin_cos();
        // 12 o'clock is -y on screen; clockwise sweeps toward +x.
        out.push((cx + r_inner * s, cy - r_inner * c));
        out.push((cx + r_outer * s, cy - r_outer * c));
    }
    out
}

/// Triangle indices for the strip `ring_points` produces.
pub fn ring_indices(steps: usize) -> Vec<u32> {
    let steps = steps.max(1);
    let mut idx = Vec::with_capacity(steps * 6);
    for i in 0..steps as u32 {
        let a = 2 * i; // inner i
        let b = a + 1; // outer i
        let c = a + 2; // inner i+1
        let d = a + 3; // outer i+1
        idx.extend_from_slice(&[a, b, c, b, d, c]);
    }
    idx
}

/// Parse a Rhai array of points for `draw_polygon`. Accepts either an array
/// of `[x, y]` pairs or a flat `[x0, y0, x1, y1, ...]` list; every element
/// may be an INT or a FLOAT. Returns `None` on any malformed entry or an
/// odd flat length.
pub fn parse_points(arr: &Array) -> Option<Vec<[f32; 2]>> {
    if arr.is_empty() {
        return Some(Vec::new());
    }
    if arr[0].is_array() {
        arr.iter()
            .map(|d| {
                let pair = d.clone().try_cast::<Array>()?;
                if pair.len() != 2 {
                    return None;
                }
                Some([dyn_f32(&pair[0])?, dyn_f32(&pair[1])?])
            })
            .collect()
    } else {
        if arr.len() % 2 != 0 {
            return None;
        }
        arr.chunks(2)
            .map(|c| Some([dyn_f32(&c[0])?, dyn_f32(&c[1])?]))
            .collect()
    }
}

fn dyn_f32(d: &Dynamic) -> Option<f32> {
    if let Some(f) = d.clone().try_cast::<f64>() {
        Some(f as f32)
    } else {
        d.clone().try_cast::<i64>().map(|i| i as f32)
    }
}

/// Intersect two `[x, y, w, h]` rects; an empty result collapses to zero size.
pub fn intersect_rect(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0] + a[2]).min(b[0] + b[2]);
    let y1 = (a[1] + a[3]).min(b[1] + b[3]);
    [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
}

/// The most dashes one stroke is cut into. A pattern finer than that over
/// the path's length is stretched to it, so a `dash: [0.01, 0.01]` round a
/// screen-sized box costs what four thousand dashes cost, not millions.
pub const MAX_DASHES: usize = 4096;

/// The centre line of a rectangle's outline as a closed path (the first
/// point not repeated), clockwise from the top edge's left end. `radius` is
/// every corner's, clamped to half the shorter side; 0 is square corners.
pub fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Vec<[f32; 2]> {
    let r = radius.clamp(0.0, 0.5 * w.min(h).max(0.0));
    let (x0, y0, x1, y1) = (x, y, x + w, y + h);
    if r <= 0.0 {
        return vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
    }
    // About one segment per 2 pt of arc, as smooth as egui's own corners
    let steps = ((r * std::f32::consts::FRAC_PI_2 / 2.0).ceil() as usize).clamp(2, 32);
    let mut out = Vec::with_capacity(4 * (steps + 1));
    // Corner centres and the angle each arc starts at (screen y down, so
    // -90° is up): top right, bottom right, bottom left, top left.
    let corners = [
        (x1 - r, y0 + r, -90.0f32),
        (x1 - r, y1 - r, 0.0),
        (x0 + r, y1 - r, 90.0),
        (x0 + r, y0 + r, 180.0),
    ];
    // The top edge's left end opens the path, so the top-left arc closes it
    out.push([x0 + r, y0]);
    for (i, (cx, cy, start)) in corners.into_iter().enumerate() {
        for s in 0..=steps {
            // The last corner's last point is the path's first
            if i == 3 && s == steps {
                break;
            }
            let a = (start + 90.0 * s as f32 / steps as f32).to_radians();
            let p = [cx + r * a.cos(), cy + r * a.sin()];
            if out.last() != Some(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// A circle as a closed path (the first point not repeated), from 12
/// o'clock clockwise, about one segment per 3 pt of its edge.
pub fn circle_path(cx: f32, cy: f32, radius: f32) -> Vec<[f32; 2]> {
    let r = radius.max(0.0);
    let steps = ((std::f32::consts::TAU * r / 3.0).ceil() as usize).clamp(16, 256);
    (0..steps)
        .map(|i| {
            let a = (i as f32 / steps as f32) * std::f32::consts::TAU;
            [cx + r * a.sin(), cy - r * a.cos()]
        })
        .collect()
}

/// An arc's middle line as a path, from `start_deg` to `end_deg` (degrees
/// from 12 o'clock, clockwise, as [`ring_points`]), about one segment per
/// 3 pt and never coarser than the ring it strokes. A whole turn is a
/// closed path (its first point not repeated, `true`), any less an open
/// one; a sweep of nothing is no path.
pub fn arc_path(
    cx: f32,
    cy: f32,
    radius: f32,
    start_deg: f32,
    end_deg: f32,
) -> (Vec<[f32; 2]>, bool) {
    let r = radius.max(0.0);
    let sweep = ring_sweep(start_deg, end_deg);
    if sweep.is_nan() || sweep <= 0.0 {
        return (Vec::new(), false);
    }
    let length = sweep.to_radians() * r;
    let steps = ((length / 3.0).ceil() as usize)
        .max(ring_steps(start_deg, end_deg))
        .min(360);
    let closed = sweep >= 360.0;
    let last = if closed { steps - 1 } else { steps };
    let path = (0..=last)
        .map(|i| {
            let a = (start_deg + sweep * i as f32 / steps as f32).to_radians();
            [cx + r * a.sin(), cy - r * a.cos()]
        })
        .collect();
    (path, closed)
}

/// Whether `[on, off]` is a dash pattern: two finite numbers, a dash
/// longer than nothing and a gap of nothing or more (#2192). The draws'
/// `dash` key and a UI style's `border_dash` both hold a value to it.
pub fn is_dash([on, off]: [f32; 2]) -> bool {
    on.is_finite() && off.is_finite() && on > 0.0 && off >= 0.0
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt()
}

fn lerp2(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// Cut a path into dashes of `on` points with gaps of `off` between them,
/// each dash a polyline that keeps the path's bends (a dash round a corner
/// bends with it, never two butt-ended pieces). The first dash starts at
/// the first point.
///
/// A `closed` path runs back to its first point, and its pattern is
/// stretched (by under half a period over the whole length) to a whole
/// number of periods, so the last gap meets the first dash and the seam
/// can't be seen. An open one ends wherever the pattern falls. A pattern
/// past [`MAX_DASHES`] is stretched to that many; `on <= 0` or a path with
/// no length gives nothing.
pub fn dash_path(points: &[[f32; 2]], closed: bool, on: f32, off: f32) -> Vec<Vec<[f32; 2]>> {
    let off = off.max(0.0);
    if on.is_nan() || on <= 0.0 || points.len() < 2 {
        return Vec::new();
    }
    let mut path: Vec<[f32; 2]> = points.to_vec();
    if closed {
        path.push(points[0]);
    }
    let length: f32 = path.windows(2).map(|s| dist(s[0], s[1])).sum();
    if length.is_nan() || length <= 0.0 {
        return Vec::new();
    }
    let mut period = on + off;
    let mut periods = length / period;
    if closed {
        periods = periods.round().max(1.0);
    }
    periods = periods.min(MAX_DASHES as f32);
    if closed || length / period > MAX_DASHES as f32 {
        period = length / periods;
    }
    let scale = period / (on + off);
    let (on, off) = (on * scale, off * scale);

    // A point the dash already ends at (a phase ending on a vertex) is not
    // added twice: egui bends a line by its points' normals
    fn add(dash: &mut Vec<[f32; 2]>, p: [f32; 2]) {
        if dash.last() != Some(&p) {
            dash.push(p);
        }
    }
    let mut dashes = Vec::new();
    let mut current: Vec<[f32; 2]> = vec![path[0]];
    // Distance left in the phase under way, and whether it is a dash
    let mut left = on;
    let mut drawing = true;
    for seg in path.windows(2) {
        let (a, b) = (seg[0], seg[1]);
        let seg_len = dist(a, b);
        if seg_len <= 0.0 {
            continue;
        }
        let mut at = 0.0;
        while seg_len - at > left {
            at += left;
            let p = lerp2(a, b, at / seg_len);
            add(&mut current, p);
            if drawing {
                dashes.push(std::mem::take(&mut current));
                left = off;
            } else {
                left = on;
            }
            drawing = !drawing;
            if dashes.len() >= MAX_DASHES {
                return dashes;
            }
        }
        left -= seg_len - at;
        if drawing {
            add(&mut current, b);
        }
    }
    // A dash still open at the path's end: an open path's last, short one.
    // A closed path's pattern ends on a gap, so a dash begun there is only
    // the sums' rounding, a speck: left out.
    let speck = closed && on - left < 1e-3 * period;
    if drawing && current.len() >= 2 && !speck {
        dashes.push(current);
    }
    dashes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    fn polyline_len(p: &[[f32; 2]]) -> f32 {
        p.windows(2).map(|s| dist(s[0], s[1])).sum()
    }

    #[test]
    fn a_line_is_cut_into_dashes_and_gaps() {
        let dashes = dash_path(&[[0.0, 0.0], [100.0, 0.0]], false, 6.0, 4.0);
        assert_eq!(dashes.len(), 10);
        for (i, d) in dashes.iter().enumerate() {
            assert!(close(d[0][0], 10.0 * i as f32), "{i}: {d:?}");
            assert!(close(polyline_len(d), 6.0), "{i}: {d:?}");
        }
    }

    #[test]
    fn an_open_paths_last_dash_is_cut_short() {
        let dashes = dash_path(&[[0.0, 0.0], [23.0, 0.0]], false, 6.0, 4.0);
        assert_eq!(dashes.len(), 3);
        assert!(close(polyline_len(&dashes[2]), 3.0), "{:?}", dashes[2]);
    }

    #[test]
    fn a_dash_round_a_corner_bends_with_it() {
        // An L, 10 then 10: a 14-point dash takes the corner as its middle
        let dashes = dash_path(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]], false, 14.0, 2.0);
        assert_eq!(dashes[0], vec![[0.0, 0.0], [10.0, 0.0], [10.0, 4.0]]);
    }

    #[test]
    fn a_closed_path_fits_a_whole_number_of_periods() {
        // A 100 x 50 box is 300 round; 6 + 4 fits 30 times exactly, 7 + 4
        // 27.3 times, stretched to 27
        for (on, off, n) in [(6.0, 4.0, 30), (7.0, 4.0, 27)] {
            let path = rounded_rect_path(0.0, 0.0, 100.0, 50.0, 0.0);
            let dashes = dash_path(&path, true, on, off);
            assert_eq!(dashes.len(), n, "{on} + {off}");
            let want = on * 300.0 / (n as f32 * (on + off));
            for d in &dashes {
                assert!((polyline_len(d) - want).abs() < 1e-2, "{d:?}");
            }
            // The last gap ends where the first dash starts
            let last = dashes.last().unwrap().last().unwrap();
            let gap = dist(*last, path[0]);
            assert!((gap - off * want / on).abs() < 1e-2, "{gap}");
        }
    }

    #[test]
    fn no_gap_or_no_length_draws_sensibly() {
        assert!(dash_path(&[[0.0, 0.0], [10.0, 0.0]], false, 0.0, 4.0).is_empty());
        assert!(dash_path(&[[5.0, 5.0], [5.0, 5.0]], false, 6.0, 4.0).is_empty());
        assert!(dash_path(&[[5.0, 5.0]], false, 6.0, 4.0).is_empty());
        // No gap: one dash the whole way
        let whole = dash_path(&[[0.0, 0.0], [10.0, 0.0]], false, 3.0, 0.0);
        let total: f32 = whole.iter().map(|d| polyline_len(d)).sum();
        assert!(close(total, 10.0), "{whole:?}");
    }

    #[test]
    fn an_arc_path_runs_its_sweep_on_its_radius() {
        // A quarter from 12 to 3 o'clock, radius 40 round (100, 100)
        let (path, closed) = arc_path(100.0, 100.0, 40.0, 0.0, 90.0);
        assert!(!closed);
        assert_eq!(path[0], [100.0, 60.0]);
        let end = path.last().unwrap();
        assert!(close(end[0], 140.0) && close(end[1], 100.0), "{end:?}");
        for p in &path {
            assert!(close(dist(*p, [100.0, 100.0]), 40.0), "{p:?}");
        }
        // Its length is the arc's, within the chords' shortfall
        let want = std::f32::consts::FRAC_PI_2 * 40.0;
        assert!(
            (polyline_len(&path) - want).abs() < 0.05,
            "{}",
            polyline_len(&path)
        );
        // No finer than the ring it strokes: at least one step per 3 degrees
        assert!(path.len() > ring_steps(0.0, 90.0));
    }

    #[test]
    fn a_whole_turn_is_a_closed_path_and_no_sweep_none() {
        let (path, closed) = arc_path(0.0, 0.0, 50.0, 30.0, 400.0);
        assert!(closed);
        assert_ne!(path.first(), path.last(), "the first point is not repeated");
        assert!(arc_path(0.0, 0.0, 50.0, 90.0, 90.0).0.is_empty());
        assert!(arc_path(0.0, 0.0, 50.0, 90.0, 10.0).0.is_empty());
    }

    #[test]
    fn a_dash_is_on_above_nothing_and_off_nothing_or_more() {
        assert!(is_dash([6.0, 4.0]) && is_dash([6.0, 0.0]));
        for bad in [
            [0.0, 4.0],
            [6.0, -1.0],
            [f32::NAN, 4.0],
            [6.0, f32::INFINITY],
        ] {
            assert!(!is_dash(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_fine_pattern_is_held_to_max_dashes() {
        let dashes = dash_path(&[[0.0, 0.0], [10_000.0, 0.0]], false, 0.01, 0.01);
        assert_eq!(dashes.len(), MAX_DASHES);
        let circle = circle_path(500.0, 500.0, 400.0);
        assert!(dash_path(&circle, true, 0.001, 0.001).len() <= MAX_DASHES);
    }

    #[test]
    fn a_rounded_rect_path_keeps_to_its_box_and_rounds_its_corners() {
        let path = rounded_rect_path(10.0, 20.0, 100.0, 60.0, 8.0);
        for p in &path {
            assert!(p[0] >= 10.0 - 1e-3 && p[0] <= 110.0 + 1e-3, "{p:?}");
            assert!(p[1] >= 20.0 - 1e-3 && p[1] <= 80.0 + 1e-3, "{p:?}");
            // Every point is on an edge or a corner's arc
            let cx = p[0].clamp(18.0, 102.0);
            let cy = p[1].clamp(28.0, 72.0);
            let off_centre = dist(*p, [cx, cy]);
            assert!(
                off_centre < 1e-3 || (off_centre - 8.0).abs() < 1e-3,
                "{p:?}"
            );
        }
        assert!(!path.contains(&[10.0, 20.0]), "the corner is cut");
        // The length is the box's less what the four arcs save
        let mut closed = path.clone();
        closed.push(path[0]);
        let want = 2.0 * (100.0 + 60.0) - 8.0 * 8.0 + std::f32::consts::TAU * 8.0;
        assert!(
            (polyline_len(&closed) - want).abs() < 0.2,
            "{}",
            polyline_len(&closed)
        );
        // No point twice in a row, even with no straight edge left
        let pill = rounded_rect_path(0.0, 0.0, 40.0, 20.0, 50.0);
        for w in pill.windows(2) {
            assert_ne!(w[0], w[1]);
        }
        assert_ne!(pill[0], *pill.last().unwrap());
    }

    #[test]
    fn a_circle_path_lies_on_its_circle_from_12_oclock() {
        let path = circle_path(50.0, 50.0, 20.0);
        assert!(close(path[0][0], 50.0) && close(path[0][1], 30.0));
        assert!(path[1][0] > 50.0, "clockwise on screen");
        for p in &path {
            assert!(close(dist(*p, [50.0, 50.0]), 20.0));
        }
    }

    #[test]
    fn ring_points_count_and_endpoints() {
        // Quarter ring from 12 o'clock to 3 o'clock, 10 steps.
        let pts = ring_points(100.0, 100.0, 20.0, 40.0, 0.0, 90.0, 10);
        assert_eq!(pts.len(), 2 * 11);
        // First pair sits straight up (0° = 12 o'clock).
        assert!(
            close(pts[0].0, 100.0) && close(pts[0].1, 80.0),
            "{:?}",
            pts[0]
        );
        assert!(
            close(pts[1].0, 100.0) && close(pts[1].1, 60.0),
            "{:?}",
            pts[1]
        );
        // Last pair sits straight right (90° = 3 o'clock, clockwise).
        let n = pts.len();
        assert!(close(pts[n - 2].0, 120.0) && close(pts[n - 2].1, 100.0));
        assert!(close(pts[n - 1].0, 140.0) && close(pts[n - 1].1, 100.0));
        // Midpoint of the arc is at 45°.
        let mid = pts[10];
        assert!(close(mid.0, 100.0 + 20.0 * 0.5f32.sqrt()));
        assert!(close(mid.1, 100.0 - 20.0 * 0.5f32.sqrt()));
    }

    #[test]
    fn ring_sweep_clamps_to_full_circle() {
        let pts = ring_points(0.0, 0.0, 0.0, 10.0, 0.0, 720.0, 4);
        let n = pts.len();
        // A clamped 360° sweep ends where it started.
        assert!(close(pts[1].0, pts[n - 1].0) && close(pts[1].1, pts[n - 1].1));
        assert_eq!(ring_steps(0.0, 720.0), 120);
        assert_eq!(ring_steps(0.0, 1.0), 6);
        assert_eq!(ring_steps(0.0, 30.0), 10);
        assert_eq!(ring_sweep(90.0, 0.0), 0.0);
    }

    #[test]
    fn ring_indices_cover_strip() {
        let idx = ring_indices(3);
        assert_eq!(idx.len(), 18);
        assert_eq!(*idx.iter().max().unwrap(), 7);
        assert_eq!(&idx[..6], &[0, 1, 2, 1, 3, 2]);
    }

    fn arr(items: Vec<Dynamic>) -> Array {
        items.into_iter().collect()
    }

    #[test]
    fn parse_points_nested_pairs_mixed_numbers() {
        let a = arr(vec![
            Dynamic::from(arr(vec![Dynamic::from(1_i64), Dynamic::from(2.5_f64)])),
            Dynamic::from(arr(vec![Dynamic::from(3.0_f64), Dynamic::from(4_i64)])),
        ]);
        assert_eq!(parse_points(&a), Some(vec![[1.0, 2.5], [3.0, 4.0]]));
    }

    #[test]
    fn parse_points_flat_list() {
        let a = arr(vec![
            Dynamic::from(0_i64),
            Dynamic::from(0_i64),
            Dynamic::from(10.0_f64),
            Dynamic::from(0.0_f64),
            Dynamic::from(5_i64),
            Dynamic::from(8.0_f64),
        ]);
        assert_eq!(
            parse_points(&a),
            Some(vec![[0.0, 0.0], [10.0, 0.0], [5.0, 8.0]])
        );
    }

    #[test]
    fn parse_points_rejects_malformed() {
        let odd = arr(vec![
            Dynamic::from(1.0_f64),
            Dynamic::from(2.0_f64),
            Dynamic::from(3.0_f64),
        ]);
        assert_eq!(parse_points(&odd), None);
        let bad_pair = arr(vec![Dynamic::from(arr(vec![Dynamic::from(1.0_f64)]))]);
        assert_eq!(parse_points(&bad_pair), None);
        let text = arr(vec![Dynamic::from("x"), Dynamic::from("y")]);
        assert_eq!(parse_points(&text), None);
        assert_eq!(parse_points(&Array::new()), Some(Vec::new()));
    }

    #[test]
    fn intersect_rect_nested_and_disjoint() {
        assert_eq!(
            intersect_rect([0.0, 0.0, 100.0, 100.0], [50.0, 50.0, 100.0, 100.0]),
            [50.0, 50.0, 50.0, 50.0]
        );
        let r = intersect_rect([0.0, 0.0, 10.0, 10.0], [20.0, 20.0, 10.0, 10.0]);
        assert_eq!(r[2], 0.0);
        assert_eq!(r[3], 0.0);
    }
}
