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
//! 5. Neither: `pictures/` under the saves' root, the app's own files
//!    folder.
//!
//! A host that gave a [`PictureStore`] (`PlayerApp::set_picture_store`)
//! takes the picture in place of 3 to 5 (#2352): Android's player hands it
//! to the media store, so it shows in the gallery under
//! `Pictures/<id or Flint>/`, and the event's `path` is the one the store
//! gives back (`Pictures/Skein/skein.png`; the store, not the player,
//! picks `skein (1).png` for a second one), with its `uri`
//! (`content://media/...`). A store that refuses is `screenshot_failed`
//! with its reason.
//!
//! The web build writes no file: the picture is a download of the same
//! name, `skein.png` (#2351, `web_pictures.rs`).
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

/// Where a host keeps the player's pictures in place of a folder (#2352):
/// Android's media store, through JNI in `flint-android`. Called on the
/// picture writer's thread with the PNG encoded; the frame copy and the
/// encode are the desktop's, only the write differs.
pub type PictureStore = fn(&StoreAsk<'_>) -> Result<StoredPicture, String>;

/// One picture for a [`PictureStore`].
#[derive(Debug, Clone, Copy)]
pub struct StoreAsk<'a> {
    /// The game's folder under the gallery's pictures: its id, the one
    /// saves are keyed on, or `Flint` for a game with none.
    pub folder: &'a str,
    /// The file's name without `.png`: the script's name, or the key's.
    pub stem: &'a str,
    /// The PNG, whole.
    pub png: &'a [u8],
}

/// A picture a [`PictureStore`] kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPicture {
    /// Where the person finds it, as the store gives it back
    /// (`Pictures/Skein/skein.png`), or the file's absolute path.
    pub path: String,
    /// The store's own name for it (a `content://` URI), if it has one.
    pub uri: Option<String>,
}

/// Where a picture goes.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[derive(Debug, Clone)]
pub enum KeepIn {
    /// A folder of the player's own: `<dir>/<stem>.png`, or the first
    /// `-n` free.
    Dir(PathBuf),
    /// The host's store, under the game's folder.
    Store(PictureStore, String),
}

impl KeepIn {
    /// Keep `png`: write it in the folder, or hand it to the store.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn keep(&self, stem: &str, png: &[u8]) -> Result<(PathBuf, Option<String>), String> {
        match self {
            KeepIn::Dir(dir) => write_picture(dir, stem, png).map(|path| (path, None)),
            KeepIn::Store(store, folder) => store(&StoreAsk { folder, stem, png })
                .map(|kept| (PathBuf::from(kept.path), kept.uri)),
        }
    }
}

/// Write a picture whole in `dir` under the first free name (#2349): never
/// over a file, never half a file. Returns its absolute path. A
/// [`PictureStore`] that keeps files of its own (Android 9 and older's
/// public pictures folder) writes through it too.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn write_picture(dir: &Path, stem: &str, png: &[u8]) -> Result<PathBuf, String> {
    #[allow(clippy::disallowed_methods)]
    // the player's own pictures folder, made on the writer thread
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("can't make the folder {}: {e}", dir.display()))?;
    let path = free_path(dir, stem);
    flint_runtime::atomic_file::write_with(&path, |file| std::io::Write::write_all(file, png))
        .map_err(|e| format!("can't write {}: {e}", path.display()))?;
    Ok(std::path::absolute(&path).unwrap_or(path))
}

/// Who named a picture, and so how its file is named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Named {
    /// A script's `save_screenshot(name)`, the name checked by
    /// `picture_name` (no `.png`).
    Script(String),
    /// The `screenshot` action: the game and the time.
    Key,
}

/// One picture asked for, waiting for a frame. The web's is
/// `web_pictures::WebAsk`: a download has no folder.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[derive(Debug, Clone)]
pub struct PictureAsk {
    /// Where it goes.
    pub to: KeepIn,
    /// The file's name without `.png`, before any `-2`.
    pub stem: String,
    /// What the script asked for, for its event.
    pub name: String,
    /// The HUD and UI documents in.
    pub ui: bool,
    /// Times the window's size on each side (#2353): 1 is the frame as
    /// shown; more draws the frame again into a target of its own.
    pub scale: f32,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
impl PictureAsk {
    /// Whether it is drawn again larger than the window, not copied from
    /// the frame shown.
    pub fn scaled(&self) -> bool {
        self.scale > 1.0
    }
}

/// A picture's HUD pass (#2353): its target's size and depth, and how
/// many times the window's pixels a point it draws at.
#[derive(Clone, Copy)]
pub struct PictureHud<'a> {
    pub size: [u32; 2],
    pub depth_view: &'a wgpu::TextureView,
    pub scale: f32,
}

/// egui's input for a picture's pass (#2353): the last pass's, with no
/// events, at its time (so nothing animates on and the window's pass
/// after it steps from where it was), its screen in the same points, and
/// `scale` times the window's pixels a point, so egui lays out the same HUD
/// and rasterises it larger. `window_points` is the window's scale, not the
/// last pass's raw input's: that may be another picture's.
pub(super) fn picture_input(ctx: &egui::Context, window_points: f32, scale: f32) -> egui::RawInput {
    let (mut input, time, dt) = ctx.input(|i| (i.raw.clone(), i.time, i.predicted_dt));
    input.events.clear();
    input.hovered_files.clear();
    input.dropped_files.clear();
    input.time = Some(time);
    input.predicted_dt = dt;
    input.screen_rect = Some(ctx.input(|i| i.viewport_rect()));
    // egui's pixels a point are its zoom times the native scale
    let native = window_points / ctx.zoom_factor().max(0.01);
    let viewport = input.viewports.entry(egui::ViewportId::ROOT).or_default();
    viewport.native_pixels_per_point = Some(native * scale);
    input
}

/// A picture's colour and depth (#2353), at its size: the colour in the
/// frame's format with the HUD's plain twin as a view, as the window's.
#[cfg(not(target_arch = "wasm32"))]
struct PictureTargets {
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    hud_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
}

#[cfg(not(target_arch = "wasm32"))]
impl PictureTargets {
    fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        hud_format: wgpu::TextureFormat,
        (width, height): (u32, u32),
    ) -> Self {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let view_formats: &[wgpu::TextureFormat] = if hud_format == format {
            &[]
        } else {
            std::slice::from_ref(&hud_format)
        };
        let color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Picture Color"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats,
        });
        let color_view = color.create_view(&wgpu::TextureViewDescriptor::default());
        let hud_view = color.create_view(&wgpu::TextureViewDescriptor {
            format: Some(hud_format),
            ..Default::default()
        });
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Picture Depth"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            color,
            color_view,
            hud_view,
            depth_view,
        }
    }
}

/// The scale a picture is drawn at: `scale`, held so that neither side of
/// `frame` at it passes `max_side`, and its size in pixels.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn picture_size(frame: [u32; 2], scale: f32, max_side: u32) -> (f32, (u32, u32)) {
    let widest = frame[0].max(frame[1]).max(1) as f32;
    let held = scale.min(max_side as f32 / widest).max(1.0);
    let side = |px: u32| ((px as f32 * held).round() as u32).clamp(1, max_side);
    (held, (side(frame[0]), side(frame[1])))
}

/// A picture written, or why not, for scripts' `on_event`.
#[derive(Debug, Clone, PartialEq)]
pub struct PictureDone {
    pub name: String,
    pub result: Result<Saved, String>,
}

/// A picture kept.
#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    /// Its absolute path, or where a store says it is.
    pub path: PathBuf,
    /// A store's URI for it (`content://media/...` on Android).
    pub uri: Option<String>,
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
                if let Some(uri) = &saved.uri {
                    data.insert("uri".into(), uri.clone().into());
                }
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
        let folder = self.picture_folder();
        if let Some(pictures) = user_files::pictures_dir() {
            return pictures.join(folder);
        }
        if let Some(config) = user_files::config_dir().filter(|_| !cfg!(target_os = "android")) {
            return config.join(folder).join(PICTURES);
        }
        super::persist::save_root(&self.core.project, &self.core.scene_path).join(PICTURES)
    }

    /// Where the next picture goes: [`Self::pictures_dir`], unless the host
    /// gave a [`PictureStore`] and no folder was named for the run (a
    /// playtest's `--pictures-dir`, `--save-dir`).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    fn keep_in(&self) -> KeepIn {
        match self.picture_store {
            Some(store) if self.launch.pictures_dir.is_none() && self.launch.save_dir.is_none() => {
                KeepIn::Store(store, self.picture_folder().to_string())
            }
            _ => KeepIn::Dir(self.pictures_dir()),
        }
    }

    /// The game's folder under a pictures folder: its id, else `Flint`.
    fn picture_folder(&self) -> &str {
        super::persist::save_id(&self.core.project, &self.input.config().game_id)
            .and_then(|id| super::persist::user_folder_name(id).ok())
            .unwrap_or(NO_ID_FOLDER)
    }

    /// Keep the player's pictures in `store` in place of a folder (#2352):
    /// Android's media store, so they show in the gallery. A playtest's
    /// `--pictures-dir` and `--save-dir` still name a folder.
    pub fn set_picture_store(&mut self, store: PictureStore) {
        self.picture_store = Some(store);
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
    /// (a run that draws none), scripts hear why at once.
    pub(super) fn ask_picture(&mut self, named: Named, ui: bool, scale: f32) {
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
            // The web's picture is the canvas, as drawn (#2351)
            if scale > 1.0 {
                tracing::warn!(
                    target: "player",
                    "[picture] '{name}': scale isn't drawn on the web; the picture is the canvas's size"
                );
            }
            self.web_pictures
                .ask(super::web_pictures::WebAsk { stem, name, ui });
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
            let to = self.keep_in();
            self.frame_grabs.ask_picture(PictureAsk {
                to,
                stem,
                name,
                ui,
                scale,
            });
        }
    }

    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    fn picture_failed(&mut self, name: String, why: String) {
        let done = PictureDone {
            name,
            result: Err(why),
        };
        self.hear_picture(done);
    }

    pub(super) fn hear_picture(&mut self, done: PictureDone) {
        match &done.result {
            Ok(saved) => tracing::info!(
                target: "player",
                "[picture] {}{} ({}x{})",
                saved.path.display(),
                saved.uri.as_ref().map(|u| format!(" ({u})")).unwrap_or_default(),
                saved.width,
                saved.height
            ),
            Err(why) => {
                tracing::warn!(target: "player", "[picture] '{}' not saved: {why}", done.name)
            }
        }
        self.core.events.push(done.event());
    }

    /// Draw each picture asked for larger than the window (#2353): the
    /// frame `tick` stepped, again, into a target `scale` times the
    /// window's size (`SceneRenderer::encode_frame_at`, the scene's
    /// size-keyed state its own), its HUD in a pass of its own at `scale`
    /// times the pixels a point, then copied on the grab path, each its own
    /// submission. Called at the top of the frame's draw, before the
    /// window's: so egui's last pass of the frame is the window's, and the
    /// window's frame is drawn as it would be with no picture.
    ///
    /// One draw a scale and `ui` asked this frame. It can't be cheap: the
    /// frame is drawn twice, so the frame it lands on is longer, said as a
    /// tooling note (`NoteKind::Screenshot`), never a hitch the game is
    /// blamed for. Every staging buffer out, it waits for the next frame.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn draw_scaled_pictures(&mut self) {
        let (device, queue, format, hud_format, frame, copyable) =
            match (&self.render_context, self.offscreen) {
                (Some(c), _) => (
                    c.device.clone(),
                    c.queue.clone(),
                    c.view_format,
                    c.hud_format,
                    [c.config.width, c.config.height],
                    c.surface_copyable,
                ),
                (None, Some(g)) => (
                    g.device.clone(),
                    g.queue.clone(),
                    g.format,
                    g.format.remove_srgb_suffix(),
                    [g.width, g.height],
                    true,
                ),
                (None, None) => return,
            };
        let groups = self.frame_grabs.take_scaled(copyable);
        if groups.is_empty() {
            return;
        }
        let asked: Vec<String> = groups.iter().map(|((s, _), _)| format!("x{s}")).collect();
        let _note =
            flint_core::frame_notes::begin(flint_core::frame_notes::NoteKind::Screenshot, || {
                format!("picture {}", asked.join(", "))
            });
        flint_core::scope!("scaled_picture");
        let at = super::frame_grab::GrabClock {
            game_time: self.core.clock.total_time,
            stepped: self.core.clock.frame_step.is_some(),
        };
        let max_side = device.limits().max_texture_dimension_2d;
        for ((scale, ui), asks) in groups {
            let (held, size) = picture_size(frame, scale, max_side);
            if !self.frame_grabs.has_room(size.0, size.1) {
                self.frame_grabs.ask_again(asks);
                continue;
            }
            if held < scale {
                tracing::warn!(
                    target: "player",
                    "[picture] drawn at x{held}, not x{scale}: {}x{} is this GPU's largest picture",
                    max_side,
                    max_side
                );
            }
            let Some(renderer) = self.scene_renderer.as_mut() else {
                for ask in asks {
                    self.picture_failed(ask.name, "no renderer to draw it larger".into());
                }
                continue;
            };
            let targets = PictureTargets::new(&device, format, hud_format, size);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Picture Encoder"),
            });
            let points = renderer.pixels_per_point() * held;
            renderer.encode_frame_at(
                &device,
                &queue,
                &mut encoder,
                size,
                points,
                &targets.depth_view,
                &self.camera,
                &targets.color_view,
                Some(&self.core.world),
            );
            if ui {
                let hud = PictureHud {
                    size: [size.0, size.1],
                    depth_view: &targets.depth_view,
                    scale: held,
                };
                self.render_hud_pass(&targets.hud_view, &mut encoder, Some(hud));
            }
            if let Err(asks) =
                self.frame_grabs
                    .copy_scaled(&device, &mut encoder, &targets.color, asks, at)
            {
                self.frame_grabs.ask_again(asks);
            }
            queue.submit(std::iter::once(encoder.finish()));
        }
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
            self.ask_picture(Named::Key, true, 1.0);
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

    /// A store that keeps nothing and says where it would have: the media
    /// store's answer, as Android's gives it.
    fn gallery(ask: &StoreAsk<'_>) -> Result<StoredPicture, String> {
        assert_eq!(ask.png, b"png", "the store gets the encoded PNG whole");
        Ok(StoredPicture {
            path: format!("Pictures/{}/{} (1).png", ask.folder, ask.stem),
            uri: Some("content://media/external/images/media/7".into()),
        })
    }

    fn refusing(_: &StoreAsk<'_>) -> Result<StoredPicture, String> {
        Err("the media store refused the picture".into())
    }

    #[test]
    fn a_store_keeps_the_picture_and_says_where() {
        let to = KeepIn::Store(gallery, "Skein".into());
        let (path, uri) = to.keep("skein", b"png").unwrap();
        assert_eq!(path, PathBuf::from("Pictures/Skein/skein (1).png"));
        assert_eq!(
            uri.as_deref(),
            Some("content://media/external/images/media/7")
        );
        let to = KeepIn::Store(refusing, "Skein".into());
        assert_eq!(
            to.keep("skein", b"png"),
            Err("the media store refused the picture".into())
        );
    }

    #[test]
    fn a_folder_named_for_the_run_comes_before_the_store() {
        let mut app = PlayerApp::new(
            flint_ecs::FlintWorld::new(),
            "levels/skein.scene.toml".into(),
            false,
            None,
            None,
        );
        assert!(
            matches!(app.keep_in(), KeepIn::Dir(_)),
            "no store: a folder"
        );
        app.set_picture_store(gallery);
        match app.keep_in() {
            KeepIn::Store(_, folder) => assert_eq!(folder, NO_ID_FOLDER),
            other => panic!("the store, under the game's folder: {other:?}"),
        }
        let dir = std::env::temp_dir().join("flint-2352-save-dir");
        app.launch.save_dir = Some(dir.clone());
        match app.keep_in() {
            KeepIn::Dir(d) => assert_eq!(d, dir.join(PICTURES)),
            other => panic!("--save-dir's folder: {other:?}"),
        }
        app.launch.save_dir = None;
        app.launch.pictures_dir = Some(dir.clone());
        assert!(matches!(app.keep_in(), KeepIn::Dir(d) if d == dir));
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
                uri: None,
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
        assert!(data.get("uri").is_none(), "a file has no uri");
        let stored = PictureDone {
            name: "skein".into(),
            result: Ok(Saved {
                path: PathBuf::from("Pictures/Skein/skein.png"),
                uri: Some("content://media/external/images/media/7".into()),
                width: 64,
                height: 32,
            }),
        };
        let GameEvent::Custom { data, .. } = stored.event() else {
            panic!("a custom event")
        };
        assert_eq!(data["path"].as_str(), Some("Pictures/Skein/skein.png"));
        assert_eq!(
            data["uri"].as_str(),
            Some("content://media/external/images/media/7")
        );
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
