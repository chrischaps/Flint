//! Where the frame draws a body that moves between fixed steps (#1683).
//!
//! Physics writes a dynamic body's pose back once a fixed step (1/60 s), so
//! at 144 Hz a body moves on about 40% of frames and holds still on the
//! rest. The world's transforms stay those stepped poses: scripts, physics
//! and the cameras' own steps read them. What the frame draws is laid over
//! them here: for each moving body, the rigid move from its stepped pose to
//! where it is drawn this frame (its pose blended between the last two
//! steps by the clock's carried fraction), in world space. The drawn
//! matrix of an entity is that move times its world matrix, taken from its
//! nearest ancestor (itself included) that has one, so a body's children
//! (a kart's wheels and seat) ride with it.
//!
//! Only what draws reads it ([`FlintWorld::drawn_matrix`]): the renderer,
//! its lights, styles and render features, the particles' emitters.
//! Physics sets it after a frame's steps; nothing else writes it. With no
//! offset set, every drawn read is the world's own, walking nothing more.

use std::collections::HashMap;

use flint_core::{mat4_mul, EntityId, Vec3};

use crate::written::fresh_stamp;
use crate::FlintWorld;

/// One body's move from its stepped pose to its drawn one.
#[derive(Clone, Copy, Debug)]
struct Offset {
    /// The rigid move, in world space (column-major, as the world's
    /// matrices)
    matrix: [[f32; 4]; 4],
    /// New to the process each time it is set, from the counter write
    /// stamps come from (and not noted in the write log: no record
    /// changed), so a renderer that keeps a still entity's draws on its
    /// stamps sees a drawn move as a change (#1831)
    stamp: u64,
}

/// The frame's offsets, by entity.
#[derive(Default)]
pub(crate) struct Drawn {
    offsets: HashMap<EntityId, Offset>,
}

impl Drawn {
    pub(crate) fn clear(&mut self) {
        self.offsets.clear();
    }

    pub(crate) fn remove(&mut self, id: EntityId) {
        self.offsets.remove(&id);
    }
}

impl FlintWorld {
    /// Lay this frame's drawn offsets over the world (#1683), in place of
    /// the last frame's: for each body, the rigid move in world space from
    /// its stepped pose (its world matrix) to where the frame draws it.
    /// A body left out is drawn where it is. Physics sets these after a
    /// frame's fixed steps; an id that names no entity is skipped.
    pub fn set_drawn_offsets(
        &mut self,
        offsets: impl IntoIterator<Item = (EntityId, [[f32; 4]; 4])>,
    ) {
        self.drawn.offsets.clear();
        for (id, matrix) in offsets {
            if self.contains(id) {
                let stamp = fresh_stamp();
                self.drawn.offsets.insert(id, Offset { matrix, stamp });
            }
        }
    }

    /// Whether any entity is drawn away from its stepped pose this frame.
    pub fn has_drawn_offsets(&self) -> bool {
        !self.drawn.offsets.is_empty()
    }

    /// The entity's own drawn offset: its move and that move's stamp, not
    /// an ancestor's. `None` for an entity drawn where its world matrix
    /// puts it.
    pub fn drawn_offset(&self, id: EntityId) -> Option<([[f32; 4]; 4], u64)> {
        self.drawn.offsets.get(&id).map(|o| (o.matrix, o.stamp))
    }

    /// The offset that moves `id`: its own, else its nearest ancestor's.
    fn drawn_offset_over(&self, id: EntityId) -> Option<&Offset> {
        if self.drawn.offsets.is_empty() {
            return None;
        }
        let mut at = id;
        // Depth-capped as every walk up a chain is (#680): `set_parent`
        // refuses a cycle, but a cap costs nothing
        for _ in 0..256 {
            if let Some(offset) = self.drawn.offsets.get(&at) {
                return Some(offset);
            }
            at = self.get_parent(at)?;
        }
        None
    }

    /// Where the frame draws the entity (#1683): its world matrix
    /// ([`Self::get_world_matrix`]), moved by the drawn offset of its
    /// nearest ancestor (itself included) that has one. The same as the
    /// world matrix for everything physics doesn't move between steps.
    /// `None` when the entity has no transform of its own.
    pub fn drawn_matrix(&self, id: EntityId) -> Option<[[f32; 4]; 4]> {
        let world = self.get_world_matrix(id)?;
        Some(match self.drawn_offset_over(id) {
            Some(offset) => mat4_mul(&offset.matrix, &world),
            None => world,
        })
    }

    /// [`Self::get_frame_matrix`], drawn: the frame the entity's children
    /// are drawn in.
    pub fn drawn_frame_matrix(&self, id: EntityId) -> [[f32; 4]; 4] {
        let frame = self.get_frame_matrix(id);
        match self.drawn_offset_over(id) {
            Some(offset) => mat4_mul(&offset.matrix, &frame),
            None => frame,
        }
    }

    /// [`Self::get_world_position`], drawn: where the frame draws the
    /// entity's origin.
    pub fn drawn_position(&self, id: EntityId) -> Option<Vec3> {
        let m = self.drawn_matrix(id)?;
        Some(Vec3::new(m[3][0], m[3][1], m[3][2]))
    }
}

#[cfg(test)]
mod tests {
    use crate::FlintWorld;
    use flint_core::EntityId;

    fn place(world: &mut FlintWorld, name: &str, at: [f64; 3]) -> EntityId {
        let id = world.spawn(name).unwrap();
        let mut t = toml::map::Map::new();
        t.insert(
            "position".into(),
            toml::Value::Array(at.iter().map(|v| toml::Value::Float(*v)).collect()),
        );
        world
            .set_component(id, "transform", toml::Value::Table(t))
            .unwrap();
        id
    }

    /// A move of `by` in world space.
    fn shift(by: [f32; 3]) -> [[f32; 4]; 4] {
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [by[0], by[1], by[2], 1.0],
        ]
    }

    #[test]
    fn with_no_offset_an_entity_is_drawn_where_it_is() {
        let mut world = FlintWorld::new();
        let a = place(&mut world, "a", [1.0, 2.0, 3.0]);
        assert!(!world.has_drawn_offsets());
        assert_eq!(world.drawn_matrix(a), world.get_world_matrix(a));
        assert_eq!(world.drawn_frame_matrix(a), world.get_frame_matrix(a));
    }

    #[test]
    fn a_body_and_its_children_are_drawn_moved_and_the_world_is_not() {
        let mut world = FlintWorld::new();
        let body = place(&mut world, "body", [10.0, 0.0, 0.0]);
        let wheel = place(&mut world, "wheel", [0.5, 0.0, 0.0]);
        world.set_parent(wheel, body).unwrap();
        let other = place(&mut world, "other", [0.0, 0.0, 5.0]);
        let stamp = world.write_stamp(body);

        world.set_drawn_offsets([(body, shift([-0.25, 0.0, 0.0]))]);
        assert!(world.has_drawn_offsets());
        let p = world.drawn_position(body).unwrap();
        assert_eq!([p.x, p.y, p.z], [9.75, 0.0, 0.0]);
        let w = world.drawn_position(wheel).unwrap();
        assert_eq!([w.x, w.y, w.z], [10.25, 0.0, 0.0]);
        assert_eq!(world.drawn_matrix(other), world.get_world_matrix(other));
        // What scripts and physics read is still the stepped pose, and no
        // record was written
        let stepped = world.get_world_position(body).unwrap();
        assert_eq!(stepped.x, 10.0);
        assert_eq!(world.write_stamp(body), stamp);

        // The next frame's set replaces this one's
        world.set_drawn_offsets([]);
        assert_eq!(world.drawn_matrix(wheel), world.get_world_matrix(wheel));
    }

    #[test]
    fn each_set_takes_a_new_stamp_and_a_despawn_or_clear_drops_it() {
        let mut world = FlintWorld::new();
        let body = place(&mut world, "body", [0.0; 3]);
        world.set_drawn_offsets([(body, shift([0.1, 0.0, 0.0]))]);
        let (_, first) = world.drawn_offset(body).unwrap();
        world.set_drawn_offsets([(body, shift([0.1, 0.0, 0.0]))]);
        let (_, second) = world.drawn_offset(body).unwrap();
        assert!(second > first);
        // A stamp from the write stamps' counter: newer than the last write
        assert!(second > world.write_stamp(body).unwrap());

        world.despawn(body).unwrap();
        assert!(!world.has_drawn_offsets());
        let again = place(&mut world, "again", [0.0; 3]);
        world.set_drawn_offsets([(again, shift([1.0, 0.0, 0.0]))]);
        world.clear();
        assert!(!world.has_drawn_offsets());
        // An id that names nothing is skipped
        world.set_drawn_offsets([(again, shift([1.0, 0.0, 0.0]))]);
        assert!(!world.has_drawn_offsets());
    }
}
