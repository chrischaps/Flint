// A weaver: it flies a rose-shaped knot around the middle, its own size,
// tilt and speed from where it was placed, so fifteen of them cross each
// other's paths. A function of the game clock alone.

let r = 1.0;
let k = 0.0;
let tilt = 0.0;

fn on_init() {
    let p = get_position(self_entity());
    r = sqrt(p.x * p.x + p.z * p.z);
    k = atan(p.z, p.x);
    tilt = p.y;
}

fn on_update() {
    let t = total_time() * 30.0 / r + k;
    let rose = r * (0.6 + 0.4 * cos(t * 2.5));
    set_position(self_entity(), cos(t) * rose, 4.0 + tilt + sin(t * 1.3) * 2.5, sin(t) * rose);
}
