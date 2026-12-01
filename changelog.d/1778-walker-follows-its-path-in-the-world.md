### `move_along_path` walks a parented entity in the world, so a child of a moved or turned entity follows its path (#1778)
**Package.** physics
**What changed.** `move_along_path(id, path, speed)` reads where the entity stands in the world (its parent chain applied) and writes its new place back in its parent's frame. A path from `find_path` is in world space, and before this the walk read and wrote the entity's local `transform.position` as if it were a world point, so a child of a moved or turned entity started from the wrong place and walked off. An entity with no parent walks exactly as before. The step's `x`, `y`, `z` are world space.
**What to do.** Nothing. A walker you took out of its parent, or placed in world space, to work around this can go back under its parent.
