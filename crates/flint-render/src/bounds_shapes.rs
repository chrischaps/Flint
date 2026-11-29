//! The round shapes a `bounds` box can be drawn as (#1771): a sphere, a
//! capsule or a cylinder, each filling the box it is given, made in the
//! engine as the box is, so a body needs no model file to look like its
//! collider.
//!
//! Every shape is a surface of revolution about Y, made from a profile in
//! the (radius, height) half plane and turned round it. The profile is
//! written for a round cross-section of radius 1; the box's width and depth
//! then stretch it, so a box that isn't square across draws an elliptical
//! one. Normals are written in the profile's own frame as the surface's
//! gradient and divided by the same stretch, which is what keeps them true
//! on an ellipsoid.

use crate::primitives::{Mesh, Vertex};
use std::f32::consts::{FRAC_PI_2, TAU};

/// `bounds.shape`'s values, the schema's list too (a test holds the two
/// together). Read with `ComponentView::choice`, so an unknown one is
/// reported and reads as `box`.
pub(crate) const BOUNDS_SHAPES: &[&str] = &["box", "sphere", "capsule", "cylinder"];

/// Columns round the Y axis.
const SEGMENTS: u32 = 32;
/// Rings from pole to pole of a sphere.
const SPHERE_RINGS: u32 = 16;
/// Rings in each of a capsule's two caps, pole to equator.
const CAP_RINGS: u32 = 8;
/// A wireframe draws every ring and one meridian in this many columns.
const WIRE_MERIDIAN_EVERY: u32 = 4;

/// One point of a profile: `rho` from the axis (1 is the rim), `y` in
/// metres, and the surface's gradient there in the same frame.
#[derive(Clone, Copy)]
struct ProfilePoint {
    rho: f32,
    y: f32,
    normal: [f32; 2],
}

/// A shape drawn from a `bounds` box of `size` (width, height, depth),
/// centred on the box's centre; `None` for `box`, which keeps its own
/// mesh. `wireframe` gives a line list of the rings and some meridians
/// instead of triangles.
pub(crate) fn bounds_shape_mesh(
    shape: &str,
    size: [f32; 3],
    color: [f32; 4],
    wireframe: bool,
) -> Option<Mesh> {
    let [w, h, d] = size.map(|s| s.abs());
    let strips = match shape {
        "sphere" => vec![sphere_profile()],
        "capsule" => vec![capsule_profile(w, h, d)],
        "cylinder" => cylinder_profile(h),
        _ => return None,
    };
    // Sphere: the unit profile stretched to the box on every axis. The
    // others are written in metres up Y.
    let stretch_y = if shape == "sphere" { h * 0.5 } else { 1.0 };
    let stretch = [w * 0.5, stretch_y, d * 0.5];
    Some(revolve(&strips, stretch, color, wireframe))
}

/// Pole to pole on the unit circle.
fn sphere_profile() -> Vec<ProfilePoint> {
    (0..=SPHERE_RINGS)
        .map(|i| {
            let phi = -FRAC_PI_2 + std::f32::consts::PI * i as f32 / SPHERE_RINGS as f32;
            let (s, c) = phi.sin_cos();
            ProfilePoint {
                rho: if i == 0 || i == SPHERE_RINGS { 0.0 } else { c },
                y: s,
                normal: [c, s],
            }
        })
        .collect()
}

/// Upright, `h` end to end: two half-ellipsoid caps of height `cap` (the
/// narrower of the girth's half-widths, or half the height when that is
/// less, which makes it a sphere) joined by a straight band.
fn capsule_profile(w: f32, h: f32, d: f32) -> Vec<ProfilePoint> {
    let cap = (w.min(d) * 0.5).min(h * 0.5).max(1e-6);
    let band = h * 0.5 - cap;
    let mut points = Vec::with_capacity(2 * (CAP_RINGS as usize + 1));
    // The bottom cap from its pole to its equator, then the top cap's
    // equator to its pole; the band is the quads between the two equators.
    for (from, centre) in [(-FRAC_PI_2, -band), (0.0, band)] {
        for i in 0..=CAP_RINGS {
            let phi = from + FRAC_PI_2 * i as f32 / CAP_RINGS as f32;
            let (s, c) = phi.sin_cos();
            let pole = (from < 0.0 && i == 0) || (from >= 0.0 && i == CAP_RINGS);
            // No band (the capsule is a sphere or a squat ellipsoid): the
            // two equators are one ring
            if from >= 0.0 && i == 0 && band <= 1e-6 {
                continue;
            }
            points.push(ProfilePoint {
                rho: if pole { 0.0 } else { c },
                y: centre + cap * s,
                // The ellipse rho = cos, y = cap sin: its gradient
                normal: [c, s / cap],
            });
        }
    }
    points
}

/// Upright, `h` tall: the bottom disc, the side and the top disc, three
/// strips so each keeps a hard edge at the rims.
fn cylinder_profile(h: f32) -> Vec<Vec<ProfilePoint>> {
    let half = h * 0.5;
    let p = |rho: f32, y: f32, normal: [f32; 2]| ProfilePoint { rho, y, normal };
    vec![
        vec![p(0.0, -half, [0.0, -1.0]), p(1.0, -half, [0.0, -1.0])],
        vec![p(1.0, -half, [1.0, 0.0]), p(1.0, half, [1.0, 0.0])],
        vec![p(1.0, half, [0.0, 1.0]), p(0.0, half, [0.0, 1.0])],
    ]
}

/// Turn each strip of profile points round Y, stretched by `stretch`.
/// Each strip runs up the outside of the shape, so the triangles wind
/// counter-clockwise seen from outside. A triangle with two corners on the
/// axis has no area and is left out.
fn revolve(
    strips: &[Vec<ProfilePoint>],
    stretch: [f32; 3],
    color: [f32; 4],
    wireframe: bool,
) -> Mesh {
    let [sx, sy, sz] = stretch.map(|s| s.max(1e-6));
    // UVs in metres, as the box's are: u round the girth, v along the
    // profile, both at the mean of the two horizontal half-widths.
    let girth = (sx + sz) * 0.5;
    let columns = SEGMENTS + 1; // the seam column twice, for its u
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut v_along = 0.0_f32;
    for strip in strips {
        let first = vertices.len() as u32;
        for (i, point) in strip.iter().enumerate() {
            if i > 0 {
                let prev = strip[i - 1];
                let dr = (point.rho - prev.rho) * girth;
                let dy = (point.y - prev.y) * sy;
                v_along += (dr * dr + dy * dy).sqrt();
            }
            for j in 0..columns {
                let theta = TAU * j as f32 / SEGMENTS as f32;
                let (sin_t, cos_t) = theta.sin_cos();
                let n = [
                    point.normal[0] * cos_t / sx,
                    point.normal[1] / sy,
                    point.normal[0] * sin_t / sz,
                ];
                let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-12);
                vertices.push(Vertex {
                    position: [point.rho * cos_t * sx, point.y * sy, point.rho * sin_t * sz],
                    normal: [n[0] / len, n[1] / len, n[2] / len],
                    color,
                    uv: [theta * girth, v_along],
                });
            }
        }
        let at = |i: u32, j: u32| first + i * columns + j;
        let rings = strip.len() as u32;
        if wireframe {
            for i in 0..rings {
                if strip[i as usize].rho == 0.0 {
                    continue;
                }
                for j in 0..SEGMENTS {
                    indices.extend([at(i, j), at(i, j + 1)]);
                }
            }
            for i in 0..rings.saturating_sub(1) {
                for j in (0..SEGMENTS).step_by(WIRE_MERIDIAN_EVERY as usize) {
                    indices.extend([at(i, j), at(i + 1, j)]);
                }
            }
            continue;
        }
        for i in 0..rings.saturating_sub(1) {
            let low_on_axis = strip[i as usize].rho == 0.0;
            let high_on_axis = strip[i as usize + 1].rho == 0.0;
            for j in 0..SEGMENTS {
                let (a, b) = (at(i, j), at(i, j + 1));
                let (c, d) = (at(i + 1, j), at(i + 1, j + 1));
                if !low_on_axis {
                    indices.extend([a, c, b]);
                }
                if !high_on_axis {
                    indices.extend([b, c, d]);
                }
            }
        }
    }
    Mesh { vertices, indices }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: [f32; 4] = [1.0; 4];

    fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    }
    fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    }
    fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }

    fn extent(mesh: &Mesh) -> ([f32; 3], [f32; 3]) {
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        for v in &mesh.vertices {
            for k in 0..3 {
                lo[k] = lo[k].min(v.position[k]);
                hi[k] = hi[k].max(v.position[k]);
            }
        }
        (lo, hi)
    }

    /// Each shape touches all six faces of its box, centred on it.
    #[test]
    fn each_shape_fills_its_box() {
        let size = [0.6, 2.0, 0.6];
        for shape in ["sphere", "capsule", "cylinder"] {
            let mesh = bounds_shape_mesh(shape, size, WHITE, false).unwrap();
            let (lo, hi) = extent(&mesh);
            for k in 0..3 {
                assert!(
                    (lo[k] + size[k] * 0.5).abs() < 1e-5 && (hi[k] - size[k] * 0.5).abs() < 1e-5,
                    "{shape}: axis {k} spans {}..{}, the box {}",
                    lo[k],
                    hi[k],
                    size[k]
                );
            }
        }
        assert!(bounds_shape_mesh("box", size, WHITE, false).is_none());
    }

    /// Every triangle winds counter-clockwise seen from outside (its face
    /// normal agrees with its corners'), has area, and every normal is a
    /// unit vector: a capsule, a sphere stretched to an ellipsoid and an
    /// elliptical cylinder alike.
    #[test]
    fn triangles_face_out_and_normals_are_unit() {
        for (shape, size) in [
            ("sphere", [1.0, 1.0, 1.0]),
            ("sphere", [2.0, 0.5, 1.0]),
            ("capsule", [0.4, 1.6, 0.4]),
            ("capsule", [1.0, 0.6, 1.0]),
            ("cylinder", [0.8, 0.3, 1.2]),
        ] {
            let mesh = bounds_shape_mesh(shape, size, WHITE, false).unwrap();
            assert!(!mesh.indices.is_empty());
            for v in &mesh.vertices {
                let n = v.normal;
                assert!(
                    (dot(n, n) - 1.0).abs() < 1e-4,
                    "{shape} {size:?}: normal {n:?}"
                );
            }
            for tri in mesh.indices.chunks_exact(3) {
                let [a, b, c] = [0, 1, 2].map(|k| mesh.vertices[tri[k] as usize]);
                let face = cross(sub(b.position, a.position), sub(c.position, a.position));
                assert!(
                    dot(face, face) > 1e-14,
                    "{shape} {size:?}: a triangle with no area"
                );
                let corners = [a.normal, b.normal, c.normal];
                let mean = [0, 1, 2].map(|k| corners.iter().map(|n| n[k]).sum::<f32>());
                assert!(
                    dot(face, mean) > 0.0,
                    "{shape} {size:?}: a triangle faces in"
                );
            }
        }
    }

    /// A capsule's ends are round: its points lie on the two caps' spheres
    /// or the band's cylinder, at the radius a capsule collider of
    /// `size = [0.4, 1.6, _]` has.
    #[test]
    fn a_capsule_is_the_capsule_collider_of_its_size() {
        let mesh = bounds_shape_mesh("capsule", [0.4, 1.6, 0.4], WHITE, false).unwrap();
        let (r, half_band) = (0.2_f32, 0.6_f32);
        for v in &mesh.vertices {
            let [x, y, z] = v.position;
            let nearest_axis_y = y.clamp(-half_band, half_band);
            let dist = (x * x + (y - nearest_axis_y).powi(2) + z * z).sqrt();
            assert!(
                (dist - r).abs() < 1e-5,
                "{:?} is {dist} from the axis segment",
                v.position
            );
        }
    }

    /// A wireframe is a line list over the same points.
    #[test]
    fn a_wireframe_is_lines() {
        let mesh = bounds_shape_mesh("cylinder", [1.0, 1.0, 1.0], WHITE, true).unwrap();
        assert_eq!(mesh.indices.len() % 2, 0);
        assert!(mesh
            .indices
            .chunks_exact(2)
            .all(|l| l[0] != l[1] && (l[1] as usize) < mesh.vertices.len()));
    }
}
