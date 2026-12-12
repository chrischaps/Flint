// Stream Rock's camera (#2279). It looks at the red fin on the south-west
// tile, flies at 60 m/s to the far corner (230, 230), where that tile is
// out, waits there and flies back. At each stop it logs what of the rock
// stands: how far a ray across the fin's line meets a collider (-1:
// none), how many colliders there are (the fin's pieces), and whether the
// rule's mesh entity is there, as `[distance, colliders, mesh]`. Two runs
// read alike, and the rock back is the rock before, to the bit.

const SPEED = 60.0;
const NEAR = [64.0, 20.0];
const FAR = [230.0, 230.0];
const WAIT = 3.0;

let phase = "near";
let since = 0.0;

fn r3(x) {
    (x * 1000.0).round() / 1000.0
}

// Over the snow at (x, z), 22 m up, looking at the fin
fn fly(x, z) {
    set_camera_position(x, terrain_height(x, z) + 22.0, z);
    set_camera_target(64.0, 8.0, 64.0);
}

// What of the rock stands now
fn rock() {
    // 3 m over the snow, from 20 m south of the fin's line, north along it
    let y = terrain_height(60.0, 44.0) + 3.0;
    let hit = raycast(60.0, y, 44.0, 0.0, 0.0, 1.0, 40.0);
    let across = if hit == () { -1.0 } else { r3(hit.distance) };
    let mesh = get_entity("rock_0_0__rocks_wall") >= 0;
    [across, entity_count_with("collider"), mesh]
}

fn on_update() {
    let t = total_time();
    let leg = (global::FAR[0] - global::NEAR[0]) / global::SPEED;
    if phase == "near" {
        fly(global::NEAR[0], global::NEAR[1]);
        // After physics' first steps, which no ray sees before
        if t >= 0.5 {
            test_log("near", rock());
            phase = "out";
            since = t;
        }
        return;
    }
    let s = t - since;
    let k = if phase == "out" { s / leg } else { 1.0 - s / leg };
    let k = if k < 0.0 { 0.0 } else if k > 1.0 { 1.0 } else { k };
    let x = global::NEAR[0] + (global::FAR[0] - global::NEAR[0]) * k;
    let z = global::NEAR[1] + (global::FAR[1] - global::NEAR[1]) * k;
    fly(x, z);
    if phase == "out" && s >= leg + global::WAIT {
        test_log("away", rock());
        phase = "back";
        since = t;
    } else if phase == "back" && s >= leg + global::WAIT {
        test_log("back", rock());
        test_pass();
    }
}
