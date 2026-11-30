//! A DXIL cache in front of DXC (#1355).
//!
//! wgpu-hal 30 compiles every DX12 shader at every launch: naga writes HLSL
//! for the pipeline, DXC turns it into DXIL, the driver turns that into the
//! GPU's code. The driver keeps its own cache of the last step, and wgpu has
//! no DX12 pipeline cache, so DXC ran for every shader each time a game
//! started (0.7 to 1.7 s before the first frame on an RTX 4070).
//!
//! DXC's output depends only on what it is handed: the HLSL text, the
//! arguments (entry point, target profile, flags) and the compiler itself.
//! So this module sits where wgpu-hal asks for DXC. When a host has set a
//! [`DxilStore`] before the DX12 instance is made, [`crate::DxcCreateInstance`]
//! hands wgpu-hal a compiler that wraps DXC's: its `Compile` keys the call
//! ([`key`]), asks the store, and on a hit answers with the stored DXIL as an
//! `IDxcResult` of its own, without running DXC. On a miss it runs DXC and
//! gives the store what came back, when DXC reported no error.
//!
//! The key holds the HLSL, so a changed WGSL, layout, naga or option that
//! changes the HLSL is a new key, and one that doesn't change it can't
//! change the DXIL either. It holds every argument and the linked DXC's
//! identity ([`dxc_build`]: release, commit and archive SHA-256), so a new DXC never
//! takes an old entry. The store adds what else it wants (Flint's adds the
//! adapter and driver, `flint_render::dxil_cache`).
//!
//! With no store set, `DxcCreateInstance` returns DXC's compiler itself, as
//! it did before. A call with an include handler is never cached (wgpu-hal
//! passes none: naga writes one file).

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use sha2::{Digest, Sha256};
use windows::core::{
    implement, IUnknown, Interface, OutRef, Ref, BOOL, GUID, HRESULT, PCSTR, PCWSTR,
};
use windows::Win32::Graphics::Direct3D::Dxc::{
    DxcBuffer, IDxcBlob, IDxcBlobEncoding, IDxcBlobEncoding_Impl, IDxcBlobUtf16, IDxcBlobUtf8,
    IDxcBlobUtf8_Impl, IDxcBlob_Impl, IDxcCompiler3, IDxcCompiler3_Impl, IDxcIncludeHandler,
    IDxcOperationResult_Impl, IDxcResult, IDxcResult_Impl, DXC_CP, DXC_CP_UTF8, DXC_OUT_ERRORS,
    DXC_OUT_KIND, DXC_OUT_NONE, DXC_OUT_OBJECT,
};

/// The linked DXC as the key names it: its release, commit and the SHA-256
/// of the archive it was linked from. A rebuilt archive is a new key even
/// at the same release.
pub fn dxc_build() -> &'static str {
    static BUILD: OnceLock<String> = OnceLock::new();
    BUILD.get_or_init(|| {
        format!(
            "dxc {} {} {}",
            crate::DXC_VERSION,
            crate::DXC_COMMIT,
            crate::ARCHIVE_SHA256
        )
    })
}

/// A cache key: the SHA-256 of everything DXC's output depends on.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key(pub [u8; 32]);

impl Key {
    /// The key as 64 lower-case hex digits.
    pub fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// This key with more a store keys by (`salt`) folded in: a store's
    /// own key, made from the compile's.
    pub fn salted(&self, salt: &[u8]) -> Key {
        let mut h = Sha256::new();
        h.update(b"flint dxil cache salt v1\0");
        h.update((salt.len() as u64).to_le_bytes());
        h.update(salt);
        h.update(self.0);
        Key(h.finalize().into())
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Key({})", self.hex())
    }
}

/// The key of one compile: the compiler's identity (`dxc_build`, which is
/// [`dxc_build`] for the linked DXC), the source's bytes and code page, and
/// each argument as DXC gets it, in order. Each part is length-prefixed, so
/// no two different calls make the same stream.
pub fn key(dxc_build: &str, source: &[u8], code_page: u32, args: &[&[u16]]) -> Key {
    let mut h = Sha256::new();
    h.update(b"flint dxil cache v1\0");
    let mut part = |bytes: &[u8]| {
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    };
    part(dxc_build.as_bytes());
    part(&code_page.to_le_bytes());
    part(source);
    part(&(args.len() as u64).to_le_bytes());
    for arg in args {
        let bytes: Vec<u8> = arg.iter().flat_map(|u| u.to_le_bytes()).collect();
        part(&bytes);
    }
    Key(h.finalize().into())
}

/// The SHA-256 of `bytes`, for a store to check an entry is whole.
pub fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Where compiled DXIL is kept between launches. A host gives one to
/// [`set_store`] before it makes the DX12 instance.
pub trait DxilStore: Send + Sync {
    /// The DXIL stored under `key`, if it is there and whole.
    fn get(&self, key: &Key) -> Option<Vec<u8>>;
    /// Keep `dxil`, which DXC made with no error, under `key`.
    fn put(&self, key: &Key, dxil: &[u8]);
}

static STORE: RwLock<Option<Arc<dyn DxilStore>>> = RwLock::new(None);

/// Set (or with `None` clear) the store. It takes effect for compilers made
/// after it: wgpu-hal makes its compiler when the DX12 instance is made.
pub fn set_store(store: Option<Arc<dyn DxilStore>>) {
    *STORE.write().unwrap_or_else(|e| e.into_inner()) = store;
}

fn store() -> Option<Arc<dyn DxilStore>> {
    STORE.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// What the cache has done in this process, for a report or a test.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Compiles answered from the store, DXC not run.
    pub hits: u64,
    /// Compiles DXC ran because the store had nothing.
    pub misses: u64,
    /// Of the misses, those whose DXIL went to the store.
    pub stored: u64,
    /// Compiles with an include handler, passed straight through.
    pub uncached: u64,
}

static HITS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
static STORED: AtomicU64 = AtomicU64::new(0);
static UNCACHED: AtomicU64 = AtomicU64::new(0);

/// The counts so far, process-wide.
pub fn stats() -> Stats {
    Stats {
        hits: HITS.load(Ordering::Relaxed),
        misses: MISSES.load(Ordering::Relaxed),
        stored: STORED.load(Ordering::Relaxed),
        uncached: UNCACHED.load(Ordering::Relaxed),
    }
}

/// `DXC`'s compiler, wrapped when a store is set. Called by
/// [`crate::DxcCreateInstance`] with the `IDxcCompiler3` DXC made.
///
/// # Safety
///
/// `compiler` is an `IDxcCompiler3` pointer DXC just returned, owned by the
/// caller; the returned pointer replaces it, owned the same way.
pub(crate) unsafe fn wrap_compiler(compiler: *mut c_void) -> *mut c_void {
    let Some(store) = store() else {
        return compiler;
    };
    // SAFETY: the caller's guarantee: a live IDxcCompiler3 whose reference
    // this takes over
    let inner = unsafe { IDxcCompiler3::from_raw(compiler) };
    let wrapped: IDxcCompiler3 = CachingCompiler { inner, store }.into();
    wrapped.into_raw()
}

#[implement(IDxcCompiler3)]
struct CachingCompiler {
    inner: IDxcCompiler3,
    store: Arc<dyn DxilStore>,
}

impl CachingCompiler {
    /// DXC's own `Compile`, the arguments passed as they came.
    #[allow(clippy::too_many_arguments)]
    unsafe fn compile_with_dxc(
        &self,
        psource: *const DxcBuffer,
        parguments: *const PCWSTR,
        argcount: u32,
        include: *mut c_void,
        riid: *const GUID,
        ppresult: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        // SAFETY: the vtable call `IDxcCompiler3::Compile` makes, with the
        // caller's pointers unchanged
        unsafe {
            (Interface::vtable(&self.inner).Compile)(
                Interface::as_raw(&self.inner),
                psource,
                parguments,
                argcount,
                include,
                riid,
                ppresult,
            )
            .ok()
        }
    }
}

impl IDxcCompiler3_Impl for CachingCompiler_Impl {
    fn Compile(
        &self,
        psource: *const DxcBuffer,
        parguments: *const PCWSTR,
        argcount: u32,
        pincludehandler: Ref<IDxcIncludeHandler>,
        riid: *const GUID,
        ppresult: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        let include = pincludehandler
            .as_ref()
            .map_or(std::ptr::null_mut(), |h| h.as_raw());
        if !include.is_null() || psource.is_null() || ppresult.is_null() {
            UNCACHED.fetch_add(1, Ordering::Relaxed);
            // SAFETY: passed through as DXC would take them
            return unsafe {
                self.compile_with_dxc(psource, parguments, argcount, include, riid, ppresult)
            };
        }

        // SAFETY: DXC's contract: `psource` is a buffer of `Size` bytes and
        // `parguments` `argcount` NUL-terminated wide strings
        let key = unsafe {
            let source = &*psource;
            let bytes: &[u8] = if source.Ptr.is_null() {
                &[]
            } else {
                std::slice::from_raw_parts(source.Ptr.cast(), source.Size)
            };
            let args: Vec<&[u16]> = (0..argcount as usize)
                .map(|i| (*parguments.add(i)).as_wide())
                .collect();
            key(dxc_build(), bytes, source.Encoding, &args)
        };

        if let Some(dxil) = self.store.get(&key) {
            HITS.fetch_add(1, Ordering::Relaxed);
            let result: IDxcResult = CachedResult::new(dxil).into();
            // SAFETY: `riid` and `ppresult` as the caller handed them
            return unsafe { result.query(riid, ppresult).ok() };
        }

        MISSES.fetch_add(1, Ordering::Relaxed);
        // SAFETY: passed through as DXC would take them
        unsafe { self.compile_with_dxc(psource, parguments, argcount, include, riid, ppresult)? };
        // SAFETY: DXC wrote an interface of `riid` there; it stays the
        // caller's, borrowed here
        if let Some(dxil) = unsafe { compiled_dxil(*ppresult) } {
            self.store.put(&key, &dxil);
            STORED.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    fn Disassemble(
        &self,
        pobject: *const DxcBuffer,
        riid: *const GUID,
        ppresult: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        // SAFETY: DXC's own `Disassemble`, the caller's pointers unchanged
        unsafe {
            (Interface::vtable(&self.inner).Disassemble)(
                Interface::as_raw(&self.inner),
                pobject,
                riid,
                ppresult,
            )
            .ok()
        }
    }
}

/// The DXIL of a compile DXC finished with no error and no message, else
/// `None` (nothing is stored for a failed or warned compile).
///
/// # Safety
///
/// `result` is null or a live COM interface pointer.
unsafe fn compiled_dxil(result: *mut c_void) -> Option<Vec<u8>> {
    // SAFETY: the caller's guarantee
    let unknown = unsafe { IUnknown::from_raw_borrowed(&result) }?;
    let result: IDxcResult = unknown.cast().ok()?;
    // SAFETY: DXC's own result object, asked as wgpu-hal asks it
    unsafe {
        if result.GetStatus().ok()?.is_err() {
            return None;
        }
        let mut errors: Option<IDxcBlobUtf8> = None;
        if result
            .GetOutput::<IDxcBlobUtf8>(DXC_OUT_ERRORS, &mut None, &mut errors)
            .is_ok()
        {
            if errors.as_ref().is_some_and(|e| e.GetStringLength() != 0) {
                return None;
            }
        }
        let mut object: Option<IDxcBlob> = None;
        result
            .GetOutput::<IDxcBlob>(DXC_OUT_OBJECT, &mut None, &mut object)
            .ok()?;
        let object = object?;
        let size = object.GetBufferSize();
        let ptr = object.GetBufferPointer();
        if size == 0 || ptr.is_null() {
            return None;
        }
        Some(std::slice::from_raw_parts(ptr.cast::<u8>(), size).to_vec())
    }
}

/// A finished compile from the store: its DXIL and no messages.
#[implement(IDxcResult)]
struct CachedResult {
    object: IDxcBlob,
    errors: IDxcBlobUtf8,
}

impl CachedResult {
    fn new(dxil: Vec<u8>) -> Self {
        Self {
            object: Dxil(dxil).into(),
            errors: NoText.into(),
        }
    }

    fn output(&self, kind: DXC_OUT_KIND) -> Option<IUnknown> {
        match kind {
            DXC_OUT_OBJECT => self.object.cast().ok(),
            DXC_OUT_ERRORS => self.errors.cast().ok(),
            _ => None,
        }
    }
}

const E_INVALIDARG: HRESULT = HRESULT(0x8007_0057_u32 as i32);

impl IDxcOperationResult_Impl for CachedResult_Impl {
    fn GetStatus(&self) -> windows::core::Result<HRESULT> {
        Ok(HRESULT(0))
    }

    fn GetResult(&self) -> windows::core::Result<IDxcBlob> {
        Ok(self.object.clone())
    }

    fn GetErrorBuffer(&self) -> windows::core::Result<IDxcBlobEncoding> {
        self.errors.cast()
    }
}

impl IDxcResult_Impl for CachedResult_Impl {
    fn HasOutput(&self, kind: DXC_OUT_KIND) -> BOOL {
        self.output(kind).is_some().into()
    }

    fn GetOutput(
        &self,
        kind: DXC_OUT_KIND,
        iid: *const GUID,
        ppvobject: *mut *mut c_void,
        ppoutputname: OutRef<IDxcBlobUtf16>,
    ) -> windows::core::Result<()> {
        if !ppoutputname.is_null() {
            ppoutputname.write(None)?;
        }
        let Some(output) = self.output(kind) else {
            return Err(E_INVALIDARG.into());
        };
        // SAFETY: `iid` and `ppvobject` as the caller handed them
        unsafe { output.query(iid, ppvobject).ok() }
    }

    fn GetNumOutputs(&self) -> u32 {
        2
    }

    fn GetOutputByIndex(&self, index: u32) -> DXC_OUT_KIND {
        match index {
            0 => DXC_OUT_OBJECT,
            1 => DXC_OUT_ERRORS,
            _ => DXC_OUT_NONE,
        }
    }

    fn PrimaryOutput(&self) -> DXC_OUT_KIND {
        DXC_OUT_OBJECT
    }
}

/// Stored DXIL as a blob.
#[implement(IDxcBlob)]
struct Dxil(Vec<u8>);

impl IDxcBlob_Impl for Dxil_Impl {
    fn GetBufferPointer(&self) -> *mut c_void {
        self.0.as_ptr() as *mut c_void
    }

    fn GetBufferSize(&self) -> usize {
        self.0.len()
    }
}

/// An empty UTF-8 message: a compile with nothing to say.
#[implement(IDxcBlobUtf8)]
struct NoText;

static NUL: [u8; 1] = [0];

impl IDxcBlob_Impl for NoText_Impl {
    fn GetBufferPointer(&self) -> *mut c_void {
        NUL.as_ptr() as *mut c_void
    }

    fn GetBufferSize(&self) -> usize {
        // DXC counts a UTF-8 blob's terminator in its buffer size
        NUL.len()
    }
}

impl IDxcBlobEncoding_Impl for NoText_Impl {
    fn GetEncoding(&self, pknown: *mut BOOL, pcodepage: *mut DXC_CP) -> windows::core::Result<()> {
        // SAFETY: out-pointers DXC's contract says are writable when not null
        unsafe {
            if !pknown.is_null() {
                *pknown = true.into();
            }
            if !pcodepage.is_null() {
                *pcodepage = DXC_CP_UTF8;
            }
        }
        Ok(())
    }
}

impl IDxcBlobUtf8_Impl for NoText_Impl {
    fn GetStringPointer(&self) -> PCSTR {
        PCSTR(NUL.as_ptr())
    }

    fn GetStringLength(&self) -> usize {
        0
    }
}
