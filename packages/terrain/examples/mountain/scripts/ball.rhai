// The ball (#1826): rolled down the apron on the fall line, it says when
// it reaches the glade and which trunk stops it. The playtest
// (playtests/roll.input) waits on both; in `flint play` it is a red ball
// running down the mountain ahead of the camera.
//
// A scattered tree is named for its rule and cell (`mountain__pines_12_40`,
// #1825), so a trunk is any collider of that name. Everything here is the
// game's clock and the physics' own contacts, so two runs log alike.

const GLADE_TOP = -260.0;  // z of the bench's upper edge, the glade begun
const TREE = "mountain__pines_";

let in_glade = false;
let stopped_by = "";
let stopped_at = 0.0;

// Two decimals, for the log
fn r2(x) {
    (x * 100.0).round() / 100.0
}

fn on_update() {
    // A second after the trunk, the run is done: the input script's waits
    // have settled by then, and its last `expect` been asked
    if stopped_by != "" && total_time() > stopped_at + 1.0 {
        test_pass();
        return;
    }
    if in_glade {
        return;
    }
    let p = get_position(self_entity());
    if p.z < global::GLADE_TOP {
        in_glade = true;
        test_log("glade_at", r2(total_time()));
        test_log("glade_x", r2(p.x));
        fire_event("ball_in_glade");
    }
}

fn on_collision(other) {
    if stopped_by != "" {
        return;
    }
    let name = entity_name(other);
    if name.starts_with(global::TREE) {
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
