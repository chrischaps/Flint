//! How many points across a game's HUD is laid out for (#2113):
//! `[project.ui] points_wide` / `points_high` in `flint.toml`, and the
//! `--points-wide` / `--points-high` flags of `flint play`, `flint-player`,
//! `flint playtest` and a shot list's `[capture]`, which say the same thing
//! for one run.
//!
//! A script HUD and the UI documents are drawn in points. With no layout a
//! point is whatever the display's scale factor makes it, so the same HUD
//! is a different share of the picture in every window. A layout makes the
//! scale the frame's size over the points asked for, worked out again as
//! the window is resized:
//!
//! - `points_wide` alone: the frame is that many points across, and as
//!   many down as its shape gives (a 1280-wide HUD on a 1920x1080 window is
//!   1.5 pixels a point, 1280x720 points).
//! - `points_high` alone: the same, down.
//! - Both: the frame is at least that many points each way, so the HUD is
//!   scaled to fit the smaller and never grows past it on an ultra-wide or
//!   a tall window (3440x1440 against 1280x720 is 2 pixels a point,
//!   1720x720 points).

use super::{kind_of, ProjectError};
use std::path::Path;

/// The points a HUD is laid out across, one way or both. Made by
/// [`UiPoints::new`], so each side given is finite and over 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiPoints {
    wide: Option<f32>,
    high: Option<f32>,
}

// Each side is finite (`new`), so two layouts compare equal or not, always
impl Eq for UiPoints {}

impl UiPoints {
    /// A layout of `wide` points across and/or `high` down. `None` when
    /// neither is given, or one given isn't a finite number over 0.
    pub fn new(wide: Option<f32>, high: Option<f32>) -> Option<Self> {
        let ok = |side: Option<f32>| side.is_none_or(|v| v.is_finite() && v > 0.0);
        (ok(wide) && ok(high) && (wide.is_some() || high.is_some())).then_some(Self { wide, high })
    }

    /// The points across asked for, if any.
    pub fn wide(self) -> Option<f32> {
        self.wide
    }

    /// The points down asked for, if any.
    pub fn high(self) -> Option<f32> {
        self.high
    }

    /// Pixels a point for a frame `width` x `height` pixels: its width over
    /// the points across, its height over the points down, or with both the
    /// smaller of the two, so the layout fits. A frame of no size (a
    /// minimised window) is 1.
    pub fn pixels_per_point(self, width: f32, height: f32) -> f32 {
        let across = self.wide.map(|w| width / w);
        let down = self.high.map(|h| height / h);
        let ppp = match (across, down) {
            (Some(a), Some(d)) => a.min(d),
            (Some(a), None) => a,
            (None, Some(d)) => d,
            (None, None) => 1.0,
        };
        if ppp.is_finite() && ppp > 0.0 {
            ppp
        } else {
            1.0
        }
    }

    /// The flags that say this layout, for a child process: `--points-wide
    /// N`, `--points-high N`.
    pub fn flags(self) -> Vec<String> {
        let mut words = Vec::new();
        if let Some(w) = self.wide {
            words.extend(["--points-wide".to_string(), w.to_string()]);
        }
        if let Some(h) = self.high {
            words.extend(["--points-high".to_string(), h.to_string()]);
        }
        words
    }
}

/// The keys `[project.ui]` may hold.
const UI_KEYS: [&str; 2] = ["points_wide", "points_high"];

/// `[project.ui]`: `points_wide` and `points_high`, each a number over 0,
/// at least one of them.
pub(super) fn read_ui_points(file: &Path, value: &toml::Value) -> Result<UiPoints, ProjectError> {
    let bad = |key: &str, message: String| ProjectError::BadUi {
        file: file.to_path_buf(),
        key: key.to_string(),
        message,
    };
    let table = value.as_table().ok_or_else(|| ProjectError::WrongType {
        file: file.to_path_buf(),
        key: "project.ui".into(),
        expected: "a table",
        got: kind_of(value),
    })?;
    if let Some(key) = table.keys().find(|k| !UI_KEYS.contains(&k.as_str())) {
        return Err(bad(
            &format!("project.ui.{key}"),
            "unknown key (the keys are `points_wide` and `points_high`)".into(),
        ));
    }
    let side = |name: &str| -> Result<Option<f32>, ProjectError> {
        let key = format!("project.ui.{name}");
        let Some(v) = table.get(name) else {
            return Ok(None);
        };
        let n = crate::toml_util::toml_f64(v).ok_or_else(|| ProjectError::WrongType {
            file: file.to_path_buf(),
            key: key.clone(),
            expected: "a number of points over 0",
            got: kind_of(v),
        })?;
        if !(n.is_finite() && n > 0.0 && n <= f32::MAX as f64) {
            return Err(bad(&key, format!("{n} is no number of points over 0")));
        }
        Ok(Some(n as f32))
    };
    let (wide, high) = (side("points_wide")?, side("points_high")?);
    UiPoints::new(wide, high).ok_or_else(|| {
        bad(
            "project.ui",
            "says neither `points_wide` nor `points_high`: name one, or leave the table out \
             for the display's own scale"
                .into(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<UiPoints, ProjectError> {
        let doc: toml::Table = text.parse().unwrap();
        read_ui_points(Path::new("flint.toml"), &doc["ui"])
    }

    #[test]
    fn a_width_alone_scales_by_the_frames_width() {
        let ui = UiPoints::new(Some(1280.0), None).unwrap();
        assert_eq!(ui.pixels_per_point(1920.0, 1080.0), 1.5);
        assert_eq!(ui.pixels_per_point(2560.0, 1440.0), 2.0);
        assert_eq!(ui.pixels_per_point(1280.0, 720.0), 1.0);
        // An ultra-wide grows with its width when only the width is said
        assert_eq!(ui.pixels_per_point(3440.0, 1440.0), 3440.0 / 1280.0);
    }

    #[test]
    fn both_sides_fit_the_smaller_so_an_ultra_wide_stops_growing() {
        let ui = UiPoints::new(Some(1280.0), Some(720.0)).unwrap();
        assert_eq!(ui.pixels_per_point(1920.0, 1080.0), 1.5);
        // 3440x1440: 2.69 across, 2 down; 2 fits, 1720x720 points
        assert_eq!(ui.pixels_per_point(3440.0, 1440.0), 2.0);
        // A tall phone, 1080x2340: the width rules
        assert_eq!(ui.pixels_per_point(1080.0, 2340.0), 1080.0 / 1280.0);
    }

    #[test]
    fn a_height_alone_scales_by_the_frames_height() {
        let ui = UiPoints::new(None, Some(720.0)).unwrap();
        assert_eq!(ui.pixels_per_point(1920.0, 1080.0), 1.5);
    }

    #[test]
    fn a_frame_of_no_size_is_one_pixel_a_point() {
        let ui = UiPoints::new(Some(1280.0), Some(720.0)).unwrap();
        assert_eq!(ui.pixels_per_point(0.0, 0.0), 1.0);
    }

    #[test]
    fn a_layout_needs_a_side_and_each_side_over_zero() {
        assert!(UiPoints::new(None, None).is_none());
        assert!(UiPoints::new(Some(0.0), None).is_none());
        assert!(UiPoints::new(Some(f32::NAN), None).is_none());
        assert!(UiPoints::new(Some(1280.0), Some(-1.0)).is_none());
    }

    #[test]
    fn the_table_reads_either_side_as_an_integer_or_a_float() {
        let ui = read("[ui]\npoints_wide = 1280\npoints_high = 720.0\n").unwrap();
        assert_eq!((ui.wide(), ui.high()), (Some(1280.0), Some(720.0)));
        assert_eq!(read("[ui]\npoints_high = 900\n").unwrap().wide(), None);
    }

    #[test]
    fn the_table_refuses_what_it_cant_lay_out() {
        let key = |r: Result<UiPoints, ProjectError>| match r.unwrap_err() {
            ProjectError::BadUi { key, .. } | ProjectError::WrongType { key, .. } => key,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            key(read("[ui]\npoints_wide = 0\n")),
            "project.ui.points_wide"
        );
        assert_eq!(
            key(read("[ui]\npoints_wide = \"1280\"\n")),
            "project.ui.points_wide"
        );
        assert_eq!(key(read("[ui]\nwidth = 1280\n")), "project.ui.width");
        assert_eq!(key(read("[ui]\n")), "project.ui");
        assert_eq!(key(read("ui = 1280\n")), "project.ui");
    }

    #[test]
    fn the_flags_say_the_layout_again() {
        let ui = UiPoints::new(Some(1280.0), Some(720.0)).unwrap();
        assert_eq!(
            ui.flags(),
            ["--points-wide", "1280", "--points-high", "720"]
        );
    }
}
