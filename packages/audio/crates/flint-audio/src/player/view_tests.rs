//! The audio view's lines (#2076): each sphere where its source reaches,
//! what is heard told from what isn't, and the one-shots' marks.

use super::*;
use crate::remote::Link;
use flint_package::Resources;

const EYE: ViewEye = ViewEye {
    position: [0.0, 0.0, 0.0],
    forward: [0.0, 0.0, -1.0],
};

fn world(sources: &[(&str, &str)]) -> FlintWorld {
    let mut world = FlintWorld::new();
    for (name, text) in sources {
        let id = world.spawn(*name).unwrap();
        let table: toml::Table = toml::from_str(text).unwrap();
        for (component, data) in table {
            world.set_component(id, &component, data).unwrap();
        }
    }
    world
}

fn lines(
    world: &mut FlintWorld,
    resources: &mut Resources,
    live: bool,
) -> (Vec<WorldLine>, String) {
    let mut out = Vec::new();
    let said = draw(&mut ViewCx {
        world,
        resources,
        live,
        models: None,
        eye: EYE,
        out: &mut out,
    });
    (out, said.unwrap())
}

const NEAR: &str = "[transform]\nposition = [0, 0, -8]\n\
     [audio_source]\nfile = \"hum.wav\"\nvolume = 0.0\nmin_distance = 2.5\nmax_distance = 16.0\n";
const FAR: &str = "[transform]\nposition = [60, 0, 0]\n\
     [audio_source]\nfile = \"hum.wav\"\nbus = \"music\"\n";
const FLAT: &str = "[audio_source]\nfile = \"bed.wav\"\nspatial = false\n";

#[test]
fn a_capture_draws_each_placed_sources_two_spheres() {
    let mut world = world(&[("near", NEAR), ("flat", FLAT)]);
    let (out, said) = lines(&mut world, &mut Resources::new(), false);
    assert!(
        said.starts_with("audio view: 1 placed sound, 1 within earshot"),
        "{said}"
    );
    let reach = |width: f32| -> Vec<f32> {
        out.iter()
            .filter(|l| l.thickness == width && l.b != [0.0, 0.0, -8.0])
            .map(|l| {
                let [x, y, z] = l.a;
                Vec3::new(x, y, z + 8.0).length()
            })
            .collect()
    };
    let (min, max) = (reach(MIN_WIDTH), reach(MAX_WIDTH));
    assert_eq!(min.len(), RING * 3);
    assert_eq!(max.len(), RING / 2 * 3, "every other segment");
    assert!(min.iter().all(|r| (r - 2.5).abs() < 1e-3));
    assert!(max.iter().all(|r| (r - 16.0).abs() < 1e-3));
    let [r, g, b, _] = bus_color(Bus::SFX);
    assert!(out.iter().all(|l| l.color[..3] == [r, g, b]));
}

/// A sound past its max is a dashed faint line, in its own bus's colour,
/// and the line starts clear of the eye.
#[test]
fn what_is_not_heard_is_dashed() {
    let mut world = world(&[("near", NEAR), ("far", FAR)]);
    let (out, said) = lines(&mut world, &mut Resources::new(), false);
    assert!(said.contains("2 placed sounds, 1 within earshot"), "{said}");
    let listening: Vec<&WorldLine> = out.iter().filter(|l| l.thickness == LISTEN_WIDTH).collect();
    let (heard, dashed): (Vec<&WorldLine>, Vec<&WorldLine>) =
        listening.into_iter().partition(|l| l.b == [0.0, 0.0, -8.0]);
    assert_eq!(heard.len(), 1);
    assert_eq!(heard[0].a, [0.0, -BELOW, -AHEAD]);
    assert!(dashed.len() > 20, "{}", dashed.len());
    let [r, g, b, _] = bus_color(Bus::MUSIC);
    assert!(dashed.iter().all(|l| l.color == [r, g, b, 0.3]));
}

/// Ears away from the camera (a walker's eye while a script flies the
/// camera, #2098) are drawn where they are, and the lines start from them;
/// ears at the camera are not drawn.
#[test]
fn ears_away_from_the_camera_are_marked_and_heard_from() {
    let reaches = [Reach {
        position: Vec3::new(0.0, 0.0, -8.0),
        falloff: Falloff {
            min: 2.5,
            max: 16.0,
            rolloff: DEFAULT_ROLLOFF,
        },
        bus: Bus::SFX,
        culled: false,
    }];
    let ears_lines = |out: &[WorldLine]| out.iter().filter(|l| l.color == EARS).count();
    let mut out = Vec::new();
    let away = Vec3::new(5.0, 1.0, 3.0);
    draw_reaches(&reaches, Some(away), EYE, ViewParts::default(), &mut out);
    assert_eq!(ears_lines(&out), RING * 3, "a sphere at the ears");
    let heard: Vec<&WorldLine> = out
        .iter()
        .filter(|l| l.thickness == LISTEN_WIDTH && l.b == [0.0, 0.0, -8.0])
        .collect();
    assert_eq!(heard.len(), 1);
    assert_eq!(heard[0].a, [5.0, 1.0, 3.0], "heard from the ears");
    for at_camera in [None, Some(Vec3::new(0.0, 0.0, 0.0))] {
        let mut out = Vec::new();
        draw_reaches(&reaches, at_camera, EYE, ViewParts::default(), &mut out);
        assert_eq!(ears_lines(&out), 0, "{at_camera:?}");
    }
}

#[test]
fn a_part_switched_off_draws_nothing() {
    let mut world = world(&[("near", NEAR)]);
    let mut resources = Resources::new();
    resources.insert(ViewParts {
        reach: false,
        listening: false,
        marks: true,
    });
    let (out, _) = lines(&mut world, &mut resources, false);
    assert!(out.is_empty());
}

#[test]
fn a_run_marks_its_one_shots_and_greys_what_is_culled() {
    let mut system = AudioSystem::silent();
    let engine = &mut system.engine;
    engine
        .load_sound_from_samples("hum.wav", 44_100, &[&[0.1; 44_100]])
        .unwrap();
    engine.start_remote(Link::default());
    engine.create_listener(Vec3::new(0.0, 0.0, 0.0)).unwrap();
    for x in [4.0, 90.0] {
        engine
            .play_at_position("hum.wav", Vec3::new(x, 0.0, 0.0), 1.0, 1.0)
            .unwrap();
    }
    let looping = FAR.replace("bus", "loop = true\nbus");
    let mut world = world(&[("far", &looping)]);
    system.sync.sync_new_sources(&world, &mut system.engine);
    system
        .sync
        .cull_inaudible(system.engine.listener_position());
    let mut resources = Resources::new();
    let boxed: Box<dyn flint_package::sound::Sound> = Box::new(system);
    resources.insert(boxed);
    let (out, said) = lines(&mut world, &mut resources, true);
    // The culled source, and the one-shot as it plays
    assert!(said.contains("2 placed sounds, 1 within earshot"), "{said}");
    let grey = out.iter().filter(|l| l.color[..3] == CULLED[..3]).count();
    assert!(grey >= RING * 3, "{grey}");
    let marks: Vec<&WorldLine> = out.iter().filter(|l| l.thickness == MARK_WIDTH).collect();
    let red: Vec<_> = marks
        .iter()
        .filter(|l| l.color[..3] == REFUSED[..3])
        .collect();
    assert_eq!((marks.len(), red.len()), (5, 2), "a cross and an X");
    let half = (red[0].a[1] - red[0].b[1]).abs() / 2.0;
    assert!((half - 90.0 * MARK_SHARE).abs() < 1e-3, "{half}");
}
