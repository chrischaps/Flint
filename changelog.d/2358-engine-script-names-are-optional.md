### `flint bundle` no longer holds a game to the files an engine script names (#2358)
**Package.** engine
**What changed.** `flint bundle` reads file names out of every string in every script it packs, comments too, and refused the bundle when one wasn't there. That held for the engine's own script modules, packed at `engine/scripts/lib/` with every game, so a file an engine module named in an example was one every game had to have. A name in a script under `engine/` is no longer checked against the game. A name in the game's own scripts is checked as before.
**What to do.** Nothing.
