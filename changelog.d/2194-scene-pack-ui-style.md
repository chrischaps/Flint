### `flint bundle <scene>` packs the style file a UI document names; a missing one is `missing-file` (#2194)
**Package.** engine
**What changed.** A scene packed alone packed the `.ui.toml` its script's `load_ui` names but not the style file that layout's `[ui] style` names, so the pack's own check refused it (`bad-ui: ./ui/pause.style.toml is not in the file source`), the pause menu of every `flint init` template among them. The pack now follows the layout to its style file. `flint check` reports a style file that isn't there as `missing-file` on the layout, field `ui.style`, with the path it tried, where it was a `bad-ui` quoting the read error.
**What to do.** Nothing. A script or CI step that matched `bad-ui` for a missing style file matches `missing-file` now.
