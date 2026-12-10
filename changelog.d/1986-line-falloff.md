### A terrain falloff can follow a line: `shape = "line"` with `points`, `radii` and `weights`; `flint gen` bakes up to 4097 samples (#1986)
**Package.** terrain
**What changed.** A `[[height_layers]]` falloff with `shape = "line"` is a band along `points` (`[[u, v], ...]` in order), whole within `radius` (or each point's `radii`) and fading over `width`, scaled by each point's `weights`: with `blend = "add"` it carves a gully or raises an arête where the recipe says, and with `invert` and `multiply` it cuts a break through a band. A terrain recipe's widest `resolution` is 4097, not 4096, so a range of it cuts into 2, 4, 8 or 16 tiles. Recipes without the new keys bake as before, and their cache keys hold.
**What to do.** Nothing.
