//! A still entity's draws, kept from the frame before (#1831).
//!
//! Extraction rebuilt every model entity's draw items every frame: the
//! world matrix, the material read up the parent chain (overrides, tint,
//! emission, unlit, glow), each sub-mesh's textures and material hash, the
//! bind cache lookups, the bounds and the level of detail. With repeated
//! models instanced (#1824) that was most of a forest's CPU frame, and a
//! still tree paid it all to come out with the same items.
//!
//! [`KeptDraws`] holds what the last full extraction of a model entity
//! pushed, under what it was made from:
//!
//! - the **write stamps** of the entity and every ancestor
//!   (`FlintWorld::write_stamp`, #1221), folded into the largest: a stamp is
//!   new to the process at every write and reparent, so any change on the
//!   chain makes the largest larger, and a new parent moves the child's own;
//! - the **mesh cache's** and **texture cache's** stamps (`cache_stamp`),
//!   which move when a mesh or texture is uploaded, replaced or removed (a
//!   map that finishes loading flips a `has_*` flag);
//! - the **bind cache's** stamp, which moves when it is emptied (a scene
//!   bound, a device or MSAA change).
//!
//! When all of them hold, the entity's items are pushed again as they were
//! (fresh copies: no cull, no batch, the plain vertex stage, which the
//! passes after extraction set again), and their shared materials touched
//! as the full path would have. The draw list comes out the same, item for
//! item, in the same order.
//!
//! A kept entity's bind cache entries are **pinned** (`CachedDrawBinds::kept`)
//! rather than touched every frame, which was a cache miss an item: only
//! that entity's own full extraction changes an entry (its key is the
//! entity's), and a pinned one is never evicted, so the entries the items
//! hold are the cache's for as long as the record is. The record unpins
//! them when it goes (replaced, or not seen by a frame's walk).
//!
//! What extraction reads beyond the entity turns the shortcut off for the
//! frame (`update_from_world`'s `keeps`): normal arrows (made per draw) and
//! motion holds (the drawn matrix is the held one). The style mask,
//! selection, instancing and shallow wooze read the items after extraction,
//! so they need nothing here. Under the wireframe views each kept item
//! brings its lines (#2297, `wire_overlay.rs`) from the edges its mesh
//! already has; an entity with a mesh whose edges aren't made is read
//! afresh, since its record holds no triangles to make them from.

use super::wire_overlay::WireEdges;
use super::{Blend, Draw, DrawBindCache, DrawCall, DrawItem, DrawList};
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use std::collections::HashMap;

/// What a kept entity's items were made from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Made {
    /// The largest write stamp on the entity's parent chain.
    pub chain: u64,
    /// The mesh cache's stamp.
    pub meshes: u64,
    /// The texture cache's stamp.
    pub textures: u64,
}

impl Made {
    /// What `id` would be made from this frame: `None` for an entity the
    /// world doesn't hold.
    pub fn of(world: &FlintWorld, id: EntityId, meshes: u64, textures: u64) -> Option<Self> {
        Some(Self {
            chain: chain_stamp(world, id)?,
            meshes,
            textures,
        })
    }
}

/// The largest write stamp of `id` and its ancestors (#1221). Stamps are
/// new to the process at every write, so a write anywhere on the chain
/// makes it larger; a reparent moves the child's own stamp. A drawn offset
/// on the chain (#1683: a body drawn between physics' steps) counts too:
/// each is set with a stamp of its own, every frame the body moves, so an
/// entity riding a moving body is never kept where it was drawn before.
pub(super) fn chain_stamp(world: &FlintWorld, id: EntityId) -> Option<u64> {
    let drawn = world.has_drawn_offsets();
    let drawn_at = |at: EntityId| {
        if drawn {
            world.drawn_offset(at).map_or(0, |(_, stamp)| stamp)
        } else {
            0
        }
    };
    let mut stamp = world.write_stamp(id)?.max(drawn_at(id));
    let mut at = id;
    // Depth-capped as every walk up a chain is: `set_parent` refuses a
    // cycle (#680), but a cap costs nothing
    for _ in 0..256 {
        let Some(parent) = world.get_parent(at) else {
            break;
        };
        stamp = stamp.max(world.write_stamp(parent)?).max(drawn_at(parent));
        at = parent;
    }
    Some(stamp)
}

/// One item as the full path pushed it.
pub(super) struct KeptItem {
    pub blend: Blend,
    pub casts_shadow: bool,
    /// Its bind cache entry: `(entity, sub-mesh)`.
    pub bind_key: (EntityId, u32),
    /// Its shared material's key in the bind cache.
    pub material_key: u64,
    pub draw: DrawCall,
}

/// A model entity's items, and what they were made from.
pub(super) struct KeptEntity {
    made: Made,
    /// The bind cache's stamp when they were made.
    binds: u64,
    /// The `model.asset` they were made for: the ray target's name.
    pub asset: String,
    /// The matrix they were drawn with: the ray target's place.
    pub matrix: [[f32; 4]; 4],
    items: Vec<KeptItem>,
    /// The extraction frame that last pushed them.
    seen: u64,
}

impl KeptEntity {
    /// Its items' bind cache keys and draws, in the order they're pushed.
    pub fn items(&self) -> impl Iterator<Item = ((EntityId, u32), &DrawCall)> {
        self.items.iter().map(|item| (item.bind_key, &item.draw))
    }

    /// Pin (or unpin) the bind cache entries its items hold.
    fn pin(&self, cache: &mut DrawBindCache, kept: bool) {
        for item in &self.items {
            if let Some(entry) = cache.draws.get_mut(&item.bind_key) {
                entry.kept = kept;
            }
        }
    }
}

/// Every kept entity (a `SceneRenderer` field), and what the last frame
/// did with them.
#[derive(Default)]
pub(super) struct KeptDraws {
    entities: HashMap<EntityId, KeptEntity>,
    /// Entities whose items the last extraction pushed from here, and
    /// those it read afresh (and kept): `RenderStats`' numbers.
    pub reused: u32,
    pub made: u32,
}

impl KeptDraws {
    /// Start a frame's walk.
    pub fn begin(&mut self) {
        self.reused = 0;
        self.made = 0;
    }

    /// Push `id`'s kept items again, when they were made from what `id`
    /// is made from now (its chain in `world`, the caches' stamps),
    /// touching their shared materials for `frame`. The entity's kept
    /// record, or `None`, having pushed nothing, when it must be read
    /// afresh. An entity never kept costs one map lookup. With `wires`
    /// (the wireframe views are on), only when every item's mesh has its
    /// edges there.
    #[allow(clippy::too_many_arguments)]
    pub fn reuse(
        &mut self,
        id: EntityId,
        world: &FlintWorld,
        meshes: u64,
        textures: u64,
        frame: u64,
        cache: &mut DrawBindCache,
        draws: &mut DrawList,
        wires: Option<&WireEdges>,
    ) -> Option<&KeptEntity> {
        let kept = self.entities.get_mut(&id)?;
        if kept.binds != cache.stamp || Some(kept.made) != Made::of(world, id, meshes, textures) {
            return None;
        }
        if let Some(wires) = wires {
            if !kept
                .items
                .iter()
                .all(|item| wires.has(&item.draw.index_buffer))
            {
                return None;
            }
        }
        for item in &kept.items {
            // A few materials shared by the whole forest: these stay in
            // the processor's cache
            if let Some(material) = cache.materials.get_mut(&item.material_key) {
                material.touched = frame;
            }
            draws.push(DrawItem::new(
                Some(id),
                item.blend,
                item.casts_shadow,
                Draw::Static(item.draw.clone()),
            ));
        }
        kept.seen = frame;
        self.reused += 1;
        Some(kept)
    }

    /// Keep what the full path just pushed for `id`, pinning its bind
    /// cache entries (and letting go of the record it replaces first).
    #[allow(clippy::too_many_arguments)]
    pub fn keep(
        &mut self,
        id: EntityId,
        made: Made,
        asset: &str,
        matrix: [[f32; 4]; 4],
        items: Vec<KeptItem>,
        frame: u64,
        cache: &mut DrawBindCache,
    ) {
        self.made += 1;
        let kept = KeptEntity {
            made,
            binds: cache.stamp,
            asset: asset.to_string(),
            matrix,
            items,
            seen: frame,
        };
        if let Some(old) = self.entities.insert(id, kept) {
            old.pin(cache, false);
        }
        self.entities[&id].pin(cache, true);
    }

    /// Let go of every entity this frame's walk didn't keep or reuse
    /// (despawned, hidden, no longer a model, changed into something not
    /// kept), unpinning its entries so the bind cache can drop them.
    pub fn retain_frame(&mut self, frame: u64, cache: &mut DrawBindCache) {
        if self.entities.len() > (self.reused + self.made) as usize {
            self.entities.retain(|_, kept| {
                let keep = kept.seen == frame;
                if !keep {
                    kept.pin(cache, false);
                }
                keep
            });
        }
    }

    /// Forget every kept entity: a frame read with the shortcut off.
    pub fn clear(&mut self, cache: &mut DrawBindCache) {
        for kept in self.entities.values() {
            kept.pin(cache, false);
        }
        self.entities.clear();
    }

    /// How many entities are kept.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entities.len()
    }
}
