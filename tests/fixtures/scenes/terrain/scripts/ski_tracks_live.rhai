// Tracks Bench's skier (#1987): two skis 0.24 m apart carving S-turns down
// the snow slope at 15 m/s, each pressing a groove from where it was last
// frame to where it is, every frame: what a ski game stamps. Back at the
// top every 5.5 s, so the run goes on over its own tracks as long as the
// bench does, and the field keeps growing pages only for the first run.

const SPEED = 15.0;
const GAUGE = 0.12;
const TOP = 45.0;
const BOTTOM = -38.0;

// Where the skier is t seconds into a run, and which way they go
fn line(t) {
    let z = global::TOP - global::SPEED * t;
    let x = 16.0 + 6.5 * sin((global::TOP - z) * 0.13);
    [x, z]
}

fn skis(t) {
    let a = line(t);
    let b = line(t + 0.01);
    let dx = b[0] - a[0];
    let dz = b[1] - a[1];
    let len = sqrt(dx * dx + dz * dz);
    let ox = dz / len * global::GAUGE;
    let oz = -dx / len * global::GAUGE;
    [[a[0] + ox, a[1] + oz], [a[0] - ox, a[1] - oz]]
}

fn on_update() {
    let run = (global::TOP - global::BOTTOM) / global::SPEED;
    let t = total_time() % run;
    let was = t - delta_time();
    if was < 0.0 {
        return;
    }
    let from = skis(was);
    let to = skis(t);
    for i in 0..2 {
        terrain_stamp_between(from[i][0], from[i][1], to[i][0], to[i][1], 0.09, 0.05);
    }
}
