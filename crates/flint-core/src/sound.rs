//! The sound's plain data, for a host that reads it without naming the
//! audio package (#1619): what the mixer is doing, for the perf readout,
//! and what became of the sounds a run asked for (#2076).
//! The audio package's `flint_audio::MixCounts` is this type.

use std::collections::BTreeMap;

/// What the mixer is doing, for the perf readout (#138): the sounds and
/// spatial tracks kira holds, and how many of each are paused because
/// nobody can hear them. A paused track skips its sounds and its
/// spatialisation; a paused sound skips its resampling.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MixCounts {
    /// Sounds on the buses and on spatial tracks.
    pub voices: usize,
    /// Of those, paused ones, and ones on a paused track.
    pub paused_voices: usize,
    /// Spatial tracks: `audio_source`s' and placed one-shots'.
    pub tracks: usize,
    /// Of those, paused ones.
    pub paused_tracks: usize,
    /// Placed one-shots never started because the listener was past their
    /// `max` distance.
    pub skipped_oneshots: u64,
    /// One-shots stopped early to make room under their sound's cap
    /// (flint-audio's `MAX_ONESHOTS_PER_SOUND`, a call's `max_same` or the
    /// project's `[audio] oneshots_per_sound`, #2073).
    pub stolen_oneshots: u64,
}

impl MixCounts {
    /// Voices the mixer runs.
    pub fn live_voices(&self) -> usize {
        self.voices.saturating_sub(self.paused_voices)
    }

    /// Spatial tracks the mixer runs.
    pub fn live_tracks(&self) -> usize {
        self.tracks.saturating_sub(self.paused_tracks)
    }
}

/// What became of the sounds a run asked for (#2076): the audio package's
/// account, which the exit report prints as `[sound]` lines and
/// `--perf-report` and `flint playtest`'s report write as `sound`. A run
/// with no mixer (a playtest, a machine with no device) starts nothing, and
/// its account still names what was asked.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct SoundReport {
    /// Sounds the mixer was given: scripts', `audio_source`s', triggers' and
    /// a game's Rust's.
    pub started: u64,
    /// The most sounds playing at once, paused ones left out.
    pub peak_voices: usize,
    /// Placed one-shots not started: the listener was past their `max`
    /// distance.
    pub refused: u64,
    /// One-shots stopped early by the cap on one sound's placed one-shots.
    pub stolen: u64,
    /// Plays skipped because the sound was still being decoded.
    pub undecoded: u64,
    /// Plays asked of a run with no mixer, by its scripts and its Rust (its
    /// `audio_source`s and triggers ask nothing then).
    pub unheard: u64,
    /// Each name played that no sound has, and how often.
    pub unknown_sounds: BTreeMap<String, u64>,
    /// Each bus named that isn't one, and how often.
    pub unknown_buses: BTreeMap<String, u64>,
    /// What became of each sound, by name.
    pub sounds: BTreeMap<String, SoundCounts>,
    /// The sounds started, by the bus each played on (#2070).
    pub by_bus: BTreeMap<String, u64>,
    /// How many times each bus ducked under the bus its `duck` names
    /// (#2070).
    pub ducks: BTreeMap<String, u64>,
    /// How many sounds were sounding as of the last count (#2070): a
    /// script's, a source's, a trigger's, the music's stems left out. At a
    /// run's end, what was left playing.
    pub playing: usize,
}

/// One sound's share of a [`SoundReport`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct SoundCounts {
    pub started: u64,
    pub refused: u64,
    pub stolen: u64,
    pub undecoded: u64,
    pub unheard: u64,
}

impl SoundReport {
    /// Nothing was asked of the sound.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The exit report's `[sound]` lines; none for a run that asked for
    /// nothing.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.started + self.refused + self.stolen + self.undecoded > 0 {
            lines.push(format!(
                "[sound] {} sounds started, {} at once at most; {} past their max distance, \
                 {} stolen by the cap, {} still decoding",
                self.started, self.peak_voices, self.refused, self.stolen, self.undecoded
            ));
        }
        if self.unheard > 0 {
            lines.push(format!(
                "[sound] {} plays asked with no mixer to hear them",
                self.unheard
            ));
        }
        for (what, names) in [
            ("sounds", &self.unknown_sounds),
            ("buses", &self.unknown_buses),
        ] {
            if !names.is_empty() {
                let names: Vec<String> = names
                    .iter()
                    .map(|(name, n)| format!("\"{name}\" x{n}"))
                    .collect();
                lines.push(format!("[sound] unknown {what}: {}", names.join(", ")));
            }
        }
        // Where they played and what ducked (#2070)
        if !self.by_bus.is_empty() {
            let mut line = format!("[sound] by bus: {}", counted(&self.by_bus));
            if !self.ducks.is_empty() {
                line += &format!("; ducked: {}", counted(&self.ducks));
            }
            lines.push(line);
        }
        lines
    }
}

/// `music 1, sfx 8`.
fn counted(counts: &BTreeMap<String, u64>) -> String {
    let parts: Vec<String> = counts
        .iter()
        .map(|(name, n)| format!("{name} {n}"))
        .collect();
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_that_asked_for_nothing_says_nothing() {
        assert!(SoundReport::default().is_empty());
        assert!(SoundReport::default().lines().is_empty());
    }

    #[test]
    fn the_lines_name_what_no_sound_or_bus_has() {
        let mut report = SoundReport {
            started: 3,
            peak_voices: 2,
            refused: 1,
            ..Default::default()
        };
        report.unknown_sounds.insert("bel".into(), 4);
        report.unknown_buses.insert("muzic".into(), 1);
        let lines = report.lines();
        assert_eq!(
            lines[0],
            "[sound] 3 sounds started, 2 at once at most; 1 past their max distance, \
             0 stolen by the cap, 0 still decoding"
        );
        assert_eq!(lines[1], "[sound] unknown sounds: \"bel\" x4");
        assert_eq!(lines[2], "[sound] unknown buses: \"muzic\" x1");
    }

    #[test]
    fn the_buses_and_their_ducks_come_last() {
        let mut report = SoundReport {
            started: 9,
            ..Default::default()
        };
        report.by_bus.insert("sfx".into(), 8);
        report.by_bus.insert("music".into(), 1);
        report.ducks.insert("music".into(), 2);
        assert_eq!(
            report.lines().last().unwrap(),
            "[sound] by bus: music 1, sfx 8; ducked: music 2"
        );
    }
}
