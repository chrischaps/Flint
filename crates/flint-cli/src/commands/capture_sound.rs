//! A take's sound (#2067): the player mixes a stepped run on the game clock
//! with no device and writes it as `<take>/sound.wav` (`--sound-out`), so
//! the sound is in step with the frames and the same every run. Here is
//! what a capture says of it, how `--verify` compares two runs' samples,
//! and how `--encode mp4` muxes it (AAC).

use anyhow::{Context, Result};
use flint_core::sound::Mix;
use serde_json::{json, Value};
use std::path::Path;

/// The file a take's sound is written to, in its folder.
pub const SOUND_FILE: &str = "sound.wav";

/// What a take's sound holds, for its line and `take.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    pub seconds: f64,
    pub sample_rate: u32,
    /// The loudest sample, in dB of full scale (`None`: silence).
    pub peak_db: Option<f64>,
    /// The whole take's RMS, in dB of full scale (`None`: silence).
    pub rms_db: Option<f64>,
}

fn db(v: f64) -> Option<f64> {
    (v > 0.0).then(|| 20.0 * v.log10())
}

impl Heard {
    pub fn of(mix: &Mix) -> Self {
        let peak = mix.samples.iter().fold(0f32, |m, s| m.max(s.abs()));
        let sum: f64 = mix
            .samples
            .iter()
            .map(|s| f64::from(*s) * f64::from(*s))
            .sum();
        let rms = (sum / mix.samples.len().max(1) as f64).sqrt();
        Self {
            seconds: mix.secs(),
            sample_rate: mix.sample_rate,
            peak_db: db(f64::from(peak)),
            rms_db: db(rms),
        }
    }

    /// The take's `sound.wav`, read; `None` when it has none.
    pub fn read(folder: &Path) -> Result<Option<Self>> {
        let file = folder.join(SOUND_FILE);
        if !file.is_file() {
            return Ok(None);
        }
        let mix = read_mix(&file)?;
        Ok(Some(Self::of(&mix)))
    }

    /// `sound 4.000 s, peak -6.0 dB` or `sound 4.000 s, silent`.
    pub fn words(&self) -> String {
        match self.peak_db {
            Some(peak) => format!("sound {:.3} s, peak {peak:.1} dB", self.seconds),
            None => format!("sound {:.3} s, silent", self.seconds),
        }
    }

    pub fn json(&self) -> Value {
        let r = |v: Option<f64>| v.map(|v| (v * 100.0).round() / 100.0);
        json!({
            "file": SOUND_FILE,
            "seconds": self.seconds,
            "sample_rate": self.sample_rate,
            "peak_db": r(self.peak_db),
            "rms_db": r(self.rms_db),
        })
    }
}

fn read_mix(file: &Path) -> Result<Mix> {
    let bytes = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    Mix::from_wav(&bytes)
        .with_context(|| format!("{} is not a float WAV the player wrote", file.display()))
}

/// Two runs' sound, sample by sample (`--verify`).
#[derive(Debug, Clone, PartialEq)]
pub struct SoundComparison {
    /// Samples in each run's file.
    pub samples: (usize, usize),
    /// Samples (of those both have) that differ at all.
    pub differing: usize,
    /// The largest difference, in full scale.
    pub worst: f32,
    /// Where the first difference is, seconds into the take.
    pub first_at: Option<f64>,
}

impl SoundComparison {
    /// The two takes' `sound.wav`, or `None` when neither has one. One with
    /// and one without is every sample differing.
    pub fn of(first: &Path, second: &Path) -> Result<Option<Self>> {
        let (a, b) = (first.join(SOUND_FILE), second.join(SOUND_FILE));
        let read = |f: &Path| f.is_file().then(|| read_mix(f)).transpose();
        let (a, b) = match (read(&a)?, read(&b)?) {
            (None, None) => return Ok(None),
            (a, b) => (a.unwrap_or_default(), b.unwrap_or_default()),
        };
        Ok(Some(Self::between(&a, &b)))
    }

    pub fn between(a: &Mix, b: &Mix) -> Self {
        let mut differing = 0;
        let mut worst = 0f32;
        let mut first = None;
        for (i, (x, y)) in a.samples.iter().zip(&b.samples).enumerate() {
            if x.to_bits() != y.to_bits() {
                differing += 1;
                worst = worst.max((x - y).abs());
                first.get_or_insert(i);
            }
        }
        let channels = usize::from(a.channels.max(1));
        let rate = f64::from(a.sample_rate.max(1));
        let shorter = a.samples.len().min(b.samples.len());
        if first.is_none() && a.samples.len() != b.samples.len() {
            first = Some(shorter);
        }
        Self {
            samples: (a.samples.len(), b.samples.len()),
            differing,
            worst,
            first_at: first.map(|i| (i / channels) as f64 / rate),
        }
    }

    /// Every sample the same, and as many.
    pub fn same(&self) -> bool {
        self.differing == 0 && self.samples.0 == self.samples.1
    }

    pub fn line(&self) -> String {
        if self.same() {
            return format!("sound: the same, {} samples", self.samples.0);
        }
        let mut line = format!(
            "sound DIFFERS: {} of {} samples, by up to {:.6}",
            self.differing,
            self.samples.0.min(self.samples.1),
            self.worst
        );
        if self.samples.0 != self.samples.1 {
            line += &format!(", lengths {} and {}", self.samples.0, self.samples.1);
        }
        if let Some(at) = self.first_at {
            line += &format!(", first at {at:.4} s");
        }
        line
    }

    pub fn json(&self) -> Value {
        json!({
            "same": self.same(),
            "samples": [self.samples.0, self.samples.1],
            "differing": self.differing,
            "worst": self.worst,
            "first_at": self.first_at,
        })
    }
}

/// The ffmpeg words that add a take's sound to its mp4, after the frames'
/// input: AAC at 256 kb/s, the frames' stream and the sound's mapped by
/// number. With no sound, `-an`.
pub fn mux_words(sound: Option<&Path>) -> (Vec<String>, Vec<String>) {
    match sound {
        Some(file) => (
            vec!["-i".into(), file.display().to_string()],
            [
                "-map", "0:v:0", "-map", "1:a:0", "-c:a", "aac", "-b:a", "256k",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        ),
        None => (Vec::new(), vec!["-an".into()]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mix(samples: Vec<f32>) -> Mix {
        Mix {
            sample_rate: 48_000,
            channels: 2,
            samples,
        }
    }

    #[test]
    fn the_same_samples_compare_the_same_and_one_off_is_named() {
        let a = mix(vec![0.0, 0.5, -0.25, 0.125]);
        assert!(SoundComparison::between(&a, &a.clone()).same());
        let mut b = a.clone();
        b.samples[2] = -0.2;
        let c = SoundComparison::between(&a, &b);
        assert!(!c.same());
        assert_eq!(c.differing, 1);
        assert!((c.worst - 0.05).abs() < 1e-6);
        assert_eq!(c.first_at, Some(1.0 / 48_000.0));
        assert!(c.line().contains("1 of 4 samples"), "{}", c.line());
        let shorter = mix(vec![0.0, 0.5]);
        let c = SoundComparison::between(&a, &shorter);
        assert!(!c.same());
        assert!(c.line().contains("lengths 4 and 2"), "{}", c.line());
    }

    #[test]
    fn what_a_take_heard_is_its_length_and_its_peak() {
        let heard = Heard::of(&mix(vec![0.5; 96_000]));
        assert!((heard.seconds - 1.0).abs() < 1e-12);
        assert!((heard.peak_db.unwrap() + 6.0206).abs() < 1e-3);
        assert_eq!(heard.words(), "sound 1.000 s, peak -6.0 dB");
        assert_eq!(
            Heard::of(&mix(vec![0.0; 4])).words(),
            "sound 0.000 s, silent"
        );
    }

    #[test]
    fn a_sound_is_mapped_in_as_aac_and_none_is_no_audio() {
        let (inputs, out) = mux_words(Some(Path::new("t/sound.wav")));
        assert_eq!(inputs, ["-i", "t/sound.wav"]);
        assert!(out.windows(2).any(|w| w == ["-c:a", "aac"]));
        assert!(out.windows(2).any(|w| w == ["-map", "1:a:0"]));
        assert_eq!(mux_words(None), (Vec::new(), vec!["-an".to_string()]));
    }
}
