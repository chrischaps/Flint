//! A phone's tilt in a browser (#2404): `deviceorientation`, read into
//! the tilt every `tilt` binding and `tilt_roll()` reads
//! ([`flint_runtime::tilt`]).
//!
//! The page listens from the Begin tap ([`begin`], called from
//! `web_page::begin`), not before:
//!
//! - **iOS asks first.** Safari gives no readings until
//!   `DeviceOrientationEvent.requestPermission()` resolves `"granted"`, and
//!   it shows its prompt only when asked from a user gesture: the Begin tap
//!   is the page's one. A refusal (or a browser that throws) leaves the
//!   tilt at rest and the game playable: `tilt_available()` stays false.
//!   Android's Chrome and desktop browsers have no such call and give
//!   readings to any listener.
//! - **Begin is the rest.** Nobody holds a phone level, so the first
//!   reading after Begin is the neutral the tilt is measured from
//!   ([`flint_runtime::InputState::tilt_recenter`]).
//! - **Only over HTTPS**, in a page and in any frame around it: a browser
//!   gives no orientation to an insecure page, and an `<iframe>` needs
//!   `allow="accelerometer; gyroscope"` (and on iOS `allow` for
//!   motion too) for the player inside it to get any. A page served from
//!   `python -m http.server` on a LAN address shows no tilt at all.
//!
//! Each reading is turned to gravity in the screen's frame as it lands,
//! with the screen's angle at that moment (`screen.orientation.angle`, or
//! `window.orientation` on an older Safari), so landscape either way round
//! leans the same way and a rotation of the screen mid-game is followed.
//! The player takes the latest once a frame ([`drain`]).

use flint_runtime::InputState;
use std::cell::Cell;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

thread_local! {
    /// The latest reading, as gravity in the screen's frame, not yet taken.
    static LATEST: Cell<Option<[f32; 3]>> = const { Cell::new(None) };
    /// Begin asked for the next reading to be the rest.
    static RECENTER: Cell<bool> = const { Cell::new(false) };
    /// The listener is on the window.
    static LISTENING: Cell<bool> = const { Cell::new(false) };
}

/// The Begin tap: ask iOS for motion where it must be asked, and listen.
/// Call it inside the tap's handler, as `requestPermission` needs.
pub(super) fn begin() {
    RECENTER.with(|r| r.set(true));
    let Some(window) = web_sys::window() else {
        return;
    };
    let event_class = js_sys::Reflect::get(&window, &"DeviceOrientationEvent".into())
        .unwrap_or(JsValue::UNDEFINED);
    if event_class.is_undefined() {
        // No orientation in this browser at all
        return;
    }
    let ask = js_sys::Reflect::get(&event_class, &"requestPermission".into())
        .ok()
        .and_then(|f| f.dyn_into::<js_sys::Function>().ok());
    let Some(ask) = ask else {
        // Android, desktops: nothing to ask
        listen();
        return;
    };
    let promise = match ask.call0(&event_class) {
        Ok(p) => js_sys::Promise::from(p),
        Err(e) => {
            say(&format!(
                "tilt: motion access couldn't be asked for ({e:?}); tilt stays at rest"
            ));
            return;
        }
    };
    wasm_bindgen_futures::spawn_local(async move {
        match wasm_bindgen_futures::JsFuture::from(promise).await {
            Ok(answer) if answer.as_string().as_deref() == Some("granted") => listen(),
            Ok(answer) => say(&format!(
                "tilt: motion access {}; tilt stays at rest",
                answer.as_string().unwrap_or_else(|| "refused".into())
            )),
            Err(e) => say(&format!(
                "tilt: motion access refused ({e:?}); tilt stays at rest"
            )),
        }
    });
}

fn say(line: &str) {
    web_sys::console::info_1(&format!("[flint-web] {line}").into());
}

/// Put the listener on the window, once.
fn listen() {
    if LISTENING.with(|l| l.replace(true)) {
        return;
    }
    let Some(window) = web_sys::window() else {
        return;
    };
    let on_reading = Closure::<dyn FnMut(JsValue)>::new(move |event: JsValue| {
        let number = |name: &str| {
            js_sys::Reflect::get(&event, &name.into())
                .ok()
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite())
        };
        // A desktop with no sensor fires once with nulls
        let (Some(beta), Some(gamma)) = (number("beta"), number("gamma")) else {
            return;
        };
        let alpha = number("alpha").unwrap_or(0.0);
        let gravity = flint_runtime::tilt::screen_gravity(alpha, beta, gamma, screen_angle());
        LATEST.with(|l| l.set(Some(gravity)));
    });
    let _ = window
        .add_event_listener_with_callback("deviceorientation", on_reading.as_ref().unchecked_ref());
    on_reading.forget();
    say("tilt: listening for the device's orientation");
}

/// How far the picture is turned counterclockwise from the device's
/// natural way up, degrees: `screen.orientation.angle`, else the older
/// `window.orientation` (where -90 is 270), else 0.
fn screen_angle() -> f64 {
    let Some(window) = web_sys::window() else {
        return 0.0;
    };
    let get = |target: &JsValue, key: &str| js_sys::Reflect::get(target, &key.into()).ok();
    let modern = get(&window, "screen")
        .and_then(|screen| get(&screen, "orientation"))
        .filter(|o| !o.is_undefined() && !o.is_null())
        .and_then(|orientation| get(&orientation, "angle"))
        .and_then(|a| a.as_f64());
    let angle = modern
        .or_else(|| get(&window, "orientation").and_then(|a| a.as_f64()))
        .unwrap_or(0.0);
    angle.rem_euclid(360.0)
}

/// Once a frame: the latest reading into `input`, then the rest Begin
/// asked for (so Begin's rest is the first reading after it).
pub(super) fn drain(input: &mut InputState) {
    if let Some(gravity) = LATEST.with(|l| l.take()) {
        input.process_device_gravity(gravity);
    }
    if RECENTER.with(|r| r.replace(false)) {
        input.tilt_recenter();
    }
}
