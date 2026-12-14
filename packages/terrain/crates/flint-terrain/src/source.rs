//! A terrain made from its recipe at load (#1697).
//!
//! A `terrain` component may name its `.terrain.toml` (`spec`). The recipe
//! is then the terrain's source: its `[geometry]` and `[textures]` are the
//! terrain's settings (a key written on the component wins:
//! [`TerrainConfig::from_spec`], [`TerrainConfig::over`]), its `[grass]`
//! the grass package's to read (#1863), and its
//! height layers and splat rules are baked through [`bake`](crate::bake)
//! into the two maps the scene used to name as PNGs.
//!
//! **The bake is cached** ([`baked`]). The key is what the bake reads and
//! nothing else ([`BakeKey`]: the geometry, the height layers, the splat
//! rules and the seed, with [`BAKE_REVISION`]), so an edit to a comment, a
//! texture or the grass never bakes again. A process keeps the last few
//! bakes in memory; under that is a disk tier in the procgen cache's own
//! folder (`.flint/procgen-cache/` at the project root, or
//! `FLINT_PROCGEN_CACHE`, whose `0` turns it off), as files of their own
//! extension, which procgen's trim leaves alone. A hit is the same bytes as
//! the bake: the heights as f32s, the splat as it was made.
//!
//! **The heights are the PNG's**: [`TerrainMaps::png_heights`] quantizes
//! them as `encode_heightmap_png` does, so a terrain made from its recipe
//! and one made from the PNGs `flint gen` wrote from it are the same mesh,
//! bit for bit.

use crate::bake::{height_samples, TerrainMaps};
use crate::spec::{SpecIssue, TerrainSpec};
use crate::{Heightmap, HeightmapFiles, TerrainConfig};
use flint_core::project::Project;
use flint_core::ContentHash;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Bump when the bake's output changes for the same spec (a new layer
/// rule, a fixed bug): every cached bake is then a miss. 2: hydraulic
/// erosion became droplets (#1708), which bakes a hydraulic layer anew.
/// 3: a splat rule's slope is rise over run, and `[splat] fallback` (#1696).
pub const BAKE_REVISION: u32 = 3;

/// The ending of a cached bake's file in the cache folder.
pub const CACHE_EXTENSION: &str = "terrain-maps";

/// Bakes a process keeps in memory.
const MEMORY_BAKES: usize = 4;

/// What the disk tier keeps: the newest bakes (the most recently made or
/// used) while there are at most 16 of them and they come to at most 1 GB
/// (#2144). A bake's file is 8 bytes a texel, so that is the last 14 of the
/// Range's (3073², 72 MB), 7 at 4097² (a hair over 128 MB each) and 3 at 6145².
#[cfg(not(target_arch = "wasm32"))]
const DISK: DiskLimits = DiskLimits {
    bakes: 16,
    bytes: 1 << 30,
};

/// How much the disk tier keeps. The newest bake is kept whatever its
/// size: one over the bytes is written, and kept alone.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy)]
struct DiskLimits {
    bakes: usize,
    bytes: u64,
}

/// A recipe as a scene's terrain reads it: the spec, what in it nothing
/// reads, and where it is.
#[derive(Debug, Clone)]
pub struct SpecSource {
    pub path: PathBuf,
    pub spec: TerrainSpec,
    pub issues: Vec<SpecIssue>,
}

impl SpecSource {
    /// Read the spec at `path` through the vfs.
    pub fn read(path: &Path) -> Result<Self, String> {
        let (spec, issues) = TerrainSpec::from_file_checked(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            spec,
            issues,
        })
    }

    /// The seed the bake takes: the component's `seed` when it writes one,
    /// else the spec's `[seed] value`. A spec whose seed mode is `random`
    /// still bakes its value here: a scene is drawn the same every load.
    pub fn seed(&self, component_seed: Option<u64>) -> u64 {
        component_seed.unwrap_or(self.spec.seed.value)
    }

    /// The folder the spec is in, which its `[textures]` paths are from.
    pub fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new(""))
    }
}

/// What the bake reads of a spec, and the seed: the cache's key.
#[derive(serde::Serialize)]
pub struct BakeKey<'a> {
    revision: u32,
    seed: u64,
    geometry: &'a crate::spec::GeometryConfig,
    height_layers: &'a [crate::spec::HeightLayer],
    splat_rules: &'a [crate::spec::SplatRule],
    /// What a texel no rule covers is painted (#1696)
    splat: &'a crate::spec::SplatConfig,
}

impl<'a> BakeKey<'a> {
    pub fn of(spec: &'a TerrainSpec, seed: u64) -> Self {
        Self {
            revision: BAKE_REVISION,
            seed,
            geometry: &spec.geometry,
            height_layers: &spec.height_layers,
            splat_rules: &spec.splat_rules,
            splat: &spec.splat,
        }
    }

    /// The key's hash: its TOML's, so two spellings of one recipe agree.
    pub fn hash(&self) -> ContentHash {
        let text = toml::to_string(self).unwrap_or_default();
        ContentHash::from_str(&text)
    }
}

/// Where a bake came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Baked {
    /// This process baked it before.
    Memory,
    /// The disk tier had it.
    Disk,
    /// Baked now.
    Now,
}

impl Baked {
    pub fn words(self) -> &'static str {
        match self {
            Baked::Memory => "from memory",
            Baked::Disk => "from the disk cache",
            Baked::Now => "baked",
        }
    }
}

static MEMORY: Mutex<Vec<(ContentHash, Arc<TerrainMaps>)>> = Mutex::new(Vec::new());

/// The maps `spec` bakes at `seed`: from memory, else from the disk tier in
/// `disk` (when there is one), else baked now and kept in both.
pub fn baked(spec: &TerrainSpec, seed: u64, disk: Option<&Path>) -> (Arc<TerrainMaps>, Baked) {
    let key = BakeKey::of(spec, seed).hash();
    if let Some(maps) = remembered(&key) {
        return (maps, Baked::Memory);
    }
    if let Some(maps) = disk.and_then(|dir| read_cached(dir, &key)) {
        let maps = Arc::new(maps);
        remember(key, maps.clone());
        return (maps, Baked::Disk);
    }
    let maps = Arc::new(crate::bake(spec, seed));
    if let Some(dir) = disk {
        write_cached(dir, &key, &maps);
    }
    remember(key, maps.clone());
    (maps, Baked::Now)
}

fn remembered(key: &ContentHash) -> Option<Arc<TerrainMaps>> {
    let mut memory = MEMORY.lock().ok()?;
    let at = memory.iter().position(|(k, _)| k == key)?;
    // The newest last
    let entry = memory.remove(at);
    let maps = entry.1.clone();
    memory.push(entry);
    Some(maps)
}

fn remember(key: ContentHash, maps: Arc<TerrainMaps>) {
    if let Ok(mut memory) = MEMORY.lock() {
        memory.retain(|(k, _)| *k != key);
        memory.push((key, maps));
        let over = memory.len().saturating_sub(MEMORY_BAKES);
        memory.drain(..over);
    }
}

/// Forget every bake this process keeps in memory (tests, and a tool that
/// wants the disk tier's word).
pub fn forget_bakes() {
    if let Ok(mut memory) = MEMORY.lock() {
        memory.clear();
    }
}

/// Where the disk tier is for a scene in `scene_dir`: the procgen cache's
/// folder, by its rule (`FLINT_PROCGEN_CACHE=<dir>`, `0` for none, else
/// `.flint/procgen-cache/` at the project root). None on the web.
pub fn cache_dir(project: &flint_core::project::Project, scene_dir: &Path) -> Option<PathBuf> {
    if cfg!(target_arch = "wasm32") {
        return None;
    }
    match flint_core::env::PROCGEN_CACHE.get() {
        Some(flint_core::env::Value::Off) => None,
        Some(flint_core::env::Value::Path(dir)) => Some(dir),
        _ => Some(
            project
                .root_for(scene_dir)
                .join(".flint")
                .join("procgen-cache"),
        ),
    }
}

/// The file magic and layout version of a cached bake.
const MAGIC: &[u8; 4] = b"FTMC";
/// 2: the header carries the texels no splat rule covered (#1696).
const FORMAT: u32 = 2;
const HEADER: usize = 28;

fn cache_file(dir: &Path, key: &ContentHash) -> PathBuf {
    dir.join(format!("{}.{CACHE_EXTENSION}", key.to_hex()))
}

/// A bake's bytes: magic, format, resolution, seed, the texels no rule
/// covered, then the heights as little-endian f32s and the splat as it is.
pub fn encode_maps(maps: &TerrainMaps) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + maps.heights.len() * 4 + maps.splat.len());
    write_maps(&mut out, maps).expect("a Vec takes every write");
    out
}

/// The heights are written and read this many at a time, through a buffer
/// of their bytes: a copy of the whole file is never made (#2144).
const HEIGHTS_AT_ONCE: usize = 16 * 1024;

/// [`encode_maps`]'s bytes written to `out` as they are made.
pub fn write_maps(out: &mut impl std::io::Write, maps: &TerrainMaps) -> std::io::Result<()> {
    out.write_all(MAGIC)?;
    out.write_all(&FORMAT.to_le_bytes())?;
    out.write_all(&maps.resolution.to_le_bytes())?;
    out.write_all(&maps.seed.to_le_bytes())?;
    out.write_all(&(maps.uncovered as u64).to_le_bytes())?;
    let mut bytes = Vec::with_capacity(HEIGHTS_AT_ONCE * 4);
    for some in maps.heights.chunks(HEIGHTS_AT_ONCE) {
        bytes.clear();
        bytes.extend(some.iter().flat_map(|h| h.to_le_bytes()));
        out.write_all(&bytes)?;
    }
    out.write_all(&maps.splat)
}

/// [`encode_maps`] read back; `None` for anything else.
pub fn decode_maps(bytes: &[u8]) -> Option<TerrainMaps> {
    read_maps(&mut &bytes[..], bytes.len() as u64)
}

/// A bake of `len` bytes read from `from` ([`write_maps`]'s); `None` for
/// anything else. The heights and the splat are read into their own
/// vectors, so the read holds the maps and no copy of the file beside them
/// (#2144: it held both, twice the maps at its peak).
pub fn read_maps(from: &mut impl std::io::Read, len: u64) -> Option<TerrainMaps> {
    let mut head = [0u8; HEADER];
    from.read_exact(&mut head).ok()?;
    if &head[..4] != MAGIC || u32::from_le_bytes(head[4..8].try_into().ok()?) != FORMAT {
        return None;
    }
    let resolution = u32::from_le_bytes(head[8..12].try_into().ok()?);
    let seed = u64::from_le_bytes(head[12..20].try_into().ok()?);
    let uncovered = u64::from_le_bytes(head[20..28].try_into().ok()?) as usize;
    let texels = resolution as usize * resolution as usize;
    // Before anything is made of the header's word
    if len != HEADER as u64 + texels as u64 * 8 {
        return None;
    }
    let mut heights = Vec::with_capacity(texels);
    let mut bytes = vec![0u8; HEIGHTS_AT_ONCE.min(texels) * 4];
    while heights.len() < texels {
        let some = &mut bytes[..(texels - heights.len()).min(HEIGHTS_AT_ONCE) * 4];
        from.read_exact(some).ok()?;
        heights.extend(
            some.as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b)),
        );
    }
    drop(bytes);
    let mut splat = vec![0u8; texels * 4];
    from.read_exact(&mut splat).ok()?;
    // And nothing after it
    if from.read(&mut [0u8; 1]).ok()? != 0 {
        return None;
    }
    Some(TerrainMaps {
        heights,
        splat,
        resolution,
        uncovered,
        seed,
    })
}

/// A cached bake, read from the disk a piece at a time ([`read_maps`]): the
/// vfs reads a file whole, and this folder is the engine's own on the disk,
/// which no bundle holds.
#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::disallowed_methods)] // the engine's own cache folder on the disk, which no bundle holds
fn read_cached(dir: &Path, key: &ContentHash) -> Option<TerrainMaps> {
    let path = cache_file(dir, key);
    let maps = {
        let mut file = std::fs::File::open(&path).ok()?;
        let len = file.metadata().ok()?.len();
        read_maps(&mut file, len)
        // Closed here, before it is touched or removed
    };
    kept_or_removed(&path, maps)
}

#[cfg(target_arch = "wasm32")]
fn read_cached(dir: &Path, key: &ContentHash) -> Option<TerrainMaps> {
    let path = cache_file(dir, key);
    let maps = decode_maps(&flint_core::vfs::read(&path).ok()?);
    kept_or_removed(&path, maps)
}

/// A bake read is touched (the newest now), one that didn't read removed.
fn kept_or_removed(path: &Path, maps: Option<TerrainMaps>) -> Option<TerrainMaps> {
    if maps.is_some() {
        touch(path);
    } else {
        remove(path);
    }
    maps
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::disallowed_methods)] // the engine's own cache folder on the disk, which no bundle holds
fn touch(path: &Path) {
    if let Ok(file) = std::fs::File::options().append(true).open(path) {
        let _ = file.set_modified(web_time::SystemTime::now());
    }
}

#[cfg(target_arch = "wasm32")]
fn touch(_path: &Path) {}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::disallowed_methods)] // the engine's own cache folder on the disk, which no bundle holds
fn remove(path: &Path) {
    let _ = std::fs::remove_file(path);
}

#[cfg(target_arch = "wasm32")]
fn remove(_path: &Path) {}

/// Write beside the final name, rename into place, then trim the folder to
/// [`DISK`]. A failure is a cache that didn't fill, nothing more.
#[cfg(not(target_arch = "wasm32"))]
fn write_cached(dir: &Path, key: &ContentHash, maps: &TerrainMaps) {
    write_cached_within(dir, key, maps, DISK);
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::disallowed_methods)] // writes and lists the engine's own cache folder on the disk
fn write_cached_within(dir: &Path, key: &ContentHash, maps: &TerrainMaps, limits: DiskLimits) {
    use std::io::Write;
    let path = cache_file(dir, key);
    let tmp = path.with_extension(format!("{CACHE_EXTENSION}.{}.tmp", std::process::id()));
    let written = std::fs::create_dir_all(dir)
        .and_then(|_| {
            let mut out = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp)?);
            write_maps(&mut out, maps)?;
            out.flush()
            // Closed here, before the rename
        })
        .and_then(|_| std::fs::rename(&tmp, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let bakes: Vec<CachedBake> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == CACHE_EXTENSION))
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some(CachedBake {
                used: meta.modified().ok()?,
                bytes: meta.len(),
                path: e.path(),
            })
        })
        .collect();
    for old in past_limits(bakes, &path, limits) {
        let _ = std::fs::remove_file(old);
    }
}

/// A bake's file in the disk tier: when it was last made or used, its size.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
struct CachedBake {
    used: web_time::SystemTime,
    bytes: u64,
    path: PathBuf,
}

/// The bakes past `limits`: newest first (`newest`, the one just written,
/// before all), a bake is kept while the kept are no more than
/// `limits.bakes` and their bytes no more than `limits.bytes`; the first
/// that doesn't fit and every older one go. `newest` is always kept.
#[cfg(not(target_arch = "wasm32"))]
fn past_limits(mut bakes: Vec<CachedBake>, newest: &Path, limits: DiskLimits) -> Vec<PathBuf> {
    bakes.sort_by(|a, b| {
        (b.path == newest)
            .cmp(&(a.path == newest))
            .then(b.used.cmp(&a.used))
            .then(a.path.cmp(&b.path))
    });
    let (mut kept, mut bytes) = (0usize, 0u64);
    let mut full = false;
    let mut gone = Vec::new();
    for bake in bakes {
        let first = kept == 0 && bake.path == newest;
        full = full
            || !first
                && (kept + 1 > limits.bakes || bytes.saturating_add(bake.bytes) > limits.bytes);
        if full {
            gone.push(bake.path);
        } else {
            kept += 1;
            bytes = bytes.saturating_add(bake.bytes);
        }
    }
    gone
}

#[cfg(target_arch = "wasm32")]
fn write_cached(_dir: &Path, _key: &ContentHash, _maps: &TerrainMaps) {}

/// A recipe read and baked: what a worker thread hands back (#1697), with
/// no world or GPU in it.
#[derive(Debug, Clone)]
pub struct Recipe {
    pub source: SpecSource,
    pub maps: Arc<TerrainMaps>,
    pub baked: Baked,
    pub seed: u64,
    /// How long the read and the bake (or the cache's answer) took.
    pub ms: f64,
}

impl Recipe {
    /// Read the spec at `path` and bake it at the component's `seed` (else
    /// the spec's), through the cache ([`baked`]; `disk` its disk tier).
    pub fn bake(path: &Path, seed: Option<u64>, disk: Option<&Path>) -> Result<Self, String> {
        let start = web_time::Instant::now();
        let source = SpecSource::read(path)?;
        let seed = source.seed(seed);
        let (maps, baked) = baked(&source.spec, seed, disk);
        Ok(Self {
            source,
            maps,
            baked,
            seed,
            ms: start.elapsed().as_secs_f64() * 1000.0,
        })
    }

    /// `relief.terrain.toml (seed 70): baked in 840 ms`, for the load line.
    pub fn words(&self) -> String {
        format!(
            "{} (seed {}): {} in {:.0} ms",
            flint_core::project::shown(&self.source.path),
            self.seed,
            self.baked.words(),
            self.ms
        )
    }
}

/// Where a terrain's splat map comes from.
#[derive(Debug, Clone)]
pub enum SplatMap {
    None,
    /// A name the project's search takes from the scene's folder.
    File(String),
    /// Its recipe's bake.
    Baked(Arc<TerrainMaps>),
    /// A tile's window of its range's bake (#1888).
    Cut(Arc<flint_geometry::ground::SplatWeights>),
}

impl SplatMap {
    /// Its layer weights with no GPU (#1819): the bake's bytes, or the
    /// file's, found as the renderer finds it and decoded to RGBA8 (an
    /// image with no alpha reads 255 there, as the texture does). `Err`
    /// says why a file didn't read; `Ok(None)`: there is no splat map.
    pub fn weights(
        &self,
        project: &Project,
        scene_dir: &Path,
    ) -> Result<Option<flint_geometry::ground::SplatWeights>, String> {
        use flint_geometry::ground::SplatWeights;
        match self {
            SplatMap::None => Ok(None),
            SplatMap::File(name) if name.is_empty() => Ok(None),
            SplatMap::Baked(maps) => Ok(SplatWeights::new(
                maps.resolution,
                maps.resolution,
                maps.splat.clone(),
            )),
            SplatMap::Cut(window) => Ok(Some((**window).clone())),
            SplatMap::File(name) => {
                let path = project
                    .resolve(flint_core::project::AssetKind::Files, name, scene_dir)
                    .map_err(|not_found| not_found.to_string())?;
                let bytes =
                    flint_core::vfs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes));
                match image::ImageFormat::from_path(&path) {
                    Ok(format) => reader.set_format(format),
                    Err(_) => {
                        reader = reader
                            .with_guessed_format()
                            .map_err(|e| format!("{}: {e}", path.display()))?
                    }
                }
                let rgba = reader
                    .decode()
                    .map_err(|e| format!("{}: {e}", path.display()))?
                    .to_rgba8();
                let (w, h) = rgba.dimensions();
                Ok(SplatWeights::new(w, h, rgba.into_raw()))
            }
        }
    }
}

/// A terrain's settings and maps, from its component over its recipe: all
/// a host needs to build it, with no GPU in it.
#[derive(Debug, Clone)]
pub struct MadeTerrain {
    pub config: TerrainConfig,
    pub heightmap: Heightmap,
    pub splat: SplatMap,
    /// The recipe it was made from, when it names one.
    pub recipe: Option<Recipe>,
    /// Its place in its range, when it is a tile of one (#1888).
    pub tile: Option<crate::tile::MadeTile>,
    /// Its recipe's rock (#1988), set into `heightmap` already: every
    /// piece of the range, for a tile (each tile spawns its own share), a
    /// tile that streams too (#2279). `None` with no `[[rock]]`.
    pub rocks: Option<Arc<crate::rock::Rocks>>,
}

impl MadeTerrain {
    /// Where it stands: the entity's transform's position, plus a tile's
    /// offset from its range's corner (#1888).
    pub fn position(&self, transform: [f32; 3]) -> [f32; 3] {
        match &self.tile {
            Some(tile) => [
                transform[0] + tile.offset[0],
                transform[1],
                transform[2] + tile.offset[1],
            ],
            None => transform,
        }
    }
}

/// The recipe a `terrain` component names (`spec`), found by the project's
/// search from the scene's folder: `None` when it names none, `Err` (the
/// paths tried) when it isn't there.
pub fn spec_path(
    view: &flint_ecs::ComponentView<'_>,
    project: &Project,
    scene_dir: &Path,
) -> Option<Result<PathBuf, String>> {
    let name = view.opt_str("spec").filter(|s| !s.is_empty())?;
    Some(
        project
            .resolve(flint_core::project::AssetKind::Files, name, scene_dir)
            .map_err(|not_found| format!("terrain spec: {not_found}")),
    )
}

/// A terrain component made into its settings and maps (#1697): read its
/// recipe and bake it (a cache hit when nothing the bake reads changed),
/// take the recipe's settings, then the component's keys over them. A
/// `heightmap` or `splat_map` the component writes is used in place of the
/// bake's. A spec that can't be read, or no heightmap at all, is `Err`.
pub fn make_terrain(
    view: &flint_ecs::ComponentView<'_>,
    project: &Project,
    scene_dir: &Path,
) -> Result<MadeTerrain, String> {
    let recipe = match spec_path(view, project, scene_dir) {
        None => None,
        Some(path) => {
            let seed = view.opt_i64("seed").map(|s| s as u64);
            Some(Recipe::bake(
                &path?,
                seed,
                cache_dir(project, scene_dir).as_deref(),
            )?)
        }
    };
    made_from(view, recipe, project, scene_dir)
}

/// [`make_terrain`] with its recipe already baked (a hot reload's worker
/// baked it): the settings and the maps. A terrain that streams reads its
/// recipe's scatter rules with no `impostor` as having the default one
/// ([`crate::stream::default_impostors`], #1979).
pub fn made_from(
    view: &flint_ecs::ComponentView<'_>,
    recipe: Option<Recipe>,
    project: &Project,
    scene_dir: &Path,
) -> Result<MadeTerrain, String> {
    // A streamed range's props past the load radius stand as cards (#1979)
    let mut recipe = recipe;
    if let Some(recipe) = recipe.as_mut().filter(|_| crate::stream::streams(view)) {
        crate::stream::default_impostors(
            &mut recipe.source.spec,
            &recipe.source.path,
            project,
            scene_dir,
        );
    }
    let base = match &recipe {
        Some(recipe) => TerrainConfig::from_spec(&recipe.source, scene_dir),
        None => TerrainConfig::default(),
    };
    let mut config = TerrainConfig::over(view, base);

    // A tile of a range (#1888): its share of the range's bake
    if let Some(tile) = crate::tile::tile_key(view) {
        let tile = tile?;
        let Some(made) = &recipe else {
            return Err(
                "names a `tile` but no `spec`: a tile is cut from its recipe's range".into(),
            );
        };
        if !config.heightmap_path.is_empty() || !config.splat_map_path.is_empty() {
            return Err(
                "a tile is cut from its recipe's bake: it takes no `heightmap` or `splat_map`"
                    .into(),
            );
        }
        let tiles = made.source.spec.geometry.tiles();
        let maps = &made.maps;
        // The range's rock, placed over the whole range, so each tile
        // carves its samples (its neighbours' ring too) as the next does
        let grid = rock_grid(&config, maps.resolution);
        let rocks = range_rocks(made, &grid);
        let height = |i: usize| {
            let h = png_height(maps.heights[i]);
            match &rocks {
                Some(rocks) => grid.carve(rocks, i, h),
                None => h,
            }
        };
        // Each sample quantized as the PNG would (`png_heights`), only the
        // tile's: a range's whole copy was the range's size a tile (#1889)
        let (heightmap, splat, range) = crate::tile::cut(maps, &height, tiles, tile)
            .map_err(|e| format!("tile [{}, {}]: {e}", tile[0], tile[1]))?;
        let offset = tile_place(&mut config, tiles, tile);
        return Ok(MadeTerrain {
            config,
            heightmap,
            splat: SplatMap::Cut(Arc::new(splat)),
            recipe,
            tile: Some(crate::tile::MadeTile { range, offset }),
            rocks,
        });
    }

    let heightmap = if !config.heightmap_path.is_empty() {
        let path = project.file_or_beside("terrain heightmap", &config.heightmap_path, scene_dir);
        Heightmap::from_png(&path)?
    } else if let Some(recipe) = &recipe {
        let maps = &recipe.maps;
        Heightmap::from_raw(maps.png_heights(), maps.resolution, maps.resolution)
    } else {
        return Err("missing heightmap path (name a `spec` or a `heightmap`)".into());
    };
    // Its rock set in (#1988): placed over the heights it was drawn with,
    // then the ground lowered under it and banked against it
    let mut heightmap = heightmap;
    let rocks = recipe.as_ref().and_then(|made| {
        let grid = rock_grid(&config, heightmap.width);
        let heights = heightmap.heights();
        let rocks = rocks_of(made, &grid, &|i| heights[i])?;
        let carved = (0..heights.len())
            .map(|i| grid.carve(&rocks, i, heights[i]))
            .collect();
        heightmap = Heightmap::from_raw(carved, heightmap.width, heightmap.depth);
        Some(rocks)
    });
    let splat = if !config.splat_map_path.is_empty() {
        SplatMap::File(config.splat_map_path.clone())
    } else if let Some(recipe) = &recipe {
        SplatMap::Baked(recipe.maps.clone())
    } else {
        SplatMap::None
    };
    Ok(MadeTerrain {
        config,
        heightmap,
        splat,
        recipe,
        tile: None,
        rocks,
    })
}

/// The grid a terrain's rock is set into: its samples over its size (a
/// range's, for a tile) at the height scale it is drawn with.
fn rock_grid(config: &TerrainConfig, samples: u32) -> crate::rock::Grid {
    crate::rock::Grid {
        samples,
        width: config.width,
        depth: config.depth,
        scale: config.height_scale,
    }
}

/// A recipe's rock over `grid`, its heights `height(i)` before the rock:
/// `None` with no rule. A rule with an issue places nothing and is in
/// [`crate::rock::Rocks::issues`] for the spawn to say.
fn rocks_of(
    recipe: &Recipe,
    grid: &crate::rock::Grid,
    height: &dyn Fn(usize) -> f32,
) -> Option<Arc<crate::rock::Rocks>> {
    let spec = &recipe.source.spec;
    if spec.rock.is_empty() {
        return None;
    }
    flint_core::scope!("terrain::rock");
    Some(Arc::new(grid.place(&spec.rock, recipe.seed, height)))
}

/// A range's rock, for one of its tiles: [`rocks_of`] over the whole
/// range's bake (each tile carves its own samples from it, and
/// `Rocks::carve` is a pure function of a point, so two tiles agree on
/// their shared edge). A streamed tile's worker reads it off the frame
/// (#2279), and it is placed once a bake ([`placed_once`]): every tile of
/// the range after the first takes the same pieces.
fn range_rocks(recipe: &Recipe, grid: &crate::rock::Grid) -> Option<Arc<crate::rock::Rocks>> {
    if recipe.source.spec.rock.is_empty() {
        return None;
    }
    let maps = &recipe.maps;
    Some(placed_once(recipe, grid, &|| {
        rocks_of(recipe, grid, &|i| png_height(maps.heights[i])).unwrap_or_default()
    }))
}

/// What a few bakes made last, beside the bake they were made from: a
/// range's rock (#2279), its trees (#2143). Each is a bake's maps (held
/// weakly, so a bake the cache let go is never mistaken for a new one at
/// the same address and frees what was made from it), the key of what
/// else the making read, and what it made, shared.
pub(crate) struct KeptByBake<K, V> {
    kept: std::sync::Mutex<Vec<Kept<K, V>>>,
    room: usize,
}

/// One thing kept: its bake's maps, held weakly, its key and it.
type Kept<K, V> = (std::sync::Weak<TerrainMaps>, K, Arc<V>);

impl<K: PartialEq, V> KeptByBake<K, V> {
    /// Room for the last `room`: a scene's few recipes.
    pub(crate) const fn new(room: usize) -> Self {
        Self {
            kept: std::sync::Mutex::new(Vec::new()),
            room,
        }
    }

    /// What `make` made from `maps` with `key`, unless the same bake (the
    /// same maps, by `Arc`) and key made it already: then that one. It is
    /// made outside the lock, so two threads asking at once may both make
    /// it; the first kept is the one both are handed.
    pub(crate) fn get_or(
        &self,
        maps: &Arc<TerrainMaps>,
        key: K,
        make: impl FnOnce() -> Arc<V>,
    ) -> Arc<V> {
        let find = |kept: &[Kept<K, V>]| {
            kept.iter()
                .find(|(m, k, _)| *k == key && m.upgrade().is_some_and(|m| Arc::ptr_eq(&m, maps)))
                .map(|(.., v)| v.clone())
        };
        if let Some(found) = self.kept.lock().ok().and_then(|kept| find(&kept)) {
            return found;
        }
        let made = make();
        let Ok(mut kept) = self.kept.lock() else {
            return made;
        };
        if let Some(found) = find(&kept) {
            return found;
        }
        kept.retain(|(m, ..)| m.strong_count() > 0);
        kept.push((Arc::downgrade(maps), key, made.clone()));
        if kept.len() > self.room {
            kept.remove(0);
        }
        made
    }

    /// Keep nothing: what is asked next is made again.
    pub(crate) fn forget(&self) {
        if let Ok(mut kept) = self.kept.lock() {
            kept.clear();
        }
    }
}

/// How many bakes' rock is kept: a scene's few recipes.
const PLACED_ROCK_KEPT: usize = 4;

/// `place()` for `recipe`'s range over `grid` unless the same bake (the
/// same maps, by `Arc`), rules, seed and grid placed it already: then
/// that one. A range's placement reads only those (its heights are the
/// bake's), so it is the same pieces to the bit.
fn placed_once(
    recipe: &Recipe,
    grid: &crate::rock::Grid,
    place: &dyn Fn() -> Arc<crate::rock::Rocks>,
) -> Arc<crate::rock::Rocks> {
    type Key = (Vec<crate::rock::RockRule>, u64, [u32; 4]);
    static PLACED: KeptByBake<Key, crate::rock::Rocks> = KeptByBake::new(PLACED_ROCK_KEPT);
    let key = [
        grid.samples,
        grid.width.to_bits(),
        grid.depth.to_bits(),
        grid.scale.to_bits(),
    ];
    let key = (recipe.source.spec.rock.clone(), recipe.seed, key);
    PLACED.get_or(&recipe.maps, key, place)
}

/// A tile's size and place in its range of `tiles` x `tiles` (#1888):
/// `config`'s width and depth become the tile's, and the offset from the
/// range's corner to the tile's is returned.
fn tile_place(config: &mut TerrainConfig, tiles: u32, tile: [u32; 2]) -> [f32; 2] {
    config.width /= tiles as f32;
    config.depth /= tiles as f32;
    [tile[0] as f32 * config.width, tile[1] as f32 * config.depth]
}

/// Where a terrain lies in plan, from its component and its recipe's
/// settings, with nothing baked (#1889): what streaming measures the
/// camera's distance to before deciding to bake it. `position` is its
/// entity's transform's. Reads the recipe's file (a parse, no bake); `Err`
/// as [`made_from`] would say it, for a tile its range can't hold.
pub fn footprint(
    view: &flint_ecs::ComponentView<'_>,
    project: &Project,
    scene_dir: &Path,
    position: [f32; 3],
) -> Result<crate::stream::Footprint, String> {
    let source = spec_path(view, project, scene_dir)
        .map(|path| SpecSource::read(&path?))
        .transpose()?;
    let base = match &source {
        Some(source) => TerrainConfig::from_spec(source, scene_dir),
        None => TerrainConfig::default(),
    };
    let mut config = TerrainConfig::over(view, base);
    let mut offset = [0.0; 2];
    if let Some(tile) = crate::tile::tile_key(view) {
        let tile = tile?;
        let Some(source) = &source else {
            return Err(
                "names a `tile` but no `spec`: a tile is cut from its recipe's range".into(),
            );
        };
        let tiles = source.spec.geometry.tiles();
        crate::tile::tile_samples(source.spec.geometry.resolution, tiles)?;
        if tile[0] >= tiles || tile[1] >= tiles {
            return Err(format!(
                "tile [{}, {}] is outside its range of {tiles} x {tiles}",
                tile[0], tile[1]
            ));
        }
        offset = tile_place(&mut config, tiles, tile);
    }
    let (x, z) = (position[0] + offset[0], position[2] + offset[1]);
    Ok(crate::stream::Footprint {
        min: [x, z],
        max: [x + config.width, z + config.depth],
    })
}

/// One height as a heightmap PNG holds it: quantized to 16 bits as
/// [`height_samples`] does and read back, what [`TerrainMaps::png_heights`]
/// makes of each (`png_height_is_png_heights` holds the two together).
pub fn png_height(h: f32) -> f32 {
    ((h.clamp(0.0, 1.0) * 65535.0) as u16) as f32 / 65535.0
}

impl TerrainMaps {
    /// The heights as a heightmap PNG holds them: each quantized to 16 bits
    /// and read back as `HeightmapFiles::from_png` reads it, so a terrain
    /// from its recipe is the mesh of one from its baked PNG, bit for bit.
    pub fn png_heights(&self) -> Vec<f32> {
        height_samples(&self.heights)
            .into_iter()
            .map(|s| s as f32 / 65535.0)
            .collect()
    }
}

/// `path` as a name the project's search takes from `scene_dir`: `./` and
/// the way from the scene's folder, so a spec's `[textures]` path (from the
/// spec's folder) is found as the editor finds it. Both paths are spelled
/// from one place (the resolver keeps the scene directory's spelling), so
/// the way is worked out from their parts alone.
pub fn from_scene_dir(path: &Path, scene_dir: &Path) -> String {
    use std::path::Component;
    let parts = |p: &Path| -> Vec<String> {
        p.components()
            .filter(|c| !matches!(c, Component::CurDir))
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect()
    };
    let (to, from) = (parts(path), parts(scene_dir));
    if path.is_absolute() != scene_dir.is_absolute() {
        return flint_core::project::shown(path);
    }
    let shared = to.iter().zip(&from).take_while(|(a, b)| a == b).count();
    let mut way: Vec<String> = vec![".".into()];
    way.extend(std::iter::repeat_n("..".to_string(), from.len() - shared));
    way.extend(to[shared..].iter().cloned());
    way.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(text: &str) -> TerrainSpec {
        toml::from_str(text).unwrap()
    }

    const SMALL: &str = r#"
[meta]
name = "small"

[seed]
value = 9

[geometry]
resolution = 17

[[height_layers]]
op = "noise"
octaves = 2

[[splat_rules]]
layer = 1
height_min = 0.5
"#;

    /// What is kept a bake (#2143) is made once a bake and key; another
    /// key, another bake (even one equal to it) or a full store makes it
    /// again, and a bake let go frees what was made from it.
    #[test]
    fn what_is_kept_a_bake_is_made_once_a_bake_and_key() {
        let kept: KeptByBake<u32, String> = KeptByBake::new(2);
        let made = std::cell::Cell::new(0);
        let make = |s: &str| {
            made.set(made.get() + 1);
            Arc::new(s.to_string())
        };
        let a = Arc::new(crate::bake(&spec(SMALL), 9));
        let first = kept.get_or(&a, 1, || make("a1"));
        assert!(Arc::ptr_eq(&first, &kept.get_or(&a, 1, || make("again"))));
        assert_eq!(made.get(), 1);
        // Another key; another bake with the same maps
        assert_eq!(*kept.get_or(&a, 2, || make("a2")), "a2");
        let b = Arc::new((*a).clone());
        assert_eq!(*kept.get_or(&b, 1, || make("b1")), "b1");
        assert_eq!(made.get(), 3);
        // Room for two: (a, 1) went first
        assert_eq!(*kept.get_or(&a, 1, || make("a1 again")), "a1 again");
        // A bake let go: what was made from it is freed at the next keep
        let held = kept.get_or(&b, 1, || make("b1 again"));
        assert_eq!(*held, "b1");
        let weak = Arc::downgrade(&held);
        drop((held, b));
        kept.get_or(&a, 3, || make("a3"));
        assert!(weak.upgrade().is_none(), "kept past its bake");
        kept.forget();
        assert_eq!(*kept.get_or(&a, 3, || make("a3 again")), "a3 again");
        drop(first);
    }

    /// A range's rock is placed once a bake (#2279): every tile of it that
    /// comes in after the first takes the same pieces, and another bake
    /// (or other rules) places its own.
    #[test]
    fn a_ranges_rock_is_placed_once_a_bake() {
        let text = format!(
            "{SMALL}[[rock]]\nname = \"wall\"\npoints = [[0.2, 0.5], [0.8, 0.5]]\nheight = 4.0\n"
        );
        let spec = spec(&text);
        let recipe = |maps: Arc<TerrainMaps>, spec: TerrainSpec| Recipe {
            source: SpecSource {
                path: PathBuf::from("small.terrain.toml"),
                spec,
                issues: Vec::new(),
            },
            maps,
            baked: Baked::Now,
            seed: 9,
            ms: 0.0,
        };
        let maps = Arc::new(crate::bake(&spec, 9));
        let first = recipe(maps.clone(), spec.clone());
        let grid = crate::rock::Grid {
            samples: maps.resolution,
            width: 64.0,
            depth: 64.0,
            scale: 20.0,
        };
        let a = range_rocks(&first, &grid).expect("a rule");
        assert!(!a.is_empty());
        let again = range_rocks(&recipe(maps.clone(), spec.clone()), &grid).unwrap();
        assert!(Arc::ptr_eq(&a, &again), "placed twice for one bake");
        // Another bake of the same recipe is placed anew (the same pieces)
        let other = recipe(Arc::new(crate::bake(&spec, 9)), spec.clone());
        let b = range_rocks(&other, &grid).unwrap();
        assert!(!Arc::ptr_eq(&a, &b));
        assert_eq!(a.pieces.len(), b.pieces.len());
        // Other rules, other rock
        let mut taller = spec.clone();
        taller.rock[0].height = 6.0;
        let c = range_rocks(&recipe(maps, taller), &grid).unwrap();
        assert!(!Arc::ptr_eq(&a, &c));
    }

    #[test]
    fn a_cached_bake_reads_back_as_the_bake() {
        let maps = crate::bake(&spec(SMALL), 9);
        assert_eq!(decode_maps(&encode_maps(&maps)), Some(maps.clone()));
        let mut bytes = encode_maps(&maps);
        bytes.pop();
        assert_eq!(decode_maps(&bytes), None);
        // A byte past the splat is not a bake either
        let mut longer = encode_maps(&maps);
        longer.push(0);
        assert_eq!(decode_maps(&longer), None);
        // Written a piece at a time, the same bytes
        let mut written = Vec::new();
        write_maps(&mut written, &maps).unwrap();
        assert_eq!(written, encode_maps(&maps));
    }

    /// #2144: the disk tier trims by bytes as well as by count, the oldest
    /// first, and the bake just written is kept even alone over the bytes.
    #[test]
    fn the_disk_tier_keeps_the_newest_bakes_within_its_bytes() {
        let dir = std::env::temp_dir().join(format!("flint-terrain-trim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let maps = crate::bake(&spec(SMALL), 9);
        let size = encode_maps(&maps).len() as u64;
        let key = |i: usize| ContentHash::from_str(&format!("bake {i}"));
        let on_disk = |i: usize| std::fs::metadata(cache_file(&dir, &key(i))).is_ok();
        // Room for two and a half bakes, and a count that never binds
        let limits = DiskLimits {
            bakes: 16,
            bytes: size * 5 / 2,
        };
        let long_ago = web_time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for i in 0..5 {
            write_cached_within(&dir, &key(i), &maps, limits);
            // Each older than the next, whatever the clock's grain
            let file = std::fs::File::options()
                .append(true)
                .open(cache_file(&dir, &key(i)))
                .unwrap();
            file.set_modified(long_ago + std::time::Duration::from_secs(i as u64))
                .unwrap();
        }
        let kept: Vec<usize> = (0..5).filter(|&i| on_disk(i)).collect();
        assert_eq!(kept, [3, 4], "the newest two kept, the oldest gone");
        // A read makes a bake the newest: the next write trims the other
        forget_bakes();
        assert!(read_cached(&dir, &key(3)).is_some());
        write_cached_within(&dir, &key(5), &maps, limits);
        let kept: Vec<usize> = (0..6).filter(|&i| on_disk(i)).collect();
        assert_eq!(kept, [3, 5]);
        // A bake over the bytes on its own is written, and kept alone
        let tight = DiskLimits {
            bakes: 16,
            bytes: size / 2,
        };
        write_cached_within(&dir, &key(6), &maps, tight);
        let kept: Vec<usize> = (0..7).filter(|&i| on_disk(i)).collect();
        assert_eq!(kept, [6]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_disk_tier_still_keeps_no_more_than_its_count() {
        let at = |s: u64| web_time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(s);
        let bake = |name: &str, used: u64, bytes: u64| CachedBake {
            used: at(used),
            bytes,
            path: PathBuf::from(name),
        };
        let bakes = vec![
            bake("a", 1, 10),
            bake("b", 2, 10),
            bake("c", 3, 10),
            // Just written, its clock behind the others': still the newest
            bake("new", 0, 10),
        ];
        let limits = DiskLimits {
            bakes: 3,
            bytes: u64::MAX,
        };
        assert_eq!(
            past_limits(bakes.clone(), Path::new("new"), limits),
            [PathBuf::from("a")]
        );
        // Bytes bind first: a big old bake goes and so does all past it
        let mut big = bakes;
        big[1].bytes = 1000;
        let limits = DiskLimits {
            bakes: 16,
            bytes: 100,
        };
        assert_eq!(
            past_limits(big, Path::new("new"), limits),
            [PathBuf::from("b"), PathBuf::from("a")]
        );
        // The tier's own limits keep 14 of the Range's bakes (3073²), 7 at
        // 4097² and 3 at 6145² (#1925's sizes), of 20 each
        for (resolution, kept) in [(3073u64, 14), (4097, 7), (6145, 3)] {
            let bytes = HEADER as u64 + resolution * resolution * 8;
            let bakes: Vec<CachedBake> = (0..20).map(|i| bake(&format!("{i}"), i, bytes)).collect();
            let gone = past_limits(bakes, Path::new("19"), DISK);
            assert_eq!(20 - gone.len(), kept, "at {resolution}²");
        }
    }

    #[test]
    fn the_key_is_what_the_bake_reads() {
        let base = spec(SMALL);
        let key = BakeKey::of(&base, 9).hash();
        // Textures, grass, name and comments: the same bake
        let mut dressed = spec(&format!(
            "# a comment\n{SMALL}\n[textures]\ntexture_tile = 3.0\n[grass]\nenabled = true\n"
        ));
        dressed.meta.name = "renamed".into();
        assert_eq!(BakeKey::of(&dressed, 9).hash(), key);
        // A seed, a layer, a rule: another
        assert_ne!(BakeKey::of(&base, 10).hash(), key);
        let mut layered = base.clone();
        layered.height_layers.clear();
        assert_ne!(BakeKey::of(&layered, 9).hash(), key);
        let mut ruled = base.clone();
        ruled.splat_rules[0].height_min = 0.4;
        assert_ne!(BakeKey::of(&ruled, 9).hash(), key);
        // What no rule covers is painted (#1696): the bake reads it too
        let unpainted = spec(&format!("{SMALL}\n[splat]\nfallback = \"none\"\n"));
        assert_ne!(BakeKey::of(&unpainted, 9).hash(), key);
    }

    #[test]
    fn a_bake_is_kept_in_memory_and_on_the_disk() {
        let dir = std::env::temp_dir().join(format!("flint-terrain-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = spec(SMALL);
        // A seed no other test bakes, so the memory is this test's
        s.seed.value = 0x1697;
        let (made, how) = baked(&s, s.seed.value, Some(&dir));
        assert_eq!(how, Baked::Now);
        let (again, how) = baked(&s, s.seed.value, Some(&dir));
        assert_eq!((how, &again), (Baked::Memory, &made));
        forget_bakes();
        let (read, how) = baked(&s, s.seed.value, Some(&dir));
        assert_eq!((how, &*read), (Baked::Disk, &*made));
        assert_eq!(*made, crate::bake(&s, s.seed.value));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn png_height_is_png_heights() {
        let maps = crate::bake(&spec(SMALL), 9);
        let one: Vec<f32> = maps.heights.iter().map(|&h| png_height(h)).collect();
        assert_eq!(one, maps.png_heights());
        for h in [-0.5, 0.0, 0.3, 1.0, 2.0, f32::NAN] {
            assert_eq!(png_height(h).to_bits(), {
                let m = TerrainMaps {
                    heights: vec![h],
                    ..maps.clone()
                };
                m.png_heights()[0].to_bits()
            });
        }
    }

    #[test]
    fn png_heights_are_the_pngs_heights() {
        use crate::HeightmapFiles;
        let maps = crate::bake(&spec(SMALL), 9);
        let png = maps.heightmap_png().unwrap();
        let path =
            std::env::temp_dir().join(format!("flint-png-heights-{}.png", std::process::id()));
        std::fs::write(&path, png).unwrap();
        let read = crate::Heightmap::from_png(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(read.heights(), maps.png_heights().as_slice());
    }

    #[test]
    fn a_path_from_the_scene_dir() {
        let way = |p: &str, d: &str| from_scene_dir(Path::new(p), Path::new(d));
        assert_eq!(
            way("demos/relief/land/grass.png", "demos/relief"),
            "./land/grass.png"
        );
        assert_eq!(way("land/grass.png", "."), "./land/grass.png");
        assert_eq!(
            way("demos/land/grass.png", "demos/relief"),
            "./../land/grass.png"
        );
        assert_eq!(way("./levels/x.png", "./levels"), "./x.png");
    }
}
