#![allow(clippy::disallowed_methods)] // writes the player's settings into a --save-dir on the disk, which is what the player reads
//! #2153: the player's saved volumes hold from a run's first sample.
//!
//! A `--frame-step` run as FlintKart's race start was recorded: the mixer
//! on the game clock (`Output::Stepped`, opened as `PlayerApp` is made),
//! the player's volumes read from the `--save-dir`'s `audio.user.toml` at
//! the scene's entry, the run's `--music-volume` / `--sfx-volume` at the
//! first build, then a loop on sfx and one on music from `on_init`, and the
//! mix kept as `--sound-out` keeps it. No window, no GPU, no sound card.

use super::scene_entry::SceneEntry;
use super::PlayerApp;
use clap::CommandFactory;
use flint_core::project::{SchemaDirs, SchemaSource};
use flint_core::vfs::{self, MemorySource};
use flint_package::sound::Output;
use std::path::Path;
use std::sync::Arc;

const MANIFEST: &str = "[project]\nid = \"kart_like\"\n";

/// The engine and the music from the first frame, then the music and the
/// master set with no fade, as a race's start does before its music fades
/// in (each a frame's tween).
const START: &str = r#"
fn on_init() {
    play_sound("hum", #{ bus: "sfx", looping: true, volume: 0.8 });
    play_sound("hum", #{ bus: "music", looping: true, volume: 0.8 });
    set_bus_volume("music", 0.25);
    set_bus_volume("master", 1.0);
}
"#;

const SCENE: &str = r#"[scene]
name = "Race start"

[entities.starter.script]
source = "start.rhai"
"#;

/// The first quarter second of the run, stereo, with `saved` as the
/// player's `audio.user.toml` (none for `None`).
fn first_frames(save_dir: &Path, saved: Option<&str>) -> Vec<f32> {
    let _ = std::fs::remove_dir_all(save_dir);
    std::fs::create_dir_all(save_dir).unwrap();
    if let Some(text) = saved {
        std::fs::write(save_dir.join("audio.user.toml"), text).unwrap();
    }
    let path = "game/scenes/race.scene.toml";
    let registry = flint_schema::SchemaRegistry::new();
    let (world, file) = flint_scene::load_scene(path, &registry).expect("the scene loads");
    let mut app = PlayerApp::with_audio(world, path.into(), false, None, None, Output::Stepped);
    // The flags as `flint-player` reads them, none given: the run's
    // scales at 1, applied at the first build as in every run
    let line = ["flint-player", path];
    let matches = crate::packages::player_flags(crate::PlayerCli::command())
        .try_get_matches_from(line)
        .expect("the flags parse");
    crate::packages::read_player_flags(&matches)
        .expect("the packages' flags read")
        .put_in(&mut app.core.resources);
    app.apply_scene_settings(&file);
    app.set_schemas(
        registry,
        SchemaDirs {
            dirs: Vec::new(),
            source: SchemaSource::Flags,
            dropped: Vec::new(),
            packages: None,
        },
    );
    app.core.clock.frame_step = Some(1.0 / 60.0);
    app.launch.save_dir = Some(save_dir.to_path_buf());
    let hum: Vec<f32> = (0..44_100)
        .map(|i| (i as f32 * 0.0627).sin() * 0.5)
        .collect();
    let engine = &mut app.test_audio().engine;
    engine
        .load_sound_from_samples("hum", 44_100, &[&hum])
        .unwrap();
    assert!(engine.keep_mix(), "a stepped run keeps its mix");
    app.enter_scene(SceneEntry::Start)
        .expect("the scene starts");
    for _ in 0..15 {
        app.tick();
    }
    app.test_audio().engine.take_mix().expect("kept").samples
}

/// The first frame that isn't silence, and the loudest sample.
fn heard(mix: &[f32]) -> (Option<usize>, f32) {
    let first = mix.iter().position(|s| *s != 0.0).map(|i| i / 2);
    (first, mix.iter().fold(0.0f32, |m, s| m.max(s.abs())))
}

#[test]
fn a_stepped_run_is_silent_from_its_first_sample_under_saved_volumes_of_nothing() {
    let save_dir =
        std::env::temp_dir().join(format!("flint-2153-first-frame-{}", std::process::id()));
    let mut files = MemorySource::new();
    files.insert("game/flint.toml", MANIFEST);
    files.insert("game/scenes/race.scene.toml", SCENE);
    files.insert("game/scripts/start.rhai", START);
    vfs::scoped(Arc::new(files), || {
        let unity = first_frames(&save_dir, None);
        let (first, peak) = heard(&unity);
        eprintln!("[2153] unity: first sound at frame {first:?}, peak {peak:.4}");
        assert!(peak > 0.3, "the two loops are heard at unity: {peak}");
        let ones = first_frames(
            &save_dir,
            Some("[buses]\nmaster = 1.0\nmusic = 1.0\nsfx = 1.0\n"),
        );
        assert!(
            unity
                .iter()
                .zip(&ones)
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "volumes saved at 1 are the run with none"
        );
        for saved in [
            "[buses]\nmaster = 0.0\n",
            "[buses]\nmusic = 0.0\nsfx = 0.0\n",
        ] {
            let mix = first_frames(&save_dir, Some(saved));
            assert_eq!(mix.len(), unity.len());
            assert_eq!(
                heard(&mix),
                (None, 0.0),
                "{saved}: digital silence from sample 0"
            );
        }
    });
    let _ = std::fs::remove_dir_all(&save_dir);
}
