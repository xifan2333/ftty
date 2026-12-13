//! Pixman + `fcft` rendering of `libghostty-vt` [`VtRenderFrame`] snapshots.

use crate::color::Rgb;
use crate::font::{CellMetrics, FcftGlyphRef, FontManager};
use crate::grid::{CellFlags, CursorShape};
use crate::input::ime::Preedit;
use crate::vt::{VtRenderCell, VtRenderFrame, VtRenderRow};

use super::colors::RenderOptions;
use super::pixman_ffi::{PIXMAN_OP_OVER, PIXMAN_OP_SRC, PixmanColor, PixmanImage};
use super::procedural::{GlyphRect, is_procedural_glyph, render_procedural_glyph};

/// Selection highlight tint (`#5973b2` at 50% alpha).
pub const SELECTION_COLOR: (Rgb, u8) = (Rgb::new(89, 115, 179), 128);

/// Kitty Unicode placeholder code point (`U+10EEEE`), never drawn as text.
const KITTY_PLACEHOLDER: char = '\u{10EEEE}';

pub(crate) fn visible_glyph(cell: &VtRenderCell) -> bool {
    cell.c != ' '
        && cell.c != KITTY_PLACEHOLDER
        && !cell
            .flags
            .intersects(CellFlags::HIDDEN | CellFlags::WIDE_CHAR_SPACER | CellFlags::WRAP_SPACER)
}

fn is_ligature_symbol(c: char) -> bool {
    matches!(
        c,
        '=' | '+'
            | '-'
            | '<'
            | '>'
            | '|'
            | '&'
            | '*'
            | '/'
            | ':'
            | '!'
            | '~'
            | '^'
            | '%'
            | '#'
            | '$'
            | '@'
            | '\\'
            | '.'
            | '_'
            | '?'
            | ';'
    )
}

fn is_ligature_candidate(cell: &VtRenderCell) -> bool {
    if cell
        .flags
        .intersects(CellFlags::HIDDEN | CellFlags::WIDE_CHAR | CellFlags::WIDE_CHAR_SPACER)
    {
        return false;
    }
    is_ligature_symbol(cell.c) && cell.cluster.is_none()
}

/// Returns the length (`>= 2`) of a contiguous same-style ASCII ligature symbol run starting at `col`.
#[must_use]
pub(crate) fn ascii_ligature_run(line: &VtRenderRow, col: usize) -> Option<usize> {
    let first = line.cells.get(col)?;
    if !is_ligature_candidate(first) {
        return None;
    }
    let mut end = col + 1;
    while end < line.cells.len() {
        let cell = &line.cells[end];
        if !is_ligature_candidate(cell)
            || cell.fg != first.fg
            || cell.flags != first.flags
            || cell.has_hyperlink != first.has_hyperlink
        {
            break;
        }
        end += 1;
    }
    (end - col >= 2).then_some(end - col)
}

/// Resolves the visible cursor position `(row, col, cell_width_span)` from `frame.cursor`.
#[must_use]
pub fn cursor_cell(frame: &VtRenderFrame) -> Option<(usize, usize, usize)> {
    if !frame.cursor.visible {
        return None;
    }
    let (row, mut col) = frame.cursor.viewport_pos?;
    let line = frame.lines.get(row)?;
    if col >= frame.cols {
        col = frame.cols.saturating_sub(1);
    }
    if frame.cursor.wide_tail && col > 0 {
        col -= 1;
    }
    let width = if col < line.cells.len() && line.cells[col].flags.contains(CellFlags::WIDE_CHAR) {
        2.min(frame.cols.saturating_sub(col))
    } else {
        1
    };
    Some((row, col, width))
}

#[derive(Clone, Copy)]
pub struct FrameContext<'a> {
    pub frame: &'a VtRenderFrame,
    pub viewport_top_abs_line: usize,
    pub fonts: &'a FontManager,
    pub metrics: CellMetrics,
    pub options: RenderOptions<'a>,
    pub cursor: Option<(usize, usize, usize)>,
}

#[derive(Clone, Copy)]
struct CellRect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

#[inline]
fn effective_colors(cell: &VtRenderCell) -> (Rgb, Rgb) {
    if cell.flags.contains(CellFlags::REVERSE) {
        (cell.bg, cell.fg)
    } else {
        (cell.fg, cell.bg)
    }
}

fn find_bg_span_end(cells: &[VtRenderCell], mut col: usize, bg: Rgb) -> usize {
    while col < cells.len() {
        let (_, next_bg) = effective_colors(&cells[col]);
        if next_bg != bg {
            break;
        }
        col += 1;
    }
    col
}

/// Fills all non-default cell backgrounds, selection highlight, and block cursor on one row.
pub fn draw_row_backgrounds(dst: &mut PixmanImage<'_>, row: usize, ctx: &FrameContext<'_>) {
    let Some(line) = ctx.frame.lines.get(row) else {
        return;
    };
    let cw = ctx.metrics.cell_width as i32;
    let ch = ctx.metrics.cell_height as i32;
    let pad_x = i32::from(ctx.options.padding[0]);
    let y = i32::from(ctx.options.padding[1]) + (row as i32) * ch;
    let default_bg = ctx.frame.colors.background;

    let mut col = 0;
    while col < line.cells.len() {
        let (_, bg) = effective_colors(&line.cells[col]);
        if bg == default_bg {
            col += 1;
            continue;
        }
        let end = find_bg_span_end(&line.cells, col + 1, bg);
        let sx = pad_x + (col as i32) * cw;
        let span_w = ((end - col) as i32) * cw;
        dst.fill_rect(PIXMAN_OP_SRC, PixmanColor::from_rgb(bg), sx, y, span_w, ch);
        col = end;
    }

    let abs_line = ctx.viewport_top_abs_line + row;
    if let Some(selection) = ctx.options.selection
        && let Some((start_col, end_col)) = selection.line_span(abs_line, ctx.frame.cols)
    {
        let sx = pad_x + (start_col as i32) * cw;
        let span_w = ((end_col - start_col + 1) as i32) * cw;
        let (rgb, alpha) = SELECTION_COLOR;
        dst.fill_rect(
            PIXMAN_OP_OVER,
            PixmanColor::from_rgba(rgb, alpha),
            sx,
            y,
            span_w,
            ch,
        );
    }

    if let Some((r, c, width)) = ctx.cursor
        && r == row
        && ctx.frame.cursor.shape == CursorShape::Block
    {
        let x = pad_x + (c as i32) * cw;
        dst.fill_rect(
            PIXMAN_OP_SRC,
            PixmanColor::from_rgb(ctx.frame.colors.foreground),
            x,
            y,
            (width as i32) * cw,
            ch,
        );
    }
}

fn cell_foreground_rgba(cell: &VtRenderCell, default_bg: Rgb, under_block: bool) -> (Rgb, u8) {
    let (fg, _) = effective_colors(cell);
    let rgb = if under_block { default_bg } else { fg };
    let alpha = if cell.flags.contains(CellFlags::DIM) {
        153
    } else {
        255
    };
    (rgb, alpha)
}

fn composite_fcft_glyph(
    dst: &mut PixmanImage<'_>,
    glyph: FcftGlyphRef<'_>,
    origin_x: i32,
    baseline_y: i32,
    cell_rect: CellRect,
    fg_rgb: Rgb,
    fg_alpha: u8,
) {
    let pix = glyph.pixman_image_ptr();
    if pix.is_null() || glyph.width() <= 0 || glyph.height() <= 0 {
        return;
    }
    if glyph.is_color_glyph() {
        let gx = cell_rect.x + ((cell_rect.w - glyph.width()).max(0) / 2);
        let gy = cell_rect.y + ((cell_rect.h - glyph.height()).max(0) / 2);
        // SAFETY: `glyph` borrows a live `FcftFont` / `FcftTextRun` whose cache owns `pix`.
        unsafe {
            dst.composite_color_glyph(pix, gx, gy, glyph.width(), glyph.height());
        }
        return;
    }
    let Some(solid) = PixmanImage::solid(PixmanColor::from_rgba(fg_rgb, fg_alpha)) else {
        return;
    };
    let gx = origin_x + glyph.x();
    let gy = baseline_y - glyph.y();
    // SAFETY: `glyph` borrows a live `FcftFont` / `FcftTextRun` whose cache owns `pix`.
    unsafe {
        dst.composite_glyph_mask(&solid, pix, gx, gy, glyph.width(), glyph.height());
    }
}

fn draw_cluster_glyphs(
    dst: &mut PixmanImage<'_>,
    text: &str,
    flags: CellFlags,
    rect: CellRect,
    fg: (Rgb, u8),
    ctx: &FrameContext<'_>,
) -> bool {
    let cps: Vec<u32> = text.chars().map(|c| c as u32).collect();
    let subpixel = ctx.fonts.subpixel_mode();
    let baseline_y = rect.y + ctx.metrics.ascent;
    ctx.fonts.with_style_font(flags, |font| {
        let Some(grapheme) = font.rasterize_grapheme(&cps, subpixel) else {
            return false;
        };
        if grapheme.is_empty() {
            return false;
        }
        let mut pen_x = rect.x;
        for idx in 0..grapheme.len() {
            if let Some(glyph) = grapheme.get(idx) {
                composite_fcft_glyph(dst, glyph, pen_x, baseline_y, rect, fg.0, fg.1);
                pen_x += glyph.advance_x();
            }
        }
        true
    })
}

fn draw_single_cell_glyph(
    dst: &mut PixmanImage<'_>,
    cell: &VtRenderCell,
    rect: CellRect,
    fg: (Rgb, u8),
    ctx: &FrameContext<'_>,
) {
    if let Some(text) = cell.cluster.as_deref()
        && draw_cluster_glyphs(dst, text, cell.flags, rect, fg, ctx)
    {
        return;
    }
    if !visible_glyph(cell) {
        return;
    }
    if is_procedural_glyph(cell.c)
        && render_procedural_glyph(
            dst,
            cell.c,
            GlyphRect {
                x: rect.x,
                y: rect.y,
                w: rect.w,
                h: rect.h,
            },
            fg.0,
            fg.1,
        )
    {
        return;
    }
    let subpixel = ctx.fonts.subpixel_mode();
    let baseline_y = rect.y + ctx.metrics.ascent;
    ctx.fonts.with_style_font(cell.flags, |font| {
        if let Some(glyph) = font.rasterize_char(cell.c, subpixel) {
            composite_fcft_glyph(dst, glyph, rect.x, baseline_y, rect, fg.0, fg.1);
        }
    });
}

fn draw_ligature_run(
    dst: &mut PixmanImage<'_>,
    line: &VtRenderRow,
    col: usize,
    len: usize,
    origin: (i32, i32),
    fg: (Rgb, u8),
    ctx: &FrameContext<'_>,
) -> bool {
    let (x, y) = origin;
    let cps: Vec<u32> = line.cells[col..col + len]
        .iter()
        .map(|c| c.c as u32)
        .collect();
    let flags = line.cells[col].flags;
    let subpixel = ctx.fonts.subpixel_mode();
    let cw = ctx.metrics.cell_width as i32;
    let ch = ctx.metrics.cell_height as i32;
    let baseline_y = y + ctx.metrics.ascent;
    let rect = CellRect {
        x,
        y,
        w: cw * (len as i32),
        h: ch,
    };

    ctx.fonts.with_style_font(flags, |font| {
        let Some(run) = font.rasterize_text_run(&cps, subpixel) else {
            return false;
        };
        if run.is_empty() {
            return false;
        }
        let mut pen_x = x;
        for idx in 0..run.len() {
            if let Some((glyph, _cluster)) = run.get(idx) {
                composite_fcft_glyph(dst, glyph, pen_x, baseline_y, rect, fg.0, fg.1);
                pen_x += glyph.advance_x();
            }
        }
        true
    })
}

fn draw_curly_underline(
    dst: &mut PixmanImage<'_>,
    rect: CellRect,
    base_y: i32,
    color: PixmanColor,
) {
    let step = 2i32;
    let mut px = 0i32;
    while px < rect.w {
        let dy = match (px / step) % 4 {
            0 => 0,
            1 | 3 => 1,
            _ => 2,
        };
        let seg_w = step.min(rect.w - px);
        dst.fill_rect(PIXMAN_OP_OVER, color, rect.x + px, base_y + dy, seg_w, 1);
        px += step;
    }
}

fn draw_patterned_underline(
    dst: &mut PixmanImage<'_>,
    rect: CellRect,
    base_y: i32,
    on: i32,
    period: i32,
    color: PixmanColor,
) {
    let mut px = 0i32;
    while px < rect.w {
        let seg_w = on.min(rect.w - px);
        dst.fill_rect(PIXMAN_OP_OVER, color, rect.x + px, base_y, seg_w, 1);
        px += period;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnderlineStyle {
    Double,
    Curly,
    Dotted,
    Dashed,
    Single,
}

impl UnderlineStyle {
    fn from_flags(flags: CellFlags) -> Self {
        if flags.contains(CellFlags::UNDERLINE_DOUBLE) {
            return Self::Double;
        }
        if flags.contains(CellFlags::UNDERLINE_CURLY) {
            return Self::Curly;
        }
        if flags.contains(CellFlags::UNDERLINE_DOTTED) {
            return Self::Dotted;
        }
        if flags.contains(CellFlags::UNDERLINE_DASHED) {
            return Self::Dashed;
        }
        Self::Single
    }
}

fn draw_underline(
    dst: &mut PixmanImage<'_>,
    flags: CellFlags,
    rect: CellRect,
    ascent: i32,
    color: PixmanColor,
) {
    let base_y = (rect.y + ascent + 1).min(rect.y + rect.h - 1);
    match UnderlineStyle::from_flags(flags) {
        UnderlineStyle::Double => {
            let top_y = (base_y - 1).max(rect.y);
            let bot_y = (top_y + 2).min(rect.y + rect.h - 1);
            dst.fill_rect(PIXMAN_OP_OVER, color, rect.x, top_y, rect.w, 1);
            dst.fill_rect(PIXMAN_OP_OVER, color, rect.x, bot_y, rect.w, 1);
        }
        UnderlineStyle::Curly => {
            let curly_y = (base_y - 1).max(rect.y).min(rect.y + rect.h - 3);
            draw_curly_underline(dst, rect, curly_y, color);
        }
        UnderlineStyle::Dotted => draw_patterned_underline(dst, rect, base_y, 1, 2, color),
        UnderlineStyle::Dashed => draw_patterned_underline(dst, rect, base_y, 3, 5, color),
        UnderlineStyle::Single => dst.fill_rect(PIXMAN_OP_OVER, color, rect.x, base_y, rect.w, 1),
    }
}

fn draw_cell_decorations(
    dst: &mut PixmanImage<'_>,
    cell: &VtRenderCell,
    pos: (usize, usize),
    rect: CellRect,
    fg: (Rgb, u8),
    ctx: &FrameContext<'_>,
) {
    let (abs_line, col) = pos;
    let (fg_rgb, fg_alpha) = fg;
    let explicit_ul = cell.flags.contains(CellFlags::UNDERLINE);
    let hover_ul = (cell.has_hyperlink || cell.c != ' ')
        && ctx.options.hovered_span.is_some_and(|span| {
            span.line == abs_line && col >= span.start_col && col <= span.end_col
        });
    if explicit_ul || hover_ul {
        let ul_rgb = cell.underline_color.unwrap_or(fg_rgb);
        let ul_color = PixmanColor::from_rgba(ul_rgb, fg_alpha);
        draw_underline(dst, cell.flags, rect, ctx.metrics.ascent, ul_color);
    }
    if cell.flags.contains(CellFlags::STRIKETHROUGH) {
        let strike_y = rect.y + ((ctx.metrics.ascent as f32) * 0.65).floor() as i32;
        let color = PixmanColor::from_rgba(fg_rgb, fg_alpha);
        dst.fill_rect(PIXMAN_OP_OVER, color, rect.x, strike_y, rect.w, 1);
    }
}

fn is_under_block_cursor(ctx: &FrameContext<'_>, row: usize, col: usize) -> bool {
    ctx.cursor.is_some_and(|(r, c, w)| {
        r == row && ctx.frame.cursor.shape == CursorShape::Block && col >= c && col < c + w
    })
}

fn draw_run_decorations(
    dst: &mut PixmanImage<'_>,
    line: &VtRenderRow,
    abs_line: usize,
    col_span: (usize, usize),
    row_origin: (i32, i32),
    fg: (Rgb, u8),
    ctx: &FrameContext<'_>,
) {
    let (col, len) = col_span;
    let (pad_x, y) = row_origin;
    let cw = ctx.metrics.cell_width as i32;
    let ch = ctx.metrics.cell_height as i32;
    for (offset, cell) in line.cells[col..col + len].iter().enumerate() {
        let c = col + offset;
        let rect = CellRect {
            x: pad_x + (c as i32) * cw,
            y,
            w: cw,
            h: ch,
        };
        draw_cell_decorations(dst, cell, (abs_line, c), rect, fg, ctx);
    }
}

/// Draws all glyphs, ligatures, procedural box/block elements, and text decorations on one row.
pub fn draw_row_foregrounds(dst: &mut PixmanImage<'_>, row: usize, ctx: &FrameContext<'_>) {
    let Some(line) = ctx.frame.lines.get(row) else {
        return;
    };
    let cw = ctx.metrics.cell_width as i32;
    let ch = ctx.metrics.cell_height as i32;
    let pad_x = i32::from(ctx.options.padding[0]);
    let y = i32::from(ctx.options.padding[1]) + (row as i32) * ch;
    let abs_line = ctx.viewport_top_abs_line + row;
    let default_bg = ctx.frame.colors.background;

    let mut col = 0;
    while col < line.cells.len() {
        let cell = &line.cells[col];
        if cell
            .flags
            .intersects(CellFlags::WIDE_CHAR_SPACER | CellFlags::WRAP_SPACER)
        {
            col += 1;
            continue;
        }

        if ctx.options.ligatures
            && !is_under_block_cursor(ctx, row, col)
            && let Some(run_len) = ascii_ligature_run(line, col)
            && !(col..col + run_len).any(|c| is_under_block_cursor(ctx, row, c))
        {
            let fg = cell_foreground_rgba(cell, default_bg, false);
            let run_x = pad_x + (col as i32) * cw;
            if draw_ligature_run(dst, line, col, run_len, (run_x, y), fg, ctx) {
                draw_run_decorations(dst, line, abs_line, (col, run_len), (pad_x, y), fg, ctx);
                col += run_len;
                continue;
            }
        }

        let span = if cell.flags.contains(CellFlags::WIDE_CHAR) {
            2
        } else {
            1
        };
        let under_block = is_under_block_cursor(ctx, row, col);
        let fg = cell_foreground_rgba(cell, default_bg, under_block);
        let rect = CellRect {
            x: pad_x + (col as i32) * cw,
            y,
            w: cw * span,
            h: ch,
        };
        draw_single_cell_glyph(dst, cell, rect, fg, ctx);
        draw_cell_decorations(dst, cell, (abs_line, col), rect, fg, ctx);
        col += 1;
    }
}

/// Draws non-block cursor overlays (Beam / Underline) and inline IME preedit text.
pub fn draw_overlays(dst: &mut PixmanImage<'_>, ctx: &FrameContext<'_>) {
    let cw = ctx.metrics.cell_width as i32;
    let ch = ctx.metrics.cell_height as i32;
    let pad_x = i32::from(ctx.options.padding[0]);
    let pad_y = i32::from(ctx.options.padding[1]);

    if let Some((row, col, width)) = ctx.cursor {
        let x = pad_x + (col as i32) * cw;
        let y = pad_y + (row as i32) * ch;
        let fg = PixmanColor::from_rgb(ctx.frame.colors.foreground);
        match ctx.frame.cursor.shape {
            CursorShape::Block => {}
            CursorShape::Beam => {
                dst.fill_rect(PIXMAN_OP_SRC, fg, x, y, 2, ch);
            }
            CursorShape::Underline => {
                let h = 2i32.min(ch);
                dst.fill_rect(PIXMAN_OP_SRC, fg, x, y + ch - h, (width as i32) * cw, h);
            }
        }
    }

    if let Some(preedit) = ctx.options.preedit
        && !preedit.text.is_empty()
        && let Some((row, col, _)) = ctx.cursor
    {
        draw_preedit(dst, preedit, row, col, ctx);
    }
}

fn draw_preedit(
    dst: &mut PixmanImage<'_>,
    preedit: &Preedit,
    row: usize,
    start_col: usize,
    ctx: &FrameContext<'_>,
) {
    let cw = ctx.metrics.cell_width as i32;
    let ch = ctx.metrics.cell_height as i32;
    let pad_x = i32::from(ctx.options.padding[0]);
    let y = i32::from(ctx.options.padding[1]) + (row as i32) * ch;
    let baseline_y = y + ctx.metrics.ascent;
    let subpixel = ctx.fonts.subpixel_mode();
    let bg_color = PixmanColor::from_rgb(ctx.frame.colors.background);
    let fg_rgb = ctx.frame.colors.foreground;
    let ul_color = PixmanColor::from_rgb(fg_rgb);

    let mut cur_col = start_col;
    for c in preedit.text.chars() {
        let char_cols = unicode_width::UnicodeWidthChar::width(c)
            .unwrap_or(1)
            .max(1);
        if cur_col >= ctx.frame.cols {
            break;
        }
        let span = char_cols.min(ctx.frame.cols - cur_col) as i32;
        let rect = CellRect {
            x: pad_x + (cur_col as i32) * cw,
            y,
            w: cw * span,
            h: ch,
        };
        dst.fill_rect(PIXMAN_OP_SRC, bg_color, rect.x, rect.y, rect.w, rect.h);
        if !c.is_whitespace() {
            ctx.fonts.with_style_font(CellFlags::empty(), |font| {
                if let Some(glyph) = font.rasterize_char(c, subpixel) {
                    composite_fcft_glyph(dst, glyph, rect.x, baseline_y, rect, fg_rgb, 255);
                }
            });
        }
        draw_underline(
            dst,
            CellFlags::UNDERLINE,
            rect,
            ctx.metrics.ascent,
            ul_color,
        );
        cur_col += span as usize;
    }
}
