//! #2101: a script reads an `audio_source`'s sound by its entity, live. A
//! lamp-keeper logs what it can ask of two buoys (one near, one far) and a
//! radio that isn't placed: the mixer's level, the level where each sound
//! is made, the volume, the pitch and the pitch heard, and the sources
//! `playing_sounds` lists. As `script_meter_tests.rs` does, the engine
//! mixes down the browser's worklet link, what it sent is applied to the
//! worklet's own mixer, and its report comes back up the link as the page
//! posts it, so the levels are measured. No window, no GPU, no sound card.

use super::scene_entry::SceneEntry;
use super::PlayerApp;
use flint_audio::engine::AudioEngine;
use flint_audio::remote::Link;
use flint_audio_worklet::Mixer;
use flint_core::project::{SchemaDirs, SchemaSource};
use flint_core::vfs::{self, MemorySource};
use serde_json::Value;
use std::sync::Arc;

const SCENE: &str = r#"[scene]
name = "Lamps"

[entities.keeper.script]
source = "keeper.rhai"

[entities.near.transform]
position = [0.0, 1.0, -3.0]

[entities.near.audio_source]
file = "bell"
loop = true
min_distance = 1.0
max_distance = 60.0

[entities.far.transform]
position = [0.0, 1.0, -40.0]

[entities.far.audio_source]
file = "bell"
loop = true
min_distance = 1.0
max_distance = 60.0

[entities.radio.audio_source]
file = "bell"
loop = true
spatial = false
volume = 0.5
pitch = 1.5
"#;

const KEEPER: &str = r#"
let frame = 0;
fn on_update() {
    let read = |name| {
        let id = get_entity(name);
        let l = audio_level(id);
        #{
            rms: l.rms,
            source_rms: l.source_rms,
            source_peak: l.source_peak,
            volume: audio_volume(id),
            pitch: audio_pitch(id),
            heard: audio_heard_pitch(id),
        }
    };
    test_log(`f${frame}`, #{
        near: read.call("near"),
        far: read.call("far"),
        radio: read.call("radio"),
        keeper: audio_level(get_entity("keeper")).peak,
        keeper_volume: audio_volume(get_entity("keeper")),
        sources: playing_sounds(#{ kind: "source" }).len(),
        flat_sources: playing_sounds(#{ kind: "source", placed: false }).map(|s| s.name),
        all: playing_sounds(#{ kind: "all" }).len(),
        scripts: playing_sounds().len(),
    });
    frame += 1;
}
"#;

/// A tone at `hz`, mono, a second long, at half scale.
fn tone(hz: f32) -> Vec<f32> {
    (0..44_100)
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
        files.insert("game/flint.toml", "[project]\nid = \"lamps\"\n");
        files.insert("game/scenes/lamps.scene.toml", SCENE);
        files.insert("game/scripts/keeper.rhai", KEEPER);
        vfs::scoped(Arc::new(files), || {
            let path = "game/scenes/lamps.scene.toml";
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
            engine
                .load_sound_from_samples("bell", 44_100, &[&tone(441.0)])
                .unwrap();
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

    /// One frame of the game, the mixer fed what the engine sent and
    /// rendering a frame's worth, then its report back up the link.
    fn frame(&mut self) {
        self.app.tick();
        let out = self.link.take();
        for l in &out.loads {
            self.mixer
                .load_sound(l.id, l.sample_rate, l.channels, &l.samples);
        }
        self.mixer.apply(&out.batch);
        for _ in 0..20 {
            self.mixer.render(128);
        }
        let values = self.mixer.report().to_vec();
        self.link.receive_report(0.0, &values);
        for _ in 0..40 {
            self.mixer.render(128);
        }
        let values = self.mixer.report().to_vec();
        self.link.receive_report(0.0, &values);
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

/// The issue's first done-when, live: the level of an `audio_source` read
/// by its entity, the mixer's falling with distance and the one at the
/// source the same near and far.
#[test]
fn a_script_reads_each_sources_level_by_its_entity_near_and_far() {
    Stage::run(|stage| {
        for _ in 0..6 {
            stage.frame();
        }
        let f = stage.logged(5);
        let (near, far, radio) = (&f["near"], &f["far"], &f["radio"]);
        let full_rms = 0.5 / 2f64.sqrt();

        assert!(num(near, "rms") > 0.0, "the mixer hears the near buoy: {f}");
        assert!(num(far, "rms") > 0.0, "and the far one: {f}");
        assert!(
            num(near, "rms") > 3.0 * num(far, "rms"),
            "the far one quieter in the mix: {f}"
        );
        for (name, b) in [("near", near), ("far", far)] {
            let (rms, peak) = (num(b, "source_rms"), num(b, "source_peak"));
            assert!((rms - full_rms).abs() < 0.01, "{name} at its source: {rms}");
            assert!((peak - 0.5).abs() < 0.01, "{name} at its source: {peak}");
            assert_eq!(num(b, "volume"), 1.0);
            assert_eq!((num(b, "pitch"), num(b, "heard")), (1.0, 1.0));
        }
        // Unplaced, at half volume and pitch 1.5: the mixer and the source
        // agree, and nothing moves its pitch
        let source = num(radio, "source_rms");
        assert!((source - full_rms * 0.5).abs() < 0.01, "{radio}");
        assert!(
            (num(radio, "rms") / source - 1.0).abs() < 0.05,
            "the mixer {} against the source {source}",
            num(radio, "rms")
        );
        assert_eq!(num(radio, "volume"), 0.5);
        assert_eq!((num(radio, "pitch"), num(radio, "heard")), (1.5, 1.5));

        // An entity with no sound reads silence and -1
        assert_eq!(num(&f, "keeper"), 0.0);
        assert_eq!(num(&f, "keeper_volume"), -1.0);

        // Listed as sources, not as the scripts'
        assert_eq!(num(&f, "sources"), 3.0);
        assert_eq!(f["flat_sources"], serde_json::json!(["bell"]));
        assert_eq!(num(&f, "all"), 3.0);
        assert_eq!(
            num(&f, "scripts"),
            0.0,
            "playing_sounds() means what it did"
        );
    });
}
