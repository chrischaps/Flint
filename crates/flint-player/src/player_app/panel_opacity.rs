//! The debug panels' opacity, kept between runs (#2300).
//!
//! The slider at the head of F3/F4's columns sets one value in egui's
//! context (`flint_package::hud::panel_opacity`), which F2's overlay reads
//! too. It is a setting of whoever tunes, not of a game, so it is one file
//! for every project: `<config>/flint/debug_panels.toml`, or
//! `<dir>/debug_panels.user.toml` under `--save-dir`, which keeps a test's
//! run out of the user's folder. A playtest reads and writes none.
//!
//! Read once at the run's start; written half a second after the slider
//! stops (a drag is one write), at a transition and at exit, through
//! `user_files::write` (atomic), the moments the player's bus volumes ride.
//!
//! ```toml
//! opacity = 0.6
//! ```

use super::PlayerApp;
use crate::user_files;
use flint_runtime::SaveDebounce;
use std::path::{Path, PathBuf};
use std::time::Duration;
use web_time::Instant;

/// The file's name in the engine's folder under the user directory.
pub const PANEL_OPACITY_FILE: &str = "debug_panels.toml";
/// Its name in a `--save-dir`.
pub const SAVE_DIR_PANEL_OPACITY_FILE: &str = "debug_panels.user.toml";

/// How long after the slider stops the file is written.
const WRITE_AFTER: Duration = Duration::from_millis(500);

/// Where the opacity is kept, and the value last read or written.
pub(super) struct PanelOpacity {
    /// The file, once the start decided it; `None` keeps it in memory.
    file: Option<PathBuf>,
    /// What the file holds (1 with no file): a value the context differs
    /// from is written.
    saved: f32,
    debounce: SaveDebounce,
    /// The last write failure said, so one that lasts is said once.
    error: Option<String>,
}

impl Default for PanelOpacity {
    fn default() -> Self {
        Self {
            file: None,
            saved: 1.0,
            debounce: SaveDebounce::new(WRITE_AFTER),
            error: None,
        }
    }
}

/// The opacity file: see the module's docs.
pub fn panel_opacity_path(save_dir: Option<&Path>, config_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = save_dir {
        return Some(dir.join(SAVE_DIR_PANEL_OPACITY_FILE));
    }
    Some(config_dir?.join("flint").join(PANEL_OPACITY_FILE))
}

/// The opacity a file holds (`None` for a file without one), or why it
/// can't be read.
pub fn parse_panel_opacity(text: &str) -> Result<Option<f32>, String> {
    let table: toml::Table = text
        .parse()
        .map_err(|e: toml::de::Error| e.message().to_string())?;
    let Some(value) = table.get("opacity") else {
        return Ok(None);
    };
    flint_core::toml_util::toml_f32(value)
        .map(Some)
        .ok_or_else(|| "`opacity` is not a number".to_string())
}

/// The file's text for an opacity.
pub fn format_panel_opacity(opacity: f32) -> String {
    format!(
        "# How opaque the debug panels (F2, F3, F4) are, {:.2}..1: the slider at the head of the panels.\nopacity = {}\n",
        flint_package::hud::PANEL_OPACITY_FLOOR,
        (opacity * 100.0).round() / 100.0
    )
}

/// A path as a log line shows it: the `localStorage` key on the web.
fn shown(path: &Path) -> String {
    if cfg!(target_arch = "wasm32") {
        user_files::storage_key(path)
    } else {
        path.display().to_string()
    }
}

impl PlayerApp {
    /// Read the panels' opacity into egui's context, once at start.
    pub(super) fn load_panel_opacity(&mut self) {
        if self.launch.saves_in_memory {
            return;
        }
        let Some(file) = panel_opacity_path(
            self.launch.save_dir.as_deref(),
            self.saves.user_config_dir.as_deref(),
        ) else {
            return;
        };
        let shown = shown(&file);
        match user_files::read(&file) {
            Ok(Some(text)) => match parse_panel_opacity(&text) {
                Ok(Some(opacity)) => {
                    let kept = flint_package::hud::set_panel_opacity(&self.hud.egui_ctx, opacity);
                    self.saves.panel_opacity.saved = kept;
                }
                Ok(None) => {}
                Err(why) => tracing::warn!(
                    target: "player",
                    "the debug panels' opacity at {shown} doesn't read ({why}); \
                     opaque, and the next change writes over it"
                ),
            },
            Ok(None) => {}
            Err(e) => tracing::warn!(target: "player", "can't read {shown}: {e}"),
        }
        self.saves.panel_opacity.file = Some(file);
    }

    /// Write the panels' opacity if the slider moved it and the debounce
    /// has passed, or now with `force` (a transition, exit).
    pub(super) fn flush_panel_opacity(&mut self, force: bool) {
        let keep = &mut self.saves.panel_opacity;
        if keep.file.is_none() {
            return;
        }
        let opacity = flint_package::hud::panel_opacity(&self.hud.egui_ctx);
        if opacity == keep.saved {
            return;
        }
        let now = Instant::now();
        keep.debounce.note_dirty(now);
        if !keep.debounce.should_flush(now, force) {
            return;
        }
        keep.saved = opacity;
        let Some(file) = keep.file.clone() else {
            return;
        };
        let written = {
            let _note =
                flint_core::frame_notes::begin(flint_core::frame_notes::NoteKind::Save, || {
                    "debug panel opacity".to_string()
                });
            user_files::write(&file, &format_panel_opacity(opacity))
        };
        match written {
            Ok(()) => keep.error = None,
            Err(e) => {
                let message = format!("failed to save {}: {e}", shown(&file));
                if keep.error.as_deref() != Some(message.as_str()) {
                    tracing::warn!(target: "player", "{message}");
                    keep.error = Some(message);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_reads_back_what_it_wrote() {
        let text = format_panel_opacity(0.6);
        assert!(text.contains("opacity = 0.6\n"), "{text}");
        assert_eq!(parse_panel_opacity(&text).unwrap(), Some(0.6));
        assert_eq!(parse_panel_opacity("opacity = 1\n").unwrap(), Some(1.0));
        assert_eq!(parse_panel_opacity("# nothing yet\n").unwrap(), None);
        assert!(parse_panel_opacity("opacity = \"half\"")
            .unwrap_err()
            .contains("opacity"));
        assert!(parse_panel_opacity("opacity = ").is_err());
    }

    #[test]
    fn the_file_is_the_engines_else_the_save_dirs() {
        let config = Path::new("cfg");
        assert_eq!(
            panel_opacity_path(None, Some(config)).unwrap(),
            config.join("flint").join("debug_panels.toml")
        );
        assert_eq!(
            panel_opacity_path(Some(Path::new("runs")), Some(config)).unwrap(),
            Path::new("runs").join("debug_panels.user.toml")
        );
        assert_eq!(panel_opacity_path(None, None), None);
    }

    /// F2's overlay takes the opacity F3/F4's slider sets.
    #[test]
    fn the_f2_overlays_fill_follows_the_panels_opacity() {
        let opaque = super::super::frame::overlay_frame(1.0).fill;
        assert_eq!(opaque.a(), 209, "F2's own dark, at full opacity");
        let ctx = egui::Context::default();
        for opacity in [0.5, flint_package::hud::PANEL_OPACITY_FLOOR] {
            flint_package::hud::set_panel_opacity(&ctx, opacity);
            let fill =
                super::super::frame::overlay_frame(flint_package::hud::panel_opacity(&ctx)).fill;
            assert_eq!(fill.a(), (209.0 * opacity).round() as u8, "at {opacity}");
        }
    }

    fn app(user_dir: &Path) -> PlayerApp {
        let mut app = PlayerApp::new(
            flint_ecs::FlintWorld::new(),
            "loose.scene.toml".into(),
            false,
            None,
            None,
        );
        app.saves.user_config_dir = Some(user_dir.to_path_buf());
        app
    }

    /// A run sets the slider, exits, and the next run opens at it.
    #[test]
    #[allow(clippy::disallowed_methods)] // a test reads its own files off the disk
    fn the_opacity_set_in_one_run_is_the_next_runs() {
        let dir = std::env::temp_dir().join(format!(
            "flint-panel-opacity-{}-{}",
            std::process::id(),
            web_time::SystemTime::now()
                .duration_since(web_time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut first = app(&dir);
        first.load_panel_opacity();
        assert_eq!(
            flint_package::hud::panel_opacity(&first.hud.egui_ctx),
            1.0,
            "no file: opaque"
        );
        // The slider moves; within the debounce nothing is written yet
        flint_package::hud::set_panel_opacity(&first.hud.egui_ctx, 0.35);
        first.flush_panel_opacity(false);
        let file = dir.join("flint").join(PANEL_OPACITY_FILE);
        assert!(!file.exists(), "a drag isn't written every frame");
        first.flush_panel_opacity(true);
        assert_eq!(
            parse_panel_opacity(&std::fs::read_to_string(&file).unwrap()).unwrap(),
            Some(0.35)
        );

        let mut second = app(&dir);
        second.load_panel_opacity();
        assert_eq!(
            flint_package::hud::panel_opacity(&second.hud.egui_ctx),
            0.35
        );
        // Unmoved, it writes nothing more
        let written = std::fs::metadata(&file).unwrap().modified().unwrap();
        second.flush_panel_opacity(true);
        assert_eq!(
            std::fs::metadata(&file).unwrap().modified().unwrap(),
            written
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
