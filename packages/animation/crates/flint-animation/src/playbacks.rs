//! Every animator entity's one clock state (ADR 0139 section 5, #1671), and
//! the `animator` rules run on it.
//!
//! An entity plays one clip at a time, so it has one [`ClipPlaybackState`],
//! held here with the kind that plays it. The kind is decided by what the
//! entity is: the first registered kind, in slot order, whose
//! [`ClipKind::duration_of`] knows the animator's clip *on this entity* (a
//! skeleton, a cutout's bones, a node map, a sprite), and the core's property
//! clips when none does, since they play on any entity. A clip two of them
//! know on one entity is reported once, naming the one that plays it.
//!
//! The rules ([`Animator::start`], [`Animator::apply_to`]) run at the
//! entity's kind's place in the frame: before the sequences for a property
//! clip, after them for the rest ([`When`]), so a sequence's write lands this
//! frame on a skinned character and next frame on a property clip, as it
//! always did. A kind samples, writes and reports: [`ClipKind::advance`] over
//! its own entities' states ([`Playing`]), after which the animator is told
//! what the runtime changed ([`animator::publish`]).

use crate::animator::{self, Animator};
use crate::kind::ClipKind;
use crate::playback_state::ClipPlaybackState;
use crate::property_kind::{PropertyKind, PROPERTY};
use flint_core::components as comp;
use flint_core::diagnostic::{codes, Diagnostic};
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use std::collections::BTreeMap;

/// One entity's playback: the state, and the kind that plays it.
#[derive(Debug, Clone)]
struct Playback {
    kind: &'static str,
    state: ClipPlaybackState,
}

/// Every animator entity's playback, in entity order.
#[derive(Debug, Default)]
pub(crate) struct Playbacks {
    by_entity: BTreeMap<EntityId, Playback>,
}

/// Where in the frame the rules run on an entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum When {
    /// Before the sequences: the entities whose clip is a property clip
    Property,
    /// After them: the rest
    Kinds,
}

/// The kinds a system plays with: the core's property clips and the
/// registered ones, in slot order.
pub(crate) struct Kinds<'a> {
    pub property: &'a mut PropertyKind,
    pub registered: &'a mut [Box<dyn ClipKind>],
}

impl Kinds<'_> {
    /// The kinds that know `clip` on `entity`, in the order they are asked:
    /// the registered ones by slot, then property clips.
    fn knowing<'k>(
        &'k self,
        world: &'k FlintWorld,
        entity: EntityId,
        clip: &'k str,
    ) -> impl Iterator<Item = &'static str> + 'k {
        let property: &dyn ClipKind = self.property;
        self.registered
            .iter()
            .map(|k| k.as_ref())
            .chain(std::iter::once(property))
            .filter(move |k| k.duration_of(world, entity, clip).is_some())
            .map(|k| k.name())
    }

    fn named(&mut self, name: &str) -> Option<&mut dyn ClipKind> {
        if name == PROPERTY {
            return Some(self.property);
        }
        match self.registered.iter_mut().find(|k| k.name() == name) {
            Some(kind) => Some(kind.as_mut()),
            None => None,
        }
    }

    fn forget(&mut self, entity: EntityId) {
        for kind in self.registered.iter_mut() {
            kind.forget(entity);
        }
    }
}

impl Playbacks {
    /// Forget every playback.
    pub fn clear(&mut self) {
        self.by_entity.clear();
    }

    /// An entity's playback, whichever kind plays it.
    pub fn state(&self, entity: EntityId) -> Option<&ClipPlaybackState> {
        self.by_entity.get(&entity).map(|p| &p.state)
    }

    /// [`Self::state`], to change it.
    pub fn state_mut(&mut self, entity: EntityId) -> Option<&mut ClipPlaybackState> {
        self.by_entity.get_mut(&entity).map(|p| &mut p.state)
    }

    /// The kind playing an entity's clip.
    pub fn kind(&self, entity: EntityId) -> Option<&'static str> {
        self.by_entity.get(&entity).map(|p| p.kind)
    }

    /// How many entities `kind` plays.
    pub fn count(&self, kind: &str) -> usize {
        self.by_entity.values().filter(|p| p.kind == kind).count()
    }

    /// Forget one entity's playback: the next follow starts it again.
    pub fn forget(&mut self, entity: EntityId) {
        self.by_entity.remove(&entity);
    }

    /// Run the rules on the entities `when` is the place of, and let go of
    /// the playbacks of entities that are gone.
    pub fn follow(&mut self, world: &FlintWorld, kinds: &mut Kinds, when: When) {
        self.by_entity.retain(|&entity, _| {
            let here = world.contains(entity);
            if !here {
                kinds.forget(entity);
            }
            here
        });
        for kind in kinds.registered.iter_mut() {
            kind.meet(world);
        }
        let animated = world.entities_with_component(comp::ANIMATOR);
        for &entity in animated {
            self.follow_one(world, kinds, when, entity);
        }
        // For one release, the retired `sprite_animator` read as an animator
        for &entity in world.entities_with_component(comp::SPRITE_ANIMATOR) {
            if !animated.contains(&entity) {
                self.follow_one(world, kinds, when, entity);
            }
        }
    }

    fn follow_one(&mut self, world: &FlintWorld, kinds: &mut Kinds, when: When, entity: EntityId) {
        let mut animator = Animator::of(world, entity);
        let playing = self.by_entity.get(&entity);
        // While the runtime's change isn't published the animator's `clip`
        // is stale, not a request (as `apply_to` reads it)
        let asked = match playing {
            Some(p) if p.state.is_unpublished() => Some(p.kind),
            _ if animator.clip.is_empty() => None,
            _ => kinds.knowing(world, entity, animator.clip).next(),
        };
        let held = playing.map(|p| p.kind);
        let Some(target) = plays(when, held, asked) else {
            return;
        };
        let before = playing.map(|p| p.state.clip_name.clone());
        let started = held != Some(target);
        if let Some(old) = held.filter(|_| started).and_then(|k| kinds.named(k)) {
            old.forget(entity);
        }
        let Some(kind) = kinds.named(target) else {
            return;
        };

        // The animator as this kind plays it: `loop` is its and the clip's
        // together
        let clip = match &before {
            Some(current) if kind.duration_of(world, entity, animator.clip).is_none() => {
                current.as_str()
            }
            _ => animator.clip,
        };
        animator.looping = animator.looping && kind.loops(clip);

        let duration_of = |clip: &str| kind.duration_of(world, entity, clip);
        let state = match self.by_entity.entry(entity) {
            std::collections::btree_map::Entry::Vacant(free) => {
                let Some(state) = animator.start(duration_of) else {
                    return;
                };
                let kind = target;
                &mut free.insert(Playback { kind, state }).state
            }
            std::collections::btree_map::Entry::Occupied(p) => {
                let p = p.into_mut();
                if started {
                    // Another kind's clip: it starts, a new one to this kind
                    // even by the same name
                    p.kind = target;
                    p.state.clip_name.clear();
                    p.state.layers.clear();
                }
                animator.apply_to(&mut p.state, duration_of);
                &mut p.state
            }
        };
        kind.follow(world, entity, state, started);
        if !kind.composes() {
            animator::report_layers(world, entity, target, &state.clip_name);
        }
        if started || before.as_ref() != Some(&state.clip_name) {
            report_shared(world, kinds, entity, &state.clip_name, target);
        }
    }

    /// One kind's step, and the animators of its entities told what the
    /// runtime changed.
    pub fn advance(
        &mut self,
        kind: &mut dyn ClipKind,
        world: &mut FlintWorld,
        dt: f64,
        news: &mut crate::kind::ClipNews,
    ) {
        let name = kind.name();
        let playing = Playing {
            by_entity: &mut self.by_entity,
            kind: name,
        };
        kind.advance(world, playing, dt, news);
        for (&entity, p) in &mut self.by_entity {
            if p.kind != name || !p.state.is_unpublished() {
                continue;
            }
            if let Some(mut comps) = world.get_components_mut(entity) {
                animator::publish(&mut p.state, &mut comps);
            }
        }
    }
}

/// The kind whose rules run on an entity now, if this is the place for them:
/// the kind its clip asks for, else the one that held it.
fn plays(
    when: When,
    held: Option<&'static str>,
    asked: Option<&'static str>,
) -> Option<&'static str> {
    match when {
        // A property playback asked for another kind's clip leaves here,
        // before its old clip is stepped
        When::Property => {
            let here = held == Some(PROPERTY) || asked == Some(PROPERTY);
            asked.or(held).filter(|_| here)
        }
        // A sequence that asked for a property clip just now: it starts at
        // the property clips' place next frame, and what plays plays on
        When::Kinds => asked
            .filter(|&k| k != PROPERTY)
            .or(held.filter(|&k| k != PROPERTY)),
    }
}

/// Say once that `clip` is known to another kind on the entity `by` plays it
/// on.
fn report_shared(
    world: &FlintWorld,
    kinds: &Kinds,
    entity: EntityId,
    clip: &str,
    by: &'static str,
) {
    let others: Vec<&str> = kinds
        .knowing(world, entity, clip)
        .filter(|&k| k != by)
        .collect();
    if others.is_empty() {
        return;
    }
    let name = world.get_name(entity).unwrap_or("?");
    // Once a clip, not once a field: another clip of the entity may be
    // shared too
    let key = format!("clip={clip}");
    world.read_reports().once(name, comp::ANIMATOR, &key, || {
        let others = others.join(" clip and a ");
        let what = format!(
            "\"{clip}\" is a {by} clip and a {others} clip on this entity; the {by} clip plays"
        );
        animator::about_clip(Diagnostic::warning(codes::SHARED_CLIP, what))
            .entity(name)
            .hint("an entity plays one clip at a time: rename one of them")
    });
}

/// The playbacks one kind steps ([`ClipKind::advance`]), in entity order.
pub struct Playing<'a> {
    by_entity: &'a mut BTreeMap<EntityId, Playback>,
    kind: &'static str,
}

impl Playing<'_> {
    /// Each entity the kind plays, with its state.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (EntityId, &mut ClipPlaybackState)> {
        let kind = self.kind;
        self.by_entity
            .iter_mut()
            .filter(move |(_, p)| p.kind == kind)
            .map(|(&entity, p)| (entity, &mut p.state))
    }

    /// How many it plays.
    pub fn count(&self) -> usize {
        self.by_entity
            .values()
            .filter(|p| p.kind == self.kind)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_run_at_the_place_of_the_kind_that_plays() {
        let (p, k) = (Some(PROPERTY), Some("flipbook"));
        use When::{Kinds, Property};
        // First sight: each at its own place
        assert_eq!((plays(Property, None, p), plays(Kinds, None, p)), (p, None));
        assert_eq!((plays(Property, None, k), plays(Kinds, None, k)), (None, k));
        // Playing on: an unknown clip leaves the kind that holds it
        assert_eq!((plays(Property, p, p), plays(Kinds, p, p)), (p, None));
        assert_eq!((plays(Property, k, k), plays(Kinds, k, k)), (None, k));
        assert_eq!((plays(Property, p, None), plays(Kinds, p, None)), (p, None));
        assert_eq!((plays(Property, k, None), plays(Kinds, k, None)), (None, k));
        // A script's switch, seen before the old clip is stepped; a
        // sequence's, seen after the sequences
        assert_eq!(plays(Property, p, k), k);
        assert_eq!(plays(Property, k, p), p);
        assert_eq!(plays(Kinds, p, k), k);
        assert_eq!(plays(Kinds, k, p), k, "from the next frame");
        // Nothing to play
        assert_eq!(plays(Property, None, None), None);
        assert_eq!(plays(Kinds, None, None), None);
    }
}
