### A render feature says what a replay draws fresh: `RenderFeature::fresh_only` (#1882)
**Package.** engine
**What changed.** A capture's `replay.fresh_only` notes (what a replay can't draw as captured) now come from the render features as well as the core: the grass package writes `grass_ground: mask repaints since load (update_grass_mask)` and the terrain package `terrain: runtime edits since load`, word for word what the renderer wrote when it named those components itself. A capture's manifest and `flint frame replay` read as before.
**What to do.** Nothing. A game's own render feature implements `RenderFeature::fresh_only(&self, world) -> Vec<String>` (every method is required): `Vec::new()` when a replay draws all of it as captured.
