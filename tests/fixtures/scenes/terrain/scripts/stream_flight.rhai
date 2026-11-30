// Stream Flight's camera (#1889): along the middle row of the range at
// 40 m/s, 30 m over the snow, from x = 40 to x = 720 in 17 s. Each second
// it logs the ground under it, how far down a ray meets a collider there
// (the streamed tile's heightfield), and how many trunks stand: what a
// playtest reads twice to hold the streaming to the same bytes.

let marks = 0;

fn r3(x) {
    (x * 1000.0).round() / 1000.0
}

fn on_update() {
    let t = total_time();
    let x = 40.0 + 40.0 * t;
    let z = 384.0;
    let ground = terrain_height(x, z);
    set_camera_position(x, ground + 30.0, z);
    set_camera_target(x + 20.0, ground + 22.0, z);
    if t >= marks.to_float() {
        let hit = raycast(x, ground + 30.0, z, 0.0, -1.0, 0.0, 200.0);
        let down = if hit == () { -1.0 } else { r3(hit.distance) };
        test_log("at_" + marks, [r3(x), r3(ground), down, entity_count_with("collider")]);
        marks += 1;
    }
    if t >= 17.0 {
        test_pass();
    }
}
