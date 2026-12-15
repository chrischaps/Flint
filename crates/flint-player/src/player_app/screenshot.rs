//! A picture for the player (#2349): the frame as shown, kept as a PNG
//! where the player's own files are, never in the project tree a game
//! ships from.
//!
//! Two things ask: a script's `save_screenshot(name[, #{ui: false}])`
//! (`ScriptCommand::SaveScreenshot`, the host's) and the built-in
//! `screenshot` action (F12 in `InputConfig::built_in_defaults`, a game's
//! input layer rebinds it like any action), which saves the frame with the
//! HUD in under the game's id. Either becomes a [`ShotAsk`] in the frame
//! grabs (`frame_grab.rs`, #583): one copy of the next frame in its own
//! encoder (before the HUD pass for `ui: false`), mapped without waiting,
//! encoded and written on the writer thread. A windowed frame never waits
//! for it; a rendered playtest's does (`render_offscreen`), so its event
//! falls on the same frame every run.
//!
//! **Where** ([`pictures_dir`], decided beside the saves' place):
//!
//! 1. `--save-dir <dir>`: `<dir>/screenshots/`.
//! 2. A playtest (`saves_in_memory`: it touches nothing of the player's),
//!    or a game with no id: `<project root>/screenshots/`, which the
//!    templates' `.gitignore` leaves out. A playtest writes over what an
//!    earlier run left there, so two runs leave the same files.
//! 3. A game with an id: the OS pictures folder under it,
//!    `<Pictures>/<id>/` (`C:\Users\<you>\Pictures\skein\` on Windows,
//!    `~/Pictures/skein/` on Linux and macOS); with no pictures folder,
//!    `<config>/<id>/screenshots/` beside its `saves/`.
//!
//! **Names**: a script names a file (`flint_runtime::picture_file_name`),
//! never a path. A name already there is never written over: the picture
//! is `skein.png`, then `skein-2.png`, `skein-3.png`. (Two of one name
//! asked for in one frame, one with the UI and one without: the one
//! without is copied first and takes the plain name.)
//!
//! **What a script hears** (`on_event(name, data)`), the frame after the
//! file is on the disk: `screenshot_saved` with `#{path, name, width,
//! height}` (`path` absolute, `name` the file's as written), or
//! `screenshot_failed` with `#{name, reason}`. A run that draws no frames
//! (a playtest without `--render`) warns once and does neither. The web
//! and Android players warn once and save nothing: a download and the
//! media store are #2349's other boxes.

use std::path::{Path, PathBuf};

use flint_core::project::Project;

use super::PlayerApp;

/// The built-in action that saves the frame as shown (F12 unless rebound).
pub const SCREENSHOT_ACTION: &str = "screenshot";
/// The event a script hears when a screenshot is on the disk.
pub const SCREENSHOT_SAVED: &str = "screenshot_saved";
/// The event a script hears when one couldn't be written.
pub const SCREENSHOT_FAILED: &str = "screenshot_failed";
/// The folder pictures go in where they aren't in the OS pictures folder.
pub const SCREENSHOT_DIR: &str = "screenshots";

/// What decides where a run's pictures go.
pub struct PicturePlace<'a> {
    pub project: &'a Project,
    pub scene_path: &'a str,
    /// The input config's `game_id`, the id of a game with no manifest's
    pub input_game_id: &'a str,
    /// `--save-dir`
    pub save_dir: Option<&'a Path>,
    /// A run that keeps nothing of the player's (a playtest)
    pub in_project: bool,
    /// The OS pictures folder (`user_files::picture_dir`)
    pub pictures: Option<&'a Path>,
    /// The OS config folder, the saves' (`user_files::config_dir`)
    pub config: Option<&'a Path>,
}

/// The folder a run's screenshots are written in: see the module's list.
pub fn pictures_dir(place: &PicturePlace<'_>) -> PathBuf {
    if let Some(dir) = place.save_dir {
        return dir.join(SCREENSHOT_DIR);
    }
    let scene_dir = Path::new(place.scene_path)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let in_project = || place.project.root_for(scene_dir).join(SCREENSHOT_DIR);
    if place.in_project {
        return in_project();
    }
    let folder = super::persist::save_id(place.project, place.input_game_id)
        .and_then(|id| super::persist::user_folder_name(id).ok());
    match (folder, place.pictures, place.config) {
        (Some(folder), Some(pictures), _) => pictures.join(folder),
        (Some(folder), None, Some(config)) => config.join(folder).join(SCREENSHOT_DIR),
        _ => in_project(),
    }
}

impl PlayerApp {
    /// Where this run's screenshots are written.
    pub fn pictures_dir(&self) -> PathBuf {
        pictures_dir(&PicturePlace {
            project: &self.core.project,
            scene_path: &self.core.scene_path,
            input_game_id: &self.input.config().game_id,
            save_dir: self.launch.save_dir.as_deref(),
            in_project: self.launch.saves_in_memory,
            pictures: self.saves.user_picture_dir.as_deref(),
            config: self.saves.user_config_dir.as_deref(),
        })
    }

    /// The name the `screenshot` action saves under: the game's id, else
    /// the scene's, else `screenshot`.
    fn screenshot_name(&self) -> String {
        let id = super::persist::save_id(&self.core.project, &self.input.config().game_id);
        let scene = Path::new(&self.core.scene_path)
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.split('.').next());
        id.into_iter()
            .chain(scene)
            .find_map(|name| flint_runtime::picture_file_name(name).ok())
            .unwrap_or_else(|| "screenshot.png".into())
    }

    /// Save the next frame shown as `file` (a PNG's plain name) in the
    /// player's pictures folder, with the HUD pass in it or not: a script's
    /// `save_screenshot`, the `screenshot` action. Nothing but a warning,
    /// once, in a run that draws no frames and on the web and Android.
    pub fn ask_screenshot(&mut self, file: String, ui: bool) {
        #[cfg(any(target_arch = "wasm32", target_os = "android"))]
        {
            let _ = (file, ui);
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                tracing::warn!(
                    "save_screenshot: this player saves no screenshots yet (the desktop's does); nothing is written (said once)"
                )
            });
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        {
            if self.render_context.is_none() && self.offscreen.is_none() {
                if !std::mem::replace(&mut self.capture.said_no_frames, true) {
                    tracing::warn!(
                        "save_screenshot: this run draws no frames (a playtest without --render), so {file} and any after it are not saved (said once)"
                    );
                }
                return;
            }
            let dir = self.pictures_dir();
            self.frame_grabs
                .ask_shot(super::frame_grab::ShotAsk { dir, file, ui });
        }
    }

    /// Once a frame, before the game's step: the `screenshot` action, and
    /// what became of the screenshots asked for earlier, as events the
    /// scripts hear this frame.
    pub(super) fn screenshot_frame(&mut self) {
        if self.input.is_action_just_pressed(SCREENSHOT_ACTION) {
            let file = self.screenshot_name();
            self.ask_screenshot(file, true);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.frame_grabs.shots_pending() {
            self.deliver_screenshots();
        }
    }

    /// Each screenshot the writer has finished with: its event onto the
    /// frame's bus, and a written one into the run's list (a playtest's
    /// report).
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn deliver_screenshots(&mut self) {
        for done in self.frame_grabs.take_shot_results() {
            let mut data = toml::Table::new();
            let name = match done.result {
                Ok(path) => {
                    let written = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or(done.file);
                    data.insert("path".into(), path.to_string_lossy().into_owned().into());
                    data.insert("name".into(), written.into());
                    data.insert("width".into(), i64::from(done.width).into());
                    data.insert("height".into(), i64::from(done.height).into());
                    // The run's list (a playtest's report) names it as
                    // the run would: from where it was started, when it
                    // is under there
                    let from_here = std::env::current_dir()
                        .ok()
                        .and_then(|here| path.strip_prefix(here).ok().map(Path::to_path_buf));
                    self.capture.shots.push(super::ShotWritten {
                        path: from_here.unwrap_or(path),
                        at: done.game_time - self.core.prewarmed,
                        width: done.width,
                        height: done.height,
                    });
                    SCREENSHOT_SAVED
                }
                Err(reason) => {
                    data.insert("name".into(), done.file.into());
                    data.insert("reason".into(), reason.into());
                    SCREENSHOT_FAILED
                }
            };
            self.core.events.push(flint_runtime::GameEvent::Custom {
                name: name.into(),
                data: toml::Value::Table(data),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_core::vfs;

    const SCENE: &str = "game/scenes/main.scene.toml";

    /// The project a game with this manifest is, its scene in `scenes/`.
    fn project(manifest: &str) -> Project {
        let mut source = vfs::MemorySource::new();
        source.insert("game/flint.toml", manifest);
        source.insert(SCENE, "");
        vfs::scoped(std::sync::Arc::new(source), || {
            Project::discover_with_home(Path::new(SCENE), None).unwrap()
        })
    }

    fn place<'a>(
        project: &'a Project,
        input_game_id: &'a str,
        save_dir: Option<&'a Path>,
        in_project: bool,
    ) -> PicturePlace<'a> {
        PicturePlace {
            project,
            scene_path: SCENE,
            input_game_id,
            save_dir,
            in_project,
            pictures: Some(Path::new("home/Pictures")),
            config: Some(Path::new("home/config")),
        }
    }

    /// The module's list: `--save-dir` first, a playtest and a game with
    /// no id in the project, a game with an id under the pictures folder,
    /// or beside its saves when the machine has none.
    #[test]
    fn pictures_go_where_the_players_files_are() {
        let named = project("[project]\nid = \"skein\"\n");
        let nameless = project("");
        let in_project = Path::new("game").join(SCREENSHOT_DIR);
        assert_eq!(
            pictures_dir(&place(&named, "flint", Some(Path::new("run")), false)),
            Path::new("run").join("screenshots")
        );
        assert_eq!(
            pictures_dir(&place(&named, "flint", None, false)),
            Path::new("home/Pictures").join("skein")
        );
        assert_eq!(
            pictures_dir(&place(&named, "flint", None, true)),
            in_project
        );
        assert_eq!(
            pictures_dir(&place(&nameless, "flint", None, false)),
            in_project
        );
        // The input config's id names a game with no manifest id
        assert_eq!(
            pictures_dir(&place(&nameless, "kart", None, false)),
            Path::new("home/Pictures").join("kart")
        );
        let no_pictures = PicturePlace {
            pictures: None,
            ..place(&named, "flint", None, false)
        };
        assert_eq!(
            pictures_dir(&no_pictures),
            Path::new("home/config").join("skein").join("screenshots")
        );
        // An id no folder can be named by: in the project, as its saves
        assert_eq!(
            pictures_dir(&place(&nameless, "con", None, false)),
            in_project
        );
    }
}
