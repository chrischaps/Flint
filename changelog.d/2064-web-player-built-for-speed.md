### The web player is built for speed, not size (#2064)
**Package.** engine
**What changed.** The `web-release` profile is `opt-level = 3`, with `wasm-opt -O3`. It was `opt-level = "z"` with only a list of hot crates at 3, and physics wasn't on it: Flint Kart's physics step in Chrome went from about 12 ms to 1.7. The player's `.wasm` is 1.8 MB larger gzipped (6.6 to 8.5 MB). Desktop builds are the same.
**What to do.** Nothing. A game that would rather have the bytes can put crates back to `z` in its own engine's `Cargo.toml`: `[profile.web-release.package.<crate>] opt-level = "z"`.
