// The flight (#1826): the camera flown down the mountain at a skier's
// speed, from the bowl's rim, over the face and the glade, into the
// forest and out onto the runout, then again from the top. A skier's eye
// is the frame the engine must hold: the slope close and the 2 km of it
// ahead, every LOD level, the snow's layers and the whole forest in view.
// The frame-time number is measured on it (README.md).
//
// The path is laid once, on the first frame, over the ground the player
// reads (`terrain_height`, #1731): a point every 40 m down the fall line,
// swinging gently side to side, 14 m above the snow.

const SECONDS = 80.0;      // a run, top to bottom: about 25 m/s
const ABOVE = 14.0;        // metres over the snow
const TOP = 940.0;         // z of the first point, the bowl's rim
const BOTTOM = -960.0;     // z of the last, on the runout

let path = [];

fn lay_path() {
    let points = [];
    let n = 48;
    for i in 0..=n {
        let f = i.to_float() / n.to_float();
        let z = global::TOP + (global::BOTTOM - global::TOP) * f;
        // Wide, slow turns, wider on the open face than in the trees
        let x = 70.0 * sin(f * 9.0) * (1.0 - 0.5 * f);
        points.push([x, terrain_height(x, z) + global::ABOVE, z]);
    }
    points
}

fn on_update() {
    if path.len() == 0 {
        path = lay_path();
    }
    let u = (total_time() % global::SECONDS) / global::SECONDS;
    set_camera_on_path(path, u, #{ look_ahead: 60.0, bank: 0.4, max_bank: 8.0 });
}
