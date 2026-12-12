// The gauge (#1988): rays across the slot from its line, one each way at
// a skier's height over the snow, every 2.5 m down it but its chamfered
// ends. Each pair's sum is the slot's width between its two walls'
// colliders; the recipe asks 7 m (`offset = 3.5`). Logs the narrowest,
// the widest, how many were measured and how many were 7 m to the
// centimetre, then says `slot_measured`.
//
// Rays see a collider only once a physics step has put it in the query
// pipeline, so it measures on the third frame.

const X = 0.0;          // the slot's line, u = 0.5 of the 320 m
const Z_TOP = -50.0;    // v 0.345, inside the top end's chamfers
const Z_FOOT = -118.0;  // v 0.131, inside the foot's
const SKIER = 1.2;      // metres over the snow

let frames = 0;
let done = false;

fn r3(x) {
    (x * 1000.0).round() / 1000.0
}

fn reach(x, y, z, dx) {
    let hit = raycast(x, y, z, dx, 0.0, 0.0, 20.0);
    if hit == () {
        return 1000.0;
    }
    hit.distance
}

fn on_update() {
    if done {
        return;
    }
    frames += 1;
    if frames < 3 {
        return;
    }
    done = true;
    let narrowest = 1000.0;
    let widest = 0.0;
    let measured = 0;
    let exact = 0;
    let z = global::Z_TOP;
    while z >= global::Z_FOOT {
        let y = terrain_height(global::X, z) + global::SKIER;
        let width = reach(global::X, y, z, 1.0) + reach(global::X, y, z, -1.0);
        measured += 1;
        if width < narrowest {
            narrowest = width;
        }
        if width > widest {
            widest = width;
        }
        if abs(width - 7.0) <= 0.01 {
            exact += 1;
        }
        z -= 2.5;
    }
    test_log("slot_narrowest", r3(narrowest));
    test_log("slot_widest", r3(widest));
    test_log("slot_measured", measured);
    test_log("slot_exact", exact);
    fire_event("slot_measured");
}
