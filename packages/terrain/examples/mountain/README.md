# The Mountain

The terrain package's example (#1826, epic #1818): one 2 km slope that shows
everything the backcountry epic gave the terrain at once, and that a
regression in any of them fails. It is also the slope a skiing prototype
starts from: copy the recipe.

![The Mountain from the top: the bowl and its apron, the glade, the forest](../../goldens/terrain-mountain.png)

From the top down, along -Z:

| | Where | Slope | What grows |
|---|---|---|---|
| **Headwall** | z 1024 to 700 | 45 degrees | granite, triplanar; ice and crust on its shoulders |
| **Bowl** | z 700 to 350 | 40, easing to 25 | powder, crust in wind-packed patches |
| **Apron** | z 350 to -250 | 17 to 19 | open powder: too steep for the forest, above the treeline |
| **Glade** | z -250 to -560 | 4 to 6 | open powder on a bench, a few pines where its rolls lift |
| **Forest** | z -560 to -1024 | 14 to 19 | about 2,300 pines, each with a trunk collider |

The profile is concave from the headwall to the glade, so from the top you
see all the way down it, as a skier dropping in does.

## Files

- `mountain.terrain.toml`: the recipe. 2049 x 2049 heights over 2048 m
  (1 m texels, 32 x 32 chunks of 64 quads), 1,000 m of relief. The shape is
  a stack of gradient falloffs, one a section of the fall line; the snow is
  four splat rules; the forest one `[[scatter]]` rule. Its comments say
  which layer makes what.
- `mountain.scene.toml`: the scene. One sun low on the left, auto
  exposure (#1891: `[post_process] auto_exposure = true`, `exposure = 3`
  the compensation that says it is snow, `exposure_max = 1` so the forest
  keeps its shade; it was a hand-tuned `exposure = 0.9`), `lod_distance = 160`.
- `scripts/flight.rhai`: the camera flown down the slope on a loop, 14 m
  over the snow at about 25 m/s, laid over `terrain_height` on the first
  frame (`set_camera_on_path`).
- `scripts/ball.rhai`: the red ball's log: when it reaches the glade
  (`ball_in_glade`) and which trunk stops it (`ball_hit_trunk`).
- `playtests/roll.input`: the playtest's checks; `playtests/roll_check.py`
  plays it twice, as CI does, and fails unless both pass with byte-identical
  reports.
- `peaks.terrain.toml`: the far ring (#1890), 32 km of mountains round
  the slope at 15.6 m texels, which the scene marks `far = true`: drawn as
  one mesh with a hole where the Mountain is, stitched to its border, and
  no one's ground (no collider, no forest, no shadow). A valley runs on
  down the fall line and a high range closes it 9 to 17 km from the top.
- `textures/`: the crust's colour and sastrugi normal map and the granite,
  which `make_crust.py` makes; the far ring's forest from afar, which
  `make_far.py` makes. Powder, its ripples and the ice are #1823's
  (`tests/fixtures/scenes/terrain/snow/`), the pine is #1825's
  (`tests/fixtures/scenes/models/pine.glb`), named by path.

## Run it

```bash
flint play packages/terrain/examples/mountain/mountain.scene.toml
flint render packages/terrain/examples/mountain/mountain.scene.toml -o mountain.png --no-grid
flint playtest packages/terrain/examples/mountain/mountain.scene.toml \
  --input-script packages/terrain/examples/mountain/playtests/roll.input --timeout 150
python3 packages/terrain/examples/mountain/playtests/roll_check.py --flint target/debug/flint
flint examples --dir packages/terrain/examples --check
flint goldens packages/terrain/goldens/terrain.goldens.toml --case terrain-mountain
```

The ball, 3 m across, is let go on the apron at z = 150. It reaches the
glade at 32.4 s and is stopped by `mountain__pines_261_91` at 66.6 s,
z = -635, 75 m into the forest; the playtest passes at 67.63 s, 4,059
frames, the same every run, and the same on a debug build as a release one
(CI's is debug: the pair of runs, each baking the recipe afresh, took 3
minutes there until #1839 and takes 84 s now, 10 s in release).
It is damped (`linear_damping = 0.06`) so it runs at a skier's 20 m/s down
the apron rather than a falling stone's, and swept (`ccd`) so no trunk is
thin enough to miss. Its size is the margin: a 1.2 m ball had a lane 2.4 m
wide through the trees and threaded the whole forest on a debug build.
Its authored height is 4 m over the snow: a dynamic body is made where the
scene puts it, so a ball authored inside the slope falls through it.

## The far ring

![The Mountain from its headwall: the forest below, and a valley running on to a snowy range on the horizon](../../goldens/terrain-far-ring.png)

From the headwall the range runs to the horizon (golden `terrain-far-ring`).
The ring is one draw of 628,536 triangles: its chunks take every sample
within 2 km of the Mountain (`lod_distance = 2000`), every second to 4 km,
every fourth to 8 and every eighth past, so a cell covers about the same
share of the screen near and far. It adds 0.25 ms of GPU time a frame at
1080p on the RTX laptop (`flint render --gpu-time 300` from the headwall,
three runs alternated with the scene less the ring: 0.745 to 0.99 ms). That
holds because the scene stops SSAO at 2 km (`ssao_max_distance = 2000`):
without it SSAO ran its full kernel on every pixel of snow where the sky
had been, 0.8 ms for nothing it could find (the ring then added 1.06 ms).

Its forest runs on past the Mountain's edges (#1944): the recipe's last rule
is the same pine, every one a card alone (no entity, collider or shadow),
placed off the slope out to the scene's `far_reach = 3000` on the heights
the ring draws, in clumps, thinned past 500 m. From the headwall its
22,445 cards add 0.085 ms (frame p50 1.655 to 1.740 ms, three runs
alternated with `far_reach = 0`; main's ring itself now reads 0.39 ms
against no ring, so 0.475 in all), and they are placed in about 0.2 s of
the load. Golden `terrain-far-forest` looks east from the glade, where the
slope's own pines run into the ring's.

![From the glade looking east: the Mountain's pines run to its edge and the far ring's carry on up the valley](../../goldens/terrain-far-forest.png)

## The frame time

The target is #1822's: 60 fps (16.7 ms) at the default quality, 1080p, on an
integrated GPU. Measured on the whole 80 s flight, release, vsync off, three
runs a GPU alternated, medians (a Legion laptop that other sessions were
building on, so the spread is wide: Intel's p50 ran 17.0 to 18.3 ms):

```bash
flint-player packages/terrain/examples/mountain/mountain.scene.toml --gpu Intel \
  --width 1920 --height 1080 --vsync off --exit-after 82 --perf-report out.json
```

| | Frame p50 | Frame mean | CPU work | GPU |
|---|---:|---:|---:|---:|
| Intel Graphics (integrated) | **17.2 ms** | 19.0 ms | 17.5 ms | 14.2 ms |
| RTX 5070 Laptop | **14.8 ms** | 15.2 ms | 14.8 ms | 2.0 ms |

It holds on the discrete GPU and misses the integrated one by about half a
millisecond at the median. Both are CPU-bound, and the CPU is the forest's:
the renderer's `sync` phase rebuilds every tree's draw items every frame
(7.9 ms of the 17.5, #1831), and 2,300 static trunk colliders cost physics
1.4 ms a frame with nothing near them moving. Since #1839 a still forest
costs a step about 10 us, and since #1962, with the static colliders kept
out of Rapier's broad phase, four balls rolling among 5,000 trunks about
30 us (`still_forest_cost`; 0.2 ms before); the table
above is from before. On the GPU, SSAO is
7.7 of the 14.2 ms. The draws are cheap: the pines draw as one instanced
batch, 271 draw calls a frame in all, 0.36 M triangles in the scene pass and
1.07 M in the shadows, with 2,048 chunk levels LOD-culled.
