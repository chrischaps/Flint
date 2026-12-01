//! What a tiled GPU can be spared (#1358): loads it doesn't need and
//! multisampled colour it never has to write out.
//!
//! A phone's GPU draws a pass a tile at a time in on-chip memory, and what
//! costs it is the traffic between that memory and the rest: loading a
//! target into the tiles when the pass begins, and writing it out when the
//! pass ends. Two of the frame's habits pay for traffic nobody uses:
//!
//! - **The post chain's full-screen passes clear a target they then cover
//!   whole** (composite, FXAA, bloom's threshold and downsamples, SSAO and
//!   its blur, the god rays and their blur, the built-in styles through
//!   [`kit::fullscreen_pass`](crate::stylize::kit::fullscreen_pass)).
//!   [`fresh`] makes that clear `LoadOp::DontCare` when [`dont_care`] is on.
//!   Only a pass whose pipeline writes every pixel (one triangle over the
//!   whole target, no blending, no `discard`, no scissor) may take it, since
//!   what a pixel held before is undefined; a user style's WGSL may discard,
//!   so its passes keep their clear (`kit::fullscreen_pass_cleared`).
//! - **The 4x MSAA colour is stored after the scene pass resolves it**,
//!   though nothing reads it again on a frame drawn in one scene pass. With
//!   [`transient_msaa`] on, that frame draws into a `TRANSIENT_ATTACHMENT`
//!   colour (lazily allocated: on a tiler it may never take memory) with
//!   `StoreOp::Discard`; a frame whose scene pass splits (the fog veil, the
//!   ocean's grab) loads the colour again and keeps the stored target.
//!
//! Both are off unless asked for (`FLINT_DONT_CARE_LOADS`,
//! `FLINT_TRANSIENT_MSAA`) and never on the web: WebGPU has no `DontCare`
//! (wgpu turns it into a clear, and strict mode refuses it, #1357) and
//! knows nothing of transient memory. GL is left out too. The desktop and
//! the web draw as they did, byte for byte; a desktop run that asks for
//! them is how their pixels are checked (they must not move either).
//!
//! The choice is the process's, made when a host makes its device
//! ([`configure`]), since the passes that read it are free functions.

use std::sync::atomic::{AtomicBool, Ordering};

static DONT_CARE: AtomicBool = AtomicBool::new(false);
static TRANSIENT_MSAA: AtomicBool = AtomicBool::new(false);

/// What a device's frames are spared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TilerChoice {
    /// Full-screen passes that cover their target neither load nor clear it.
    pub dont_care: bool,
    /// A one-pass frame's MSAA colour is transient and never stored.
    pub transient_msaa: bool,
}

/// Whether `backend` takes either: the native backends whose drivers can
/// skip a load or keep a target in tile memory.
pub fn backend_takes(backend: wgpu::Backend) -> bool {
    matches!(
        backend,
        wgpu::Backend::Vulkan | wgpu::Backend::Metal | wgpu::Backend::Dx12
    )
}

/// The choice for an adapter, given each switch's value (`None`: unset).
/// Pure, for the tests; [`choose`] reads the switches.
pub fn choose_with(
    info: &wgpu::AdapterInfo,
    dont_care: Option<bool>,
    transient: Option<bool>,
) -> TilerChoice {
    let takes = backend_takes(info.backend);
    TilerChoice {
        dont_care: takes && dont_care.unwrap_or(false),
        transient_msaa: takes && transient.unwrap_or(false),
    }
}

/// The choice for an adapter, from `FLINT_DONT_CARE_LOADS` and
/// `FLINT_TRANSIENT_MSAA`.
pub fn choose(info: &wgpu::AdapterInfo) -> TilerChoice {
    use flint_core::env::{DONT_CARE_LOADS, TRANSIENT_MSAA};
    choose_with(info, DONT_CARE_LOADS.flag(), TRANSIENT_MSAA.flag())
}

/// Choose for the adapter a host just made its device on, and set it for
/// the process. Returns the choice, for the host's start line.
pub fn configure(info: &wgpu::AdapterInfo) -> TilerChoice {
    let choice = choose(info);
    set(choice);
    choice
}

/// Set the process's choice (a test, or a host that decided itself).
pub fn set(choice: TilerChoice) {
    DONT_CARE.store(choice.dont_care, Ordering::Relaxed);
    TRANSIENT_MSAA.store(choice.transient_msaa, Ordering::Relaxed);
}

/// The process's choice.
pub fn current() -> TilerChoice {
    TilerChoice {
        dont_care: dont_care(),
        transient_msaa: transient_msaa(),
    }
}

/// Whether full-screen passes that cover their target skip its load.
pub fn dont_care() -> bool {
    DONT_CARE.load(Ordering::Relaxed)
}

/// Whether a one-pass frame's MSAA colour is transient.
pub fn transient_msaa() -> bool {
    TRANSIENT_MSAA.load(Ordering::Relaxed)
}

thread_local! {
    /// Inside [`keeping_clears`]: every [`fresh`] load is a clear.
    static KEEP_CLEARS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` with every [`fresh`] load a clear, for passes drawn by a
/// pipeline that may leave a pixel unwritten (a user style's WGSL, which
/// may `discard`) through a helper that would otherwise skip it.
pub fn keeping_clears<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            KEEP_CLEARS.with(|k| k.set(self.0));
        }
    }
    let _restore = Restore(KEEP_CLEARS.with(|k| k.replace(true)));
    f()
}

/// The load for a target a pass will cover whole: `DontCare` when it's on
/// (and not inside [`keeping_clears`]), else a clear to `color`.
pub fn fresh(color: wgpu::Color) -> wgpu::LoadOp<wgpu::Color> {
    load_for(dont_care() && !kept_clears(), color)
}

/// Whether this thread is inside [`keeping_clears`].
fn kept_clears() -> bool {
    KEEP_CLEARS.with(|k| k.get())
}

fn load_for(dont_care: bool, color: wgpu::Color) -> wgpu::LoadOp<wgpu::Color> {
    if dont_care {
        // SAFETY: the token is our word that the pass reads nothing the
        // target held: every caller of `fresh` draws one triangle over the
        // whole target with a pipeline that neither blends nor discards
        // (the module docs list them), so each pixel is written before
        // anything reads it.
        wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() })
    } else {
        wgpu::LoadOp::Clear(color)
    }
}

/// The words a host's start line says, or `None` when nothing is spared.
pub fn summary(choice: TilerChoice) -> Option<String> {
    let mut parts = Vec::new();
    if choice.dont_care {
        parts.push("DontCare loads");
    }
    if choice.transient_msaa {
        parts.push("transient MSAA");
    }
    (!parts.is_empty()).then(|| format!("tiler: {}", parts.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(backend: wgpu::Backend) -> wgpu::AdapterInfo {
        wgpu::AdapterInfo::new(wgpu::DeviceType::IntegratedGpu, backend)
    }

    #[test]
    fn unset_spares_nothing_anywhere() {
        for b in [
            wgpu::Backend::Vulkan,
            wgpu::Backend::Metal,
            wgpu::Backend::Dx12,
            wgpu::Backend::Gl,
            wgpu::Backend::BrowserWebGpu,
        ] {
            assert_eq!(choose_with(&info(b), None, None), TilerChoice::default());
        }
    }

    #[test]
    fn asked_for_the_native_backends_take_it_and_the_web_and_gl_never() {
        let on = TilerChoice {
            dont_care: true,
            transient_msaa: true,
        };
        for b in [
            wgpu::Backend::Vulkan,
            wgpu::Backend::Metal,
            wgpu::Backend::Dx12,
        ] {
            assert_eq!(choose_with(&info(b), Some(true), Some(true)), on, "{b:?}");
        }
        for b in [wgpu::Backend::Gl, wgpu::Backend::BrowserWebGpu] {
            assert_eq!(
                choose_with(&info(b), Some(true), Some(true)),
                TilerChoice::default(),
                "{b:?}"
            );
        }
        let vk = info(wgpu::Backend::Vulkan);
        assert_eq!(
            choose_with(&vk, Some(true), Some(false)),
            TilerChoice {
                dont_care: true,
                transient_msaa: false
            }
        );
    }

    #[test]
    fn a_fresh_load_is_dont_care_only_when_on_and_not_kept() {
        let black = wgpu::Color::BLACK;
        assert_eq!(load_for(false, black), wgpu::LoadOp::Clear(black));
        assert!(matches!(load_for(true, black), wgpu::LoadOp::DontCare(_)));
        assert!(!kept_clears());
        keeping_clears(|| {
            assert!(kept_clears());
            keeping_clears(|| assert!(kept_clears()));
            assert!(kept_clears(), "an inner scope leaves the outer's");
        });
        assert!(!kept_clears());
    }

    #[test]
    fn the_summary_names_what_is_spared() {
        assert_eq!(summary(TilerChoice::default()), None);
        assert_eq!(
            summary(TilerChoice {
                dont_care: true,
                transient_msaa: true
            })
            .as_deref(),
            Some("tiler: DontCare loads, transient MSAA")
        );
    }
}
