//! The Vulkan driver's built pipelines, kept on disk (#1358, spike #963).
//!
//! `FLINT_DRIVER_CACHE=<folder>` turns it on. The device asks for
//! `Features::PIPELINE_CACHE` (Vulkan only in wgpu-hal 30), [`open`] makes a
//! `wgpu::PipelineCache` from the folder's file for this adapter
//! (`wgpu::util::pipeline_cache_key`: vendor and device; the driver checks
//! its own header and starts empty on a stale one, `fallback: true`), and
//! every pipeline made through [`CountedDevice`](crate::gpu_counts::CountedDevice)
//! names it unless its descriptor names one already. [`save_when_quiet`]
//! writes `get_data()` back once the builds have stopped for a while, on a
//! thread of its own (temporary file and rename, as wgpu's docs ask), and
//! [`save`] writes it now.
//!
//! Unset, nothing is asked for and every descriptor reaches wgpu as it was
//! written: the desktop and the web never see it. Android sets the folder
//! to the app's files (`flint-android`), so a phone's second launch builds
//! from what its first one built; `FLINT_DRIVER_CACHE=0` there is the A/B.
//! On the desktop the spike measured it buying nothing: NVIDIA keeps its own
//! cache of Vulkan pipelines across launches, and a better one (49 ms of
//! builds for `ascii_lantern` against wgpu's 147).
//!
//! A cache belongs to one device: it is kept by the device's identity, and
//! a device that never asked for the feature gets none.

#![allow(clippy::disallowed_methods)] // its own file beside the app, not a game's asset: std::fs

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use web_time::Instant;

/// How long the builds must have stopped before [`save_when_quiet`] writes.
pub const QUIET: Duration = Duration::from_secs(3);

struct Kept {
    device: wgpu::Device,
    cache: wgpu::PipelineCache,
    file: PathBuf,
    /// Pipelines built with the cache since it was last written.
    unsaved: u64,
    last_build: Instant,
}

static KEPT: Mutex<Vec<Kept>> = Mutex::new(Vec::new());
/// Whether any device has a cache: the one load a pipeline build pays when
/// none does.
static ANY: AtomicBool = AtomicBool::new(false);

/// The folder `FLINT_DRIVER_CACHE` names, if it names one.
pub fn configured_dir() -> Option<PathBuf> {
    use flint_core::env::{Value, DRIVER_CACHE};
    match DRIVER_CACHE.get() {
        Some(Value::Path(p)) => Some(p),
        _ => None,
    }
}

/// The features a device should ask for so [`open`] can make its cache:
/// `PIPELINE_CACHE` when the folder is set and the adapter has it.
pub fn features(adapter: &wgpu::Adapter) -> wgpu::Features {
    if configured_dir().is_some() {
        adapter.features() & wgpu::Features::PIPELINE_CACHE
    } else {
        wgpu::Features::empty()
    }
}

/// What [`open`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    /// No folder set: nothing made.
    Off,
    /// The folder is set but this device can't keep a cache (its backend
    /// isn't Vulkan, or it was made without the feature).
    Unsupported(wgpu::Backend),
    /// A cache from `file`, which held `bytes` (0: a first launch).
    Cache { file: PathBuf, bytes: usize },
}

impl Opened {
    /// The line a host logs at start.
    pub fn line(&self) -> String {
        match self {
            Opened::Off => "driver pipeline cache off".into(),
            Opened::Unsupported(b) => {
                format!("driver pipeline cache: {b:?} keeps none (Vulkan only)")
            }
            Opened::Cache { file, bytes: 0 } => {
                format!("driver pipeline cache: {} (empty)", file.display())
            }
            Opened::Cache { file, bytes } => {
                format!("driver pipeline cache: {} ({bytes} bytes)", file.display())
            }
        }
    }
}

/// The file this adapter's cache lives in under `dir`, or `None` for a
/// backend that keeps none.
pub fn file_for(dir: &Path, info: &wgpu::AdapterInfo) -> Option<PathBuf> {
    wgpu::util::pipeline_cache_key(info).map(|key| dir.join(key))
}

/// Make `device`'s cache from the folder's file, once a device. Call it
/// right after `request_device`, before the renderer builds anything.
pub fn open(device: &wgpu::Device, info: &wgpu::AdapterInfo) -> Opened {
    let Some(dir) = configured_dir() else {
        return Opened::Off;
    };
    if !device.features().contains(wgpu::Features::PIPELINE_CACHE) {
        return Opened::Unsupported(info.backend);
    }
    let Some(file) = file_for(&dir, info) else {
        return Opened::Unsupported(info.backend);
    };
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = kept.iter().find(|k| k.device == *device) {
        return Opened::Cache {
            file: k.file.clone(),
            bytes: 0,
        };
    }
    let data = std::fs::read(&file).ok();
    let bytes = data.as_ref().map_or(0, Vec::len);
    // SAFETY: the bytes are what `get_data` wrote for a device of this
    // adapter's key, or anything at all: `fallback: true` has the driver
    // check its own header and start empty on a cache it doesn't take,
    // which wgpu documents as the safe way to read one back.
    let cache = unsafe {
        device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
            label: Some("Flint driver pipeline cache"),
            data: data.as_deref(),
            fallback: true,
        })
    };
    kept.push(Kept {
        device: device.clone(),
        cache,
        file: file.clone(),
        unsaved: 0,
        last_build: Instant::now(),
    });
    ANY.store(true, Ordering::Release);
    Opened::Cache { file, bytes }
}

/// The cache a pipeline built on `device` names, counted as a build for
/// [`save_when_quiet`]. One relaxed load when no device has one.
pub(crate) fn for_build(device: &wgpu::Device) -> Option<wgpu::PipelineCache> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let k = kept.iter_mut().find(|k| k.device == *device)?;
    k.unsaved += 1;
    k.last_build = Instant::now();
    Some(k.cache.clone())
}

/// Whether `device` builds with a cache.
pub fn is_on(device: &wgpu::Device) -> bool {
    ANY.load(Ordering::Acquire)
        && KEPT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|k| k.device == *device)
}

/// Each cache with builds not yet written, as (file, data), marked written.
fn take_unsaved(only_quiet: bool) -> Vec<(PathBuf, Vec<u8>)> {
    if !ANY.load(Ordering::Acquire) {
        return Vec::new();
    }
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    kept.iter_mut()
        .filter(|k| k.unsaved > 0 && (!only_quiet || k.last_build.elapsed() >= QUIET))
        .filter_map(|k| {
            k.unsaved = 0;
            k.cache.get_data().map(|data| (k.file.clone(), data))
        })
        .collect()
}

fn write(file: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = file.with_extension("tmp");
    std::fs::write(&temp, data)?;
    std::fs::rename(&temp, file)
}

/// Write each cache whose builds stopped [`QUIET`] ago, on a thread of its
/// own; a host calls it once a frame (one relaxed load with no cache, one
/// uncontended lock with one). Returns how many it started writing.
pub fn save_when_quiet() -> usize {
    let unsaved = take_unsaved(true);
    let n = unsaved.len();
    if n > 0 {
        let spawned = std::thread::Builder::new()
            .name("driver-cache".into())
            .spawn(move || {
                for (file, data) in unsaved {
                    match write(&file, &data) {
                        Ok(()) => tracing::info!(
                            "driver pipeline cache: saved {} bytes to {}",
                            data.len(),
                            file.display()
                        ),
                        Err(e) => tracing::warn!("driver pipeline cache: {}: {e}", file.display()),
                    }
                }
            });
        if let Err(e) = spawned {
            tracing::warn!("driver pipeline cache: no thread to save on: {e}");
        }
    }
    n
}

/// Write every cache with unsaved builds now, on this thread: a host
/// exiting, or a tool that builds and leaves (`flint render`). Returns the
/// bytes written.
pub fn save() -> usize {
    let mut bytes = 0;
    for (file, data) in take_unsaved(false) {
        match write(&file, &data) {
            Ok(()) => bytes += data.len(),
            Err(e) => tracing::warn!("driver pipeline cache: {}: {e}", file.display()),
        }
    }
    bytes
}

/// Drop `device`'s cache (unsaved builds are lost): a host dropping the
/// device, so the cache doesn't keep it alive.
pub fn forget(device: &wgpu::Device) {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|k| k.device != *device);
    ANY.store(!kept.is_empty(), Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(backend: wgpu::Backend) -> wgpu::AdapterInfo {
        wgpu::AdapterInfo {
            name: "phone".into(),
            vendor: 0x13b5,
            device: 0xa8,
            device_type: wgpu::DeviceType::IntegratedGpu,
            backend,
            ..wgpu::AdapterInfo::new(wgpu::DeviceType::IntegratedGpu, backend)
        }
    }

    #[test]
    fn a_vulkan_adapter_keeps_its_file_by_vendor_and_device_and_others_none() {
        let dir = Path::new("cache");
        let vk = file_for(dir, &info(wgpu::Backend::Vulkan)).unwrap();
        assert_eq!(
            vk,
            dir.join(format!("wgpu_pipeline_cache_vulkan_{}_{}", 0x13b5, 0xa8))
        );
        for other in [
            wgpu::Backend::Dx12,
            wgpu::Backend::Metal,
            wgpu::Backend::Gl,
            wgpu::Backend::BrowserWebGpu,
        ] {
            assert_eq!(file_for(dir, &info(other)), None, "{other:?}");
        }
    }

    #[test]
    fn a_save_replaces_the_file_whole() {
        let dir = std::env::temp_dir().join(format!("flint-driver-cache-{}", std::process::id()));
        let file = dir.join("wgpu_pipeline_cache_vulkan_1_2");
        write(&file, b"first, longer").unwrap();
        write(&file, b"second").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"second");
        assert!(!file.with_extension("tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
