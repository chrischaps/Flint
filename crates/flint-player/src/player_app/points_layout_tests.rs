//! A HUD laid out in points whatever the window (#2113): which scale wins,
//! and that it is worked out again from the frame's size, as a window's
//! resize asks. The window's own path (egui's zoom from the scale) was
//! checked by hand: see the PR.

use super::PlayerApp;
use flint_core::project::UiPoints;
use flint_ecs::FlintWorld;

fn app() -> PlayerApp {
    PlayerApp::new(FlintWorld::new(), "x.scene.toml".into(), false, None, None)
}

#[test]
fn the_flag_then_the_runs_layout_then_the_projects_and_else_the_display() {
    let mut app = app();
    app.launch.window_size = (1920, 1080);
    assert_eq!(
        app.pinned_pixels_per_point(),
        None,
        "nothing said: the display's"
    );

    app.core.project.ui_points = UiPoints::new(Some(1280.0), None);
    assert_eq!(
        app.pinned_pixels_per_point(),
        Some(1.5),
        "flint.toml's 1280"
    );

    app.launch.points = UiPoints::new(Some(960.0), None);
    assert_eq!(
        app.pinned_pixels_per_point(),
        Some(2.0),
        "--points-wide 960"
    );

    app.launch.pixels_per_point = Some(1.0);
    assert_eq!(
        app.pinned_pixels_per_point(),
        Some(1.0),
        "--pixels-per-point"
    );
}

#[test]
fn the_scale_follows_the_frames_size() {
    let mut app = app();
    app.core.project.ui_points = UiPoints::new(Some(1280.0), Some(720.0));
    for ((w, h), ppp) in [
        ((1280, 720), 1.0),
        ((1920, 1080), 1.5),
        ((2560, 1440), 2.0),
        // An ultra-wide stops at the height's scale: 1720 x 720 points
        ((3440, 1440), 2.0),
    ] {
        app.launch.window_size = (w, h);
        assert_eq!(app.pinned_pixels_per_point(), Some(ppp), "{w}x{h}");
    }
}
