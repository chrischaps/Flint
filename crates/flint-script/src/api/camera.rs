//! The `camera` module: where the 3D camera is and looks, and the
//! overrides a script puts on it, applied by the host after the script
//! batch (ADR 0116). The sprite plane's follow camera is `camera_2d`.
//! And who the game is played as (`flint_runtime::PlayerView`, ADR 0138
//! decision 4, #1667), which the camera, the cursor and the interactables
//! go by: a script's own controller says so here.

use super::builder::kind::{Bool, Entity, EntityOrNone, Map, Num};
use super::builder::ScriptApi;
use rhai::Dynamic;

fn xyz(v: [f32; 3]) -> rhai::Map {
    let mut map = rhai::Map::new();
    map.insert("x".into(), Dynamic::from(v[0] as f64));
    map.insert("y".into(), Dynamic::from(v[1] as f64));
    map.insert("z".into(), Dynamic::from(v[2] as f64));
    map
}

pub(crate) fn register(api: &mut ScriptApi) {
    let mut m = api.module("camera");

    m.func("get_camera_position", "The camera's position in the world.")
        .returns(Map, "#{x, y, z}")
        .run(|call, ()| xyz(call.ctx_ref().camera_position));

    m.func("get_camera_direction", "The camera's forward vector.")
        .returns(Map, "#{x, y, z}, unit length")
        .run(|call, ()| xyz(call.ctx_ref().camera_direction));

    m.func(
        "set_camera_position",
        "Put the camera at a point, overriding its rig.",
    )
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .run(|call, (x, y, z)| {
        call.ctx().requests.camera.position = Some([x as f32, y as f32, z as f32]);
    });

    m.func(
        "set_camera_target",
        "Point the camera at a point, overriding its rig.",
    )
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .run(|call, (x, y, z)| {
        call.ctx().requests.camera.target = Some([x as f32, y as f32, z as f32]);
    });

    m.func(
        "set_camera_fov",
        "The camera's vertical field of view, degrees.",
    )
    .arg("fov", Num)
    .run(|call, (fov,)| {
        call.ctx().requests.camera.fov = Some(fov as f32);
    });

    m.func(
        "set_camera_orthographic",
        "Switch the camera between orthographic (true) and perspective (false).",
    )
    .arg("enabled", Bool)
    .run(|call, (enabled,)| {
        call.ctx().requests.camera.orthographic = Some(enabled);
    });

    m.func(
        "set_camera_ortho_height",
        "The orthographic camera's half-height in world units.",
    )
    .arg("height", Num)
    .run(|call, (height,)| {
        call.ctx().requests.camera.ortho_height = Some(height as f32);
    });

    m.func(
        "set_camera_roll",
        "Roll the camera about its view axis, radians.",
    )
    .arg("radians", Num)
    .run(|call, (radians,)| {
        call.ctx().requests.camera.roll = Some(radians as f32);
    });

    m.func(
        "set_camera_up",
        "Say which world direction is the top of the frame this frame, in place of +Y: a \
         cockpit's or a chase camera's own up, so the view can look straight up or down and \
         fly inverted. A roll is then measured from it. A direction of no length is ignored.",
    )
    .arg("x", Num)
    .arg("y", Num)
    .arg("z", Num)
    .run(|call, (x, y, z)| {
        let up = [x as f32, y as f32, z as f32];
        if up.iter().map(|c| c * c).sum::<f32>() > 1e-12 {
            call.ctx().requests.camera.up = Some(up);
        }
    });

    // ── Who the game is played as (#1667) ──
    m.func(
        "set_player",
        "Say who the game is played as: on_interact and find_nearest_interactable measure \
         from that entity, until a script says another or the scene changes. () for no \
         player. For a script's own controller; a character_controller or a chase_camera \
         already says its own, and this replaces it.",
    )
    .arg("id", EntityOrNone)
    .run(|call, (id,)| {
        let c = call.ctx();
        // At once for the rest of this batch, and to the host's view after
        c.player = id;
        c.player_request.player = Some(id);
    });

    m.func(
        "player",
        "Who the game is played as: what set_player said, or the scene's controller.",
    )
    .returns(Entity, "its id, or -1 when there is no player")
    .run(|call, ()| {
        let c = call.ctx_ref();
        c.player
            .filter(|id| c.try_world().is_some_and(|w| w.contains(*id)))
            .map_or(-1, |id| id.raw() as i64)
    });

    m.func(
        "set_mouse_look",
        "Say whether the player looks with the mouse. From on_init the scene opens with the \
         cursor captured; later a left click captures it, and closing the debug panels does. \
         It doesn't move the cursor itself: that is set_cursor_captured.",
    )
    .arg("on", Bool)
    .run(|call, (on,)| {
        call.ctx().player_request.mouse_look = Some(on);
    });
}
