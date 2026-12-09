// The fox (#1625): its pace swells from a walk to a run and back every
// twelve seconds. The run plays on the animator's layer 0 over the walk, so
// the pace is that layer's weight, and the clips' speed rises with it. The
// meadow scrolls past at the pace, each range of hills at its own depth.
// At each footstep the clip passes, a puff of dust lifts from the forefoot
// that landed.

// 0 a walk, 1 a run, over a twelve-second swell
fn pace_at(t) {
    let w = 0.5 - 0.5 * cos(t * 6.2831853 / 12.0);
    // Linger at either end
    w * w * (3.0 - 2.0 * w)
}

fn scroll(name, by, wrap) {
    let id = get_entity(name);
    let p = get_position(id);
    let x = p.x - by;
    if x < -wrap {
        x += 2.0 * wrap;
    }
    set_position(id, x, p.y, p.z);
}

fn on_update() {
    let fox = self_entity();
    let pace = pace_at(total_time());
    set_anim_layer_weight(fox, 0, pace);
    set_anim_speed(fox, 1.0 + 0.55 * pace);
    // The ground's speed under the fox, in world units a second
    let speed = 1.15 + 2.25 * pace;
    let dt = delta_time();
    scroll("hills_far_a", speed * dt * 0.12, 12.0);
    scroll("hills_far_b", speed * dt * 0.12, 12.0);
    scroll("hills_near_a", speed * dt * 0.3, 12.0);
    scroll("hills_near_b", speed * dt * 0.3, 12.0);
    scroll("tuft_a", speed * dt, 6.5);
    scroll("tuft_b", speed * dt, 6.5);
    scroll("tuft_c", speed * dt, 6.5);
}

// The forefoot nearer the ground is the one that landed
fn on_animation_event(clip, event) {
    if event != "footstep" {
        return;
    }
    let near = get_world_position(get_entity("front_near_paw"));
    let far = get_world_position(get_entity("front_far_paw"));
    let foot = if near.y <= far.y { near } else { far };
    // The puffs take turns
    let puff = get_entity("puff_a");
    if get_field(puff, "sprite", "tint")[3] > 0.05 {
        puff = get_entity("puff_b");
    }
    set_position(puff, foot.x - 0.1, foot.y + 0.08, 0.0);
    set_field(puff, "sprite", "width", 0.28);
    set_field(puff, "sprite", "height", 0.2);
    set_field(puff, "sprite", "tint", [1.0, 1.0, 1.0, 0.55]);
    tween(puff, "sprite.width", 0.95, 0.7, "ease_out");
    tween(puff, "sprite.height", 0.5, 0.7, "ease_out");
    tween(puff, "sprite.tint", [1.0, 1.0, 1.0, 0.0], 0.7, "ease_out");
    test_log("footstep", (total_time() * 100.0).round() / 100.0);
    fire_event("footstep");
}
