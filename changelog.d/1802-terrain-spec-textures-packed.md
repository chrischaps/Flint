### A terrain spec's layer textures are checked and packed (#1802)
**Package.** engine
**What changed.** `flint check` and `flint bundle` read a `.terrain.toml` for the files it names, as they read particle effects and glyph sets. A `[textures.layers.*] path` is looked for from the spec's own folder, as the renderer finds it. One that isn't there is a `missing-file` on the spec, and `flint bundle <scene>` now packs a terrain's layer textures, so the island isn't untextured in the browser.
**What to do.** Nothing, unless `flint check` now names a layer texture that is missing: fix its `path`.
