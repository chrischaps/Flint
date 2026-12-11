//! `--points-wide N` and `--points-high N` (#2113): how many points the HUD
//! is laid out across, for this run, over the project's `[project.ui]`.
//! Apart from `PlayerArgs` so its struct stays small (the debug parser's
//! stack, #990).

use flint_core::project::UiPoints;

/// The HUD's layout for one run, shared by `flint play` and `flint-player`
#[derive(clap::Args, Clone, Debug, Default)]
pub struct PointsArgs {
    /// Lay the HUD and UI documents out N points across, whatever the
    /// window's pixels and the display's scale, again as it is resized:
    /// pixels a point is the window's width over N. Over flint.toml's
    /// `[project.ui] points_wide`; --pixels-per-point wins over both
    #[arg(long, value_name = "N", conflicts_with = "pixels_per_point")]
    pub points_wide: Option<f32>,

    /// The same, down: with --points-wide the HUD fits both, so it stops
    /// growing on an ultra-wide or a tall window
    #[arg(long, value_name = "N", conflicts_with = "pixels_per_point")]
    pub points_high: Option<f32>,
}

impl PointsArgs {
    /// The layout the flags ask for: `None` when neither is given; a side
    /// that is no number over 0 is refused, naming its flag.
    pub fn layout(&self) -> anyhow::Result<Option<UiPoints>> {
        for (flag, side) in [
            ("--points-wide", self.points_wide),
            ("--points-high", self.points_high),
        ] {
            if let Some(n) = side {
                if !(n.is_finite() && n > 0.0) {
                    anyhow::bail!("{flag} must be over 0 (got {n})");
                }
            }
        }
        Ok(UiPoints::new(self.points_wide, self.points_high))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neither_flag_is_no_layout_and_a_side_under_one_point_is_refused() {
        assert_eq!(PointsArgs::default().layout().unwrap(), None);
        let wide = PointsArgs {
            points_wide: Some(1280.0),
            points_high: None,
        };
        let ui = wide.layout().unwrap().unwrap();
        assert_eq!(ui.pixels_per_point(1920.0, 1080.0), 1.5);
        let zero = PointsArgs {
            points_wide: None,
            points_high: Some(0.0),
        };
        assert!(zero
            .layout()
            .unwrap_err()
            .to_string()
            .contains("--points-high"));
    }
}
