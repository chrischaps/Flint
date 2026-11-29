# ADR 0142: Grass is tufts of real blades, thinned by distance at a steady width on screen, with one list of keys from natural to toon

Status: accepted, 2026-11-28 (#1788). Chris asked for the change the same
day: the grass "looks big and chunky and triangular", "seems to still be
drawing at far distances where it kind of looks like noise", is probably
not cheap, and should read as grass anywhere from natural to heavily
stylized.
Builds on [ADR 0089](0089-compute-grass-on-mesh-ground.md) (the grid of
cells and the dispatch window), [ADR 0092](0092-grass-culled-to-view-drawn-indirect.md)
(the view cull and the indirect draw) and
[ADR 0098](0098-grass-stands-on-blended-heights.md) (where a root stands).
None of those change: this record replaces what a cell grows, how many
cells grow at a distance, and how the blades are lit.

## Context

Before this an instance was three crossed quads, cut with `discard` to a
straight spike: a cone. Every cell within `max_distance` grew one at full
density, and past `fade_start` they were dropped at random. Measured and
seen on `tests/fixtures/scenes/terrain_grass.scene.toml` (RTX 4070, Vulkan,
1080p, debug build):

- Close up the field was rows of dark cones with the ground between them.
- Far off a blade was under a pixel wide, so the field broke into noise,
  and ended at a line.
- The sun was read as `-direction`, the side away from the light (#1387),
  so with the sun above the horizon a blade got no direct light at all.
  Scenes had been given very bright greens to make up for it.
- Wind was one sine a blade on a random phase: a shimmer, never a gust.
- The keys were listed by hand in six places (the config's fields, their
  defaults, the component reader, two schemas, the live list and the F4
  panel), so a new key was six edits.

## Decisions

### 1. An instance is a tuft; a blade is triangles

A cell grows a **tuft**: `blades` (1 to 8, default 4) slim blades fanned
from one root on a sunflower spiral, `spread` of the way to the next tuft.
`density` stays what it was, instances a square metre, so a scene's density
still fills its ground.

A blade is a strip of 7 triangles (4 rows of two vertices and a tip),
never an alpha-cut quad. The shared mesh holds 8 blades one after another
and the draw's index count picks how many a tuft has, so `blades` costs no
buffer. A vertex carries only (side, height along the blade, blade number);
the vertex shader makes the blade from those and the tuft:

- It is an **arc** in the upright plane it leans in: tilted `tilt` where it
  leaves the ground and turned `turn` more by its tip. Its lean, the wind,
  the wooze's comb and a passing foot are summed as one bend vector, and
  the arc is made from that, so a blade keeps its length however it is
  bent and its face normal is exact. `blade_curve` shares the bend between
  the tilt (0, a straight spike) and the turn (1, upright then curling).
- Its width follows `blade_taper`: parallel sides with a blunt tip (0) to a
  straight taper (1).
- Its width axis turns 30% toward the camera, so a blade seen edge-on is
  still there, and is never under about 1.2 pixels (`pixel_size`).

### 2. Tufts thin as one over the distance, and widen by as much

Past `lod_distance` the share of tufts kept is `lod_distance / distance`
(`GrassConfig::lod_keep`, `LOD_FALLOFF` = 1), and each one left is drawn
`1 / share` wider and spread over the room the others left. Two things
follow from the exponent being 1:

- **The cover holds.** Tufts times width is constant, so the field is as
  full at 60 m as at 6.
- **A blade's width on screen is constant past `lod_distance`.** It never
  shrinks under a pixel into noise and never swells into a paddle. The
  first cut used an exponent of 1.3 and a second widening for blades folded
  away in the vertex shader; at 40 m a blade was 6.5 times its width and
  the field read as scattered fat sprigs.

Which tufts go is a **rank each cell keeps for good**: its x and z bits
interleaved and read backwards, plus a tenth of its own hash. Whatever
share is kept is then spread evenly (a quarter is every other cell each
way). A random rank left holes and clumps. A tuft grows in over the last
30% of its share and sinks into the ground from `fade_start` to
`max_distance`, so nothing pops and the field has no edge. The buffer's
capacity (`instance_capacity`) is the integral of the share over the disc.

### 3. The cost is triangles, so shadows draw fewer of them

Measured, not assumed: collapsing every shadow blade to a point left the
shadow pass's time where it was (0.452 against 0.462 ms), a flat fragment
shader took 0.03 ms off the scene pass, and removing the gust noise took
nothing. The time follows the triangle count and the pixels covered. So:

- The shadow cascades draw from **their own index buffer and their own
  indirect arguments** (`GrassDrawArgsPair`): every other blade of a tuft,
  one triangle each, widened to match. Folding blades away in the vertex
  shader was removed: it saved nothing.
- Grass casts only out to `shadow_distance` from the camera, into the
  nearest cascade and the next only when that reach passes the first
  split, and into none at 0.

| View (1080p) | Tufts before, after | Grass + Shadows + Scene before | after |
|---|---|---|---|
| The fixture's own (density 24, 40 m) | 23,935, 12,310 | 0.551 ms | 0.549 ms |
| From 45 m back | 19,662, 8,161 | 0.482 ms | 0.435 ms |
| From 45 m back, density 40, reach 80 m | 81,920, 27,816 | 0.963 ms | 0.758 ms |

Each is the median of five runs, before and after alternated. The same
frames with the grass off cost 0.275 and 0.264 ms, so the grass itself
went 0.28 to 0.27 ms, 0.22 to 0.17 ms and 0.70 to 0.49 ms. The
shadow passes' share fell to about a tenth of what it was; the scene pass
costs more than before (0.38 against 0.28 ms on the first view), because
the field now covers the ground the spikes left bare. At 4K, where fill
rules, the two are level (1.20 against 1.27 ms, minima of 5 on a GPU other
work was using).

### 4. The field is lit as the ground it grows from

The sun is read from the side it shines from (#1387) and over PI, as the
ground's Lambert is, so grass and ground are as bright as each other and a
scene picks greens near its ground's. A tuft carries the ground's slope
under it, so `soft_shading` can light the field as its ground lies (1) or
each blade on its own rounded face (0); far off it is always the ground,
since a face a pixel wide glitters. Roots are darker (`root_shade`), the
sun glows through a blade from behind (`translucency`) and glints off a
face (`gloss`), and `color_bands` cuts colour and light into flat steps.
Shadows are the scene's own `shadow_factor`, all cascades.

Wind is noise carried downwind: gusts cross the field as waves
`gust_size` apart, and a blade leans with its neighbours.

### 5. One list of keys, and presets over it

Every key is one line of `grass_keys!` in `flint-geometry/src/grass.rs`:
field, default, range, label, help. `GRASS_KEYS` is that list as data. The
component reader, a `.terrain.toml`'s `[grass]`, the terrain package's
live fields and the F4 panel walk it, and tests hold both schemas to it. A
new key is its line, its uniform and its WGSL.

`grass.preset` (`meadow`, `lawn`, `wild`, `tufts`, `toon`) is a bundle of
those keys. It is laid first and every key written beside it wins, so it is
where a field starts and never a lock. Laying one puts every look key back
to its default first, so one preset never shows through another; where the
grass grows, its reach, its colours, the wind's direction, what bends it
and its wooze stay. For that to work no grass field in either schema
carries a `default`: the loader writes a schema default into the
component, where it would beat the preset (the third time this has been
met: #1035, #1051, #1697).

## Consequences

- **A scene written for the old grass wants two lines changed.**
  `grass.blade_width` is now one blade's width: 0.08 to 0.2, sized for a
  three-plane tuft, is a paddle; about a third of it, or the key left out
  (0.03), is a blade. And colours picked bright to make up for the missing
  sun are now pale: a natural green is near `[0.05, 0.16, 0.03]` at the
  root and `[0.17, 0.4, 0.08]` at the tip, the new defaults. This repo's
  fixture scenes were retuned so; flint-examples and each game need the
  same pass.
- Nine stylize goldens moved and were re-blessed; `watercolor-entities` and
  `watercolor-papers` have WARP variants to bless from CI's artifact.
- The partition that would let far tufts draw a 3-triangle blade and near
  ones 7 (two buckets filled from the buffer's two ends, the near draw
  indexing backwards) was designed and not built: the scene pass is the
  place it would pay, about 45% of the grass's triangles on a long view.
- #1742 (the grass package) moves these files; nothing here adds an edge
  it has to cut. The renderer still links no terrain crate: `GrassConfig`
  is flint-geometry's.
