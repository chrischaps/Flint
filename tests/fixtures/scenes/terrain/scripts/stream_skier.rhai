// Stream Tracks' tracks (#1987): at the start, a zig-zag of grooves down
// the west tile beside where the camera looks, 1.2 m wide and 25 cm deep,
// as a snowcat would leave, to read from 60 m off.

fn on_init() {
    let x = 100.0;
    let z = 354.0;
    for i in 0..8 {
        let nx = if i % 2 == 0 { x + 30.0 } else { x - 30.0 };
        terrain_stamp_between(x, z, nx, z + 8.0, 1.2, 0.25);
        x = nx;
        z += 8.0;
    }
}
