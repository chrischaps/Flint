//! Where a 2D sprite goes (#1665: flint-render's `bitmap_font` held these
//! until the sprite package took the components): the nine anchors a
//! `screen_anchor` pins to, the clip a `ui_fill` makes, and each
//! component's value list, which a test holds to the package's schemas.

/// `sprite.mode`'s values (`schemas/components/sprite.toml` lists the same;
/// a test holds the two together).
pub const SPRITE_MODES: &[&str] = &["billboard", "sprite2d"];

/// `screen_anchor.anchor`'s values, as [`anchor_origin`] matches them.
pub const SCREEN_ANCHORS: &[&str] = &[
    "top-left",
    "top-center",
    "top-right",
    "center-left",
    "center",
    "center-right",
    "bottom-left",
    "bottom-center",
    "bottom-right",
];

/// `ui_fill.direction`'s values, as [`apply_fill`] matches them.
pub const FILL_DIRECTIONS: &[&str] = &[
    "left_to_right",
    "right_to_left",
    "bottom_to_top",
    "top_to_bottom",
];

/// Compute the screen-space origin for a named anchor point.
///
/// * `half_w` = `ortho_height * aspect_ratio / 2.0`
/// * `half_h` = `ortho_height / 2.0`
///
/// Returns `(ax, ay)` relative to camera center.
pub fn anchor_origin(anchor: &str, half_w: f32, half_h: f32) -> (f32, f32) {
    match anchor {
        "top-left" => (-half_w, half_h),
        "top-center" => (0.0, half_h),
        "top-right" => (half_w, half_h),
        "center-left" => (-half_w, 0.0),
        "center" => (0.0, 0.0),
        "center-right" => (half_w, 0.0),
        "bottom-left" => (-half_w, -half_h),
        "bottom-center" => (0.0, -half_h),
        "bottom-right" => (half_w, -half_h),
        _ => (0.0, 0.0), // default to center
    }
}

/// Apply ui_fill clipping to a sprite's UV rect and dimensions.
///
/// Returns `(new_uv_rect, new_width, new_height, x_offset, y_offset)`.
/// The offsets compensate position so the visible portion stays aligned.
pub fn apply_fill(
    uv_rect: [f32; 4],
    width: f32,
    height: f32,
    value: f32,
    direction: &str,
) -> ([f32; 4], f32, f32, f32, f32) {
    let value = value.clamp(0.0, 1.0);

    match direction {
        "left_to_right" => {
            let new_w = width * value;
            let u_range = uv_rect[2] - uv_rect[0];
            let new_u_max = uv_rect[0] + u_range * value;
            let x_off = -(width - new_w) * 0.5;
            (
                [uv_rect[0], uv_rect[1], new_u_max, uv_rect[3]],
                new_w,
                height,
                x_off,
                0.0,
            )
        }
        "right_to_left" => {
            let new_w = width * value;
            let u_range = uv_rect[2] - uv_rect[0];
            let new_u_min = uv_rect[2] - u_range * value;
            let x_off = (width - new_w) * 0.5;
            (
                [new_u_min, uv_rect[1], uv_rect[2], uv_rect[3]],
                new_w,
                height,
                x_off,
                0.0,
            )
        }
        "bottom_to_top" => {
            let new_h = height * value;
            let v_range = uv_rect[3] - uv_rect[1];
            let new_v_min = uv_rect[3] - v_range * value;
            let y_off = -(height - new_h) * 0.5;
            (
                [uv_rect[0], new_v_min, uv_rect[2], uv_rect[3]],
                width,
                new_h,
                0.0,
                y_off,
            )
        }
        "top_to_bottom" => {
            let new_h = height * value;
            let v_range = uv_rect[3] - uv_rect[1];
            let new_v_max = uv_rect[1] + v_range * value;
            let y_off = (height - new_h) * 0.5;
            (
                [uv_rect[0], uv_rect[1], uv_rect[2], new_v_max],
                width,
                new_h,
                0.0,
                y_off,
            )
        }
        _ => (uv_rect, width, height, 0.0, 0.0),
    }
}

#[cfg(test)]
mod fill_tests {
    use super::*;

    #[test]
    fn fill_left_to_right_half() {
        let (uv, w, h, xo, yo) = apply_fill([0.0, 0.0, 1.0, 1.0], 10.0, 5.0, 0.5, "left_to_right");
        assert!((w - 5.0).abs() < 1e-6);
        assert!((h - 5.0).abs() < 1e-6);
        assert!((uv[2] - 0.5).abs() < 1e-6);
        assert!((xo - -2.5).abs() < 1e-6);
        assert!((yo).abs() < 1e-6);
    }

    #[test]
    fn fill_right_to_left_half() {
        let (uv, w, _h, xo, _yo) =
            apply_fill([0.0, 0.0, 1.0, 1.0], 10.0, 5.0, 0.5, "right_to_left");
        assert!((w - 5.0).abs() < 1e-6);
        assert!((uv[0] - 0.5).abs() < 1e-6);
        assert!((xo - 2.5).abs() < 1e-6);
    }

    #[test]
    fn fill_bottom_to_top_full() {
        let (uv, w, h, xo, yo) = apply_fill([0.0, 0.0, 1.0, 1.0], 10.0, 5.0, 1.0, "bottom_to_top");
        assert!((w - 10.0).abs() < 1e-6);
        assert!((h - 5.0).abs() < 1e-6);
        assert!((uv[1] - 0.0).abs() < 1e-6);
        assert!((xo).abs() < 1e-6);
        assert!((yo).abs() < 1e-6);
    }

    #[test]
    fn fill_top_to_bottom_quarter() {
        let (uv, _w, h, _xo, yo) =
            apply_fill([0.0, 0.0, 1.0, 1.0], 10.0, 8.0, 0.25, "top_to_bottom");
        assert!((h - 2.0).abs() < 1e-6);
        assert!((uv[3] - 0.25).abs() < 1e-6);
        assert!((yo - 3.0).abs() < 1e-6);
    }

    #[test]
    fn fill_clamps_value() {
        let (_, w, _, _, _) = apply_fill([0.0, 0.0, 1.0, 1.0], 10.0, 5.0, 1.5, "left_to_right");
        assert!((w - 10.0).abs() < 1e-6);
        let (_, w2, _, _, _) = apply_fill([0.0, 0.0, 1.0, 1.0], 10.0, 5.0, -0.5, "left_to_right");
        assert!((w2).abs() < 1e-6);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchor_origin_nine_point() {
        let half_w = 8.0;
        let half_h = 5.0;
        let cases = [
            ("top-left", (-half_w, half_h)),
            ("top-center", (0.0, half_h)),
            ("top-right", (half_w, half_h)),
            ("center-left", (-half_w, 0.0)),
            ("center", (0.0, 0.0)),
            ("center-right", (half_w, 0.0)),
            ("bottom-left", (-half_w, -half_h)),
            ("bottom-center", (0.0, -half_h)),
            ("bottom-right", (half_w, -half_h)),
        ];
        for (name, expected) in cases {
            let (ax, ay) = anchor_origin(name, half_w, half_h);
            assert!(
                (ax - expected.0).abs() < 1e-6 && (ay - expected.1).abs() < 1e-6,
                "anchor '{name}': got ({ax}, {ay}), expected {expected:?}"
            );
        }
    }

    /// Each reader's allowed values are its schema's `values` (#802): the
    /// two lists are written twice, so this holds them together.
    #[test]
    fn each_readers_choices_are_its_schemas_values() {
        use crate::components::{SCREEN_ANCHOR, UI_FILL};
        use flint_core::components::{SPRITE, UI_TEXT};
        use flint_render::TEXT_ALIGNS;
        let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
        let values = |component: &str, field: &str| -> Vec<String> {
            let file = schemas.join(format!("components/{component}.toml"));
            let text = std::fs::read_to_string(&file).unwrap();
            let doc: toml::Table = toml::from_str(&text).unwrap();
            doc["component"][component]["fields"][field]["values"]
                .as_array()
                .unwrap_or_else(|| panic!("{component}.{field} lists no values"))
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect()
        };
        for (component, field, reader) in [
            (SPRITE, "mode", SPRITE_MODES),
            (SCREEN_ANCHOR, "anchor", SCREEN_ANCHORS),
            (UI_FILL, "direction", FILL_DIRECTIONS),
            (UI_TEXT, "align", TEXT_ALIGNS),
        ] {
            assert_eq!(
                values(component, field),
                reader,
                "{component}.{field}: the schema's values and the reader's differ"
            );
        }
    }
}
