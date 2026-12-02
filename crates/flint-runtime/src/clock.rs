//! Game clock with fixed-timestep accumulator

use web_time::Instant;

/// The longest step a frame takes, in seconds.
const MAX_DELTA: f64 = 0.25;
/// How far paced game time may run ahead of the wall clock, in seconds.
const MAX_LEAD: f64 = 0.1;
/// Weight of each frame in the running mean of the raw frame time.
const MEAN_WEIGHT: f64 = 1.0 / 32.0;
/// How far under a whole number of fixed steps the accumulator may be and
/// still hold them, in seconds (#1653). Frames summed in floating point
/// land a hair off a step boundary they reach exactly: 864 frames of
/// 1/144 s are 6.0 s, but their sum can be a few ulps short of 360 steps,
/// which left step 360 to the next frame. A nanosecond is far over the sum's
/// error and far under any frame.
const STEP_EPSILON: f64 = 1e-9;

/// Tracks game time and provides a fixed-timestep accumulator for physics updates
pub struct GameClock {
    /// Total elapsed game time in seconds
    pub total_time: f64,
    /// Time since last frame in seconds
    pub delta_time: f64,
    /// Fixed timestep interval (default: 1/60 second)
    pub fixed_timestep: f64,
    /// When set, every frame advances by exactly this many seconds instead
    /// of the wall time since the last tick (offline capture: a frame that
    /// takes 80 ms to render and save still moves the game 1/30 s).
    pub frame_step: Option<f64>,
    /// Wall time since the last tick, before pacing and the clamp. Equal
    /// to the wall time even when `delta_time` is paced or `frame_step`ped.
    pub raw_delta_time: f64,
    /// Game seconds per real second (1.0 = normal, 0.25 = slow motion).
    /// Scales `delta_time`, so scripts, physics, particles and animation
    /// slow together; `raw_delta_time` stays on the wall clock.
    pub time_scale: f64,
    /// Vsync pacing: the display's refresh period, when frames are
    /// presented one a vblank (Fifo). See [`GameClock::set_vsync_period`].
    vsync_period: Option<f64>,
    /// What pacing made of the last tick's wall time, before the clamp and
    /// `time_scale`; `None` when the clock didn't pace it. See
    /// [`GameClock::paced_delta_time`].
    paced: Option<f64>,
    /// Wall time not yet handed out as `delta_time` (negative: handed out
    /// ahead of the wall clock).
    pace_debt: f64,
    /// Running mean of the raw frame time, about half a second deep.
    raw_mean: f64,
    /// Accumulated time for fixed-step consumption
    accumulator: f64,
    /// Last tick instant
    last_instant: Instant,
    /// Whether this is the first tick
    first_tick: bool,
}

impl Default for GameClock {
    fn default() -> Self {
        Self {
            total_time: 0.0,
            delta_time: 0.0,
            fixed_timestep: 1.0 / 60.0,
            frame_step: None,
            raw_delta_time: 0.0,
            time_scale: 1.0,
            vsync_period: None,
            paced: None,
            pace_debt: 0.0,
            raw_mean: 0.0,
            accumulator: 0.0,
            last_instant: Instant::now(),
            first_tick: true,
        }
    }
}

impl GameClock {
    /// Create a new game clock with default 60Hz fixed timestep
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a game clock with a custom fixed timestep
    pub fn with_fixed_timestep(hz: f64) -> Self {
        Self {
            fixed_timestep: 1.0 / hz,
            ..Self::default()
        }
    }

    /// Forget the wall time since the last tick, so the next one steps
    /// nothing rather than the whole gap. For time the game was held through
    /// on purpose (the web page's turn-your-phone prompt, FlintKart#27): without it
    /// the first frame back would leap `MAX_DELTA`.
    pub fn resync(&mut self) {
        self.first_tick = true;
        self.pace_debt = 0.0;
    }

    /// The wall clock starts again from now, without stepping the next
    /// tick nothing: for a host that ran frames of its own on
    /// [`advance_by`](Self::advance_by) before its first wall-clock frame
    /// (a scene's prewarm, #1760). The next tick steps the wall time since
    /// this call, or `frame_step` when one is set.
    pub fn restart_wall(&mut self) {
        self.first_tick = false;
        self.last_instant = Instant::now();
        self.pace_debt = 0.0;
    }

    /// Advance the clock. Call once per frame.
    pub fn tick(&mut self) {
        let now = Instant::now();

        if self.first_tick {
            self.first_tick = false;
            self.last_instant = now;
            self.delta_time = 0.0;
            self.paced = None;
            return;
        }

        let raw = now.duration_since(self.last_instant).as_secs_f64();
        self.last_instant = now;
        self.advance(raw);
    }

    /// One frame of exactly `dt` game seconds, for a host with no wall
    /// clock (a capture stepping on its own fixed step, #725): no pacing
    /// and no clamp, scaled by `time_scale`, and the fixed steps accumulate
    /// as a tick's do.
    pub fn advance_by(&mut self, dt: f64) {
        self.first_tick = false;
        self.paced = None;
        self.raw_delta_time = dt;
        self.delta_time = dt * self.time_scale;
        self.total_time += self.delta_time;
        self.accumulator += self.delta_time;
    }

    /// One frame of `raw` wall seconds the caller measured itself, paced,
    /// clamped and accumulated as [`tick`](Self::tick) would: for a host
    /// that times its frames on its own clock and wants them judged by how
    /// long they stood on screen (the scene viewer's F2 graph, #1110).
    pub fn advance_wall(&mut self, raw: f64) {
        self.first_tick = false;
        self.advance(raw);
    }

    /// One frame of `raw` wall seconds: pace it, clamp it, accumulate it.
    fn advance(&mut self, raw: f64) {
        self.raw_delta_time = raw;
        let elapsed = match self.frame_step {
            Some(step) => step,
            None => self.pace(raw),
        };
        self.paced = (self.frame_step.is_none() && self.vsync_period.is_some()).then_some(elapsed);

        // Clamp to avoid spiral of death (max 250ms frame time)
        self.delta_time = elapsed.min(MAX_DELTA) * self.time_scale;
        self.total_time += self.delta_time;
        self.accumulator += self.delta_time;
    }

    /// Pace frames to the display's refresh. `None` (the default) steps by
    /// the wall time between ticks.
    ///
    /// With vsync (Fifo) every presented frame is on screen for a whole
    /// number of refreshes, but the CPU can be let through in bursts: on a
    /// hybrid-GPU laptop, frames came 6 ms, 6 ms, 6 ms, then 45 ms apart at a
    /// 60 Hz mean. Stepping the game by those makes each shown frame move
    /// 6, 6, 6, then 45 ms of game time, which is judder. Paced, each frame
    /// steps a whole number of refresh periods, as many as keep game time
    /// on the wall clock, and at least one. Game time may run up to
    /// `MAX_LEAD` ahead of the wall clock inside a burst; a stall longer
    /// than `MAX_DELTA` passes through as it would unpaced. If frames come
    /// faster on average than this refresh (the wrong monitor, or not
    /// vsynced after all), the raw time is used.
    pub fn set_vsync_period(&mut self, period: Option<f64>) {
        self.vsync_period = period.filter(|p| p.is_finite() && *p > 0.0);
        self.pace_debt = 0.0;
        // Paced until the frames show they come faster than this.
        if let Some(period) = self.vsync_period {
            self.raw_mean = period;
        }
    }

    /// The last tick's wall time as pacing handed it out, in seconds:
    /// whole refresh periods, before the 250 ms clamp and `time_scale`.
    /// How long the frame stood on screen, which is what a hitch is judged
    /// by (#1076): Fifo's 6, 6, 6, 45 ms bursts read 16.7 ms each here.
    /// `None` when the clock isn't pacing (no vsync period, `frame_step`,
    /// [`advance_by`](Self::advance_by)) or the tick stepped nothing (the
    /// first, or the first after a [`resync`](Self::resync)).
    pub fn paced_delta_time(&self) -> Option<f64> {
        self.paced
    }

    /// The refresh period frames are paced to, if any.
    pub fn vsync_period(&self) -> Option<f64> {
        self.vsync_period
    }

    fn pace(&mut self, raw: f64) -> f64 {
        self.raw_mean = if self.raw_mean > 0.0 {
            self.raw_mean + (raw - self.raw_mean) * MEAN_WEIGHT
        } else {
            raw
        };
        let Some(period) = self.vsync_period else {
            return raw;
        };
        self.pace_debt += raw;
        if self.raw_mean < period * 0.9 || self.pace_debt > MAX_DELTA {
            self.pace_debt = 0.0;
            return raw;
        }
        let refreshes = (self.pace_debt / period).round().max(1.0);
        let dt = refreshes * period;
        self.pace_debt = (self.pace_debt - dt).max(-MAX_LEAD);
        dt
    }

    /// The accumulator as the steps read it: a value within
    /// [`STEP_EPSILON`] under a whole number of steps is that number.
    fn due(&self) -> f64 {
        if self.fixed_timestep <= 0.0 {
            return self.accumulator;
        }
        let whole = (self.accumulator / self.fixed_timestep).ceil() * self.fixed_timestep;
        if whole - self.accumulator < STEP_EPSILON {
            whole
        } else {
            self.accumulator
        }
    }

    /// Returns true if there's enough accumulated time for a fixed update
    /// step, a frame that ends on a step boundary included however its sum
    /// rounded (#1653)
    pub fn should_fixed_update(&self) -> bool {
        self.fixed_timestep > 0.0 && self.due() >= self.fixed_timestep
    }

    /// Number of fixed steps the accumulator currently holds — how many
    /// `should_fixed_update` / `consume_fixed_step` rounds this frame will run.
    pub fn pending_fixed_steps(&self) -> usize {
        if self.fixed_timestep <= 0.0 {
            return 0;
        }
        (self.due() / self.fixed_timestep).floor().max(0.0) as usize
    }

    /// Accumulated time in units of the fixed step, before this frame's
    /// steps are consumed: `pending_fixed_steps()` plus the remainder that
    /// will be carried into the next frame. Scripted kinematic motion is
    /// spread over this span so its step velocity stays even when one step
    /// covers several frames (see `PhysicsSystem::begin_frame`).
    pub fn pending_fixed_ratio(&self) -> f64 {
        if self.fixed_timestep <= 0.0 {
            return 0.0;
        }
        (self.due() / self.fixed_timestep).max(0.0)
    }

    /// Consume one fixed timestep from the accumulator. A step taken on
    /// [`STEP_EPSILON`]'s slack leaves the accumulator at 0, never a hair
    /// under it.
    pub fn consume_fixed_step(&mut self) {
        self.accumulator -= self.fixed_timestep;
        if self.accumulator < 0.0 && self.accumulator > -STEP_EPSILON {
            self.accumulator = 0.0;
        }
    }

    /// Get the interpolation alpha for rendering between fixed steps
    pub fn interpolation_alpha(&self) -> f64 {
        self.accumulator / self.fixed_timestep
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clock_defaults() {
        let clock = GameClock::new();
        assert!((clock.fixed_timestep - 1.0 / 60.0).abs() < 1e-10);
        assert_eq!(clock.total_time, 0.0);
        assert_eq!(clock.delta_time, 0.0);
    }

    #[test]
    fn test_custom_timestep() {
        let clock = GameClock::with_fixed_timestep(30.0);
        assert!((clock.fixed_timestep - 1.0 / 30.0).abs() < 1e-10);
    }

    #[test]
    fn test_first_tick_zero_delta() {
        let mut clock = GameClock::new();
        clock.tick();
        assert_eq!(clock.delta_time, 0.0);
    }

    #[test]
    fn test_accumulator_logic() {
        let mut clock = GameClock::new();
        clock.fixed_timestep = 1.0 / 60.0;
        // Simulate adding time directly
        clock.accumulator = 1.0 / 30.0; // Two fixed steps worth

        assert!(clock.should_fixed_update());
        clock.consume_fixed_step();
        assert!(clock.should_fixed_update());
        clock.consume_fixed_step();
        assert!(!clock.should_fixed_update());
    }

    const HZ60: f64 = 1.0 / 60.0;

    fn paced(period: Option<f64>) -> GameClock {
        let mut clock = GameClock::new();
        clock.set_vsync_period(period);
        clock
    }

    /// Feed `frames` raw times and return the deltas handed out.
    fn run(clock: &mut GameClock, frames: impl IntoIterator<Item = f64>) -> Vec<f64> {
        frames
            .into_iter()
            .map(|raw| {
                clock.advance(raw);
                clock.delta_time
            })
            .collect()
    }

    /// Three quick frames, then a long one: a 60 Hz mean (#406).
    fn bursts(n: usize) -> impl Iterator<Item = f64> {
        (0..n).map(|i| {
            if i % 4 == 3 {
                4.0 * HZ60 - 0.018
            } else {
                0.006
            }
        })
    }

    /// Bursts paced read one refresh each; unpaced, and stepped by
    /// `frame_step`, there's no paced time to read.
    #[test]
    fn the_paced_time_is_the_refreshes_a_frame_stood_for() {
        let mut clock = paced(Some(HZ60));
        for raw in bursts(40) {
            clock.advance(raw);
            let paced = clock.paced_delta_time().unwrap();
            assert!((paced - HZ60).abs() < 1e-9, "{paced}");
        }
        clock.frame_step = Some(0.5);
        clock.advance(0.006);
        assert_eq!(clock.paced_delta_time(), None);
        let mut unpaced = paced(None);
        unpaced.advance(0.006);
        assert_eq!(unpaced.paced_delta_time(), None);
    }

    /// A host's own wall times are paced from the first: no tick skipped.
    #[test]
    fn a_callers_wall_times_are_paced_as_ticks_are() {
        let mut clock = paced(Some(HZ60));
        for raw in bursts(40) {
            clock.advance_wall(raw);
            let paced = clock.paced_delta_time().unwrap();
            assert!((paced - HZ60).abs() < 1e-9, "{paced}");
        }
        assert!((clock.total_time - 40.0 * HZ60).abs() < 0.1);
    }

    /// A page drawing one 120 Hz refresh in four (#140) steps 33.3 ms,
    /// and a frame that ran to five refreshes steps 41.7, not 33 or 67.
    #[test]
    fn paced_to_the_refresh_frames_step_the_refreshes_they_took() {
        let hz120 = 1.0 / 120.0;
        let mut clock = paced(Some(hz120));
        let dts = run(
            &mut clock,
            [4.0 * hz120, 5.0 * hz120, 6.0 * hz120, 4.0 * hz120],
        );
        for (dt, n) in dts.iter().zip([4.0, 5.0, 6.0, 4.0]) {
            assert!((dt - n * hz120).abs() < 1e-9, "{dts:?}");
        }
    }

    #[test]
    fn time_scale_slows_game_time_not_wall_time() {
        let mut clock = paced(None);
        clock.time_scale = 0.25;
        clock.advance(0.02);
        assert!((clock.delta_time - 0.005).abs() < 1e-12);
        assert!((clock.raw_delta_time - 0.02).abs() < 1e-12);
        assert!((clock.total_time - 0.005).abs() < 1e-12);
    }

    #[test]
    fn unpaced_steps_by_the_raw_time() {
        let mut clock = paced(None);
        let dts = run(&mut clock, bursts(8));
        assert!((dts[0] - 0.006).abs() < 1e-12);
        assert!(dts[3] > 0.04);
    }

    #[test]
    fn paced_bursts_step_one_refresh_a_frame() {
        let mut clock = paced(Some(HZ60));
        let dts = run(&mut clock, bursts(240));
        for dt in &dts {
            assert!((dt - HZ60).abs() < 1e-9, "dt {dt}");
        }
        // Game time stays on the wall clock: 240 frames of a 60 Hz mean.
        assert!((clock.total_time - 4.0).abs() < MAX_LEAD);
        assert!((clock.raw_delta_time - (4.0 * HZ60 - 0.018)).abs() < 1e-12);
    }

    #[test]
    fn a_missed_refresh_steps_two() {
        let mut clock = paced(Some(HZ60));
        let jittered = (0..60).map(|i| 2.0 * HZ60 + if i % 2 == 0 { 0.004 } else { -0.004 });
        let dts = run(&mut clock, jittered);
        assert!(dts.iter().all(|dt| (dt - 2.0 * HZ60).abs() < 1e-9));
    }

    #[test]
    fn frames_faster_than_the_refresh_step_by_the_raw_time() {
        // Paced to 60 Hz, but presented at 120: the period is wrong.
        let mut clock = paced(Some(HZ60));
        let dts = run(&mut clock, std::iter::repeat_n(HZ60 / 2.0, 240));
        assert!(dts[120..].iter().all(|dt| (dt - HZ60 / 2.0).abs() < 1e-9));
        assert!((clock.total_time - 2.0).abs() < MAX_LEAD);
    }

    #[test]
    fn a_resync_steps_nothing_for_the_held_gap() {
        let mut clock = GameClock::new();
        clock.tick();
        std::thread::sleep(std::time::Duration::from_millis(40));
        clock.resync();
        clock.tick();
        assert_eq!(clock.delta_time, 0.0);
        clock.tick();
        assert!(clock.delta_time < 0.04, "{}", clock.delta_time);
    }

    #[test]
    fn a_stall_passes_through_clamped() {
        let mut clock = paced(Some(HZ60));
        run(&mut clock, std::iter::repeat_n(HZ60, 30));
        let dts = run(&mut clock, [0.4, HZ60, HZ60]);
        assert_eq!(dts[0], MAX_DELTA);
        assert!((dts[1] - HZ60).abs() < 1e-9);
        assert!((dts[2] - HZ60).abs() < 1e-9);
    }

    #[test]
    fn frame_step_wins_over_pacing() {
        let mut clock = paced(Some(HZ60));
        clock.frame_step = Some(0.25);
        let dts = run(&mut clock, bursts(8));
        assert!(dts.iter().all(|&dt| dt == 0.25));
    }

    /// 864 frames of 1/144 s end on t = 6.0 s, step 360's boundary, and
    /// run all 360 steps by then; so do 180 of 1/30 s. Every frame on the
    /// way that ends on a boundary has run that boundary's step (#1653).
    #[test]
    fn frames_that_end_on_a_step_boundary_run_that_step() {
        for (frame, frames) in [(1.0 / 144.0, 864), (1.0 / 30.0, 180), (1.0 / 120.0, 720)] {
            let mut clock = GameClock::new();
            clock.frame_step = Some(frame);
            let mut ran = 0;
            for n in 1..=frames {
                clock.advance(0.0);
                while clock.should_fixed_update() {
                    clock.consume_fixed_step();
                    ran += 1;
                }
                assert!(clock.accumulator >= 0.0, "frame {n}: {}", clock.accumulator);
                let t = n as f64 * frame;
                let boundary = (t / HZ60).round();
                if (t - boundary * HZ60).abs() < 1e-12 {
                    assert_eq!(ran, boundary as usize, "1/{} s frame {n}", 1.0 / frame);
                }
            }
            assert_eq!(ran, 360, "1/{} s frames to t = 6.0", 1.0 / frame);
        }
    }

    /// The slack is a nanosecond: a frame a nanosecond and a half short of
    /// the boundary waits for the next.
    #[test]
    fn a_frame_short_of_the_boundary_by_more_than_the_slack_waits() {
        let mut clock = GameClock::new();
        clock.advance_by(HZ60 - 1.5e-9);
        assert!(!clock.should_fixed_update());
        assert_eq!(clock.pending_fixed_steps(), 0);
        clock.advance_by(1e-9);
        assert!(clock.should_fixed_update());
        assert_eq!(clock.pending_fixed_steps(), 1);
        assert!((clock.pending_fixed_ratio() - 1.0).abs() < 1e-12);
        clock.consume_fixed_step();
        assert_eq!(clock.accumulator, 0.0);
        assert!(!clock.should_fixed_update());
    }

    #[test]
    fn test_interpolation_alpha() {
        let mut clock = GameClock::new();
        clock.fixed_timestep = 1.0 / 60.0;
        clock.accumulator = clock.fixed_timestep * 0.5;
        let alpha = clock.interpolation_alpha();
        assert!((alpha - 0.5).abs() < 1e-10);
    }
}
