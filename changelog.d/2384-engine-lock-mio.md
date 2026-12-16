### A game package can use tokio's sockets in `flint build` (#2384)
**Package.** engine
**What changed.** The engine's `Cargo.lock` holds `mio` at 1.2.6, not 1.1.1, so a game package whose crate has `tokio = { version = "1", features = ["net"] }` builds into the game's player. When a game package's dependency wants a newer version of a crate the engine's lock holds back, `flint build` now says so above cargo's error: which crate, which package brings it, what holds it in the lock, and that the lock is the engine's to move (`cargo update -p <crate>` in the engine).
**What to do.** Nothing. A game with the engine as a subtree gets the new lock with its next `git subtree pull`.
