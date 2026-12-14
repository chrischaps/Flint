### A `cave` package: a cave from a recipe, drawn, solid and asked by scripts (#2311)
**Package.** cave
**What changed.** A new feature package. An entity with a `cave` component (`recipe = "caves/x.cave.toml"`) is a cave carved out of solid rock: the recipe's `[[room]]`s, `[[passage]]`s and `[[formations]]` are a distance field, meshed at load, drawn with a rock shader of its own under the scene's lights and shadows, and stood in the physics world as one solid. Scripts ask the field itself: `cave_distance(x, y, z)`, `cave_normal(x, y, z)`, `cave_has_place(name)`, `cave_place(name)`. No existing scene changes.
**What to do.** Nothing. To use it: `flint package add cave`, then `flint build`.
