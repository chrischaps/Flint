//! The stock web launcher: every package this build has, then the page
//! (`flint_player::web_host`, #2197, where the page and its query string
//! are described). `flint build --web` writes a launcher of its own for a
//! game whose packages aren't all the engine's, which ends the same way.
//!
//! Build and serve from `crates/flint-player`:
//!   trunk serve            # http://127.0.0.1:8080
//!   trunk build --release  # dist/, wasm-opt -Oz applied

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!("flint-web is the browser entry; run `trunk serve` in crates/flint-player");
}

#[cfg(target_arch = "wasm32")]
fn main() {
    // The launcher (ADR 0137 decision 5, #1552): every package this build
    // has, as the desktop player's stock list
    flint_player::packages::launch(&flint_player::packages::stock());
    flint_player::web_host::run();
}
