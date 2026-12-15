### `flint bundle` no longer wants a `ui/pause.ui.toml` from every game (#2358)
**Package.** engine
**What changed.** The engine's menu helper, `scripts/lib/menu.rhai`, showed `load_ui("ui/pause.ui.toml")` in its header comment. `flint bundle` reads file names out of every packed script, comments too, so a game with no file of that name was refused with `missing-file` on the engine's script. The example names no file now.
**What to do.** Nothing. A game that kept an unused `ui/pause.ui.toml` only to get past the bundler can delete it.
