### `collider.model` can name a procgen spec that nothing draws (#1768)
**Package.** physics
**What changed.** A `mesh` or `convex` collider whose `model` names a procgen spec (its `[meta] name`) gets that spec's triangles, even when no `model.asset` names the spec. The player's procgen pass makes it for the collider alone, at load or on the deferred queue, and nothing draws it. `flint check` and `flint validate` find the spec as they do for `model.asset`. Before this, the spec was never made: the collider became a box of `size`, and the check reported `missing-asset`.
**What to do.** Nothing. A game that bakes a collider spec to a GLB with `flint gen` only so that `collider.model` can find it can drop the GLB and name the spec instead.
