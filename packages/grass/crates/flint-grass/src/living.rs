//! The grass package's `[with.living]` part (#1742, ADR 0141 section 8):
//! woozy grass (#252). A field with `grass.wooze` sways on the wooze
//! field's clock instead of the wall clock, and is combed each beat by the
//! noise shallow wooze moves meshes by. The clock is living's: its
//! subsystem (and the scene viewer's field clocks) lend the field's beat
//! where the viewer stands, a `flint_wooze::shallow::ViewerBeat`, and the
//! grass feature reads it here at `prepare`, so living names no grass.
//! (The comb was living's `GrassWooze`, filled into the renderer's
//! `grass_time` and `grass_wooze` until this move.)

use flint_core::field_frame::ShallowWoozeDraw;
use flint_render::feature::FeatureInputs;
use flint_wooze::shallow::ViewerBeat;

/// The sway's clock and the comb of grass that asks for the field with
/// `(amplitude, wavelength)` (`GrassConfig::wooze_comb`), from the beat
/// living lent this frame; neither without one (no field, or a build that
/// runs no living subsystem), and the wind keeps the frame's clock.
pub fn comb(
    inputs: &FeatureInputs<'_>,
    (amplitude, wavelength): (f32, f32),
) -> (Option<f32>, Option<ShallowWoozeDraw>) {
    match inputs.get::<ViewerBeat>() {
        Some(beat) => (beat.sway_time(), beat.comb(amplitude, wavelength)),
        None => (None, None),
    }
}

/// `grass.wooze` does nothing without a field, which would otherwise be a
/// silent way for a meadow to keep the wall clock: said once at the scene's
/// entry, where living's subsystem said it before #1742.
pub fn warn_without_a_field(asks: bool, tables: &toml::Table) {
    if asks && !tables.contains_key("wooze") {
        tracing::warn!(
            "grass.wooze is on and this scene has no [wooze] table, so the grass keeps the wall clock: give it one to opt in"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_wooze::{WoozeField, WoozeSample};

    /// The comb takes the field's beat, and is the authored comb at the
    /// field's share of it; with no beat lent there is none.
    #[test]
    fn the_comb_is_the_lent_beats() {
        assert_eq!(comb(&FeatureInputs::default(), (0.2, 3.0)), (None, None));
        let field = WoozeField::new(WoozeSample {
            amplitude: 0.5,
            step: 0.5,
            ..WoozeSample::NEUTRAL
        });
        let mut beat = ViewerBeat::default();
        beat.advance(&field, [0.0; 3], 1.0 / 60.0, 1.0 / 60.0);
        let mut inputs = FeatureInputs::default();
        inputs.give(&beat);
        let (time, comb) = comb(&inputs, (0.2, 3.0));
        assert_eq!(time, beat.sway_time());
        let comb = comb.unwrap();
        assert_eq!((comb.amplitude, comb.wavelength), (0.1, 3.0));
    }
}
