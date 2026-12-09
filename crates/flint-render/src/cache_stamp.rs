//! Stamps for the renderer's asset caches (#1831): a mesh cache or texture
//! cache takes a new one each time what it holds changes, so extraction can
//! keep a still entity's draws while neither moved.
//!
//! One counter for the process, as the world's write stamps are
//! (`FlintWorld::write_stamp`, #1221): a cache made again (a new scene, a
//! new renderer) never reads as one a kept draw was made from.

use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

/// A stamp no cache in this process has had.
pub(crate) fn next() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}
