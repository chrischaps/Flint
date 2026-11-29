// Long Fall's skier (#1861): the camera runs down the fall line (+z: the
// recipe lifts the far end, -z) at 25 m/s, two metres over the snow,
// looking 60 m ahead and a little down, so the terrain's distance LOD
// switches chunks where a skier looks. Game time only, so a render at
// --frames N --frame-dt 1/30 draws the same run every time.

fn place() {
    let speed = 25.0;
    let z = -700.0 + speed * total_time();
    let x = 0.0;
    let ahead = z + 60.0;
    set_camera_position(x, terrain_height(x, z) + 2.0, z);
    set_camera_target(x, terrain_height(x, ahead) - 4.0, ahead);
}

fn on_init() {
    place();
}

fn on_update() {
    place();
}
