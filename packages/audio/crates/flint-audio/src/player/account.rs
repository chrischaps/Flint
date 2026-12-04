//! The sounds scripts started that are still playing (#2080): one account
//! for the run, which the audio subsystem keeps beside the engine's keyed
//! sounds and hands the scripts once a frame (`playing_sounds`).
//!
//! A script that loses a loop's handle (a variable set to `()`, a table
//! rebuilt, a hot reload) can still find the loop here and stop it, by bus,
//! name, group or all at once. With a mixer, an entry lasts as long as the
//! engine says its key plays. In a run that is silent on purpose (a
//! playtest) nothing plays, so the account stands in for the mixer: a loop
//! lasts until it is stopped and a one-shot as long as its sound, on the
//! game clock. So a test can say that no loop is left playing.

use super::module::{PlayingSound, SoundFilter};
use flint_core::EntityId;
use std::collections::HashSet;

/// One sound in the account.
#[derive(Debug, Clone)]
struct Entry {
    /// What `playing_sounds` lists of it; `seconds` is set as it is handed
    /// over.
    sound: PlayingSound,
    /// Game time it started at.
    started: f64,
    /// Its playback rate, which a silent one-shot's end follows.
    pitch: f64,
    /// When a silent one-shot will have played out, on the game clock.
    /// `None`: a loop, or a sound the mixer reports itself.
    ends: Option<f64>,
    /// Whether its script's state held its handle the first frame after it
    /// started: `None` until asked (loops only). A loop started and let go
    /// on purpose (an ambience nothing needs to stop) is `Some(false)`, and
    /// a hot reload leaves it be.
    held: Option<bool>,
}

/// The run's account of script sounds, oldest first.
#[derive(Debug, Default)]
pub struct ScriptSounds {
    entries: Vec<Entry>,
    /// How many of the run's hot reloads it has looked at.
    reloads_seen: usize,
}

impl ScriptSounds {
    /// A sound started at `now`; `ends` for a silent one-shot. A handle
    /// already in it is replaced, as the engine replaces a key.
    pub(crate) fn add(&mut self, sound: PlayingSound, now: f64, pitch: f64, ends: Option<f64>) {
        self.remove(sound.handle);
        self.entries.push(Entry {
            sound,
            started: now,
            pitch,
            ends,
            held: None,
        });
    }

    /// Forget one sound, stopped by its handle.
    pub(crate) fn remove(&mut self, handle: u64) {
        self.entries.retain(|e| e.sound.handle != handle);
    }

    /// Forget every sound `filter` matches, and say which handles they had.
    pub(crate) fn take_matching(&mut self, filter: &SoundFilter) -> Vec<u64> {
        let mut taken = Vec::new();
        self.entries.retain(|e| {
            let hit = filter.matches(&e.sound);
            if hit {
                taken.push(e.sound.handle);
            }
            !hit
        });
        taken
    }

    /// Keep only the sounds the mixer still plays.
    pub(crate) fn keep_playing(&mut self, playing: &HashSet<u64>) {
        self.entries.retain(|e| playing.contains(&e.sound.handle));
    }

    /// Keep only the silent sounds that haven't played out by `now`.
    pub(crate) fn keep_unfinished(&mut self, now: f64) {
        self.entries.retain(|e| e.ends.is_none_or(|end| now < end));
    }

    /// A silent one-shot's new rate from `now`: what is left of it plays
    /// out at `pitch` (#1899's rule, without the glide).
    pub(crate) fn repitch(&mut self, handle: u64, pitch: f64, now: f64) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.sound.handle == handle) {
            e.ends = e
                .ends
                .map(|end| now + (end - now).max(0.0) * e.pitch / pitch);
            e.pitch = pitch;
        }
    }

    /// A transition stops every keyed loop: forget them. One-shots play on.
    pub(crate) fn forget_loops(&mut self) {
        self.entries.retain(|e| !e.sound.looping);
    }

    /// Every handle in it.
    pub(crate) fn handles(&self) -> impl Iterator<Item = u64> + '_ {
        self.entries.iter().map(|e| e.sound.handle)
    }

    /// The account as the scripts read it at `now`, into `out`.
    pub(crate) fn hand_over(&self, now: f64, out: &mut Vec<PlayingSound>) {
        out.clear();
        out.extend(self.entries.iter().map(|e| PlayingSound {
            seconds: (now - e.started).max(0.0),
            ..e.sound.clone()
        }));
    }

    /// The scripts hot-reloaded since it last looked, by `reloads_since`:
    /// each one's entity, once.
    pub(crate) fn reloaded<'s>(
        &mut self,
        reloads_since: impl FnOnce(usize) -> (&'s [EntityId], usize),
    ) -> Vec<EntityId> {
        let (reloaded, seen) = reloads_since(self.reloads_seen);
        self.reloads_seen = seen;
        let mut owners: Vec<EntityId> = Vec::new();
        for id in reloaded {
            if !owners.contains(id) {
                owners.push(*id);
            }
        }
        owners
    }

    /// Ask whether each loop's script holds its handle, and forget the
    /// loops a hot reload let go of, saying which (#2080). `holds(owner,
    /// handle)` is the script's state now; `reloaded` the scripts reloaded
    /// since the last frame. A loop whose script held it and holds it no
    /// longer is let go, and so is a loop new since the last frame that a
    /// reloaded script doesn't hold: its new top level made it under a
    /// name the script already had, which keeps the old value. A loop never
    /// held is left playing.
    pub(crate) fn let_go_on_reload(
        &mut self,
        reloaded: &[EntityId],
        holds: impl Fn(EntityId, u64) -> bool,
    ) -> Vec<PlayingSound> {
        let mut let_go = Vec::new();
        self.entries.retain_mut(|e| {
            if !e.sound.looping {
                return true;
            }
            let reload = reloaded.contains(&e.sound.owner);
            if !reload && e.held.is_some() {
                return true;
            }
            let now = holds(e.sound.owner, e.sound.handle);
            if reload && !now && e.held != Some(false) {
                let_go.push(e.sound.clone());
                return false;
            }
            if e.held.is_none() || reload && now {
                e.held = Some(now);
            }
            true
        });
        let_go
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(handle: u64, name: &str, looping: bool, group: Option<&str>) -> PlayingSound {
        PlayingSound {
            handle,
            name: name.into(),
            bus: if looping { "ambience" } else { "sfx" }.into(),
            group: group.map(str::to_string),
            looping,
            placed: false,
            seconds: 0.0,
            owner: EntityId(7),
        }
    }

    /// #2080: after a reload, a loop the script held and holds no longer
    /// goes, as does one its new top level made and dropped; one it never
    /// held, and one it still holds, play on.
    #[test]
    fn a_reload_lets_go_of_the_loops_its_script_no_longer_holds() {
        let mut a = ScriptSounds::default();
        let (director, other) = (EntityId(7), EntityId(8));
        a.add(sound(1, "rain", true, None), 0.0, 1.0, None); // held, kept
        a.add(sound(2, "wind", true, None), 0.0, 1.0, None); // held, dropped
        a.add(sound(3, "hum", true, None), 0.0, 1.0, None); // never held
        let mut theirs = sound(4, "bell", true, None);
        theirs.owner = other;
        a.add(theirs, 0.0, 1.0, None);
        a.add(sound(5, "tick", false, None), 0.0, 1.0, None); // a one-shot
        let before = |_: EntityId, h: u64| h == 1 || h == 2 || h == 4;
        assert_eq!(a.let_go_on_reload(&[], before), [], "no reload: asked");
        // Reloaded: wind dropped; its new top level started rain again (6),
        // which the kept rain's name doesn't hold
        a.add(sound(6, "rain", true, None), 0.1, 1.0, None);
        let after = |_: EntityId, h: u64| h == 1 || h == 4;
        let let_go: Vec<u64> = a
            .let_go_on_reload(&[director], after)
            .iter()
            .map(|s| s.handle)
            .collect();
        assert_eq!(let_go, [2, 6]);
        assert_eq!(a.handles().collect::<Vec<_>>(), [1, 3, 4, 5]);
        // The other script's loop wasn't asked about: it wasn't reloaded
        let nothing = |_: EntityId, _: u64| false;
        let let_go: Vec<u64> = a
            .let_go_on_reload(&[director], nothing)
            .iter()
            .map(|s| s.handle)
            .collect();
        assert_eq!(let_go, [1], "held at the last reload, let go at this one");
    }

    #[test]
    fn a_filter_takes_what_it_names_and_leaves_the_rest() {
        let mut a = ScriptSounds::default();
        a.add(sound(1, "rain", true, Some("dock")), 0.0, 1.0, None);
        a.add(
            sound(2, "audio/wind.ogg", true, Some("dock")),
            0.0,
            1.0,
            None,
        );
        a.add(sound(3, "click", false, None), 0.0, 1.0, Some(0.2));
        a.add(sound(4, "audio/rain.ogg", true, None), 0.0, 1.0, None);

        let snow = SoundFilter {
            name: Some("snow".into()),
            ..SoundFilter::default()
        };
        assert_eq!(a.take_matching(&snow), Vec::<u64>::new());
        let rain = SoundFilter {
            name: Some("rain".into()),
            group: Some("dock".into()),
            ..SoundFilter::default()
        };
        assert_eq!(a.take_matching(&rain), [1], "every key must match");
        let loops = SoundFilter {
            looping: Some(true),
            ..SoundFilter::default()
        };
        assert_eq!(a.take_matching(&loops), [2, 4]);
        assert_eq!(a.handles().collect::<Vec<_>>(), [3]);
    }

    /// A silent one-shot plays out by its length at its pitch; a loop
    /// stays until it is stopped.
    #[test]
    fn a_silent_one_shot_ends_by_its_length_and_a_loop_never_does() {
        let mut a = ScriptSounds::default();
        a.add(sound(1, "rain", true, None), 0.0, 1.0, None);
        a.add(sound(2, "bell", false, None), 0.0, 1.0, Some(2.0));
        a.repitch(2, 2.0, 1.0);
        a.keep_unfinished(1.49);
        assert_eq!(a.handles().collect::<Vec<_>>(), [1, 2]);
        a.keep_unfinished(1.5);
        assert_eq!(
            a.handles().collect::<Vec<_>>(),
            [1],
            "half its second left, twice as fast"
        );
        let mut out = Vec::new();
        a.hand_over(300.0, &mut out);
        assert_eq!(out[0].seconds, 300.0);
        a.forget_loops();
        assert_eq!(a.handles().count(), 0);
    }
}
