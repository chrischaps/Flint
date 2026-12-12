### The terrain editor shows where each scatter rule grows: `flint edit x.terrain.toml --show-scatter`, G (#2277)
**Package.** terrain
**What changed.** The terrain editor draws a recipe's `[[scatter]]` placements over the ground, a dot a tree in its rule's colour with a legend of each rule's count: the trees a scene plants from the recipe, placed again the frame a rule or its `[[scatter.falloff]]` is edited, with no bake. A stand's edge and a route's gap move as their numbers are dragged. Dots the ground hides from the camera aren't drawn. G or the Scatter section's box shows it in the window; `--show-scatter` shows it in a `--render` still, which then prints each rule's count. It is off by default, and with it off every still is the same bytes as before.
**What to do.** Nothing.
