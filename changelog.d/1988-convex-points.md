### A `convex` collider can be a hull of its own points: `collider.points` (#1988)
**Package.** physics
**What changed.** `collider.points = [[x, y, z], ...]` on a `shape = "convex"` collider is its hull, in the entity's metres before its scale, with no model to read; `collider.rotation`, `offset` and the world scale apply as to a model's points. Fewer than four points, or points that make no hull, give a box of `size` and a warning. A collider without `points` is unchanged.
**What to do.** Nothing.
