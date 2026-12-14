# Cliffs

Rock a heightfield can't draw (#1988, epic #1984): a wall, a ledge's lip,
a slot and fins, each placed by the recipe's `[[rock]]` and set into the
snow. A heightfield holds one height a sample, so a cliff on it is a
smeared slope a sample wide; here the rock is convex meshes standing on
the heightfield, which stays the floor. ADR 0146 has the choice and why.

From the top down, along -Z (the terrain is 320 m square, a sample every
half metre, its corner at (-160, 0, -160)):

| | Rule | Where | What it is |
|---|---|---|---|
| **Wall** | `wall` | 150 m along z = 16 | a rock band over the bench, 10 to 15 m high, its face one plane to 2.5 m up, snow banked 0.4 m at its foot |
| **Bench** | | z -10 to 16 | the shelf a skier traverses, all but level |
| **Lip** | `lip` (`from = "line"`, `height = 0`) | 150 m along z = -10 | rock flush with the bench's edge, its far side the cliff down the drop |
| **Slot** | `slot` (`side = "both"`, `offset = 3.5`) | x = 0, z -46 to -122 | 7 m between two walls, down the fall line |
| **Fins** | `fin_west`, `fin_east` (`side = "fin"`) | x = -61 and 64 | blades 2 and 2.4 m thick, alone in the snow |

99 pieces in all (8 of them roofs over the wall), drawn as 5 meshes (one a
rule) of 17,672 triangles: 4,140 of rock (91 pieces were 3,640 before
#2281) and 13,532 of the snow on its ledges, each ledge cut in 0.75 m cells
so the snow's edge is ragged. The rock is textured with bedded stone and a
normal map made on the CPU at the load (#2281), its beds at the same heights
in every rule.

## Files

- `cliffs.terrain.toml`: the recipe. The shape is gradient falloffs, one a
  section of the fall line; the steep snow round the rock is ice; the rock
  is five `[[rock]]` rules, whose comments say what each key does here.
- `cliffs.scene.toml`: the scene. A skier's eye on the bench looking west
  along the wall's foot; the sun low from the east, raking across the face.
- `scripts/gauge.rhai`: rays across the slot, wall to wall, at a skier's
  height every 2.5 m down it (`slot_measured`).
- `scripts/traverse.rhai`: two balls driven west along the bench: the red
  one pressed into the wall's foot all the way, the blue one 6 m out on
  the open snow, what the snow alone does at that speed
  (`traverse_done`, `open_traverse_done`).
- `playtests/cliffs.input`: the playtest's checks; `playtests/cliffs_check.py`
  plays it twice, as CI does, and fails unless both pass with byte-identical
  reports; then plays it twice again on the Cliffs as a range that streams
  (#2279: the recipe with `tiles = 2`, the terrain four tiles each with a
  `load_radius`, written into a scratch project), and fails unless the
  streamed slot reads as the whole Cliffs' to the bit.

## Run it

```bash
flint play packages/terrain/examples/cliffs/cliffs.scene.toml
flint render packages/terrain/examples/cliffs/cliffs.scene.toml -o cliffs.png --no-grid
flint render packages/terrain/examples/cliffs/cliffs.scene.toml -o cliffs_500m.png --no-grid \
  --target 0,45,-20 --distance 500 --pitch 35 --yaw 200
flint playtest packages/terrain/examples/cliffs/cliffs.scene.toml \
  --input-script packages/terrain/examples/cliffs/playtests/cliffs.input --timeout 60
python3 packages/terrain/examples/cliffs/playtests/cliffs_check.py --flint target/debug/flint
```

## The numbers

Measured on 2026-12-11, the traverse again on 2026-12-12 (Windows):

- **The slot** is 6.999 to 7.001 m between its colliders at all 28 places
  the gauge measures, 1.2 m over the snow.
- **The traverse**: the red ball runs the wall's foot at 13.8 m/s, pressed
  into it with 260 N, along 17 of its pieces, and is at most 0.016 m off the
  snow (the blue ball on the open bench: 0.001). It rises at most 0.25 m/s,
  which is it climbing back up the bank after drifting off the face (the
  blue ball: 0.11). Before #2281 varied the pieces' lengths it passed 15
  and rose 0.36 m/s.
- **The look's cost** (#2281; release, RTX 5070 Laptop, Vulkan, 1080p,
  `--gpu-time 300` from the scene's camera, three runs alternated with the
  untextured rock): the scene pass 0.503 to 0.523 ms at p50, the frame 2.34
  to 2.49 ms at best, inside the runs' spread. Its textures take 0.14 s of
  the first load (rows on every core; the web makes them in turn).
- Before the fixes it was 0.17 m off the snow and rising 1.9 m/s: the bank
  dropped 0.4 m at the face, since the ground inside the rock wasn't
  banked, and a piece cut as a chord across the line's bend sat 2 cm
  behind the next, whose end kicked the ball 2.45 m/s off the face.
- The whole playtest (10.6 s, 640 frames, the recipe baked first) runs in
  1.2 s.
- **As a streamed range** (#2279, 2026-12-12): cut 2 x 2, the same 91
  pieces stand in the same places (the slot's two walls on two tiles), the
  slot reads 6.999 to 7.001 m at the same 28 places to the bit, and the
  traverse runs along 15 pieces across the tiles' border, 0.016 m off the
  snow (rising 0.359 m/s against 0.356). From 500 m with every tile out the
  rock stands on the stand-ins: the still differs from the whole Cliffs'
  only where the stand-ins' coarser ground meets the rock's foot.
