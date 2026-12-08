//! How loud a sound is where it is made (#2101), before its volume,
//! distance, ears and bus: a lamp on a buoy, a mouth that opens with a
//! voice, a needle on a radio in the world.
//!
//! The mixer's meters (`crate::level`) hear a sound after its volume and
//! panning, so a placed one falls as the listener backs away and is
//! silence past its `max_distance`. Dividing that by the gain the engine
//! sent would come apart where the gain does (kira's -60 dB is silence).
//! So the engine keeps an [`Envelope`] of every sound it decodes, the peak
//! and the sum of squares of each [`BLOCK_SECS`] of the very frames the
//! mixer plays, and reads the stretch of it a frame's mixing covered, up
//! to the sound's playhead (kira's own position, or the worklet's report
//! run on). The envelope stays on the main thread in the browser too,
//! where the decoded frames go to the worklet: 16 bytes a block, about
//! 0.2% of the frames it stands for.

use crate::level::Level;
use kira::sound::static_sound::StaticSoundData;
use kira::Frame;

/// How long a block is, seconds of the sound at its own rate.
pub const BLOCK_SECS: f64 = 0.005;

/// The peak and sum of squares of each block of a sound's frames.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Envelope {
    /// Frames a second.
    rate: f64,
    /// Frames a block (the last may be short).
    block: usize,
    frames: usize,
    peak: Vec<[f32; 2]>,
    squares: Vec<[f32; 2]>,
}

/// What a stretch of blocks adds up to.
#[derive(Default)]
struct Sum {
    peak: [f32; 2],
    squares: [f64; 2],
    frames: f64,
}

impl Sum {
    fn level(&self) -> Option<Level> {
        if self.frames <= 0.0 {
            return None;
        }
        let rms = |s: f64| (s / self.frames).max(0.0).sqrt() as f32;
        Some(Level {
            peak: self.peak,
            rms: [rms(self.squares[0]), rms(self.squares[1])],
        })
    }
}

impl Envelope {
    /// The envelope of a decoded sound.
    pub fn of(data: &StaticSoundData) -> Self {
        Self::from_frames(&data.frames, data.sample_rate)
    }

    pub fn from_frames(frames: &[Frame], sample_rate: u32) -> Self {
        let rate = sample_rate.max(1) as f64;
        let block = ((rate * BLOCK_SECS).round() as usize).max(1);
        let (peak, squares) = frames
            .chunks(block)
            .map(|chunk| {
                let mut p = [0f32; 2];
                let mut s = [0f32; 2];
                for f in chunk {
                    p[0] = p[0].max(f.left.abs());
                    p[1] = p[1].max(f.right.abs());
                    s[0] += f.left * f.left;
                    s[1] += f.right * f.right;
                }
                (p, s)
            })
            .unzip();
        Self {
            rate,
            block,
            frames: frames.len(),
            peak,
            squares,
        }
    }

    /// How long the sound is at its own rate, seconds.
    pub fn secs(&self) -> f64 {
        self.frames as f64 / self.rate
    }

    /// The sound's level from `from` to `to` seconds into it, at full
    /// volume: a block the stretch only partly covers counts for that part
    /// of its energy and all of its peak. `None` for an empty stretch.
    pub fn level(&self, from: f64, to: f64) -> Option<Level> {
        let mut sum = Sum::default();
        self.add(&mut sum, from, to);
        sum.level()
    }

    fn add(&self, sum: &mut Sum, from: f64, to: f64) {
        let a = ((from * self.rate).floor().max(0.0) as usize).min(self.frames);
        let b = ((to * self.rate).ceil().max(0.0) as usize).min(self.frames);
        if b <= a {
            return;
        }
        for i in a / self.block..=(b - 1) / self.block {
            let start = i * self.block;
            let end = (start + self.block).min(self.frames);
            let covered = end.min(b) - start.max(a);
            let share = covered as f64 / (end - start) as f64;
            for side in 0..2 {
                sum.peak[side] = sum.peak[side].max(self.peak[i][side]);
                sum.squares[side] += self.squares[i][side] as f64 * share;
            }
            sum.frames += covered as f64;
        }
    }

    /// The level of the `window` seconds of the sound that end at `at`
    /// seconds into it: for a loop, round past its start into its end;
    /// otherwise from its start. `None` for no window, and for a playhead
    /// past the end.
    pub fn level_before(&self, at: f64, window: f64, looping: bool) -> Option<Level> {
        let len = self.secs();
        if window <= 0.0 || !at.is_finite() || at < 0.0 || at > len + 1e-9 {
            return None;
        }
        let mut sum = Sum::default();
        let from = at - window;
        if from >= 0.0 {
            self.add(&mut sum, from, at);
        } else {
            if looping {
                self.add(&mut sum, (len + from).max(0.0), len);
            }
            self.add(&mut sum, 0.0, at);
        }
        sum.level()
    }
}

/// A level at `volume` (an amplitude).
pub fn scaled(level: Level, volume: f64) -> Level {
    let v = volume.max(0.0) as f32;
    Level {
        peak: level.peak.map(|p| p * v),
        rms: level.rms.map(|r| r * v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mono sine at `amp` for `secs` at 48 kHz.
    fn sine(amp: f32, secs: f64) -> Vec<Frame> {
        let n = (48_000.0 * secs) as usize;
        (0..n)
            .map(|i| {
                let s = amp * (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin();
                Frame::new(s, s)
            })
            .collect()
    }

    #[test]
    fn a_sine_reads_its_amplitude_and_its_rms_anywhere_in_it() {
        let env = Envelope::from_frames(&sine(0.5, 1.0), 48_000);
        assert!((env.secs() - 1.0).abs() < 1e-9);
        for (from, to) in [(0.0, 1.0), (0.1, 0.1167), (0.3337, 0.35)] {
            let l = env.level(from, to).unwrap();
            assert!((l.peak() - 0.5).abs() < 0.01, "{from}..{to}: {l:?}");
            assert!(
                (l.rms() - 0.5 / 2f32.sqrt()).abs() < 0.01,
                "{from}..{to}: {l:?}"
            );
        }
        assert_eq!(env.level(0.4, 0.4), None);
    }

    #[test]
    fn a_window_follows_the_sound_into_its_silence_and_round_a_loop() {
        // Loud for its first half, silent for its second
        let mut frames = sine(0.8, 0.5);
        frames.extend(std::iter::repeat_n(Frame::ZERO, 24_000));
        let env = Envelope::from_frames(&frames, 48_000);
        let loud = env.level_before(0.3, 1.0 / 60.0, false).unwrap();
        assert!((loud.peak() - 0.8).abs() < 0.01);
        let quiet = env.level_before(0.8, 1.0 / 60.0, false).unwrap();
        assert_eq!(quiet.peak(), 0.0);
        // Just after a loop's wrap, the window reaches back into its
        // silent end, then into its loud start
        let wrapped = env.level_before(0.005, 0.02, true).unwrap();
        assert!(wrapped.peak() > 0.7);
        assert!(wrapped.rms() < loud.rms(), "a quarter of it is loud");
        // A one-shot's start has nothing before it
        let start = env.level_before(0.005, 0.02, false).unwrap();
        assert!((start.rms() - loud.rms()).abs() < 0.05);
        assert_eq!(env.level_before(2.0, 0.02, false), None, "past the end");
    }

    #[test]
    fn a_level_scales_with_its_volume() {
        let l = Level {
            peak: [0.5, 0.25],
            rms: [0.2, 0.1],
        };
        assert_eq!(
            scaled(l, 0.5),
            Level {
                peak: [0.25, 0.125],
                rms: [0.1, 0.05]
            }
        );
    }
}
