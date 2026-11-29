//! DX12's compiled shaders, kept on disk between launches (#1355).
//!
//! On DX12 every pipeline's shaders go WGSL, naga's HLSL, then DXC, then
//! DXIL, then the driver, at every launch. The driver caches its own step
//! (NVIDIA's DXCache), but wgpu 30 has no DX12 pipeline cache, so before
//! this a DX12 player waited for DXC each time the game started: 1668 ms of
//! pipeline builds for `ascii_lantern`, 682 ms for the tavern (RTX 4070,
//! release, spike #963).
//!
//! The cache sits in Flint's static DXC (`vendor/static-dxc`, its `cache`
//! module): when a store is set before the DX12 instance is made, the
//! compiler wgpu-hal gets wraps DXC's and answers a compile it has seen from
//! the store. This module is that store: a folder of files, one a compile,
//! named by
//!
//! - **the compile's key** (`mach_dxcompiler_rs::cache::key`): the exact HLSL
//!   naga wrote (so the WGSL, the pipeline layout, naga's version and every
//!   option that reaches the text), every DXC argument (entry point, target
//!   profile, flags) and the linked DXC's release, commit and archive
//!   SHA-256 (`cache::dxc_build`); and
//! - **the adapter** ([`set_adapter`]): backend, name, vendor and device ids
//!   and the driver's version. DXIL doesn't depend on the driver (the driver
//!   compiles DXIL further and keeps that itself), so this costs one cold
//!   launch after a driver update and buys a key that can't be stale for a
//!   reason nobody thought of.
//!
//! A file is a header (magic, length, SHA-256 of the DXIL) and the DXIL; a
//! file that doesn't check out is a miss and is written again. Writes go to
//! a temporary file renamed into place, so a crash leaves no half entry.
//! Past [`MAX_BYTES`] the oldest files (by last use) go, once a process, at
//! its first new entry.
//!
//! **Where:** `FLINT_DXIL_CACHE` (`flint_core::env`): a folder, or `0` / `off`
//! for none, which is DXC's compiler unwrapped, exactly as before. Unset, it
//! is `<OS cache dir>/flint/dxil-cache` (`%LOCALAPPDATA%` on Windows). Only a
//! build that links DXC has it ([`crate::gpu_select::STATIC_DXC`]); Vulkan,
//! the web, FXC and a DXC DLL compile as they did.
//!
//! The machine's own cache, not a game's files: it is read and written with
//! `std::fs`, never through `flint_core::vfs`, as the procgen disk cache is.

use std::path::PathBuf;

/// The folder may grow to this before its oldest entries go.
pub const MAX_BYTES: u64 = 256 * 1024 * 1024;

/// What the cache did this process, for a report line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DxilCacheReport {
    /// The folder.
    pub dir: PathBuf,
    /// Compiles answered from the folder.
    pub hits: u64,
    /// Compiles DXC ran.
    pub misses: u64,
    /// Of those, the ones kept.
    pub stored: u64,
}

impl std::fmt::Display for DxilCacheReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "DXIL cache: {} from disk, {} compiled by DXC ({} kept) in {}",
            self.hits,
            self.misses,
            self.stored,
            self.dir.display()
        )
    }
}

/// The folder `FLINT_DXIL_CACHE` names, or the default; `None` when it is
/// turned off or no cache directory is known.
pub fn configured_dir() -> Option<PathBuf> {
    use flint_core::env::{Value, DXIL_CACHE};
    match DXIL_CACHE.get() {
        Some(Value::Off) => None,
        Some(Value::Path(p)) => Some(p),
        _ => default_dir(),
    }
}

#[cfg(windows)]
fn default_dir() -> Option<PathBuf> {
    dirs::cache_dir().map(|d| d.join("flint").join("dxil-cache"))
}

#[cfg(not(windows))]
fn default_dir() -> Option<PathBuf> {
    None
}

#[cfg(all(
    feature = "static-dxc",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
pub use linked::{flush, install, report, set_adapter, DiskStore};

#[cfg(not(all(
    feature = "static-dxc",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
)))]
mod unlinked {
    /// Nothing to install: this build doesn't link DXC.
    pub fn install() {}
    /// Nothing to key: this build doesn't link DXC.
    pub fn set_adapter(_info: &wgpu::AdapterInfo) {}
    /// No cache in this build.
    pub fn report() -> Option<super::DxilCacheReport> {
        None
    }
    /// Nothing to write in this build.
    pub fn flush(_limit: std::time::Duration) -> bool {
        true
    }
}

#[cfg(not(all(
    feature = "static-dxc",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
)))]
pub use unlinked::{flush, install, report, set_adapter};

#[cfg(all(
    feature = "static-dxc",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
mod linked {
    use std::fs;
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock, RwLock};
    use std::time::{Duration, SystemTime};

    use mach_dxcompiler_rs::cache::{self, DxilStore, Key};

    use super::{DxilCacheReport, MAX_BYTES};

    const MAGIC: &[u8; 8] = b"FLDXIL\x01\x00";
    const HEADER: usize = 8 + 8 + 32;
    /// A hit on a file older than this touches it, so pruning goes by use.
    const TOUCH_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

    /// The store [`install`] set, for the report and the adapter.
    static INSTALLED: OnceLock<Option<Arc<DiskStore>>> = OnceLock::new();

    /// Set the store from `FLINT_DXIL_CACHE`, once a process, before the
    /// first DX12 instance (`gpu_select::instance` calls it when DX12 will
    /// compile with the linked DXC).
    pub fn install() {
        INSTALLED.get_or_init(|| {
            let dir = super::configured_dir()?;
            let store = Arc::new(DiskStore::new(dir));
            tracing::debug!("DXIL cache in {}", store.dir.display());
            cache::set_store(Some(store.clone()));
            Some(store)
        });
    }

    /// Key what follows by this adapter (`gpu_select::request_adapter`
    /// calls it for a DX12 adapter).
    pub fn set_adapter(info: &wgpu::AdapterInfo) {
        if let Some(Some(store)) = INSTALLED.get() {
            store.set_adapter(info);
        }
    }

    /// What the cache did this process; `None` when none is installed.
    pub fn report() -> Option<DxilCacheReport> {
        let store = INSTALLED.get()?.as_ref()?;
        let s = cache::stats();
        Some(DxilCacheReport {
            dir: store.dir.clone(),
            hits: s.hits,
            misses: s.misses,
            stored: s.stored,
        })
    }

    /// Wait up to `limit` for the entries this process compiled to reach
    /// the disk. A host that exits right after its pipelines are built
    /// (`flint render`) calls it, or the next launch compiles what the
    /// writer hadn't written yet. `true` when nothing is left.
    pub fn flush(limit: Duration) -> bool {
        match INSTALLED.get() {
            Some(Some(store)) => store.flush(limit),
            _ => true,
        }
    }

    /// A folder of DXIL files, one a compile and adapter.
    ///
    /// Reads are on the compiling thread; writes go to one thread of the
    /// store's own, since creating a file is ~2 ms on Windows with its
    /// scanner on, which was 75-115 ms on a first launch done inline.
    pub struct DiskStore {
        dir: PathBuf,
        adapter: RwLock<Vec<u8>>,
        writer: Mutex<Option<mpsc::Sender<Entry>>>,
        queue: Arc<Queue>,
    }

    /// A file to write: where, and its bytes (header and DXIL).
    type Entry = (PathBuf, Vec<u8>);

    /// The entries sent to the writer and not yet written.
    #[derive(Default)]
    struct Queue {
        pending: Mutex<usize>,
        drained: Condvar,
        warned: AtomicBool,
        written: AtomicU64,
    }

    impl Queue {
        fn done_one(&self) {
            let mut n = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.drained.notify_all();
            }
        }

        fn warn(&self, what: impl FnOnce() -> String) {
            if !self.warned.swap(true, Ordering::Relaxed) {
                tracing::warn!("DXIL cache: {} (FLINT_DXIL_CACHE=0 turns it off)", what());
            }
        }
    }

    impl DiskStore {
        /// A store in `dir`, made when first written.
        pub fn new(dir: PathBuf) -> Self {
            Self {
                dir,
                adapter: RwLock::new(Vec::new()),
                writer: Mutex::new(None),
                queue: Arc::default(),
            }
        }

        /// Wait up to `limit` for every entry put so far to be written.
        pub fn flush(&self, limit: Duration) -> bool {
            let n = self.queue.pending.lock().unwrap_or_else(|e| e.into_inner());
            let (n, _) = self
                .queue
                .drained
                .wait_timeout_while(n, limit, |n| *n > 0)
                .unwrap_or_else(|e| e.into_inner());
            *n == 0
        }

        /// The writer's sender, starting it (it prunes first) on the first
        /// entry. `None` when no thread could be made.
        fn writer(&self) -> Option<mpsc::Sender<Entry>> {
            let mut slot = self.writer.lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_none() {
                let (send, recv) = mpsc::channel::<Entry>();
                let dir = self.dir.clone();
                let queue = self.queue.clone();
                let started =
                    std::thread::Builder::new()
                        .name("dxil-cache".into())
                        .spawn(move || {
                            prune(&dir);
                            for (path, bytes) in recv {
                                write_entry(&dir, &path, &bytes, &queue);
                                queue.done_one();
                            }
                        });
                if started.is_ok() {
                    *slot = Some(send);
                }
            }
            slot.clone()
        }

        /// Key entries by this adapter and driver from now on.
        pub fn set_adapter(&self, info: &wgpu::AdapterInfo) {
            *self.adapter.write().unwrap_or_else(|e| e.into_inner()) = adapter_salt(info);
        }

        /// The file `key` is kept in under the current adapter.
        pub fn path(&self, key: &Key) -> PathBuf {
            let salt = self.adapter.read().unwrap_or_else(|e| e.into_inner());
            self.dir.join(format!("{}.dxil", key.salted(&salt).hex()))
        }
    }

    /// Write one entry through a temporary file renamed into place.
    #[allow(clippy::disallowed_methods)] // the machine's own cache folder, not a game's files (#1355)
    fn write_entry(dir: &Path, path: &Path, bytes: &[u8], queue: &Queue) {
        let n = queue.written.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("{}-{n}.tmp", std::process::id()));
        let written = fs::create_dir_all(dir)
            // No fsync: a file a crash cut short fails its SHA-256 and is
            // compiled again
            .and_then(|()| fs::File::create(&tmp)?.write_all(bytes))
            .and_then(|()| fs::rename(&tmp, path));
        if let Err(e) = written {
            let _ = fs::remove_file(&tmp);
            queue.warn(|| format!("couldn't write {}: {e}", path.display()));
        }
    }

    /// Past [`MAX_BYTES`], delete the least recently used files until a
    /// quarter is free.
    #[allow(clippy::disallowed_methods)] // the machine's own cache folder, not a game's files (#1355)
    fn prune(dir: &Path) {
        {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
                .flatten()
                .filter_map(|e| {
                    let path = e.path();
                    let meta = e.metadata().ok()?;
                    (meta.is_file() && path.extension().is_some_and(|x| x == "dxil")).then(|| {
                        (
                            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                            meta.len(),
                            path,
                        )
                    })
                })
                .collect();
            let mut total: u64 = files.iter().map(|f| f.1).sum();
            if total <= MAX_BYTES {
                return;
            }
            files.sort();
            for (_, len, path) in files {
                if total <= MAX_BYTES / 4 * 3 {
                    break;
                }
                if fs::remove_file(&path).is_ok() {
                    total -= len;
                }
            }
        }
    }

    /// The adapter as a key names it: backend, name, PCI ids, driver.
    pub(super) fn adapter_salt(info: &wgpu::AdapterInfo) -> Vec<u8> {
        format!(
            "{:?}\n{}\n{:#x}\n{:#x}\n{}\n{}",
            info.backend, info.name, info.vendor, info.device, info.driver, info.driver_info
        )
        .into_bytes()
    }

    /// A file's bytes: header, then the DXIL.
    pub(super) fn encode(dxil: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER + dxil.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(dxil.len() as u64).to_le_bytes());
        out.extend_from_slice(&cache::digest(dxil));
        out.extend_from_slice(dxil);
        out
    }

    /// A file's DXIL, if the file is whole.
    pub(super) fn decode(mut bytes: Vec<u8>) -> Option<Vec<u8>> {
        if bytes.len() < HEADER || &bytes[..8] != MAGIC {
            return None;
        }
        let len = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
        if len == 0 || len != (bytes.len() - HEADER) as u64 {
            return None;
        }
        let digest: [u8; 32] = bytes[16..HEADER].try_into().ok()?;
        if cache::digest(&bytes[HEADER..]) != digest {
            return None;
        }
        bytes.drain(..HEADER);
        Some(bytes)
    }

    #[allow(clippy::disallowed_methods)] // the machine's own cache folder, not a game's files (#1355)
    fn touch_if_stale(path: &Path) {
        let Ok(file) = fs::File::options().write(true).open(path) else {
            return;
        };
        let now = SystemTime::now();
        let stale = file
            .metadata()
            .and_then(|m| m.modified())
            .map(|t| now.duration_since(t).unwrap_or_default() > TOUCH_AFTER)
            .unwrap_or(false);
        if stale {
            let _ = file.set_modified(now);
        }
    }

    impl DxilStore for DiskStore {
        #[allow(clippy::disallowed_methods)] // the machine's own cache folder, not a game's files (#1355)
        fn get(&self, key: &Key) -> Option<Vec<u8>> {
            let path = self.path(key);
            let dxil = decode(fs::read(&path).ok()?)?;
            touch_if_stale(&path);
            Some(dxil)
        }

        fn put(&self, key: &Key, dxil: &[u8]) {
            let job = (self.path(key), encode(dxil));
            *self.queue.pending.lock().unwrap_or_else(|e| e.into_inner()) += 1;
            let job = match self.writer() {
                Some(writer) => match writer.send(job) {
                    Ok(()) => return,
                    Err(mpsc::SendError(job)) => job,
                },
                None => job,
            };
            // No writer: write it here
            write_entry(&self.dir, &job.0, &job.1, &self.queue);
            self.queue.done_one();
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn adapter(driver: &str) -> wgpu::AdapterInfo {
            wgpu::AdapterInfo {
                name: "Test GPU".into(),
                vendor: 0x10de,
                device: 0x2786,
                device_type: wgpu::DeviceType::DiscreteGpu,
                device_pci_bus_id: String::new(),
                driver: driver.into(),
                driver_info: String::new(),
                backend: wgpu::Backend::Dx12,
                subgroup_min_size: 32,
                subgroup_max_size: 32,
                transient_saves_memory: Some(false),
                limit_bucket: None,
            }
        }

        fn wide(s: &str) -> Vec<u16> {
            s.encode_utf16().collect()
        }

        /// The done-when of #1355: a changed WGSL (so HLSL), DXC or driver
        /// never takes another's entry.
        #[test]
        fn the_key_holds_the_source_the_compiler_and_the_driver() {
            let args = [wide("-E"), wide("fs_main"), wide("-T"), wide("ps_6_5")];
            let args: Vec<&[u16]> = args.iter().map(Vec::as_slice).collect();
            let hlsl = b"float4 fs_main() : SV_Target0 { return 1.0; }";
            let base = cache::key(cache::dxc_build(), hlsl, 65001, &args);

            assert_eq!(
                base,
                cache::key(cache::dxc_build(), hlsl, 65001, &args),
                "stable"
            );
            let edited = b"float4 fs_main() : SV_Target0 { return 0.5; }";
            assert_ne!(
                base,
                cache::key(cache::dxc_build(), edited, 65001, &args),
                "source"
            );
            assert_ne!(
                base,
                cache::key("dxc v1.9.9999 other", hlsl, 65001, &args),
                "compiler"
            );
            let ps66 = [wide("-E"), wide("fs_main"), wide("-T"), wide("ps_6_6")];
            let ps66: Vec<&[u16]> = ps66.iter().map(Vec::as_slice).collect();
            assert_ne!(
                base,
                cache::key(cache::dxc_build(), hlsl, 65001, &ps66),
                "args"
            );
            // one argument split differently is another call
            let joined = [wide("-Efs_main"), wide("-T"), wide("ps_6_5")];
            let joined: Vec<&[u16]> = joined.iter().map(Vec::as_slice).collect();
            assert_ne!(base, cache::key(cache::dxc_build(), hlsl, 65001, &joined));

            assert!(cache::dxc_build().contains(mach_dxcompiler_rs::ARCHIVE_SHA256));

            let dir = std::env::temp_dir().join(format!("flint-dxil-key-{}", std::process::id()));
            let store = DiskStore::new(dir);
            store.set_adapter(&adapter("32.0.15.6094"));
            let old_driver = store.path(&base);
            store.set_adapter(&adapter("32.0.15.7000"));
            assert_ne!(old_driver, store.path(&base), "driver");
            store.set_adapter(&adapter("32.0.15.6094"));
            assert_eq!(
                old_driver,
                store.path(&base),
                "the same driver finds it again"
            );
        }

        #[test]
        #[allow(clippy::disallowed_methods)] // a temp folder
        fn an_entry_round_trips_and_a_damaged_one_is_a_miss() {
            let dir = std::env::temp_dir().join(format!("flint-dxil-store-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let store = DiskStore::new(dir.clone());
            store.set_adapter(&adapter("1"));
            let key = cache::key(cache::dxc_build(), b"x", 65001, &[]);
            assert_eq!(store.get(&key), None);
            let dxil = b"DXBC pretend container".to_vec();
            store.put(&key, &dxil);
            assert!(store.flush(Duration::from_secs(10)), "written in time");
            assert_eq!(store.get(&key), Some(dxil.clone()));

            let path = store.path(&key);
            let mut bytes = fs::read(&path).unwrap();
            let last = bytes.len() - 1;
            bytes[last] ^= 1;
            fs::write(&path, &bytes).unwrap();
            assert_eq!(store.get(&key), None, "a flipped bit");
            fs::write(&path, &bytes[..bytes.len() - 3]).unwrap();
            assert_eq!(store.get(&key), None, "a short file");
            store.put(&key, &dxil);
            assert!(store.flush(Duration::from_secs(10)));
            assert_eq!(store.get(&key), Some(dxil), "written again");
            let left: Vec<_> = fs::read_dir(&dir).unwrap().flatten().collect();
            assert_eq!(left.len(), 1, "no temporary file left behind");
            let _ = fs::remove_dir_all(&dir);
        }
    }
}
