// The switch margin's walk (#1861): the camera goes from where its entity
// stands to the seams golden's camera (0, 70, 100) in 0.8 s, looking the
// way that camera looks, then stays. Authored where it ends, it stands
// still. flint-cli's `render_terrain_lod_cli` walks it in and out and
// reads the last frame.

fn place() {
    let from = get_position(self_entity());
    let f = min(total_time() / 0.8, 1.0);
    let x = from.x + (0.0 - from.x) * f;
    let y = from.y + (70.0 - from.y) * f;
    let z = from.z + (100.0 - from.z) * f;
    set_camera_position(x, y, z);
    set_camera_target(x, y - 14.0, z - 160.0);
}

fn on_init() {
    place();
}

fn on_update() {
    place();
}
