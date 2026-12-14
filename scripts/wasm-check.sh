#!/usr/bin/env bash
# Keep the web build honest (docs/design/web.md, epic #94).
#
# Builds flint-player and every workspace crate it links for
# wasm32-unknown-unknown, the way cargo check does, and denies the disallowed
# methods: the root clippy.toml's list (the vfs reads, #97; `as_float`, #685;
# the wgpu seams) plus scripts/wasm-clippy/wasm-only.toml's, the rules native
# clippy can't hold (Instant::now, SystemTime::now and their elapsed(), which
# panic on wasm32, #100; winit's cursor grab, Float#3). scripts/clippy-conf.sh
# puts the two together (#761). Every other clippy lint is off here; the
# native `cargo clippy` reads the root list alone.
#
#   scripts/wasm-check.sh        what CI's wasm job runs (.github/workflows/ci.yml)
#
# Runtime time calls use web_time (#100 ported the sites that predated
# this check); a std::time call there fails it.
set -euo pipefail

cd "$(dirname "$0")/.."
rustup target add wasm32-unknown-unknown >/dev/null 2>&1 || true

# The page runs on WebGPU alone, so the wasm links no wgpu-core: no second
# WebGPU (wgpu-core, wgpu-hal's GL backend, naga, glow) for a WebGL2 the page
# never starts. egui-wgpu 0.36's default features turned wgpu's `webgl` on and
# cost 0.73 MB of the gzipped wasm (#1526; docs/design/web.md, Size).
# Read whole, then grepped: `cargo tree | grep -q` under pipefail reads a
# match as none when grep stops before cargo is done writing (#2200)
web_tree=$(cargo tree -p flint-player --target wasm32-unknown-unknown -e normal --prefix none)
if grep -qE '^wgpu-core v' <<< "$web_tree"; then
    echo "error: the web player links wgpu-core (a WebGL2 backend, #1526). What turns it on:" >&2
    cargo tree -p flint-player --target wasm32-unknown-unknown -e features -i wgpu-core >&2 || true
    exit 1
fi

conf="${CARGO_TARGET_DIR:-$PWD/target}/wasm-clippy"
bash scripts/clippy-conf.sh --wasm "$conf"

CLIPPY_CONF_DIR="$conf" \
    cargo clippy --target wasm32-unknown-unknown -p flint-player --bins --lib \
    -- -A clippy::all -D clippy::disallowed_methods
