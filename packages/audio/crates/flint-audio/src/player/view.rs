//! The `audio` debug view (#2076): `--debug-mode audio` in the player and in
//! `flint render`, and the F3 Audio panel's Draw switch. It shows where the
//! scene's sound is: how far each placed source reaches, which of them the
//! listener can hear, and where a one-shot played or was let go.
//!
//! | what | how |
//! |---|---|
//! | a source's `min_distance` (full volume inside it) | a sphere's three rings, solid |
//! | its `max_distance` (silent past it) | a sphere's three rings, dashed |
//! | what the listener hears | a line from the listener, solid and brighter the more of the sound distance leaves |
//! | what it is too far to hear | the same line, dashed and faint |
//! | a source paused because nobody can hear it | grey |
//! | a one-shot that played | a cross, fading over two seconds |
//! | one refused, past its `max` | a red X where it would have been |
//! | one stolen by the cap | an amber X where it was |
//! | the listener, when it is not the camera (a walker's eye under a script's camera, #2098) | a small white sphere where the ears are |
//!
//! Each is its bus's colour ([`bus_color`]). In the player the sounds
//! scripts place are drawn with the scene's sources, as they play; a capture
//! runs no game, so it draws every `audio_source` as authored, heard from
//! its camera.
//!
//! The lines are the frame's world lines (ADR 0083): depth-tested, so a
//! sphere passes behind what stands in front of it.

use crate::engine::account::{Mark, MarkKind};
use crate::engine::DEFAULT_ROLLOFF;
use crate::pan::Falloff;
use crate::{AudioSystem, Bus, Buses};
use flint_core::components as comp;
use flint_core::world_line::WorldLine;
use flint_core::Vec3;
use flint_ecs::FlintWorld;
use flint_package::debug_view::{ViewCx, ViewEye};

/// What `--debug-mode` calls the view.
pub const VIEW: &str = "audio";

/// What the view shows, for the flag's list.
pub const DOES: &str = "each placed sound's reach, what the listener hears, and one-shots";

/// Each bus's colour in display sRGB, by number (Okabe-Ito's, lightened for
/// a dark scene): the buses past the eighth begin again.
const BUS_COLORS: [[f32; 3]; 8] = [
    [0.337, 0.706, 0.914],
    [0.800, 0.475, 0.655],
    [0.902, 0.624, 0.000],
    [0.300, 0.850, 0.600],
    [0.941, 0.894, 0.259],
    [0.929, 0.447, 0.235],
    [0.400, 0.560, 1.000],
    [0.870, 0.790, 0.680],
];
/// A source paused because nobody can hear it.
pub const CULLED: [f32; 4] = [0.62, 0.62, 0.66, 0.6];
/// A one-shot past its `max` distance, never started.
pub const REFUSED: [f32; 4] = [1.0, 0.27, 0.22, 1.0];
/// A one-shot stopped to make room for another.
pub const STOLEN: [f32; 4] = [1.0, 0.72, 0.15, 1.0];
/// The listener, drawn where it is when that is not the camera (#2098).
pub const EARS: [f32; 4] = [1.0, 1.0, 1.0, 0.9];
/// The listener's sphere, metres.
const EARS_SIZE: f32 = 0.25;

const MIN_WIDTH: f32 = 2.0;
const MAX_WIDTH: f32 = 1.25;
const LISTEN_WIDTH: f32 = 1.5;
const MARK_WIDTH: f32 = 2.5;

/// A ring's segments, a dash being every other one.
const RING: usize = 72;
/// A dashed line's dash and its gap, metres.
const DASH: f32 = 0.35;
/// How far a listening line starts from a listener who is the camera: a
/// line from the eye itself would be a point on the screen.
const AHEAD: f32 = 0.6;
const BELOW: f32 = 0.3;
/// A mark's half size, metres, and the share of its distance from the eye
/// it is at least, so one across a level still shows.
const MARK_SIZE: f32 = 0.2;
const MARK_SHARE: f32 = 0.02;

/// The colour a bus is drawn in, everywhere.
pub fn bus_color(bus: Bus) -> [f32; 4] {
    let [r, g, b] = BUS_COLORS[bus.index() % BUS_COLORS.len()];
    [r, g, b, 1.0]
}

/// What the view draws: a run resource the Audio panel writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewParts {
    /// The spheres.
    pub reach: bool,
    /// The lines from the listener.
    pub listening: bool,
    /// The one-shots' marks.
    pub marks: bool,
}

impl Default for ViewParts {
    fn default() -> Self {
        Self {
            reach: true,
            listening: true,
            marks: true,
        }
    }
}

/// A placed sound, as the view draws it.
struct Reach {
    position: Vec3,
    falloff: Falloff,
    bus: Bus,
    culled: bool,
}

/// What was drawn, for the capture's line.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Drawn {
    sounds: usize,
    heard: usize,
    marks: usize,
}

/// The view's draw.
pub(crate) fn draw(cx: &mut ViewCx) -> Option<String> {
    let parts = cx.resources.get::<ViewParts>().copied().unwrap_or_default();
    let before = cx.out.len();
    let drawn = if let (true, Some(system)) = (cx.live, super::system_of(cx.resources)) {
        let mut reaches = sources(cx.world, system.engine.buses(), |id| {
            system.sync.is_culled(id)
        });
        // What scripts, triggers and a game's Rust have placed
        reaches.extend(system.engine.playing().into_iter().filter_map(|p| {
            p.placed.map(|at| Reach {
                position: at.position,
                falloff: at.falloff,
                bus: p.bus,
                culled: false,
            })
        }));
        let listener = system.engine.listener_position();
        let mut drawn = draw_reaches(&reaches, listener, cx.eye, parts, cx.out);
        if parts.marks {
            drawn.marks = draw_marks(system, cx.eye, cx.out);
        }
        drawn
    } else {
        let buses = cx
            .models
            .and_then(|config| Buses::for_project(&config.project).ok())
            .unwrap_or_default();
        let reaches = sources(cx.world, &buses, |_| false);
        draw_reaches(&reaches, None, cx.eye, parts, cx.out)
    };
    Some(format!(
        "audio view: {}, {} within earshot, as {} lines",
        counted(drawn.sounds, "placed sound"),
        drawn.heard,
        cx.out.len() - before
    ))
}

/// `1 voice`, `3 voices`.
pub(crate) fn counted(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

/// Every placed `audio_source`, at its world position, on its bus (`sfx`
/// for a name that is none, as it plays).
fn sources(
    world: &FlintWorld,
    buses: &Buses,
    culled: impl Fn(flint_core::EntityId) -> bool,
) -> Vec<Reach> {
    world
        .entities_with_component(comp::AUDIO_SOURCE)
        .iter()
        .filter_map(|&id| {
            let source = world.view(id, comp::AUDIO_SOURCE);
            if !source.bool("spatial", true) || source.str("file", "").is_empty() {
                return None;
            }
            let position = world
                .get_world_position(id)
                .unwrap_or_else(|| world.get_transform(id).unwrap_or_default().position);
            let names: Vec<&str> = buses.names().collect();
            Some(Reach {
                position,
                falloff: Falloff {
                    min: source.f32("min_distance", 1.0),
                    max: source.f32("max_distance", 25.0),
                    rolloff: DEFAULT_ROLLOFF,
                },
                bus: buses
                    .get(source.choice("bus", &names, "sfx"))
                    .unwrap_or(Bus::SFX),
                culled: culled(id),
            })
        })
        .collect()
}

/// The spheres and the listening lines. `listener` is `None` where the
/// camera is it.
fn draw_reaches(
    reaches: &[Reach],
    listener: Option<Vec3>,
    eye: ViewEye,
    parts: ViewParts,
    out: &mut Vec<WorldLine>,
) -> Drawn {
    let at_eye = Vec3::new(eye.position[0], eye.position[1], eye.position[2]);
    let ears = listener.unwrap_or(at_eye);
    let from = if (ears - at_eye).length() < AHEAD {
        let f = eye.forward;
        at_eye + Vec3::new(f[0], f[1], f[2]) * AHEAD - Vec3::new(0.0, BELOW, 0.0)
    } else {
        // Ears away from the camera (a walker's eye while a script flies
        // the camera, #2098): where they are, so the lines say whose they are
        if parts.listening {
            sphere(out, ears, EARS_SIZE, EARS, LISTEN_WIDTH, false);
        }
        ears
    };
    let mut drawn = Drawn {
        sounds: reaches.len(),
        ..Default::default()
    };
    for r in reaches {
        let distance = (ears - r.position).length();
        let heard = distance < r.falloff.max && !r.culled;
        drawn.heard += usize::from(heard);
        let [red, green, blue, alpha] = if r.culled { CULLED } else { bus_color(r.bus) };
        let color = |a: f32| [red, green, blue, alpha * a];
        if parts.reach {
            sphere(
                out,
                r.position,
                r.falloff.min,
                color(0.95),
                MIN_WIDTH,
                false,
            );
            sphere(out, r.position, r.falloff.max, color(0.7), MAX_WIDTH, true);
        }
        if parts.listening {
            if heard {
                // Amplitude falls fast and sight is not hearing: its square
                // root keeps a far sound's line in view
                let a = 0.3 + 0.7 * r.falloff.amplitude(distance).sqrt();
                line(out, from, r.position, color(a), LISTEN_WIDTH, false);
            } else {
                line(out, from, r.position, color(0.3), LISTEN_WIDTH, true);
            }
        }
    }
    drawn
}

/// The placed one-shots of the last two seconds.
fn draw_marks(system: &AudioSystem, eye: ViewEye, out: &mut Vec<WorldLine>) -> usize {
    let now = system.engine.sound_now();
    let mut count = 0;
    for mark in system.engine.marks() {
        draw_mark(mark, mark.left(now), eye, out);
        count += 1;
    }
    count
}

fn draw_mark(mark: &Mark, left: f32, eye: ViewEye, out: &mut Vec<WorldLine>) {
    let at = mark.position;
    let away = at - Vec3::new(eye.position[0], eye.position[1], eye.position[2]);
    let size = MARK_SIZE.max(away.length() * MARK_SHARE);
    let mut strokes = |color: [f32; 4], arms: &[Vec3]| {
        let [r, g, b, a] = color;
        for &arm in arms {
            let arm = arm * size;
            line(
                out,
                at - arm,
                at + arm,
                [r, g, b, a * left],
                MARK_WIDTH,
                false,
            );
        }
    };
    match mark.kind {
        MarkKind::Played => strokes(
            bus_color(mark.bus),
            &[
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
            ],
        ),
        MarkKind::Refused | MarkKind::Stolen => {
            // An X facing the eye, whichever side it is seen from
            let side = Vec3::new(-away.z, 0.0, away.x).normalized();
            let up = Vec3::new(0.0, 1.0, 0.0);
            strokes(
                if mark.kind == MarkKind::Refused {
                    REFUSED
                } else {
                    STOLEN
                },
                &[side + up, side - up],
            );
        }
    }
}

/// A sphere as three rings, one about each axis.
fn sphere(
    out: &mut Vec<WorldLine>,
    centre: Vec3,
    radius: f32,
    color: [f32; 4],
    thickness: f32,
    dashed: bool,
) {
    if !(radius.is_finite() && radius > 0.0) {
        return;
    }
    for axis in 0..3 {
        let point = |i: usize| {
            let (s, c) = (std::f32::consts::TAU * i as f32 / RING as f32).sin_cos();
            let (s, c) = (s * radius, c * radius);
            centre
                + match axis {
                    0 => Vec3::new(0.0, c, s),
                    1 => Vec3::new(c, 0.0, s),
                    _ => Vec3::new(c, s, 0.0),
                }
        };
        for i in (0..RING).step_by(if dashed { 2 } else { 1 }) {
            line(out, point(i), point(i + 1), color, thickness, false);
        }
    }
}

fn line(out: &mut Vec<WorldLine>, a: Vec3, b: Vec3, color: [f32; 4], thickness: f32, dashed: bool) {
    let mut push = |a: Vec3, b: Vec3| {
        out.push(WorldLine {
            a: [a.x, a.y, a.z],
            b: [b.x, b.y, b.z],
            color,
            thickness,
        });
    };
    let along = b - a;
    let length = along.length();
    if !dashed || length <= DASH {
        push(a, b);
        return;
    }
    // At most 200 dashes, however far the sound is
    let step = (DASH * 2.0).max(length / 200.0);
    let mut t = 0.0;
    while t < length {
        let end = (t + step * 0.5).min(length);
        push(a + along * (t / length), a + along * (end / length));
        t += step;
    }
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
