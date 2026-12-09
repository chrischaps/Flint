### A terrain layer's `layerN_roughness` and `layerN_triplanar` change while the game runs (#1856)
**Package.** terrain
**What changed.** A script's `set_field` or `tween` on a terrain's `layerN_roughness` or `layerN_triplanar` now reaches the next frame drawn, as `roughness` already did. Before, these keys were read only when the scene loaded. `terrain_live_fields()` now lists all eight. The first surface a script gives a plain terrain switches it to the layered shader. A terrain whose four surfaces are all plain again draws through the plain shader. `layerN_normal` is still read only at load. Scenes nothing changes at run time draw exactly as before.
**What to do.** Nothing. To make snow ice over, tween the ice layer: `tween(slope, "terrain.layer1_roughness", 0.12, 60.0)`.
