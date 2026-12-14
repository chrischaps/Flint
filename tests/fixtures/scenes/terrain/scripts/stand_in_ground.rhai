// Stand-in Ground's keeper (#2287). In the first frame the north-east
// tile is out. The crate is put 1 m over terrain_height at a point on it,
// with no hold, as a ski game's restart puts its skier: physics holds it
// there while the tile is out (#1975). Half a second on, the point is held
// in (#1990); the crate lands and comes to rest. Logged: what the ground
// read while out and once in, the in tile's corner (what the point read
// before #2287), where the crate was put, waited and rests.

const X = 800.0;   // on the north-east tile, 300 m and more from the camera's
const Z = 900.0;

let put_at = -1.0;
let held = false;

fn on_update() {
    let crate = get_entity("crate");
    let t = total_time();
    if put_at < 0.0 {
        test_log("ready_before", terrain_ready_at(X, Z));
        test_log("read_out", terrain_height(X, Z));
        test_log("corner", terrain_height(512.0, 512.0));
        let y = terrain_height(X, Z) + 1.0;
        set_position(crate, X, y, Z);
        set_velocity(crate, 0.0, 0.0, 0.0);
        set_angular_velocity(crate, 0.0, 0.0, 0.0);
        test_log("put", y);
        put_at = t;
    } else if !held && t - put_at >= 0.5 {
        test_log("waited", get_position(crate).y);
        terrain_hold(X, Z, 10.0);
        held = true;
    } else if held && t - put_at >= 4.0 {
        let p = get_position(crate);
        test_log("ready_after", terrain_ready_at(X, Z));
        test_log("read_in", terrain_height(X, Z));
        test_log("rest", p.y);
        test_log("over_ground", p.y - terrain_height(p.x, p.z));
        test_pass();
    }
}
