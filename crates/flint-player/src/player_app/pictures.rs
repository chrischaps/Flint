//! Pictures the player keeps (#2349): a script's `save_screenshot(name)`
//! and the built-in `screenshot` action (F12) save the next frame
//! presented as a PNG in a folder of the player's own, never the project's.
//!
//! # Where
//!
//! Decided at each ask by [`PlayerApp::pictures_dir`], in order:
//!
//! 1. `LaunchOptions::pictures_dir` (a playtest's `--pictures-dir`, a
//!    test's folder).
//! 2. `--save-dir <dir>`: `<dir>/pictures/`, beside the saves.
//! 3. The OS's pictures folder ([`user_files::pictures_dir`]:
//!    `%USERPROFILE%\Pictures`, `~/Pictures`) under the game's id, the one
//!    saves are keyed on (`persist::save_id`), or `Flint` for a game with
//!    none: `Pictures/<id>/skein.png`.
//! 4. No pictures folder (a Linux with no XDG one): the OS config folder,
//!    `<config>/<id>/pictures/`, beside the saves.
//! 5. Neither (Android): `pictures/` under the saves' root, the app's own
//!    files folder.
//!
//! The web build writes no file; the picture would be a download, not yet
//! built (#2351), and the script hears `screenshot_failed` saying so.
//! Android's goes to the app's own folder until the media store takes it
//! (#2352).
//!
//! # How
//!
//! The copy is the one `frame_grab.rs` makes for a capture line and
//! `--record` (#583): the frame copies the surface into a staging buffer,
//! maps it after its one submission and never waits; the writer thread
//! encodes the PNG and writes it, then names the file it wrote. `ui: false`
//! copies before the HUD pass, so neither the script-drawn HUD nor a UI
//! document (nor F2, F3's panels or the debug cards) is in it.
//!
//! A name is the script's (`picture_name`: a plain name, no folder), and a
//! picture is never written over: `skein.png`, then `skein-2.png`, ... The
//! key's name is the game's id (else the scene's) and the time.
//!
//! Scripts hear `screenshot_saved` with `#{ path, name, width, height }`, or
//! `screenshot_failed` with `#{ name, error }`, in `on_event` the frame
//! after the writer is done. On a stepped clock (`--frame-step`, a
//! playtest) the frame waits for the write, so the event lands on the same
//! frame every run.

use super::PlayerApp;
use crate::user_files;
use flint_runtime::picture::{SCREENSHOT_ACTION, SCREENSHOT_FAILED, SCREENSHOT_SAVED};
use flint_runtime::GameEvent;
use std::path::{Path, PathBuf};

/// The folder under the pictures folder for a game with no id.
pub const NO_ID_FOLDER: &str = "Flint";
/// The folder pictures go in beside saves.
pub const PICTURES: &str = "pictures";

/// Who named a picture, and so how its file is named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Named {
    /// A script's `save_screenshot(name)`, the name checked by
    /// `picture_name` (no `.png`).
    Script(String),
    /// The `screenshot` action: the game and the time.
    Key,
}

/// One picture asked for, waiting for a frame. The web asks for none yet
/// (its download is #2351).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PictureAsk {
    /// The folder it goes in.
    pub dir: PathBuf,
    /// The file's name without `.png`, before any `-2`.
    pub stem: String,
    /// What the script asked for, for its event.
    pub name: String,
    /// The HUD and UI documents in.
    pub ui: bool,
}

/// A picture written, or why not, for scripts' `on_event`.
#[derive(Debug, Clone, PartialEq)]
pub struct PictureDone {
    pub name: String,
    pub result: Result<Saved, String>,
}

/// A picture on the disk.
#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    /// Its absolute path.
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
}

impl PictureDone {
    /// The event scripts hear.
    pub fn event(&self) -> GameEvent {
        let mut data = toml::Table::new();
        data.insert("name".into(), self.name.clone().into());
        let name = match &self.result {
            Ok(saved) => {
                data.insert(
                    "path".into(),
                    saved.path.to_string_lossy().into_owned().into(),
                );
                data.insert("width".into(), i64::from(saved.width).into());
                data.insert("height".into(), i64::from(saved.height).into());
                SCREENSHOT_SAVED
            }
            Err(why) => {
                data.insert("error".into(), why.clone().into());
                SCREENSHOT_FAILED
            }
        };
        GameEvent::Custom {
            name: name.into(),
            data: toml::Value::Table(data),
        }
    }
}

/// The first of `<stem>.png`, `<stem>-2.png`, ... in `dir` that no file has:
/// a player's picture is never written over.
#[allow(clippy::disallowed_methods)] // the player's own folder, on the writer thread
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn free_path(dir: &Path, stem: &str) -> PathBuf {
    (1u32..)
        .map(|n| match n {
            1 => dir.join(format!("{stem}.png")),
            n => dir.join(format!("{stem}-{n}.png")),
        })
        .find(|p| !p.exists())
        .expect("a free name")
}

/// The key's name: `<base>-<when>`, `when` the UTC time to the second
/// (`2026-12-14_153002`), or the game time on a stepped clock, so a stepped
/// run names its pictures alike every time.
pub fn key_stem(base: &str, stepped_time: Option<f64>) -> String {
    match stepped_time {
        Some(t) => format!("{base}-t{t:.3}"),
        None => {
            // `YYYY-MM-DDTHH:MM:SSZ` to `YYYY-MM-DD_HHMMSS`
            let now = super::frame_capture::utc_now();
            let when: String = now
                .trim_end_matches('Z')
                .replace('T', "_")
                .chars()
                .filter(|c| *c != ':')
                .collect();
            format!("{base}-{when}")
        }
    }
}

impl PlayerApp {
    /// Where this run's pictures go: see the module's list.
    pub fn pictures_dir(&self) -> PathBuf {
        if let Some(dir) = &self.launch.pictures_dir {
            return dir.clone();
        }
        if let Some(dir) = &self.launch.save_dir {
            return dir.join(PICTURES);
        }
        let id = super::persist::save_id(&self.core.project, &self.input.config().game_id)
            .and_then(|id| super::persist::user_folder_name(id).ok());
        let folder = id.unwrap_or(NO_ID_FOLDER);
        if let Some(pictures) = user_files::pictures_dir() {
            return pictures.join(folder);
        }
        if let Some(config) = user_files::config_dir().filter(|_| !cfg!(target_os = "android")) {
            return config.join(folder).join(PICTURES);
        }
        super::persist::save_root(&self.core.project, &self.core.scene_path).join(PICTURES)
    }

    /// The base of the key's pictures' names: the game's id, else the
    /// scene's file stem.
    fn picture_base(&self) -> String {
        let id = super::persist::save_id(&self.core.project, &self.input.config().game_id)
            .and_then(|id| super::persist::user_folder_name(id).ok());
        let stem = || {
            Path::new(&self.core.scene_path)
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.split('.').next())
                .filter(|s| !s.is_empty())
                .unwrap_or("picture")
                .to_string()
        };
        id.map(str::to_string).unwrap_or_else(stem)
    }

    /// Keep the next frame presented as a picture (#2349): a script's
    /// `save_screenshot` or the `screenshot` action. With no frame to keep
    /// (a run that draws none, the web), scripts hear why at once.
    pub(super) fn ask_picture(&mut self, named: Named, ui: bool) {
        let (stem, name) = match named {
            Named::Script(name) => (name.clone(), name),
            Named::Key => {
                let stepped = self
                    .core
                    .clock
                    .frame_step
                    .map(|_| self.core.clock.total_time);
                let stem = key_stem(&self.picture_base(), stepped);
                (stem.clone(), stem)
            }
        };
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (stem, ui);
            self.picture_failed(
                name,
                "the web build doesn't save pictures yet: it would be a download (#2351)".into(),
            );
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.render_context.is_none() && self.offscreen.is_none() {
                self.picture_failed(
                    name,
                    "no frame is drawn in this run (a playtest draws with --render)".into(),
                );
                return;
            }
            let dir = self.pictures_dir();
            self.frame_grabs.ask_picture(PictureAsk {
                dir,
                stem,
                name,
                ui,
            });
        }
    }

    fn picture_failed(&mut self, name: String, why: String) {
        let done = PictureDone {
            name,
            result: Err(why),
        };
        self.hear_picture(done);
    }

    fn hear_picture(&mut self, done: PictureDone) {
        match &done.result {
            Ok(saved) => tracing::info!(
                target: "player",
                "[picture] {} ({}x{})",
                saved.path.display(),
                saved.width,
                saved.height
            ),
            Err(why) => {
                tracing::warn!(target: "player", "[picture] '{}' not saved: {why}", done.name)
            }
        }
        self.core.events.push(done.event());
    }

    /// The pictures the writer finished, as events for scripts' `on_event`
    /// next frame. Every frame; nothing to do while none is out.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn hear_pictures(&mut self) {
        let device = match (&self.render_context, self.offscreen) {
            (Some(context), _) => &context.device,
            (None, Some(gpu)) => &gpu.device,
            (None, None) => return,
        };
        for done in self.frame_grabs.take_pictures_done(device) {
            self.hear_picture(done);
        }
    }

    /// The built-in `screenshot` action (F12 unless rebound), after the
    /// frame's step: this frame, HUD in.
    pub(super) fn screenshot_key(&mut self) {
        if self.input.is_action_just_pressed(SCREENSHOT_ACTION) {
            self.ask_picture(Named::Key, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_never_written_over() {
        let dir = std::env::temp_dir().join(format!("flint-free-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_path(&dir, "skein"), dir.join("skein.png"));
        std::fs::write(dir.join("skein.png"), b"x").unwrap();
        assert_eq!(free_path(&dir, "skein"), dir.join("skein-2.png"));
        std::fs::write(dir.join("skein-2.png"), b"x").unwrap();
        assert_eq!(free_path(&dir, "skein"), dir.join("skein-3.png"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_keys_name_is_the_game_and_the_time() {
        assert_eq!(key_stem("skein", Some(2.5)), "skein-t2.500");
        let now = key_stem("skein", None);
        // skein-YYYY-MM-DD_HHMMSS
        let when = now.strip_prefix("skein-").unwrap();
        assert_eq!(when.len(), 17, "{now}");
        assert!(when
            .chars()
            .all(|c| c.is_ascii_digit() || c == '-' || c == '_'));
        assert!(flint_runtime::picture::picture_name(&now).is_ok());
    }

    #[test]
    fn the_event_carries_the_path_or_the_reason() {
        let saved = PictureDone {
            name: "skein".into(),
            result: Ok(Saved {
                path: PathBuf::from("/p/skein.png"),
                width: 64,
                height: 32,
            }),
        };
        let GameEvent::Custom { name, data } = saved.event() else {
            panic!("a custom event")
        };
        assert_eq!(name, SCREENSHOT_SAVED);
        assert_eq!(data["width"].as_integer(), Some(64));
        assert_eq!(data["name"].as_str(), Some("skein"));
        assert!(data["path"].as_str().unwrap().ends_with("skein.png"));
        let failed = PictureDone {
            name: "skein".into(),
            result: Err("no frame".into()),
        };
        let GameEvent::Custom { name, data } = failed.event() else {
            panic!("a custom event")
        };
        assert_eq!(name, SCREENSHOT_FAILED);
        assert_eq!(data["error"].as_str(), Some("no frame"));
    }
}
