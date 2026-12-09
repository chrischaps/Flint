### `flint describe --files` flags every entity of a left-out package's component, and `flint check --json` names them (#2228)
**Package.** engine
**What changed.** `flint check` still says a left-out package's component once a file, on the first entity by name, with `(N other entities too)`. Its JSON now names those entities in `others`, and `flint describe --files` puts the flag, in the same words, on each of them: before, only the first entity's component carried it.
**What to do.** Nothing.
