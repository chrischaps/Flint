### `--load-report` has a `looks` row: the looks a scene's entry reads (#1576)
**Package.** engine
**What changed.** Each scene's entry reads and parses every look it can see twice, once for its scripts' `list_looks()` and once for the F4 Look picker. Until now no row named that time. It was most of a transition's `not named` (3-7 ms of 30-50 in a debug build) and most of what the `hud` row showed. The table and its JSON now have a `looks` row (`stage = "looks"`), counted once for each read, and `hud` holds only the fonts and the debug panels themselves. A `flint render --load-report --scripts` capture names its one read of the looks the same way.
**What to do.** Nothing. A tool that reads `--load-report --report json` will see one more stage, and a smaller `hud`.
