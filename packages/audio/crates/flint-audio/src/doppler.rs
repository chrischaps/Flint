//! Doppler (#2075): a placed sound heard higher while it and the listener
//! close on each other and lower while they part, by how fast each moves
//! along the line between them.
//!
//! A sound's `doppler` factor scales both speeds, as OpenAL's does: 0 is
//! none (every sound's default, unless `flint.toml`'s `[audio] doppler`
//! says otherwise), 1 is physical, more exaggerates. The rate is
//! `(c - f·v_listener) / (c - f·v_source)`, each speed the part of a
//! velocity along the line from the source to the listener, `c` the speed
//! of sound. Velocities come from where things are frame to frame
//! ([`Motion`]), smoothed, so physics stepping at 60 Hz under a 144 Hz
//! frame doesn't make the pitch flutter, and zeroed across a jump.

use glam::Vec3;

/// The speed of sound in air at 20 °C, metres a second.
pub const SPEED_OF_SOUND: f32 = 343.0;

/// A move faster than this in one frame, metres a second, is a jump (a
/// cut, a teleport, a respawn) and not motion: half the speed of sound.
/// Its velocity is taken as 0, so a cut is never heard as a swoop.
pub const JUMP_SPEED: f32 = SPEED_OF_SOUND * 0.5;

/// Each of the two smoothing stages' time constant, seconds: together
/// they follow a change of speed in about a quarter of a second and pass
/// almost none of a fixed step's frame-to-frame ripple.
pub const SMOOTHING: f32 = 0.06;

/// The pitch Doppler may move a sound to, as a factor of its own: an octave
/// either way, for an exaggerated factor or a speed near the jump limit.
pub const RATIO_RANGE: std::ops::RangeInclusive<f64> = 0.5..=2.0;

/// The factors a sound takes: 0 (none) to 10 (very exaggerated).
pub const FACTOR_RANGE: std::ops::RangeInclusive<f64> = 0.0..=10.0;

/// A factor as given, held to [`FACTOR_RANGE`]; not a number is none.
pub fn factor(f: f64) -> f64 {
    if f.is_finite() {
        f.clamp(*FACTOR_RANGE.start(), *FACTOR_RANGE.end())
    } else {
        0.0
    }
}

/// The project's Doppler factor from a manifest's `[audio] doppler`: what
/// every placed sound takes when it names none. 0 (none) when the manifest
/// doesn't say. `file` names the manifest in the error.
pub fn from_manifest(tables: &toml::Table, file: &str) -> flint_core::Result<f64> {
    let Some(value) = tables
        .get(crate::bus::MANIFEST_TABLE)
        .and_then(|audio| audio.get("doppler"))
    else {
        return Ok(0.0);
    };
    flint_core::toml_util::toml_f64(value)
        .filter(|f| FACTOR_RANGE.contains(f))
        .ok_or_else(|| {
            flint_core::FlintError::AudioError(format!(
                "{file}: [audio] doppler: should be a number from {} (none) to {} (1 is physical)",
                FACTOR_RANGE.start(),
                FACTOR_RANGE.end()
            ))
        })
}

/// [`from_manifest`] of a project's `flint.toml`; 0 with none.
pub fn for_project(project: &flint_core::project::Project) -> flint_core::Result<f64> {
    match crate::bus::read_manifest(project)? {
        Some((tables, shown)) => from_manifest(&tables, &shown),
        None => Ok(0.0),
    }
}

/// How something heard or hearing moves: where it was last frame and its
/// smoothed velocity.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Motion {
    last: Option<Vec3>,
    /// The first smoothing stage
    rough: Vec3,
    velocity: Vec3,
}

impl Motion {
    /// It is at `at`, `dt` seconds after the last step. A first step, or a
    /// `dt` of 0, only notes where it is; a move faster than [`JUMP_SPEED`]
    /// is a jump, and stops it.
    pub fn step(&mut self, at: Vec3, dt: f32) {
        if !at.is_finite() {
            return;
        }
        let Some(last) = self.last.filter(|_| dt > 0.0 && dt.is_finite()) else {
            self.last.get_or_insert(at);
            return;
        };
        self.last = Some(at);
        let raw = (at - last) / dt;
        if raw.length() > JUMP_SPEED {
            self.rough = Vec3::ZERO;
            self.velocity = Vec3::ZERO;
            return;
        }
        let follow = 1.0 - (-dt / SMOOTHING).exp();
        self.rough += (raw - self.rough) * follow;
        self.velocity += (self.rough - self.velocity) * follow;
    }

    /// Forget where it was and how it moved: across a camera cut.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Its smoothed velocity, metres a second.
    pub fn velocity(&self) -> Vec3 {
        self.velocity
    }
}

/// The playback-rate factor of a sound at `source` moving at `source_v`,
/// heard by a listener at `listener` moving at `listener_v`, with Doppler
/// `factor` (0 is always 1).
pub fn ratio(factor: f64, source: Vec3, source_v: Vec3, listener: Vec3, listener_v: Vec3) -> f64 {
    if factor <= 0.0 {
        return 1.0;
    }
    let line = listener - source;
    let distance = line.length();
    // Not a number counts as at the ear
    if distance.is_nan() || distance <= 1e-3 {
        return 1.0;
    }
    let toward = line / distance;
    let c = SPEED_OF_SOUND as f64;
    // Each held short of the speed of sound, where the formula breaks
    let along = |v: Vec3| (v.dot(toward) as f64 * factor).clamp(-0.9 * c, 0.9 * c);
    let (source, listener) = (along(source_v), along(listener_v));
    ((c - listener) / (c - source)).clamp(*RATIO_RANGE.start(), *RATIO_RANGE.end())
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: f64 = SPEED_OF_SOUND as f64;

    #[test]
    fn a_source_coming_is_higher_and_going_is_lower_by_the_physical_ratio() {
        let ear = Vec3::ZERO;
        let at = Vec3::new(-50.0, 0.0, 0.0);
        let coming = ratio(1.0, at, Vec3::new(20.0, 0.0, 0.0), ear, Vec3::ZERO);
        let going = ratio(1.0, -at, Vec3::new(20.0, 0.0, 0.0), ear, Vec3::ZERO);
        assert!((coming - C / (C - 20.0)).abs() < 1e-9, "{coming}");
        assert!((going - C / (C + 20.0)).abs() < 1e-9, "{going}");
        // A listener running at a still source: (c + v) / c
        let running = ratio(1.0, at, Vec3::ZERO, ear, Vec3::new(-20.0, 0.0, 0.0));
        assert!((running - (C + 20.0) / C).abs() < 1e-9, "{running}");
        // Across the line it moves, no shift; off, none; at the ear, none
        let across = ratio(1.0, at, Vec3::new(0.0, 0.0, 20.0), ear, Vec3::ZERO);
        assert!((across - 1.0).abs() < 1e-9);
        assert_eq!(ratio(0.0, at, Vec3::X * 20.0, ear, Vec3::ZERO), 1.0);
        assert_eq!(ratio(1.0, ear, Vec3::X * 20.0, ear, Vec3::ZERO), 1.0);
        // Twice the factor is twice the speed
        let doubled = ratio(2.0, at, Vec3::X * 20.0, ear, Vec3::ZERO);
        assert!((doubled - C / (C - 40.0)).abs() < 1e-9);
        // Held to an octave
        assert_eq!(ratio(10.0, at, Vec3::X * 150.0, ear, Vec3::ZERO), 2.0);
    }

    #[test]
    fn motion_smooths_a_fixed_step_and_stops_at_a_jump() {
        // Physics steps at 60 Hz under 144 Hz frames: the position moves
        // on some frames and not others, the mean 20 m/s.
        let mut m = Motion::default();
        let (frame, step) = (1.0 / 144.0, 1.0 / 60.0);
        let mut worst = 0.0f32;
        for i in 0..432 {
            let t = i as f32 * frame;
            let stepped = (t / step).floor() * step;
            m.step(Vec3::new(20.0 * stepped, 0.0, 0.0), frame);
            if t > 1.5 {
                worst = worst.max((m.velocity().x - 20.0).abs());
            }
        }
        assert!(worst < 0.6, "within 3% of 20 m/s: off by {worst}");
        // A jump of 50 m in a frame stops it at once, and it picks up again
        m.step(Vec3::new(500.0, 0.0, 0.0), frame);
        assert_eq!(m.velocity(), Vec3::ZERO);
        m.reset();
        m.step(Vec3::ZERO, frame);
        assert_eq!(m.velocity(), Vec3::ZERO, "a first step only notes");
        m.step(Vec3::new(1.0, 0.0, 0.0), 0.0);
        assert_eq!(m.velocity(), Vec3::ZERO, "no time, no speed");
    }

    #[test]
    fn the_projects_factor_is_read_from_its_manifest() {
        let read = |text: &str| from_manifest(&text.parse().unwrap(), "flint.toml");
        assert_eq!(read("").unwrap(), 0.0, "none unless it says");
        assert_eq!(
            read("[audio]\ndoppler = 1").unwrap(),
            1.0,
            "an integer reads"
        );
        assert_eq!(read("[audio]\ndoppler = 0.5").unwrap(), 0.5);
        let err = read("[audio]\ndoppler = -1").unwrap_err().to_string();
        assert!(err.contains("flint.toml: [audio] doppler"), "{err}");
        assert!(read("[audio]\ndoppler = \"on\"").is_err());
        // The buses' reader takes the key beside them
        let both: toml::Table = "[audio]\ndoppler = 1\n[audio.buses.voice]\nvolume = 0.5"
            .parse()
            .unwrap();
        assert!(crate::Buses::from_manifest(&both, "flint.toml").is_ok());
    }

    #[test]
    fn a_factor_is_held_to_its_range() {
        assert_eq!(factor(-1.0), 0.0);
        assert_eq!(factor(f64::NAN), 0.0);
        assert_eq!(factor(1.0), 1.0);
        assert_eq!(factor(50.0), 10.0);
    }
}
