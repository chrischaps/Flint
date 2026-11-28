### `flint playtest` stands the player on a scene's `terrain` (#1343)
**Package.** terrain
**What changed.** A playtest without `--render` binds no renderer, so a scene's terrain built no ground there and its player fell through it, with `terrain_height()` answering 0. The terrain package now registers a ground reader (`Registry::ground_reader`, the kernel's new point beside `scene_binder`), which makes the same ground with no GPU, so a playtest's heightfield and `terrain_height()` match `flint play`'s: a player dropped on a hill lands where the window stands it.
**What to do.** Nothing. A playtest that passed with its player under the terrain now sees it on top; a check written around the fall needs the real height.
