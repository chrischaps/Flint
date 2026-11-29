// ─── footsteps.rhai ──────────────────────────────────────
// Plays footstep sounds at regular intervals when the player
// is moving. Faster interval when sprinting. Picks from the
// 4 step samples in audio/ (footstep_stone_1..4.ogg), never
// the same one twice in a row: with only four, a repeat is
// heard as a stutter, and a walk should sound like a walk.

let step_timer = 0.0;
let step_interval = 0.4;
let sprint_interval = 0.25;
let num_steps = 4;
let last_step = 0;

fn on_update() {
    let dt = delta_time();

    // Check if any movement key is pressed
    let moving = is_action_pressed("move_forward")
              || is_action_pressed("move_backward")
              || is_action_pressed("move_left")
              || is_action_pressed("move_right");

    if !moving {
        step_timer = 0.0;
        return;
    }

    let sprinting = is_action_pressed("sprint");
    let interval = if sprinting { sprint_interval } else { step_interval };

    step_timer += dt;
    if step_timer >= interval {
        step_timer -= interval;
        // Draw from the samples other than the last one: pick among
        // num_steps - 1 and step over the last (the first step may
        // be any of them).
        let pool = if last_step > 0 { num_steps - 1 } else { num_steps };
        let idx = to_int(floor(random() * pool)) + 1;
        if idx > pool { idx = pool; }
        if last_step > 0 && idx >= last_step { idx += 1; }
        last_step = idx;
        let file = "audio/footstep_stone_" + idx + ".ogg";
        play_sound(file, 0.5);
    }
}
