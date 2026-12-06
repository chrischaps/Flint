//! #2071: `--mute` is silent (`flint capture` passed it until #2067 gave
//! a stepped run no device and a kept mix the flag would quiet); a game with its own bus under the main track plays a loop on
//! it and, as Soundings' director does, fades its music in with
//! `set_bus_volume("music", 1.0)` and its master with
//! `set_bus_volume("master", 1.0)`. The flags are parsed as `flint-player`
//! parses them and handed over as `prepare` does; the engine mixes down
//! the browser's worklet link, and what it sent is rendered by the
//! worklet's own mixer: the device's ear. No window, no GPU, no sound card.

use super::scene_entry::SceneEntry;
use super::PlayerApp;
use clap::CommandFactory;
use flint_audio::engine::AudioEngine;
use flint_audio::remote::Link;
use flint_core::project::{SchemaDirs, SchemaSource};
use flint_core::vfs::{self, MemorySource};
use std::sync::Arc;

const MANIFEST: &str = r#"[project]
id = "soundings_like"

[audio.buses.world]

[audio.buses.weather]
parent = "world"
"#;

/// Frame 0: a loop on each of the game's buses and the score on music,
/// the music faded in; frame 2: the master too.
const DIRECTOR: &str = r#"
let frame = 0;
fn on_update() {
    if frame == 0 {
        play_sound("hum", #{ bus: "world", looping: true, volume: 0.4 });
        play_sound("hum", #{ bus: "weather", looping: true, volume: 0.4 });
        play_sound("hum", #{ bus: "music", looping: true, volume: 0.4 });
        set_bus_volume("music", 1.0);
        set_bus_volume("world", 1.0);
    }
    if frame == 2 { set_bus_volume("master", 1.0); }
    frame += 1;
}
"#;

const SCENE: &str = r#"[scene]
name = "Soundings, in small"

[entities.director.script]
source = "director.rhai"
"#;

/// The player's package flags on `words`, as `PlayerCli` reads them.
fn flags(words: &[&str]) -> flint_package::PackageFlags {
    let mut line = vec!["flint-player", "game/scenes/sea.scene.toml"];
    line.extend_from_slice(words);
    let matches = crate::packages::player_flags(crate::PlayerCli::command())
        .try_get_matches_from(line)
        .expect("the flags parse");
    crate::packages::read_player_flags(&matches).expect("the packages' flags read")
}

/// How loud the worklet's mixer plays the scene over its first ten frames
/// with `words` on the command line: RMS of the left side over the last
/// 40 quanta, each frame's commands handed over first.
fn heard_with(words: &[&str]) -> f32 {
    let path = "game/scenes/sea.scene.toml";
    let registry = flint_schema::SchemaRegistry::new();
    let (world, file) = flint_scene::load_scene(path, &registry).expect("the scene loads");
    let mut app = PlayerApp::new(world, path.into(), false, None, None);
    flags(words).put_in(&mut app.core.resources);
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
    app.core.clock.frame_step = Some(1.0 / 30.0);
    let hum: Vec<f32> = (0..44_100)
        .map(|i| (i as f32 * 0.0627).sin() * 0.5)
        .collect();
    let mut engine = AudioEngine::silent();
    engine
        .load_sound_from_samples("hum", 44_100, &[&hum])
        .unwrap();
    let link = Link::default();
    engine.start_remote(link.clone());
    app.test_audio().engine = engine;
    app.enter_scene(SceneEntry::Start)
        .expect("the scene starts");
    assert!(app.test_audio().engine.bus("weather").is_some());

    let mut mixer = flint_audio_worklet::Mixer::new(48_000).unwrap();
    let (mut sum, mut n) = (0.0f32, 0usize);
    for frame in 0..10 {
        app.tick();
        let out = link.take();
        for l in &out.loads {
            mixer.load_sound(l.id, l.sample_rate, l.channels, &l.samples);
        }
        mixer.apply(&out.batch);
        for _ in 0..12 {
            let left = &mixer.render(128)[..128];
            if frame >= 6 {
                sum += left.iter().map(|s| s * s).sum::<f32>();
                n += left.len();
            }
        }
    }
    (sum / n as f32).sqrt()
}

#[test]
fn a_muted_run_of_a_game_with_its_own_buses_sends_no_sound_whatever_its_scripts_set() {
    let mut files = MemorySource::new();
    files.insert("game/flint.toml", MANIFEST);
    files.insert("game/scenes/sea.scene.toml", SCENE);
    files.insert("game/scripts/director.rhai", DIRECTOR);
    vfs::scoped(Arc::new(files), || {
        let open = heard_with(&[]);
        // What `flint capture` passed before #2071: the built-in two
        let old_capture = heard_with(&["--music-volume", "0", "--sfx-volume", "0"]);
        // What #2071 passed
        let muted = heard_with(&["--mute"]);
        eprintln!(
            "[2071] RMS: no flags {open:.4}, old capture flags {old_capture:.4}, --mute {muted:.4}"
        );

        assert!(open > 0.1, "the scene is heard with no flags: {open}");
        assert!(
            old_capture > 0.05,
            "the volume flags leave a game's own buses playing: {old_capture}"
        );
        assert!(
            old_capture < open,
            "...and music stays down after the script's set_bus_volume: {old_capture} vs {open}"
        );
        assert_eq!(muted, 0.0, "--mute sends nothing to the device");
    });
}
