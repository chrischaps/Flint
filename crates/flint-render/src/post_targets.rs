//! The post chain's own targets (#1912, ADR 0143 section 1): the textures
//! the chain hands from one of its passes to the next when a style stage
//! sits between them, and what the HDR stage hands back.
//!
//! The chain draws the scene into its HDR buffer, then (with the style
//! frame's HDR stage between) bloom and the composite read the scene, the
//! composite draws the display picture (with the display stage between)
//! and FXAA resolves it. Each of those hand-offs is a texture here, made
//! the first frame a stage asks for it and kept until a resize:
//!
//! - the HDR stage's ping-pong (`HdrPing(0)`, `HdrPing(1)`): where the
//!   stage leaves its result, which bloom and the composite read;
//! - the composite's output when display styles follow it (`DisplayIn`),
//!   and the display stage's ping (`DisplayPing`); FXAA's input is
//!   [`FxaaResources`](crate::postprocess::FxaaResources), the chain's too.
//!
//! The style frame borrows them ([`StyleFrame`](crate::stylize::StyleFrame)
//! holds a `&StageTargets`); its styles' own textures are
//! [`StyleTargets`](crate::stylize::StyleTargets), which the chain never
//! holds or reads. Nothing here names a style: whether one ran is the
//! [`HdrStage`] the frame hands back.

use crate::gpu_counts::CountedDevice;
use std::sync::{Arc, Mutex};

/// A texture and its default view.
pub struct PostTexture {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
}

/// A view a pass reads, with an id that's stable for as long as the
/// chain's bind groups are (the bind cache keys groups over it by the id).
pub struct PostInput<'a> {
    pub view: &'a wgpu::TextureView,
    pub id: u64,
}

/// Ids of the views a pass's input can be, for keying bind groups.
pub mod input_id {
    /// The scene's HDR buffer.
    pub const HDR: u64 = 0;
    /// The HDR stage's ping targets: `HDR_PING + n`.
    pub const HDR_PING: u64 = 1;
    /// What the composite writes when display styles follow it.
    pub const DISPLAY_IN: u64 = 3;
    /// The display stage's ping targets: `DISPLAY_PING + n`.
    pub const DISPLAY_PING: u64 = 4;
    /// FXAA's intermediate, when the display stage draws through it (#302).
    pub const FXAA_IN: u64 = 6;
}

/// One of the chain's hand-off textures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageTarget {
    /// The HDR stage's ping-pong, at the scene's size in `HDR_FORMAT`.
    HdrPing(u8),
    /// What the composite draws when display styles follow it, at the
    /// output's size in its format.
    DisplayIn,
    /// The display stage's ping-pong, beside `DisplayIn`.
    DisplayPing(u8),
}

impl StageTarget {
    /// Every one, in the order they're kept.
    pub const ALL: [StageTarget; 5] = [
        StageTarget::HdrPing(0),
        StageTarget::HdrPing(1),
        StageTarget::DisplayIn,
        StageTarget::DisplayPing(0),
        StageTarget::DisplayPing(1),
    ];

    /// Its texture's label and its id in a frame's description (#1084),
    /// the names the style chain gave them before the chain owned them.
    pub fn name(self) -> &'static str {
        match self {
            StageTarget::HdrPing(n) => ["style hdr ping 0", "style hdr ping 1"][n as usize & 1],
            StageTarget::DisplayIn => "style display in",
            StageTarget::DisplayPing(n) => {
                ["style display ping 0", "style display ping 1"][n as usize & 1]
            }
        }
    }

    /// Its view's [`input_id`].
    pub fn id(self) -> u64 {
        match self {
            StageTarget::HdrPing(n) => input_id::HDR_PING + u64::from(n & 1),
            StageTarget::DisplayIn => input_id::DISPLAY_IN,
            StageTarget::DisplayPing(n) => input_id::DISPLAY_PING + u64::from(n & 1),
        }
    }

    fn index(self) -> usize {
        match self {
            StageTarget::HdrPing(n) => (n & 1) as usize,
            StageTarget::DisplayIn => 2,
            StageTarget::DisplayPing(n) => 3 + (n & 1) as usize,
        }
    }
}

/// The chain's hand-off textures, each made on first use. They live in
/// the chain's resources, which a resize rebuilds; a render-scale step
/// keeps the surface's size, so it keeps them (#270), and an HDR ping is
/// made again at the scene's new size the next time it's asked for.
#[derive(Default)]
pub struct StageTargets {
    slots: [Mutex<Option<Arc<PostTexture>>>; 5],
}

impl StageTargets {
    /// `target` in `format`, `width` x `height`: kept, or made (again, at
    /// a new size or format).
    pub fn get(
        &self,
        device: &wgpu::Device,
        target: StageTarget,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Arc<PostTexture> {
        let (width, height) = (width.max(1), height.max(1));
        let mut slot = self.slots[target.index()]
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(t) = slot.as_ref() {
            if (t.width, t.height, t.texture.format()) == (width, height, format) {
                return t.clone();
            }
        }
        let made = Arc::new(post_texture(device, target.name(), format, width, height));
        *slot = Some(made.clone());
        made
    }

    /// The texture a description's target id names, if it is one of these
    /// and made.
    pub(crate) fn texture(&self, name: &str) -> Option<wgpu::Texture> {
        let target = StageTarget::ALL.into_iter().find(|t| t.name() == name)?;
        self.made(target).map(|t| t.texture.clone())
    }

    fn made(&self, target: StageTarget) -> Option<Arc<PostTexture>> {
        self.slots[target.index()]
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Every one made, by name, with what it costs (#412).
    pub fn entries(&self) -> Vec<TargetEntry> {
        StageTarget::ALL
            .into_iter()
            .filter_map(|target| {
                let t = self.made(target)?;
                Some(TargetEntry::of(
                    target.name(),
                    t.texture.format(),
                    t.width,
                    t.height,
                ))
            })
            .collect()
    }
}

/// A texture the chain or a style draws into, made the way every one of
/// them is: a render target a later pass samples, copied out by a frame
/// capture (#1085) and written back into by a style's replay (#1136).
pub(crate) fn post_texture(
    device: &wgpu::Device,
    label: &str,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
) -> PostTexture {
    let texture = device.create_texture_counted(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    PostTexture {
        texture,
        view,
        width,
        height,
    }
}

/// What the style frame's HDR stage handed the chain (#1912): the target
/// holding its result, if a style ran, and whether a style that ran says
/// bloom reads it (#300). The chain reads these, never the styles.
#[derive(Default)]
pub struct HdrStage {
    /// The texture the stage left its result in, with its input id.
    pub result: Option<(Arc<PostTexture>, u64)>,
    /// Bloom's threshold reads the result, not the plain scene.
    pub feeds_bloom: bool,
    /// The result's id in the frame's description (`hdr_scene` when no
    /// style ran).
    pub result_name: &'static str,
}

impl HdrStage {
    /// No style ran: the scene is the HDR buffer.
    pub fn none() -> Self {
        Self {
            result: None,
            feeds_bloom: false,
            result_name: "hdr_scene",
        }
    }

    /// Whether a style ran, so the scene the composite reads isn't the
    /// picture the fog veil was drawn over (#513).
    pub fn ran(&self) -> bool {
        self.result.is_some()
    }

    /// The scene the composite reads: the stage's result, or `hdr`.
    pub fn scene<'a>(&'a self, hdr: &'a wgpu::TextureView) -> PostInput<'a> {
        match &self.result {
            Some((t, id)) => PostInput {
                view: &t.view,
                id: *id,
            },
            None => PostInput {
                view: hdr,
                id: input_id::HDR,
            },
        }
    }

    /// What bloom's threshold reads: the stage's result when a style that
    /// ran feeds bloom, else `hdr`, the unstylized scene.
    pub fn bloom_source<'a>(&'a self, hdr: &'a wgpu::TextureView) -> PostInput<'a> {
        if self.feeds_bloom {
            self.scene(hdr)
        } else {
            PostInput {
                view: hdr,
                id: input_id::HDR,
            }
        }
    }

    /// The description's id of what [`bloom_source`](Self::bloom_source)
    /// reads.
    pub fn bloom_source_name(&self) -> &'static str {
        if self.feeds_bloom && self.ran() {
            self.result_name
        } else {
            "hdr_scene"
        }
    }
}

/// One texture of a target listing ([`StageTargets::entries`], the styles'
/// own `StyleTargets::entries`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetEntry {
    pub name: &'static str,
    pub format: wgpu::TextureFormat,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}

impl TargetEntry {
    /// `name` at its size, with its bytes.
    pub fn of(name: &'static str, format: wgpu::TextureFormat, width: u32, height: u32) -> Self {
        TargetEntry {
            name,
            format,
            width,
            height,
            bytes: u64::from(width)
                * u64::from(height)
                * u64::from(format.block_copy_size(None).unwrap_or(4)),
        }
    }

    /// `name  WxH  format  1.2 MB`, for a report.
    pub fn line(&self) -> String {
        format!(
            "{}  {}x{}  {:?}  {:.2} MB",
            self.name,
            self.width,
            self.height,
            self.format,
            self.bytes as f64 / (1024.0 * 1024.0)
        )
    }
}

/// How many textures a listing holds, their bytes, and how many of them
/// are `width` x `height` in `format` (the display stage's full-size
/// textures, #302).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TargetSummary {
    pub count: u32,
    pub bytes: u64,
    pub full_size: u32,
}

impl TargetSummary {
    /// The summary of `entries`, counting those of `format` at
    /// `width` x `height` as full size.
    pub fn of(
        entries: &[TargetEntry],
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let mut summary = TargetSummary::default();
        for e in entries {
            summary.count += 1;
            summary.bytes += e.bytes;
            if (e.format, e.width, e.height) == (format, width, height) {
                summary.full_size += 1;
            }
        }
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_target_has_its_own_slot_name_and_id() {
        let mut slots: Vec<usize> = StageTarget::ALL.iter().map(|t| t.index()).collect();
        slots.dedup();
        assert_eq!(slots, vec![0, 1, 2, 3, 4]);
        let ids: Vec<u64> = StageTarget::ALL.iter().map(|t| t.id()).collect();
        assert_eq!(ids, vec![1, 2, 3, 4, 5]);
        assert!(!ids.contains(&input_id::HDR) && !ids.contains(&input_id::FXAA_IN));
        for t in StageTarget::ALL {
            assert_eq!(
                StageTarget::ALL
                    .iter()
                    .filter(|o| o.name() == t.name())
                    .count(),
                1
            );
        }
    }

    #[test]
    fn with_no_style_run_the_chain_reads_its_own_scene() {
        let none = HdrStage::none();
        assert!(!none.ran());
        assert_eq!(none.bloom_source_name(), "hdr_scene");
    }
}
