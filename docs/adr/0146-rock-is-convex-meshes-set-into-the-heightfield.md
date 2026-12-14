# ADR 0146: Rock is convex meshes set into the heightfield, the floor staying the heightfield's

Status: accepted, 2026-12-11 (#1988, a sub-issue of epic #1984).

## Context

A heightfield draws one height a sample. A cliff, a ledge's lip, a slot a
skier drops through and a fin of rock standing in the snow are all
vertical or overhanging, so on a heightfield they become a smear: a
45-to-80 degree slope a sample wide, its texture stretched down it, its
top edge rounded off by the bilinear surface. SkiMountain wants all four.

The issue named two ways and asked for a spike to choose between them:

1. **Rock meshes set along the terrain**, placed by the recipe as scatter
   places trees: pieces sunk into the snow and blended with it, with
   colliders, streaming with the tiles.
2. **A finer terrain insert**: a 0.25 m patch of heightfield stitched into
   a tile where the cliffs are.

## The spike

Measured or argued on the Cliffs example (`packages/terrain/examples/cliffs/`:
320 m at 0.5 m texels, a 150 m wall, a lip, a 75 m slot and two fins).

| | Rock meshes | A 0.25 m insert |
|---|---|---|
| Can draw a vertical face | yes, exactly | no: still one height a sample, so a face is a slope a quarter metre across |
| Can overhang (a lip, a roof) | yes, a piece is any convex solid | no |
| A crisp edge from 500 m | yes, a polygon edge is an edge at any distance | only while the patch's LOD holds its finest level |
| Draw cost | one mesh a rule, flat-shaded: 5 draws and 3,640 triangles for the example's 91 pieces, against its terrain's 100 draws and 819,200 | 16 times the samples under the patch, its own chunks, skirts to stitch every LOD level to the tile's |
| Collide | one static convex hull a piece (91 for the example), fixed bodies, which #1962 keeps out of the broad phase's sorting: the example's 10.6 s playtest (640 frames, two balls among the rock, the recipe baked first) runs in 1.2 s in a debug build | one more heightfield, finer: cheap, but it still can't stop a body sliding *up* a 0.25 m-wide face |
| Stream | with the tile, placed from the recipe like scatter | a second grid a tile, cut and stitched to the tile's border at four resolutions |
| The floor a skier stands on | the heightfield, untouched but for the carve | the patch, whose seam to the tile is a new place for a lip |

The insert loses on what the issue was for: it can't overhang and its
faces aren't faces. Its one win, a floor with no mesh joint, the meshes
keep too, because they never draw the floor.

## Decision

1. **Rock is convex meshes placed by the recipe** (`flint_terrain::rock`).
   A `[[rock]]` rule names a line (`points`, a `line` falloff's) and a
   `side`: `left`/`right` a wall facing the line, `both` a slot between
   two, `fin` a blade astride it. Pieces of about `piece` metres are cut
   along it, each a box cut by planes: the top tilted, a recess above
   `straight`, chamfers and two fractures, so no two are alike and every
   piece is convex. Each piece's draws are seeded by the terrain's seed,
   the rule's name and the piece's index, so a piece is the same every
   load and another rule moves none of them.
2. **The floor stays the heightfield's; rock is only walls.** This is the
   issue's mitigation for a lip at the mesh joint. The face a skier meets
   is one plane from its foot to `straight` metres up, across every joint
   between pieces (their faces lie on the line's offset, and the end
   chamfers start above it), so sliding along it meets nothing to catch
   on. Pieces are cut a segment of the line at a time, never as a chord
   across a bend: a chord sat 2 cm behind the line and the next piece's
   end stood proud of it, which kicked the example's traversing ball
   2.45 m/s off the face and 0.17 m up. Where the line turns into the rock
   the end pieces either side are trimmed to each other's face (a plane
   more on each, so still convex): a crease, never a step. Measured: the
   ball traversing the wall's foot at 13.8 m/s, pressed into it, is at
   most 0.016 m off the snow (on the open bench 0.001); the snow banked at
   the foot runs on level into the rock for a cell and a half, where it
   dropped 0.4 m at the face at first and threw the ball 0.17 m. So the
   heightfield is carved under the rock (lowered to just under a piece's
   top, and within a cell and a half of a face to the bank's height
   there, so a hillside behind never rises through the face) and banked
   in front of it (`bank`, easing out over `bank_width`). The carve is a
   pure function of a point and its height, so every tile of a range
   carves its samples, its neighbours' ring too, as the next does.
3. **A slot measures what it says.** Each face is exactly `offset` from
   its segment of the line; the faces are trimmed to each other on the
   inside of a bend, and never nearer on its outside. A slot with `offset = 3.5` measures 6.999
   to 7.001 m between its colliders at all 28 places the example's gauge
   casts across it.
4. **Colliders are convex hulls of the pieces' own points.** The physics
   package's `collider` gains `points` (a `convex` collider's hull, inline),
   so a piece's collider needs no model or mesh hand-over and stands the
   same in every host: `flint playtest` with no renderer, `flint render`,
   `flint play`. Fixed bodies, so the broad phase holds them outside its
   sorting (#1962).
5. **One mesh a rule, no impostors.** A rule's pieces are one runtime mesh
   (flat faces, vertex colour with snow on the faces that look up),
   uploaded at the bind. Rock is a few hundred pieces, not fifty thousand
   trees: the example draws 5 rule meshes of 3,640 triangles in all, less
   than half of one of its terrain's 64 x 64 chunks (8,192). Impostors and
   distance LOD are left until a scene's rock costs something measured.
6. **Rock is placed after the bake, as scatter is.** It doesn't change
   `BakeKey`, and `flint gen`'s heightmap is the land before rock. Every
   path that makes a terrain (`made_from`: the bind, the ground read, the
   watch's rebake) places and carves it, so the window and the headless
   playtest stand on the same ground.

## Consequences

- A terrain that streams has no rock yet: its tiles are made on a worker
  and their children adopted as trees (`Forest::adopt`), so rock pieces
  would be taken for trees. It warns. Filed as a follow-up naming #1984.
- Scatter doesn't know where the rock is: a tree can stand inside a wall.
  Filed as a follow-up.
- The faces are flat-shaded, coloured by vertex, with no texture. That
  reads as rock from a skier's height and from 500 m (the renders in the
  PR). A triplanar rock material is a later look.
- A rule's line is in map coordinates, so the recipe author places rock
  exactly where a `line` falloff carves its gully: the two share points.

## As built (#2281)

The later look the consequences name: rock textured and shaped so it reads
as rock, with no change to the decision. Each face is laid with a tiling
texture of bedded stone and its normal map (`flint_pixels::rock`), in its
own plane's coordinates, a standing face unrolled along its level line so a
bed is one world height in every rule: on a flat face that is what a
triplanar blend would draw, with no shader change (an unexecuted branch has
moved golden pixels, #879). Snow is geometry on the faces that look up,
clipped where its share runs out; alpha cut against a texture drew it as
square tiles. A piece's length varies, it breaks in three or four
fractures, and runs of a band's pieces carry a roof: a convex piece of its
own over the face, at least 1.5 m above `straight`, so the face is still
one plane to `straight` and every piece convex. Decision 5's cost is now 5
meshes of 17,672 triangles for the example's 99 pieces (13,532 of them
snow), about two of its terrain's 64 x 64 chunks (8,192 each): the scene
pass 0.503 to 0.523 ms at 1080p (RTX 5070 Laptop).
