//! #1847's measurements: how often gilrs's XInput thread really reads, and
//! how much sooner the frame's own read sees a press.
//!
//! - `gilrs_s_read_cadence`: gilrs-core 0.6.7's XInput thread reads the pads
//!   and then sleeps 10 ms (`EVENT_THREAD_SLEEP_TIME`). This runs that loop's
//!   sleep on this machine and prints the spread of its periods, since Rust's
//!   `thread::sleep` on Windows may land a little past what it asks. With a
//!   pad it also prints the spacing of gilrs's own event stamps (the reads
//!   that found a change) while you hold a stick moving.
//! - `a_frame_read_sees_a_press_sooner`: needs a pad and a hand. For 15 s,
//!   press the A button again and again. A thread reads the pad about every
//!   millisecond to stamp each press; a 60 Hz loop stands in for the frame
//!   and, each frame, drains gilrs (today's path) and reads XInput itself
//!   (this issue's path). It prints the mean delay from a press to the frame
//!   that first knew of it, for each path.
//!
//! ```text
//! cargo test -p flint-runtime --features gamepad --test pad_cadence -- --ignored --nocapture
//! ```

#![cfg(feature = "gamepad")]

use std::time::{Duration, Instant};

fn spread(label: &str, ms: &mut [f64]) -> f64 {
    ms.sort_by(|a, b| a.total_cmp(b));
    let n = ms.len();
    let mean = ms.iter().sum::<f64>() / n as f64;
    let q = |p: f64| ms[((n - 1) as f64 * p).round() as usize];
    println!(
        "{label}: {n} samples, mean {mean:.3} ms, p5 {:.3}, p50 {:.3}, p95 {:.3}, max {:.3}",
        q(0.05),
        q(0.5),
        q(0.95),
        ms[n - 1]
    );
    mean
}

#[test]
#[ignore = "a measurement: two seconds of sleeping, and a pad if one is there"]
fn gilrs_s_read_cadence() {
    // The loop gilrs's thread runs: a read, then sleep(10 ms)
    let mut periods = Vec::new();
    let mut last = Instant::now();
    for _ in 0..200 {
        std::thread::sleep(Duration::from_millis(10));
        let now = Instant::now();
        periods.push((now - last).as_secs_f64() * 1000.0);
        last = now;
    }
    // A change at a random moment lands in a period with odds by its
    // length, and waits half of it on average: E[T^2] / 2 E[T]
    let squares = periods.iter().map(|t| t * t).sum::<f64>() / periods.len() as f64;
    let mean = spread("thread::sleep(10 ms) period", &mut periods);
    println!(
        "a change waits {:.2} ms on average for gilrs's next read",
        squares / (2.0 * mean)
    );

    let Ok(mut gilrs) = flint_runtime::pad::Gilrs::new() else {
        println!("no gamepad backend");
        return;
    };
    std::thread::sleep(Duration::from_millis(200));
    while gilrs.next_event().is_some() {}
    if gilrs.gamepads().next().is_none() {
        println!("no pad connected: gilrs's own stamps not measured");
        return;
    }
    println!("move a stick for 5 s...");
    let mut stamps = Vec::new();
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        while let Some(ev) = gilrs.next_event() {
            if !stamps.contains(&ev.time) {
                stamps.push(ev.time);
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut gaps: Vec<f64> = stamps
        .windows(2)
        .filter_map(|w| w[1].duration_since(w[0]).ok())
        .map(|d| d.as_secs_f64() * 1000.0)
        .filter(|&ms| ms < 30.0) // a pause in the movement isn't a read
        .collect();
    if gaps.len() > 10 {
        spread("gilrs's read-to-read stamps", &mut gaps);
    } else {
        println!("too few events ({}) to measure", stamps.len());
    }
}

#[cfg(windows)]
#[test]
#[ignore = "needs a pad and someone pressing A for 15 s"]
fn a_frame_read_sees_a_press_sooner() {
    use flint_runtime::pad::{Button, EventType, Gilrs};
    use flint_runtime::pad_read::XInput;
    use std::sync::{Arc, Mutex};

    const A: u16 = 0x1000;
    let xinput = XInput::load().expect("XInput");
    let mut gilrs = Gilrs::new().expect("a gamepad backend");
    std::thread::sleep(Duration::from_millis(200));
    while gilrs.next_event().is_some() {}
    let pad = gilrs
        .gamepads()
        .next()
        .map(|(id, _)| usize::from(id) as u32)
        .expect("a connected pad");

    // The stamps: about every millisecond, each press of A
    let presses: Arc<Mutex<Vec<Instant>>> = Arc::default();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stamper = {
        let presses = presses.clone();
        let stop = stop.clone();
        std::thread::spawn(move || {
            let xinput = XInput::load().expect("XInput");
            let mut down = false;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                if let Some(raw) = xinput.read(pad) {
                    let now = raw.buttons & A != 0;
                    if now && !down {
                        presses.lock().unwrap().push(Instant::now());
                    }
                    down = now;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        })
    };

    println!("press A again and again for 15 s...");
    let frame = Duration::from_secs_f64(1.0 / 60.0);
    let start = Instant::now();
    let mut gilrs_frames = Vec::new();
    let mut direct_frames = Vec::new();
    let mut direct_down = false;
    let mut cost = Vec::new();
    let mut next = start + frame;
    while next - start < Duration::from_secs(15) {
        while Instant::now() < next {
            std::thread::sleep(Duration::from_micros(200));
        }
        let now = Instant::now();
        while let Some(ev) = gilrs.next_event() {
            if matches!(ev.event, EventType::ButtonPressed(Button::South, _)) {
                gilrs_frames.push(now);
            }
        }
        let before = Instant::now();
        let raw = xinput.read(pad);
        cost.push(before.elapsed().as_secs_f64() * 1e6);
        let down = raw.is_some_and(|r| r.buttons & A != 0);
        if down && !direct_down {
            direct_frames.push(now);
        }
        direct_down = down;
        next += frame;
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    stamper.join().unwrap();
    let presses = presses.lock().unwrap().clone();

    // Each press against the first frame at or after it that knew of a press
    let delays = |frames: &[Instant]| -> (Vec<f64>, usize) {
        let mut out = Vec::new();
        let mut missed = 0;
        for (i, &p) in presses.iter().enumerate() {
            let until = presses.get(i + 1).copied();
            match frames
                .iter()
                .find(|&&f| f >= p && until.is_none_or(|u| f < u + frame))
            {
                Some(&f) => out.push((f - p).as_secs_f64() * 1000.0),
                None => missed += 1,
            }
        }
        (out, missed)
    };
    let (mut via_gilrs, missed_gilrs) = delays(&gilrs_frames);
    let (mut direct, missed_direct) = delays(&direct_frames);
    println!("{} presses stamped", presses.len());
    assert!(presses.len() >= 20, "press A more often");
    let g = spread("press to frame, gilrs's thread", &mut via_gilrs);
    let d = spread("press to frame, the frame's read", &mut direct);
    spread("the frame's XInputGetState, us", &mut cost);
    println!(
        "missed: gilrs {missed_gilrs}, frame read {missed_direct} (taps under a frame; \
         the player plays these from gilrs's report)"
    );
    println!("the frame's read is {:.2} ms sooner on average", g - d);
}
