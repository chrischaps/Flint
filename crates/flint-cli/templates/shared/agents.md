# {{name}}

The guide to this project for a coding agent is `CLAUDE.md`, in this folder: the edit, render, play loop, where each file lives, how to find components and script functions, and what trips people up. Read it before changing anything.

## Packages

The game has only the engine packages it lists under `[packages]` in `flint.toml`. `flint init` wrote that table at the end of the file: empty, or for the 2d template eighteen `= false` lines and `sprite`, a range on the version the engine carries. The kernel is always in, and so are the standard packages (`physics`, `first-person`, `audio`, `animation`, `flipbook`, `rig`, `particles`, `terrain`, `grass`, `panels`, `ocean`, `sprite`, `invert`, `palette-style`, `contour`, `kuwahara`, `display-bloom`, `reality`, `watercolor`, `pencil`, `ascii`, `user-styles`, `procgen`, `debug-hud`) unless set to `false`. The feature packages `living`, `music`, `rig-2d`, `vehicle`, `flight`, `cave`, `trail` and `ai` are in only when listed. `flint package list` shows each one and what it owns. A package the engine doesn't carry is listed by its source, which `flint build` fetches: rhythm, charts judged against the music, is `rhythm = { version = "^0.1", git = "https://github.com/chrischaps/flint-rhythm" }`.

To add one, `living` for example, from this folder:

1. Run `flint package add living`. It writes `living = "^0.1.0"` (a range on the version it resolved) under `[packages]` in `flint.toml` and keeps every other line, brings what the package requires, and prints what it recommends. `flint package used --write` adds every package the project's scenes and scripts use; `flint package remove <name>` leaves one out; `flint package outdated` and `flint package update` say what is newer and take it.
2. Run `flint build`, with the `flint` you have. It runs cargo (so it needs Rust) to rebuild this game's `flint` and `flint-player` with the listed packages, and prints where the two landed: run those from then on. `flint build --dry-run` shows the plan and the cargo command first, and builds nothing. Either writes flint.lock beside flint.toml, what each package resolved to: commit it with the change, and build with `flint build --locked` where the build must be the one the lock names. If the project has no `flint` yet, the engine section of `CLAUDE.md` has the first build.
3. Run `flint check` with the new `flint`. It is clean when the list and the binary agree. `unlisted-package` names a use of a package the list doesn't have, with the line to add, and `unbuilt-package` means the `flint` you ran was built without a listed package: run the one `flint build` printed.

`CLAUDE.md` has the rest, under "Packages".
