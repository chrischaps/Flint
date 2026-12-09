//! What a captured frame needs besides the world to be drawn again (#1086,
//! ADR 0126 decision 4): the state the renderer holds that the world doesn't.
//!
//! - **Skinning, from the GPU.** Every entity's bone palette, shadow palette
//!   and echo palettes with their opacities. Living props write their bones
//!   with `write_entity_bones`, which keeps no CPU copy, so the palettes are
//!   copied out of the bone buffers (made `COPY_SRC` for it) into staging
//!   buffers recorded in the frame's own encoder, after the frame's draws, and
//!   read back as [`FrameCapture`](crate::frame_capture::FrameCapture)'s
//!   images are: mapped once the frame is submitted, polled on the frames
//!   after, never waited on by a window. An asset's shared palette (an entity
//!   that never had its own) is kept on the CPU already and is copied from
//!   there.
//! - **What the renderer keeps across frames**, as data: motion holds' kept
//!   matrices and ticks (a fresh `MotionHold` would draw the live matrix),
//!   part tints, softness and which entities' echoes only lighten, the drawn
//!   config's style settings, the quality, MSAA, render scale, debug mode,
//!   the selected entity and whether the floor grid was drawn.
//!
//! Everything is keyed by entity **name** (ADR 0126: ids move between a
//! captured world and its replay). A host starts one with
//! [`SceneRenderer::capture_replay_state`] after the frame's last draw is
//! recorded, and takes the palettes with [`ReplayStateCapture::read`] once
//! [`ReplayStateCapture::poll`] says they are mapped. Nothing here runs on a
//! frame nobody captures.
//!
//! The files a host writes from it, and their layout, are in
//! [`ReplayRenderer`]'s and [`PaletteEntry`]'s docs; `inputs.json` holds the
//! [`ReplayRenderer`] beside the host's own inputs.
//!
//! [`SceneRenderer::capture_replay_state`]: crate::SceneRenderer::capture_replay_state

use crate::gpu_counts::{CountedBuffer, CountedDevice};
use flint_ecs::FlintWorld;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

/// One bone matrix, column-major as the shaders read it.
pub type BoneMatrix = [[f32; 4]; 4];

/// Which palette of an entity a [`PaletteEntry`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PaletteKind {
    /// The bones it is drawn with (`write_entity_bones`, `update_bone_matrices`).
    #[default]
    Bones,
    /// The bones its shadow is drawn with, when they differ.
    Shadow,
    /// One of a living prop's echoes (`write_entity_echo_bones`).
    Echo,
}

/// One palette in `replay/skinning.bin`: `count` matrices of 16 little-endian
/// f32 (64 bytes each, column-major), starting `offset` bytes in. The file is
/// the palettes one after another, in this index's order, with nothing
/// between; the index is `inputs.json`'s `renderer.skinning`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaletteEntry {
    pub entity: String,
    pub kind: PaletteKind,
    /// An echo's place in its entity's echoes, in draw order.
    pub echo: Option<usize>,
    /// An echo's opacity.
    pub opacity: Option<f32>,
    pub offset: u64,
    /// Matrices in it: the whole buffer (`MAX_BONES` for an entity's own).
    pub count: u32,
}

/// A motion hold's kept matrix for one entity (#405).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HeldMatrix {
    pub entity: String,
    pub tick: i64,
    pub rate: f32,
    pub matrix: BoneMatrix,
}

/// The tick an entity's bones were last written on under a hold.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HeldBones {
    pub entity: String,
    pub tick: i64,
    pub rate: f32,
}

/// What the renderer's motion hold kept (#405).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MotionHoldState {
    /// The post time stamped this frame, `None` when no host stamped one.
    pub time: Option<f32>,
    /// Who is held, at what rate.
    pub rates: BTreeMap<String, f32>,
    pub matrices: Vec<HeldMatrix>,
    pub bones: Vec<HeldBones>,
}

/// One style's settings as the frame drew them (`StyleSetting`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StyleState {
    pub enabled: bool,
    pub params: BTreeMap<String, f32>,
    pub options: BTreeMap<String, String>,
    pub order: Option<f32>,
    pub feeds_bloom: Option<bool>,
    pub blend: Option<f32>,
    pub follows_tear: bool,
    pub off_everywhere: bool,
    /// Its reveal region, as Rust prints it, when it has one (not yet in a
    /// form a replay reads back: `fresh_only` says so).
    pub reveal: Option<String>,
}

/// The renderer's share of `replay/inputs.json` (its `renderer` table).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplayRenderer {
    /// The drawn config's styles by name (`effective_post_process_config`,
    /// scripts' overrides and the quality caps laid). Its flat keys are the
    /// manifest's `frame.post_process`.
    pub styles: BTreeMap<String, StyleState>,
    /// The drawn config whole, as Rust prints it: every field, the
    /// renderer's own ones (ground fog, the boil) among them, for a reader
    /// that needs one the structured fields leave out.
    pub post_process_debug: String,
    /// Each quality setting as `--quality` writes it.
    pub quality: BTreeMap<String, String>,
    pub msaa: u32,
    pub render_scale: f32,
    pub debug_mode: String,
    /// The entity the selection outline draws round, by name.
    pub selected: Option<String>,
    /// Whether the floor grid was drawn (`set_show_grid`; a still `flint
    /// render` draws it unless `--no-grid`, #1211). A capture from before
    /// this field reads `false`, as its replay always drew.
    pub grid: bool,
    pub motion_hold: MotionHoldState,
    /// The palette index of `replay/skinning.bin` ([`PaletteEntry`]): a
    /// capture from before #1744 (the rig package's section holds them
    /// since, `features.rig`, and its palettes `replay/rig/skinning.bin`).
    /// Read, never written: a new capture leaves it, and the four below,
    /// empty, as a frame with no skinned mesh always did.
    pub skinning: Vec<PaletteEntry>,
    /// Each skinned asset's shared palette (what an entity without its own
    /// buffer draws with), by asset name. Before #1744.
    pub asset_bones: BTreeMap<String, Vec<BoneMatrix>>,
    /// Each entity's part tints. Before #1744.
    pub part_tints: BTreeMap<String, Vec<[f32; 3]>>,
    /// Each entity's part softness (#582). Before #1744.
    pub part_softness: BTreeMap<String, Vec<f32>>,
    /// The entities whose echoes may only add light. Before #1744.
    pub echo_lighten: Vec<String>,
    /// Each style's frame-to-frame history (#1136): its parts, their keys
    /// and the files under `replay/` that hold their textures
    /// ([`crate::stylize::history`]).
    pub style_history: Vec<crate::stylize::history::StyleHistoryState>,
    /// Each render feature's section (ADR 0141 section 9), by its name:
    /// what its `RenderFeature::capture` wrote. Left out when empty, so a
    /// capture without features reads as it did.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub features: BTreeMap<String, serde_json::Value>,
    /// Each render feature's files of its state (#1744: rig's
    /// `skinning.bin`), written under `replay/<feature>/`: their names
    /// here, their bytes once read back ([`ReplayStateCapture::read`]) or
    /// read in ([`read_feature_files`]). Left out when empty.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub feature_files: BTreeMap<String, crate::feature::InputFiles>,
    /// What the auto exposure meter started the frame from (#1920): the
    /// state it found and whether it settled, which a replay writes back
    /// before its draw. Left out for a frame that didn't meter, and absent
    /// in a capture from before it (a replay then settles at once).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposure: Option<crate::auto_exposure::ExposureReplay>,
}

/// A palette copied in the frame's encoder, not yet read.
struct Staged {
    entry: PaletteEntry,
    buffer: CountedBuffer,
}

/// A buffer a render feature copied for one of its files
/// ([`CaptureCx::copy`](crate::feature::CaptureCx::copy)), not yet read.
pub struct StagedFile {
    file: String,
    buffer: CountedBuffer,
}

impl StagedFile {
    /// `source` copied into staging of its own in `encoder`, for `file`.
    pub(crate) fn copy(
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        file: &str,
        source: &wgpu::Buffer,
    ) -> Self {
        let buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("Frame Capture Feature Copy"),
            size: source.size(),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(source, 0, &buffer, 0, source.size());
        Self {
            file: file.to_string(),
            buffer,
        }
    }
}

/// The renderer's replay state from one frame: the CPU part at once, the
/// palettes once read back. See the module docs.
pub struct ReplayStateCapture {
    /// Everything but `skinning`, which [`read`](Self::read) fills.
    pub renderer: ReplayRenderer,
    staged: Vec<Staged>,
    /// The render features' copies (#1744), by feature, in order.
    feature_staged: Vec<(String, StagedFile)>,
    /// The styles' history textures (#1136), copied beside the palettes.
    history: Vec<crate::stylize::history::StagedHistory>,
    /// The meter's state as the frame found it, and whether it settled
    /// (#1920).
    exposure: Option<(StagedFile, bool)>,
    mapped: Arc<AtomicUsize>,
    failed: Arc<AtomicBool>,
    mapping: bool,
}

/// The palettes read back: `skinning.bin`'s bytes and its index; and the
/// styles' history textures (#1136), each file under `replay/` with its
/// bytes (`history/ascii.tone.cells.bin`).
pub struct ReadPalettes {
    pub index: Vec<PaletteEntry>,
    pub bytes: Vec<u8>,
    pub history: Vec<(String, Vec<u8>)>,
}

impl ReplayStateCapture {
    /// Bytes held in staging until read.
    pub fn staging_bytes(&self) -> u64 {
        self.staged.iter().map(|s| s.buffer.size()).sum::<u64>()
            + self
                .feature_staged
                .iter()
                .map(|(_, s)| s.buffer.size())
                .sum::<u64>()
            + self.history.iter().map(|s| s.buffer.size()).sum::<u64>()
            + self.exposure.as_ref().map_or(0, |(s, _)| s.buffer.size())
    }

    /// Ask for every palette to be mapped. Call once the frame is submitted.
    pub fn map(&mut self) {
        if self.mapping {
            return;
        }
        self.mapping = true;
        let buffers = self
            .staged
            .iter()
            .map(|s| &s.buffer)
            .chain(self.feature_staged.iter().map(|(_, s)| &s.buffer))
            .chain(self.history.iter().map(|s| &s.buffer))
            .chain(self.exposure.iter().map(|(s, _)| &s.buffer));
        for buffer in buffers {
            let (mapped, failed) = (self.mapped.clone(), self.failed.clone());
            buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    if result.is_err() {
                        failed.store(true, Ordering::Relaxed);
                    }
                    mapped.fetch_add(1, Ordering::Release);
                });
        }
    }

    /// Whether every palette is mapped.
    pub fn ready(&self) -> bool {
        self.mapping
            && self.mapped.load(Ordering::Acquire)
                == self.staged.len()
                    + self.feature_staged.len()
                    + self.history.len()
                    + usize::from(self.exposure.is_some())
    }

    /// Run the device's callbacks without waiting; whether it's ready.
    pub fn poll(&mut self, device: &wgpu::Device) -> bool {
        self.map();
        if !self.ready() {
            let _ = device.poll(wgpu::PollType::Poll);
        }
        self.ready()
    }

    /// Wait for the palettes: for a host with no frame to keep.
    pub fn wait(&mut self, device: &wgpu::Device) {
        self.map();
        while !self.ready() {
            let _ = crate::wait_for_gpu(device);
        }
    }

    /// Copy the palettes out of mapped memory. `Err` while one isn't mapped
    /// or when one failed to map.
    pub fn read(self) -> Result<(ReplayRenderer, ReadPalettes), String> {
        if !self.ready() {
            return Err("the bone palettes aren't mapped yet: poll until ready".into());
        }
        if self.failed.load(Ordering::Relaxed) {
            return Err("a bone palette failed to map".into());
        }
        let mut bytes = Vec::with_capacity(self.staging_bytes() as usize);
        let mut index = Vec::with_capacity(self.staged.len());
        for s in self.staged {
            let data = s
                .buffer
                .slice(..)
                .get_mapped_range()
                .map_err(|e| format!("bone palette of {}: {e}", s.entry.entity))?;
            let mut entry = s.entry;
            entry.offset = bytes.len() as u64;
            entry.count = (data.len() / std::mem::size_of::<BoneMatrix>()) as u32;
            bytes.extend_from_slice(&data);
            drop(data);
            s.buffer.unmap();
            index.push(entry);
        }
        // Each feature's files, its copies one after another
        let mut files: BTreeMap<(String, String), Vec<u8>> = BTreeMap::new();
        for (feature, s) in self.feature_staged {
            let data = s
                .buffer
                .slice(..)
                .get_mapped_range()
                .map_err(|e| format!("{feature}'s {}: {e}", s.file))?;
            files
                .entry((feature, s.file.clone()))
                .or_default()
                .extend_from_slice(&data);
            drop(data);
            s.buffer.unmap();
        }
        let mut history = Vec::with_capacity(self.history.len());
        for s in self.history {
            let data = s
                .buffer
                .slice(..)
                .get_mapped_range()
                .map_err(|e| format!("style history {}: {e}", s.file))?;
            history.push((s.file.clone(), s.unpadded(&data)));
            drop(data);
            s.buffer.unmap();
        }
        let mut renderer = self.renderer;
        if let Some((s, settled)) = self.exposure {
            let data = s
                .buffer
                .slice(..)
                .get_mapped_range()
                .map_err(|e| format!("auto exposure state: {e}"))?;
            let state = *bytemuck::from_bytes::<crate::auto_exposure::ExposureState>(&data);
            drop(data);
            s.buffer.unmap();
            renderer.exposure = Some(crate::auto_exposure::ExposureReplay { state, settled });
        }
        renderer.skinning = index.clone();
        for ((feature, file), bytes) in files {
            renderer
                .feature_files
                .entry(feature)
                .or_default()
                .put(&file, bytes);
        }
        Ok((
            renderer,
            ReadPalettes {
                index,
                bytes,
                history,
            },
        ))
    }
}

impl ReplayStateCapture {
    /// A capture holding `renderer` and no palettes yet.
    pub(crate) fn new(renderer: ReplayRenderer) -> Self {
        Self {
            renderer,
            staged: Vec::new(),
            feature_staged: Vec::new(),
            history: Vec::new(),
            exposure: None,
            mapped: Arc::new(AtomicUsize::new(0)),
            failed: Arc::new(AtomicBool::new(false)),
            mapping: false,
        }
    }

    /// Keep a render feature's copies (#1744), to read back with the rest.
    pub(crate) fn stage_feature(&mut self, feature: &str, staged: Vec<StagedFile>) {
        self.feature_staged
            .extend(staged.into_iter().map(|s| (feature.to_string(), s)));
    }

    /// Keep the styles' history (#1136): their states, written into
    /// `inputs.json`, and the copies of their textures staged in the
    /// frame's encoder.
    pub(crate) fn stage_history(
        &mut self,
        states: Vec<crate::stylize::history::StyleHistoryState>,
        staged: Vec<crate::stylize::history::StagedHistory>,
    ) {
        self.renderer.style_history = states;
        self.history = staged;
    }

    /// Keep the meter's state as the frame found it (#1920), copied out of
    /// `before` in the frame's encoder, and whether the frame settled.
    pub(crate) fn stage_exposure(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        before: &wgpu::Buffer,
        settled: bool,
    ) {
        let staged = StagedFile::copy(device, encoder, "exposure", before);
        self.exposure = Some((staged, settled));
    }
}

// ── The host's inputs, as data ──
//
// `FrameInputs` and `Camera` aren't serde, and ADR 0126 keeps them so: the
// capture has its own types, made from them with `of`.

/// One entity's shallow wooze drift ([`ShallowWoozeDraw`](crate::ShallowWoozeDraw)).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WoozeDrawState {
    /// Who drifts: `None` for woozy grass's comb.
    pub entity: Option<String>,
    pub amplitude: f32,
    pub wavelength: f32,
    pub index: u64,
    pub weight: f32,
}

impl WoozeDrawState {
    fn of(entity: Option<String>, d: &crate::ShallowWoozeDraw) -> Self {
        Self {
            entity,
            amplitude: d.amplitude,
            wavelength: d.wavelength,
            index: d.index,
            weight: d.weight,
        }
    }
}

/// A depth-tested script line (`flint_core::world_line::WorldLine`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldLineState {
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub color: [f32; 4],
    pub thickness: f32,
}

/// A host's sea tint over the `ocean` component's, as a capture made
/// before #1741 kept it ([`FrameInputsState::ocean_tint`]): the ocean
/// package's feature reads it from such a capture
/// ([`InputSection::Legacy`](crate::feature::InputSection::Legacy)), and
/// writes its own section since.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OceanTintState {
    pub amount: f32,
    pub deep: [f32; 3],
    pub shallow: [f32; 3],
    pub sss: [f32; 3],
    pub foam: [f32; 3],
    pub sky: [f32; 3],
    pub ramp_steps: f32,
    pub band_wobble: f32,
    pub pools: f32,
    pub keep_light: bool,
    pub below: bool,
}

/// Every field of the frame's [`FrameInputs`](crate::FrameInputs), as data:
/// `inputs.json`'s `frame` table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FrameInputsState {
    pub time: f64,
    pub dt: f32,
    pub look_time: Option<f64>,
    /// The hosts' hold of what sways in the wind (`FrameInputs::sway_time`,
    /// #1742). Left out when `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sway_time: Option<f32>,
    /// A capture's before #1742: the grass's clock, which held a host's hold
    /// and woozy grass's sway alike. The grass package's feature reads it
    /// from such a capture (`InputSection::Legacy`); written `None` since,
    /// so a frame with no feature keeps its format.
    pub grass_time: Option<f32>,
    /// A capture's before #1742: woozy grass's comb (the grass package's
    /// legacy read, as `grass_time`). Written `None` since.
    pub grass_wooze: Option<WoozeDrawState>,
    pub shallow_wooze: Vec<WoozeDrawState>,
    /// The boil: `seed`, `amount`, `step`.
    pub boil_seed: u32,
    pub boil_amount: f32,
    pub boil_step: f32,
    pub pixels_per_point: f32,
    pub view_2d_offset: [f32; 2],
    pub view_2d_ortho_height: f32,
    pub view_2d_aspect_ratio: f32,
    /// A capture's before #1738: whether particles were drawn, as
    /// `replay/particles.bin` and [`ReplayInputs::particles`]. The particles
    /// package's feature reads it from such a capture
    /// ([`InputSection::Legacy`](crate::feature::InputSection::Legacy));
    /// written false since, so a frame with no feature keeps its format.
    pub particles: bool,
    pub world_lines: Vec<WorldLineState>,
    /// A capture's before #1742: what bent the grass, each a position (the
    /// grass package's legacy read). Written empty since.
    pub grass_benders: Vec<[f32; 3]>,
    /// A capture's before #1741: each `ocean_contact` hull's velocity given
    /// that frame, by name, and the host's tint over the sea. The ocean
    /// package's feature reads them from such a capture
    /// ([`InputSection::Legacy`](crate::feature::InputSection::Legacy));
    /// written empty since (its `ocean` section holds them), so a frame
    /// with no feature keeps its format.
    pub contact_velocities: BTreeMap<String, [f32; 3]>,
    pub ocean_tint: Option<OceanTintState>,
    /// The screen field the game filled (#859), each shape tagged by kind.
    pub style_field: Vec<flint_core::style_field::FieldShape>,
    /// Each render feature's input (`FrameInputs::features`, ADR 0141
    /// section 9, #1737), by the feature's name: what its
    /// `RenderFeature::capture_input` wrote. Left out when empty, so a
    /// frame without features writes what it did; a capture with none
    /// hands each feature the fields above instead
    /// ([`InputSection::Legacy`](crate::feature::InputSection::Legacy)).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub features: BTreeMap<String, serde_json::Value>,
    /// Each render feature's files (#1738), by the feature's name: written
    /// under `replay/<name>/`, listed here by name, read back by
    /// [`read_feature_files`]. Left out when empty.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub feature_files: BTreeMap<String, crate::feature::InputFiles>,
    /// A capture's with no sections: the files its `replay/` held besides
    /// the core's own, for its features' legacy read
    /// ([`read_feature_files`]). Never written.
    #[serde(skip)]
    pub legacy_files: crate::feature::InputFiles,
}

impl FrameInputsState {
    /// `inputs`' core fields as data, its entities named from `world`. The
    /// features' sections need the renderer that has the features: a host
    /// takes the whole frame with
    /// [`SceneRenderer::frame_inputs_state`](crate::SceneRenderer::frame_inputs_state).
    pub fn of(inputs: &crate::FrameInputs<'_>, world: &FlintWorld) -> Self {
        let name = |id: flint_core::EntityId| entity_name(world, id);
        Self {
            time: inputs.time,
            dt: inputs.dt,
            look_time: inputs.look_time,
            sway_time: inputs.sway_time,
            grass_time: None,
            grass_wooze: None,
            shallow_wooze: inputs
                .shallow_wooze
                .iter()
                .map(|(id, d)| WoozeDrawState::of(Some(name(*id)), d))
                .collect(),
            boil_seed: inputs.boil.seed,
            boil_amount: inputs.boil.amount,
            boil_step: inputs.boil.step,
            pixels_per_point: inputs.pixels_per_point,
            view_2d_offset: inputs.view_2d.camera_offset,
            view_2d_ortho_height: inputs.view_2d.ortho_height,
            view_2d_aspect_ratio: inputs.view_2d.aspect_ratio,
            particles: false,
            world_lines: inputs
                .world_lines
                .iter()
                .map(|l| WorldLineState {
                    a: l.a,
                    b: l.b,
                    color: l.color,
                    thickness: l.thickness,
                })
                .collect(),
            grass_benders: Vec::new(),
            contact_velocities: BTreeMap::new(),
            ocean_tint: None,
            style_field: inputs.style_field.to_vec(),
            features: BTreeMap::new(),
            feature_files: BTreeMap::new(),
            legacy_files: Default::default(),
        }
    }
}

/// [`FrameInputsState`] made into what [`FrameInputs`](crate::FrameInputs)
/// borrows (#1089): its entities found by name in a replay's world. Take
/// the frame's inputs with [`inputs`](Self::inputs).
pub struct OwnedFrameInputs {
    pub state: FrameInputsState,
    pub shallow_wooze: Vec<(flint_core::EntityId, crate::ShallowWoozeDraw)>,
    pub world_lines: Vec<flint_core::world_line::WorldLine>,
    /// Each render feature's input made again from its section (#1737),
    /// lent by [`inputs`](Self::inputs): empty unless made by
    /// [`SceneRenderer::replay_inputs`](crate::SceneRenderer::replay_inputs).
    pub features: Vec<crate::feature::OwnedInput>,
    /// The names the replay's world has no entity of.
    pub unknown: Vec<String>,
    /// What else a replay should say, a line each: a section for a feature
    /// the build lacks (`feature-missing: <name>`).
    pub notes: Vec<String>,
}

impl OwnedFrameInputs {
    /// The frame's inputs, each feature's lent as its section made it.
    pub fn inputs(&self) -> crate::FrameInputs<'_> {
        let s = &self.state;
        let mut features = crate::feature::FeatureInputs::default();
        for input in &self.features {
            features.give_owned(input);
        }
        crate::FrameInputs {
            time: s.time,
            dt: s.dt,
            look_time: s.look_time,
            sway_time: s.sway_time,
            shallow_wooze: &self.shallow_wooze,
            boil: flint_core::field_frame::BoilFrame {
                seed: s.boil_seed,
                amount: s.boil_amount,
                step: s.boil_step,
            },
            pixels_per_point: s.pixels_per_point,
            view_2d: crate::View2d {
                camera_offset: s.view_2d_offset,
                ortho_height: s.view_2d_ortho_height,
                aspect_ratio: s.view_2d_aspect_ratio,
            },
            world_lines: &self.world_lines,
            draw_controls: None,
            style_field: &s.style_field,
            features,
        }
    }
}

impl WoozeDrawState {
    fn draw(&self) -> crate::ShallowWoozeDraw {
        crate::ShallowWoozeDraw {
            amplitude: self.amplitude,
            wavelength: self.wavelength,
            index: self.index,
            weight: self.weight,
        }
    }
}

impl FrameInputsState {
    /// The inputs again, for `world` (#1089): the reverse of
    /// [`of`](Self::of), entities by name.
    pub fn owned(&self, world: &FlintWorld) -> OwnedFrameInputs {
        let mut unknown = Vec::new();
        let mut id = |name: &str| {
            let id = world.get_id(name);
            if id.is_none() {
                unknown.push(name.to_string());
            }
            id
        };
        let shallow_wooze = self
            .shallow_wooze
            .iter()
            .filter_map(|d| Some((id(d.entity.as_deref()?)?, d.draw())))
            .collect();
        OwnedFrameInputs {
            state: self.clone(),
            shallow_wooze,
            world_lines: self
                .world_lines
                .iter()
                .map(|l| flint_core::world_line::WorldLine {
                    a: l.a,
                    b: l.b,
                    color: l.color,
                    thickness: l.thickness,
                })
                .collect(),
            features: Vec::new(),
            unknown,
            notes: Vec::new(),
        }
    }
}

/// Every [`Camera`](crate::Camera) field: `inputs.json`'s `camera` table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraState {
    pub position: [f32; 3],
    pub target: [f32; 3],
    pub up: [f32; 3],
    pub fov: f32,
    pub near: f32,
    pub far: f32,
    pub aspect: f32,
    pub distance: f32,
    pub yaw: f32,
    pub pitch: f32,
    /// `orbit` or `first_person`.
    pub mode: String,
    pub orthographic: bool,
    pub ortho_height: f32,
    pub ndc_offset: [f32; 2],
}

impl CameraState {
    pub fn of(c: &crate::Camera) -> Self {
        let v = |v: flint_core::Vec3| [v.x, v.y, v.z];
        Self {
            position: v(c.position),
            target: v(c.target),
            up: v(c.up),
            fov: c.fov,
            near: c.near,
            far: c.far,
            aspect: c.aspect,
            distance: c.distance,
            yaw: c.yaw,
            pitch: c.pitch,
            mode: match c.mode {
                crate::CameraMode::Orbit => "orbit",
                crate::CameraMode::FirstPerson => "first_person",
            }
            .to_string(),
            orthographic: c.orthographic,
            ortho_height: c.ortho_height,
            ndc_offset: c.ndc_offset,
        }
    }
}

impl CameraState {
    /// The camera again (#1089).
    pub fn camera(&self) -> crate::Camera {
        let v = |a: [f32; 3]| flint_core::Vec3::new(a[0], a[1], a[2]);
        crate::Camera {
            position: v(self.position),
            target: v(self.target),
            up: v(self.up),
            fov: self.fov,
            near: self.near,
            far: self.far,
            aspect: self.aspect,
            distance: self.distance,
            yaw: self.yaw,
            pitch: self.pitch,
            mode: match self.mode.as_str() {
                "first_person" => crate::CameraMode::FirstPerson,
                _ => crate::CameraMode::Orbit,
            },
            orthographic: self.orthographic,
            ortho_height: self.ortho_height,
            ndc_offset: self.ndc_offset,
        }
    }
}

/// `replay/inputs.json`: what the host gave the frame, and what the
/// renderer held.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplayInputs {
    /// [`FrameInputsState`]'s version: 1.
    pub version: u32,
    pub frame: FrameInputsState,
    /// The camera, in a capture written before #1176. Since, it is the
    /// manifest's `camera` (`FrameDescription::camera`, what the frame drew
    /// with) and left out here, so the two can't disagree:
    /// [`camera_of`](Self::camera_of) reads either.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera: Option<CameraState>,
    pub renderer: ReplayRenderer,
    /// A capture's before #1738: the particle draws `replay/particles.bin`
    /// held, which the particles package's feature reads from such a
    /// capture (its legacy read, ADR 0141 section 9). Since, the draws are
    /// the feature's section and `replay/particles/particles.bin`, and this
    /// is written empty, so a frame with no feature keeps its format.
    pub particles: Vec<serde_json::Value>,
}

/// Read each render feature's files back into `inputs` (#1738): for a
/// capture with sections, the files `frame.feature_files` names, from
/// `replay/<feature>/`; for one with none, `listed` (the manifest's
/// `replay.files`) less the core's own, from `replay/`, for the features'
/// legacy read. What doesn't read is said, a line each.
pub fn read_feature_files(
    replay_dir: &std::path::Path,
    listed: &[String],
    inputs: &mut ReplayInputs,
) -> Vec<String> {
    let mut said = Vec::new();
    // The features' renderer state's files (#1744), whatever the inputs
    for (feature, files) in inputs.renderer.feature_files.iter_mut() {
        let names: Vec<String> = files.iter().map(|(n, _)| n.to_string()).collect();
        for name in names {
            if !crate::feature::InputFiles::plain(&name) {
                said.push(format!("replay/{feature}/{name}: not a plain file name"));
                continue;
            }
            match flint_core::vfs::read(replay_dir.join(feature).join(&name)) {
                Ok(bytes) => files.put(&name, bytes),
                Err(e) => said.push(format!("replay/{feature}/{name}: {e}")),
            }
        }
    }
    let state = &mut inputs.frame;
    if state.features.is_empty() {
        let core = [
            "replay/world.toml",
            "replay/inputs.json",
            "replay/skinning.bin",
        ];
        for file in listed {
            let Some(name) = file.strip_prefix("replay/") else {
                continue;
            };
            if core.contains(&file.as_str()) || !crate::feature::InputFiles::plain(name) {
                continue;
            }
            match flint_core::vfs::read(replay_dir.join(name)) {
                Ok(bytes) => state.legacy_files.put(name, bytes),
                Err(e) => said.push(format!("{file}: {e}")),
            }
        }
        return said;
    }
    for (feature, files) in state.feature_files.iter_mut() {
        let names: Vec<String> = files.iter().map(|(n, _)| n.to_string()).collect();
        for name in names {
            if !crate::feature::InputFiles::plain(&name) {
                said.push(format!("replay/{feature}/{name}: not a plain file name"));
                continue;
            }
            match flint_core::vfs::read(replay_dir.join(feature).join(&name)) {
                Ok(bytes) => files.put(&name, bytes),
                Err(e) => said.push(format!("replay/{feature}/{name}: {e}")),
            }
        }
    }
    said
}

impl ReplayInputs {
    /// The camera a replay of the frame `description` describes draws with:
    /// the manifest's, else (a capture from before #1176) these inputs'.
    pub fn camera_of<'a>(
        &'a self,
        description: &'a crate::frame_capture::FrameDescription,
    ) -> Option<&'a CameraState> {
        description.camera.as_ref().or(self.camera.as_ref())
    }
}

/// What a replay of this frame draws fresh rather than as captured
/// (ADR 0126 decision 4's list), a line each: the manifest's
/// `replay.fresh_only`, and the reason a replay names when its image
/// differs. The core's own lines come first, then each feature's
/// ([`RenderFeature::fresh_only`](crate::feature::RenderFeature::fresh_only)).
pub fn fresh_only(renderer: &crate::SceneRenderer, world: &FlintWorld) -> Vec<String> {
    let mut out = Vec::new();
    let config = renderer.effective_post_process_config();
    for (name, style) in config.styles.iter() {
        if !style.enabled {
            continue;
        }
        // A style's frame-to-frame history (ASCII's, a user style's
        // targets) is captured since #1136: `renderer.style_history`
        if !style.reveal.is_empty() {
            out.push(format!("{name}: its reveal region (recorded as text only)"));
        }
    }
    // The auto exposure meter's state is captured since #1920
    // (`renderer.exposure`), so a replay resumes the adaptation
    let runtime: Vec<String> = world
        .entities_with_component(flint_core::components::MODEL)
        .iter()
        .copied()
        .filter(|&id| {
            world
                .view(id, flint_core::components::MODEL)
                .opt_bool("runtime")
                .unwrap_or(false)
        })
        .map(|id| entity_name(world, id))
        .collect();
    if !runtime.is_empty() {
        out.push(format!("runtime meshes: {}", runtime.join(", ")));
    }
    // A package's share it says itself (#1882): grass's mask repaints, the
    // terrain's runtime edits
    out.extend(renderer.features_fresh_only(world));
    out
}

/// Each model and texture `world` names, `(kind, name)`, once each, sorted:
/// what a capture hashes (a texture: every field its schemas type one). A model's split part (`bench/bench`) is its file's.
pub fn assets_named(world: &FlintWorld) -> Vec<(&'static str, String)> {
    use flint_core::components as comp;
    let mut out: Vec<(&'static str, String)> = Vec::new();
    for info in world.all_entities() {
        if let Some(asset) = world.view(info.id, comp::MODEL).opt_str("asset") {
            let file = asset.split('/').next().unwrap_or(asset).to_string();
            if !out.iter().any(|(k, n)| *k == "model" && *n == file) {
                out.push(("model", file));
            }
        }
        // Each texture the renderer loaded for it: its schemas say (#1852)
        let textures = world.asset_names(info.id, flint_core::project::AssetKind::Textures);
        for texture in textures {
            if !out.iter().any(|(k, n)| *k == "texture" && n == texture) {
                out.push(("texture", texture.to_string()));
            }
        }
    }
    out.sort();
    out
}

/// Each of `names` found by `config`'s search, read and hashed: the
/// manifest's `replay.assets`. One the search doesn't find is left out (the
/// load drew it as missing too).
pub fn hash_assets(
    names: Vec<(&'static str, String)>,
    config: &crate::model_loader::ModelLoadConfig,
) -> Vec<crate::frame_capture::AssetDescription> {
    let mut found = Vec::new();
    for (kind, name) in names {
        let Ok(path) = resolve_asset(config, kind, &name) else {
            continue;
        };
        let (sha256, bytes) = hash_file(&path).map_or((None, 0), |(h, n)| (Some(h), n));
        found.push(crate::frame_capture::AssetDescription {
            kind: kind.to_string(),
            name,
            path: flint_core::project::shown(&path),
            sha256,
            bytes,
        });
    }
    found
}

/// Where `config`'s search finds a `kind` (`model` or `texture`) named `name`.
pub fn resolve_asset(
    config: &crate::model_loader::ModelLoadConfig,
    kind: &str,
    name: &str,
) -> Result<std::path::PathBuf, flint_core::project::NotFound> {
    match kind {
        "model" => crate::model_loader::resolve_model_path(config, name),
        _ => crate::model_loader::resolve_texture_path(config, name),
    }
}

/// A file's SHA-256 (hex) and length, when it reads.
pub fn hash_file(path: &std::path::Path) -> Option<(String, u64)> {
    flint_core::vfs::read(path).ok().map(|b| {
        (
            flint_core::ContentHash::from_bytes(&b).to_hex(),
            b.len() as u64,
        )
    })
}

/// The styles' history a capture holds (#1136), read from its `replay/`
/// folder for [`SceneRenderer::import_style_history`](crate::SceneRenderer::import_style_history):
/// each of `states` with its textures' bytes. A file that doesn't read is
/// left out and named, a line each (that part then draws fresh, and says
/// so).
pub fn read_style_history(
    replay_dir: &std::path::Path,
    states: &[crate::stylize::history::StyleHistoryState],
) -> (Vec<crate::stylize::history::ImportedHistory>, Vec<String>) {
    let mut said = Vec::new();
    let histories = states
        .iter()
        .map(|state| {
            let mut data = BTreeMap::new();
            for t in state.parts.iter().flat_map(|p| &p.textures) {
                match flint_core::vfs::read(replay_dir.join(&t.file)) {
                    Ok(bytes) => {
                        data.insert(t.file.clone(), Arc::new(bytes));
                    }
                    Err(e) => said.push(format!("replay/{}: {e}", t.file)),
                }
            }
            crate::stylize::history::ImportedHistory::new(state.clone(), data)
        })
        .collect();
    (histories, said)
}

/// An entity's name, or `#<id>` for one without (a capture names by name).
pub fn entity_name(world: &FlintWorld, id: flint_core::EntityId) -> String {
    world
        .get_name(id)
        .map(str::to_string)
        .unwrap_or_else(|| format!("#{}", id.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_renderers_share_reads_back_as_written() {
        let state = ReplayRenderer {
            msaa: 4,
            skinning: vec![PaletteEntry {
                entity: "tree".into(),
                kind: PaletteKind::Echo,
                echo: Some(1),
                opacity: Some(0.5),
                offset: 8192,
                count: 128,
            }],
            ..Default::default()
        };
        let json = serde_json::to_string(&state).unwrap();
        assert!(json.contains(r#""kind":"echo""#), "{json}");
        let back: ReplayRenderer = serde_json::from_str(&json).unwrap();
        assert_eq!(back, state);
        // A field a later engine adds is no reason to refuse it
        let old: ReplayRenderer = serde_json::from_str(r#"{"msaa":1,"later":true}"#).unwrap();
        assert_eq!(old.msaa, 1);
        // A capture from before the grid was recorded replays as it always
        // did, without one (#1211)
        assert!(!old.grid);
    }

    /// A capture made on `main` before render features had sections
    /// (#1737), frozen: its `inputs.json` reads with no sections and is
    /// written back byte for byte, so a frame with no feature keeps its
    /// format, and a replay hands its features the old fields.
    #[test]
    fn a_capture_from_before_feature_sections_reads_and_writes_as_it_was() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../tests/fixtures/frames/two_crates_before_1737.flintframe/replay/inputs.json",
        );
        let text = flint_core::vfs::read_to_string(&path).expect("the frozen capture's inputs");
        // Git may check it out CRLF; the writer wrote LF
        let text = text.replace("\r\n", "\n");
        let inputs: ReplayInputs = serde_json::from_str(&text).unwrap();
        assert!(inputs.frame.features.is_empty());
        assert!(inputs.renderer.features.is_empty());
        assert_eq!(serde_json::to_string_pretty(&inputs).unwrap(), text);
    }
}
