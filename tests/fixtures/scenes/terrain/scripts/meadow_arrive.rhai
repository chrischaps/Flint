// The meadow range's streamed camera (#1923): from deep in the south-west
// tile, where the other three are out, to `meadow_range.scene.toml`'s
// camera over the corner in 2 s, then held there. The tiles it comes
// within 30 m of stream in on the way, each written into the grass field
// as it comes.

fn on_update() {
    let t = min(total_time() / 2.0, 1.0);
    let s = t * t * (3.0 - 2.0 * t);
    let from = [-50.0, 13.0, -46.0];
    let to = [10.0, 13.0, 16.0];
    set_camera_position(
        from[0] + (to[0] - from[0]) * s,
        from[1] + (to[1] - from[1]) * s,
        from[2] + (to[2] - from[2]) * s,
    );
    set_camera_target(0.0, 4.0, 0.0);
}
