//! A bus's own echo and reverb (#2077), on every bus in both mixers.
//!
//! kira has both (`Delay`, `Reverb`), but a track's effects are fixed when
//! it is made, so every bus would carry one of each, and kira's run whether
//! or not they are heard: its reverb filters silence for ever, and its
//! delay moves its whole line along by one quantum every quantum (a second
//! of echo is 384 KB a time). These are the same two effects, with the
//! differences a bus wants:
//!
//! - a mix of 0 that isn't moving isn't run, and has no line: the memory is
//!   made by the handle the first time the mix is turned up, off the audio
//!   thread, and handed over in a [`Slot`];
//! - one whose bus has gone quiet goes to sleep once its tail has (under
//!   -120 dB for as long as its line is), so a hall nothing plays in costs
//!   a look at 128 samples;
//! - the reverb's level doesn't depend on its feedback: a longer tail is a
//!   quieter one, so `mix` says how much of what is heard is the room
//!   (kira's grows louder with every second of tail);
//! - the echo's line is a ring, and its first repeat is as loud as what it
//!   repeats (kira's has been through the feedback once already).
//!
//! `mix` is kira's `Mix`, at equal power: `sqrt(1 - mix)` of what came in
//! and `sqrt(mix)` of the effect. 1 is the effect alone, for a bus other
//! sounds are sent to.
//!
//! This file depends only on kira: `flint-audio` includes it with
//! `#[path]` for the kira mixer on the main thread, as it does
//! `bus_filter.rs`, so both mixers sound alike.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use kira::command::{command_writer_and_reader, CommandReader, CommandWriter, ValueChangeCommand};
use kira::effect::{Effect, EffectBuilder};
use kira::info::Info;
use kira::{Frame, Parameter, Tween, Value};

/// Below this (-120 dB) a tail is silence.
const SILENCE: f32 = 1e-6;

/// kira mixes this many frames at a time at most.
const BLOCK: usize = 128;

/// A line's way from the thread that makes it to the audio thread, and the
/// old one's way back to be dropped. Neither end waits: the audio thread
/// tries the lock once a quantum, and takes the line next time if it is
/// held.
struct Slot<L> {
    line: Mutex<Option<L>>,
    /// The audio thread's sample rate, 0 before kira has said.
    rate: AtomicU32,
}

impl<L> Slot<L> {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            line: Mutex::new(None),
            rate: AtomicU32::new(0),
        })
    }

    fn rate(&self) -> u32 {
        match self.rate.load(Ordering::Relaxed) {
            0 => 48_000,
            rate => rate,
        }
    }

    fn offer(&self, line: L) {
        if let Ok(mut slot) = self.line.lock() {
            *slot = Some(line);
        }
    }

    /// On the audio thread: swap a line waiting here for the one in use,
    /// which waits here in turn, spent, to be dropped by the next offer.
    /// `fresh` tells the two apart.
    fn take(&self, using: &mut Option<L>, fresh: impl Fn(&L) -> bool) -> bool {
        let Ok(mut slot) = self.line.try_lock() else {
            return false;
        };
        if !slot.as_ref().is_some_and(fresh) {
            return false;
        }
        std::mem::swap(&mut *slot, using);
        true
    }
}

/// The dry and wet gains of a mix.
fn gains(mix: f64) -> (f32, f32) {
    let m = mix.clamp(0.0, 1.0) as f32;
    ((1.0 - m).sqrt(), m.sqrt())
}

/// The gains over one block, from one mix to another.
struct Blend {
    from: f64,
    to: f64,
    still: Option<(f32, f32)>,
}

impl Blend {
    fn new(from: f64, to: f64) -> Self {
        Self {
            from,
            to,
            still: (from == to).then(|| gains(to)),
        }
    }

    /// `dry` (in place) and `wet`, blended.
    fn over(&self, dry: &mut [Frame], wet: &[Frame]) {
        if let Some((d, w)) = self.still {
            for (f, &e) in dry.iter_mut().zip(wet) {
                *f = *f * d + e * w;
            }
            return;
        }
        let n = dry.len() as f64;
        for (i, (f, &e)) in dry.iter_mut().zip(wet).enumerate() {
            let t = (i + 1) as f64 / n;
            let (d, w) = gains(self.from + (self.to - self.from) * t);
            *f = *f * d + e * w;
        }
    }
}

fn peak(frames: &[Frame]) -> f32 {
    frames
        .iter()
        .fold(0.0f32, |p, f| p.max(f.left.abs()).max(f.right.abs()))
}

/// Whether an effect is heard, and whether its tail is still going.
#[derive(Default)]
struct Wake {
    /// Run last quantum.
    engaged: bool,
    /// Frames of silence in and out so far.
    quiet: usize,
}

impl Wake {
    /// Run from now, on a line that is silent: a line just made is, and
    /// isn't cleared (its pages are first touched as it fills, not all in
    /// one quantum).
    fn woken() -> Self {
        Self {
            engaged: true,
            quiet: 0,
        }
    }

    /// After a block: asleep once silence has lasted `line` frames.
    fn after(&mut self, input: f32, wet: &[Frame], line: usize) {
        if input < SILENCE && peak(wet) < SILENCE {
            self.quiet = (self.quiet + wet.len()).min(line);
        } else {
            self.quiet = 0;
        }
    }

    fn asleep(&self, input: f32, line: usize) -> bool {
        self.quiet >= line && input < SILENCE
    }
}

// ── The reverb ──

/// The room a reverb is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Room {
    /// How much of each echo comes round again, 0..1: the length of the
    /// tail.
    pub feedback: f32,
    /// How fast the tail loses its highs, 0..1.
    pub damping: f32,
}

/// A bus's reverb, silent until its handle turns it up.
pub struct BusReverbBuilder;

/// Turns a bus's reverb up and down from another thread.
pub struct BusReverbHandle {
    room: CommandWriter<Room>,
    mix: CommandWriter<ValueChangeCommand<f64>>,
    slot: Arc<Slot<Box<ReverbLine>>>,
    made: bool,
}

impl BusReverbHandle {
    /// A room at `mix` (0: none, 1: nothing but) over `tween`. The first
    /// mix above 0 makes the reverb's memory, here.
    pub fn set(&mut self, room: Room, mix: f64, tween: Tween) {
        if mix > 0.0 && !self.made {
            self.slot.offer(Box::new(ReverbLine::new(self.slot.rate())));
            self.made = true;
        }
        self.room.write(room);
        self.mix.write(ValueChangeCommand {
            target: Value::Fixed(mix),
            tween,
        });
    }
}

impl EffectBuilder for BusReverbBuilder {
    type Handle = BusReverbHandle;

    fn build(self) -> (Box<dyn Effect>, BusReverbHandle) {
        let (mix_writer, mix_reader) = command_writer_and_reader();
        let (room_writer, room_reader) = command_writer_and_reader();
        let slot = Slot::new();
        let reverb = BusReverb {
            mix_reader,
            room_reader,
            slot: slot.clone(),
            mix: Parameter::new(Value::Fixed(0.0), 0.0),
            room: Room {
                feedback: 0.0,
                damping: 0.0,
            },
            line: None,
            wake: Wake::default(),
        };
        (
            Box::new(reverb),
            BusReverbHandle {
                room: room_writer,
                mix: mix_writer,
                slot,
                made: false,
            },
        )
    }
}

/// Freeverb's line lengths at 44.1 kHz (Jezar at Dreampoint), as kira has
/// them; the right side's are each a little longer.
const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALL_PASSES: [usize; 4] = [556, 441, 341, 225];
const STEREO_SPREAD: usize = 23;

/// Scales the combs' sum so that a steady noise sounds as loud through the
/// room as it went in, whatever the feedback (see [`ReverbLine::run`];
/// `a_rooms_level_doesnt_depend_on_its_tail` measures it).
const ROOM_GAIN: f32 = 0.0667;

struct Side {
    combs: [Comb; 8],
    all_passes: [AllPass; 4],
}

/// A ring of samples, handed out as straight runs.
struct Ring {
    samples: Box<[f32]>,
    at: usize,
}

impl Ring {
    fn new(len: usize) -> Self {
        Self {
            samples: vec![0.0; len.max(1)].into_boxed_slice(),
            at: 0,
        }
    }

    /// Run `f` over `n` places in order, as straight slices: the ring's
    /// part, and the part of the block it stands for.
    fn runs(&mut self, n: usize, mut f: impl FnMut(&mut [f32], std::ops::Range<usize>)) {
        let len = self.samples.len();
        let mut done = 0;
        while done < n {
            let run = (n - done).min(len - self.at);
            f(&mut self.samples[self.at..self.at + run], done..done + run);
            self.at += run;
            if self.at == len {
                self.at = 0;
            }
            done += run;
        }
    }
}

struct Comb {
    ring: Ring,
    store: f32,
}

impl Comb {
    fn add(&mut self, input: &[f32], out: &mut [f32], room: Room) {
        let mut store = self.store;
        self.ring.runs(input.len(), |ring, range| {
            let block = input[range.clone()].iter().zip(&mut out[range]);
            for (kept, (&i, o)) in ring.iter_mut().zip(block) {
                let echo = *kept;
                store = echo + (store - echo) * room.damping;
                *kept = i + store * room.feedback;
                *o += echo;
            }
        });
        self.store = store;
    }
}

struct AllPass(Ring);

impl AllPass {
    fn run(&mut self, block: &mut [f32]) {
        self.0.runs(block.len(), |ring, range| {
            for (kept, x) in ring.iter_mut().zip(&mut block[range]) {
                let echo = *kept;
                *kept = *x + echo * 0.5;
                *x = echo - *x;
            }
        });
    }
}

struct ReverbLine {
    sides: [Side; 2],
    /// Longer than any sound takes to come out once nothing goes in.
    length: usize,
    /// Not yet taken by the audio thread.
    fresh: bool,
}

impl ReverbLine {
    fn new(rate: u32) -> Self {
        let at = |len: usize| (len as f64 * rate as f64 / 44_100.0) as usize;
        let side = |spread: usize| Side {
            combs: COMBS.map(|len| Comb {
                ring: Ring::new(at(len + spread)),
                store: 0.0,
            }),
            all_passes: ALL_PASSES.map(|len| AllPass(Ring::new(at(len + spread)))),
        };
        let longest = COMBS[7] + ALL_PASSES.iter().sum::<usize>() + 5 * STEREO_SPREAD;
        Self {
            sides: [side(0), side(STEREO_SPREAD)],
            length: at(longest),
            fresh: true,
        }
    }

    fn clear(&mut self) {
        for side in &mut self.sides {
            for comb in &mut side.combs {
                comb.ring.samples.fill(0.0);
                comb.store = 0.0;
            }
            for all_pass in &mut side.all_passes {
                all_pass.0.samples.fill(0.0);
            }
        }
    }

    /// The room's answer to `input`, at most [`BLOCK`] frames. A comb's
    /// echoes carry `1 / (1 - feedback^2)` of the power that went in, which
    /// the gain takes back out.
    fn run(&mut self, input: &[Frame], wet: &mut [Frame], room: Room) {
        let n = input.len();
        let gain = ROOM_GAIN * (1.0 - room.feedback * room.feedback).max(0.0).sqrt();
        let mut mono = [0.0f32; BLOCK];
        for (m, f) in mono.iter_mut().zip(input) {
            *m = (f.left + f.right) * 0.5 * gain;
        }
        let mut sides = [[0.0f32; BLOCK]; 2];
        for (side, out) in self.sides.iter_mut().zip(&mut sides) {
            for comb in &mut side.combs {
                comb.add(&mono[..n], &mut out[..n], room);
            }
            for all_pass in &mut side.all_passes {
                all_pass.run(&mut out[..n]);
            }
        }
        for (w, (&left, &right)) in wet.iter_mut().zip(sides[0].iter().zip(&sides[1])) {
            *w = Frame { left, right };
        }
    }
}

struct BusReverb {
    mix_reader: CommandReader<ValueChangeCommand<f64>>,
    room_reader: CommandReader<Room>,
    slot: Arc<Slot<Box<ReverbLine>>>,
    mix: Parameter,
    room: Room,
    line: Option<Box<ReverbLine>>,
    wake: Wake,
}

impl Effect for BusReverb {
    fn init(&mut self, sample_rate: u32, _: usize) {
        self.slot.rate.store(sample_rate, Ordering::Relaxed);
    }

    /// The device changed under us: a new line here, as kira's own does.
    fn on_change_sample_rate(&mut self, sample_rate: u32) {
        self.slot.rate.store(sample_rate, Ordering::Relaxed);
        if let Some(line) = &mut self.line {
            **line = ReverbLine::new(sample_rate);
            line.fresh = false;
        }
    }

    fn on_start_processing(&mut self) {
        self.mix.read_command(&mut self.mix_reader);
        if let Some(room) = self.room_reader.read() {
            self.room = room;
        }
        if self.line.is_none() && self.slot.take(&mut self.line, |l| l.fresh) {
            if let Some(line) = &mut self.line {
                line.fresh = false;
            }
            self.wake = Wake::woken();
        }
    }

    fn process(&mut self, input: &mut [Frame], dt: f64, info: &Info) {
        self.mix.update(dt * input.len() as f64, info);
        let (from, to) = (self.mix.previous_value(), self.mix.value());
        let Some(line) = &mut self.line else { return };
        if from <= 0.0 && to <= 0.0 {
            self.wake.engaged = false;
            return;
        }
        if !self.wake.engaged {
            // What rang here when it was last turned down is long gone.
            line.clear();
            self.wake = Wake::woken();
        }
        let blend = Blend::new(from, to);
        for block in input.chunks_mut(BLOCK) {
            let loudest = peak(block);
            if self.wake.asleep(loudest, line.length) {
                continue;
            }
            let mut wet = [Frame::ZERO; BLOCK];
            let wet = &mut wet[..block.len()];
            line.run(block, wet, self.room);
            self.wake.after(loudest, wet, line.length);
            blend.over(block, wet);
        }
    }
}

// ── The echo ──

/// A bus's echo, silent until its handle turns it up.
pub struct BusEchoBuilder;

/// Turns a bus's echo up and down from another thread.
pub struct BusEchoHandle {
    feedback: CommandWriter<f32>,
    mix: CommandWriter<ValueChangeCommand<f64>>,
    slot: Arc<Slot<EchoLine>>,
    /// The time the line made last was made for.
    made: Option<f64>,
}

impl BusEchoHandle {
    /// An echo `time` seconds late, each repeat `feedback` (0..1) of the
    /// one before, at `mix` (0: none, 1: nothing but) over `tween`. The
    /// first mix above 0 makes the echo's line, here; so does a new time,
    /// and what was in the old line is lost.
    pub fn set(&mut self, time: f64, feedback: f32, mix: f64, tween: Tween) {
        if mix > 0.0 && self.made != Some(time) {
            self.slot.offer(EchoLine::new(time, self.slot.rate()));
            self.made = Some(time);
        }
        self.feedback.write(feedback);
        self.mix.write(ValueChangeCommand {
            target: Value::Fixed(mix),
            tween,
        });
    }
}

impl EffectBuilder for BusEchoBuilder {
    type Handle = BusEchoHandle;

    fn build(self) -> (Box<dyn Effect>, BusEchoHandle) {
        let (mix_writer, mix_reader) = command_writer_and_reader();
        let (feedback_writer, feedback_reader) = command_writer_and_reader();
        let slot = Slot::new();
        let echo = BusEcho {
            mix_reader,
            feedback_reader,
            slot: slot.clone(),
            mix: Parameter::new(Value::Fixed(0.0), 0.0),
            feedback: 0.0,
            line: None,
            wake: Wake::default(),
        };
        (
            Box::new(echo),
            BusEchoHandle {
                feedback: feedback_writer,
                mix: mix_writer,
                slot,
                made: None,
            },
        )
    }
}

struct EchoLine {
    frames: Box<[Frame]>,
    at: usize,
    /// Seconds, for a new sample rate.
    time: f64,
    /// Not yet taken by the audio thread.
    fresh: bool,
}

impl EchoLine {
    fn new(time: f64, rate: u32) -> Self {
        let len = ((time.max(0.0) * rate as f64).round() as usize).max(1);
        Self {
            frames: vec![Frame::ZERO; len].into_boxed_slice(),
            at: 0,
            time,
            fresh: true,
        }
    }

    fn run(&mut self, input: &[Frame], wet: &mut [Frame], feedback: f32) {
        let len = self.frames.len();
        let mut done = 0;
        while done < input.len() {
            let run = (input.len() - done).min(len - self.at);
            let line = &mut self.frames[self.at..self.at + run];
            let block = input[done..done + run]
                .iter()
                .zip(&mut wet[done..done + run]);
            for (kept, (&i, w)) in line.iter_mut().zip(block) {
                let echo = *kept;
                *kept = i + echo * feedback;
                *w = echo;
            }
            self.at += run;
            if self.at == len {
                self.at = 0;
            }
            done += run;
        }
    }
}

struct BusEcho {
    mix_reader: CommandReader<ValueChangeCommand<f64>>,
    feedback_reader: CommandReader<f32>,
    slot: Arc<Slot<EchoLine>>,
    mix: Parameter,
    feedback: f32,
    line: Option<EchoLine>,
    wake: Wake,
}

impl Effect for BusEcho {
    fn init(&mut self, sample_rate: u32, _: usize) {
        self.slot.rate.store(sample_rate, Ordering::Relaxed);
    }

    /// The device changed under us: a new line here, as kira's own does.
    fn on_change_sample_rate(&mut self, sample_rate: u32) {
        self.slot.rate.store(sample_rate, Ordering::Relaxed);
        if let Some(line) = &mut self.line {
            *line = EchoLine::new(line.time, sample_rate);
            line.fresh = false;
        }
    }

    fn on_start_processing(&mut self) {
        self.mix.read_command(&mut self.mix_reader);
        if let Some(feedback) = self.feedback_reader.read() {
            self.feedback = feedback;
        }
        if self.slot.take(&mut self.line, |l| l.fresh) {
            if let Some(line) = &mut self.line {
                line.fresh = false;
            }
            self.wake = Wake::woken();
        }
    }

    fn process(&mut self, input: &mut [Frame], dt: f64, info: &Info) {
        self.mix.update(dt * input.len() as f64, info);
        let (from, to) = (self.mix.previous_value(), self.mix.value());
        let Some(line) = &mut self.line else { return };
        if from <= 0.0 && to <= 0.0 {
            self.wake.engaged = false;
            return;
        }
        if !self.wake.engaged {
            line.frames.fill(Frame::ZERO);
            self.wake = Wake::woken();
        }
        let length = line.frames.len();
        let blend = Blend::new(from, to);
        for block in input.chunks_mut(BLOCK) {
            let loudest = peak(block);
            if self.wake.asleep(loudest, length) {
                continue;
            }
            let mut wet = [Frame::ZERO; BLOCK];
            let wet = &mut wet[..block.len()];
            line.run(block, wet, self.feedback);
            self.wake.after(loudest, wet, length);
            blend.over(block, wet);
        }
    }
}
