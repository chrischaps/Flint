// The recipe saved while a streamed range plays (#1950), for
// `terrain_stream_cli.rs`, which plays Stream Flight with this script in
// place of its own, in `flint play` (a playtest watches no file). The
// camera flies the middle row east from x = 40 to x = 700, over the east
// tile, where only that tile is in (the west one it started on went out
// on the way). There it logs the ground and, when `waits`, asks for the
// save and holds until the ground under it moves: the watch built the
// tile in now again. Half a second later (physics has the new
// heightfield) it logs the ground, a ray down and the trunks, then flies
// back west, where the west tile streams in again, logs the same there,
// and quits. Each mark is a log line, `[stream_save] <name> [ground,
// down, trunks]`. A run with the saved recipe from the start (`waits`
// false) logs what this one must.

let waits = true;
let phase = 0;
let base = 0.0;
let since = 0.0;

fn r3(x) {
    (x * 1000.0).round() / 1000.0
}

// The camera 30 m over the snow at x on the middle row; the ground there
fn fly(x) {
    let z = 384.0;
    let ground = terrain_height(x, z);
    set_camera_position(x, ground + 30.0, z);
    set_camera_target(x + 20.0, ground + 22.0, z);
    ground
}

// The ground at x, how far down a ray meets a collider, and the trunks
fn mark(name, x, ground) {
    let hit = raycast(x, ground + 30.0, 384.0, 0.0, -1.0, 0.0, 200.0);
    let down = if hit == () { -1.0 } else { r3(hit.distance) };
    log("[stream_save] " + name + " " + [r3(ground), down, entity_count_with("collider")]);
}

fn on_update() {
    let t = total_time();
    if phase == 0 {
        let x = 40.0 + 40.0 * t;
        if x > 700.0 {
            x = 700.0;
        }
        let ground = fly(x);
        if x >= 700.0 {
            base = ground;
            mark("east", x, ground);
            if waits {
                log("[stream_save] over the east tile: save the recipe now");
            }
            phase = 1;
        }
    } else if phase == 1 {
        let ground = fly(700.0);
        if !waits || ground != base {
            phase = 2;
            since = t;
        }
    } else if phase == 2 {
        let ground = fly(700.0);
        if t - since >= 0.5 {
            mark("rebuilt", 700.0, ground);
            phase = 3;
            since = t;
        }
    } else {
        let x = 700.0 - 40.0 * (t - since);
        if x < 40.0 {
            x = 40.0;
        }
        let ground = fly(x);
        if x <= 40.0 {
            mark("west", x, ground);
            quit_game();
        }
    }
}
