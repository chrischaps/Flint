### A package can draw its own dynamic body: `PhysicsSystem::draw_itself(entity)` (#2303)
**Package.** physics
**What changed.** A game's package that writes a dynamic body's transform every frame, where each frame shows the body between two steps (a ski package's skier, say), calls `physics.draw_itself(entity)`. Physics then doesn't take those writes for a move (#1650) and doesn't draw the body between steps itself (#1683), and each step still writes the body's pose back. It's the dynamic counterpart of `drive(entity)`, and it holds until `clear`. Nothing changes for a body that doesn't call it.
**What to do.** Nothing. A game that added this method to its own `engine/` copy (SkiMountain#61) can take Flint's on its next subtree pull, where the two are the same.
