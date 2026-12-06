//! `--sound-out FILE` (#2067): a stepped run's sound as a WAV. Under
//! `--frame-step` the player mixes on the game clock with no device
//! (`Output::Stepped`, the playtest's mixer since #2070), so the mix is a
//! frame's game time a frame and the same every run. With this flag it is
//! kept from the first sample, and written at the exit: `flint capture`
//! writes each take's beside its frames and muxes it into the mp4.

use super::PlayerApp;
use std::path::PathBuf;

impl PlayerApp {
    /// Keep the run's mix for `path`, from its first sample: call it after
    /// the sound is opened, before the first frame. Refused when the mix
    /// isn't on the game clock (a run without `--frame-step`), since only a
    /// stepped mix keeps time with the frames. A build without the audio
    /// package has no sound to keep and writes nothing, saying so.
    pub fn keep_sound_to(&mut self, path: PathBuf) -> anyhow::Result<()> {
        let Some(sound) = flint_package::sound::of_mut(&mut self.core.resources) else {
            tracing::warn!(
                target: "player",
                "--sound-out {}: this player has no sound (no audio package), so it writes none",
                path.display()
            );
            return Ok(());
        };
        if !sound.keep_mix() {
            anyhow::bail!(
                "--sound-out needs --frame-step: only a mix on the game clock keeps time with the frames"
            );
        }
        self.launch.sound_out = Some(path);
        Ok(())
    }

    /// The exit's share: the kept mix written to `--sound-out`'s file. A
    /// write that fails is the run's failure (`run_failure`).
    pub(super) fn write_sound_out(&mut self) {
        let Some(path) = self.launch.sound_out.take() else {
            return;
        };
        let Some(mix) =
            flint_package::sound::of_mut(&mut self.core.resources).and_then(|s| s.take_mix())
        else {
            self.outcome.sound_out_failure =
                Some(format!("--sound-out {}: no mix was kept", path.display()));
            return;
        };
        match std::fs::write(&path, mix.to_wav()) {
            Ok(()) => tracing::info!(
                target: "report",
                "[sound] wrote {}: {:.3} s at {} Hz",
                path.display(),
                mix.secs(),
                mix.sample_rate
            ),
            Err(e) => {
                self.outcome.sound_out_failure =
                    Some(format!("--sound-out {}: {e}", path.display()));
            }
        }
    }

    /// Why `--sound-out`'s file wasn't written, after the exit.
    pub(super) fn sound_out_failure(&self) -> Option<String> {
        self.outcome.sound_out_failure.clone()
    }
}
