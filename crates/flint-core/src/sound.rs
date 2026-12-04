//! The sound's plain data, for a host that reads it without naming the
//! audio package (#1619): what the mixer is doing, for the perf readout.
//! The audio package's `flint_audio::MixCounts` is this type.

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
    /// One-shots stopped early to make room under
    /// `MAX_ONESHOTS_PER_SOUND` (flint-audio).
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

/// What a run's sound did, counted from its start (#2070): what a headless
/// playtest reports, and what its checks read (`sounds_started`,
/// `sounds_playing`). Every mixer counts, a device's too; a run with no
/// mixer starts nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SoundTally {
    /// Sounds started: a script's, a source's, a trigger's, an extension's.
    pub started: u64,
    /// Of those, by the name the sound is kept under (`audio/bell.ogg`).
    pub by_sound: std::collections::BTreeMap<String, u64>,
    /// Of those, by the bus each played on.
    pub by_bus: std::collections::BTreeMap<String, u64>,
    /// How many are sounding now, as of the last count.
    pub playing: usize,
    /// The most sounding at once, counted as each frame began and ended.
    pub most_at_once: usize,
    /// Each name played that found no sound, and how many times.
    pub missing_sounds: std::collections::BTreeMap<String, u64>,
    /// Bus names asked for that are no bus (each played on sfx instead).
    pub unknown_buses: std::collections::BTreeSet<String>,
    /// How many times each bus ducked under the bus its `duck` names.
    pub ducks: std::collections::BTreeMap<String, u64>,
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
