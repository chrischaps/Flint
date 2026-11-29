//! A `mesh` collider's internal edges (#1767): a marble rolling down a
//! trough made of triangles goes as fast as down the same trough made of
//! boxes, however finely the triangles are cut. Before, every edge
//! between two triangles was a small wall, and the finer the mesh the
//! slower the marble went: at the drawn spacing of a swept track (6 cm)
//! it was held at 0.6 m/s.
//!
//! The trough is the issue's: 8 m falling 8.8% (Cascade's return channel),
//! a marble 0.22 m across, friction 0.35, damping 0.25, released at rest.

use super::*;
use crate::ColliderMesh;
use flint_runtime::EventBus;
use std::sync::Arc;

const DT: f32 = 1.0 / 60.0;
/// Metres down per metre along +X.
const FALL: f32 = 0.088;
/// The trough runs from x = 0 to `LENGTH`; its floor is at `TOP` at x = 0.
const LENGTH: f32 = 8.2;
const TOP: f32 = 1.0;
/// The floor is `2 * HALF_WIDTH` across, the walls `WALL` high.
const HALF_WIDTH: f32 = 0.2;
const WALL: f32 = 0.3;
const RADIUS: f32 = 0.11;
const START: f32 = 0.4;
/// The issue's timed run: the time to roll this far along X.
const RUN: f32 = 7.5;

fn floor_y(x: f32) -> f32 {
    TOP - FALL * x
}

fn spawn(world: &mut FlintWorld, name: &str, text: &str) -> EntityId {
    let id = world.spawn(name).unwrap();
    let table: toml::Table = toml::from_str(text).unwrap();
    for (component, data) in table {
        world.set_component(id, &component, data).unwrap();
    }
    id
}

/// The trough's U as a sweep draws it: profile points across, from the
/// top of the left wall down, across the floor (in four strips, so the
/// marble runs along an edge) and up the right wall. Heights are over the
/// floor at that x; walls stand straight up.
fn profile() -> Vec<(f32, f32)> {
    let w = HALF_WIDTH;
    vec![
        (-w, WALL),
        (-w, WALL * 0.5),
        (-w, 0.0),
        (-w * 0.5, 0.0),
        (0.0, 0.0),
        (w * 0.5, 0.0),
        (w, 0.0),
        (w, WALL * 0.5),
        (w, WALL),
    ]
}

/// The trough as triangles cut every `spacing` metres along it, each
/// triangle with its own three corners, as a flat-shaded GLB has them (so
/// neighbours share positions, not indices). Wound counter-clockwise seen
/// from inside the trough; `flipped` winds every one the other way.
fn trough_mesh(spacing: f32, flipped: bool) -> ColliderMesh {
    let stations = (LENGTH / spacing).ceil() as usize;
    let at = |i: usize| (i as f32 * LENGTH / stations as f32).min(LENGTH);
    let prof = profile();
    let mut positions = Vec::new();
    let mut triangles = Vec::new();
    for i in 0..stations {
        let (x0, x1) = (at(i), at(i + 1));
        for j in 0..prof.len() - 1 {
            let p = |x: f32, (z, up): (f32, f32)| [x, floor_y(x) + up, z];
            let a = p(x0, prof[j]);
            let b = p(x0, prof[j + 1]);
            let c = p(x1, prof[j + 1]);
            let d = p(x1, prof[j]);
            for tri in [[a, b, c], [a, c, d]] {
                let n = positions.len() as u32;
                positions.extend(tri);
                triangles.push(if flipped {
                    [n, n + 2, n + 1]
                } else {
                    [n, n + 1, n + 2]
                });
            }
        }
    }
    ColliderMesh {
        positions,
        triangles,
    }
}

#[derive(Clone, Copy, Debug)]
enum Trough {
    /// The floor and the two walls, three static boxes
    Boxes,
    /// One static `mesh` collider cut every so many metres
    Mesh { spacing: f32, double_sided: bool },
}

/// The marble's centre over the floor at `x`, released at rest.
fn marble(world: &mut FlintWorld, x: f32) -> EntityId {
    let lift = RADIUS * (1.0 + FALL * FALL).sqrt() + 0.001;
    spawn(
        world,
        "marble",
        &format!(
            "[transform]\nposition = [{x}, {}, 0]\n\
             [rigidbody]\nbody_type = \"dynamic\"\nmass = 0.05\nlinear_damping = 0.25\n\
             [collider]\nshape = \"sphere\"\nsize = [{d}, {d}, {d}]\nfriction = 0.35\n",
            floor_y(x) + lift,
            d = 2.0 * RADIUS
        ),
    )
}

/// A world with the trough built as `kind` and the marble at `START`.
fn trough(kind: Trough) -> (FlintWorld, PhysicsSystem, EntityId) {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    match kind {
        Trough::Boxes => {
            let angle = -FALL.atan();
            let normal = [-angle.sin(), angle.cos()];
            // A box's centre: `up` along the slope's normal from the floor
            // at the trough's middle
            let centre = |up: f32, z: f32| {
                let x = LENGTH * 0.5;
                [x + normal[0] * up, floor_y(x) + normal[1] * up, z]
            };
            let slab = |world: &mut FlintWorld, name: &str, c: [f32; 3], size: [f32; 3]| {
                spawn(
                    world,
                    name,
                    &format!(
                        "[transform]\nposition = {c:?}\nrotation = [0, 0, {}]\n\
                         [rigidbody]\nbody_type = \"static\"\n\
                         [collider]\nshape = \"box\"\nsize = {size:?}\n",
                        angle.to_degrees()
                    ),
                );
            };
            let t = 0.1;
            slab(
                &mut world,
                "floor",
                centre(-t * 0.5, 0.0),
                [LENGTH, t, 2.0 * HALF_WIDTH],
            );
            for (name, side) in [("left", -1.0), ("right", 1.0)] {
                slab(
                    &mut world,
                    name,
                    centre(WALL * 0.5, side * (HALF_WIDTH + t * 0.5)),
                    [LENGTH, WALL, t],
                );
            }
        }
        Trough::Mesh {
            spacing,
            double_sided,
        } => {
            let id = spawn(
                &mut world,
                "trough",
                &format!(
                    "[transform]\nposition = [0, 0, 0]\n[rigidbody]\nbody_type = \"static\"\n\
                     [collider]\nshape = \"mesh\"\ndouble_sided = {double_sided}\n"
                ),
            );
            sys.set_collider_mesh(id, Arc::new(trough_mesh(spacing, false)));
        }
    }
    let ball = marble(&mut world, START);
    sys.initialize(&mut world).unwrap();
    (world, sys, ball)
}

/// Seconds the marble takes to roll `RUN` m along the trough, or `None`
/// in `limit` seconds, with how far it got and its speed at the end.
fn time_down(kind: Trough, limit: f32) -> (Option<f32>, f32, f32) {
    let (mut world, mut sys, ball) = trough(kind);
    let mut bus = EventBus::new();
    let mut last = START;
    for step in 1..=(limit / DT) as usize {
        sys.fixed_update(&mut world, DT as f64, &mut bus).unwrap();
        let p = world.get_transform(ball).unwrap().position;
        assert!(
            p.y > floor_y(p.x) - 0.05,
            "{kind:?}: the marble fell through the trough at {p:?}"
        );
        if p.x - START >= RUN {
            let speed = (p.x - last) / DT * (1.0 + FALL * FALL).sqrt();
            return (Some(step as f32 * DT), p.x - START, speed);
        }
        last = p.x;
    }
    let p = world.get_transform(ball).unwrap().position;
    let speed = (p.x - last) / DT * (1.0 + FALL * FALL).sqrt();
    (None, p.x - START, speed)
}

fn mesh(spacing: f32) -> Trough {
    Trough::Mesh {
        spacing,
        double_sided: false,
    }
}

/// Done when: the 6 cm mesh trough runs within 5% of the boxes' time.
#[test]
fn a_marble_rolls_down_a_mesh_trough_as_fast_as_down_boxes() {
    let (boxes, _, top) = time_down(Trough::Boxes, 15.0);
    let boxes = boxes.expect("the marble rolls down the boxes");
    eprintln!("boxes: {boxes:.2} s, {top:.2} m/s at the end");
    for spacing in [1.0, 0.25, 0.06] {
        let (t, got, speed) = time_down(mesh(spacing), 15.0);
        eprintln!("mesh at {spacing} m: {t:?} s ({got:.2} m, {speed:.2} m/s at the end)");
        let t = t.unwrap_or_else(|| panic!("at {spacing} m it got {got} m in 15 s"));
        assert!(
            (t - boxes).abs() <= boxes * 0.05,
            "a mesh cut every {spacing} m: {t:.2} s, the boxes {boxes:.2} s"
        );
    }
}

/// What the test above is for: without the fix (`double_sided`, which
/// builds the triangles as before #1767) the fine mesh is far slower.
#[test]
fn a_double_sided_mesh_trough_still_bumps_at_every_edge() {
    let (boxes, _, _) = time_down(Trough::Boxes, 15.0);
    let boxes = boxes.unwrap();
    let (t, got, speed) = time_down(
        Trough::Mesh {
            spacing: 0.06,
            double_sided: true,
        },
        15.0,
    );
    eprintln!("double-sided at 6 cm: {t:?} s ({got:.2} m, {speed:.2} m/s); boxes {boxes:.2} s");
    assert!(
        t.is_none_or(|t| t > boxes * 1.2),
        "the old triangles ran in {t:?} s, the boxes in {boxes:.2} s"
    );
}

// ----------------------------------------------------------------------
// The cost: a fixed mesh is one-sided
// ----------------------------------------------------------------------

/// A 4 m square of two triangles at y = 0, facing up unless `flipped`.
fn floor_mesh(flipped: bool) -> ColliderMesh {
    let p = [
        [-2.0, 0.0, -2.0],
        [-2.0, 0.0, 2.0],
        [2.0, 0.0, 2.0],
        [2.0, 0.0, -2.0],
    ];
    let mut t = [[0, 1, 2], [0, 2, 3]];
    if flipped {
        t = t.map(|[a, b, c]| [a, c, b]);
    }
    ColliderMesh {
        positions: p.to_vec(),
        triangles: t.to_vec(),
    }
}

/// Where a ball dropped from 1 m onto [`floor_mesh`] is after 2 s.
fn drop_on(flipped: bool, double_sided: bool) -> f32 {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let floor = spawn(
        &mut world,
        "floor",
        &format!(
            "[rigidbody]\nbody_type = \"static\"\n\
             [collider]\nshape = \"mesh\"\ndouble_sided = {double_sided}\n"
        ),
    );
    let ball = spawn(
        &mut world,
        "ball",
        "[transform]\nposition = [0.3, 1, 0.2]\n[rigidbody]\nbody_type = \"dynamic\"\n\
         [collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n",
    );
    sys.set_collider_mesh(floor, Arc::new(floor_mesh(flipped)));
    sys.initialize(&mut world).unwrap();
    let mut bus = EventBus::new();
    for _ in 0..120 {
        sys.fixed_update(&mut world, DT as f64, &mut bus).unwrap();
    }
    world.get_transform(ball).unwrap().position.y
}

#[test]
fn a_mesh_meets_things_from_its_front_and_double_sided_from_both() {
    let rests = |y: f32| (y - 0.25).abs() < 0.01;
    assert!(rests(drop_on(false, false)), "{}", drop_on(false, false));
    // Seen from above, a face wound clockwise is its back: the ball falls
    // through, as it would through a model drawn inside out
    assert!(drop_on(true, false) < -1.0, "{}", drop_on(true, false));
    assert!(rests(drop_on(true, true)), "{}", drop_on(true, true));
    assert!(rests(drop_on(false, true)), "{}", drop_on(false, true));
}

/// The bowl in the issue's comment: a lathed dish whose pole ring is 40
/// vertices at one point, so 40 triangles there have no area. Before, a
/// ball at the bottom went through them; they are dropped now, and the
/// ball rests on the faces round them.
#[test]
fn a_ball_rests_at_the_pole_of_a_lathed_bowl() {
    let (segments, rings) = (40usize, 8usize);
    let mut positions = Vec::new();
    let mut triangles = Vec::new();
    // Ring k at radius k * 0.25, height (k * 0.25)^2 * 0.5; ring 0 is
    // `segments` copies of the pole
    for k in 0..=rings {
        let r = k as f32 * 0.25;
        for s in 0..segments {
            let a = s as f32 / segments as f32 * std::f32::consts::TAU;
            positions.push([r * a.cos(), r * r * 0.5, r * a.sin()]);
        }
    }
    let v = |k: usize, s: usize| (k * segments + s % segments) as u32;
    for k in 0..rings {
        for s in 0..segments {
            // Up, seen from inside the bowl
            triangles.push([v(k, s), v(k, s + 1), v(k + 1, s + 1)]);
            triangles.push([v(k, s), v(k + 1, s + 1), v(k + 1, s)]);
        }
    }
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let bowl = spawn(
        &mut world,
        "bowl",
        "[rigidbody]\nbody_type = \"static\"\n[collider]\nshape = \"mesh\"\n",
    );
    let ball = spawn(
        &mut world,
        "ball",
        "[transform]\nposition = [0.05, 1, 0.03]\n[rigidbody]\nbody_type = \"dynamic\"\n\
         [collider]\nshape = \"sphere\"\nsize = [0.38, 0.38, 0.38]\n",
    );
    sys.set_collider_mesh(
        bowl,
        Arc::new(ColliderMesh {
            positions,
            triangles,
        }),
    );
    sys.initialize(&mut world).unwrap();
    let mut bus = EventBus::new();
    for _ in 0..240 {
        sys.fixed_update(&mut world, DT as f64, &mut bus).unwrap();
    }
    let p = world.get_transform(ball).unwrap().position;
    eprintln!("the ball in the bowl rests at {p:?}");
    assert!(
        p.y > 0.18 && p.y < 0.22,
        "the ball rests on the bowl, its centre one radius up: {p:?}"
    );
}
