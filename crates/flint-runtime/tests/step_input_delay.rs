//! #1821's measurement: how long a stick change takes to reach the fixed
//! step that uses it, and the screen, with the pad sampled once a frame (as
//! the player does) or once a step (the newest sample at or before the
//! step's time, as a 1 kHz capture would give `FixedCtx`).
//!
//! A model, on the real [`GameClock`]: frames tick at 30, 60 or 144 Hz with
//! half a millisecond of jitter, the clock's accumulator hands out the 60 Hz
//! steps, and a frame's steps all run at its start, as `tick_fixed_steps`
//! runs them. A stick changes every 40 to 160 ms. The input path learns of a
//! change either at gilrs's next XInput read (its backend thread on Windows
//! sleeps 10 ms between reads, gilrs-core 0.6.7's `EVENT_THREAD_SLEEP_TIME`,
//! and the 1 kHz capture can only drain what that thread produced) or within
//! a millisecond (the best a 1 kHz capture could do with a backend that
//! stamps each change, evdev on Linux). The frame is shown a frame after its
//! tick. The pad's own USB report interval is the same in every row, and
//! left out.
//!
//! Three samplings:
//! - `frame`: every step of a frame reads the state polled at its tick.
//! - `step`: each step reads the newest sample at or before its own end, on
//!   the wall clock (a step lags the tick by the accumulator's remainder).
//! - `anchored`: the frame's last step reads the tick's state, and each step
//!   before it the state a step's length earlier.
//!
//! `cargo test -p flint-runtime --test step_input_delay -- --nocapture`
//! prints the table; the assertions hold what it shows.

use flint_runtime::GameClock;

const STEP: f64 = 1.0 / 60.0;
const CHANGES: usize = 20_000;

/// SplitMix64, so every run measures the same changes.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Read {
    /// gilrs's XInput thread: a read every 10 ms.
    XInput,
    /// A backend that stamps each change, drained at 1 kHz.
    Stamped,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Sampling {
    Frame,
    Step,
    Anchored,
}

#[derive(Debug)]
struct Delays {
    /// Change to the first frame on screen whose steps used it, ms.
    screen: Vec<f64>,
    /// Change to the end of the first step that used it, ms: negative when
    /// the step covered time before the stick moved.
    step: Vec<f64>,
}

fn measure(frame_hz: f64, read: Read, sampling: Sampling) -> Delays {
    let mut rng = Rng(1821);
    let mut changes = Vec::with_capacity(CHANGES);
    let mut t = 0.5;
    for _ in 0..CHANGES {
        t += 0.040 + 0.120 * rng.next();
        changes.push(t);
    }
    let phase = 0.010 * rng.next();
    let learned: Vec<f64> = changes
        .iter()
        .map(|&c| match read {
            Read::XInput => phase + ((c - phase) / 0.010).ceil() * 0.010,
            Read::Stamped => (c / 0.001).ceil() * 0.001,
        })
        .collect();
    // The newest change the input path knew of at wall time `w`, plus one
    // (0: none yet)
    let known = |w: f64| learned.partition_point(|&l| l <= w);

    let period = 1.0 / frame_hz;
    let mut clock = GameClock::new();
    let mut tick = 0.0;
    let mut used = 0;
    let mut delays = Delays {
        screen: Vec::new(),
        step: Vec::new(),
    };
    while used < CHANGES {
        let next = (tick + period + 0.001 * (rng.next() - 0.5)).max(tick + 0.0005);
        clock.advance_wall(next - tick);
        tick = next;
        let steps = clock.pending_fixed_steps();
        // Game time at this tick, and where the first step's end lies on it
        let first_end = clock.total_time - clock.pending_fixed_ratio() * STEP + STEP;
        let polled = known(tick);
        for i in 0..steps {
            let end = first_end + i as f64 * STEP;
            let end_wall = tick - (clock.total_time - end);
            let reads = match sampling {
                Sampling::Frame => polled,
                Sampling::Step => known(end_wall),
                Sampling::Anchored => known(tick - (steps - 1 - i) as f64 * STEP),
            };
            while used < reads {
                delays.screen.push((tick + period - changes[used]) * 1000.0);
                delays.step.push((end_wall - changes[used]) * 1000.0);
                used += 1;
            }
            clock.consume_fixed_step();
        }
    }
    delays
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len() as f64
}

fn quantile(v: &[f64], q: f64) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    s[((s.len() - 1) as f64 * q).round() as usize]
}

#[test]
fn a_step_sampled_pad_reaches_the_screen_no_sooner() {
    println!(
        "frame Hz | read    | sampling | screen mean  p95   max | step mean   min   max | early"
    );
    for frame_hz in [30.0, 60.0, 144.0] {
        for read in [Read::XInput, Read::Stamped] {
            let mut screen_means = Vec::new();
            for sampling in [Sampling::Frame, Sampling::Step, Sampling::Anchored] {
                let d = measure(frame_hz, read, sampling);
                let early =
                    d.step.iter().filter(|&&s| s < 0.0).count() as f64 / d.step.len() as f64;
                println!(
                    "{frame_hz:>8} | {:<7} | {:<8} | {:>11.1} {:>5.1} {:>5.1} | {:>9.1} {:>5.1} {:>5.1} | {:>4.0}%",
                    format!("{read:?}"),
                    format!("{sampling:?}"),
                    mean(&d.screen),
                    quantile(&d.screen, 0.95),
                    quantile(&d.screen, 1.0),
                    mean(&d.step),
                    quantile(&d.step, 0.0),
                    quantile(&d.step, 1.0),
                    early * 100.0,
                );
                screen_means.push(mean(&d.screen));
                if sampling == Sampling::Step {
                    // No step reads ahead of the time it covers (anchored
                    // ones read up to the accumulator's remainder ahead)
                    assert!(
                        quantile(&d.step, 0.0) >= -1e-6,
                        "{frame_hz} {read:?} {sampling:?}"
                    );
                }
            }
            let [frame, step, anchored] = screen_means[..] else {
                unreachable!()
            };
            // Sampled at its own time, a step can only see a change later
            // than the tick did; anchored on the tick, the frame shows it
            // when the frame-sampled one does
            assert!(step >= frame, "{frame_hz} {read:?}: {step} < {frame}");
            assert!((anchored - frame).abs() < 1e-9, "{frame_hz} {read:?}");
        }
    }
}
