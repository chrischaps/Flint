### Grass a game grows at run time (`GrassFeature::set_grass_ground`) bends round the camera again (#1864)
**Package.** grass
**What changed.** The grass package's subsystem is built for every scene, not only one with a `grass_ground`, a `terrain` or grass already grown, and lends the camera as the grass's bender on each frame the renderer holds grass. Grass a `PlayerExtension` grows on its own ground after the scene starts (in its update, say) parts as the camera passes, as it did before #1742; a frame with no grass lends nothing.
**What to do.** Nothing.
