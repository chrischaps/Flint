// Stream Flight's camera again (#1974), for a copy of the range whose pines
// hand over to impostors 25 m off (`distance = 20, fade = 5`), so only the
// patches near the camera are entities. Each second it logs the trunks
// standing, those within 25 m of the camera in plan (every one of which
// must be an entity), and how far the farthest stands.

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
        let near = 0;
        let farthest = 0.0;
        for id in find_entities_with("collider") {
            let p = get_position(id);
            let d = ((p.x - x) * (p.x - x) + (p.z - z) * (p.z - z)).sqrt();
            if d <= 25.0 {
                near += 1;
            }
            if d > farthest {
                farthest = d;
            }
        }
        test_log("at_" + marks, [r3(x), entity_count_with("collider"), near, r3(farthest)]);
        marks += 1;
    }
    if t >= 17.0 {
        test_pass();
    }
}
