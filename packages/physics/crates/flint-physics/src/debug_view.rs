//! What physics shows of itself (#1770): every collider's shape as lines,
//! each joint's anchors and axis, this step's contact points, and the
//! counts the F3 Physics panel prints. A collider and its drawing can
//! differ (a swept track whose collider became a box, a cylinder drawn
//! from its base and collided round its centre); these lines are the
//! collider, drawn where Rapier has it.
//!
//! The lines are the frame's world lines (ADR 0083): depth-tested, so a
//! collider inside its mesh is hidden where the mesh is in front.
//!
//! | what | how |
//! |---|---|
//! | a static body's collider | sky blue |
//! | a kinematic body's | orange |
//! | a dynamic body's, awake | mint |
//! | a dynamic body's, asleep | lavender grey, fainter |
//! | a sensor | its body's colour, dashed |
//! | a joint | purple: each body's centre to its anchor, a cross at each anchor, the free axis of a hinge or slider, and the gap when the two anchors drift apart |
//! | a contact | vermillion: a cross at the point, a tick along the normal |

use crate::PhysicsSystem;
use flint_core::world_line::WorldLine;
use rapier3d::parry::shape::{Shape, TypedShape};
use rapier3d::prelude::*;
use std::collections::HashSet;

/// Display-space (sRGB) colours, the HUD's space (Okabe-Ito's blue and
/// orange, a mint and a lavender light enough for a dark hall).
pub const STATIC: [f32; 4] = [0.337, 0.706, 0.914, 0.9];
pub const KINEMATIC: [f32; 4] = [0.902, 0.624, 0.0, 1.0];
pub const DYNAMIC: [f32; 4] = [0.486, 0.949, 0.604, 1.0];
pub const SLEEPING: [f32; 4] = [0.620, 0.600, 0.780, 0.7];
pub const JOINT: [f32; 4] = [0.800, 0.475, 0.655, 1.0];
pub const CONTACT: [f32; 4] = [1.0, 0.353, 0.212, 1.0];

/// Widths in points.
const COLLIDER_WIDTH: f32 = 1.25;
const JOINT_WIDTH: f32 = 2.0;
const CONTACT_WIDTH: f32 = 2.0;

/// A ring's segments.
const RING: usize = 24;
/// A sensor's dashes: this much drawn, then [`GAP`] left out, in metres.
const DASH: f32 = 0.12;
const GAP: f32 = 0.08;
/// A heightfield is drawn at most this many cells a side, every nth cell
/// past it.
const HEIGHTFIELD_CELLS: usize = 96;
/// A contact's cross, half a side, and its normal's tick, in metres.
const CONTACT_CROSS: f32 = 0.03;
const CONTACT_TICK: f32 = 0.12;
/// A joint anchor's cross and its free axis, in metres.
const ANCHOR_CROSS: f32 = 0.05;
const JOINT_AXIS: f32 = 0.3;
/// Two anchors further apart than this have the gap drawn.
const JOINT_GAP: f32 = 0.005;

/// Which parts the view draws. Each on unless said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewParts {
    pub colliders: bool,
    pub joints: bool,
    pub contacts: bool,
}

impl Default for ViewParts {
    fn default() -> Self {
        Self {
            colliders: true,
            joints: true,
            contacts: true,
        }
    }
}

/// What one draw drew.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Drawn {
    pub colliders: usize,
    pub joints: usize,
    pub contacts: usize,
    pub segments: usize,
}

/// The simulation's counts, as the F3 Physics panel shows them.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PhysicsStats {
    /// Bodies by type: fixed, kinematic (either kind) and dynamic.
    pub static_bodies: usize,
    pub kinematic_bodies: usize,
    pub dynamic_bodies: usize,
    /// Dynamic bodies awake and asleep.
    pub awake: usize,
    pub asleep: usize,
    /// Dynamic bodies held still over ground that isn't in (#1975), among
    /// the asleep and awake.
    pub held: usize,
    /// Every collider, sensors among them.
    pub colliders: usize,
    pub sensors: usize,
    pub joints: usize,
    /// Collider pairs touching this step, and their solver's points.
    pub contact_pairs: usize,
    pub contact_points: usize,
    /// The last step's time in Rapier, in milliseconds (`None` before the
    /// first), and how many steps the world has taken.
    pub step_ms: Option<f32>,
    pub steps: u64,
    pub gravity: [f32; 3],
}

impl PhysicsSystem {
    /// The simulation's counts now (#1770): bodies by type, awake and
    /// asleep, colliders, joints, this step's contacts, the last step's
    /// time and the gravity.
    pub fn stats(&self) -> PhysicsStats {
        let w = &self.physics_world;
        let mut stats = PhysicsStats {
            colliders: w.collider_set.len(),
            sensors: w.collider_set.iter().filter(|(_, c)| c.is_sensor()).count(),
            joints: w.impulse_joint_set.len() + w.multibody_joint_set.iter().count(),
            step_ms: self.last_step_ms,
            steps: self.steps_taken,
            gravity: [w.gravity.x, w.gravity.y, w.gravity.z],
            held: self.held.len(),
            ..Default::default()
        };
        for (_, body) in w.rigid_body_set.iter() {
            match body.body_type() {
                RigidBodyType::Fixed => stats.static_bodies += 1,
                RigidBodyType::Dynamic => {
                    stats.dynamic_bodies += 1;
                    if body.is_sleeping() {
                        stats.asleep += 1;
                    } else {
                        stats.awake += 1;
                    }
                }
                RigidBodyType::KinematicPositionBased | RigidBodyType::KinematicVelocityBased => {
                    stats.kinematic_bodies += 1
                }
            }
        }
        for pair in w.narrow_phase.contact_pairs() {
            if pair.has_any_active_contact {
                stats.contact_pairs += 1;
                stats.contact_points += pair
                    .manifolds
                    .iter()
                    .map(|m| m.data.solver_contacts.len())
                    .sum::<usize>();
            }
        }
        stats
    }

    /// The physics view's lines (#1770), added to `out`: the parts `parts`
    /// asks for, in world space as Rapier has them now.
    pub fn debug_lines(&self, parts: ViewParts, out: &mut Vec<WorldLine>) -> Drawn {
        let before = out.len();
        let w = &self.physics_world;
        let mut drawn = Drawn::default();
        if parts.colliders {
            for (_, collider) in w.collider_set.iter() {
                let color = collider
                    .parent()
                    .and_then(|h| w.rigid_body_set.get(h))
                    .map_or(STATIC, body_color);
                let mut pen = Pen {
                    out,
                    color,
                    width: COLLIDER_WIDTH,
                    dashed: collider.is_sensor(),
                    phase: 0.0,
                };
                shape_lines(&mut pen, collider.position(), collider.shape());
                drawn.colliders += 1;
            }
        }
        if parts.joints {
            for (_, joint) in w.impulse_joint_set.iter() {
                let (Some(b1), Some(b2)) = (
                    w.rigid_body_set.get(joint.body1),
                    w.rigid_body_set.get(joint.body2),
                ) else {
                    continue;
                };
                joint_lines(out, b1, b2, &joint.data);
                drawn.joints += 1;
            }
        }
        if parts.contacts {
            for pair in w.narrow_phase.contact_pairs() {
                if !pair.has_any_active_contact {
                    continue;
                }
                for manifold in &pair.manifolds {
                    let n = manifold.data.normal;
                    for contact in &manifold.data.solver_contacts {
                        contact_lines(out, contact.point, n);
                        drawn.contacts += 1;
                    }
                }
            }
        }
        drawn.segments = out.len() - before;
        drawn
    }
}

/// A body's colour: by type, a sleeping dynamic body fainter.
fn body_color(body: &RigidBody) -> [f32; 4] {
    match body.body_type() {
        RigidBodyType::Fixed => STATIC,
        RigidBodyType::Dynamic if body.is_sleeping() => SLEEPING,
        RigidBodyType::Dynamic => DYNAMIC,
        RigidBodyType::KinematicPositionBased | RigidBodyType::KinematicVelocityBased => KINEMATIC,
    }
}

/// Draws segments in one colour, dashed or whole; a dash carries on from
/// one segment to the next, so a sensor's ring is dashed evenly round.
struct Pen<'a> {
    out: &'a mut Vec<WorldLine>,
    color: [f32; 4],
    width: f32,
    dashed: bool,
    /// How far into the dash-and-gap cycle the next segment starts
    phase: f32,
}

impl Pen<'_> {
    fn line(&mut self, a: Point<Real>, b: Point<Real>) {
        if !self.dashed {
            self.push(a, b);
            return;
        }
        let d = b - a;
        let len = d.norm();
        if len <= f32::EPSILON {
            return;
        }
        let cycle = DASH + GAP;
        let mut t = 0.0;
        while t < len {
            // The phase is kept inside one cycle, and each pass moves on by
            // at least a tenth of a millimetre, so rounding can't stall it
            let into = self.phase.rem_euclid(cycle);
            let (drawing, left) = if into < DASH {
                (true, DASH - into)
            } else {
                (false, cycle - into)
            };
            let end = (t + left.max(1.0e-4)).min(len);
            if drawing {
                self.push(a + d * (t / len), a + d * (end / len));
            }
            self.phase = into + (end - t);
            t = end;
        }
    }

    fn push(&mut self, a: Point<Real>, b: Point<Real>) {
        self.out.push(WorldLine {
            a: [a.x, a.y, a.z],
            b: [b.x, b.y, b.z],
            color: self.color,
            thickness: self.width,
        });
    }

    /// A segment given in `pose`'s frame.
    fn local(&mut self, pose: &Isometry<Real>, a: Point<Real>, b: Point<Real>) {
        self.line(pose * a, pose * b);
    }

    /// A ring of `radius` about `centre` in the plane of `u` and `v`, in
    /// `pose`'s frame; `sweep` of a turn from `u` (1 is the whole ring).
    fn ring(
        &mut self,
        pose: &Isometry<Real>,
        centre: Point<Real>,
        (u, v): (Vector<Real>, Vector<Real>),
        radius: f32,
        sweep: f32,
    ) {
        let steps = ((RING as f32) * sweep).ceil().max(1.0) as usize;
        let at = |i: usize| {
            let t = std::f32::consts::TAU * sweep * i as f32 / steps as f32;
            centre + (u * t.cos() + v * t.sin()) * radius
        };
        for i in 0..steps {
            self.local(pose, at(i), at(i + 1));
        }
    }
}

/// Two unit vectors at right angles to `d` and to each other.
fn across(d: Vector<Real>) -> (Vector<Real>, Vector<Real>) {
    let d = d.try_normalize(1.0e-6).unwrap_or_else(Vector::y);
    let seed = if d.x.abs() < 0.9 {
        Vector::x()
    } else {
        Vector::z()
    };
    let u = d.cross(&seed).normalize();
    (u, d.cross(&u))
}

/// A box's twelve edges, half `h` a side, about `centre`.
fn box_lines(pen: &mut Pen, pose: &Isometry<Real>, centre: Point<Real>, h: Vector<Real>) {
    let corner = |i: usize| {
        let s = |bit: usize| if i & bit != 0 { 1.0 } else { -1.0 };
        centre + Vector::new(h.x * s(1), h.y * s(2), h.z * s(4))
    };
    for i in 0..8 {
        for bit in [1, 2, 4] {
            if i & bit == 0 {
                pen.local(pose, corner(i), corner(i | bit));
            }
        }
    }
}

/// An upright (Y) cylinder's two rings and four sides.
fn cylinder_lines(pen: &mut Pen, pose: &Isometry<Real>, half_height: f32, radius: f32) {
    let flat = (Vector::x(), Vector::z());
    for y in [-half_height, half_height] {
        pen.ring(pose, Point::new(0.0, y, 0.0), flat, radius, 1.0);
    }
    for side in [Vector::x(), -Vector::x(), Vector::z(), -Vector::z()] {
        let s = side * radius;
        pen.local(
            pose,
            Point::new(s.x, -half_height, s.z),
            Point::new(s.x, half_height, s.z),
        );
    }
}

/// `shape` at `pose`, as lines.
fn shape_lines(pen: &mut Pen, pose: &Isometry<Real>, shape: &dyn Shape) {
    pen.phase = 0.0;
    let origin = Point::origin();
    match shape.as_typed_shape() {
        TypedShape::Ball(ball) => {
            let r = ball.radius;
            for plane in [
                (Vector::x(), Vector::y()),
                (Vector::y(), Vector::z()),
                (Vector::z(), Vector::x()),
            ] {
                pen.ring(pose, origin, plane, r, 1.0);
            }
        }
        TypedShape::Cuboid(cuboid) => box_lines(pen, pose, origin, cuboid.half_extents),
        TypedShape::RoundCuboid(round) => {
            let h = round
                .inner_shape
                .half_extents
                .add_scalar(round.border_radius);
            box_lines(pen, pose, origin, h);
        }
        TypedShape::Capsule(capsule) => {
            let (a, b, r) = (capsule.segment.a, capsule.segment.b, capsule.radius);
            let d = (b - a).try_normalize(1.0e-6).unwrap_or_else(Vector::y);
            let (u, v) = across(d);
            pen.ring(pose, a, (u, v), r, 1.0);
            pen.ring(pose, b, (u, v), r, 1.0);
            for side in [u, -u, v, -v] {
                pen.local(pose, a + side * r, b + side * r);
            }
            // The two caps, a half turn each way over the ends
            for side in [u, v] {
                pen.ring(pose, b, (side, d), r, 0.5);
                pen.ring(pose, a, (-side, -d), r, 0.5);
            }
        }
        TypedShape::Cylinder(cylinder) => {
            cylinder_lines(pen, pose, cylinder.half_height, cylinder.radius)
        }
        TypedShape::RoundCylinder(round) => cylinder_lines(
            pen,
            pose,
            round.inner_shape.half_height + round.border_radius,
            round.inner_shape.radius + round.border_radius,
        ),
        TypedShape::Cone(cone) => {
            let (hh, r) = (cone.half_height, cone.radius);
            pen.ring(
                pose,
                Point::new(0.0, -hh, 0.0),
                (Vector::x(), Vector::z()),
                r,
                1.0,
            );
            let apex = Point::new(0.0, hh, 0.0);
            for side in [Vector::x(), -Vector::x(), Vector::z(), -Vector::z()] {
                let s = side * r;
                pen.local(pose, Point::new(s.x, -hh, s.z), apex);
            }
        }
        TypedShape::Segment(segment) => pen.local(pose, segment.a, segment.b),
        TypedShape::Triangle(t) => {
            pen.local(pose, t.a, t.b);
            pen.local(pose, t.b, t.c);
            pen.local(pose, t.c, t.a);
        }
        TypedShape::TriMesh(mesh) => {
            let points = mesh.vertices();
            let mut seen = HashSet::new();
            for tri in mesh.indices() {
                for (i, j) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                    if seen.insert((i.min(j), i.max(j))) {
                        pen.local(pose, points[i as usize], points[j as usize]);
                    }
                }
            }
        }
        TypedShape::ConvexPolyhedron(hull) => {
            let points = hull.points();
            for edge in hull.edges() {
                let [i, j] = [edge.vertices.x, edge.vertices.y];
                pen.local(pose, points[i as usize], points[j as usize]);
            }
        }
        TypedShape::Polyline(polyline) => {
            let points = polyline.vertices();
            for [i, j] in polyline.indices() {
                pen.local(pose, points[*i as usize], points[*j as usize]);
            }
        }
        TypedShape::HeightField(field) => {
            let (rows, columns) = field.num_cells_ij();
            let every = rows.max(columns).div_ceil(HEIGHTFIELD_CELLS).max(1);
            for i in (0..rows).step_by(every) {
                for j in (0..columns).step_by(every) {
                    let (first, second) = field.triangles_at(i, j);
                    for t in [first, second].into_iter().flatten() {
                        pen.local(pose, t.a, t.b);
                        pen.local(pose, t.b, t.c);
                        pen.local(pose, t.c, t.a);
                    }
                }
            }
        }
        TypedShape::Compound(compound) => {
            for (part, shape) in compound.shapes() {
                shape_lines(pen, &(pose * part), shape.as_ref());
            }
        }
        TypedShape::HalfSpace(half) => {
            // A plane has no edge: a 4 m square of it about its origin
            let (u, v) = across(*half.normal);
            let corners = [u + v, u - v, -u - v, -u + v].map(|c| origin + c * 2.0);
            for i in 0..4 {
                pen.local(pose, corners[i], corners[(i + 1) % 4]);
            }
        }
        _ => {
            // A shape with no drawing of its own: its bounds
            let aabb = shape.compute_local_aabb();
            box_lines(pen, pose, aabb.center(), aabb.half_extents());
        }
    }
}

/// A joint: each body's centre to its anchor, a cross at each anchor, a
/// hinge's or slider's free axis, and the gap when the anchors part.
fn joint_lines(out: &mut Vec<WorldLine>, b1: &RigidBody, b2: &RigidBody, joint: &GenericJoint) {
    let frame1 = b1.position() * joint.local_frame1;
    let frame2 = b2.position() * joint.local_frame2;
    let anchor1 = Point::from(frame1.translation.vector);
    let anchor2 = Point::from(frame2.translation.vector);
    let mut pen = Pen {
        out,
        color: JOINT,
        width: JOINT_WIDTH,
        dashed: false,
        phase: 0.0,
    };
    pen.line(Point::from(b1.translation().clone_owned()), anchor1);
    pen.line(Point::from(b2.translation().clone_owned()), anchor2);
    for (anchor, frame) in [(anchor1, &frame1), (anchor2, &frame2)] {
        for axis in [Vector::x(), Vector::y(), Vector::z()] {
            let d = frame.rotation * axis * ANCHOR_CROSS;
            pen.line(anchor - d, anchor + d);
        }
    }
    let free = !joint.locked_axes;
    if free == JointAxesMask::ANG_X || free == JointAxesMask::LIN_X {
        let d = frame1.rotation * Vector::x() * JOINT_AXIS;
        pen.line(anchor1 - d, anchor1 + d);
    }
    if (anchor2 - anchor1).norm() > JOINT_GAP {
        pen.color = CONTACT;
        pen.line(anchor1, anchor2);
    }
}

/// A contact point: a cross, and a tick along the normal.
fn contact_lines(out: &mut Vec<WorldLine>, point: Point<Real>, normal: Vector<Real>) {
    let mut pen = Pen {
        out,
        color: CONTACT,
        width: CONTACT_WIDTH,
        dashed: false,
        phase: 0.0,
    };
    for axis in [Vector::x(), Vector::y(), Vector::z()] {
        let d = axis * CONTACT_CROSS;
        pen.line(point - d, point + d);
    }
    pen.line(point, point + normal * CONTACT_TICK);
}
