// Tracks down the snow golden's slope (#1987), stamped once at the start.
//
// The slope falls toward -z. A skier carves S-turns down the powder on the
// right, two skis 0.24 m apart, each a groove 9 cm wide and 5 cm deep,
// stamped a step at a time from where the ski was; at the bottom they skid
// to a stop, a wide shallow smear on along the line. A second skier runs
// straight down the ice chute, where a ski barely marks: 12 mm.

const STEP = 0.35;     // metres between a ski's stamps
const GAUGE = 0.12;    // half the distance between the skis

// The two skis' points either side of (x, z), across the heading (dx, dz)
fn skis(x, z, dx, dz) {
    let len = sqrt(dx * dx + dz * dz);
    let ox = dz / len * global::GAUGE;
    let oz = -dx / len * global::GAUGE;
    [[x + ox, z + oz], [x - ox, z - oz]]
}

// One skier from z0 down to z1 along x = centre + swing * sin(...): where
// they end and the way they were going
fn ski_down(centre, swing, wave, z0, z1, width, depth) {
    let z = z0;
    let x = centre;
    let last = [];
    let way = [0.0, -1.0];
    while z > z1 {
        let nz = z - global::STEP;
        let nx = centre + swing * sin((z0 - nz) * wave);
        let now = skis(nx, nz, nx - x, nz - z);
        if last.len() == 2 {
            for i in 0..2 {
                terrain_stamp_between(last[i][0], last[i][1], now[i][0], now[i][1], width, depth);
            }
        }
        last = now;
        let len = sqrt((nx - x) * (nx - x) + (nz - z) * (nz - z));
        way = [(nx - x) / len, (nz - z) / len];
        x = nx;
        z = nz;
    }
    [x, z, way[0], way[1]]
}

fn on_init() {
    // The carver, down the powder
    let end = ski_down(16.0, 6.5, 0.13, 45.0, -38.0, 0.09, 0.05);
    // The skid to a stop: skis turned across, sliding on the way they were
    // going, a smear a ski long and three metres on
    let x = end[0];
    let z = end[1];
    terrain_stamp_between(x, z, x + end[2] * 3.0, z + end[3] * 3.0, 1.5, 0.05);
    // The straight-liner, down the ice
    ski_down(-1.0, 0.0, 0.0, 45.0, -30.0, 0.08, 0.012);
}
