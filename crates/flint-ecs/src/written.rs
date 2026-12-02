//! What a world wrote lately, in order (#1839): every stamp
//! [`FlintWorld::write_stamp`](crate::FlintWorld::write_stamp) takes, with
//! its entity, so a system that keeps what it read from thousands of
//! entities (physics' bodies and colliders) visits only those written
//! since it last looked, not all of them.

use flint_core::EntityId;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

/// Where every stamp comes from: one counter for the process, so no two
/// writes anywhere share a stamp, and an entity of a world made again (a
/// reload) never reads as one a system already saw.
static NEXT_WRITE_STAMP: AtomicU64 = AtomicU64::new(1);

/// Where each log's identity comes from, so a mark is never taken for
/// another world's, nor for this world's before a [`WriteLog::forget`].
static NEXT_LOG: AtomicU64 = AtomicU64::new(1);

/// The most writes a log remembers. A reader further behind than that
/// walks everything, as it would with no log. 16 bytes each: a full log is
/// 256 KB. A frame of the Mountain's flight writes a few dozen.
pub const WRITE_LOG: usize = 16_384;

/// A place in a world's writes, from
/// [`FlintWorld::write_mark`](crate::FlintWorld::write_mark), to ask
/// [`FlintWorld::written_since`](crate::FlintWorld::written_since) from
/// later. The default is no world's: everything since it is unknown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WriteMark {
    log: u64,
    stamp: u64,
}

/// A stamp from the write stamps' counter that no log notes: a drawn
/// offset's (#1683, `drawn.rs`), which changes no record but must read as
/// newer than every write before it to a reader that keeps draws on stamps.
pub(crate) fn fresh_stamp() -> u64 {
    NEXT_WRITE_STAMP.fetch_add(1, Ordering::Relaxed)
}

pub(crate) struct WriteLog {
    /// This log's identity
    id: u64,
    /// (stamp, entity), oldest first; stamps only rise
    entries: VecDeque<(u64, EntityId)>,
    /// Every write of this world after this stamp is in `entries`
    complete_after: u64,
    /// The newest stamp this world took (0: none yet)
    latest: u64,
}

impl WriteLog {
    pub(crate) fn new() -> Self {
        Self {
            id: NEXT_LOG.fetch_add(1, Ordering::Relaxed),
            entries: VecDeque::new(),
            complete_after: 0,
            latest: 0,
        }
    }

    /// A new stamp for a write to `id`, noted.
    pub(crate) fn note(&mut self, id: EntityId) -> u64 {
        let stamp = NEXT_WRITE_STAMP.fetch_add(1, Ordering::Relaxed);
        self.entries.push_back((stamp, id));
        if self.entries.len() > WRITE_LOG {
            if let Some((dropped, _)) = self.entries.pop_front() {
                self.complete_after = dropped;
            }
        }
        self.latest = stamp;
        stamp
    }

    /// Start again under a new identity: every mark taken before reads as
    /// unknown (the world was cleared).
    pub(crate) fn forget(&mut self) {
        *self = Self::new();
    }

    pub(crate) fn mark(&self) -> WriteMark {
        WriteMark {
            log: self.id,
            stamp: self.latest,
        }
    }

    pub(crate) fn since(&self, mark: WriteMark) -> Option<impl Iterator<Item = EntityId> + '_> {
        if mark.log != self.id || mark.stamp < self.complete_after {
            return None;
        }
        let from = self.entries.partition_point(|&(s, _)| s <= mark.stamp);
        Some(self.entries.range(from..).map(|&(_, id)| id))
    }
}

#[cfg(test)]
mod tests {
    use crate::{FlintWorld, WriteMark, WRITE_LOG};
    use flint_core::EntityId;

    fn since(world: &FlintWorld, mark: WriteMark) -> Option<Vec<EntityId>> {
        world.written_since(mark).map(|ids| ids.collect())
    }

    #[test]
    fn the_log_lists_what_was_written_since_a_mark_in_order() {
        let mut world = FlintWorld::new();
        let a = world.spawn("a").unwrap();
        let b = world.spawn("b").unwrap();
        let c = world.spawn("c").unwrap();
        let mark = world.write_mark();
        assert_eq!(since(&world, mark), Some(vec![]));
        world
            .set_field(b, "transform", "x", toml::Value::Integer(1))
            .unwrap();
        world.set_parent(c, a).unwrap();
        world
            .set_field(b, "transform", "y", toml::Value::Integer(2))
            .unwrap();
        assert_eq!(since(&world, mark), Some(vec![b, c, b]));
        let later = world.write_mark();
        world.despawn(a).unwrap();
        // The subtree, parent first
        assert_eq!(since(&world, later), Some(vec![a, c]));
        // A read stamps nothing
        let _ = world.get_components(b);
        assert_eq!(since(&world, world.write_mark()), Some(vec![]));
    }

    #[test]
    fn a_mark_from_another_world_or_before_a_clear_is_unknown() {
        let mut one = FlintWorld::new();
        let two = FlintWorld::new();
        one.spawn("a").unwrap();
        assert_eq!(since(&two, one.write_mark()), None);
        assert_eq!(since(&one, WriteMark::default()), None);
        let mark = one.write_mark();
        one.clear();
        assert_eq!(since(&one, mark), None);
        assert_eq!(since(&one, one.write_mark()), Some(vec![]));
    }

    #[test]
    fn a_mark_older_than_the_log_is_unknown() {
        let mut world = FlintWorld::new();
        let a = world.spawn("a").unwrap();
        let mark = world.write_mark();
        for i in 0..WRITE_LOG {
            world
                .set_field(a, "t", "x", toml::Value::Integer(i as i64))
                .unwrap();
        }
        // Exactly the log's length since the mark: all of it is there
        assert_eq!(since(&world, mark).map(|v| v.len()), Some(WRITE_LOG));
        world
            .set_field(a, "t", "x", toml::Value::Integer(-1))
            .unwrap();
        assert_eq!(since(&world, mark), None);
        let mark = world.write_mark();
        world
            .set_field(a, "t", "x", toml::Value::Integer(-2))
            .unwrap();
        assert_eq!(since(&world, mark), Some(vec![a]));
    }
}
