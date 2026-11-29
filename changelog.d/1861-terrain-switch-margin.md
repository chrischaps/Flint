### A terrain chunk keeps its `lod_distance` level until the camera is clear of the switch (#1861)
**Package.** terrain
**What changed.** With `terrain.lod_distance` set, a chunk now holds the level it was last drawn at until the camera is 1/16 of `lod_distance` past the switch (10 m at 160), going out and coming back, so a camera resting on a switch distance no longer flips a chunk between two levels every frame. A still render has no last frame and draws the switches where they were. Measured at a skier's 25 m/s, the switch itself doesn't read at 1 m texels, so there is still no morph between levels; `tests/fixtures/scenes/terrain/lod_pops.py` measures a run of yours against the same run drawn whole. For render features, `CameraCx` gained `lod_scale`.
**What to do.** Nothing.
