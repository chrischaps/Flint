// Stand-In Tracks' camera (#2272). Home over the west tile for a second
// (where `stream_skier.rhai` pressed its zig-zag at the start), then on
// the east tile's ridge, 300 m off, looking back down at the grooves. The
// west tile is out from there, so what draws them is its stand-in.

const AWAY_X = 420.0;
const AWAY_Z = 300.0;

// The middle of the zig-zag
const LOOK_X = 100.0;
const LOOK_Z = 386.0;

fn home() {
    set_camera_position(60.0, terrain_height(60.0, 364.0) + 30.0, 364.0);
    set_camera_target(120.0, terrain_height(120.0, 384.0), 384.0);
}

fn away() {
    let x = global::AWAY_X;
    let z = global::AWAY_Z;
    set_camera_position(x, terrain_height(x, z) + 120.0, z);
    let tx = global::LOOK_X;
    let tz = global::LOOK_Z;
    set_camera_target(tx, terrain_height(tx, tz), tz);
}

fn on_init() {
    home();
}

fn on_update() {
    if total_time() < 1.0 {
        home();
    } else {
        away();
    }
}
