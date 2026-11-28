### `get_rotation` reads the angle a physics body is drawn at (#1764)
**Package.** engine
**What changed.** Physics writes a moving body's pose as `transform.rotation_quat`,
and `get_rotation(id)` read only `transform.rotation`, so for every dynamic body it
returned the scene's angles (usually `#{x: 0, y: 0, z: 0}`) however far the body had
turned. It now returns the rotation the entity renders with: `rotation_quat` as Euler
degrees when there is one (x and z in -180..180, y in -90..90, the order
`set_rotation` takes), otherwise `rotation` exactly as written, so a script that
winds a yaw past 360 still reads its own number back.
**What to do.** Nothing. A script that worked the angle out of `get_rotation_quat`
because `get_rotation` read zeros can use `get_rotation` again.
