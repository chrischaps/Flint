# Caves

> **Package:** `cave`, a feature package: a game has the `cave` component and the `cave` script module only when its `[packages]` lists `cave` (`flint package add cave`, then `flint build`; [Packages](packages.md)). It requires the `physics` package, where its wall stands.

A cave is carved out of solid rock by a recipe, a `*.cave.toml`: rooms,
the passages between them, the formations that hang and stand in them, and
the character of the rock. Nothing else is stored. At each load the recipe
becomes a signed distance field and the field becomes a mesh, the same
every time from its seed.

```toml
[entities.cavern]
[entities.cavern.cave]
recipe = "caves/grotto.cave.toml"
```

The cave stands where its recipe puts it, in world coordinates: the
entity's transform is not read. `solid = false` leaves it out of the
physics world; `friction` and `restitution` are its wall's.

## The recipe

Everything is rock but what the recipe opens. Rooms and passages are the
open space; where they overlap they join, rounded by `blend`.

```toml
[cave]
seed = 7            # every random choice comes from this
cell = 0.4          # metres a cell of the mesh: smaller is finer and slower
blend = 2.0         # metres over which rooms and passages round into each other
open_above = 4.0    # optional: above this height the rock ends (a mouth to the sky)
# collider_cell = 0.8   # the solid's cell; unset is twice `cell`

[rock]              # the wall's character
warp = 0.8          # metres the wall wanders
scale = 6.0         # metres across one wander
detail = 0.18       # metres of finer roughness
detail_scale = 1.4
strata = 0.22       # metres the bedding ledges stand out
strata_height = 1.7 # metres from one ledge to the next

[look]              # colours the rock shader mixes, linear
rock = [0.30, 0.27, 0.23]
bed = [0.16, 0.15, 0.15]
formation = [0.52, 0.47, 0.38]
silt = [0.36, 0.33, 0.27]
roughness = 0.82
grain = 0.55

[[room]]
name = "hall"
center = [0.0, -9.0, 0.0]
size = [11.0, 7.0, 10.0]     # half-extents of an ellipsoid
floor = -14.0                # optional: a flat floor at this height

[[passage]]
name = "crawl"
points = [[8.0, -10.0, 0.0], [19.0, -14.0, 4.0], [31.0, -18.0, 2.0]]
radius = 2.0                 # or radii = [2.8, 1.6, 2.4], one a point
squash = 0.4                 # under 1 is a low bedding plane, over 1 a tall rift

[[formations]]
in = "hall"                  # a room; or at = [x, y, z] and within = metres
kind = "stalactite"          # or "stalagmite", "column"
count = 60
length = [0.5, 3.0]
radius = [0.1, 0.35]

[[place]]                    # a name for scripts
name = "entrance"
position = [0.0, -1.0, 0.0]
```

A passage runs through its points as a smooth curve. A formation is
rooted where a ray from a random point in the room meets the wall, so a
stalactite hangs from the roof wherever the roof turned out to be.

## What the engine makes of it

At load the recipe becomes a signed distance field, and the field is
meshed by surface nets in chunks of 32 cells. The same bake feeds three
readers:

- **The renderer** draws each chunk with a rock shader of its own:
  bedding, mottling, flowstone on formations and silt on what faces up,
  all from world position, with no textures. It takes the scene's lights
  and shadows as any lit surface does, and casts shadows.
- **Physics** stands the wall as one static solid, met from the open side,
  meshed at twice the cell.
- **Scripts** ask the field itself.

## Scripts

The `cave` module is enabled in a scene that has a cave.

| Function | Returns |
|---|---|
| `cave_distance(x, y, z)` | Metres of open space to the nearest wall; negative inside the rock |
| `cave_normal(x, y, z)` | `#{x, y, z}`: the way from the nearest wall into the open |
| `cave_has_place(name)` | Whether the recipe names the place |
| `cave_place(name)` | `#{x, y, z}`: a room's middle, a passage's start (`<name>_end` its end) or a `[[place]]` |

`cave_distance` is exact enough to steer by, and costs a few dozen
operations, so a script can keep something out of the rock without a
physics body:

```rhai
let d = cave_distance(x, y, z);
if d < 0.5 {
    let n = cave_normal(x, y, z);
    x += n.x * (0.5 - d); y += n.y * (0.5 - d); z += n.z * (0.5 - d);
}
```

## Limits

A scene's first cave is the one scripts ask. The recipe is read at load:
saving it while the game runs does not rebake. There is one level of
detail.
