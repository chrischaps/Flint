// Hold's keeper (#1990). The camera stays on the west tile; the script
// holds the ground in round two points: the last checkpoint on the middle
// tile (512 m off) and a point on the east tile, a kilometre off. Neither
// tile is within the camera's load radius.
//
// 1. "far": once terrain_ready says the far point's ground is in, the
//    crate is moved there and comes to rest on it.
// 2. "checkpoint": the crate is put on the checkpoint in the frame
//    terrain_ready_at is asked, with no wait: its ground has been held in
//    all along. It comes to rest there.
// 3. "released": both holds let go, the far tile goes out again.
//
// Every log is the game's clock and the physics' own numbers, so two runs
// read alike.

const FAR_X = 1300.0;   // on the east tile: 1100 m from the camera
const CP_X = 768.0;     // the checkpoint, the middle tile's centre
const Z = 768.0;        // the row's middle
const DROP = 3.0;       // m over the ground a crate is put

let phase = "hold";
let far = 0;
let cp = 0;
let still_since = -1.0;
let phase_at = 0.0;

// How far down a ray from 60 m over the ground at (x, z) meets a
// collider: -1 when nothing does (the tile there isn't in)
fn ground_below(x, z) {
    let hit = raycast(x, terrain_height(x, z) + 60.0, z, 0.0, -1.0, 0.0, 200.0);
    if hit == () { -1.0 } else { hit.distance }
}

// Put the crate over (x, z) at rest
fn place(crate, x, z) {
    set_position(crate, x, terrain_height(x, z) + global::DROP, z);
    set_velocity(crate, 0.0, 0.0, 0.0);
    set_angular_velocity(crate, 0.0, 0.0, 0.0);
}

fn speed_of(crate) {
    let v = get_velocity(crate);
    sqrt(v.x * v.x + v.y * v.y + v.z * v.z)
}

// Where the crate rests, under `key`, and its centre over the ground
// there: a 2 m crate stands 1 m up
fn log_rest(crate, key) {
    let p = get_position(crate);
    test_log(key, [p.x, p.y, p.z]);
    test_log(key + "_over_ground", p.y - terrain_height(p.x, p.z));
}

fn on_event(name, data) {
    if name != "terrain_ready" {
        return;
    }
    test_log("ready_" + data.handle, total_time());
    if phase == "far_wait" && data.handle == far {
        let crate = get_entity("crate");
        test_log("far_ground", ground_below(global::FAR_X, global::Z));
        place(crate, global::FAR_X, global::Z);
        phase = "far";
        phase_at = total_time();
        still_since = -1.0;
    }
}

fn on_update() {
    let crate = get_entity("crate");
    let t = total_time();
    // Still for a second
    if speed_of(crate) < 0.01 {
        if still_since < 0.0 {
            still_since = t;
        }
    } else {
        still_since = -1.0;
    }
    // ...since it was last put somewhere
    let rested = still_since >= 0.0 && t - still_since >= 1.0 && t - phase_at > 0.5;

    if phase == "hold" {
        // Before any hold: the far point's tile is out, no ground there
        test_log("far_ready_before", terrain_ready_at(global::FAR_X, global::Z));
        test_log("far_ground_before", ground_below(global::FAR_X, global::Z));
        test_log("cp_ready_before", terrain_ready_at(global::CP_X, global::Z));
        cp = terrain_hold(global::CP_X, global::Z, 0.0);
        far = terrain_hold(global::FAR_X, global::Z, 0.0);
        test_log("handles", [cp, far]);
        phase = "far_wait";
        phase_at = t;
        return;
    }

    if phase == "far_wait" {
        if t - phase_at > 10.0 {
            test_fail("the far point's ground never came in");
        }
        return;
    }

    if phase == "far" {
        if rested {
            log_rest(crate, "far_rest");
            still_since = -1.0;
            // The checkpoint, held all along: in now, the crate put there
            // this frame
            test_log("cp_ready", terrain_ready_at(global::CP_X, global::Z));
            test_log("cp_ground", ground_below(global::CP_X, global::Z));
            place(crate, global::CP_X, global::Z);
            phase = "checkpoint";
            phase_at = t;
        } else if t - phase_at > 20.0 {
            test_fail("the crate never came to rest at the far point");
        }
        return;
    }

    if phase == "checkpoint" {
        if rested {
            log_rest(crate, "cp_rest");
            test_log("released", [terrain_release(far), terrain_release(cp), terrain_release(far)]);
            phase = "released";
            phase_at = t;
        } else if t - phase_at > 20.0 {
            test_fail("the crate never came to rest at the checkpoint");
        }
        return;
    }

    // Let go: the tiles go out again a frame at a time
    if t - phase_at >= 1.0 {
        test_log("far_ready_after", terrain_ready_at(global::FAR_X, global::Z));
        test_log("far_ground_after", ground_below(global::FAR_X, global::Z));
        test_pass();
    }
}
