//! Procedural integer-aligned `pixman` rendering for Unicode Block Elements and Box Drawing.
//!
//! Block elements (`U+2580..=U+259F`) and straight/double box-drawing glyphs are filled directly
//! onto the `pixman` canvas so TUI borders and status bars stay seamless at any line height.

use crate::color::Rgb;

use super::pixman_ffi::{PIXMAN_OP_OVER, PixmanColor, PixmanImage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stroke {
    None,
    Light,
    Heavy,
    Double,
}

#[derive(Debug, Clone, Copy)]
struct BoxSpec {
    left: Stroke,
    right: Stroke,
    up: Stroke,
    down: Stroke,
}

const fn box_spec(left: Stroke, right: Stroke, up: Stroke, down: Stroke) -> BoxSpec {
    BoxSpec {
        left,
        right,
        up,
        down,
    }
}

/// Returns `true` when `c` is handled procedurally rather than via `fcft` font rasterization.
#[must_use]
pub fn is_procedural_glyph(c: char) -> bool {
    matches!(c, '\u{2580}'..='\u{259F}') || lookup_box_spec(c).is_some()
}

/// Integer bounding box `[x, x + w) x [y, y + h)` for one procedural glyph cell.
#[derive(Debug, Clone, Copy)]
pub struct GlyphRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Renders `c` directly into `dst` inside `rect`.
/// Returns `true` if `c` was handled procedurally.
pub fn render_procedural_glyph(
    dst: &mut PixmanImage<'_>,
    c: char,
    rect: GlyphRect,
    fg: Rgb,
    alpha: u8,
) -> bool {
    if matches!(c, '\u{2580}'..='\u{259F}') {
        return render_block_element(dst, c, rect, fg, alpha);
    }
    if let Some(spec) = lookup_box_spec(c) {
        render_box_glyph(dst, spec, rect, fg, alpha);
        return true;
    }
    false
}

fn fill_frac_rect(dst: &mut PixmanImage<'_>, rect: GlyphRect, fracs: [f32; 4], fg: Rgb, alpha: u8) {
    let x0 = rect.x + (fracs[0] * rect.w as f32).round() as i32;
    let y0 = rect.y + (fracs[1] * rect.h as f32).round() as i32;
    let x1 = rect.x + (fracs[2] * rect.w as f32).round() as i32;
    let y1 = rect.y + (fracs[3] * rect.h as f32).round() as i32;
    let color = PixmanColor::from_rgba(fg, alpha);
    dst.fill_rect(PIXMAN_OP_OVER, color, x0, y0, x1 - x0, y1 - y0);
}

fn quadrant_mask(c: char) -> Option<u8> {
    // Bit 0: upper-left, Bit 1: upper-right, Bit 2: lower-left, Bit 3: lower-right
    Some(match c {
        '\u{2596}' => 0b0100,
        '\u{2597}' => 0b1000,
        '\u{2598}' => 0b0001,
        '\u{2599}' => 0b1101,
        '\u{259A}' => 0b1001,
        '\u{259B}' => 0b0111,
        '\u{259C}' => 0b1011,
        '\u{259D}' => 0b0010,
        '\u{259E}' => 0b0110,
        '\u{259F}' => 0b1110,
        _ => return None,
    })
}

fn render_block_element(
    dst: &mut PixmanImage<'_>,
    c: char,
    rect: GlyphRect,
    fg: Rgb,
    alpha: u8,
) -> bool {
    if let Some(mask) = quadrant_mask(c) {
        let quadrants = [
            [0.0, 0.0, 0.5, 0.5],
            [0.5, 0.0, 1.0, 0.5],
            [0.0, 0.5, 0.5, 1.0],
            [0.5, 0.5, 1.0, 1.0],
        ];
        for (bit, qrect) in quadrants.iter().enumerate() {
            if (mask & (1 << bit)) != 0 {
                fill_frac_rect(dst, rect, *qrect, fg, alpha);
            }
        }
        return true;
    }

    let (fracs, scale_alpha) = match c {
        '\u{2580}' => ([0.0, 0.0, 1.0, 0.5], 255u32),
        '\u{2581}'..='\u{2588}' => {
            let eighths = (c as u32 - 0x2580) as f32 / 8.0;
            ([0.0, 1.0 - eighths, 1.0, 1.0], 255)
        }
        '\u{2589}'..='\u{258F}' => {
            let eighths = (0x2590 - c as u32) as f32 / 8.0;
            ([0.0, 0.0, eighths, 1.0], 255)
        }
        '\u{2590}' => ([0.5, 0.0, 1.0, 1.0], 255),
        '\u{2591}' => ([0.0, 0.0, 1.0, 1.0], 64),
        '\u{2592}' => ([0.0, 0.0, 1.0, 1.0], 128),
        '\u{2593}' => ([0.0, 0.0, 1.0, 1.0], 192),
        '\u{2594}' => ([0.0, 0.0, 1.0, 0.125], 255),
        '\u{2595}' => ([0.875, 0.0, 1.0, 1.0], 255),
        _ => return false,
    };
    let final_alpha = ((u32::from(alpha) * scale_alpha + 127) / 255) as u8;
    fill_frac_rect(dst, rect, fracs, fg, final_alpha);
    true
}

const BOX_SPECS: &[(char, BoxSpec)] = {
    use Stroke::{Double as D, Heavy as H, Light as L, None as N};
    &[
        ('\u{2500}', box_spec(L, L, N, N)),
        ('\u{2501}', box_spec(H, H, N, N)),
        ('\u{2502}', box_spec(N, N, L, L)),
        ('\u{2503}', box_spec(N, N, H, H)),
        ('\u{250C}', box_spec(N, L, N, L)),
        ('\u{250F}', box_spec(N, H, N, H)),
        ('\u{2510}', box_spec(L, N, N, L)),
        ('\u{2513}', box_spec(H, N, N, H)),
        ('\u{2514}', box_spec(N, L, L, N)),
        ('\u{2517}', box_spec(N, H, H, N)),
        ('\u{2518}', box_spec(L, N, L, N)),
        ('\u{251B}', box_spec(H, N, H, N)),
        ('\u{251C}', box_spec(N, L, L, L)),
        ('\u{2523}', box_spec(N, H, H, H)),
        ('\u{2524}', box_spec(L, N, L, L)),
        ('\u{252B}', box_spec(H, N, H, H)),
        ('\u{252C}', box_spec(L, L, N, L)),
        ('\u{2533}', box_spec(H, H, N, H)),
        ('\u{2534}', box_spec(L, L, L, N)),
        ('\u{253B}', box_spec(H, H, H, N)),
        ('\u{253C}', box_spec(L, L, L, L)),
        ('\u{254B}', box_spec(H, H, H, H)),
        ('\u{2550}', box_spec(D, D, N, N)),
        ('\u{2551}', box_spec(N, N, D, D)),
        ('\u{2554}', box_spec(N, D, N, D)),
        ('\u{2557}', box_spec(D, N, N, D)),
        ('\u{255A}', box_spec(N, D, D, N)),
        ('\u{255D}', box_spec(D, N, D, N)),
        ('\u{2560}', box_spec(N, D, D, D)),
        ('\u{2563}', box_spec(D, N, D, D)),
        ('\u{2566}', box_spec(D, D, N, D)),
        ('\u{2569}', box_spec(D, D, D, N)),
        ('\u{256C}', box_spec(D, D, D, D)),
        ('\u{2574}', box_spec(L, N, N, N)),
        ('\u{2575}', box_spec(N, N, L, N)),
        ('\u{2576}', box_spec(N, L, N, N)),
        ('\u{2577}', box_spec(N, N, N, L)),
        ('\u{2578}', box_spec(H, N, N, N)),
        ('\u{2579}', box_spec(N, N, H, N)),
        ('\u{257A}', box_spec(N, H, N, N)),
        ('\u{257B}', box_spec(N, N, N, H)),
    ]
};

fn lookup_box_spec(c: char) -> Option<BoxSpec> {
    BOX_SPECS
        .binary_search_by_key(&c, |&(ch, _)| ch)
        .ok()
        .map(|idx| BOX_SPECS[idx].1)
}

fn stroke_thickness(stroke: Stroke, light: i32) -> i32 {
    match stroke {
        Stroke::None => 0,
        Stroke::Light | Stroke::Double => light,
        Stroke::Heavy => (light * 2).max(2),
    }
}

fn draw_horiz_arm(
    dst: &mut PixmanImage<'_>,
    stroke: Stroke,
    x0: i32,
    x1: i32,
    cy: i32,
    light: i32,
    color: PixmanColor,
) {
    if stroke == Stroke::None || x1 <= x0 {
        return;
    }
    if stroke == Stroke::Double {
        let gap = light.max(1);
        dst.fill_rect(
            PIXMAN_OP_OVER,
            color,
            x0,
            cy - gap - light / 2,
            x1 - x0,
            light,
        );
        dst.fill_rect(
            PIXMAN_OP_OVER,
            color,
            x0,
            cy + gap - light / 2,
            x1 - x0,
            light,
        );
        return;
    }
    let thick = stroke_thickness(stroke, light);
    dst.fill_rect(PIXMAN_OP_OVER, color, x0, cy - thick / 2, x1 - x0, thick);
}

fn draw_vert_arm(
    dst: &mut PixmanImage<'_>,
    stroke: Stroke,
    cx: i32,
    y0: i32,
    y1: i32,
    light: i32,
    color: PixmanColor,
) {
    if stroke == Stroke::None || y1 <= y0 {
        return;
    }
    if stroke == Stroke::Double {
        let gap = light.max(1);
        dst.fill_rect(
            PIXMAN_OP_OVER,
            color,
            cx - gap - light / 2,
            y0,
            light,
            y1 - y0,
        );
        dst.fill_rect(
            PIXMAN_OP_OVER,
            color,
            cx + gap - light / 2,
            y0,
            light,
            y1 - y0,
        );
        return;
    }
    let thick = stroke_thickness(stroke, light);
    dst.fill_rect(PIXMAN_OP_OVER, color, cx - thick / 2, y0, thick, y1 - y0);
}

fn render_box_glyph(dst: &mut PixmanImage<'_>, spec: BoxSpec, rect: GlyphRect, fg: Rgb, alpha: u8) {
    let light = (rect.w.min(rect.h) / 10).max(1);
    let cx = rect.x + rect.w / 2;
    let cy = rect.y + rect.h / 2;
    let half_h = stroke_thickness(spec.up, light)
        .max(stroke_thickness(spec.down, light))
        .max(light)
        / 2;
    let half_v = stroke_thickness(spec.left, light)
        .max(stroke_thickness(spec.right, light))
        .max(light)
        / 2;
    let color = PixmanColor::from_rgba(fg, alpha);

    draw_horiz_arm(dst, spec.left, rect.x, cx + half_h + 1, cy, light, color);
    draw_horiz_arm(
        dst,
        spec.right,
        cx - half_h,
        rect.x + rect.w,
        cy,
        light,
        color,
    );
    draw_vert_arm(dst, spec.up, cx, rect.y, cy + half_v + 1, light, color);
    draw_vert_arm(
        dst,
        spec.down,
        cx,
        cy - half_v,
        rect.y + rect.h,
        light,
        color,
    );
}
