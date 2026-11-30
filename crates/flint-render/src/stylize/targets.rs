//! The styles' own textures: their intermediates and history. The stage
//! ping-pong the styles draw through is the post chain's
//! ([`StageTargets`](crate::post_targets::StageTargets), #1912), which the
//! style frame borrows. These live beside the chain's resources, in the
//! style frame's state for the view, made the first frame a style asks for
//! one (a run with no style makes none), and go with the old size on a
//! resize, as every bind group cached over one does. A render-scale step
//! keeps the surface's size, so it keeps the set (#270): display-stage
//! textures, and the history in them, carry on, and HDR-stage ones are
//! remade at the scene's new size the next time they're asked for.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub use crate::post_targets::{TargetEntry, TargetSummary};

/// A texture and its default view: the chain's
/// [`PostTexture`](crate::post_targets::PostTexture), so a style's own
/// textures and the stage's ping-pong are one kind.
pub type StyleTexture = crate::post_targets::PostTexture;

/// The textures a style draws into that it holds itself, outside
/// [`StyleTargets`] (#1161: ASCII's edge cells and their history, its tone
/// statistics), noted as it draws them while a frame is captured, so the
/// capture can read them after the style's part
/// ([`StylePass::held_targets`](super::StylePass::held_targets)). Off,
/// [`note`](Self::note) reads one flag.
#[derive(Default)]
pub struct HeldTargets {
    recording: AtomicBool,
    noted: Mutex<Vec<(&'static str, wgpu::Texture)>>,
}

impl HeldTargets {
    /// `texture` holds what this part drew into the target `id` (a
    /// description's target id: `<style>.<name>`). Note it after the pass
    /// that writes it, and only on a frame that writes it, so a capture
    /// never reads a texture left over from an earlier frame as this one's.
    pub fn note(&self, id: &'static str, texture: &wgpu::Texture) {
        if !self.recording.load(Ordering::Relaxed) {
            return;
        }
        let mut noted = self.noted.lock().unwrap_or_else(|e| e.into_inner());
        match noted.iter_mut().find(|(n, _)| *n == id) {
            Some(slot) => slot.1 = texture.clone(),
            None => noted.push((id, texture.clone())),
        }
    }

    /// Start noting: the capture is about to run the style's part.
    pub(crate) fn begin(&self) {
        self.noted.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.recording.store(true, Ordering::Relaxed);
    }

    /// Stop noting, and what was noted since [`begin`](Self::begin), in the
    /// order first noted.
    pub(crate) fn end(&self) -> Vec<(&'static str, wgpu::Texture)> {
        self.recording.store(false, Ordering::Relaxed);
        std::mem::take(&mut *self.noted.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// Textures by name and format, made on first use.
#[derive(Default)]
pub struct StyleTargets {
    textures: Mutex<HashMap<(&'static str, wgpu::TextureFormat), Arc<StyleTexture>>>,
    /// While a frame is captured (#1085): each name asked for since the
    /// last [`take_touched`](Self::take_touched), so the capture can tap a
    /// style's own targets (a user style's included) after the style draws.
    /// Off, `get` reads one flag.
    recording: AtomicBool,
    touched: Mutex<Vec<&'static str>>,
}

impl StyleTargets {
    /// The texture `name` in `format`, `width` x `height`. A name asked
    /// for at a second size is made again: an HDR-stage target after a
    /// render-scale step (the bind groups over the old one went with the
    /// resources it was kept from), or a caller drawing one chain at two
    /// sizes, which nothing does (so it's logged).
    pub fn get(
        &self,
        device: &wgpu::Device,
        name: &'static str,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Arc<StyleTexture> {
        let (width, height) = (width.max(1), height.max(1));
        if self.recording.load(Ordering::Relaxed) {
            let mut touched = self.touched.lock().unwrap_or_else(|e| e.into_inner());
            if !touched.contains(&name) {
                touched.push(name);
            }
        }
        let mut textures = self.textures.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = textures.get(&(name, format)) {
            if (t.width, t.height) == (width, height) {
                return t.clone();
            }
            tracing::debug!(
                "style target {name} asked for at {width}x{height}, made at {}x{}",
                t.width,
                t.height
            );
        }
        let made = Arc::new(crate::post_targets::post_texture(
            device, name, format, width, height,
        ));
        textures.insert((name, format), made.clone());
        made
    }

    /// Record each name asked for, while a frame is captured (#1085).
    pub(crate) fn record_touches(&self, on: bool) {
        // Every frame says whether it records: one load when nothing changes
        if !on && !self.recording.load(Ordering::Relaxed) {
            return;
        }
        self.recording.store(on, Ordering::Relaxed);
        self.touched
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// The names asked for since the last call, in the order first asked.
    pub(crate) fn take_touched(&self) -> Vec<&'static str> {
        if !self.recording.load(Ordering::Relaxed) {
            return Vec::new();
        }
        std::mem::take(&mut *self.touched.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// The texture named `name`, in whichever format it was made (a name is
    /// made in one format by everything that asks for it).
    pub(crate) fn texture(&self, name: &str) -> Option<wgpu::Texture> {
        let textures = self.textures.lock().ok()?;
        let mut found: Vec<_> = textures
            .iter()
            .filter(|((n, _), _)| *n == name)
            .map(|((_, f), t)| (format!("{f:?}"), t.texture.clone()))
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found.into_iter().next().map(|(_, t)| t)
    }

    /// How many textures it holds.
    pub fn len(&self) -> usize {
        self.textures.lock().map_or(0, |t| t.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// What it holds: how many textures, their bytes, and how many of them
    /// are `width` x `height` in `format` (the display stage's full-size
    /// textures, #302). Textures stay until a resize, so this is everything
    /// any configuration since then has asked for.
    pub fn summary(&self, format: wgpu::TextureFormat, width: u32, height: u32) -> TargetSummary {
        TargetSummary::of(&self.entries(), format, width, height)
    }

    /// Every texture it holds, by name (#412): what each costs, for
    /// `--gpu-time` and the F3 panel.
    pub fn entries(&self) -> Vec<TargetEntry> {
        let Ok(textures) = self.textures.lock() else {
            return Vec::new();
        };
        let mut entries: Vec<TargetEntry> = textures
            .iter()
            .map(|((name, format), t)| TargetEntry::of(name, *format, t.width, t.height))
            .collect();
        entries.sort_by(|a, b| a.name.cmp(b.name));
        entries
    }
}
