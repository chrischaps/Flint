### A raycast whose mask names a project layer no longer errors in `flint render --scripts` (#2342)
**Package.** physics
**What changed.** A capture (`flint render --scripts`, `flint capture`) now knows the layers `[project.physics] layers` declares, so `raycast(..., ["rock"])` is no longer a script error there. A capture still steps no physics, so the ray meets nothing, as before.
**What to do.** Nothing.
