### `terrain_height` reads the ground under `flint render --scripts` (#1731)
**Package.** engine
**What changed.** A capture's scripts now read the terrain the player reads. `terrain_height(x, z)` used to answer 0.0 everywhere under `flint render --scripts` (and under `--time`, `--expression-timeline` and every other clocked render), so a camera that follows the ground or a prop placed on it sat at the height of the sea. The capture now keeps the ground its bind makes, as the player does, and the answer is the same in `flint render --scripts`, `flint playtest` and `flint-player`.
**What to do.** Nothing. A render that leaned on the old 0.0 now draws what the player draws.
