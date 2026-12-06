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

/// A run's mix as it was made (#2067): interleaved samples at a rate, kept
/// by a mixer on the game clock (a stepped run's) from its first sample.
/// `flint capture` writes a take's as `sound.wav` and muxes it into the
/// take's mp4.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mix {
    /// Frames a second.
    pub sample_rate: u32,
    /// Samples a frame (2: left, right).
    pub channels: u16,
    /// The samples, a frame's channels side by side.
    pub samples: Vec<f32>,
}

impl Mix {
    /// Its length in seconds.
    pub fn secs(&self) -> f64 {
        let frames = self.samples.len() / usize::from(self.channels.max(1));
        frames as f64 / f64::from(self.sample_rate.max(1))
    }

    /// A WAV file of it: 32-bit float samples, as mixed, so nothing past
    /// full scale is clipped on the way to the encoder.
    pub fn to_wav(&self) -> Vec<u8> {
        const FLOAT: u16 = 3;
        let channels = self.channels.max(1);
        let data = (self.samples.len() * 4) as u32;
        let block = channels * 4;
        let frames = self.samples.len() as u32 / u32::from(channels);
        let mut out = Vec::with_capacity(58 + data as usize);
        out.extend_from_slice(b"RIFF");
        // "WAVE", fmt (8 + 18), fact (8 + 4), data (8 + n)
        out.extend_from_slice(&(4 + 26 + 12 + 8 + data).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&18u32.to_le_bytes());
        out.extend_from_slice(&FLOAT.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&self.sample_rate.to_le_bytes());
        out.extend_from_slice(&(self.sample_rate * u32::from(block)).to_le_bytes());
        out.extend_from_slice(&block.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        // A file of floats states its length in frames (WAVE's `fact`)
        out.extend_from_slice(b"fact");
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&frames.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data.to_le_bytes());
        for s in &self.samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    /// The mix in a WAV [`to_wav`](Self::to_wav) wrote, or `None` for any
    /// other file: a capture's `--verify` compares two takes' by it.
    pub fn from_wav(bytes: &[u8]) -> Option<Self> {
        let u16_at = |i: usize| Some(u16::from_le_bytes(bytes.get(i..i + 2)?.try_into().ok()?));
        let u32_at = |i: usize| Some(u32::from_le_bytes(bytes.get(i..i + 4)?.try_into().ok()?));
        if bytes.get(0..4)? != b"RIFF" || bytes.get(8..16)? != b"WAVEfmt " {
            return None;
        }
        if u16_at(20)? != 3 || u16_at(34)? != 32 {
            return None;
        }
        let (channels, sample_rate) = (u16_at(22)?, u32_at(24)?);
        // The chunks after fmt, up to `data`
        let mut at = 20 + u32_at(16)? as usize;
        loop {
            let (id, len) = (bytes.get(at..at + 4)?, u32_at(at + 4)? as usize);
            if id == b"data" {
                let samples = bytes
                    .get(at + 8..at + 8 + len)?
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| f32::from_le_bytes(*b))
                    .collect();
                return Some(Self {
                    sample_rate,
                    channels,
                    samples,
                });
            }
            at += 8 + len;
        }
    }
}

#[cfg(test)]
mod mix_tests {
    use super::Mix;

    #[test]
    fn a_mix_reads_back_from_its_wav_sample_for_sample() {
        let mix = Mix {
            sample_rate: 48_000,
            channels: 2,
            samples: (0..960).map(|i| (i as f32 * 0.01).sin() * 1.25).collect(),
        };
        let wav = mix.to_wav();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(wav.len(), 58 + 960 * 4);
        let riff = u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize;
        assert_eq!(riff, wav.len() - 8);
        assert_eq!(Mix::from_wav(&wav), Some(mix.clone()));
        assert!((mix.secs() - 0.01).abs() < 1e-12);
        assert_eq!(Mix::from_wav(b"RIFF....WAVEjunk"), None);
    }
}
