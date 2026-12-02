### `vehicle_place` is carried out in the frame it is called (#1650)
**Package.** vehicle
**What changed.** `vehicle_place(id, x, y, z, yaw)` used to reach the vehicle a frame after the call and set the body's pose through Rapier itself. Now its command is taken before the frame's steps, and it writes the vehicle's transform and zeroes its velocity and spin with physics' own pushes, so the respawn happens at this frame's first step. The position is in the vehicle's parent's space, as `set_position`'s is (a vehicle at the scene's root: the world, as before).
**What to do.** Nothing. A respawn that waited a frame for the kart to arrive can read its new pose a frame sooner.
