// The traverse (#1988): a ball set on the bench at the wall's east end,
// driven west along the wall's foot and pressed into it the whole way, as
// a skier traversing under a rock band leans on it. Where two of the
// wall's pieces meet, or the rock meets the snow, a lip would throw it up:
// this logs the most it rose off the snow and the fastest it went up over
// the run along the wall, and how many of the wall's pieces it met.
//
// Two balls run it. `traverser` leans on the wall; `open_traverser` runs
// the same course 6 m out on the open bench, leaning on nothing, which is
// what the snow alone does at that speed. The playtest
// (playtests/cliffs.input) holds the first to a lip, and to no more than
// the second rises: the rock adds nothing to the ride.
//
// The wall's face runs along its rule's line: (75.2, 16) to (0, 15.36)
// to (-75.2, 16), the rock on its +Z side.

const START_X = 42.0;
const END_X = -48.0;     // short of the wall's west end
const R = 0.5;           // the ball's radius
// A wall piece's name: `<terrain>__rock_wall_<n>`, the terrain `cliffs`
// or, on the streamed range cliffs_check.py plays too, a tile of it
const WALL = "__rock_wall_";
const DRIVE = -160.0;    // newtons west: the traverse's fall line
const LEAN = 260.0;      // newtons into the wall

let placed = false;
let running = false;
let finished_at = -1.0;
let top_lift = -1000.0;
let top_rise = -1000.0;
let met = [];
let wall_touches = 0;
// The open run's: its logs' prefix, how far off the face, how hard it leans
let tag = "";
let off = 0.05;
let lean = 0.0;
// Where it rose fastest, for the log
let rise_at = "";

fn r3(x) {
    (x * 1000.0).round() / 1000.0
}

// The face's z at x: the rule's line, its two segments
fn face_z(x) {
    15.36 + 0.64 * abs(x) / 75.2
}

fn on_update() {
    let me = self_entity();
    if !placed {
        let open = entity_name(me) == "open_traverser";
        tag = if open { "open_" } else { "" };
        off = if open { 6.0 } else { 0.05 };
        lean = if open { 0.0 } else { global::LEAN };
        // On the snow at the foot, a hand's breadth off the face (or 6 m)
        let x = global::START_X;
        let z = face_z(x) - global::R - off;
        set_position(me, x, terrain_height(x, z) + global::R + 0.02, z);
        set_velocity(me, -6.0, 0.0, 0.0);
        placed = true;
        return;
    }
    if finished_at >= 0.0 {
        if tag == "" && total_time() > finished_at + 1.0 {
            test_pass();
        }
        return;
    }
    apply_force(me, global::DRIVE, 0.0, lean);
    let p = get_position(me);
    let v = get_velocity(me);
    // Settled by 4 m in; measured from there to the end
    if p.x < global::START_X - 4.0 {
        running = true;
    }
    if running {
        let lift = p.y - global::R - terrain_height(p.x, p.z);
        if lift > top_lift {
            top_lift = lift;
        }
        if v.y > top_rise {
            top_rise = v.y;
            rise_at = `x ${r3(p.x)} off ${r3(face_z(p.x) - p.z)} vz ${r3(v.z)} t ${r3(total_time())}`;
        }
    }
    if p.x < global::END_X || total_time() > 40.0 {
        finished_at = total_time();
        test_log(`${tag}traverse_end_x`, r3(p.x));
        test_log(`${tag}traverse_time`, r3(total_time()));
        test_log(`${tag}traverse_speed`, r3(sqrt(v.x * v.x + v.z * v.z)));
        test_log(`${tag}traverse_lift`, r3(top_lift));
        test_log(`${tag}traverse_rise`, r3(top_rise));
        test_log(`${tag}off_face`, r3(face_z(p.x) - p.z));
        test_log(`${tag}rise_at`, rise_at);
        if tag == "" {
            test_log("wall_pieces_met", met.len());
            test_log("wall_touches", wall_touches);
        }
        fire_event(`${tag}traverse_done`);
    }
}

fn on_collision(other) {
    let name = entity_name(other);
    if name.starts_with("cliffs") && name.contains(global::WALL) {
        wall_touches += 1;
        if !met.contains(name) {
            met.push(name);
        }
    }
}
