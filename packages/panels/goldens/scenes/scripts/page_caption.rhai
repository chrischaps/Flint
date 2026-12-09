// The panels golden's director (#1898): a caption over the page, and at
// 2 s one cut through the `panels` module, so `--script-time 3` draws the
// page a script laid out. The beat is kept on the director's `story`
// component, since a script's top level runs again before every callback.

fn on_update() {
    let me = self_entity();
    if total_time() < 2.0 || get_field(me, "story", "beat") == 1 {
        return;
    }
    set_field(me, "story", "beat", 1);
    // Two panels: the wide shot, and a dusk close-up whose own
    // post-processing darkens and warms it (keys over the frame's)
    set_panels(#{
        gutter: 16,
        panel: #{
            wide: #{ rect: [0.0, 0.0, 0.5, 1.0] },
            dusk: #{
                rect: [0.5, 0.0, 0.5, 1.0],
                follow: "crate",
                position: [1.4, 1.3, 1.8],
                target: [0.0, 0.7, 0.0],
                fov: 42.0,
                post_process: #{ exposure: 0.4, vignette_intensity: 0.8 },
            },
        },
    });
}

fn on_draw_ui() {
    // A caption box in the page's top left corner, over the wide shot
    let x = 26.0;
    let y = 26.0;
    let text = if get_field(self_entity(), "story", "beat") == 1 {
        "Later, as the light went..."
    } else {
        "Meanwhile, in the clearing..."
    };
    let size = 17.0;
    let w = measure_text(text, size).width + 22.0;
    draw_rect(x, y, w, 32.0, #{ color: "#fbf3d2", layer: 1 });
    draw_rect_outline(x, y, w, 32.0, #{ color: "#16120e", thickness: 2.0, layer: 2 });
    draw_text(x + 11.0, y + 7.0, text, size, #{ color: "#16120e", layer: 3 });
}
