//! The track layer's GPU half (#1987): the scene's [`TrackField`] drawn on
//! the terrains it lies over.
//!
//! The field is the CPU's (flint-geometry's `tracks`). Once a frame, at
//! the terrain subsystem's sync, [`TrackGpu::sync`] takes what changed and
//! writes it: an **atlas** holds every page that lies over a drawn terrain
//! (an `Rgba8Unorm` texture [`COLS`] pages wide, rows added as it fills,
//! each page with its mips at the same place of each level), and each such
//! terrain has a **page table** (`R32Uint`, a texel a page over its
//! footprint: the page's slot plus one in the low 16 bits, 0 none, and its
//! [`TrackField::cells`] in the high 16, see [`cell_value`]) and a bind
//! group (group 3:
//! its [`TrackUniforms`], the table, the atlas). A changed page writes the
//! rectangle that changed, at every level; a page new to the atlas, or a
//! terrain new to the scene (a tile streamed in), writes whole pages. The
//! stamps of a frame are one write a page a level, however many there were.
//!
//! A terrain draws through the tracked stages once it has a table, so a
//! terrain no track has reached draws as it always did. The terrains are
//! those drawn: the tiles in, and the stand-in of each streamed tile that
//! isn't (#2272), which shares its tile's footprint and so takes the
//! tile's pages as the tile goes. A page that no drawn terrain lies over
//! any more gives its slot back; the field keeps it (unless the scene says
//! `track_keep = false`), and a terrain drawn over it again is handed it
//! again. A far ring takes none: it stands round the ground, where nothing
//! with a collider can press a track.

use super::chunks::TerrainRenderer;
use bytemuck::{Pod, Zeroable};
use flint_geometry::tracks::{PageKey, Rect, TrackField, GRADIENT_MAX, LEVELS, PAGE};

/// The most slots a table texel can name: its low 16 bits are the slot
/// plus one.
const MOST_SLOTS: u32 = 0xFFFF;

/// What a table texel holds for a page in `slot` with occupancy `cells`
/// (#2274): the slot plus one in the low 16 bits, so 0 is no page, and the
/// page's cells in the high 16, which the shader tests before it reads the
/// atlas.
pub fn cell_value(slot: u32, cells: u16) -> u32 {
    debug_assert!(slot < MOST_SLOTS);
    (slot + 1) | (cells as u32) << 16
}
use flint_render::gpu_counts::{CountedBuffer, CountedDevice};
use std::collections::HashMap;

/// Pages along the atlas's width: 4,096 texels.
pub const COLS: u32 = 64;

/// The uniform a tracked terrain's group 3 holds (`TrackUniforms` in
/// `tracks.wgsl`), 48 bytes.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct TrackUniforms {
    pub first_page: [i32; 2],
    pub page: u32,
    pub cols: u32,
    pub texel: f32,
    pub depth: f32,
    pub levels: u32,
    pub gradient_max: f32,
    /// The page table's size in pages (#2274).
    pub table: [i32; 2],
    /// Level-0 texels round a vertex whose cells the vertex stage tests
    /// ([`reach`], #2274).
    pub reach: i32,
    pub pad: i32,
}

/// A fine pixel's footprint in texels (`TRACK_FAST` in the WGSL): under
/// it, the coarser level is at most 3, whose bilinear read lies within
/// [`FINE_REACH`] texels of the pixel.
pub const FAST: f32 = 8.0;

/// How far a fine pixel's reads reach, level-0 texels: 1.5 texels of level 3.
pub const FINE_REACH: f32 = 12.0;

/// The texels round each vertex the vertex stage tests (#2274), for a
/// terrain whose longest triangle edge is `edge` metres and tracks `texel`
/// metres a texel: every texel a fine pixel anywhere in a triangle could
/// read lies within it. A pixel's reach, the edge (a pixel in a triangle
/// lies within it of each vertex), a footprint more (MSAA shades a pixel
/// at its middle, a little past the triangle's edge) and one for rounding.
pub fn reach(edge: f32, texel: f32) -> i32 {
    (FINE_REACH + FAST + (edge / texel).ceil() + 1.0).min(i32::MAX as f32 / 4.0) as i32
}

/// A terrain's share of the tracks: its page table and group 3.
pub(crate) struct TerrainTracks {
    /// The table's first page and its size in pages.
    first: PageKey,
    size: [u32; 2],
    table: wgpu::Texture,
    uniform: CountedBuffer,
    pub(crate) bind_group: wgpu::BindGroup,
    /// What each table texel holds, to write only what moves.
    cells: Vec<u32>,
    /// Which chunks have a page near (#2274).
    chunks: NearChunks,
    /// What the uniform holds, to write it again when the terrain's edge
    /// moves (its chunks made again).
    uniforms: TrackUniforms,
}

/// How far from a chunk's box, in pages, a page can still move its pixels:
/// the coarsest level's texel is a page, and its bilinear read takes texels
/// whose middles lie within one of the point, so whose edges lie within
/// one and a half. Two, to be sure.
pub(crate) const REACH: f32 = 2.0;

/// Which of a terrain's chunks have a held page near enough to show on them
/// (#2274): each chunk's count of the held pages within [`REACH`] pages of
/// its box, kept as pages come and go, and counted again from the table
/// when the chunks are made again. A chunk counting none draws through the
/// plain stages: its pixels read no tracks, and would pay the tracked
/// stage's test for nothing.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct NearChunks {
    /// A page's side in metres.
    metres: f32,
    /// Each chunk's box in world x and z (min x, min z, max x, max z), as
    /// `near` was counted over.
    boxes: Vec<[f32; 4]>,
    near: Vec<u32>,
}

impl NearChunks {
    fn new(metres: f32) -> Self {
        Self {
            metres,
            ..Self::default()
        }
    }

    /// Whether chunk `n` has a held page near.
    pub(crate) fn near(&self, n: usize) -> bool {
        self.near.get(n).is_some_and(|c| *c > 0)
    }

    /// Page `key` held (`delta` 1) or let go (-1): each chunk within reach
    /// of it counts it.
    fn count(&mut self, key: PageKey, delta: i32) {
        let m = self.metres;
        let r = REACH * m;
        let (x0, z0) = (key[0] as f32 * m - r, key[1] as f32 * m - r);
        let (x1, z1) = (x0 + m + 2.0 * r, z0 + m + 2.0 * r);
        for (b, c) in self.boxes.iter().zip(&mut self.near) {
            if b[0] <= x1 && b[2] >= x0 && b[1] <= z1 && b[3] >= z0 {
                *c = c.saturating_add_signed(delta);
            }
        }
    }

    /// The chunks' boxes as they are now: when they moved (the chunks made
    /// again), every count made again from the `held` pages. Whether they
    /// had.
    fn refit(
        &mut self,
        boxes: impl ExactSizeIterator<Item = [f32; 4]> + Clone,
        held: impl FnOnce() -> Vec<PageKey>,
    ) -> bool {
        if self.boxes.len() == boxes.len() && self.boxes.iter().copied().eq(boxes.clone()) {
            return false;
        }
        self.boxes = boxes.collect();
        self.near = vec![0; self.boxes.len()];
        for key in held() {
            self.count(key, 1);
        }
        true
    }
}

impl TerrainTracks {
    /// Whether chunk `n` has a page near enough to show on it, so draws
    /// through the tracked stages (#2274). A pixel of a chunk with none
    /// reads no tracks, and the plain stages draw it without the page
    /// table's read, which every pixel of a tracked terrain paid.
    pub(crate) fn near(&self, n: usize) -> bool {
        self.chunks.near(n)
    }

    /// The vertex stage's reach for a terrain whose longest edge is `edge`:
    /// the uniform written again when it moved.
    pub(crate) fn reach(&mut self, queue: &wgpu::Queue, edge: f32) {
        let r = reach(edge, self.uniforms.texel);
        if r != self.uniforms.reach {
            self.uniforms.reach = r;
            queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&self.uniforms));
        }
    }

    /// The chunks' boxes as `draws` has them now: when they moved (a
    /// terrain's chunks made again), every count made again from the table.
    pub(crate) fn refit(&mut self, draws: &[super::pipeline::TerrainDrawCall]) {
        let (first, w, cells) = (self.first, self.size[0] as usize, &self.cells);
        self.chunks.refit(draws.iter().map(chunk_box), || {
            (0..cells.len())
                .filter(|&c| cells[c] & MOST_SLOTS != 0)
                .map(|c| [first[0] + (c % w) as i32, first[1] + (c / w) as i32])
                .collect()
        });
    }

    fn cell(&self, key: PageKey) -> Option<usize> {
        let (x, z) = (key[0] - self.first[0], key[1] - self.first[1]);
        (x >= 0 && z >= 0 && (x as u32) < self.size[0] && (z as u32) < self.size[1])
            .then(|| z as usize * self.size[0] as usize + x as usize)
    }
}

/// The atlas: the texture and how many rows of pages it has.
struct Atlas {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    rows: u32,
}

/// The feature's track state: the atlas, which page is in which slot, and
/// which field it was last handed.
pub(crate) struct TrackGpu {
    layout: wgpu::BindGroupLayout,
    atlas: Option<Atlas>,
    slots: HashMap<PageKey, u32>,
    free: Vec<u32>,
    next: u32,
    /// The field last synced: its id, clear count and drop count.
    field: (u64, u64, u64),
    /// The terrains drawn at the last sync, by entity and whether each was
    /// a stand-in, to notice one coming or going.
    drawn: Vec<(Option<flint_core::EntityId>, bool)>,
    /// Said once: the atlas is full.
    warned: bool,
    /// Counts the atlases made: a terrain's group 3 made over an older one
    /// is made again.
    generation: u64,
}

/// What a sync wrote: for the cost line and the tests.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct TrackSync {
    /// Pages written, whole or a rectangle of each level.
    pub pages: usize,
    /// Bytes handed to the queue.
    pub bytes: usize,
    /// Pages in the atlas after it.
    pub resident: usize,
    /// Terrains drawing tracks after it.
    pub tracked: usize,
}

impl TrackGpu {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        // The uniform and the table are read by the vertex stage too
        // (#2274), the atlas by the fragment's alone
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: match binding {
                2 => wgpu::ShaderStages::FRAGMENT,
                _ => wgpu::ShaderStages::VERTEX_FRAGMENT,
            },
            ty,
            count: None,
        };
        let texture = |sample_type| wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Terrain Tracks Bind Group Layout"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                entry(1, texture(wgpu::TextureSampleType::Uint)),
                entry(
                    2,
                    texture(wgpu::TextureSampleType::Float { filterable: false }),
                ),
            ],
        });
        Self {
            layout,
            atlas: None,
            slots: HashMap::new(),
            free: Vec::new(),
            next: 0,
            field: (0, 0, 0),
            drawn: Vec::new(),
            warned: false,
            generation: 0,
        }
    }

    pub(crate) fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    /// Pages in the atlas.
    pub(crate) fn resident(&self) -> usize {
        self.slots.len()
    }

    /// The atlas's bytes, every level.
    pub(crate) fn bytes(&self) -> u64 {
        self.atlas
            .as_ref()
            .map_or(0, |a| flint_render::gpu_counts::bytes_of(&a.texture))
    }

    /// Everything forgotten: the next scene's field starts from nothing.
    pub(crate) fn forget(&mut self, terrains: &mut [&mut TerrainRenderer]) {
        self.slots.clear();
        self.free.clear();
        self.next = 0;
        self.drawn.clear();
        for t in terrains {
            t.forget_tracks();
        }
    }

    /// Hand the GPU what changed in `field` since the last sync, for the
    /// drawn `terrains`: the tiles in and the stand-ins shown (#2272); a
    /// far ring among them draws none.
    pub(crate) fn sync(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        terrains: &mut [&mut TerrainRenderer],
        field: &mut TrackField,
    ) -> TrackSync {
        let mut out = TrackSync::default();
        let settings = *field.settings();
        // A new field (the next scene's) or a cleared one: start again
        let id = (field.id(), field.cleared());
        if (self.field.0, self.field.1) != id {
            self.forget(terrains);
            self.field = (id.0, id.1, field.dropped());
        }
        let dirty = field.take_dirty();
        // Pages the field let go: their slots back
        if self.field.2 != field.dropped() {
            self.field.2 = field.dropped();
            let gone: Vec<PageKey> = self
                .slots
                .keys()
                .filter(|k| !field.has(**k))
                .copied()
                .collect();
            for key in gone {
                self.release(key, terrains, queue);
            }
        }
        let m = settings.page_metres();
        for terrain in terrains.iter_mut() {
            if terrain.bounds.is_none() {
                terrain.bounds = terrain.footprint();
            }
        }
        // A terrain gone (a tile streamed out with no stand-in, or a
        // stand-in whose tile came in): pages over no drawn terrain give
        // their slots back
        let drawn: Vec<_> = terrains.iter().map(|t| (t.entity, t.stand_in)).collect();
        if drawn != self.drawn {
            self.drawn = drawn;
            let orphans: Vec<PageKey> = self
                .slots
                .keys()
                .filter(|k| !terrains.iter().any(|t| t.covers(**k, m)))
                .copied()
                .collect();
            for key in orphans {
                self.release(key, terrains, queue);
            }
        }
        // A terrain not looked at yet (new to the scene, or the field
        // started again): every page over it, whole
        for terrain in terrains.iter_mut() {
            if terrain.tracks_seen || !terrain.takes_tracks() {
                continue;
            }
            terrain.tracks_seen = true;
            let Some((min, max)) = terrain.bounds else {
                continue;
            };
            for key in field.pages_over(min, max) {
                if let Some(slot) = self.place(device, queue, field, key, &mut out) {
                    let value = cell_value(slot, field.cells(key));
                    self.enter(device, queue, terrain, &settings, key, value);
                }
            }
        }
        // What changed this frame, a rectangle a level
        for (key, rect) in dirty {
            let under: Vec<usize> = (0..terrains.len())
                .filter(|&n| terrains[n].takes_tracks() && terrains[n].covers(key, m))
                .collect();
            if under.is_empty() {
                continue;
            }
            let slot = match self.slots.get(&key) {
                Some(&slot) => {
                    out.bytes += self.write(queue, field, key, slot, rect);
                    out.pages += 1;
                    slot
                }
                None => match self.place(device, queue, field, key, &mut out) {
                    Some(slot) => slot,
                    None => continue,
                },
            };
            // A groove reaching a new cell rewrites the page's table texels
            let value = cell_value(slot, field.cells(key));
            for n in under {
                self.enter(device, queue, &mut *terrains[n], &settings, key, value);
            }
        }
        self.rebind(device, terrains);
        for terrain in terrains.iter_mut() {
            if let Some(tracks) = &mut terrain.tracks {
                tracks.reach(queue, terrain.edge);
            }
        }
        out.resident = self.slots.len();
        out.tracked = terrains.iter().filter(|t| t.tracks.is_some()).count();
        out
    }

    /// `key`'s page in a slot of the atlas, written whole: its slot, or
    /// `None` when the atlas is as big as it may grow and full.
    fn place(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        field: &TrackField,
        key: PageKey,
        out: &mut TrackSync,
    ) -> Option<u32> {
        if let Some(&slot) = self.slots.get(&key) {
            return Some(slot);
        }
        let slot = match self.free.pop() {
            Some(slot) => slot,
            None => {
                let limit = device.limits().max_texture_dimension_2d / PAGE;
                let most = (field.settings().pages as u32)
                    .div_ceil(COLS)
                    .clamp(1, limit.clamp(1, MOST_SLOTS / COLS));
                let rows = self.atlas.as_ref().map_or(0, |a| a.rows);
                if self.next >= rows * COLS {
                    if rows >= most {
                        if !self.warned {
                            self.warned = true;
                            tracing::warn!(
                                "terrain tracks: the atlas holds {} pages and is full; tracks past them aren't drawn",
                                rows * COLS
                            );
                        }
                        return None;
                    }
                    self.grow(device, queue, field, (rows * 2).clamp(1, most), out);
                }
                self.next += 1;
                self.next - 1
            }
        };
        self.slots.insert(key, slot);
        out.bytes += self.write(queue, field, key, slot, Rect::whole(0));
        out.pages += 1;
        Some(slot)
    }

    /// A bigger atlas: every page in it written again from the field (the
    /// CPU holds them all, so nothing is copied on the GPU), and every
    /// tracked terrain's group 3 made again over it.
    fn grow(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        field: &TrackField,
        rows: u32,
        out: &mut TrackSync,
    ) {
        let texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("terrain tracks atlas"),
            size: wgpu::Extent3d {
                width: COLS * PAGE,
                height: rows * PAGE,
                depth_or_array_layers: 1,
            },
            mip_level_count: LEVELS,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.atlas = Some(Atlas {
            texture,
            view,
            rows,
        });
        let slots: Vec<(PageKey, u32)> = self.slots.iter().map(|(k, s)| (*k, *s)).collect();
        for (key, slot) in slots {
            out.bytes += self.write(queue, field, key, slot, Rect::whole(0));
        }
        // The terrains' bind groups name the old atlas: made again as each
        // is next entered, or at the end of this sync
        self.generation += 1;
    }

    /// Every tracked terrain's group 3 over the atlas as it is now.
    fn rebind(&self, device: &wgpu::Device, terrains: &mut [&mut TerrainRenderer]) {
        let Some(atlas) = &self.atlas else {
            return;
        };
        for terrain in terrains {
            if terrain.tracks_atlas == self.generation {
                continue;
            }
            if let Some(tracks) = &mut terrain.tracks {
                tracks.bind_group =
                    self.bind_group(device, &tracks.table, &tracks.uniform, &atlas.view);
                terrain.tracks_atlas = self.generation;
            }
        }
    }

    /// `rect` of `key`'s level 0, and what it covers of every coarser
    /// level, written into its slot. The bytes written.
    fn write(
        &self,
        queue: &wgpu::Queue,
        field: &TrackField,
        key: PageKey,
        slot: u32,
        rect: Rect,
    ) -> usize {
        let Some(atlas) = &self.atlas else {
            return 0;
        };
        let mut bytes = 0;
        for level in 0..LEVELS {
            let Some(texels) = field.level(key, level) else {
                return bytes;
            };
            let n = PAGE >> level;
            let r = rect.at_level(level);
            let mut data = Vec::with_capacity((r.width() * r.height() * 4) as usize);
            for y in r.y0..r.y1 {
                let row = &texels[(y * n + r.x0) as usize..(y * n + r.x1) as usize];
                data.extend_from_slice(bytemuck::cast_slice(row));
            }
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &atlas.texture,
                    mip_level: level,
                    origin: wgpu::Origin3d {
                        x: (slot % COLS) * n + r.x0,
                        y: (slot / COLS) * n + r.y0,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(r.width() * 4),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: r.width(),
                    height: r.height(),
                    depth_or_array_layers: 1,
                },
            );
            bytes += data.len();
        }
        bytes
    }

    /// `key` in `terrain`'s table as `value` ([`cell_value`]): its table
    /// and group 3 made the first time. Whether the table moved.
    fn enter(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        terrain: &mut TerrainRenderer,
        settings: &flint_geometry::tracks::TrackSettings,
        key: PageKey,
        value: u32,
    ) -> bool {
        let Some(atlas) = &self.atlas else {
            return false;
        };
        if terrain.tracks.is_none() {
            let Some((min, max)) = terrain.bounds else {
                return false;
            };
            let [first, last] = span(min, max, settings.page_metres());
            let size = [
                (last[0] - first[0] + 1).max(1) as u32,
                (last[1] - first[1] + 1).max(1) as u32,
            ];
            let table = device.create_texture_counted(&wgpu::TextureDescriptor {
                label: Some("terrain tracks table"),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R32Uint,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let uniforms = TrackUniforms {
                first_page: first,
                page: PAGE,
                cols: COLS,
                texel: settings.texel,
                depth: settings.depth,
                levels: LEVELS,
                gradient_max: GRADIENT_MAX,
                table: [size[0] as i32, size[1] as i32],
                reach: reach(terrain.edge, settings.texel),
                pad: 0,
            };
            let uniform = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                label: Some("terrain tracks uniforms"),
                contents: bytemuck::bytes_of(&uniforms),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let bind_group = self.bind_group(device, &table, &uniform, &atlas.view);
            terrain.tracks = Some(TerrainTracks {
                first,
                size,
                table,
                uniform,
                bind_group,
                cells: vec![0; (size[0] * size[1]) as usize],
                chunks: NearChunks::new(settings.page_metres()),
                uniforms,
            });
            terrain.tracks_atlas = self.generation;
        }
        let tracks = terrain.tracks.as_mut().expect("made above");
        tracks.refit(&terrain.draws);
        tracks.reach(queue, terrain.edge);
        if terrain.tracks_atlas != self.generation {
            tracks.bind_group =
                self.bind_group(device, &tracks.table, &tracks.uniform, &atlas.view);
            terrain.tracks_atlas = self.generation;
        }
        let Some(cell) = tracks.cell(key) else {
            return false;
        };
        if tracks.cells[cell] == value {
            return false;
        }
        if tracks.cells[cell] & MOST_SLOTS == 0 {
            tracks.chunks.count(key, 1);
        }
        tracks.cells[cell] = value;
        write_cell(queue, tracks, cell, value);
        true
    }

    fn bind_group(
        &self,
        device: &wgpu::Device,
        table: &wgpu::Texture,
        uniform: &CountedBuffer,
        atlas: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let table = table.create_view(&wgpu::TextureViewDescriptor::default());
        device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            label: Some("terrain tracks bind group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&table),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(atlas),
                },
            ],
        })
    }

    /// `key`'s slot back, and every table that named it cleared.
    fn release(
        &mut self,
        key: PageKey,
        terrains: &mut [&mut TerrainRenderer],
        queue: &wgpu::Queue,
    ) {
        let Some(slot) = self.slots.remove(&key) else {
            return;
        };
        self.free.push(slot);
        for terrain in terrains {
            let Some(tracks) = &mut terrain.tracks else {
                continue;
            };
            if let Some(cell) = tracks.cell(key) {
                if tracks.cells[cell] & MOST_SLOTS == slot + 1 {
                    tracks.chunks.count(key, -1);
                    tracks.cells[cell] = 0;
                    write_cell(queue, tracks, cell, 0);
                }
            }
        }
    }
}

/// A chunk's box in world x and z: min x, min z, max x, max z.
fn chunk_box(d: &super::pipeline::TerrainDrawCall) -> [f32; 4] {
    [d.aabb_min[0], d.aabb_min[2], d.aabb_max[0], d.aabb_max[2]]
}

/// One table texel written.
fn write_cell(queue: &wgpu::Queue, tracks: &TerrainTracks, cell: usize, value: u32) {
    let w = tracks.size[0] as usize;
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tracks.table,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: (cell % w) as u32,
                y: (cell / w) as u32,
                z: 0,
            },
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::bytes_of(&value),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: None,
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
}

/// The first and last page keys over the world box `min..max`, pages
/// `metres` a side: the span a terrain's table covers.
pub(crate) fn span(min: [f32; 2], max: [f32; 2], metres: f32) -> [PageKey; 2] {
    let key = |p: [f32; 2]| {
        [
            (p[0] / metres).floor() as i32,
            (p[1] / metres).floor() as i32,
        ]
    };
    [key(min), key(max)]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Four chunks 30 m a side in a row along x, from 0 to 120 m.
    fn row() -> Vec<[f32; 4]> {
        (0..4)
            .map(|i| [i as f32 * 30.0, 0.0, (i + 1) as f32 * 30.0, 30.0])
            .collect()
    }

    /// #2274: a chunk draws tracked while a held page lies within reach of
    /// it, and plain again once the last such page goes.
    #[test]
    fn a_chunk_is_tracked_while_a_page_lies_near_it() {
        // Pages 3.2 m a side; the reach is two pages, 6.4 m
        let mut chunks = NearChunks::new(3.2);
        assert!(chunks.refit(row().into_iter(), Vec::new));
        assert!((0..4).all(|n| !chunks.near(n)), "no page, no chunk");
        // Page 2 spans x 6.4..9.6: inside the first chunk alone (the
        // second starts at 30, past 9.6 + 6.4)
        chunks.count([2, 2], 1);
        assert_eq!(
            (0..4).map(|n| chunks.near(n)).collect::<Vec<_>>(),
            [true, false, false, false]
        );
        // Page 10 spans x 32..35.2, inside the second chunk and within
        // reach of the first (30 is 2 m off)
        chunks.count([10, 2], 1);
        assert_eq!(
            (0..4).map(|n| chunks.near(n)).collect::<Vec<_>>(),
            [true, true, false, false]
        );
        // Page 6 spans 19.2..22.4: in the first chunk, 7.6 m short of the
        // second, past reach
        chunks.count([6, 2], 1);
        assert!(!chunks.near(2));
        chunks.count([2, 2], -1);
        chunks.count([10, 2], -1);
        assert_eq!(
            (0..4).map(|n| chunks.near(n)).collect::<Vec<_>>(),
            [true, false, false, false],
            "page 6 still lies in the first"
        );
        chunks.count([6, 2], -1);
        assert!((0..4).all(|n| !chunks.near(n)), "every page gone");
    }

    /// Chunks made again (a rebake, a reload) are counted again from the
    /// held pages; the same chunks are left alone.
    #[test]
    fn chunks_made_again_are_counted_again_from_the_held_pages() {
        let mut chunks = NearChunks::new(3.2);
        chunks.refit(row().into_iter(), Vec::new);
        chunks.count([10, 2], 1);
        assert!(!chunks.refit(row().into_iter(), || panic!("not asked: nothing moved")));
        // The same ground in two chunks 60 m a side
        let two = vec![[0.0, 0.0, 60.0, 30.0], [60.0, 0.0, 120.0, 30.0]];
        // Page 10 (x 32..35.2) in the first, page 30 (96..99.2) the second
        assert!(chunks.refit(two.into_iter(), || vec![[10, 2], [30, 2]]));
        assert!(chunks.near(0) && chunks.near(1));
        chunks.count([30, 2], -1);
        assert!(chunks.near(0) && !chunks.near(1));
        chunks.count([10, 2], -1);
        assert!(!chunks.near(0));
    }

    /// A table texel names the slot in its low 16 bits and the cells in the
    /// high 16, so a page in slot 0 with no cells set is still held.
    #[test]
    fn a_table_texel_holds_the_slot_and_the_cells() {
        assert_eq!(cell_value(0, 0), 1);
        assert_eq!(cell_value(41, 0b1000_0000_0000_0001), 42 | 0x8001 << 16);
        assert_eq!(cell_value(MOST_SLOTS - 1, 0xFFFF) & MOST_SLOTS, MOST_SLOTS);
    }

    /// The vertex stage's reach holds a fine pixel's reads from anywhere in
    /// a triangle: 12 texels, a footprint, the edge in texels and one.
    #[test]
    fn the_vertex_reach_holds_a_fine_pixels_reads_across_a_triangle() {
        assert_eq!(reach(0.0, 0.05), 21);
        // The bench's 0.94 m grid, diagonals 1.33 m: 27 texels more
        assert_eq!(reach(1.33, 0.05), 48);
        assert!(
            reach(f32::INFINITY, 0.05) > 0,
            "a nonsense edge stays a number"
        );
    }
}
