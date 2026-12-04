//! How loud a bus, a voice or the whole mix is (#2068), measured in the
//! mixer itself.
//!
//! A [`LevelCell`] is shared between the audio thread, which adds every
//! frame it mixes, and whoever asks, who takes what has been added since
//! the last time: the peak and the RMS of each side over that stretch, as
//! a [`Level`]. Two things feed one: a [`LevelMeterBuilder`], an effect on
//! a track (a bus's, where it hangs off its parent, so after the bus's
//! volume, duck and low-pass; or the main track's), and [`Metered`], which
//! wraps one sound so its own output is measured after its volume, pitch
//! and panning.
//!
//! kira only, like `bus_filter.rs`: `flint-audio` includes it with
//! `#[path]` and the worklet's [`crate::Mixer`] uses it as it is, so both
//! mixers measure the same way.

use std::sync::{Arc, Mutex};

use kira::effect::{Effect, EffectBuilder};
use kira::info::Info;
use kira::sound::{Sound, SoundData};
use kira::track::TrackBuilder;
use kira::Frame;

/// The peak and RMS of each side over a stretch of mixed sound, linear
/// (1.0 is full scale; louder than that clips at the device).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Level {
    /// The largest sample, left and right.
    pub peak: [f32; 2],
    /// The root mean square, left and right.
    pub rms: [f32; 2],
}

impl Level {
    pub const SILENCE: Level = Level {
        peak: [0.0; 2],
        rms: [0.0; 2],
    };

    /// The louder side's peak.
    pub fn peak(&self) -> f32 {
        self.peak[0].max(self.peak[1])
    }

    /// The RMS over both sides together.
    pub fn rms(&self) -> f32 {
        ((self.rms[0] * self.rms[0] + self.rms[1] * self.rms[1]) / 2.0).sqrt()
    }

    pub fn is_silent(&self) -> bool {
        self.peak() == 0.0
    }
}

/// What has been mixed since it was last taken.
#[derive(Debug, Clone, Copy, Default)]
struct Sums {
    peak: [f32; 2],
    squares: [f64; 2],
    frames: u64,
}

impl Sums {
    fn add(&mut self, frames: &[Frame]) {
        let (mut pl, mut pr) = (self.peak[0], self.peak[1]);
        let (mut sl, mut sr) = (0.0f64, 0.0f64);
        for f in frames {
            pl = pl.max(f.left.abs());
            pr = pr.max(f.right.abs());
            sl += (f.left * f.left) as f64;
            sr += (f.right * f.right) as f64;
        }
        self.peak = [pl, pr];
        self.squares[0] += sl;
        self.squares[1] += sr;
        self.frames += frames.len() as u64;
    }

    fn merge(&mut self, other: &Sums) {
        self.peak[0] = self.peak[0].max(other.peak[0]);
        self.peak[1] = self.peak[1].max(other.peak[1]);
        self.squares[0] += other.squares[0];
        self.squares[1] += other.squares[1];
        self.frames += other.frames;
    }

    fn level(&self) -> Option<Level> {
        if self.frames == 0 {
            return None;
        }
        let n = self.frames as f64;
        let rms = |s: f64| (s / n).sqrt() as f32;
        Some(Level {
            peak: self.peak,
            rms: [rms(self.squares[0]), rms(self.squares[1])],
        })
    }
}

/// One meter's running sums, shared by the audio thread and the reader.
#[derive(Debug, Default)]
pub struct LevelCell(Mutex<Sums>);

impl LevelCell {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// The level of what was mixed since the last take, and start again;
    /// `None` when nothing was mixed meanwhile (the device asks for sound
    /// less often than a frame), so the reader keeps the last one.
    pub fn take(&self) -> Option<Level> {
        let mut sums = self.0.lock().ok()?;
        let level = sums.level();
        *sums = Sums::default();
        level
    }
}

/// The audio thread's side: sums one chunk at a time, and hands them to
/// the cell when it isn't being read (never waiting on the reader; what it
/// couldn't hand over goes with the next chunk).
struct Feed {
    cell: Arc<LevelCell>,
    pending: Sums,
}

impl Feed {
    fn new(cell: Arc<LevelCell>) -> Self {
        Self {
            cell,
            pending: Sums::default(),
        }
    }

    fn add(&mut self, frames: &[Frame]) {
        self.pending.add(frames);
        if let Ok(mut sums) = self.cell.0.try_lock() {
            sums.merge(&self.pending);
            self.pending = Sums::default();
        }
    }
}

/// A track effect that measures what reaches it and passes it on as it is.
pub struct LevelMeterBuilder;

impl EffectBuilder for LevelMeterBuilder {
    type Handle = Arc<LevelCell>;

    fn build(self) -> (Box<dyn Effect>, Self::Handle) {
        let cell = LevelCell::new();
        (Box::new(LevelMeter(Feed::new(cell.clone()))), cell)
    }
}

struct LevelMeter(Feed);

impl Effect for LevelMeter {
    fn process(&mut self, input: &mut [Frame], _dt: f64, _info: &Info) {
        self.0.add(input);
    }
}

/// The track a bus hangs off its parent by (#2068): it does nothing but
/// measure, so its level is the bus's after the bus's own volume (a duck
/// and a hold are volumes too) and low-pass, which kira applies on the
/// bus's track before it reaches this one. The bus's track is made as
/// its only sub-track.
pub fn meter_track() -> (TrackBuilder, Arc<LevelCell>) {
    let mut builder = TrackBuilder::new();
    let cell = builder.add_effect(LevelMeterBuilder);
    (builder, cell)
}

/// A sound whose own output is measured into `cell` (a script's sound,
/// #2068): after the sound's volume, pitch and panning, before its bus.
pub struct Metered<D> {
    pub data: D,
    pub cell: Arc<LevelCell>,
}

impl<D: SoundData> SoundData for Metered<D> {
    type Error = D::Error;
    type Handle = D::Handle;

    fn into_sound(self) -> Result<(Box<dyn Sound>, Self::Handle), Self::Error> {
        let (sound, handle) = self.data.into_sound()?;
        let metered = MeteredSound {
            sound,
            feed: Feed::new(self.cell),
        };
        Ok((Box::new(metered), handle))
    }
}

struct MeteredSound {
    sound: Box<dyn Sound>,
    feed: Feed,
}

impl Sound for MeteredSound {
    fn on_start_processing(&mut self) {
        self.sound.on_start_processing();
    }

    fn process(&mut self, out: &mut [Frame], dt: f64, info: &Info) {
        self.sound.process(out, dt, info);
        self.feed.add(out);
    }

    fn finished(&self) -> bool {
        self.sound.finished()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_take_gives_the_peak_and_rms_since_the_last_and_none_when_nothing_was_mixed() {
        let cell = LevelCell::new();
        let mut feed = Feed::new(cell.clone());
        assert_eq!(cell.take(), None);
        // A square wave at 0.5 on the left, silence on the right.
        let frames: Vec<Frame> = (0..256)
            .map(|i| Frame {
                left: if i % 2 == 0 { 0.5 } else { -0.5 },
                right: 0.0,
            })
            .collect();
        feed.add(&frames[..128]);
        feed.add(&frames[128..]);
        let level = cell.take().unwrap();
        assert_eq!(level.peak, [0.5, 0.0]);
        assert!((level.rms[0] - 0.5).abs() < 1e-6, "{level:?}");
        assert!((level.rms() - 0.5 / 2f32.sqrt()).abs() < 1e-6);
        assert_eq!(cell.take(), None, "taken");
        feed.add(&[Frame::ZERO; 64]);
        assert!(cell.take().unwrap().is_silent());
    }

    #[test]
    fn a_chunk_mixed_while_the_cell_is_read_goes_with_the_next() {
        let cell = LevelCell::new();
        let mut feed = Feed::new(cell.clone());
        {
            let _reading = cell.0.lock().unwrap();
            feed.add(&[Frame::from_mono(0.8); 128]);
        }
        assert_eq!(cell.take(), None, "nothing handed over yet");
        feed.add(&[Frame::from_mono(0.1); 128]);
        let level = cell.take().unwrap();
        assert_eq!(level.peak(), 0.8);
        let rms = ((0.64 + 0.01) / 2.0f32).sqrt();
        assert!((level.rms[0] - rms).abs() < 1e-6, "{level:?}");
    }
}
