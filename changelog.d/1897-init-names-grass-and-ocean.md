### A new game's `flint.toml`, `CLAUDE.md` and `AGENTS.md` name `grass` and `ocean` among the standard packages (#1897)
**Package.** engine
**What changed.** `flint init` writes all fourteen standard packages into the comment above `[packages]` and into the guides' package lists, `grass` and `ocean` among them, and says the 2d template writes eight `= false` lines (it always did). A test now holds each list to the engine's package manifests, so a new standard package can't be left out of them. A project made before this keeps its old text.
**What to do.** Nothing. To take grass or the sea out of an older game, add `grass = false` or `ocean = false` under `[packages]` and run `flint build`.
