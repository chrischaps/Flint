//! What the sprite feature reads of one entity in the renderer's walk
//! (#1665): the code flint-render's `extract.rs` ran for a `sprite` or a
//! `ui_text`, moved whole, so a sprite draws the same bytes. A billboard
//! goes back to the kernel; a 2D sprite, its tiles and its text's glyphs
//! are collected for the batches.

use super::pipeline::Sprite2dInstanceGpu;
use crate::components::{PARALLAX, SCREEN_ANCHOR, UI_FILL};
use crate::layout::{anchor_origin, apply_fill, FILL_DIRECTIONS, SCREEN_ANCHORS, SPRITE_MODES};
use flint_core::components as comp;
use flint_ecs::{ComponentView, FlintWorld};
use flint_render::feature::{Billboard, EntityCx};
use flint_render::{BitmapFont, Glyph, TEXT_ALIGNS};

/// A font's laid-out glyphs as 2D instances: each its atlas cell, `tint`ed,
/// on `layer` (what `BitmapFont::layout_text` made itself before #1665).
fn glyph_instances<'a>(
    font: &'a BitmapFont,
    glyphs: &'a [Glyph],
    tint: [f32; 4],
    layer: i32,
) -> impl Iterator<Item = (String, i32, Sprite2dInstanceGpu)> + 'a {
    glyphs.iter().map(move |g| {
        let instance = Sprite2dInstanceGpu {
            pos_layer: [g.center_x, g.y, 0.5, layer as f32 * 0.01],
            size: [g.width, g.height, 0.0, 0.0],
            uv_rect: g.uv_rect,
            tint,
            // Unturned: text lies square to the screen
            flags: [0.0, 0.0, 1.0, 0.0],
        };
        (font.texture.clone(), layer, instance)
    })
}

/// How a 2D sprite's entity turns and sizes it in the XY plane (#1625): the
/// world matrix's X and Y columns as a scale on each axis and a turn about Z,
/// so a cutout part follows its bone. An entity that is neither turned nor
/// scaled reads `1, 1` and `(1, 0)` exactly, and draws the bytes it did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turn {
    /// Scale along the sprite's own X and Y; Y is negative in a mirrored
    /// frame, so the quad mirrors with it.
    pub scale: [f32; 2],
    /// `cos` and `sin` of the turn about Z.
    pub cos_sin: [f32; 2],
}

impl Turn {
    /// No turn, no scale.
    pub const NONE: Turn = Turn {
        scale: [1.0, 1.0],
        cos_sin: [1.0, 0.0],
    };

    /// The turn a world matrix (column-major) gives a flat 2D quad.
    pub fn of(matrix: &[[f32; 4]; 4]) -> Turn {
        let [ax, ay] = [matrix[0][0], matrix[0][1]];
        let [bx, by] = [matrix[1][0], matrix[1][1]];
        if ax == 1.0 && ay == 0.0 && bx == 0.0 && by == 1.0 {
            return Turn::NONE;
        }
        let sx = (ax * ax + ay * ay).sqrt();
        if sx <= f32::EPSILON {
            return Turn {
                scale: [0.0, 0.0],
                cos_sin: [1.0, 0.0],
            };
        }
        let (c, s) = (ax / sx, ay / sx);
        // Y's length along the turned Y axis: negative when mirrored
        let sy = -s * bx + c * by;
        Turn {
            scale: [sx, sy],
            cos_sin: [c, s],
        }
    }
}

/// Extract a sprite entity (sprite2d or billboard) into draw calls.
pub(super) fn sprite_entity(
    cx: &mut EntityCx<'_>,
    world: &FlintWorld,
    entity_id: flint_core::EntityId,
    sprite: &ComponentView<'_>,
    world_pos: [f32; 3],
    turn: Turn,
    sprite2d_collected: &mut Vec<(String, i32, Sprite2dInstanceGpu)>,
) {
    // Every field through the typed view (ADR 0115): a wrong type or an
    // unknown mode reads as the default and is reported once
    let visible = sprite.bool("visible", true);
    let mode = sprite.choice("mode", SPRITE_MODES, "billboard");

    if visible && mode == "sprite2d" {
        // ── Sprite2D path: collect for batched instanced rendering ──
        sprite2d(
            cx,
            world,
            entity_id,
            sprite,
            world_pos,
            turn,
            sprite2d_collected,
        );
    } else if visible {
        // ── Billboard path: existing per-entity rendering ──
        billboard(cx, entity_id, sprite, world_pos);
    }
}

/// Sprite2D extraction — collect instances for batched rendering.
fn sprite2d(
    cx: &mut EntityCx<'_>,
    world: &FlintWorld,
    entity_id: flint_core::EntityId,
    sprite: &ComponentView<'_>,
    world_pos: [f32; 3],
    turn: Turn,
    sprite2d_collected: &mut Vec<(String, i32, Sprite2dInstanceGpu)>,
) {
    let tex_name = sprite.str("texture", "");
    let width = sprite.f32("width", 1.0) * turn.scale[0];
    let height = sprite.f32("height", 1.0) * turn.scale[1];
    let anchor_y = sprite.f32("anchor_y", 0.0);
    let layer = sprite.i64("layer", 0) as i32;
    let flip_x = sprite.bool("flip_x", false);
    let flip_y = sprite.bool("flip_y", false);
    let tint = sprite.vec4("tint", [1.0, 1.0, 1.0, 1.0]);
    // [x, y, w, h] in pixels
    let source_rect = sprite.vec4("source_rect", [0.0, 0.0, 0.0, 0.0]);

    // Convert source_rect to UV coordinates
    let uv_rect = if source_rect[2] > 0.0 && source_rect[3] > 0.0 {
        // Get texture dimensions for pixel → UV conversion
        let (tw, th) = cx.textures.get_dimensions(tex_name).unwrap_or((1, 1));
        let tw = tw as f32;
        let th = th as f32;
        [
            source_rect[0] / tw,
            source_rect[1] / th,
            (source_rect[0] + source_rect[2]) / tw,
            (source_rect[1] + source_rect[3]) / th,
        ]
    } else {
        // Full texture
        [0.0, 0.0, 1.0, 1.0]
    };

    // ── Screen anchor vs parallax position ──
    let sa = world.view(entity_id, SCREEN_ANCHOR);
    let parallax = world.view(entity_id, PARALLAX);
    let (adjusted_x, adjusted_y, skip_tiling) = if sa.exists() {
        let anchor_name = sa.choice("anchor", SCREEN_ANCHORS, "center");
        let off_x = sa.f32("offset_x", 0.0);
        let off_y = sa.f32("offset_y", 0.0);
        let half_w = cx.view_2d.ortho_height * cx.view_2d.aspect_ratio * 0.5;
        let half_h = cx.view_2d.ortho_height * 0.5;
        let (ax, ay) = anchor_origin(anchor_name, half_w, half_h);
        (
            cx.view_2d.camera_offset[0] + ax + off_x,
            cx.view_2d.camera_offset[1] + ay + off_y,
            true,
        )
    } else {
        let scroll_rate = parallax.f32("scroll_rate", 1.0);
        (
            world_pos[0] + cx.view_2d.camera_offset[0] * (1.0 - scroll_rate),
            world_pos[1] + cx.view_2d.camera_offset[1] * (1.0 - scroll_rate),
            false,
        )
    };

    // ── ui_fill clipping ──
    let (uv_rect, width, height, fill_x_off, fill_y_off) = if let Some(fill) =
        Some(world.view(entity_id, UI_FILL)).filter(|f| f.exists())
    {
        let value = fill.f32("value", 1.0);
        // An unknown direction has always clipped nothing; a value
        // that is no string fills left to right
        let direction = match fill.raw("direction") {
            Some(v) if v.is_str() => fill.opt_choice("direction", FILL_DIRECTIONS).unwrap_or(""),
            _ => fill.choice("direction", FILL_DIRECTIONS, "left_to_right"),
        };
        apply_fill(uv_rect, width, height, value, direction)
    } else {
        (uv_rect, width, height, 0.0, 0.0)
    };

    let final_x = adjusted_x + fill_x_off;
    let final_y = adjusted_y + fill_y_off;

    // ── Parallax tiling (skipped for screen-anchored sprites) ──
    if !skip_tiling {
        let repeat_x = parallax.bool("repeat_x", false);
        let repeat_y = parallax.bool("repeat_y", false);

        if repeat_x || repeat_y {
            let viewport_h = cx.view_2d.ortho_height;
            let viewport_w = viewport_h * cx.view_2d.aspect_ratio;
            let cam_x = cx.view_2d.camera_offset[0];
            let cam_y = cx.view_2d.camera_offset[1];

            let (start_tx, end_tx) = if repeat_x && width > 0.0 {
                let left = cam_x - viewport_w * 0.5;
                let right = cam_x + viewport_w * 0.5;
                let start = ((left - final_x) / width).floor() as i32 - 1;
                let end = ((right - final_x) / width).ceil() as i32 + 1;
                (start, end)
            } else {
                (0, 1)
            };
            let (start_ty, end_ty) = if repeat_y && height > 0.0 {
                let bottom = cam_y - viewport_h * 0.5;
                let top = cam_y + viewport_h * 0.5;
                let start = ((bottom - final_y) / height).floor() as i32 - 1;
                let end = ((top - final_y) / height).ceil() as i32 + 1;
                (start, end)
            } else {
                (0, 1)
            };

            for ty in start_ty..end_ty {
                for tx in start_tx..end_tx {
                    let tile_x = final_x + tx as f32 * width;
                    let tile_y = final_y + ty as f32 * height;
                    let instance = Sprite2dInstanceGpu {
                        pos_layer: [tile_x, tile_y, 0.5, layer as f32 * 0.01],
                        size: [width, height, anchor_y, 0.0],
                        uv_rect,
                        tint,
                        flags: [
                            if flip_x { 1.0 } else { 0.0 },
                            if flip_y { 1.0 } else { 0.0 },
                            turn.cos_sin[0],
                            turn.cos_sin[1],
                        ],
                    };
                    sprite2d_collected.push((tex_name.to_string(), layer, instance));
                }
            }
            return; // tiled sprites already emitted
        }
    }

    // Single sprite instance
    let instance = Sprite2dInstanceGpu {
        pos_layer: [final_x, final_y, 0.5, layer as f32 * 0.01],
        size: [width, height, anchor_y, 0.0],
        uv_rect,
        tint,
        flags: [
            if flip_x { 1.0 } else { 0.0 },
            if flip_y { 1.0 } else { 0.0 },
            turn.cos_sin[0],
            turn.cos_sin[1],
        ],
    };
    sprite2d_collected.push((tex_name.to_string(), layer, instance));

    // ── ui_text: expand text to glyph sprite instances ──
    let ui_text = world.view(entity_id, comp::UI_TEXT);
    if ui_text.exists() {
        let font_path_str = ui_text.str("font", "");
        let text = ui_text.str("text", "");
        let text_size = ui_text.f32("size", 1.0);
        let text_color = ui_text.vec4("color", [1.0, 1.0, 1.0, 1.0]);
        let align = ui_text.choice("align", TEXT_ALIGNS, "left");

        if !font_path_str.is_empty() && !text.is_empty() {
            // Fonts load and upload with the scene's textures
            // (`SceneRenderer::load_ui_font`); one that didn't draws nothing.
            if let Some(font) = cx.font(font_path_str) {
                let glyphs = font.layout_text(text, final_x, final_y, text_size, align);
                sprite2d_collected.extend(glyph_instances(font, &glyphs, text_color, layer));
            }
        }
    }
}

/// A billboard: the kernel's camera-facing quad (`EntityCx::billboard`).
fn billboard(
    cx: &mut EntityCx<'_>,
    entity_id: flint_core::EntityId,
    sprite: &ComponentView<'_>,
    world_pos: [f32; 3],
) {
    let tex_name = sprite.str("texture", "");
    let width = sprite.f32("width", 1.0);
    let height = sprite.f32("height", 1.0);
    let frame = sprite.i64("frame", 0) as u32;
    let frames_x = sprite.i64("frames_x", 1) as u32;
    let frames_y = sprite.i64("frames_y", 1) as u32;
    let anchor_y = sprite.f32("anchor_y", 0.0);
    let fullbright = sprite.bool("fullbright", true);
    cx.billboard(&Billboard {
        entity: entity_id,
        position: world_pos,
        texture: tex_name,
        width,
        height,
        frame,
        frames_x,
        frames_y,
        anchor_y,
        fullbright,
    });
}

/// Extract a standalone `ui_text` entity (without a sprite component).
/// Returns `true` if the entity was processed (caller should `continue`).
pub(super) fn ui_text_entity(
    cx: &mut EntityCx<'_>,
    world: &FlintWorld,
    entity_id: flint_core::EntityId,
    world_pos: [f32; 3],
    sprite2d_collected: &mut Vec<(String, i32, Sprite2dInstanceGpu)>,
) -> bool {
    if world.get_component(entity_id, comp::SPRITE).is_some() {
        return false;
    }

    // Through the typed view (ADR 0115): a wrong type or an unknown
    // `align` reads as the default and is reported once
    let ui_text = world.view(entity_id, comp::UI_TEXT);
    if !ui_text.exists() {
        return false;
    }

    let font_path_str = ui_text.str("font", "");
    let text = ui_text.str("text", "");

    if font_path_str.is_empty() || text.is_empty() {
        return false;
    }

    let text_size = ui_text.f32("size", 1.0);
    let text_color = ui_text.vec4("color", [1.0, 1.0, 1.0, 1.0]);
    let align = ui_text.choice("align", TEXT_ALIGNS, "left");
    let layer = ui_text.i64("layer", 0) as i32;

    // Compute position from screen_anchor or world pos
    let sa = world.view(entity_id, SCREEN_ANCHOR);
    let (text_x, text_y) = if sa.exists() {
        let anchor_name = sa.choice("anchor", SCREEN_ANCHORS, "center");
        let off_x = sa.f32("offset_x", 0.0);
        let off_y = sa.f32("offset_y", 0.0);
        let half_w = cx.view_2d.ortho_height * cx.view_2d.aspect_ratio * 0.5;
        let half_h = cx.view_2d.ortho_height * 0.5;
        let (ax, ay) = anchor_origin(anchor_name, half_w, half_h);
        (
            cx.view_2d.camera_offset[0] + ax + off_x,
            cx.view_2d.camera_offset[1] + ay + off_y,
        )
    } else {
        (world_pos[0], world_pos[1])
    };

    if let Some(font) = cx.font(font_path_str) {
        let glyphs = font.layout_text(text, text_x, text_y, text_size, align);
        sprite2d_collected.extend(glyph_instances(font, &glyphs, text_color, layer));
    }

    true
}
