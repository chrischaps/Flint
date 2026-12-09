//! GPU texture cache — uploads imported textures and provides default fallbacks

use crate::gpu_counts::{CountedDevice, CountedQueue};
use flint_core::vfs;
use flint_import::ImportedTexture;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub use flint_pixels::{memoize_mip_chains, mip_chain};

/// The label [`crate::pipeline_cache`] counts kept textures under (#961):
/// `flint goldens` reports them apart from its pipelines.
pub const KEPT_TEXTURE_LABEL: &str = "Texture";

/// `device.create_texture_with_data`, or, while
/// [`crate::pipeline_cache`] is on (`flint goldens` in one process), the
/// texture an earlier renderer on this device made from the same pixels
/// (#961). Every case of a golden run builds a renderer of its own, and
/// each uploaded its scene's model and file textures again: on WARP that
/// upload was up to 8 s a case (the selection scene's 133 MB of mip
/// chains), more than the case's frame. The key is everything the texture
/// is made of: its size, levels, format, usage and a fingerprint of the
/// bytes, so two names with one image share it and a changed file is a
/// new texture. Only a texture nothing writes may come from here; the
/// cache marks it so [`TextureCache::update_rgba`] refuses it.
fn texture_with_data(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    desc: &wgpu::TextureDescriptor,
    data: &[u8],
) -> (wgpu::Texture, bool) {
    let make = || {
        device.create_texture_with_data_counted(
            queue,
            desc,
            wgpu::util::TextureDataOrder::LayerMajor,
            data,
        )
    };
    if !crate::pipeline_cache::enabled() {
        return (make(), false);
    }
    let parts = (
        desc.size,
        desc.mip_level_count,
        desc.format,
        desc.usage,
        data.len(),
        flint_pixels::fingerprint(data),
    );
    let kept = crate::pipeline_cache::shared(device, KEPT_TEXTURE_LABEL, parts, make);
    ((*kept).clone(), true)
}

/// Open and decode an image file through the file layer: `image::open`, but
/// the bytes come from [`vfs::read`] so a memory source works too. The format
/// comes from the path's extension, as `image::open` does, falling back to
/// sniffing the bytes when the extension names none.
pub fn open_image(path: &Path) -> image::ImageResult<image::DynamicImage> {
    flint_core::scope!("decode_image", path);
    let bytes = vfs::read(path).map_err(image::ImageError::IoError)?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes));
    match image::ImageFormat::from_path(path) {
        Ok(format) => reader.set_format(format),
        Err(_) => reader = reader.with_guessed_format()?,
    }
    reader.decode()
}

/// A GPU-resident texture with its view and sampler (each a handle: a
/// clone is the same texture, #1889)
#[derive(Clone)]
pub struct GpuTexture {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    /// Texture width in pixels
    pub width: u32,
    /// Texture height in pixels
    pub height: u32,
}

/// Whether a loose image file is a data map, by its name: the companion
/// maps `<tex>_normal` and `<tex>_roughness` are sampled linear, anything
/// else as sRGB colour. Only for files on disk; a model's own textures go
/// by how its materials use them.
pub fn is_data_map_name(name: &str) -> bool {
    name.contains("normal") || name.contains("roughness")
}

/// What a texture's texels hold, which decides how they are read: the
/// texture's format and what its sampler does at the edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapKind {
    /// A colour (base colour, a sprite, a terrain layer): stored sRGB and
    /// read back in linear light; it repeats, as a tiled surface does.
    Colour,
    /// Numbers read as stored (a normal map, roughness); it repeats.
    Data,
    /// Weights laid once over their ground (a terrain's splat map, #1835):
    /// read as stored, so 0.25 is a quarter and not the sRGB curve's 0.05,
    /// and held at the edge texels rather than reaching across the map to
    /// the opposite edge's.
    Weights,
}

impl MapKind {
    /// A loose file's kind by its name ([`is_data_map_name`]): data or colour.
    pub fn of_name(name: &str) -> Self {
        if is_data_map_name(name) {
            Self::Data
        } else {
            Self::Colour
        }
    }

    /// `Data` when `linear`, else `Colour`: the older boolean form.
    pub fn linear_if(linear: bool) -> Self {
        if linear {
            Self::Data
        } else {
            Self::Colour
        }
    }

    /// Whether the texels are sRGB colour (their mips are averaged in linear
    /// light).
    pub fn is_colour(self) -> bool {
        self == Self::Colour
    }

    /// The RGBA8 format the texels are stored in.
    pub fn format(self) -> wgpu::TextureFormat {
        match self {
            Self::Colour => wgpu::TextureFormat::Rgba8UnormSrgb,
            Self::Data | Self::Weights => wgpu::TextureFormat::Rgba8Unorm,
        }
    }

    /// What a sample past the texture's edge reads.
    pub fn address_mode(self) -> wgpu::AddressMode {
        match self {
            Self::Colour | Self::Data => wgpu::AddressMode::Repeat,
            Self::Weights => wgpu::AddressMode::ClampToEdge,
        }
    }

    /// The linear, mipmapped sampler a texture of this kind is read with.
    fn sampler(self, device: &wgpu::Device, name: &str) -> wgpu::Sampler {
        let edge = self.address_mode();
        device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some(&format!("{} Sampler", name)),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            address_mode_u: edge,
            address_mode_v: edge,
            ..Default::default()
        })
    }
}

/// Cache of GPU textures, keyed by name, with built-in defaults
pub struct TextureCache {
    textures: HashMap<String, GpuTexture>,
    /// The names whose texture is shared with other renderers on the device
    /// ([`texture_with_data`]): never written in place.
    kept: HashSet<String>,
    /// The names [`alias`](Self::alias) made: another name's texture again,
    /// which [`bytes`](Self::bytes) doesn't count twice (nor not at all,
    /// once the name it was made from is gone, #1924).
    aliases: HashSet<String>,
    /// 1x1 white texture (default base color)
    pub default_white: GpuTexture,
    /// 1x1 flat normal map (0.5, 0.5, 1.0) = straight up
    pub default_normal: GpuTexture,
    /// 1x1 default metallic-roughness (metallic=0, roughness=0.5)
    pub default_metallic_roughness: GpuTexture,
    /// Moves with every texture loaded, replaced, aliased or removed
    /// (#1831): see [`Self::stamp`].
    stamp: u64,
}

impl TextureCache {
    /// Every texture held, bytes, mips included (#1091). One kept with
    /// other renderers on the device ([`texture_with_data`]) counts in each.
    /// One held under several names ([`alias`](Self::alias)) counts once,
    /// whichever of them are left (#1924: a terrain's layer, held by the
    /// feature's kept name after the tile that loaded it was put again).
    /// No allocation: an alias is looked for among the names before it.
    pub fn bytes(&self) -> u64 {
        use crate::gpu_counts::bytes_of;
        let held = || self.textures.iter();
        let own: u64 = held()
            .filter(|(name, _)| !self.aliases.contains(*name))
            .map(|(_, t)| bytes_of(&t.texture))
            .sum();
        // An alias counts when no other name, own or an alias seen before
        // it, holds its texture
        let aliased: u64 = held()
            .enumerate()
            .filter(|(_, (name, _))| self.aliases.contains(*name))
            .filter(|(at, (_, t))| {
                !held().enumerate().any(|(other, (name, o))| {
                    o.texture == t.texture
                        && (other < *at || !self.aliases.contains(name))
                        && other != *at
                })
            })
            .map(|(_, (_, t))| bytes_of(&t.texture))
            .sum();
        own + aliased
            + bytes_of(&self.default_white.texture)
            + bytes_of(&self.default_normal.texture)
            + bytes_of(&self.default_metallic_roughness.texture)
    }

    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let default_white = Self::create_1x1(device, queue, [255, 255, 255, 255], "Default White");
        let default_normal =
            Self::create_1x1(device, queue, [128, 128, 255, 255], "Default Normal");
        // Green channel = roughness 0.5 (128/255), Blue channel = metallic 0.0 (0/255)
        // glTF packs metallic in blue, roughness in green
        let default_metallic_roughness =
            Self::create_1x1(device, queue, [0, 128, 0, 255], "Default MR");

        Self {
            textures: HashMap::new(),
            kept: HashSet::new(),
            aliases: HashSet::new(),
            default_white,
            default_normal,
            default_metallic_roughness,
            stamp: crate::cache_stamp::next(),
        }
    }

    /// A stamp new to the process, taken each time a texture is loaded,
    /// replaced, aliased or removed. Two equal readings mean every name
    /// resolves to the texture it did, so extraction keeps a still
    /// entity's draws (#1831). Writing a texture's texels in place
    /// ([`Self::update_rgba`]) keeps it: the views are the same.
    pub fn stamp(&self) -> u64 {
        self.stamp
    }

    fn create_1x1(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        color: [u8; 4],
        label: &str,
    ) -> GpuTexture {
        let texture = device.create_texture_with_data_counted(
            queue,
            &wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &color,
        );

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some(&format!("{} Sampler", label)),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        GpuTexture {
            texture,
            view,
            sampler,
            width: 1,
            height: 1,
        }
    }

    /// Upload an imported texture to the GPU.
    ///
    /// `linear` is for data maps (normal, metallic-roughness): they're
    /// sampled as stored. Colour maps (base colour, emissive) are sRGB. The
    /// caller decides from how the material uses the texture, since a glTF
    /// texture's name says nothing about it. The whole mip chain is built
    /// (see [`mip_chain`]), so a model's painted texture seen from far off
    /// (generated ground, signage) settles instead of shimmering.
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        name: &str,
        imported: &ImportedTexture,
        linear: bool,
    ) {
        if self.textures.contains_key(name) {
            return;
        }

        // Convert to RGBA8 if needed
        let rgba_data = flint_pixels::to_rgba8(
            &imported.data,
            &imported.format,
            imported.width,
            imported.height,
        );

        let kind = MapKind::linear_if(linear);
        let format = kind.format();

        let (data, mip_level_count) = mip_chain(
            &rgba_data,
            imported.width,
            imported.height,
            kind.is_colour(),
        );

        let (texture, kept) = texture_with_data(
            device,
            queue,
            &wgpu::TextureDescriptor {
                label: Some(name),
                size: wgpu::Extent3d {
                    width: imported.width,
                    height: imported.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            &data,
        );
        if kept {
            self.kept.insert(name.to_string());
        }

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = kind.sampler(device, name);

        self.stamp = crate::cache_stamp::next();
        self.textures.insert(
            name.to_string(),
            GpuTexture {
                texture,
                view,
                sampler,
                width: imported.width,
                height: imported.height,
            },
        );
    }

    /// Load a texture from an image file on disk, its kind by its name
    /// ([`MapKind::of_name`]).
    /// Returns Ok(true) if newly loaded, Ok(false) if already cached.
    pub fn load_file(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        name: &str,
        path: &Path,
    ) -> Result<bool, String> {
        self.load_file_with(device, queue, name, path, false, MapKind::of_name(name))
    }

    /// [`load_file`](Self::load_file) read as `kind`, whatever the name
    /// says: a terrain's splat map is [`MapKind::Weights`] (#1835).
    pub fn load_file_as(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        name: &str,
        path: &Path,
        kind: MapKind,
    ) -> Result<bool, String> {
        self.load_file_with(device, queue, name, path, false, kind)
    }

    /// [`load_file`](Self::load_file) with a full mip chain, for surfaces
    /// seen at grazing angles and long distances (roads, floors) where a
    /// single level shimmers. Levels are box-filtered on the CPU, colour in
    /// linear light. If `name` is already cached it is kept as it is.
    pub fn load_file_mipmapped(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        name: &str,
        path: &Path,
    ) -> Result<bool, String> {
        self.load_file_with(device, queue, name, path, true, MapKind::of_name(name))
    }

    fn load_file_with(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        name: &str,
        path: &Path,
        mipmaps: bool,
        kind: MapKind,
    ) -> Result<bool, String> {
        if self.textures.contains_key(name) {
            return Ok(false);
        }
        // A texture decoded on first sight is a likely hitch (#1077)
        flint_core::scope!("load_texture", name);
        let _note =
            flint_core::frame_notes::begin(flint_core::frame_notes::NoteKind::TextureLoad, || {
                flint_core::project::shown(path)
            });

        let img = open_image(path)
            .map_err(|e| format!("Failed to open image '{}': {}", path.display(), e))?;
        let rgba = img.to_rgba8();
        let (width, height) = rgba.dimensions();

        let format = kind.format();

        let (data, mip_level_count) = if mipmaps {
            flint_core::scope!("mip_chain");
            mip_chain(&rgba, width, height, kind.is_colour())
        } else {
            (rgba.into_raw(), 1)
        };

        flint_core::scope!("upload_texture", data.len());
        let (texture, kept) = texture_with_data(
            device,
            queue,
            &wgpu::TextureDescriptor {
                label: Some(name),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            &data,
        );
        if kept {
            self.kept.insert(name.to_string());
        }

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = kind.sampler(device, name);

        self.stamp = crate::cache_stamp::next();
        self.textures.insert(
            name.to_string(),
            GpuTexture {
                texture,
                view,
                sampler,
                width,
                height,
            },
        );

        Ok(true)
    }

    /// Upload raw RGBA8 pixel data to the GPU as a named texture, read as
    /// `kind` says (its format and its edges).
    ///
    /// Returns `Ok(true)` if newly uploaded, `Ok(false)` if already cached.
    pub fn upload_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        name: &str,
        width: u32,
        height: u32,
        data: &[u8],
        kind: MapKind,
    ) -> Result<bool, String> {
        if self.textures.contains_key(name) {
            return Ok(false);
        }

        let expected = (width * height * 4) as usize;
        if data.len() != expected {
            return Err(format!(
                "RGBA data length {} doesn't match {}x{}x4 = {}",
                data.len(),
                width,
                height,
                expected
            ));
        }

        let format = kind.format();

        let texture = device.create_texture_with_data_counted(
            queue,
            &wgpu::TextureDescriptor {
                label: Some(name),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            data,
        );

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = kind.sampler(device, name);

        self.stamp = crate::cache_stamp::next();
        self.textures.insert(
            name.to_string(),
            GpuTexture {
                texture,
                view,
                sampler,
                width,
                height,
            },
        );

        Ok(true)
    }

    /// [`upload_rgba`](Self::upload_rgba)'s texture with nothing written in
    /// it yet (#1889): filled by [`write_rgba_rows`](Self::write_rgba_rows)
    /// a slice of rows at a time, so a terrain tile streaming in never
    /// copies its whole splat map on one frame. One level, as `upload_rgba`
    /// makes. `Ok(false)` when `name` is cached already (left as it is).
    pub fn reserve_rgba(
        &mut self,
        device: &wgpu::Device,
        name: &str,
        width: u32,
        height: u32,
        kind: MapKind,
    ) -> Result<bool, String> {
        if self.textures.contains_key(name) {
            return Ok(false);
        }
        if width == 0 || height == 0 {
            return Err(format!("a {width}x{height} texture holds nothing"));
        }
        let format = kind.format();
        let texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some(name),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = kind.sampler(device, name);
        self.stamp = crate::cache_stamp::next();
        self.textures.insert(
            name.to_string(),
            GpuTexture {
                texture,
                view,
                sampler,
                width,
                height,
            },
        );
        Ok(true)
    }

    /// Rows `y..y + rows` of a texture [`reserve_rgba`](Self::reserve_rgba)
    /// made, from `data` (the whole image's RGBA8, row by row): what
    /// `upload_rgba` would have put there.
    pub fn write_rgba_rows(
        &self,
        queue: &wgpu::Queue,
        name: &str,
        y: u32,
        rows: u32,
        data: &[u8],
    ) -> Result<(), String> {
        let tex = self
            .textures
            .get(name)
            .ok_or_else(|| format!("Texture '{}' not found in cache", name))?;
        let (w, h) = (tex.width, tex.height);
        let rows = rows.min(h.saturating_sub(y));
        if rows == 0 {
            return Ok(());
        }
        if data.len() != (w * h * 4) as usize {
            return Err(format!(
                "Data length {} doesn't match {w}x{h}x4 = {}",
                data.len(),
                w * h * 4
            ));
        }
        let from = (y * w * 4) as usize;
        let to = ((y + rows) * w * 4) as usize;
        queue.write_texture_counted(
            wgpu::TexelCopyTextureInfo {
                texture: &tex.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 0, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &data[from..to],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(rows),
            },
            wgpu::Extent3d {
                width: w,
                height: rows,
                depth_or_array_layers: 1,
            },
        );
        Ok(())
    }

    /// Check if a texture is already cached by name.
    pub fn contains(&self, name: &str) -> bool {
        self.textures.contains_key(name)
    }

    /// Get a texture by name, returning None if not found
    pub fn get(&self, name: &str) -> Option<&GpuTexture> {
        self.textures.get(name)
    }

    /// Get the pixel dimensions of a cached texture
    pub fn get_dimensions(&self, name: &str) -> Option<(u32, u32)> {
        self.textures.get(name).map(|t| (t.width, t.height))
    }

    /// Update an existing texture's pixel data in-place on the GPU.
    ///
    /// The texture must already exist and the data must match its dimensions.
    /// Uses `queue.write_texture_counted()` — no bind group rebuild needed.
    pub fn update_rgba(&self, queue: &wgpu::Queue, name: &str, data: &[u8]) -> Result<(), String> {
        let tex = self
            .textures
            .get(name)
            .ok_or_else(|| format!("Texture '{}' not found in cache", name))?;
        // A texture another renderer draws with too (#961) is never written:
        // the write would reach that renderer's frames
        if self.kept.contains(name) {
            return Err(format!(
                "Texture '{name}' is shared with other renderers on this device                  (the pipeline cache is on), so it can't be written in place"
            ));
        }

        let expected = (tex.width * tex.height * 4) as usize;
        if data.len() != expected {
            return Err(format!(
                "Data length {} doesn't match {}x{}x4 = {}",
                data.len(),
                tex.width,
                tex.height,
                expected
            ));
        }

        // A mipmapped texture gets its whole chain rebuilt, or the smaller
        // levels would go on showing the old image at a distance.
        let levels = tex.texture.mip_level_count();
        let chain;
        let data = if levels > 1 {
            let srgb = tex.texture.format() == wgpu::TextureFormat::Rgba8UnormSrgb;
            chain = mip_chain(data, tex.width, tex.height, srgb).0;
            chain.as_slice()
        } else {
            data
        };

        let (mut w, mut h, mut offset) = (tex.width, tex.height, 0usize);
        for level in 0..levels {
            let len = (w * h * 4) as usize;
            queue.write_texture_counted(
                wgpu::TexelCopyTextureInfo {
                    texture: &tex.texture,
                    mip_level: level,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &data[offset..offset + len],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
            offset += len;
            w = (w / 2).max(1);
            h = (h / 2).max(1);
        }

        Ok(())
    }

    /// Remove a texture from the cache by name.
    pub fn remove_texture(&mut self, name: &str) {
        self.stamp = crate::cache_stamp::next();
        self.textures.remove(name);
        self.kept.remove(name);
        self.aliases.remove(name);
    }

    /// Hold the texture cached as `from` under `name` too (#1889): the same
    /// GPU texture, view and sampler, no copy and no decode, so a terrain
    /// tile that streams in takes its range's layers from one already
    /// loaded. Each name is removed on its own; the texture lives while
    /// either holds it. Counted once in [`bytes`](Self::bytes). `false`
    /// when nothing is cached as `from` (`name` is then left as it was).
    pub fn alias(&mut self, name: &str, from: &str) -> bool {
        let Some(texture) = self.textures.get(from).cloned() else {
            return false;
        };
        self.stamp = crate::cache_stamp::next();
        self.textures.insert(name.to_string(), texture);
        self.aliases.insert(name.to_string());
        true
    }

    /// Clear all user-loaded textures (preserves built-in defaults)
    pub fn clear_user_textures(&mut self) {
        self.stamp = crate::cache_stamp::next();
        self.textures.clear();
        self.kept.clear();
        self.aliases.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A texture held under several names counts once in `bytes`, however
    /// many of them are left, and not at all once none is (#1924).
    #[test]
    fn an_aliased_texture_counts_once_whichever_names_hold_it() {
        let Some(gpu) = crate::shared_gpu::lease() else {
            crate::gpu_select::skip_without_gpu("no GPU adapter");
            return;
        };
        let (device, queue) = (&gpu.gpu.device, &gpu.gpu.queue);
        let mut tc = TextureCache::new(device, queue);
        let none = tc.bytes();
        let pixels = vec![200u8; 8 * 8 * 4];
        tc.upload_rgba(device, queue, "a", 8, 8, &pixels, MapKind::Weights)
            .unwrap();
        let one = tc.bytes();
        assert_eq!(one - none, 8 * 8 * 4);

        assert!(tc.alias("b", "a") && tc.alias("c", "b"));
        assert_eq!(tc.bytes(), one, "three names, one texture");
        tc.remove_texture("a");
        assert_eq!(tc.bytes(), one, "held by its aliases alone");
        tc.remove_texture("c");
        assert_eq!(tc.bytes(), one, "held by one alias");
        tc.remove_texture("b");
        assert_eq!(tc.bytes(), none, "held by none");
    }
}
