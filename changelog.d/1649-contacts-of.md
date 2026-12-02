### A package's fixed step reads what a body is touching: `PhysicsSystem::contacts_of` (#1649)
**Package.** physics
**What changed.** `flint_physics::of(ctx.resources)?.contacts_of(entity)` lists each entity the body touches as of the last step, as a `BodyContact { other, contact }`: the point, the normal from the body towards `other`, and the impulse the last solve pushed them apart with (N s; a resting body's weight times the step, a hit's mass times the speed it lost). A touch is listed from the step that predicted it (impulse 0), one step before its `CollisionStarted`, until its `CollisionEnded`; sensors never. A `CollisionStarted`'s contact reads as before.
**What to do.** Nothing.
