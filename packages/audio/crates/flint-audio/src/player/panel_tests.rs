//! The Audio panel draws a full mix, in words that fit it (#2076).

use super::*;
use crate::engine::account::{Asker, Placed};
use crate::pan::Falloff;
use crate::Bus;
use flint_core::Vec3;

/// The width a column of panels opens at, points.
const COLUMN: f32 = 300.0;

fn bus(index: usize, name: &str, duck: Option<DuckLine>) -> BusLine {
    let bus = [Bus::SFX, Bus::MUSIC][index];
    BusLine {
        bus,
        name: name.to_string(),
        depth: index,
        game: 0.8,
        player: 0.5,
        duck,
        lowpass: LOWPASS_OPEN,
        own: 0.4,
        total: 0.4,
    }
}

fn duck(now_db: f64) -> DuckLine {
    DuckLine {
        under: "signal".to_string(),
        by_db: -12.0,
        down: now_db < 0.0,
        now_db,
    }
}

fn playing(distance: f32, culled: bool) -> Playing {
    Playing {
        sound: "audio/hum.wav".to_string(),
        bus: Bus::SFX,
        volume: 0.5,
        pitch: 1.0,
        placed: Some(Placed {
            position: Vec3::new(0.0, 0.0, 0.0),
            falloff: Falloff {
                min: 2.5,
                max: 16.0,
                rolloff: 2.0,
            },
            distance,
            gain: 0.42,
        }),
        asker: Asker::Source,
        entity: None,
        looping: true,
        culled,
    }
}

#[test]
fn the_panel_draws_a_full_mix() {
    let mut panel = AudioDebugPanel {
        drawing: true,
        ..Default::default()
    };
    panel.mix = MixView {
        counts: Some(MixCounts::default()),
        buses: vec![bus(0, "sfx", None), bus(1, "music", Some(duck(-7.5)))],
        playing: (0..ROWS + 3)
            .map(|i| (playing(i as f32, i % 2 == 0), Some("beacon".to_string())))
            .collect(),
        marks: vec![Mark {
            kind: MarkKind::Refused,
            sound: "bell".to_string(),
            bus: Bus::SFX,
            position: Vec3::new(0.0, 0.0, 0.0),
            distance: Some(40.0),
            at: web_time::Instant::now(),
        }],
        ..Default::default()
    };
    panel.mix.report.unknown_buses.insert("muzic".into(), 2);
    let mut widths = Vec::new();
    for mix in [panel.mix.clone(), MixView::default()] {
        panel.mix = mix;
        let ctx = egui::Context::default();
        #[allow(clippy::disallowed_methods)]
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let column = egui::vec2(COLUMN, f32::INFINITY);
            let drawn = ui.allocate_ui(column, |ui| panel.ui(ui));
            widths.push(drawn.response.rect.width());
        });
        output.textures_delta.clear();
    }
    assert!(!panel.is_dirty(), "drawing ticks nothing");
    // A column opens 300 points wide: the panel doesn't push it wider
    assert!(widths.iter().all(|w| *w <= COLUMN + 0.5), "{widths:?}");
}

#[test]
fn the_words_say_what_is_heard() {
    assert_eq!(duck_words(&duck(0.0)), ("under signal".to_string(), false));
    assert_eq!(duck_words(&duck(-7.5)), ("-7.5 dB".to_string(), true));
    assert_eq!(lowpass_words(LOWPASS_OPEN), None);
    assert_eq!(lowpass_words(800.0).as_deref(), Some("800 Hz"));
    assert_eq!(lowpass_words(2500.0).as_deref(), Some("2.5 kHz"));
    assert_eq!(where_words(&playing(5.0, false)), "5.0 m · 0.42");
    assert_eq!(where_words(&playing(18.0, true)), "18.0 > 16 m");
    let flat = Playing {
        placed: None,
        pitch: 0.96,
        ..playing(5.0, false)
    };
    assert_eq!(where_words(&flat), "not placed");
    assert_eq!(level_words(&playing(5.0, false)), "0.50");
    assert_eq!(level_words(&flat), "0.50 ×0.96");
    assert_eq!(short_name("audio/hum.wav"), "hum");
    assert_eq!(short_name(".hidden"), ".hidden");
}

/// A scene with a sound, or a script, has the panel; a still one has none.
#[test]
fn a_scene_that_can_make_a_sound_has_the_panel() {
    let mut world = FlintWorld::new();
    world.spawn("floor").unwrap();
    let has = |world: &FlintWorld| {
        for_scene(&PanelScene {
            world,
            scene_path: "x.scene.toml",
        })
        .is_some()
    };
    assert!(!has(&world));
    let director = world.spawn("director").unwrap();
    let script: toml::Value = toml::toml! { source = "director.rhai" }.into();
    world.set_component(director, comp::SCRIPT, script).unwrap();
    assert!(has(&world));
}
