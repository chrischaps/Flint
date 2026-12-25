//! The page around a game in a browser (#102, docs/design/web.md): the
//! Begin click and the pointer lock.
//!
//! A browser gives a page sound and a locked pointer only from a user
//! gesture, and takes the lock back on its own when the player presses
//! Escape, without telling winit. So on the web a script's
//! `set_cursor_captured(true)` is a *wish*: the lock is asked for only while
//! the page holds a gesture's activation, and the player reads whether it
//! is held every frame. Mouse motion moves the view only while it is, so
//! a pointer sweeping over the page before the first click turns nothing.
//! When the browser lets go, the player releases the cursor just as
//! Escape does on a desktop, and the game's own click-to-recapture asks
//! again.
//!
//! The page's Begin button (`web_host.rs`) calls [`begin`] from its click:
//! it locks the pointer and opens the `AudioContext` then and there, inside
//! the gesture, and leaves word for the player to start its sound on that
//! context on the next frame. Chrome on a desktop would take a context
//! opened a frame late; iOS WebKit keeps it suspended (Float#2).
//!
//! A phone has no pointer to lock (#132): on a page whose main pointer is a
//! finger, or while the last input came from one, no lock is asked for. The
//! fingers reach the game as winit's `WindowEvent::Touch`, which its web
//! backend makes from `pointerType == "touch"` pointer events. winit scales
//! a finger's CSS position by `devicePixelRatio`, but sizes the canvas from
//! its device-pixel box; the two agree on a phone and need not elsewhere
//! (Chrome's device emulation on a 150% desktop gives a 3x page a 1.5x
//! canvas), so [`PlayerApp::touch_to_surface`] puts each finger in the
//! canvas's own pixels, the ones `InputState` divides by.

use super::PlayerApp;
use flint_runtime::InputDevice;
use std::cell::Cell;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

/// How long to wait before asking for the lock again after a request the
/// browser didn't grant (Chrome refuses one for about a second after the
/// lock is left with Escape).
const RETRY_MS: f64 = 1000.0;

thread_local! {
    static BEGIN_REQUESTED: Cell<bool> = const { Cell::new(false) };
    static TOUCH_FIRST: std::cell::OnceCell<bool> = const { std::cell::OnceCell::new() };
    /// Canvas pixels per winit touch pixel, measured at each resize.
    static TOUCH_SCALE: Cell<(f64, f64)> = const { Cell::new((1.0, 1.0)) };
    /// The page's safe-area insets in CSS pixels (left, top, right,
    /// bottom), measured at each resize.
    static SAFE_AREA: Cell<[f32; 4]> = const { Cell::new([0.0; 4]) };
}

/// The id of the page's safe-area probe: a hidden element padded by
/// `env(safe-area-inset-*)`, whose computed padding is the insets in px.
const SAFE_AREA_PROBE_ID: &str = "flint-safe-area";

/// The page's safe-area insets in CSS pixels, which are egui's points
/// (left, top, right, bottom): a notch or home bar the touch controls
/// keep clear of (#133). Zero on a page without the probe.
pub(super) fn safe_area_insets() -> [f32; 4] {
    SAFE_AREA.with(|s| s.get())
}

/// Read the probe's padding into [`safe_area_insets`].
fn measure_safe_area() {
    let Some(window) = web_sys::window() else {
        return;
    };
    let style = document()
        .and_then(|d| d.get_element_by_id(SAFE_AREA_PROBE_ID))
        .and_then(|probe| window.get_computed_style(&probe).ok().flatten());
    let Some(style) = style else { return };
    let px = |side: &str| {
        style
            .get_property_value(&format!("padding-{side}"))
            .ok()
            .and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok())
            .unwrap_or(0.0)
    };
    SAFE_AREA.with(|s| s.set([px("left"), px("top"), px("right"), px("bottom")]));
}

/// What the player knows about the browser's pointer lock.
#[derive(Default)]
pub(super) struct PointerLock {
    /// The lock is held now (read each frame).
    pub held: bool,
    /// When the last request went out, in page milliseconds.
    requested_at: Option<f64>,
}

/// The page's Begin gesture: lock the pointer on the player's canvas now,
/// while the click's activation is live, open the `AudioContext` now too
/// (iOS starts one only inside the gesture, Float#2), and have the player
/// start its sound on it next frame (`PlayerApp::start_audio`). Call it
/// from the click.
pub fn begin() {
    if !touch_first() {
        request_lock();
    }
    // iOS asks for motion only inside a gesture, and Begin is the tilt's
    // rest (#2404)
    super::web_tilt::begin();
    // The AudioContext opens inside the gesture: the audio package's
    if let Some(point) = crate::packages::registry().point::<flint_package::sound::SoundPoint>() {
        (point.unlock)();
    }
    BEGIN_REQUESTED.with(|b| b.set(true));
}

fn document() -> Option<web_sys::Document> {
    web_sys::window()?.document()
}

/// Offer `text` to the viewer as a file named `name` (#1097: the trace
/// `?perf=1`'s Save trace button asks for): a blob behind a link clicked
/// once, the object URL let go after.
pub(super) fn download_text(name: &str, text: &str) -> Result<(), String> {
    let parts = js_sys::Array::of1(&wasm_bindgen::JsValue::from_str(text));
    let options = web_sys::BlobPropertyBag::new();
    options.set_type("application/json");
    let blob = web_sys::Blob::new_with_str_sequence_and_options(&parts, &options)
        .map_err(|e| format!("a blob of the trace: {e:?}"))?;
    download_blob(name, &blob)
}

/// Offer `blob` to the viewer as a file named `name`: a trace (#1097), a
/// picture (#2351). The object URL is let go a minute on, not at once:
/// Firefox could lose a download whose URL went before it began.
///
/// A browser that asks before a download, or a sandboxed frame without
/// `allow-downloads`, says nothing to the page: `Ok` means offered.
pub(super) fn download_blob(name: &str, blob: &web_sys::Blob) -> Result<(), String> {
    let window = web_sys::window().ok_or("no window")?;
    let document = window.document().ok_or("no document")?;
    let url = web_sys::Url::create_object_url_with_blob(blob)
        .map_err(|e| format!("an object URL: {e:?}"))?;
    let link: web_sys::HtmlAnchorElement = document
        .create_element("a")
        .map_err(|e| format!("a link: {e:?}"))?
        .dyn_into()
        .map_err(|_| "a link that isn't one")?;
    link.set_href(&url);
    link.set_download(name);
    link.click();
    let revoke = wasm_bindgen::closure::Closure::once_into_js(move || {
        let _ = web_sys::Url::revoke_object_url(&url);
    });
    if window
        .set_timeout_with_callback_and_timeout_and_arguments_0(revoke.unchecked_ref(), 60_000)
        .is_err()
    {
        // No timer: the URL lives as long as the page, a few MB at most
    }
    Ok(())
}

/// Whether the page's Save trace button was pressed since the last ask
/// (`#perf`'s `data-trace-wanted`, which this clears).
pub(super) fn trace_wanted() -> bool {
    let Some(panel) = document().and_then(|d| d.get_element_by_id("perf")) else {
        return false;
    };
    let wanted = panel.has_attribute("data-trace-wanted");
    if wanted {
        let _ = panel.remove_attribute("data-trace-wanted");
    }
    wanted
}

fn now_ms() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now())
}

/// Whether the pointer is locked to the page's canvas.
fn lock_held() -> bool {
    document().is_some_and(|d| d.pointer_lock_element().is_some())
}

/// Whether the page's main pointer is a finger (`pointer: coarse`): a
/// phone or a tablet, not a laptop that also has a touchscreen. Asked once:
/// the lock check runs every frame, and each ask is a JS object.
pub fn touch_first() -> bool {
    TOUCH_FIRST.with(|t| {
        *t.get_or_init(|| {
            web_sys::window()
                .and_then(|w| w.match_media("(pointer: coarse)").ok().flatten())
                .is_some_and(|q| q.matches())
        })
    })
}

/// Whether the page holds a gesture's transient activation, so a lock
/// request would be granted. A browser without `navigator.userActivation`
/// is asked anyway.
fn has_activation() -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    let activation = js_sys::Reflect::get(&window.navigator(), &"userActivation".into())
        .ok()
        .filter(|v| v.is_object());
    match activation {
        Some(a) => js_sys::Reflect::get(&a, &"isActive".into()).is_ok_and(|v| v.is_truthy()),
        None => true,
    }
}

/// Ask for the lock on the player's canvas. Newer browsers answer with a
/// promise that rejects when they refuse; the refusal is caught here so it
/// doesn't reach the console as an uncaught error.
fn request_lock() {
    let Some(canvas) =
        document().and_then(|d| d.get_element_by_id(super::web_startup::WEB_CANVAS_ID))
    else {
        return;
    };
    let Ok(request) = js_sys::Reflect::get(&canvas, &"requestPointerLock".into())
        .and_then(|f| f.dyn_into::<js_sys::Function>())
    else {
        return;
    };
    if let Ok(answer) = request.call0(&canvas) {
        if let Ok(promise) = answer.dyn_into::<js_sys::Promise>() {
            let refused: Closure<dyn FnMut(JsValue)> = Closure::new(|e: JsValue| {
                tracing::debug!("pointer lock refused: {e:?}");
            });
            let _ = promise.catch(&refused);
            refused.forget();
        }
    }
}

/// Let go of the pointer lock, if the page holds one. A browser without the
/// Pointer Lock API (iOS WebKit: Safari, and Chrome on iPad and iPhone)
/// has no `exitPointerLock`, and calling it there throws through the event
/// loop and freezes the game (Float#3), so it is looked up first, as
/// [`request_lock`] does.
pub(super) fn exit_lock() {
    let Some(document) = document() else { return };
    let Ok(exit) = js_sys::Reflect::get(&document, &"exitPointerLock".into())
        .and_then(|f| f.dyn_into::<js_sys::Function>())
    else {
        return;
    };
    if lock_held() {
        let _ = exit.call0(&document);
    }
}

/// A script's `quit_game()` on the web (#659): a page has no window to
/// close, so it lets go of full screen and goes back to its doorway, when
/// there is one. The page's `window.flintQuit` does both (`index.html`);
/// without it (a page of a game's own) full screen is left here. The
/// pointer lock is let go of before either, by the caller.
pub(super) fn quit() {
    let Some(window) = web_sys::window() else {
        return;
    };
    if let Ok(quit) = js_sys::Reflect::get(&window, &"flintQuit".into())
        .and_then(|f| f.dyn_into::<js_sys::Function>())
    {
        if let Err(e) = quit.call0(&window) {
            tracing::warn!("flintQuit: {e:?}");
        }
        return;
    }
    let Some(document) = document() else { return };
    // Looked up as `exitPointerLock` is: not every browser has it.
    let held = js_sys::Reflect::get(&document, &"fullscreenElement".into())
        .is_ok_and(|e| !e.is_null() && !e.is_undefined());
    if let (true, Ok(exit)) = (
        held,
        js_sys::Reflect::get(&document, &"exitFullscreen".into())
            .and_then(|f| f.dyn_into::<js_sys::Function>()),
    ) {
        let _ = exit.call0(&document);
    }
}

impl PlayerApp {
    /// At a resize: how the canvas's pixels compare with the CSS pixels
    /// times `devicePixelRatio` that winit puts touches in.
    pub(super) fn measure_touch_scale(&self, size: winit::dpi::PhysicalSize<u32>) {
        // A rotation moves the notch: the insets are measured here too.
        measure_safe_area();
        let dpr = self.window.as_ref().map_or(1.0, |w| w.scale_factor());
        let css = document()
            .and_then(|d| d.get_element_by_id(super::web_startup::WEB_CANVAS_ID))
            .map(|c| (c.client_width() as f64, c.client_height() as f64));
        let ratio = |px: u32, css: f64| {
            if css > 0.0 && px > 0 {
                px as f64 / (css * dpr)
            } else {
                1.0
            }
        };
        let scale = css.map_or((1.0, 1.0), |(w, h)| {
            (ratio(size.width, w), ratio(size.height, h))
        });
        TOUCH_SCALE.with(|s| s.set(scale));
    }

    /// A finger's winit position in the canvas's pixels.
    pub(super) fn touch_to_surface(&self, x: f64, y: f64) -> (f64, f64) {
        let (sx, sy) = TOUCH_SCALE.with(|s| s.get());
        (x * sx, y * sy)
    }

    /// Once a frame: follow the browser's pointer lock. Ask for it while a
    /// script wants the cursor and the page has a gesture to ask with;
    /// release the cursor when the browser has let go of a lock it held.
    pub(super) fn sync_pointer_lock(&mut self) {
        if BEGIN_REQUESTED.with(|b| b.replace(false)) {
            let sound = self.start_audio();
            tracing::info!(
                "[flint-web] begin: sound {}",
                if sound { "on" } else { "unavailable" }
            );
        }

        let held = lock_held();
        let was_held = std::mem::replace(&mut self.pointer_lock.held, held);
        if held {
            self.pointer_lock.requested_at = None;
            return;
        }
        if !self.focus.cursor_captured {
            return;
        }
        if was_held {
            // Escape, a tab switch or the browser's own reasons: what Escape
            // does on a desktop. The game's recapture asks again.
            self.release_cursor();
            return;
        }
        // A finger can't look with a locked pointer, and a phone would only
        // refuse the lock (or take it and hide nothing but a cursor).
        let touching = touch_first() || self.input.last_device() == InputDevice::Touch;
        let due = self
            .pointer_lock
            .requested_at
            .is_none_or(|t| now_ms() - t > RETRY_MS);
        if due && !touching && has_activation() {
            self.pointer_lock.requested_at = Some(now_ms());
            request_lock();
        }
    }
}
