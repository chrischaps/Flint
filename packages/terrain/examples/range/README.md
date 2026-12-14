# The Range

The terrain package's example at the game's scale (#1893, epic #1887): 6 km
of mountain, streamed, to the horizon, held to 60 fps. Each piece the epic
built is tested alone; the Range proves they work together, and a
regression in any of them fails here. The Mountain (`../mountain/`, #1826)
did this for one slope.

![The Range from its ridge: the west face and its forest below, the valley, and the far ring's ridges to the horizon](../../goldens/terrain-range-ridge.png)

From north (+Z) to south, over nine 2048 m tiles of one recipe:

| | Where | Height | What it is |
|---|---|---|---|
| **Crest** | z 3072 to 2400 | 1,300 to 1,650 m | the range's top, three summits along it, rock and ice under it |
| **Bowls** | z 2400 to 700 | 450 to 1,300 m | two cirques, west and east, their headwalls 800 m over floors of powder; a spur between them |
| **Faces** | z 700 to -1500 | 450 down to 80 m | the long open slopes below each bowl, rolling, the forest climbing them from below |
| **Valley** | z -1500 to -2400 | 20 to 120 m | a flat of snow along the south, east to west; its slopes the forest |
| **Far side** | z -2400 to -3072 | to 500 m | the valley's south wall, rising on into the far ring |

The forest is two `[[scatter]]` rules over the same ground, the valley's
slopes below the treeline: 4,136 **pines**, meshes within 250 m and cards
past it (#1892), each with a trunk collider, and 62,175 **stands** drawn
only as cards, no entity, mesh or collider, thinned past 1.5 km. 66,311
trees in all, and the world holds only the pines near the camera: each
tile's are spawned in 64 m patches within their 290 m reach (and a 64 m
lead), the rest are their cards alone (#1974).

## How the range streams

Each tile streams in within 600 m of the camera (`load_radius`, #1889) and
goes past 750 m: its 256 chunks, its heightfield and its pines' entities.
Until then, and after, it draws as its **stand-in** (#1893): the tile as
one mesh at its coarsest level of detail, the tile's every fourth vertex,
cast into the shadows, its trees' cards standing on it. A tile draws those
very triangles past 320 m (`lod_distance = 160`: whole to 160 m, every
second vertex to 320, every fourth past), so a tile coming or going 600 m
off changes nothing of the mountain's shape. The far ring (`peaks.terrain
.toml`, #1890: 36 km at 17.6 m texels, one draw) stands round all nine
tiles, in or not, stitched to their border. So from anywhere on the range
the whole of it is in view, out to the horizon 18 km off, while at most four
tiles are in.

The light meters itself (`auto_exposure = true`, #1891) and nothing tunes
it: no `exposure`, no `exposure_max`.

## Files

- `range.terrain.toml`: the recipe. 3073 x 3073 heights over 6144 m (2 m
  texels), cut 3 x 3 (`tiles = 3`) into tiles of 1025 samples, 16 x 16
  chunks of 64 quads; 1,700 m of relief. The shape is gradient falloffs
  (the long rise, the valley's far side, the headwalls), radial ones (the
  spur's knolls, the bowls' hollows) and ridged noise multiplied over it,
  so gullies cut deep up high and the valley floor stays flat. The snow
  is the Mountain's four layers, named by path.
- `peaks.terrain.toml`: the far ring, 36 km round the range: its valley
  running on east and west, higher ranges to the north and south.
- `range.scene.toml`: the scene. The nine tiles, the ring, a sun low in the
  south-west, the ball and the flight.
- `scripts/flight.rhai`: the camera chases the ball for 80 s, then flies a
  22.6 km loop at 60 m/s through every tile: east along the valley's
  forest, up the east face into its bowl, along the crest over the summit,
  down the west bowl and face, across the middle and back. It reads
  `terrain_height` as it goes (the tile under the camera is always in) and
  holds 45 m over the highest snow just ahead.
- `scripts/ball.rhai`: the red ball's log: when it reaches the forest
  (`ball_in_forest`) and which trunk stops it (`ball_hit_trunk`).
- `playtests/roll.input`: the playtest's checks; `playtests/roll_check.py`
  plays it twice, as CI does, and fails unless both pass with
  byte-identical reports.

## Run it

```bash
flint play packages/terrain/examples/range/range.scene.toml
flint render packages/terrain/examples/range/range.scene.toml -o range.png --no-grid
flint playtest packages/terrain/examples/range/range.scene.toml \
  --input-script packages/terrain/examples/range/playtests/roll.input --timeout 150
python3 packages/terrain/examples/range/playtests/roll_check.py --flint target/debug/flint
flint goldens packages/terrain/goldens/terrain.goldens.toml --case terrain-range-ridge
```

The first load bakes the range whole: about 0.5 s in release on a 24-thread
laptop (4 to 5 s on one core before #2142), then the
bake cache answers in 50 ms (what the bake costs, and at 1 m texels:
`docs/design/range-bake-1925.md`, #1925). The seven tiles not in at the start are made into stand-ins
with their trees placed in about 0.45 s of the load.

The ball, 3 m across, is let go low on the face west of the spur's foot, at
(-400, -600). It runs into the forest at 17.1 s and on down through it for
another 600 m, and is stopped by `range_1_0__pines_431_273` at 72.1 s,
z = -1332, at 9.2 m/s, on tiles that stream in round the camera chasing it
(it crosses from tile [1, 1] into [1, 0]); the same every run. When the
camera flies on, the ball's tile streams out from under it, and physics
holds it still where it lies until its ground is in again (#1975): the
ball is against its trunk whenever the camera comes back.

## The frame time

The target is #1893's: 60 fps (16.7 ms at the median) at 1080p on the RTX
laptop, and the same flight measured once on its integrated GPU. Measured
on one whole loop, the 80 s chase and the 377 s tour (456 s after the first
two), release, the default quality, vsync off, one run a GPU, nothing else
on the GPU (2026-11-30, a Legion laptop, Vulkan):

```bash
flint-player packages/terrain/examples/range/range.scene.toml --gpu NVIDIA \
  --width 1920 --height 1080 --vsync off --exit-after 458 --perf-report out.json
```

| | Frame p50 | p90 | p99 | Worst | CPU work | GPU |
|---|---:|---:|---:|---:|---:|---:|
| RTX 5070 Laptop | **3.6 ms** | 5.9 ms | 8.9 ms | 19.7 ms | 3.2 ms | 3.3 ms |
| Intel Graphics (integrated) | **20.9 ms** | 25.6 ms | 30.4 ms | 39.6 ms | 5.2 ms | 19.4 ms |

It holds on the discrete GPU through the whole loop, the forest included,
with no hitch in 115,000 frames. On the RTX the GPU's 3.3 ms is the scene
pass 1.25, SSAO 1.5 and the shadows 0.4; the CPU's 3.2 the renderer (1.0),
the `hud` phase (0.9), `sync` (0.6) and `anim/fx`
(0.45). 139 draw calls a frame, 1.4 M triangles in the scene and 1.3 M in
the shadows, about 2,500 chunk levels LOD-culled.

The integrated GPU missed: it was GPU-bound at 19.4 ms, of which SSAO was
7.95, the scene pass 6.8 and the shadows 2.5. Since #1976 the player draws
SSAO at half resolution on an integrated GPU (the quality key
`ssao_half_res`), and the same loop holds (2026-12-10, the same laptop):

| Intel Graphics | Frame p50 | p90 | p99 | GPU | SSAO |
|---|---:|---:|---:|---:|---:|
| `ssao_half_res=off` (the full pass) | 20.2 ms | 25.4 ms | 37.5 ms | 20.2 ms | 8.0 ms |
| The default (half resolution) | **16.0 ms** | 20.1 ms | 23.9 ms | 16.0 ms | 2.6 ms |

On the RTX, where it stays off, turning it on takes SSAO from 1.33 to 0.58
ms and the frame's p50 from 4.5 to 4.3 ms.

**What it took.** At the pines' first density (0.004, about 3,000 meshed
pines a forest tile) the same loop on the RTX ran p50 4.6 ms but p90 14.7
and p99 23 ms: where four forest tiles meet, all four are in and about
11,000 tree entities are in the world, and every phase that walks entities
grows with them. A tile spawned every tree it placed when it streamed in,
not the ones near the camera. Since #1974 a tile's trees come by patch
near the camera, and at 0.004 the loop holds (2026-12-09, the GPU quiet,
binaries alternated). Before #1962, #1967 and #1968, two runs each: whole
tiles p99 19.4 and 24.4 ms, by patch 9.2 and 9.4. After them: whole tiles
p50 5.7, p90 9.5, p99 13.9, CPU work 4.9 (`sync` 1.95); by patch p50 4.2,
p90 6.9, p99 9.2, CPU work 2.6 (`sync` 0.29). The pines stay 0.0018, and
the stands, which are cards with no entity, fill the forest out.
