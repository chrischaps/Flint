//! Animation clip registry and per-entity playback state

use crate::clip::{AnimationClip, AnimationEvent, PropertyValue};
use crate::playback_state::{Advanced, ClipPlaybackState};
use std::collections::HashMap;

/// Clip registry — holds all loaded animation clips by name.
#[derive(Default)]
pub struct AnimationPlayer {
    clips: HashMap<String, AnimationClip>,
}

impl AnimationPlayer {
    pub fn new() -> Self {
        Self {
            clips: HashMap::new(),
        }
    }

    /// Register a clip. Overwrites any existing clip with the same name.
    pub fn add_clip(&mut self, clip: AnimationClip) {
        self.clips.insert(clip.name.clone(), clip);
    }

    /// Look up a clip by name.
    pub fn get_clip(&self, name: &str) -> Option<&AnimationClip> {
        self.clips.get(name)
    }

    /// Check if a clip is registered.
    pub fn has_clip(&self, name: &str) -> bool {
        self.clips.contains_key(name)
    }

    /// Number of registered clips.
    pub fn clip_count(&self) -> usize {
        self.clips.len()
    }
}

/// Result of advancing a playback: sampled values per track + fired events.
pub struct AdvanceResult {
    /// One sampled value per track in the clip, in its field's type
    pub samples: Vec<PropertyValue>,
    /// Events that fired during this advance
    pub events: Vec<AnimationEvent>,
    /// A one-shot reached the end it plays toward on this advance
    pub finished: bool,
}

/// Advance a playback state by `dt` seconds, returning sampled values and
/// the events the step passed ([`passed`]: each once a pass, in either
/// direction of play, the one at a looping clip's seam too).
///
/// Returns `None` if the clip isn't found or playback is stopped.
pub fn advance(
    state: &mut ClipPlaybackState,
    clip: &AnimationClip,
    dt: f64,
) -> Option<AdvanceResult> {
    let from = state.time;
    let advanced = state.advance_time(clip.duration, dt);
    if advanced == Advanced::Held {
        // Still sample at current time so static poses work
        let samples: Vec<PropertyValue> =
            clip.tracks.iter().map(|t| t.sample(state.time)).collect();
        return Some(AdvanceResult {
            samples,
            events: vec![],
            finished: false,
        });
    }

    // Sample all tracks
    let samples: Vec<PropertyValue> = clip.tracks.iter().map(|t| t.sample(state.time)).collect();

    let step = Step {
        from,
        to: state.time,
        advanced,
        backward: state.speed < 0.0,
        duration: clip.duration,
    };
    let mut events: Vec<AnimationEvent> = clip
        .events
        .iter()
        .filter(|ev| passed(&step, ev.time))
        .cloned()
        .collect();
    // In the order the step met them
    events.sort_by(|a, b| step.order(a.time).total_cmp(&step.order(b.time)));

    Some(AdvanceResult {
        samples,
        events,
        finished: advanced == Advanced::Finished,
    })
}

/// The events of `events` one step of a clip's clock passed, in the order
/// the step met them: a step from `from` to `to` that `advanced` as
/// [`ClipPlaybackState::advance_time`] said, at `speed` (its sign the
/// direction of play), on a clip `duration` long. The rule a property
/// clip's events follow ([`advance`]), for a kind that keeps its own (#1625:
/// a cutout clip's footsteps).
pub fn events_passed(
    events: &[AnimationEvent],
    from: f64,
    to: f64,
    advanced: Advanced,
    speed: f64,
    duration: f64,
) -> Vec<&AnimationEvent> {
    let step = Step {
        from,
        to,
        advanced,
        backward: speed < 0.0,
        duration,
    };
    let mut passed_now: Vec<&AnimationEvent> =
        events.iter().filter(|ev| passed(&step, ev.time)).collect();
    passed_now.sort_by(|a, b| step.order(a.time).total_cmp(&step.order(b.time)));
    passed_now
}

/// One step of a playback's clock: where it was, where it is, and what
/// [`ClipPlaybackState::advance_time`] said it did.
struct Step {
    from: f64,
    to: f64,
    advanced: Advanced,
    backward: bool,
    duration: f64,
}

impl Step {
    /// How far into the step an event at `t` lies: what orders the events
    /// one step passed.
    fn order(&self, t: f64) -> f64 {
        let along = if self.backward {
            self.from - t
        } else {
            t - self.from
        };
        if along < 0.0 {
            along + self.duration
        } else {
            along
        }
    }
}

/// Whether a step passed an event at `t`. Forward, a step from `a` to `b`
/// passes `[a, b)`, so an event fires once, on the step that reaches it, and
/// one at 0 fires on the first step; a one-shot's last step passes its end
/// too (`[a, duration]`), and a looping clip's step over the seam passes
/// `[a, duration]` and `[0, b)`. Backward is the mirror: `(b, a]`, a one-shot
/// to `[0, a]`, over the seam `[0, a]` and `(b, duration]`. A step that
/// held passes nothing.
fn passed(step: &Step, t: f64) -> bool {
    let Step {
        from: a,
        to: b,
        advanced,
        backward,
        duration,
    } = *step;
    match (advanced, backward) {
        (Advanced::Held, _) => false,
        (Advanced::Moved, false) => a <= t && t < b,
        (Advanced::Moved, true) => b < t && t <= a,
        (Advanced::Finished, false) => a <= t && t <= duration,
        (Advanced::Finished, true) => 0.0 <= t && t <= a,
        (Advanced::Wrapped, false) => (a <= t && t <= duration) || (0.0 <= t && t < b),
        (Advanced::Wrapped, true) => (0.0 <= t && t <= a) || (b < t && t <= duration),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::*;
    use crate::track::{Key, Track};

    fn y(v: &PropertyValue) -> f32 {
        match v {
            PropertyValue::Vec3(v) => v[1],
            other => panic!("not a vec3: {other:?}"),
        }
    }

    fn simple_clip() -> AnimationClip {
        AnimationClip {
            name: "test_bob".into(),
            duration: 2.0,
            tracks: vec![AnimationTrack::new(
                TrackTarget::Position,
                Curve::Vec3(Track::new(
                    Interpolation::Linear,
                    vec![
                        Key::new(0.0, [0.0, 0.0, 0.0]),
                        Key::new(2.0, [0.0, 4.0, 0.0]),
                    ],
                )),
            )
            .unwrap()],
            events: vec![AnimationEvent {
                time: 1.0,
                event_name: "halfway".into(),
            }],
        }
    }

    #[test]
    fn advance_samples_at_current_time() {
        let clip = simple_clip();
        let mut state = ClipPlaybackState::new("test_bob".into(), 1.0, false, true);
        let result = advance(&mut state, &clip, 1.0).unwrap();
        // After 1.0s of a 2.0s linear track: halfway
        assert!((y(&result.samples[0]) - 2.0).abs() < 1e-4);
    }

    #[test]
    fn advance_fires_event_once() {
        let clip = simple_clip();
        let mut state = ClipPlaybackState::new("test_bob".into(), 1.0, false, true);
        let r1 = advance(&mut state, &clip, 1.5).unwrap();
        assert_eq!(r1.events.len(), 1);
        assert_eq!(r1.events[0].event_name, "halfway");
        // Advancing again should NOT re-fire the same event
        let r2 = advance(&mut state, &clip, 0.1).unwrap();
        assert_eq!(r2.events.len(), 0);
    }

    /// The names `advance` returns over `steps` steps of `dt`, step by step.
    fn heard(
        clip: &AnimationClip,
        state: &mut ClipPlaybackState,
        dt: f64,
        steps: usize,
    ) -> Vec<Vec<String>> {
        (0..steps)
            .map(|_| {
                advance(state, clip, dt)
                    .unwrap()
                    .events
                    .into_iter()
                    .map(|e| e.event_name)
                    .collect()
            })
            .collect()
    }

    fn with_events(mut clip: AnimationClip, events: &[(f64, &str)]) -> AnimationClip {
        clip.events = events
            .iter()
            .map(|&(time, name)| AnimationEvent {
                time,
                event_name: name.into(),
            })
            .collect();
        clip
    }

    #[test]
    fn a_looping_clip_passes_each_event_once_a_loop() {
        let clip = with_events(
            simple_clip(),
            &[(0.0, "start"), (1.0, "halfway"), (1.85, "late")],
        );
        let mut state = ClipPlaybackState::new("test_bob".into(), 1.0, true, true);
        // Three loops of a 2 s clip at 10 steps a second, stopping short of
        // 6.0 s, where the fourth begins (and says `start`)
        let all: Vec<String> = heard(&clip, &mut state, 0.1, 59).concat();
        let count = |n: &str| all.iter().filter(|e| *e == n).count();
        assert_eq!(
            (count("start"), count("halfway"), count("late")),
            (3, 3, 3),
            "{all:?}"
        );
        assert_eq!(&all[..3], ["start", "halfway", "late"]);
    }

    #[test]
    fn the_event_just_before_the_seam_is_passed_on_the_wrapping_step() {
        // A step from 1.9 to 2.3 wraps to 0.3: it passes 1.95, then 0.0
        let clip = with_events(simple_clip(), &[(0.0, "start"), (1.95, "late")]);
        let mut state = ClipPlaybackState::new("test_bob".into(), 1.0, true, true);
        state.time = 1.9;
        let steps = heard(&clip, &mut state, 0.4, 1);
        assert_eq!(steps, [vec!["late".to_string(), "start".to_string()]]);
    }

    #[test]
    fn a_one_shot_passes_an_event_at_its_end() {
        let clip = with_events(simple_clip(), &[(2.0, "landed")]);
        let mut state = ClipPlaybackState::new("test_bob".into(), 1.0, false, true);
        let all = heard(&clip, &mut state, 0.3, 10).concat();
        assert_eq!(all, ["landed"]);
        assert!(!state.playing);
    }

    #[test]
    fn a_one_shot_says_it_finished_on_the_step_that_ends_it_alone() {
        let clip = simple_clip();
        let mut state = ClipPlaybackState::new("test_bob".into(), 1.0, false, true);
        let finished: Vec<bool> = (0..5)
            .map(|_| advance(&mut state, &clip, 0.6).unwrap().finished)
            .collect();
        // 0.6, 1.2, 1.8, then 2.4 stops at 2.0; held after
        assert_eq!(finished, [false, false, false, true, false]);
        let mut looping = ClipPlaybackState::new("test_bob".into(), 1.0, true, true);
        assert!((0..10).all(|_| !advance(&mut looping, &clip, 0.6).unwrap().finished));
    }

    #[test]
    fn played_backwards_it_passes_the_events_in_reverse() {
        let clip = with_events(simple_clip(), &[(0.5, "a"), (1.5, "b")]);
        // Backwards from its end, where `start_time` starts a negative speed
        let mut state = ClipPlaybackState::new("test_bob".into(), -1.0, false, true);
        state.time = 2.0;
        let all = heard(&clip, &mut state, 0.25, 10).concat();
        assert_eq!(all, ["b", "a"]);
    }

    #[test]
    fn a_paused_clip_passes_nothing() {
        let clip = with_events(simple_clip(), &[(0.0, "start")]);
        let mut state = ClipPlaybackState::new("test_bob".into(), 1.0, true, false);
        assert!(heard(&clip, &mut state, 0.1, 5).concat().is_empty());
        state.playing = true;
        assert_eq!(heard(&clip, &mut state, 0.1, 1).concat(), ["start"]);
    }

    #[test]
    fn advance_stops_at_end_when_not_looping() {
        let clip = simple_clip();
        let mut state = ClipPlaybackState::new("test_bob".into(), 1.0, false, true);
        let _ = advance(&mut state, &clip, 3.0); // overshoot
        assert_eq!(state.time, 2.0);
        assert!(!state.playing);
    }

    #[test]
    fn paused_still_samples() {
        let clip = simple_clip();
        let mut state = ClipPlaybackState::new("test_bob".into(), 1.0, false, false);
        state.time = 1.0; // manually set to midpoint
        let result = advance(&mut state, &clip, 1.0).unwrap();
        // Time should NOT advance (paused)
        assert_eq!(state.time, 1.0);
        // But it should still return a sample
        assert!((y(&result.samples[0]) - 2.0).abs() < 1e-4);
    }
}
