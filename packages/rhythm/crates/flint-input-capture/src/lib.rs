//! High-rate gamepad capture for rhythm judgment.
//!
//! A dedicated thread reads the pads far above frame rate
//! (default 1 kHz), so pulse timing is resolved at millisecond granularity
//! instead of the player app's once-per-frame drain. Each event is stamped
//! via the shared [`ClockBridge`] with a **compensated suite sample**
//! (bridged clock sample minus the caller's total judgment offset — output
//! latency plus tap calibration), then sent over an `mpsc` channel as
//! flint-rhythm [`InputEvent`]s. Downstream code never touches gilrs; the
//! replay path constructs the identical stream from a file.
//!
//! Verb mapping (physical → chart verb space) is a [`VerbMap`] profile:
//! - `Prototype` (default, byte-identical to the pre-W2 behavior): left
//!   stick → `lean`, South button or the right trigger (R2) → `pulse`.
//! - `Full` (the World II surface, ADR 0030): left stick → `lean`; South →
//!   `pulse`; trigger analog depth → `pressure_l`/`pressure_r` streams with
//!   a rising-onset `press` event (depth is judged from the stream, never
//!   carried on the event); right stick → `sway`, plus a flick detector
//!   (quiet → hard deflection within a beat-scale instant) emitting `flick`
//!   with the gesture direction. R2 no longer emits plain `pulse` — dual
//!   emission would put a spurious event on every squeeze.
//! Charts never see buttons.
//!
//! A stamp is only as fine as the read under it. On Windows gilrs sits on
//! XInput and reads it on a thread of its own every 10 ms, so draining gilrs
//! here, however fast, stamped every change on that 10 ms grid. So on Windows
//! this thread reads XInput itself ([`xinput`], #1848), at its own rate, and
//! gilrs only names the pads. Elsewhere it drains gilrs as before.
//! [`measure_granularity`] reports both cadences from one stick sweep
//! instead of trusting either.
//!
//! On wasm32 the thread, its loop and the motor path compile out (a browser
//! has no threads to spawn), and [`spawn_with_rumble`] reports capture as
//! unavailable. The verb maps, deadzone and rumble scheduling still build, so
//! the loop's helpers go unused there.
//!
//! Without the `gamepad` feature (#221) the same goes natively: [`pad`] is a
//! stand-in that never finds a backend, so capture, the granularity probe
//! and the rumble spike each fail at their start, and nothing links libudev.
//!
//! [`pad`] is flint-runtime's (#748): the ordinary gamepad path and a
//! script's general `rumble()` live there, and this crate is the rhythm
//! layer's alone.

#![cfg_attr(
    any(target_arch = "wasm32", not(feature = "gamepad")),
    allow(dead_code, unused_imports)
)]

pub use flint_runtime::pad;
pub mod rumble;
pub mod xinput;

use flint_music::clock_bridge::ClockBridge;
use flint_rhythm::input_stream::{
    InputEvent, LeanSample, PressureSample, PressureSide, PulseEvent, SwaySample,
};
use pad::{Axis, Button, Gilrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use web_time::{Instant, SystemTime};
use xinput::{PadChange, XInputReader};

/// Which physical→verb mapping the capture thread speaks (ADR 0030).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VerbMap {
    /// Pre-W2 behavior, byte for byte: lean + plain pulse (South or R2).
    #[default]
    Prototype,
    /// The full schema-v0 verb space: lean, sway, pressure streams,
    /// press onsets, flick gestures; South is the only plain pulse.
    Full,
}

impl VerbMap {
    /// `prototype` | `full` (the `--input-map` / `input_map` vocabulary).
    pub fn parse(text: &str) -> flint_core::Result<Self> {
        match text {
            "prototype" => Ok(Self::Prototype),
            "full" => Ok(Self::Full),
            other => Err(flint_core::FlintError::ValidationError(format!(
                "unknown input map `{other}` (expected `prototype` or `full`)"
            ))),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Prototype => "prototype",
            Self::Full => "full",
        }
    }

    /// Human-readable control summary for startup diagnostics (one wording
    /// for every front end).
    pub fn description(self) -> &'static str {
        match self {
            Self::Prototype => "left stick = lean, South/RT = pulse",
            Self::Full => {
                "full map: L-stick = lean, R-stick = sway/flick, \
                 triggers = pressure/press, South = pulse"
            }
        }
    }
}

/// Flick detector shape (Full map): the stick must sit quiet, then cross
/// hard deflection within the gesture window; direction is the normalized
/// stick at the crossing. Wall-clock here is capture-side hardware gesture
/// detection, not gameplay state — replays carry the emitted events.
const FLICK_ARM_MAG: f64 = 0.4;
const FLICK_FIRE_MAG: f64 = 0.85;
const FLICK_WINDOW_MS: f64 = 100.0;
const FLICK_REFRACTORY_MS: f64 = 150.0;
/// Press onset fires crossing this trigger depth rising; re-arms below the
/// release level (hysteresis so a trembling trigger is one press).
const PRESS_ONSET: f64 = 0.2;
const PRESS_REARM: f64 = 0.1;

#[derive(Debug, Clone, Copy)]
pub struct CaptureConfig {
    /// Poll frequency of the capture thread.
    pub poll_hz: u32,
    /// Radial stick deadzone in [0, 1); input is rescaled so the deadzone
    /// edge maps to 0 and full deflection stays 1.
    pub deadzone: f64,
    /// Total judgment offset in samples (measured output latency plus tap
    /// calibration), subtracted from every bridged timestamp so events carry
    /// the musical moment the player was responding to.
    pub offset_samples: i64,
    /// Physical→verb mapping profile.
    pub verb_map: VerbMap,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            poll_hz: 1000,
            deadzone: 0.12,
            offset_samples: 0,
            verb_map: VerbMap::Prototype,
        }
    }
}

/// Owns the capture thread; dropping (or calling [`CaptureHandle::stop`])
/// stops it. The paired receiver yields events in nondecreasing sample
/// order (one producer, monotonic stamping).
pub struct CaptureHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl CaptureHandle {
    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

/// Spawn the capture thread. Returns `Err` if no gamepad backend is
/// available (headless/CI — the caller decides whether that is fatal).
/// Events observed before the bridge warms up are dropped with a warning.
pub fn spawn(
    bridge: ClockBridge,
    cfg: CaptureConfig,
) -> flint_core::Result<(CaptureHandle, mpsc::Receiver<InputEvent>)> {
    let (handle, rx, _rumble) = spawn_with_rumble(bridge, cfg)?;
    Ok((handle, rx))
}

/// [`spawn`], plus a command channel into the thread's rumble engine
/// (ADR 0026): scheduled motor bursts fire at bridged-clock samples with
/// ~1 ms resolution, directly via XInput (ADR 0025 — the gilrs ff server's
/// 50 ms tick is bypassed). With no ff-capable pad the channel accepts
/// commands and warns once; input capture is unaffected.
///
/// On wasm32 there is no thread to spawn, so this is always `Err` and a
/// session plays without high-rate capture (see [`attach_session_input`]).
#[cfg(not(all(feature = "gamepad", not(target_arch = "wasm32"))))]
pub fn spawn_with_rumble(
    _bridge: ClockBridge,
    _cfg: CaptureConfig,
) -> flint_core::Result<(
    CaptureHandle,
    mpsc::Receiver<InputEvent>,
    mpsc::Sender<rumble::RumbleCommand>,
)> {
    let why = if cfg!(target_arch = "wasm32") {
        "the 1 kHz capture thread is native only; a browser has no threads to spawn"
    } else {
        "gamepad backend unavailable: built without the `gamepad` feature"
    };
    Err(flint_core::FlintError::InputError(why.into()))
}

#[cfg(all(feature = "gamepad", not(target_arch = "wasm32")))]
pub fn spawn_with_rumble(
    bridge: ClockBridge,
    cfg: CaptureConfig,
) -> flint_core::Result<(
    CaptureHandle,
    mpsc::Receiver<InputEvent>,
    mpsc::Sender<rumble::RumbleCommand>,
)> {
    // Probe for a backend on the caller's thread so failure is synchronous;
    // the thread creates its own instance (Gilrs is not Send on all
    // platforms and must live where it is polled).
    Gilrs::new().map_err(|e| {
        flint_core::FlintError::InputError(format!("gamepad backend unavailable: {e}"))
    })?;

    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let (rumble_tx, rumble_rx) = mpsc::channel();
    let thread_stop = stop.clone();
    let join = std::thread::Builder::new()
        .name("flint-input-capture".into())
        .spawn(move || capture_loop(bridge, cfg, thread_stop, tx, rumble_rx))
        .map_err(|e| flint_core::FlintError::InputError(format!("spawn capture thread: {e}")))?;

    Ok((
        CaptureHandle {
            stop,
            join: Some(join),
        },
        rx,
        rumble_tx,
    ))
}

/// The live-session bring-up shared by every front end (CLI harness and
/// player): spawn capture with rumble, announce the verb map, surface the
/// zero-devices condition loudly (ADR 0011's silent-failure lesson — this
/// warning exists because a dead pad once read as a design failure), attach
/// the event stream, and wire the haptic sink when the session's config is
/// active. Capture failure is non-fatal: the session plays without input.
///
/// Returns notice lines; the front end prints them through its own
/// sink/prefix (CLI bare, player `[music] `-prefixed). Lines never embed
/// newlines so prefixes apply cleanly.
pub fn attach_session_input(
    session: &mut flint_rhythm::chart_session::ChartSession,
    verb_map: VerbMap,
    offset_samples: i64,
) -> Vec<String> {
    let mut notices = Vec::new();
    match spawn_with_rumble(
        session.bridge(),
        CaptureConfig {
            offset_samples,
            verb_map,
            ..Default::default()
        },
    ) {
        Ok((handle, rx, rumble_tx)) => {
            notices.push(format!(
                "gamepad capture running ({})",
                verb_map.description()
            ));
            // The backend can be alive with zero devices (ADR 0011's silent
            // failure — e.g. a mapper presenting the pad as keyboard/mouse).
            // Make that loud BEFORE the session.
            match connected_gamepads() {
                Ok(pads) if pads.is_empty() => {
                    notices.push(
                        "*** WARNING: NO GAMEPADS VISIBLE — the session will receive no input."
                            .to_string(),
                    );
                    notices.push(
                        "*** On Windows only XInput-class devices are seen; check the \
                         controller/mapper mode (e.g. Legion Space)."
                            .to_string(),
                    );
                }
                Ok(pads) => notices.push(format!("gamepad(s): {}", pads.join(", "))),
                Err(_) => {}
            }
            session.set_input(rx, Box::new(handle));
            // Haptics (ADR 0026): the session's decision layer feeds the
            // capture thread's rumble engine through this sink. Inert
            // config = no sink, no driver evaluation, no motor writes.
            if session.haptics_active() {
                notices.push(
                    "haptics: rumble armed (entrainment tick/thump; reload applies)".to_string(),
                );
                session.set_haptic_sink(rumble::haptic_sink(rumble_tx));
            }
        }
        Err(e) => {
            notices.push(format!(
                "gamepad capture unavailable ({e}); playing without input"
            ));
        }
    }
    notices
}

/// Names of gamepads the backend can currently see. Empty means events will
/// never arrive — on Windows this usually indicates a backend/device mismatch
/// (XInput backend + DirectInput-only pad), worth surfacing before a session.
pub fn connected_gamepads() -> flint_core::Result<Vec<String>> {
    let gilrs = Gilrs::new().map_err(|e| {
        flint_core::FlintError::InputError(format!("gamepad backend unavailable: {e}"))
    })?;
    Ok(gilrs
        .gamepads()
        .map(|(_, g)| format!("{} ({:?})", g.name(), g.power_info()))
        .collect())
}

#[cfg(all(feature = "gamepad", not(target_arch = "wasm32")))]
fn capture_loop(
    bridge: ClockBridge,
    cfg: CaptureConfig,
    stop: Arc<AtomicBool>,
    tx: mpsc::Sender<InputEvent>,
    rumble_rx: mpsc::Receiver<rumble::RumbleCommand>,
) {
    let mut gilrs = match Gilrs::new() {
        Ok(g) => g,
        Err(e) => {
            tracing::error!("capture thread lost gamepad backend: {e}");
            return;
        }
    };
    // The motors are driven from this thread too (ADR 0025: direct XInput
    // writes, ~11 µs median — nowhere near the 1 ms poll budget). Absent
    // hardware degrades to a warning; input capture never depends on it.
    let mut ff = rumble::ff_device_or_warn();
    let mut engine = rumble::RumbleEngine::new();
    // Every exit path below must leave the motors silent: XInput holds the
    // last written state until someone overwrites it.
    let quiet = |engine: &mut rumble::RumbleEngine, ff: &mut Option<gilrs_core::FfDevice>| {
        let (s, w) = engine.silence();
        if let Some(dev) = ff {
            dev.set_ff_state(s, w, Duration::ZERO);
        }
    };
    let pads: Vec<_> = gilrs
        .gamepads()
        .map(|(_, g)| g.name().to_string())
        .collect();
    if pads.is_empty() {
        tracing::warn!(
            "no gamepads visible to the input backend — capture will be silent \
             (on Windows the XInput backend only sees XInput-class devices)"
        );
    } else {
        tracing::info!("capturing from: {}", pads.join(", "));
    }
    // On Windows the pads are read here, at this loop's rate, not on gilrs's
    // 10 ms XInput thread (#1848); gilrs stays for the names above and the
    // other platforms. A failed load falls back to gilrs.
    let mut direct = open_direct_read();
    let mut changes: Vec<PadChange> = Vec::new();
    let period = Duration::from_secs_f64(1.0 / cfg.poll_hz.max(1) as f64);
    let (mut raw_x, mut raw_y) = (0.0f64, 0.0f64);
    let mut warned_cold = false;
    let mut last_sample = i64::MIN;
    // Full-map state (inert under Prototype).
    let full = cfg.verb_map == VerbMap::Full;
    let (mut sway_x, mut sway_y) = (0.0f64, 0.0f64);
    let mut trig = [0.0f64; 2]; // [left, right]
    let mut press_armed = [true; 2];
    let mut flick_rise_at: Option<Instant> = None;
    let mut flick_quiet = true;
    let mut flick_last_fire: Option<Instant> = None;

    while !stop.load(Ordering::Relaxed) {
        // Rumble first: commands drain and fire at this loop's 1 kHz cadence
        // against the same bridged clock the input stamps use.
        while let Ok(cmd) = rumble_rx.try_recv() {
            engine.push(cmd);
        }
        if let Some(now) = bridge.sample_at(Instant::now()) {
            if let Some((s, w)) = engine.tick(now) {
                if let Some(dev) = ff.as_mut() {
                    dev.set_ff_state(s, w, Duration::ZERO);
                }
            }
        }

        let mut lean_dirty = false;
        let mut sway_dirty = false;
        let mut pressure_dirty = [false; 2];
        let mut pulses = 0u32;
        let mut presses = 0u32;
        changes.clear();
        read_pads(&mut gilrs, direct.as_mut(), &mut changes);
        for &change in &changes {
            match change {
                PadChange::Axis(Axis::LeftStickX, v) => {
                    raw_x = v as f64;
                    lean_dirty = true;
                }
                PadChange::Axis(Axis::LeftStickY, v) => {
                    raw_y = v as f64;
                    lean_dirty = true;
                }
                PadChange::Axis(Axis::RightStickX, v) if full => {
                    sway_x = v as f64;
                    sway_dirty = true;
                }
                PadChange::Axis(Axis::RightStickY, v) if full => {
                    sway_y = v as f64;
                    sway_dirty = true;
                }
                PadChange::Pressed(Button::South) => {
                    pulses += 1;
                }
                // R2's plain-pulse role is Prototype-only; under Full the
                // triggers speak pressure + press (dual emission would make
                // every squeeze spurious somewhere).
                PadChange::Pressed(Button::RightTrigger2) if !full => {
                    pulses += 1;
                }
                PadChange::Value(side @ (Button::LeftTrigger2 | Button::RightTrigger2), v)
                    if full =>
                {
                    let slot = if side == Button::LeftTrigger2 { 0 } else { 1 };
                    trig[slot] = (v as f64).clamp(0.0, 1.0);
                    pressure_dirty[slot] = true;
                    if press_armed[slot] && trig[slot] >= PRESS_ONSET {
                        press_armed[slot] = false;
                        presses += 1;
                    } else if !press_armed[slot] && trig[slot] <= PRESS_REARM {
                        press_armed[slot] = true;
                    }
                }
                _ => {}
            }
        }

        // Flick detection on the drained right-stick state: quiet → hard
        // deflection inside the gesture window, one shot per rise.
        let mut flick_dir: Option<[f64; 2]> = None;
        if full {
            let mag = (sway_x * sway_x + sway_y * sway_y).sqrt();
            if mag < FLICK_ARM_MAG {
                flick_quiet = true;
                flick_rise_at = None;
            } else {
                let now = Instant::now();
                if flick_quiet {
                    flick_quiet = false;
                    flick_rise_at = Some(now);
                }
                if mag >= FLICK_FIRE_MAG {
                    let in_window = flick_rise_at
                        .map(|t0| now.duration_since(t0).as_secs_f64() * 1000.0 <= FLICK_WINDOW_MS)
                        .unwrap_or(false);
                    let refractory_ok = flick_last_fire
                        .map(|t| {
                            now.duration_since(t).as_secs_f64() * 1000.0 >= FLICK_REFRACTORY_MS
                        })
                        .unwrap_or(true);
                    if in_window && refractory_ok {
                        flick_dir = Some([sway_x / mag, sway_y / mag]);
                        flick_last_fire = Some(now);
                    }
                    flick_rise_at = None; // one shot per rise either way
                }
            }
        }

        let any_discrete = pulses > 0 || presses > 0 || flick_dir.is_some();
        let any_continuous = lean_dirty || sway_dirty || pressure_dirty.iter().any(|d| *d);
        if any_discrete || any_continuous {
            match bridge.sample_at(Instant::now()) {
                Some(clock_sample) => {
                    // Monotonic guard: a bridge refit can step the mapping
                    // backwards by a hair; judgment requires nondecreasing.
                    let sample = (clock_sample - cfg.offset_samples).max(last_sample);
                    last_sample = sample;
                    let send = |ev: InputEvent| tx.send(ev).is_ok();
                    let mut alive = true;
                    if lean_dirty {
                        let (x, y) = apply_deadzone(raw_x, raw_y, cfg.deadzone);
                        alive &= send(InputEvent::Lean(LeanSample { sample, x, y }));
                    }
                    if alive && sway_dirty {
                        let (x, y) = apply_deadzone(sway_x, sway_y, cfg.deadzone);
                        alive &= send(InputEvent::Sway(SwaySample { sample, x, y }));
                    }
                    for (slot, side) in [(0, PressureSide::Left), (1, PressureSide::Right)] {
                        if alive && pressure_dirty[slot] {
                            alive &= send(InputEvent::Pressure(PressureSample {
                                sample,
                                side,
                                value: trig[slot],
                            }));
                        }
                    }
                    for _ in 0..presses {
                        if !alive {
                            break;
                        }
                        alive &= send(InputEvent::Pulse(PulseEvent {
                            sample,
                            kind: "press".into(),
                            direction: None,
                        }));
                    }
                    if alive {
                        if let Some(direction) = flick_dir {
                            alive &= send(InputEvent::Pulse(PulseEvent {
                                sample,
                                kind: "flick".into(),
                                direction: Some(direction),
                            }));
                        }
                    }
                    for _ in 0..pulses {
                        if !alive {
                            break;
                        }
                        alive &= send(InputEvent::Pulse(PulseEvent {
                            sample,
                            kind: "pulse".into(),
                            direction: None,
                        }));
                    }
                    if !alive {
                        quiet(&mut engine, &mut ff);
                        return; // receiver gone; session over
                    }
                }
                None => {
                    if !warned_cold {
                        warned_cold = true;
                        tracing::warn!("input before clock bridge warm-up dropped (pre-roll)");
                    }
                }
            }
        }

        std::thread::sleep(period);
    }
    // Stop-flag exit (CaptureHandle::stop / drop): motors off before join()
    // returns, so teardown order (input guard first, audio after) never
    // leaves a buzzing pad behind.
    let s = engine.stats();
    tracing::info!(
        "rumble evidence: {} command(s) in, {} burst(s) fired, {} dropped late, {} motor write(s), device {}",
        s.commands,
        s.fired,
        s.dropped_late,
        s.writes,
        if ff.is_some() { "present" } else { "ABSENT" }
    );
    quiet(&mut engine, &mut ff);
}

/// The direct read where there is one (XInput, on Windows), else `None` and
/// the capture reads gilrs.
fn open_direct_read() -> Option<XInputReader> {
    match XInputReader::open() {
        Ok(reader) => {
            tracing::info!("reading pads through XInput at the capture's rate");
            Some(reader)
        }
        Err(e) => {
            if cfg!(windows) {
                tracing::warn!("direct XInput read unavailable ({e}); reading gilrs");
            }
            None
        }
    }
}

/// This read's changes, from the direct read when there is one, else from
/// gilrs. With a direct read gilrs's events are drained and dropped, so its
/// channel doesn't grow and no change is counted twice.
fn read_pads(gilrs: &mut Gilrs, direct: Option<&mut XInputReader>, out: &mut Vec<PadChange>) {
    match direct {
        Some(reader) => {
            while gilrs.next_event().is_some() {}
            reader.read(out);
        }
        None => {
            while let Some(ev) = gilrs.next_event() {
                out.extend(PadChange::from_gilrs(ev.event));
            }
        }
    }
}

/// Radial deadzone with rescaling: below `dz` is neutral; above, magnitude
/// is remapped so the deadzone edge is 0 and full deflection stays 1.
pub fn apply_deadzone(x: f64, y: f64, dz: f64) -> (f64, f64) {
    let mag = (x * x + y * y).sqrt();
    if mag <= dz || dz >= 1.0 {
        return (0.0, 0.0);
    }
    let scale = ((mag - dz) / (1.0 - dz)).min(1.0) / mag;
    (x * scale, y * scale)
}

/// One bucket of an inter-event-interval histogram.
#[derive(Debug, Clone, Copy)]
pub struct DeltaBucket {
    pub upper_ms: f64,
    pub count: u64,
}

/// The D1 spike's answer: how finely this machine's input path actually
/// resolves time, measured two ways from one stick sweep. `receipt` is the
/// capture's own cadence: the time between the reads of this loop that saw
/// a change, each of which the capture stamps once. `driver` is gilrs's:
/// the time between its reads, from its events' own timestamps. With a
/// direct read ([`source`](Self::source) `xinput`) the two differ, and
/// `driver` is what the capture stamped on before #1848.
#[derive(Debug, Clone)]
pub struct GranularityReport {
    pub duration_s: f64,
    pub poll_hz: u32,
    /// Who the capture reads: `xinput` (Windows, #1848) or `gilrs`.
    pub source: &'static str,
    /// Changes the capture's source read.
    pub events: u64,
    /// Axis and button events gilrs reported.
    pub driver_events: u64,
    pub receipt_deltas: Vec<DeltaBucket>,
    pub driver_deltas: Vec<DeltaBucket>,
    pub receipt_median_ms: f64,
    pub driver_median_ms: f64,
}

const BUCKET_EDGES_MS: [f64; 8] = [0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 33.0, f64::INFINITY];

/// gilrs's events closer together than this came from one of its reads (it
/// stamps each as it sends it, microseconds apart), so they are one read.
const ONE_READ_MS: f64 = 0.5;

/// Read the pads at `poll_hz` for `duration`, as the capture thread reads
/// them, while the operator sweeps the stick, and record both cadences
/// ([`GranularityReport`]). Blocking; run on a spare thread or a dedicated
/// CLI mode.
#[cfg(not(target_arch = "wasm32"))]
pub fn measure_granularity(
    duration: Duration,
    poll_hz: u32,
) -> flint_core::Result<GranularityReport> {
    let mut gilrs = Gilrs::new().map_err(|e| {
        flint_core::FlintError::InputError(format!("gamepad backend unavailable: {e}"))
    })?;
    let mut direct = XInputReader::open().ok();
    let period = Duration::from_secs_f64(1.0 / poll_hz.max(1) as f64);
    let start = Instant::now();
    let mut receipt: Vec<f64> = Vec::new();
    let mut driver: Vec<f64> = Vec::new();
    let mut last_receipt: Option<Instant> = None;
    let mut last_driver: Option<SystemTime> = None;
    let mut events = 0u64;
    let mut driver_events = 0u64;
    let mut changes: Vec<PadChange> = Vec::new();

    while start.elapsed() < duration {
        changes.clear();
        while let Some(ev) = gilrs.next_event() {
            // `ButtonChanged` included since W2: the trigger analog stream's
            // cadence is what press/pressure judging rides on.
            let Some(change) = PadChange::from_gilrs(ev.event) else {
                continue;
            };
            driver_events += 1;
            if direct.is_none() {
                changes.push(change);
            }
            if let Some(prev) = last_driver.replace(ev.time) {
                if let Ok(d) = ev.time.duration_since(prev) {
                    let ms = d.as_secs_f64() * 1000.0;
                    if ms >= ONE_READ_MS {
                        driver.push(ms);
                    }
                }
            }
        }
        if let Some(reader) = direct.as_mut() {
            reader.read(&mut changes);
        }
        if !changes.is_empty() {
            events += changes.len() as u64;
            let now = Instant::now();
            if let Some(prev) = last_receipt.replace(now) {
                receipt.push(now.duration_since(prev).as_secs_f64() * 1000.0);
            }
        }
        std::thread::sleep(period);
    }

    Ok(GranularityReport {
        duration_s: duration.as_secs_f64(),
        poll_hz,
        source: if direct.is_some() { "xinput" } else { "gilrs" },
        events,
        driver_events,
        receipt_median_ms: median(&mut receipt.clone()),
        driver_median_ms: median(&mut driver.clone()),
        receipt_deltas: bucketize(&receipt),
        driver_deltas: bucketize(&driver),
    })
}

impl GranularityReport {
    /// Serialize as the TOML committed to `logs/latency/`.
    pub fn to_toml(&self) -> String {
        let mut out = String::new();
        out.push_str("# Input-path granularity spike (flint-input-capture)\n");
        out.push_str("[run]\n");
        out.push_str(&format!("duration_s = {}\n", self.duration_s));
        out.push_str(&format!("poll_hz = {}\n", self.poll_hz));
        out.push_str(&format!("source = \"{}\"\n", self.source));
        out.push_str(&format!("events = {}\n", self.events));
        out.push_str(&format!("driver_events = {}\n", self.driver_events));
        out.push_str(&format!(
            "receipt_median_ms = {}\n",
            fmt(self.receipt_median_ms)
        ));
        out.push_str(&format!(
            "driver_median_ms = {}\n",
            fmt(self.driver_median_ms)
        ));
        for (name, buckets) in [
            ("receipt_deltas", &self.receipt_deltas),
            ("driver_deltas", &self.driver_deltas),
        ] {
            out.push_str(&format!("\n[{name}]\n"));
            for b in buckets.iter() {
                let label = if b.upper_ms.is_finite() {
                    format!("le_{}", b.upper_ms.to_string().replace('.', "_"))
                } else {
                    "over".into()
                };
                out.push_str(&format!("{label} = {}\n", b.count));
            }
        }
        out
    }
}

fn fmt(v: f64) -> String {
    if v.is_finite() {
        format!("{v:.3}")
    } else {
        "nan".into()
    }
}

fn median(vals: &mut [f64]) -> f64 {
    if vals.is_empty() {
        return f64::NAN;
    }
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap());
    vals[vals.len() / 2]
}

fn bucketize(deltas: &[f64]) -> Vec<DeltaBucket> {
    BUCKET_EDGES_MS
        .iter()
        .map(|&upper_ms| DeltaBucket {
            upper_ms,
            count: deltas
                .iter()
                .filter(|&&d| {
                    let lower = BUCKET_EDGES_MS
                        .iter()
                        .take_while(|&&e| e < upper_ms)
                        .last()
                        .copied()
                        .unwrap_or(0.0);
                    d > lower && d <= upper_ms
                })
                .count() as u64,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadzone_neutral_inside_and_rescaled_outside() {
        assert_eq!(apply_deadzone(0.05, -0.05, 0.12), (0.0, 0.0));
        // Just past the edge: tiny but nonzero, same direction.
        let (x, y) = apply_deadzone(0.2, 0.0, 0.12);
        assert!(x > 0.0 && x < 0.12 && y == 0.0);
        // Full deflection stays full.
        let (x, _) = apply_deadzone(1.0, 0.0, 0.12);
        assert!((x - 1.0).abs() < 1e-12);
        // Diagonal full deflection is clamped to unit magnitude.
        let (x, y) = apply_deadzone(1.0, 1.0, 0.12);
        assert!((x * x + y * y).sqrt() <= 1.0 + 1e-12);
    }

    #[test]
    fn bucketize_partitions_all_deltas() {
        let deltas = [0.3, 0.9, 1.5, 3.0, 7.0, 15.0, 30.0, 100.0];
        let buckets = bucketize(&deltas);
        let total: u64 = buckets.iter().map(|b| b.count).sum();
        assert_eq!(total, deltas.len() as u64);
    }
}
