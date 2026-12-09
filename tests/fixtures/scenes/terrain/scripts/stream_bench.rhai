// The streaming bench's camera (#1889): along the middle row of the
// 6 km range at 40 m/s, 60 m over the snow, west to east and back again,
// for as long as the player runs (a pass is 5,600 m: 140 s).

fn on_update() {
    let t = total_time();
    let pass = 5600.0 / 40.0;
    let phase = t % (2.0 * pass);
    let along = if phase < pass { phase } else { 2.0 * pass - phase };
    let x = -2800.0 + 40.0 * along;
    let dir = if phase < pass { 1.0 } else { -1.0 };
    let z = 0.0;
    let ground = terrain_height(x, z);
    set_camera_position(x, ground + 60.0, z);
    set_camera_target(x + dir * 100.0, ground + 40.0, z);
}
