// A held point's trees (#2268). The camera stays on the west tile; the
// script holds two points 20 m round: the far point on the east tile, in
// the stand of pines, 1,100 m off, and the checkpoint on the middle tile,
// where nothing grows.
//
// 1. "hold": the trunks standing before any hold (none: the camera's
//    tile has no forest), then both holds.
// 2. "far_wait": until terrain_ready says the far point's ground is in.
// 3. "aim": the trunks standing now, those round each point, and the
//    trunk nearest the far point. The ball is put 4 m west of it, 2 m
//    over its foot, and thrown east at 6 m/s.
// 4. "thrown": two seconds later, where the ball is.

const FAR_X = 1300.0;   // the stand's middle, on the east tile
const CP_X = 768.0;     // the checkpoint, the middle tile's centre
const Z = 768.0;        // the row's middle
const RADIUS = 20.0;

let phase = "hold";
let far = 0;
let phase_at = 0.0;

fn r3(x) {
    (x * 1000.0).round() / 1000.0
}

fn plan_distance(p, x, z) {
    ((p.x - x) * (p.x - x) + (p.z - z) * (p.z - z)).sqrt()
}

// Every entity with a collider but the ball: the trunks
fn trunks() {
    let ball = get_entity("ball");
    let out = [];
    for id in find_entities_with("collider") {
        if id != ball {
            out.push(id);
        }
    }
    out
}

fn on_event(name, data) {
    if name == "terrain_ready" && phase == "far_wait" && data.handle == far {
        test_log("far_ready_at", r3(total_time()));
        phase = "aim";
    }
}

fn on_update() {
    let t = total_time();

    if phase == "hold" {
        test_log("trunks_before", trunks().len());
        let cp = terrain_hold(global::CP_X, global::Z, global::RADIUS);
        far = terrain_hold(global::FAR_X, global::Z, global::RADIUS);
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

    if phase == "aim" {
        let all = trunks();
        let near_far = 0;
        let farthest = 0.0;
        let nearest_cp = 1e9;
        let target = ();
        let best = 1e9;
        for id in all {
            let p = get_position(id);
            let d = plan_distance(p, global::FAR_X, global::Z);
            if d <= global::RADIUS {
                near_far += 1;
            }
            if d > farthest {
                farthest = d;
            }
            if d < best {
                best = d;
                target = id;
            }
            let c = plan_distance(p, global::CP_X, global::Z);
            if c < nearest_cp {
                nearest_cp = c;
            }
        }
        // How many trunks stand, how many within the far hold's radius,
        // the farthest from its point, and the nearest the checkpoint
        test_log("trunks", all.len());
        test_log("trunks_round_far", near_far);
        test_log("farthest_from_far", r3(farthest));
        test_log("nearest_checkpoint", r3(nearest_cp));
        if target == () {
            test_fail("no trunk stands round the held point");
            return;
        }
        let tree = get_position(target);
        test_log("tree", [r3(tree.x), r3(tree.y), r3(tree.z)]);
        let ball = get_entity("ball");
        set_position(ball, tree.x - 4.0, tree.y + 2.0, tree.z);
        set_velocity(ball, 6.0, 0.0, 0.0);
        set_angular_velocity(ball, 0.0, 0.0, 0.0);
        phase = "thrown";
        phase_at = t;
        return;
    }

    if phase == "thrown" && t - phase_at >= 2.0 {
        let p = get_position(get_entity("ball"));
        test_log("ball", [r3(p.x), r3(p.y), r3(p.z)]);
        test_pass();
    }
}
