//! What a range's whole bake costs (#1925): the time and the heap a range
//! recipe takes to bake, to write to and read from the disk cache, and a
//! tile's load cut from it, measured as the load makes them.
//!
//! ```bash
//! cargo run -p flint-terrain --release --example range_cost -- \
//!     packages/terrain/examples/range/range.terrain.toml [--resolution 6145] [--tile 1,0]
//! cargo run -p flint-terrain --release --example range_cost -- --hash <recipe>...
//! ```
//!
//! `--resolution` bakes the recipe at another size (6145 is the Range at
//! 1 m texels); the bench writes that recipe beside the original, as a
//! hidden file it removes, so its textures' paths still read. The heap is
//! counted by this binary's allocator: the peak over a step, less what was
//! held before it.
//!
//! `--hash` bakes each recipe named and prints an FNV-1a hash of its
//! heights' and its splat's bytes and each half's time, so two builds of the
//! bake can be held to the same bytes (#2142).
#![allow(clippy::disallowed_methods)] // a bench on the disk, not a runtime read

use flint_terrain::source::{baked, forget_bakes, write_maps, BakeKey, CACHE_EXTENSION};
use flint_terrain::stream::{TileOrder, TileWork};
use flint_terrain::{generate_heightmap, generate_splat_map, SpecSource};
use std::alloc::{GlobalAlloc, Layout, System};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            let now = HELD.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) };
        HELD.fetch_sub(layout.size(), Ordering::Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, layout, size) };
        if !q.is_null() {
            if size >= layout.size() {
                let now =
                    HELD.fetch_add(size - layout.size(), Ordering::Relaxed) + size - layout.size();
                PEAK.fetch_max(now, Ordering::Relaxed);
            } else {
                HELD.fetch_sub(layout.size() - size, Ordering::Relaxed);
            }
        }
        q
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

const MB: f64 = 1024.0 * 1024.0;

/// Run `f`, and say how long it took and the most heap it held over what
/// was held before it.
fn measure<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let before = HELD.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let start = Instant::now();
    let out = f();
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    let peak = PEAK.load(Ordering::Relaxed) - before;
    let kept = HELD.load(Ordering::Relaxed) as f64 - before as f64;
    println!(
        "{what:<34} {ms:>9.0} ms   peak +{:>7.1} MB   kept {:>+8.1} MB",
        peak as f64 / MB,
        kept / MB
    );
    out
}

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mut recipe: Option<PathBuf> = None;
    let mut resolution: Option<u32> = None;
    let mut tiles: Vec<[u32; 2]> = Vec::new();
    let mut layers = false;
    let mut cut: Option<u32> = None;
    let mut hash = false;
    let mut recipes: Vec<PathBuf> = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--resolution" => {
                resolution = Some(
                    args.next()
                        .and_then(|v| v.parse().ok())
                        .ok_or("--resolution N")?,
                )
            }
            "--tile" => {
                let v = args.next().ok_or("--tile C,R")?;
                let (c, r) = v.split_once(',').ok_or("--tile C,R")?;
                tiles.push([
                    c.parse().map_err(|_| "--tile C,R")?,
                    r.parse().map_err(|_| "--tile C,R")?,
                ]);
            }
            "--layers" => layers = true,
            "--hash" => hash = true,
            "--tiles" => {
                cut = Some(
                    args.next()
                        .and_then(|v| v.parse().ok())
                        .ok_or("--tiles N")?,
                )
            }
            _ => {
                recipes.push(PathBuf::from(&a));
                recipe = Some(PathBuf::from(a))
            }
        }
    }
    if hash {
        return recipes.iter().try_for_each(|r| hashes(r));
    }
    let original =
        recipe.ok_or("usage: range_cost <recipe.terrain.toml> [--resolution N] [--tile C,R]")?;
    if tiles.is_empty() {
        tiles.push([1, 0]);
    }

    // The recipe at the asked size, written beside the original
    let written = (resolution.is_some() || cut.is_some())
        .then(|| at_resolution(&original, resolution, cut))
        .transpose()?;
    let path = written.clone().unwrap_or(original.clone());
    let result = if layers {
        each_layer(&path)
    } else {
        run(&path, &tiles)
    };
    if let Some(w) = written {
        let _ = std::fs::remove_file(w);
    }
    result
}

fn run(path: &Path, tiles: &[[u32; 2]]) -> Result<(), String> {
    let source = SpecSource::read(path)?;
    let spec = &source.spec;
    let seed = source.seed(None);
    let res = spec.geometry.resolution;
    let n = spec.geometry.tiles();
    println!(
        "{}: {res} x {res} samples over {} m ({:.2} m texels), {n} x {n} tiles, seed {seed}",
        path.display(),
        spec.geometry.width,
        spec.geometry.width / (res - 1) as f32
    );
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    // Its per-texel passes run on all but one since #2142; hydraulic
    // erosion on one
    println!("{threads} hardware threads\n");

    // Cold: the bake's two halves, as `bake` runs them
    let cache = std::env::temp_dir().join(format!("flint-range-cost-{}", std::process::id()));
    std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    let heights = measure("bake: heights", || generate_heightmap(spec, seed));
    let splat = measure("bake: splat", || {
        generate_splat_map(&heights, res, res, spec, seed)
    });
    drop((heights, splat));
    // The whole bake through the cache, cold, as a load makes it
    forget_bakes();
    let cold = measure("bake whole, cold (heights+splat)", || {
        baked(spec, seed, Some(&cache))
    });
    assert_eq!(cold.1, flint_terrain::Baked::Now);
    let maps = cold.0;
    let file = cache.join(format!(
        "{}.{CACHE_EXTENSION}",
        BakeKey::of(spec, seed).hash().to_hex()
    ));
    let bytes = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
    println!(
        "  maps held: heights {:.1} MB, splat {:.1} MB; disk file {:.1} MB",
        (maps.heights.len() * 4) as f64 / MB,
        maps.splat.len() as f64 / MB,
        bytes as f64 / MB
    );
    let again = cache.join("again.bin");
    measure("  encode and write for the disk tier", || {
        // As the disk tier writes it: a piece at a time (#2144)
        use std::io::Write;
        let mut out = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&again)?);
        write_maps(&mut out, &maps)?;
        out.flush()
    })
    .map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&again);
    drop(maps);

    // From the disk cache, in a process that never baked it
    forget_bakes();
    let disk = measure("bake from the disk cache", || {
        baked(spec, seed, Some(&cache))
    });
    assert_eq!(disk.1, flint_terrain::Baked::Disk);
    // Keep the range in memory, as a running player does
    let _range = disk.0;

    // A tile's whole load, as the streamer's worker runs it (the bake from
    // memory, its cut, its chunks, their levels, its ground, its scatter)
    // SAFETY: one thread runs here; the tiles read the cache folder from it
    unsafe { std::env::set_var("FLINT_PROCGEN_CACHE", &cache) };
    let project = flint_core::project::Project::discover(path).map_err(|e| e.to_string())?;
    let scene_dir = path.parent().unwrap_or(Path::new("")).to_path_buf();
    let name = path.file_name().unwrap().to_string_lossy().to_string();
    for (i, tile) in tiles.iter().enumerate() {
        let component: toml::Value = toml::from_str(&format!(
            "spec = {name:?}\ntile = [{}, {}]\nload_radius = 600.0\nlod_distance = 160.0",
            tile[0], tile[1]
        ))
        .map_err(|e| e.to_string())?;
        let order = TileOrder {
            entity: flint_core::EntityId::from_raw(1 + i as u64),
            name: format!("range_{}_{}", tile[0], tile[1]),
            component,
            position: [0.0; 3],
            project: project.clone(),
            scene_dir: scene_dir.clone(),
        };
        let bake = measure(
            &format!("tile [{}, {}] load (worker)", tile[0], tile[1]),
            || TileWork::run(order),
        )?;
        let trees = bake.scatter.as_ref().map_or(0, |(s, _)| s.placements.len());
        println!(
            "  {} chunks, {} trees of its own, its heights {:.1} MB",
            bake.terrain.chunks.len(),
            trees,
            (bake.terrain.heightmap.width * bake.terrain.heightmap.depth * 4) as f64 / MB
        );
        // Its scatter alone: the whole range placed, its share kept. A
        // range is placed once a bake (#2143), so only the first tile's
        // load above placed it; placed again here with nothing kept, as
        // every tile's load did before
        let made = &bake.made;
        flint_terrain::scatter::forget_range_placements();
        let all = measure("  its scatter: the range placed afresh", || {
            flint_terrain::scatter::range_placed(made)
        });
        if let Some(all) = all {
            println!("  the range places {} trees", all.placements.len());
        }
        drop(bake);
    }
    let _ = std::fs::remove_dir_all(&cache);
    Ok(())
}

/// FNV-1a over `bytes`.
fn fnv(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The recipe's bake as `bake` runs it: its heights' and splat's bytes
/// hashed, the texels no splat rule covered, and how long each half took.
fn hashes(path: &Path) -> Result<(), String> {
    let source = SpecSource::read(path)?;
    let spec = &source.spec;
    let seed = source.seed(None);
    let res = spec.geometry.resolution;
    let start = Instant::now();
    let heights = generate_heightmap(spec, seed);
    let mid = Instant::now();
    let splat = generate_splat_map(&heights, res, res, spec, seed);
    let end = Instant::now();
    println!(
        "{:016x} {:016x} {:>8} {:>7.0} ms {:>6.0} ms  {}",
        fnv(heights.iter().flat_map(|h| h.to_le_bytes())),
        fnv(splat.rgba.iter().copied()),
        splat.uncovered,
        (mid - start).as_secs_f64() * 1000.0,
        (end - mid).as_secs_f64() * 1000.0,
        path.display()
    );
    Ok(())
}

/// How long each height layer takes: the recipe baked with its first `k`
/// layers, less the bake with `k - 1`.
fn each_layer(path: &Path) -> Result<(), String> {
    let source = SpecSource::read(path)?;
    let seed = source.seed(None);
    let mut spec = source.spec.clone();
    let all = std::mem::take(&mut spec.height_layers);
    let mut last = 0.0;
    for (i, layer) in all.iter().enumerate() {
        spec.height_layers = all[..=i].to_vec();
        let start = Instant::now();
        drop(generate_heightmap(&spec, seed));
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        let kind = toml::to_string(layer).unwrap_or_default();
        let kind = kind
            .lines()
            .find(|l| l.starts_with("op") || l.starts_with("kind"));
        println!(
            "layer {i:>2} {:<22} {:>7.0} ms",
            kind.unwrap_or("?"),
            ms - last
        );
        last = ms;
    }
    Ok(())
}

/// `original` with its `[geometry] resolution` and `tiles` set to those
/// given, written beside it as a hidden file.
fn at_resolution(original: &Path, res: Option<u32>, tiles: Option<u32>) -> Result<PathBuf, String> {
    let text = std::fs::read_to_string(original).map_err(|e| e.to_string())?;
    let set = |key: &str, value: Option<u32>, lines: Vec<String>| -> Result<Vec<String>, String> {
        let Some(value) = value else {
            return Ok(lines);
        };
        let at = lines
            .iter()
            .position(|l| l.trim_start().starts_with(&format!("{key} ")))
            .ok_or(format!("the recipe writes no {key}"))?;
        let mut lines = lines;
        lines[at] = format!("{key} = {value}");
        Ok(lines)
    };
    let lines = text.lines().map(str::to_string).collect();
    let lines = set("resolution", res, lines)?;
    let lines = set("tiles", tiles, lines)?;
    let stem = original.file_name().unwrap().to_string_lossy();
    let path = original.with_file_name(format!(
        ".{}-{}-{stem}",
        res.map_or("r".into(), |r| r.to_string()),
        tiles.map_or("t".into(), |t| t.to_string())
    ));
    std::fs::write(&path, lines.join("\n")).map_err(|e| e.to_string())?;
    Ok(path)
}
