//! A scene that opens already running (#1760): `[scene] prewarm = <seconds>`,
//! or `--prewarm` / `?prewarm=` over it for the first scene.
//!
//! A particle effect's own `prewarm` (#1728) warms its emitter where it
//! stands. An emitter a script flies (a flock, a comet's trail, a moving
//! car's exhaust) can't be warmed that way: its shape is the path it flew.
//! So the scene's prewarm runs the whole game for those seconds before its
//! first frame is drawn: [`PlayerApp::prewarm_scene`] steps
//! [`game_core::step`], the player's one frame order, at the run's step
//! (`--frame-step`, else the fixed 1/60 s), through a host of its own
//! ([`Prewarming`]): the scripts, physics, animation, particles, tweens,
//! extensions and asset makers all run, as they would in play.
//!
//! What a prewarm leaves out is what can't be fast-forwarded or isn't the
//! game's: no frame is drawn (the renderer's sync waits for the first
//! frame), no sound plays (`Stage::Sound` is skipped and `play_sound` /
//! `play_sound_at` / `rumble` dropped, so the scene's sound starts with its
//! first frame), no scene transition moves on, and no input arrives.
//!
//! The game's clock has run the seconds (`total_time()` reads them); the
//! run's own schedules count from the first frame drawn
//! ([`GameCore::run_time`]), so a take's `--exit-after`, its screenshots
//! and its input script mean the same with a prewarm as without.
//!
//! With `--frame-step` the frames are the stepped run's own: a take whose
//! scene prewarms N seconds draws, on its first frame, what the same take
//! without the prewarm draws on the frame at N seconds.
//!
//! [`GameCore::run_time`]: super::game_core::GameCore::run_time

use super::game_core::{self, FrameHost, GameCore, Lent};
use super::scene_entry::SceneEntry;
use super::subsystem::Stage;
use super::PlayerApp;
use flint_script::context::ScriptCommand;

/// The longest prewarm, in seconds: the scene's load pays for every one of
/// them, and a particle effect's own prewarm stops at the same.
pub const MAX_PREWARM: f64 = 120.0;

/// The commands a prewarm drops: sound that would all start at once at the
/// load, and a pad's rumble.
pub(super) const UNHEARD: &[&str] = &["play_sound", "play_sound_at", "rumble"];

impl PlayerApp {
    /// The seconds the scene being entered prewarms: `--prewarm` for the
    /// first scene, else its `[scene] prewarm`, clamped to 0..=MAX_PREWARM
    /// (saying so when it is cut).
    fn prewarm_seconds(&self, entry: SceneEntry) -> f64 {
        let flag = match entry {
            SceneEntry::Start => self.launch.prewarm,
            SceneEntry::Transition => None,
        };
        let seconds = flag.or(self.scene.prewarm).unwrap_or(0.0);
        if !seconds.is_finite() || seconds <= 0.0 {
            return 0.0;
        }
        if seconds > MAX_PREWARM {
            tracing::warn!(
                "prewarm {seconds} s is cut to {MAX_PREWARM} s, the longest a scene warms"
            );
            return MAX_PREWARM;
        }
        seconds
    }

    /// Run the entered scene's prewarm, if it has one: its seconds of the
    /// game, frame by frame, before its first frame is drawn. Called at the
    /// end of the scene's bring-up (`enter_scene`).
    pub(super) fn prewarm_scene(&mut self, entry: SceneEntry) {
        let seconds = self.prewarm_seconds(entry);
        if seconds <= 0.0 {
            return;
        }
        flint_core::scope!("prewarm_scene");
        let clock = &self.core.clock;
        let step = clock
            .frame_step
            .filter(|s| *s > 0.0)
            .unwrap_or(clock.fixed_timestep);
        let frames = (seconds / step).round().max(1.0) as u64;
        let started = web_time::Instant::now();
        for frame in 0..frames {
            // A run's first frame steps nothing (the clock's first tick),
            // and the prewarm stands in for it; a transition's scene comes
            // in mid-run, its first frame a step like the rest
            let dt = if frame == 0 && entry == SceneEntry::Start {
                0.0
            } else {
                step
            };
            self.core.clock.advance_by(dt);
            game_core::step(&mut Prewarming { app: self });
            self.finish_frame();
        }
        // The next tick steps from here: a stepped run its step, so its
        // first frame drawn is the frame after the prewarm's last, and a
        // wall-clock run the moment since, not the seconds the prewarm took
        self.core.clock.restart_wall();
        // ...and that frame is the run's time 0
        self.core.prewarmed =
            self.core.clock.total_time + self.core.clock.frame_step.unwrap_or(0.0);
        tracing::info!(
            target: "load",
            "prewarmed {seconds:.2} s ({frames} frames of {:.4} s) in {:.0} ms: the scene opens at t={:.2} s",
            step,
            started.elapsed().as_secs_f64() * 1000.0,
            self.core.prewarmed,
        );
    }
}

/// The player's part in a prewarm's frame: the game's, with nothing drawn,
/// heard or moved on.
struct Prewarming<'a> {
    app: &'a mut PlayerApp,
}

impl FrameHost for Prewarming<'_> {
    fn lend(&mut self) -> (&mut GameCore, Lent<'_>) {
        self.app.lend()
    }

    fn core(&mut self) -> &mut GameCore {
        &mut self.app.core
    }

    /// The game's extensions' `pre_update`, but no transition: one asked
    /// for during the prewarm starts with the first frame.
    fn before_events(&mut self) {
        self.app.run_extension_pre_updates();
    }

    fn extensions_at(&mut self, stage: Stage) {
        self.app.extensions_at(stage);
    }

    fn extension_takes(&mut self, command: &ScriptCommand) -> bool {
        self.app.extension_takes(command)
    }

    /// The scripts' timings are no frame's: dropped, so the first frame's
    /// readout holds only its own.
    fn phase_done(&mut self, _phase: super::perf::Phase) {
        let _ = self.app.core.script.take_times();
        let _ = self.app.core.script.take_function_times();
        self.app.core.subsystems.take_times(|_| ());
    }

    fn window_for_scripts(&mut self) {
        self.app.window_for_scripts();
    }

    fn refuses(&mut self, command: &ScriptCommand) -> bool {
        flint_script::host::command_name(command).is_some_and(|name| UNHEARD.contains(&name))
    }

    fn host_command(&mut self, command: ScriptCommand) {
        self.app.host_command(command);
    }

    /// What `on_draw_ui` drew is the HUD's, replaced each frame: the last
    /// prewarm frame's is what a first frame before its own draw holds.
    fn script_ui_drawn(&mut self) {
        self.app.script_ui_drawn();
    }

    fn late_models(&mut self) {
        self.app.late_models();
    }

    fn bones_posed(&mut self) {
        self.app.bones_posed();
    }

    /// No renderer sync: nothing is drawn until the first frame, whose sync
    /// takes the world as the prewarm left it (and the scripts' post and
    /// quality requests, which wait in their requests until then).
    fn sync(&mut self) {}

    fn audible(&self) -> bool {
        false
    }
}
