### A frame that ends on a fixed step's boundary runs that step (#1653)
**Package.** engine
**What changed.** `GameClock` counts the time it has gathered as a whole number of 1/60 s steps when it is within a nanosecond (1e-9 s) of one. Before, a frame that ended exactly on a boundary could find its summed time a few ulps short and leave that step to the next frame. At `--frame-step` 1/48, 1/72 and 1/144 s that happened on every boundary frame, every twelfth 1/144 s frame. A step can now run one frame earlier than it did at those rates, so a run compared across frame rates at a round time (`--exit-after 6`) runs the same steps at each.
**What to do.** Nothing.
