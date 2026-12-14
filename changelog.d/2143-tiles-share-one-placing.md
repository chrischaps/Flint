### A streamed range's tiles share one placing of its trees (#2143)
**Package.** terrain
**What changed.** A range's `[[scatter]]` is placed over the whole range once a bake, and every tile takes its share of that placing: the bind's tiles, the tiles it leaves out, and each tile the streamer's worker loads. Until now each streamed tile placed the whole range's trees again to keep its own. On the Range (66,311 trees, 3 x 3 tiles) a tile after the first loads in about a third of the time (on a busy machine, 358 to 123 ms at least), and its load's heap peak falls from 303 MB to 214 MB. The trees are the same, to the placement. `flint_terrain::scatter::forget_range_placements()` makes the next tile place its range again, for a bench.
**What to do.** Nothing.
