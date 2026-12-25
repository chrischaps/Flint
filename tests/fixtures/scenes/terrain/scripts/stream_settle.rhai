// A streamed range's forest from the load (#2382), for
// `terrain_stream_cli.rs`, which plays Stream Flight with this script in
// place of its own, in a free-running `flint play` (no stepped clock: the
// streamer's budget holds), over a copy of the range whose pines hand
// over to impostors 25 m off. The camera holds where the scene's starts,
// over the west tile, the one tile in at the bind. Each frame logs
// `[stream_settle] <frame> [trunks, the farthest trunk's distance]`.
// When `saves`, at frame 3 it asks for the recipe to be saved (the test
// writes it) and runs on until the watch has built the tile again;
// otherwise it quits after a few frames.

let saves = false;
let frame = 0;

fn r3(x) {
    (x * 1000.0).round() / 1000.0
}

fn on_update() {
    let x = 40.0;
    let z = 384.0;
    let ground = terrain_height(x, z);
    set_camera_position(x, ground + 30.0, z);
    set_camera_target(x + 20.0, ground + 22.0, z);
    let farthest = 0.0;
    for id in find_entities_with("collider") {
        let p = get_position(id);
        let d = ((p.x - x) * (p.x - x) + (p.z - z) * (p.z - z)).sqrt();
        if d > farthest {
            farthest = d;
        }
    }
    log("[stream_settle] " + frame + " " + [entity_count_with("collider"), r3(farthest)]);
    if saves && frame == 3 {
        log("[stream_settle] save the recipe now");
    }
    frame += 1;
    if (!saves && frame >= 8) || total_time() >= 20.0 {
        quit_game();
    }
}
