### `flint check` reports a terrain recipe that doesn't parse once (#1840)
**Package.** terrain
**What changed.** A `.terrain.toml` named by a terrain's `spec` that isn't valid TOML is now reported once, as the terrain check's `bad-terrain-spec` error on the entity and its `spec` field. Since #1804 it also came back as a bare `toml-parse` on the recipe file. A recipe that no scene names is still reported once, as a `toml-parse`. A package's scene check calls `TableCheck::said_unparsed(path)` to say it has already reported a file that doesn't parse.
**What to do.** Nothing.
