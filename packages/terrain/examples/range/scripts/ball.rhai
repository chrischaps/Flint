// The ball (#1893): rolled down the face into the valley, it says when it reaches the
// forest and which trunk stops it. The playtest (playtests/roll.input)
// waits on both; in `flint play` it is the red ball the camera chases down
// the face before it flies on across the range.
//
// A scattered tree is named for its tile and rule and cell
// (`range_0_0__pines_812_301`, #1825), so a trunk is any collider whose
// name holds `__pines_`. Everything here is the game's clock and the
// physics' own contacts, so two runs log alike.

const FOREST_TOP = -700.0;  // z where the face's forest begins
const TREE = "__pines_";

let in_forest = false;
let stopped_by = "";
let stopped_at = 0.0;

// Two decimals, for the log
fn r2(x) {
    (x * 100.0).round() / 100.0
}

fn on_update() {
    if !entity_exists(self_entity()) {
        return;
    }
    let p = get_position(self_entity());
    // A second after the trunk, the run is done: the input script's waits
    // have settled by then, and its last `expect` been asked
    if stopped_by != "" && total_time() > stopped_at + 1.0 {
        test_pass();
        // In play the camera flies on, and the tile under the ball streams
        // out behind it (#1889): no ground holds a body there. The ball goes
        // once the camera is well clear (its tile goes past 750 m), before
        // its ground does
        let eye = get_camera_position();
        let dx = eye.x - p.x;
        let dz = eye.z - p.z;
        if dx * dx + dz * dz > 600.0 * 600.0 {
            despawn_entity(self_entity());
        }
        return;
    }
    if in_forest {
        return;
    }
    if p.z < global::FOREST_TOP {
        in_forest = true;
        test_log("forest_at", r2(total_time()));
        test_log("forest_x", r2(p.x));
        fire_event("ball_in_forest");
    }
}

fn on_collision(other) {
    if stopped_by != "" {
        return;
    }
    let name = entity_name(other);
    if name.contains(global::TREE) {
        stopped_by = name;
        stopped_at = total_time();
        let p = get_position(self_entity());
        let v = get_velocity(self_entity());
        test_log("trunk", name);
        test_log("trunk_at", r2(total_time()));
        test_log("trunk_z", r2(p.z));
        test_log("speed_at_trunk", r2(sqrt(v.x * v.x + v.y * v.y + v.z * v.z)));
        fire_event("ball_hit_trunk");
    }
}
