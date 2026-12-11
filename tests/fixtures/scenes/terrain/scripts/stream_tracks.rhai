// Stream Tracks' camera (#1987). It looks at the west tile, where
// `stream_skier.rhai` pressed its tracks at the start, then flies east at
// 60 m/s to x = 720, where the west tile is out (its unload radius is
// 125 m), waits there 2 s and flies back, to stand where it started from
// t = 24 s on.

const SPEED = 60.0;
const HOME = 60.0;
const FAR_X = 720.0;
const WAIT = 2.0;
const Z = 384.0;

// The camera at x, 30 m over the snow, looking 60 m east of home and down
fn view(x) {
    set_camera_position(x, terrain_height(x, global::Z) + 30.0, global::Z - 20.0);
    let tx = global::HOME + 60.0;
    set_camera_target(tx, terrain_height(tx, global::Z), global::Z);
}

fn on_init() {
    view(global::HOME);
}

fn on_update() {
    let t = total_time();
    let out = (global::FAR_X - global::HOME) / global::SPEED;
    let x = if t < out {
        global::HOME + global::SPEED * t
    } else if t < out + global::WAIT {
        global::FAR_X
    } else {
        global::FAR_X - global::SPEED * (t - out - global::WAIT)
    };
    view(if x < global::HOME { global::HOME } else { x });
}
