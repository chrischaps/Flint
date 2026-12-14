# A range is baked whole: what that costs at 6 km (#1925, 2026-12-08)

#1888 bakes a range's recipe once and cuts it into tiles, so its falloffs,
its erosion and its splat rules agree across every border by construction.
The cost of that bake grows with the whole range, not with the tiles in
round the camera. #1925 asked what it costs at the game's scale, and
whether streaming (#1889) can keep cutting tiles from one bake. **It can,
and should.** At the Range's 2 m texels the bake is 5 s once and 50 ms from
the disk cache after, and holds 72 MB. At 1 m the bake is still not where
the cost is: a tile's own load is. A bake per tile would not give the same
ground, so it would be a different recipe, not a cheaper one.

## How it was measured

`packages/terrain/crates/flint-terrain/examples/range_cost.rs` times each
step a load takes, as the load takes it, and counts the heap with its own
allocator (the peak over a step, less what was held before it):

```bash
cargo run -p flint-terrain --release --example range_cost -- \
    packages/terrain/examples/range/range.terrain.toml \
    [--resolution 6145] [--tiles 4] [--tile 1,0] [--layers]
```

`--resolution` and `--tiles` bake the Range's recipe at another size,
written beside it as a hidden file it removes, so its textures still read.
A tile's load is `stream::TileWork::run`, the streamer's worker's call:
the bake from memory, the cut, the chunks, their levels, the ground and the
scatter. `--layers` times the height layers one by one.

The whole load is the release player on the Range's scene, with
`--load-report`, an empty `FLINT_PROCGEN_CACHE` folder and then the one it
filled; the 1 m scene was the same scene naming the recipe at 6145.

Release, a Legion laptop (24 hardware threads, RTX 5070 Laptop GPU),
2026-12-08. The machine was shared with other sessions' builds, so times
are the best of two or three runs and can be a tenth or so slow; the heap
numbers are exact.

## The bake

| | **2 m**: 3073² (the Range) | **1.5 m**: 4097² (SkiMountain's size), 4 x 4 | **1 m**: 6145² |
|---|---:|---:|---:|
| Texels | 9.4 M | 16.8 M | 37.8 M |
| Heights, cold | 4.5 s | 7.3 s | 18.4 s |
| Splat, cold | 0.50 s | 0.82 s | 2.1 s |
| Heap at the bake's peak | 144 MB | 256 MB | 576 MB |
| Held after (heights f32 + splat RGBA8) | 72 MB | 128 MB | 288 MB |
| Disk tier's file | 72 MB | 128 MB | 288 MB |
| Write to the disk tier | 0.4 s | 0.6 s | 1.4 s (6.9 s with the disk busy) |
| Read from the disk tier | 50 ms | 71 ms | 0.26 s |
| Heap at the read's peak | 144 MB | 256 MB | 576 MB |

Time and memory both grow with the texels, close to linearly. The bake
runs on one core of 24. Of the Range's heights, the 14 falloffs take about
1.5 s, the 3 noise layers (17 octaves) about 2.2 s and the thermal erosion
about 0.5 s: per-texel work with no order between texels, but the erosion.
The read from the disk tier peaks at twice the maps because it holds the
file's bytes while it decodes them. **Since #2144** it reads the heights and
the splat into their own vectors and peaks at the maps (the Range: 144 to
72 MB; 1 m: 576 to 288), the write streams too (the cold bake's peak 144 to 73 MB, the write
0.45 to 0.15 s; 1 m: 2.5 to 1.7 s), and the disk tier keeps at most 1 GB as well as 16 bakes.

## A tile's load, cut from the bake

| | 2 m | 1.5 m | 1 m |
|---|---:|---:|---:|
| Its chunks (64 quads) | 256 | 256 | 1,024 |
| Its load on the worker | 0.39 s | 0.36 s | 0.94 s (2.7 s busy) |
| Heap handed to the main thread | 221 MB | 221 MB | 852 MB |
| Heap at the load's peak | 303 MB | 331 MB | 1,057 MB |
| Of it, the range's trees placed again | 0.24 s, 93 MB peak | 0.24 s, 121 MB | 0.34 s, 216 MB |

The cut is the cheap part: a tile's heights are 4 MB at 2 m, 16 MB at 1 m.
What a tile weighs is its chunks and their levels of detail, about 220 MB
of vertices and indices for 1025² samples on their way to the GPU, freed
as they go up. And each streamed tile places the whole range's 66,000 trees
again to keep its share, which the bind already does once for the tiles it
leaves out.

## The whole load, in the player

| The Range's scene, to the first frame | 2 m | 1 m |
|---|---:|---:|
| Cold (an empty bake cache) | 12.8 s | 32.7 s |
| From the disk cache | 5.2 s | 7.2 s |
| Peak working set | 0.65 GB | 1.55 GB |
| GPU buffers at the end (terrain geometry most of it) | 188 MB | 626 MB |

Cold minus warm is the bake and its write: 7.6 s at 2 m on the busy
machine (the README's 4 s is a quiet one), 25.5 s at 1 m. From the cache
the bake is a fraction of a second either way. The 1 m run held its frame
(p50 12 ms, no hitch, over 18 s of the chase) but drew it from three times
the geometry.

## Why the tiles stay cut from one bake

The risk row's other mitigation, a bake per tile with an overlap margin
from its neighbours' seeds, would not bake the same ground. Three things in
a bake read the whole range:

- **Every falloff's `sink`** lands the border on `floor`, the lowest height
  in the buffer when the layer runs (#1694). A tile's own lowest height is
  not the range's.
- **The heights are normalized** after the last layer, by the min and max
  over the whole buffer. A tile alone would stretch its own relief to
  0..1, and two tiles' borders would stand at different heights.
- **Erosion moves material across borders:** thermal erosion's passes
  carry it a texel each, and hydraulic droplets run as far as their water
  lasts, so the margin a tile needs is the erosion's reach, not a fixed
  few texels.

Noise reads map coordinates and could be baked per tile. The rest could
only if the recipe's relief were fixed in metres instead of normalized,
which is a new bake for every range (a `BAKE_REVISION`) and a different
way to write a recipe. Nothing measured asks for that: the bake is paid
once a recipe and machine, the disk cache answers in 50 to 260 ms, and
what grows at 1 m is each tile's own load, which a bake per tile would not
change.

## Since: the bake on every core (#2142, 2026-12-14)

The per-texel layers and the splat pass now run in bands of rows on every
core but one (`flint-terrain/src/bands.rs`), and thermal erosion is a gather
that adds each texel's sums in the old scatter's order, so every bake is the
same bytes (all 22 recipes in the tree hashed alike against main's binary,
`range_cost --hash`). Hydraulic erosion stays on one thread. Release, the
same laptop, best of two runs alternated with main's binary once the CPU was
under 20%:

| | 3073² | 4097² | 6145² |
|---|---:|---:|---:|
| Heights | 4.14 s to 0.41 s | 7.17 to 0.69 | 16.3 to 1.87 |
| Splat | 0.43 to 0.04 | 0.75 to 0.07 | 1.77 to 0.15 |
| The cold bake with its disk write | 4.6 to 0.61 | 8.3 to 0.91 | 18.2 to 4.4 |

At 1 m the disk tier's 288 MB write is now most of a cold bake (2-3 s, and
9 s once with the disk busy); it runs on the loading thread, after the bake.

## What to take from it

- **#1889 cuts tiles from one bake, as it does.** Nothing changes.
- **2 m is the Range's texel and fits.** 1 m over 6 km works (no hitch, the
  frame held) but loads at 1.5 GB and puts 626 MB of terrain on the GPU;
  SkiMountain's 4097² sits between, closer to 2 m.
- **The levers, each filed and none needed for 60 fps:**
  - #2142: the bake on every core. The per-texel layers and the splat are
    most of the 5 s and have no order between texels.
  - #2143: a streamed tile places the whole range's trees again; place them
    once a recipe, as the bind does. Done: below.

## After #2143: the range's trees placed once a bake

`scatter::range_placements` now keeps a range's placing beside its bake
(`source::KeptByBake`, the store rock's `placed_once` uses too: the last 4,
keyed by the bake's maps held weakly, the scatter and rock rules, the seed,
the range's drawn size and its tiles). The first tile of a range places it;
every later tile, and the bind's out tiles, take a share of the same one.
`range_cost` now forgets the placing before timing it afresh, so its
"placed afresh" line is what every tile paid before.

| The Range at 2 m, three tiles, two runs each alternated | before | after |
|---|---:|---:|
| The first tile's load | 366-402 ms, peak 303.0 MB | 420-600 ms, peak 303.0 MB |
| Each later tile's load | 358-536 ms, peak 303.0 MB | 123-205 ms, peak 210-214 MB |
| Heap a later tile hands over | 221.4 MB | 213.9 MB |
| The range placed afresh, alone | 225-260 ms, 92.8 MB peak | 266-404 ms, 92.8 MB peak |

A shared machine (some 130 `rustc` and `cargo` processes) slowed every
time here by 1.5-3x against the table above. The heap counts are exact. The
first tile's load is unchanged but for the machine. A later tile no longer
pays the placing's 93 MB peak, and it hands over 7.5 MB less: `retain`
left each tile's share in a vector the whole range's size, which a filtered
copy of the share doesn't. The store holds one range's placements for as
long as its bake is in memory, about 14 MB for the Range's 66,311 trees.
  - #2144 (done): the disk tier kept 16 bakes whatever their size (4.6 GB at
    1 m); now 1 GB at most, and a bake is read without holding the file twice.
