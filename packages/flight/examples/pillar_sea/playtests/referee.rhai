// The Pillar Sea's referee (#2346): what the playtest holds the flight
// package to.
//
//   flint playtest packages/flight/examples/pillar_sea/pillar_sea.scene.toml \
//     --input-script packages/flight/examples/pillar_sea/playtests/loop_and_roll.input \
//     --test-script packages/flight/examples/pillar_sea/playtests/referee.rhai \
//     --timeout 20
//
// From t = 1 s, while the craft flies straight and level at its cruise
// speed, it sums the flight model itself, step by step, in the plane of
// the loop: the pitch rate easing toward the stick's at `turn_response`
// (a lag with a gain of one), the travel turning toward the nose at `grip`
// with its speed kept, the speed along the nose eased toward cruise at
// `acceleration`, then `x + v dt` and the nose turned by the rate, as
// Rapier integrates them. And the roll rate likewise about the nose. Each
// frame the craft must be where that sum says, and at the end:
//   - a loop held 4 s at 90 degrees a second leaves the nose level and on
//     its heading, and a roll held 2 s at 180 leaves the wings level;
//   - neither moves the craft off its line sideways (x stays 0);
//   - it touched nothing (the corridor and its gates are clear);
//   - the wingman, flown by scripts/wingman.rhai, stayed with it.
// It runs on 1/60 s frames (the playtest's default) or 1/30; the physics
// step is 1/60 s.

const STEP = 1.0 / 60.0;
const END = 13.0;          // s: the roll is over at 10 and settled by 11
const NEAR = 0.05;         // m: how far from the sum the craft may be
const LEVEL = 0.25;        // degrees
const WING_FAR = 20.0;     // m: the wingman never further than this after 4 s
const WING_END = 15.0;     // m: and this close at the end

let started = false;
let done = false;
// The sum: height, distance down the line (z), their velocities, the nose's
// pitch angle and rate, the roll angle and rate
let ry = 0.0;
let rz = 0.0;
let vy = 0.0;
let vz = 0.0;
let pitch = 0.0;
let pitch_rate = 0.0;
let roll = 0.0;
let roll_rate = 0.0;
let worst = 0.0;           // m: the furthest the craft was from the sum
let worst_up = 0.0;        // degrees: its up from the sum's, worst
let worst_x = 0.0;
let top = 0.0;             // m: the loop's highest point
let wing_far = 0.0;
let touched = "";

// A controller field, with the schema's default when the scene says none
fn tuning(id, name, otherwise) {
    let v = get_field(id, "flight_controller", name);
    if v == () { otherwise } else { v + 0.0 }
}

fn degrees(c) {
    acos(c.clamp(-1.0, 1.0)) * 180.0 / PI()
}

fn r3(x) {
    (x * 1000.0).round() / 1000.0
}

fn on_update() {
    if done {
        return;
    }
    let t = total_time();
    let lead = get_entity("lead");
    let wing = get_entity("wing");
    let p = get_position(lead);
    let q = get_rotation_quat(lead);
    // The nose (q * -Z) and up (q * +Y)
    let nose = [-2.0 * (q.x * q.z + q.w * q.y), -2.0 * (q.y * q.z - q.w * q.x), -(1.0 - 2.0 * (q.x * q.x + q.y * q.y))];
    let up = [2.0 * (q.x * q.y - q.w * q.z), 1.0 - 2.0 * (q.x * q.x + q.z * q.z), 2.0 * (q.y * q.z + q.w * q.x)];

    let state = get_component(lead, "flight_state");
    if state != () && state.contact && touched == "" {
        touched = `${entity_name(state.contact_entity)} at ${r3(t)} s`;
    }
    if p.y > top {
        top = p.y;
    }
    if t > 4.0 {
        let w = get_position(wing);
        let d = sqrt((w.x - p.x) * (w.x - p.x) + (w.y - p.y) * (w.y - p.y) + (w.z - p.z) * (w.z - p.z));
        if d > wing_far {
            wing_far = d;
        }
    }

    if !started {
        if t < 1.0 {
            return;
        }
        // Straight and level at cruise: the sum starts from what the body is
        let v = flight_velocity(lead);
        ry = p.y;
        rz = p.z;
        vy = v[1];
        vz = v[2];
        started = true;
    }

    // Where the sum says the craft is, now
    let off = sqrt((p.y - ry) * (p.y - ry) + (p.z - rz) * (p.z - rz));
    if off > worst {
        worst = off;
    }
    if p.x.abs() > worst_x {
        worst_x = p.x.abs();
    }
    // Its up from the sum's: pitched by `pitch` about +X, rolled right by
    // `roll` about the nose
    let sum_up = [sin(roll), cos(roll) * cos(pitch), cos(roll) * sin(pitch)];
    let up_off = degrees(up[0] * sum_up[0] + up[1] * sum_up[1] + up[2] * sum_up[2]);
    if up_off > worst_up {
        worst_up = up_off;
    }

    if t >= global::END {
        done = true;
        let level = degrees(-nose[2]);
        let upright = degrees(up[1]);
        let w = get_position(wing);
        let wing_off = sqrt((w.x - p.x) * (w.x - p.x) + (w.y - p.y) * (w.y - p.y) + (w.z - p.z) * (w.z - p.z));
        test_log("ended_at", [r3(p.x), r3(p.y), r3(p.z)]);
        test_log("sum_says", [0.0, r3(ry), r3(rz)]);
        test_log("furthest_from_sum_m", worst);
        test_log("furthest_off_line_m", worst_x);
        test_log("up_from_sum_degrees", worst_up);
        test_log("nose_from_level_degrees", level);
        test_log("up_from_vertical_degrees", upright);
        test_log("loop_top_m", top);
        test_log("wingman_furthest_m", wing_far);
        test_log("wingman_at_end_m", wing_off);
        if touched != "" {
            test_fail(`the craft touched ${touched}`);
        } else if worst > global::NEAR {
            test_fail(`the craft was ${r3(worst)} m from the model's sum (at most ${global::NEAR})`);
        } else if worst_x > global::NEAR {
            test_fail(`the craft drifted ${r3(worst_x)} m off its line`);
        } else if level > global::LEVEL || upright > global::LEVEL || worst_up > global::LEVEL {
            test_fail(`not level: nose ${r3(level)}, up ${r3(upright)}, up from the sum ${r3(worst_up)} degrees`);
        } else if top < p.y + 20.0 {
            test_fail(`no loop: its top was ${r3(top)} m`);
        } else if wing_far > global::WING_FAR || wing_off > global::WING_END {
            test_fail(`the wingman fell behind: ${r3(wing_far)} m at worst, ${r3(wing_off)} m at the end`);
        } else {
            test_pass();
        }
        return;
    }

    // This frame's steps, with the stick the package wrote for them
    let stick = get_field(lead, "flight_input", "stick");
    let pitch_rate_max = tuning(lead, "pitch_rate", 90.0) * PI() / 180.0;
    let roll_rate_max = tuning(lead, "roll_rate", 180.0) * PI() / 180.0;
    let ease = 1.0 - exp(-tuning(lead, "turn_response", 8.0) * global::STEP);
    let grip = 1.0 - exp(-tuning(lead, "grip", 6.0) * global::STEP);
    let cruise = tuning(lead, "cruise_speed", 25.0);
    let most = tuning(lead, "acceleration", 20.0) * global::STEP;
    let steps = (delta_time() / global::STEP).round().to_int();
    for i in 0..steps {
        pitch_rate += (stick[0] * pitch_rate_max - pitch_rate) * ease;
        roll_rate += (stick[2] * roll_rate_max - roll_rate) * ease;
        // The travel turned toward the nose, its speed kept
        let ny = sin(pitch);
        let nz = -cos(pitch);
        let speed = sqrt(vy * vy + vz * vz);
        if speed > 0.00001 {
            let heading = atan(vy, -vz);
            let turn = pitch - heading;
            while turn > PI() { turn -= 2.0 * PI(); }
            while turn < -PI() { turn += 2.0 * PI(); }
            heading += turn * grip;
            vy = speed * sin(heading);
            vz = -speed * cos(heading);
        }
        // The speed along the nose toward cruise
        let along = vy * ny + vz * nz;
        let dv = (cruise - along).clamp(-most, most);
        vy += ny * dv;
        vz += nz * dv;
        ry += vy * global::STEP;
        rz += vz * global::STEP;
        pitch += pitch_rate * global::STEP;
        roll += roll_rate * global::STEP;
    }
}
