//! The flipbook clip kind (ADR 0139 section 6, #1620): sprite-sheet clips
//! played on animation's clock, writing `sprite.source_rect`.
//!
//! - **The core owns the rules.** Each sprite's playback is the core's one
//!   [`ClipPlaybackState`] for the entity, which follows its `animator` as
//!   every kind's does (`Animator::start`, `Animator::apply_to`,
//!   `animator::publish`, #1671): a new clip cuts to its start, `playing` is
//!   live (a pause resumes where it stopped), a finished one-shot replays,
//!   and `speed`, `loop` and `autoplay` are the animator's.
//! - **The flipbook owns its frames.** A clip's period is its frames, and for
//!   ping-pong every frame forward then frames `n-2` down to `1` back (the
//!   ends aren't shown twice): a fold of the clip, so the core learns
//!   nothing of flipbooks. The kind steps through the period by each frame's
//!   `duration_ms`, in `f32` milliseconds as `sprite_sync`'s `advance_frame`
//!   did, so every frame lands on the step it landed on before (an `f64`
//!   second at a boundary lands a step apart either way, ADR 0139's risk),
//!   and keeps the state's `time` at the same place in seconds.
//! - **Looping is the clip's and the animator's together**: `loop_mode =
//!   "once"` plays once, and `animator.loop = false` makes any flipbook play
//!   once.
//! - **A crossfade is a cut**: frames are discrete, so a `blend_target` (and
//!   a sequence's `blend` step) switches clip when the crossfade would start.
//! - **It writes only on change**: `sprite.source_rect` when the frame shown
//!   changes, so a still sprite causes no change-detection churn.
//! - **A clip draws from its own sheet** (#1657): one that names a
//!   `texture` puts it on `sprite.texture` when it starts (the sprite's
//!   first clip, or a switch), unless the sprite has it already, so its
//!   rectangles are cut from the image they were measured on. One that
//!   names none leaves the sprite's own, and a script's swap of it (a
//!   palette) holds until a clip with a sheet starts. The sheets are the
//!   kind's [`textures`](ClipKind::textures), which the animation package
//!   loads with the scene's.
//! - **A frame's `event` is said when the frame is shown while playing**
//!   (#1656): each time the period reaches it (twice a period for a
//!   ping-pong's middle frame), once however long it shows, and for a sprite
//!   that starts paused, when it starts playing. A step that passes several
//!   frames says each one's.

use crate::clip::{LoopMode, SpriteAnimClip};
use flint_animation::animator;
use flint_animation::{ClipKind, ClipNews, ClipPlaybackState, Playing};
use flint_core::components as comp;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use std::collections::{BTreeSet, HashMap};

/// The kind's name.
pub const KIND: &str = "flipbook";

/// A clip as the kind plays it: its frames' order through one period.
#[derive(Debug, Clone)]
struct Book {
    clip: SpriteAnimClip,
    /// The frames in the order a period shows them (ping-pong folded)
    order: Vec<usize>,
    /// Where each step of `order` starts, in ms, and the period's length last
    starts: Vec<u32>,
}

impl Book {
    fn of(clip: SpriteAnimClip) -> Self {
        let n = clip.frames.len();
        let mut order: Vec<usize> = (0..n).collect();
        if clip.loop_mode == LoopMode::PingPong && n > 2 {
            order.extend((1..n - 1).rev());
        }
        let mut starts = Vec::with_capacity(order.len() + 1);
        let mut at = 0;
        for &frame in &order {
            starts.push(at);
            at += clip.frames[frame].duration_ms;
        }
        starts.push(at);
        Self {
            clip,
            order,
            starts,
        }
    }

    /// One period, in seconds: the clock's clip length.
    fn period(&self) -> f64 {
        *self.starts.last().unwrap_or(&0) as f64 / 1000.0
    }

    fn loops(&self) -> bool {
        self.clip.loop_mode != LoopMode::Once
    }

    fn duration_ms(&self, step: usize) -> f32 {
        self.clip.frames[self.order[step]].duration_ms as f32
    }

    /// The event the frame at `step` says when shown, if any.
    fn event(&self, step: usize) -> Option<&str> {
        self.clip.frames[self.order[step]].event.as_deref()
    }

    /// The step a time into the period falls in, and the ms into it.
    fn step_at(&self, time: f64) -> (usize, f32) {
        let ms = time * 1000.0;
        let step = (0..self.order.len())
            .rev()
            .find(|&s| self.starts[s] as f64 <= ms)
            .unwrap_or(0);
        (step, (ms - self.starts[step] as f64) as f32)
    }

    /// The step's place on the clock, in seconds.
    fn time_of(&self, step: usize, elapsed_ms: f32) -> f64 {
        (self.starts[step] as f64 + elapsed_ms as f64) / 1000.0
    }

    /// The sheet's rectangle of the frame at `step`.
    fn rect(&self, step: usize) -> toml::Value {
        let frame = &self.clip.frames[self.order[step]];
        let floats = [
            (frame.col * self.clip.frame_width) as f64,
            (frame.row * self.clip.frame_height) as f64,
            self.clip.frame_width as f64,
            self.clip.frame_height as f64,
        ];
        toml::Value::Array(floats.into_iter().map(toml::Value::Float).collect())
    }
}

/// Where in its clip's frames a sprite is, beside its playback.
#[derive(Debug, Clone)]
struct Cursor {
    /// The step of the period shown and the ms into it, as `advance_frame`
    /// stepped them
    step: usize,
    elapsed_ms: f32,
    /// The playback's time as the kind last set it: another time is the
    /// rules' (a new clip, a replay), which the frames follow
    time_set: f64,
    /// The clip and step whose rectangle the sprite shows
    shown: Option<(String, usize)>,
    /// A crossfade was cut this frame: the animator's `blend_target` is
    /// retired, or it would ask again
    cut: bool,
    /// The step's event has been said (or the step has none to say): it is
    /// said once, the first frame the step is shown while playing
    heard: bool,
}

impl Cursor {
    /// At `time` into `book`, nothing shown or said yet.
    fn at(book: &Book, time: f64) -> Self {
        let (step, elapsed_ms) = book.step_at(time);
        Self {
            step,
            elapsed_ms,
            time_set: time,
            shown: None,
            cut: false,
            heard: false,
        }
    }

    /// Say the event of the step it stands on, unless it was said already.
    fn hear(&mut self, entity: EntityId, book: &Book, news: &mut ClipNews) {
        if !std::mem::replace(&mut self.heard, true) {
            if let Some(event) = book.event(self.step) {
                news.passed(entity, &book.clip.name, event);
            }
        }
    }
}

/// The flipbook clip kind: every `.sprite.toml` clip the scene can see, and
/// each sprite playing one.
#[derive(Default)]
pub struct FlipbookKind {
    books: HashMap<String, Book>,
    cursors: HashMap<EntityId, Cursor>,
}

impl FlipbookKind {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a clip; one of the same name replaces it.
    pub fn add_clip(&mut self, clip: SpriteAnimClip) {
        self.books.insert(clip.name.clone(), Book::of(clip));
    }
}

impl ClipKind for FlipbookKind {
    fn name(&self) -> &'static str {
        KIND
    }

    /// Last: after the rig's skeletal and node clips, as before the split.
    fn slot(&self) -> u32 {
        flint_animation::SLOT_FLIPBOOK
    }

    fn clip_count(&self) -> usize {
        self.books.len()
    }

    fn has_clip(&self, clip: &str) -> bool {
        self.books.contains_key(clip)
    }

    /// The sheets the clips name, each once.
    fn textures(&self) -> Vec<String> {
        let sheets: BTreeSet<&str> = self
            .books
            .values()
            .filter_map(|b| b.clip.texture.as_deref())
            .collect();
        sheets.into_iter().map(str::to_string).collect()
    }

    /// On a sprite, with an animator (or, for one release, the retired
    /// `sprite_animator`, which the core reads as one).
    fn duration_of(&self, world: &FlintWorld, entity: EntityId, clip: &str) -> Option<f64> {
        let book = self.books.get(clip)?;
        world
            .get_components(entity)?
            .has(comp::SPRITE)
            .then(|| book.period())
    }

    fn loops(&self, clip: &str) -> bool {
        self.books.get(clip).is_none_or(Book::loops)
    }

    /// A crossfade is a cut: the target plays from its start.
    fn follow(
        &mut self,
        _world: &FlintWorld,
        entity: EntityId,
        state: &mut ClipPlaybackState,
        _started: bool,
    ) {
        let target = self.books.get(&state.blend_target).map(|b| b.period());
        if let Some(period) = target {
            let clip = std::mem::take(&mut state.blend_target);
            state.cut_to(&clip, period);
        }
        let Some(book) = self.books.get(&state.clip_name) else {
            return;
        };
        let cursor = self
            .cursors
            .entry(entity)
            .or_insert_with(|| Cursor::at(book, state.time));
        cursor.cut |= target.is_some();
    }

    fn advance(
        &mut self,
        world: &mut FlintWorld,
        mut playing: Playing<'_>,
        dt: f64,
        news: &mut ClipNews,
    ) {
        let dt_ms = (dt * 1000.0) as f32;
        for (entity, state) in playing.iter_mut() {
            let (Some(book), Some(p)) = (
                self.books.get(&state.clip_name),
                self.cursors.get_mut(&entity),
            ) else {
                continue;
            };
            if book.order.is_empty() {
                continue;
            }
            // The rules moved the clock (a new clip, a replay): the frames
            // follow it
            let clip_moved = p.shown.as_ref().is_some_and(|(c, _)| *c != state.clip_name);
            if state.time != p.time_set || clip_moved {
                (p.step, p.elapsed_ms) = book.step_at(state.time);
                p.heard = false;
            }
            if state.playing {
                // The frame it stands on, first shown playing now
                p.hear(entity, book, news);
                let end = book.order.len() - 1;
                p.elapsed_ms += dt_ms * state.speed as f32;
                // Forward, as `advance_frame` stepped
                while state.playing && p.elapsed_ms >= book.duration_ms(p.step) {
                    if p.step == end && !state.looping {
                        p.elapsed_ms = book.duration_ms(p.step);
                        state.finish_at(book.period());
                        news.ended(entity, &state.clip_name);
                        break;
                    }
                    p.elapsed_ms -= book.duration_ms(p.step);
                    p.step = if p.step == end { 0 } else { p.step + 1 };
                    p.heard = false;
                    p.hear(entity, book, news);
                }
                // Backward, for a negative speed
                while state.playing && p.elapsed_ms < 0.0 {
                    if p.step == 0 && !state.looping {
                        p.elapsed_ms = 0.0;
                        state.finish_at(0.0);
                        news.ended(entity, &state.clip_name);
                        break;
                    }
                    p.step = if p.step == 0 { end } else { p.step - 1 };
                    p.elapsed_ms += book.duration_ms(p.step);
                    p.heard = false;
                    p.hear(entity, book, news);
                }
                if state.playing {
                    state.time = book.time_of(p.step, p.elapsed_ms);
                }
            }
            p.time_set = state.time;

            let shown = (state.clip_name.clone(), p.step);
            let changed = p.shown.as_ref() != Some(&shown);
            if !changed && !p.cut {
                continue;
            }
            let Some(mut comps) = world.get_components_mut(entity) else {
                continue;
            };
            if changed {
                // A clip that starts puts its sheet on the sprite (#1657)
                let started = p.shown.as_ref().is_none_or(|(c, _)| *c != shown.0);
                if let Some(sheet) = book.clip.texture.as_deref().filter(|_| started) {
                    let worn = comps
                        .get_field(comp::SPRITE, "texture")
                        .and_then(|t| t.as_str());
                    if worn != Some(sheet) {
                        comps.set_field(comp::SPRITE, "texture", toml::Value::from(sheet));
                    }
                }
                comps.set_field(comp::SPRITE, "source_rect", book.rect(p.step));
                p.shown = Some(shown);
            }
            if std::mem::take(&mut p.cut) {
                animator::write(&mut comps).no_blend();
            }
        }
    }

    fn forget(&mut self, entity: EntityId) {
        self.cursors.remove(&entity);
    }

    fn clear(&mut self) {
        self.cursors.clear();
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests;
