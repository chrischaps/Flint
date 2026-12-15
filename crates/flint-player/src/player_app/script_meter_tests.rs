//! #2068: a script reads the mixer back. A director draws a meter per bus
//! from `bus_level` and logs what else it can ask (the main track's level,
//! a bus's volume and duck, its own sound's level, volume, pitch and place,
//! the voice count) while the game turns music down and a voice line ducks
//! it. As `script_duck_tests.rs` does, the engine mixes down the browser's
//! worklet link, what it sent is applied to the worklet's own mixer, and
//! the mixer's report comes back up the link as the page posts it: the
//! levels the script reads are measured, not modelled. No window, no GPU,
//! no sound card.

use super::scene_entry::SceneEntry;
use super::PlayerApp;
use flint_audio::engine::AudioEngine;
use flint_audio::remote::Link;
use flint_audio_worklet::Mixer;
use flint_core::project::{SchemaDirs, SchemaSource};
use flint_core::vfs::{self, MemorySource};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

const SCENE: &str = r#"[scene]
name = "Meters"

[entities.director.script]
source = "director.rhai"
"#;

const MANIFEST: &str = r#"[project]
id = "meters"

[audio.buses.music]
duck = { under = "voice", by_db = -12, attack = 0.05, release = 0.2 }

[audio.buses.voice]
"#;

/// The bed on music from the first frame; music turned down to a quarter
/// on the fourth; a quiet line (40 dB down) on voice on the seventh, which
/// ducks music; the main track halved on the tenth (#2157). Every frame
/// logs a meter per bus and the rest.
const DIRECTOR: &str = r#"
let frame = 0;
let bed = 0;
fn on_update() {
    if frame == 0 { bed = play_sound("bed", #{ bus: "music", looping: true }); }
    if frame == 3 { set_bus_volume("music", 0.25); }
    if frame == 6 { play_sound("line", #{ bus: "voice", volume: 0.01 }); }
    if frame == 9 { set_bus_volume("master", 0.5); }
    let meters = #{};
    for bus in ["sfx", "music", "voice"] {
        meters[bus] = bus_level(bus).rms;
    }
    test_log(`f${frame}`, #{
        meters: meters,
        main: audio_level(),
        no_bus: bus_level("chorus").peak,
        volume: bus_volume("music"),
        master: bus_volume("master"),
        lowpass: bus_lowpass("music"),
        duck: bus_duck_db("music"),
        all: sounds_playing(),
        on_music: sounds_playing("music"),
        bed: sound_level(bed).rms,
        bed_volume: sound_volume(bed),
        bed_pitch: sound_pitch(bed),
        bed_at: sound_position(bed),
    });
    frame += 1;
}
"#;

/// A tone at `hz`, mono, `secs` long, at half scale.
fn tone(hz: f32, secs: f32) -> Vec<f32> {
    (0..(44_100.0 * secs) as usize)
        .map(|i| (i as f32 * hz * std::f32::consts::TAU / 44_100.0).sin() * 0.5)
        .collect()
}

struct Stage {
    app: PlayerApp,
    link: Link,
    mixer: Mixer,
}

impl Stage {
    fn run(test: impl FnOnce(&mut Stage)) {
        let mut files = MemorySource::new();
        files.insert("game/flint.toml", MANIFEST);
        files.insert("game/scenes/meters.scene.toml", SCENE);
        files.insert("game/scripts/director.rhai", DIRECTOR);
        vfs::scoped(Arc::new(files), || {
            let path = "game/scenes/meters.scene.toml";
            let registry = flint_schema::SchemaRegistry::new();
            let (world, file) = flint_scene::load_scene(path, &registry).expect("the scene loads");
            let mut app = PlayerApp::new(world, path.into(), false, None, None);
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
            let mut engine = AudioEngine::silent();
            for (name, samples) in [("bed", tone(440.0, 1.0)), ("line", tone(440.0, 2.0))] {
                engine
                    .load_sound_from_samples(name, 44_100, &[&samples])
                    .unwrap();
            }
            let link = Link::default();
            engine.start_remote(link.clone());
            app.test_audio().engine = engine;
            app.enter_scene(SceneEntry::Start)
                .expect("the scene starts");
            let mut stage = Stage {
                app,
                link,
                mixer: Mixer::new(48_000).unwrap(),
            };
            test(&mut stage);
            assert_eq!(stage.mixer.errors, 0);
        });
    }

    /// Hand the mixer what the engine sent, and the engine what the mixer
    /// reports, as the page does.
    fn deliver(&mut self) {
        let out = self.link.take();
        for l in &out.loads {
            self.mixer
                .load_sound(l.id, l.sample_rate, l.channels, &l.samples);
        }
        self.mixer.apply(&out.batch);
    }

    fn report(&mut self) {
        let values = self.mixer.report().to_vec();
        self.link.receive_report(0.0, &values);
    }

    /// One frame of the game, then 20 renders to settle a tween and 40
    /// that the next report measures.
    fn frame(&mut self) {
        self.app.tick();
        self.deliver();
        for _ in 0..20 {
            self.mixer.render(128);
        }
        self.report();
        for _ in 0..40 {
            self.mixer.render(128);
        }
        self.report();
    }

    fn logged(&mut self, frame: usize) -> Value {
        let logged = self.app.core.script.test_record().logged;
        logged[&format!("f{frame}")].clone()
    }
}

fn num(m: &Value, key: &str) -> f64 {
    m[key]
        .as_f64()
        .unwrap_or_else(|| panic!("{key} is a number: {m}"))
}

fn meter(m: &Value, bus: &str) -> f64 {
    num(&m["meters"], bus)
}

#[test]
fn a_script_draws_a_meter_per_bus_that_falls_with_set_bus_volume_and_under_a_duck() {
    Stage::run(|stage| {
        stage.frame(); // f0: the bed is asked for
        stage.frame(); // f1: and heard
        let f0 = stage.logged(0);
        assert_eq!(meter(&f0, "music"), 0.0, "nothing plays yet");
        assert_eq!(num(&f0, "bed_volume"), -1.0, "not playing yet");
        assert_eq!(num(&f0, "all"), 0.0);

        let f1 = stage.logged(1);
        // The bed at half scale, music at unity: RMS 0.354.
        let full = meter(&f1, "music");
        assert!((full - 0.3536).abs() < 0.01, "music's meter: {full}");
        assert_eq!(meter(&f1, "sfx"), 0.0, "sfx is silent");
        let main = &f1["main"];
        assert!((num(main, "rms") - full).abs() < 0.005, "{main}");
        assert!((num(main, "rms_left") - num(main, "rms_right")).abs() < 1e-6);
        assert!((num(main, "peak") - 0.5).abs() < 0.01, "{main}");
        assert_eq!(num(&f1, "no_bus"), 0.0, "no such bus reads silence");
        assert_eq!(num(&f1, "volume"), 1.0);
        assert_eq!(num(&f1, "lowpass"), 20_000.0);
        assert_eq!(num(&f1, "duck"), 0.0);
        assert_eq!((num(&f1, "all"), num(&f1, "on_music")), (1.0, 1.0));
        assert!((num(&f1, "bed") - full).abs() < 0.005, "the bed's own");
        assert!((num(&f1, "bed_volume") - 1.0).abs() < 1e-6);
        assert_eq!(num(&f1, "bed_pitch"), 1.0);
        // One frame's 60 renders of 128 at 48 kHz: 0.16 s into the bed.
        let at = num(&f1, "bed_at");
        assert!((at - 60.0 * 128.0 / 48_000.0).abs() < 0.01, "{at}");

        for _ in 2..5 {
            stage.frame(); // f3 turns music down; f4 reads it
        }
        let f4 = stage.logged(4);
        let down = meter(&f4, "music");
        assert!(
            (down / full - 0.25).abs() < 0.01,
            "a quarter: {down} vs {full}"
        );
        assert_eq!(num(&f4, "volume"), 0.25);
        assert!(
            (num(&f4, "bed") - num(&f1, "bed")).abs() < 0.005,
            "the bed itself is as loud"
        );

        for _ in 5..7 {
            stage.frame(); // f6 plays the line
        }
        std::thread::sleep(Duration::from_millis(60)); // the 50 ms attack
        stage.frame(); // f7 reads the duck
        stage.frame();
        let f8 = stage.logged(8);
        let ducked = meter(&f8, "music");
        assert!(
            (ducked / down - 0.2512).abs() < 0.02,
            "twelve decibels down: {ducked} vs {down}"
        );
        assert!((num(&f8, "duck") + 12.0).abs() < 1e-6, "{f8}");
        assert!(meter(&f8, "voice") > 0.0, "the line, very quietly");
        assert!(
            (meter(&f8, "voice") - 0.01 * 0.3536).abs() < 0.001,
            "40 dB down: {f8}"
        );
        assert_eq!((num(&f8, "all"), num(&f8, "on_music")), (2.0, 1.0));

        // #2157: the main track's volume reads back by its bus name, as
        // the game set it, the frame after
        assert_eq!(
            num(&f0, "master"),
            1.0,
            "the main track from the first frame"
        );
        assert_eq!(num(&f8, "master"), 1.0, "untouched by music's own volume");
        stage.frame(); // f9 halves it
        stage.frame();
        assert_eq!(
            num(&stage.logged(9), "master"),
            1.0,
            "read as the frame began"
        );
        assert_eq!(num(&stage.logged(10), "master"), 0.5);
    });
}
