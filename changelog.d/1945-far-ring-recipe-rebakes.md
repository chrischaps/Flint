### A far ring's recipe rebakes when it is saved in `flint play` (#1945)
**Package.** terrain
**What changed.** A terrain with `far = true` now has its `spec` recipe watched while the game runs, as every other terrain's is. Save the ring's `.terrain.toml` during `flint play` and it bakes again off the frame, then is rebuilt in place of the one drawn. It stands round the same border it was loaded round: the whole range's, tiles in or not, so streaming never moves its hole or stitch. Before, saving it did nothing until the scene was loaded again. Nothing else changes, since a ring is nobody's ground.
**What to do.** Nothing. `--no-hot-reload` still turns the watch off.
