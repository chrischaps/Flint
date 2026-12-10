// Stream Return's camera (#1975). It watches the ball fall onto the west
// tile and come to rest, then flies east at 60 m/s to x = 720, where the
// ball's tile (and the middle one) are out: their ground is gone, and the
// ball is held where it lay. It waits there 10 s and flies back, and once
// the ball's tile is in again it logs where the ball is. Each log is the
// game's clock and the physics' own bits, so two runs read alike.

const SPEED = 60.0;    // m/s, out and back
const FAR_X = 720.0;   // where every tile the ball could stand on is out
const WAIT = 10.0;     // s at FAR_X

let phase = "settle";
let still_since = -1.0;
let rest = [0.0, 0.0, 0.0];
let left_at = 0.0;
let back_at = 0.0;
let looked_away = false;

// A camera over the snow at (x, z), 25 m up, looking at (tx, ty, tz)
fn fly(x, z, tx, ty, tz) {
    set_camera_position(x, terrain_height(x, z) + 25.0, z);
    set_camera_target(tx, ty, tz);
}

// How far down a ray beside the ball meets a collider: -1 when nothing
// does (its tile's heightfield is out)
fn ground_below(p) {
    let hit = raycast(p[0] + 4.0, p[1] + 40.0, p[2], 0.0, -1.0, 0.0, 300.0);
    if hit == () { -1.0 } else { hit.distance }
}

fn on_update() {
    let ball = get_entity("ball");
    let p = get_position(ball);
    let here = [p.x, p.y, p.z];
    let t = total_time();

    if phase == "settle" {
        fly(p.x - 45.0, p.z, p.x, p.y, p.z);
        let v = get_velocity(ball);
        let speed = sqrt(v.x * v.x + v.y * v.y + v.z * v.z);
        if speed < 0.01 {
            if still_since < 0.0 {
                still_since = t;
            }
        } else {
            still_since = -1.0;
        }
        if still_since >= 0.0 && t - still_since >= 2.0 {
            rest = here;
            left_at = t;
            phase = "away";
            test_log("rest", rest);
            test_log("rest_at", t);
            test_log("ground_at_rest", ground_below(rest));
        } else if t > 60.0 {
            test_fail("the ball never came to rest");
        }
        return;
    }

    if phase == "away" {
        let out = (global::FAR_X - (rest[0] - 45.0)) / global::SPEED;
        let s = t - left_at;
        let x = if s < out {
            rest[0] - 45.0 + global::SPEED * s
        } else if s < out + global::WAIT {
            global::FAR_X
        } else {
            global::FAR_X - global::SPEED * (s - out - global::WAIT)
        };
        fly(x, rest[2], x - 50.0, rest[1], rest[2]);
        // Halfway through the wait: the ball's tile is out, its ground
        // gone, and the ball where it lay
        if !looked_away && s >= out + global::WAIT / 2.0 {
            looked_away = true;
            test_log("ground_while_away", ground_below(rest));
            test_log("ball_while_away", here);
        }
        if x <= rest[0] - 45.0 {
            phase = "back";
            back_at = t;
        }
        return;
    }

    // Back beside it, its tile in again (the camera's own tile is always
    // in, and the ball's is within the load radius): two seconds on, where
    // is it?
    fly(rest[0] - 45.0, rest[2], rest[0], rest[1], rest[2]);
    if t - back_at >= 2.0 {
        test_log("back", here);
        test_log("ground_back", ground_below(here));
        if here[0] == rest[0] && here[1] == rest[1] && here[2] == rest[2] {
            test_pass();
        } else {
            test_fail("the ball isn't where it rested: " + here + " against " + rest);
        }
    }
}
