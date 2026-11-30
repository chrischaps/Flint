// The flight (#1893): the camera chases the red ball down the face
// into the forest, then flies on across the whole range on a loop: through
// the valley's forest east, up the east face into its bowl, along the crest
// over the summit, down into the west bowl and the west face, across the
// middle and back to the forest, every one of the nine tiles in turn. The
// frame-time number is measured on it (README.md), and the playtest's ball
// rolls on ground that is in because the camera is beside it (a tile
// streams in round the camera, #1889).
//
// The ground under the camera is always in, so it reads `terrain_height`
// as it goes, and holds its height over the highest of the snow just
// ahead, eased, so it climbs before a ridge rather than into it.

const CHASE = 80.0;        // seconds after the ball, then the tour
const BLEND = 6.0;         // seconds the one hands over to the other
const SPEED = 60.0;        // the tour, metres a second
const ABOVE = 45.0;        // metres over the snow ahead
const STEP = 20.0;         // metres between the tour's points

// The tour, in plan: a closed loop through every tile, from the west end
// of the valley's forest, eased through its corners (Catmull-Rom)
const WAYPOINTS = [
    [-2050.0, -2150.0], [-700.0, -2350.0], [700.0, -2050.0], [2100.0, -2250.0],
    [2350.0, -800.0], [2150.0, 800.0], [1700.0, 2000.0], [600.0, 2750.0],
    [-500.0, 2700.0], [-1650.0, 2050.0], [-2300.0, 800.0], [-2100.0, -500.0],
    [-700.0, -300.0], [600.0, 200.0], [900.0, -900.0], [-600.0, -1400.0],
];

// The flight's state, which its functions reach as `this`
let st = #{ tour: [], lengths: [], total: 0.0, eye: [], alt: -1.0, ball: #{ x: 0.0, y: 0.0, z: 0.0 } };

fn catmull(a, b, c, d, t) {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * (2.0 * b + (c - a) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2 + (3.0 * b - a - 3.0 * c + d) * t3)
}

// The loop sampled every STEP metres or so, with its running length
fn lay_tour() {
    let w = global::WAYPOINTS;
    let n = w.len();
    let points = [];
    for i in 0..n {
        let a = w[(i + n - 1) % n];
        let b = w[i];
        let c = w[(i + 1) % n];
        let d = w[(i + 2) % n];
        let span = sqrt((c[0] - b[0]) * (c[0] - b[0]) + (c[1] - b[1]) * (c[1] - b[1]));
        let k = (span / global::STEP).floor().to_int();
        if k < 1 {
            k = 1;
        }
        for j in 0..k {
            let t = j.to_float() / k.to_float();
            points.push([catmull(a[0], b[0], c[0], d[0], t), catmull(a[1], b[1], c[1], d[1], t)]);
        }
    }
    points.push(points[0]);
    let run = [0.0];
    for i in 1..points.len() {
        let p = points[i - 1];
        let q = points[i];
        run.push(run[i - 1] + sqrt((q[0] - p[0]) * (q[0] - p[0]) + (q[1] - p[1]) * (q[1] - p[1])));
    }
    this.tour = points;
    this.lengths = run;
    this.total = run[run.len() - 1];
}

// The tour's point `s` metres along it
fn along(s) {
    let s = s % this.total;
    let lo = 0;
    let hi = this.lengths.len() - 1;
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if this.lengths[mid] <= s {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let span = max(this.lengths[hi] - this.lengths[lo], 0.001);
    let t = (s - this.lengths[lo]) / span;
    let p = this.tour[lo];
    let q = this.tour[hi];
    [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]
}

// Where the tour puts the eye and what it looks at, `s` metres along
fn tour_at(s) {
    let here = this.along(s);
    let ahead = this.along(s + 140.0);
    // The highest of the snow from here to 120 m on
    let top = terrain_height(here[0], here[1]);
    for k in 1..=4 {
        let p = this.along(s + 30.0 * k.to_float());
        top = max(top, terrain_height(p[0], p[1]));
    }
    let want = top + global::ABOVE;
    if this.alt < 0.0 {
        this.alt = want;
    }
    this.alt += (want - this.alt) * min(1.0, delta_time() * 1.2);
    // Never under the snow underfoot
    this.alt = max(this.alt, terrain_height(here[0], here[1]) + 12.0);
    let look = terrain_height(ahead[0], ahead[1]) + global::ABOVE * 0.4;
    [here[0], this.alt, here[1], ahead[0], look, ahead[1]]
}

// Behind and above the ball, eased, looking at it (where it last was, once
// it has gone)
fn chase_at() {
    let ball = get_entity("ball");
    if entity_exists(ball) {
        this.ball = get_position(ball);
    }
    let p = this.ball;
    let want = [p.x + 10.0, p.y + 16.0, p.z + 42.0];
    if this.eye.len() == 0 {
        this.eye = want;
    }
    let k = min(1.0, delta_time() * 2.0);
    let e = this.eye;
    let e = [e[0] + (want[0] - e[0]) * k, e[1] + (want[1] - e[1]) * k, e[2] + (want[2] - e[2]) * k];
    this.eye = e;
    [e[0], max(e[1], terrain_height(e[0], e[2]) + 4.0), e[2], p.x, p.y, p.z]
}

fn on_update() {
    if st.tour.len() == 0 {
        st.lay_tour();
    }
    let t = total_time();
    let view = if t < global::CHASE {
        st.chase_at()
    } else {
        let into = t - global::CHASE;
        let flown = st.tour_at(into * global::SPEED);
        if into < global::BLEND {
            // From the chase to the tour, eased
            let c = st.chase_at();
            let f = into / global::BLEND;
            let f = f * f * (3.0 - 2.0 * f);
            let mixed = [];
            for i in 0..6 {
                mixed.push(c[i] + (flown[i] - c[i]) * f);
            }
            mixed
        } else {
            flown
        }
    };
    set_camera_position(view[0], view[1], view[2]);
    set_camera_target(view[3], view[4], view[5]);
}
