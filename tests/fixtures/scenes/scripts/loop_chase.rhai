// A craft flies a loop and the camera rides behind it (#2343): written
// for tests/fixtures/scenes/camera_up_loop.scene.toml, not copied from an
// example.
//
// The craft keeps no state of its own: each frame it reads its rotation
// and position back from its transform, pitches nose-up about its own
// right (a turn on the right of quat_mul is about the body's axes), and
// moves along its new nose. 90 degrees a second at 30 m/s is a loop of
// 19.1 m radius that takes 4 s, upside down at the top at 2 s.
//
// The camera sits behind and above the craft in the craft's own frame and
// names the craft's up as the top of the picture, so at the top of the
// loop the meadow is overhead and the craft is still the right way up on
// screen. Without set_camera_up the camera keeps world +Y up: the picture
// turns over as the nose passes vertical.

fn on_update() {
    let me = self_entity();
    let dt = delta_time();

    let pitch = quat_from_axis_angle(vec3(1.0, 0.0, 0.0), 90.0 * dt);
    let q = quat_mul(get_rotation_quat(me), pitch);
    let p = vec_add_scaled(get_position(me), quat_forward(q), 30.0 * dt);
    set_rotation_quat(me, q.x, q.y, q.z, q.w);
    set_position(me, p.x, p.y, p.z);

    let nose = quat_forward(q);
    let up = quat_up(q);
    let eye = vec_add_scaled(vec_add_scaled(p, nose, -9.0), up, 2.5);
    let ahead = vec_add_scaled(p, nose, 12.0);
    set_camera_position(eye.x, eye.y, eye.z);
    set_camera_target(ahead.x, ahead.y, ahead.z);
    set_camera_up(up.x, up.y, up.z);
}
