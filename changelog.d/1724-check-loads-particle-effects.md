### `flint check` fails on a particle effect file that doesn't load (#1724)
**Package.** particles
**What changed.** `flint check` (and `flint validate`) now loads every `*.particles.toml` a scene can see, and for a folder every one the folder holds, as the player loads them. A file that fails is a `bad-effect` error on that file in the loader's words (`size = 0.06` used to pass the check and then draw nothing at run time, with one `WARN` line among the load's). A `particle_effect` whose `effect` is in such a file is a `missing-asset` error at the entity, naming the file and the search.
**What to do.** Run `flint check` on the project. If it now reports a `bad-effect`, fix that file. Until then, every effect in it draws nothing.
