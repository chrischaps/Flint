// A comet: it circles the stone where it was placed, at the radius it was
// placed at, rising and falling as it goes. Its `trail` does the rest.
//
// The orbit is a function of the game clock alone, so every run, and every
// capture of it, flies the same path.

let radius = 1.0;
let phase = 0.0;
let base_y = 0.0;

fn on_init() {
    let me = self_entity();
    let p = get_position(me);
    radius = sqrt(p.x * p.x + p.z * p.z);
    phase = atan(p.z, p.x);
    base_y = p.y;
}

fn on_update() {
    let me = self_entity();
    let t = total_time();
    // The same speed along the path whatever the radius
    let a = phase + t * 7.0 / radius;
    let y = base_y + sin(t * 1.7 + phase * 3.0) * 1.4;
    set_position(me, cos(a) * radius, y, sin(a) * radius);
}
