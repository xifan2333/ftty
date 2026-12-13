//! Kitty graphics CPU image cache (`PIXMAN_a8r8g8b8`) and placement compositing.

use std::collections::HashMap;

use crate::color::Color;
use crate::font::CellMetrics;
use crate::grid::{Grid, Row};
use crate::kitty::GraphicStore;
use crate::kitty::model::ImagePlacement;
use crate::width::KITTY_PLACEHOLDER;

use super::colors::RenderOptions;
use super::pixman_ffi::{PixmanImage, PixmanTransform, rgba8_to_premultiplied_argb32};

/// Decoded Kitty image cached as premultiplied native-endian `PIXMAN_a8r8g8b8` pixels.
pub struct CachedImage {
    pub width: u32,
    pub height: u32,
    pub version: u64,
    pub pixels: Vec<u32>,
}

/// Synchronizes `images` with `graphics`, dropping evicted/replaced entries and converting
/// newly decoded RGBA8 payloads into premultiplied `PIXMAN_a8r8g8b8` once per upload.
pub fn sync_cached_images(images: &mut HashMap<u32, CachedImage>, graphics: &mut GraphicStore) {
    images.retain(|id, cached| {
        graphics
            .image_version(*id)
            .is_some_and(|current_ver| cached.version == current_ver)
    });

    graphics.sync_gpu_textures(|id, width, height, version, rgba| {
        if images.contains_key(&id) {
            return false;
        }
        let pixels = rgba8_to_premultiplied_argb32(rgba);
        images.insert(
            id,
            CachedImage {
                width,
                height,
                version,
                pixels,
            },
        );
        true
    });
}

#[must_use]
pub fn placeholder_image_id(color: Color) -> u32 {
    match color {
        Color::Rgb(r, g, b) => ((r as u32) << 16) | ((g as u32) << 8) | (b as u32),
        Color::Indexed(idx) => idx as u32,
        _ => 0,
    }
}

/// Resolves each 24-bit placeholder id to a full cached image id.
/// Exact ids take precedence over 24-bit aliases per Kitty unicode-placeholder rules.
#[must_use]
pub fn build_low24_index(image_ids: impl Iterator<Item = u32>) -> HashMap<u32, u32> {
    let mut index: HashMap<u32, u32> = HashMap::new();
    for image_id in image_ids {
        let low24 = image_id & 0x00FF_FFFF;
        if image_id == low24 {
            index.insert(low24, image_id);
        } else {
            index.entry(low24).or_insert(image_id);
        }
    }
    index
}

/// Computes clipped destination coordinates `[x0, y0, x1, y1]` and corresponding source pixel
/// crop `[[sx0, sy0], [sx1, sy1]]` for one Kitty image placement.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn placement_crop(
    placement: &ImagePlacement,
    grid: &Grid,
    cw: f32,
    ch: f32,
    pad_x: f32,
    pad_y: f32,
    viewport_start: usize,
    img_w: f32,
    img_h: f32,
) -> Option<([f32; 4], [[f32; 2]; 2])> {
    let rel_row = placement.line as isize - viewport_start as isize;
    let orig_x0 = pad_x + placement.col as f32 * cw + placement.offset_x as f32;
    let orig_y0 = pad_y + rel_row as f32 * ch + placement.offset_y as f32;

    let orig_w = (placement.cols as f32 * cw).max(1.0);
    let orig_h = (placement.rows as f32 * ch).max(1.0);
    let orig_x1 = orig_x0 + orig_w;
    let orig_y1 = orig_y0 + orig_h;

    let clip_min_x = pad_x;
    let clip_max_x = pad_x + grid.cols as f32 * cw;
    let (clip_min_y, clip_max_y) = if grid.viewport_offset() == 0
        && (grid.scroll_region_top > 0 || grid.scroll_region_bottom + 1 < grid.rows)
        && rel_row >= grid.scroll_region_top as isize
        && rel_row <= grid.scroll_region_bottom as isize
    {
        (
            pad_y + grid.scroll_region_top as f32 * ch,
            pad_y + (grid.scroll_region_bottom + 1).min(grid.rows) as f32 * ch,
        )
    } else {
        (pad_y, pad_y + grid.rows as f32 * ch)
    };

    let x0 = orig_x0.clamp(clip_min_x, clip_max_x);
    let x1 = orig_x1.clamp(clip_min_x, clip_max_x);
    let y0 = orig_y0.clamp(clip_min_y, clip_max_y);
    let y1 = orig_y1.clamp(clip_min_y, clip_max_y);

    if x1 <= x0 || y1 <= y0 {
        return None;
    }

    let sx0 = placement.src_x as f32;
    let sy0 = placement.src_y as f32;
    let full_src_w = placement
        .src_w
        .map_or(img_w - sx0, |w| (w as f32).min(img_w - sx0));
    let full_src_h = placement
        .src_h
        .map_or(img_h - sy0, |h| (h as f32).min(img_h - sy0));

    let crop_sx0 = sx0 + full_src_w * ((x0 - orig_x0) / orig_w);
    let crop_sx1 = sx0 + full_src_w * ((x1 - orig_x0) / orig_w);
    let crop_sy0 = sy0 + full_src_h * ((y0 - orig_y0) / orig_h);
    let crop_sy1 = sy0 + full_src_h * ((y1 - orig_y0) / orig_h);

    Some((
        [x0, y0, x1, y1],
        [[crop_sx0, crop_sy0], [crop_sx1, crop_sy1]],
    ))
}

/// Composites a single cropped & scaled `CachedImage` rectangle onto `dst`.
fn blit_cropped_image(
    dst: &mut PixmanImage<'_>,
    image: &CachedImage,
    dest: [f32; 4],
    crop: [[f32; 2]; 2],
) {
    let x0 = dest[0].round() as i32;
    let y0 = dest[1].round() as i32;
    let x1 = dest[2].round() as i32;
    let y1 = dest[3].round() as i32;
    let dst_w = x1 - x0;
    let dst_h = y1 - y0;
    if dst_w <= 0 || dst_h <= 0 {
        return;
    }
    let Some(mut src) = PixmanImage::from_argb8888_ref(&image.pixels, image.width, image.height)
    else {
        return;
    };
    let transform = PixmanTransform::crop_scale(
        crop[0][0],
        crop[0][1],
        crop[1][0],
        crop[1][1],
        dst_w as f32,
        dst_h as f32,
    );
    let needs_scale = (crop[1][0] - crop[0][0] - dst_w as f32).abs() > 0.5
        || (crop[1][1] - crop[0][1] - dst_h as f32).abs() > 0.5;
    src.set_transform_and_filter(&transform, needs_scale);
    dst.composite_image(&src, x0, y0, dst_w, dst_h);
}

/// Composites all Kitty image placements matching the requested z-layer (`behind_text`).
pub fn render_image_placements(
    dst: &mut PixmanImage<'_>,
    images: &HashMap<u32, CachedImage>,
    grid: &Grid,
    behind_text: bool,
    metrics: CellMetrics,
    options: RenderOptions<'_>,
) {
    if images.is_empty() || grid.graphics.placements().is_empty() {
        return;
    }
    let cw = metrics.cell_width as f32;
    let ch = metrics.cell_height as f32;
    let pad_x = f32::from(options.padding[0]);
    let pad_y = f32::from(options.padding[1]);
    let viewport_start = grid.scrollback.len().saturating_sub(grid.viewport_offset());

    let mut placements: Vec<&ImagePlacement> = grid
        .graphics
        .placements()
        .iter()
        .filter(|p| {
            if behind_text {
                p.z_index < 0
            } else {
                p.z_index >= 0
            }
        })
        .collect();
    placements.sort_by_key(|p| p.z_index);

    for placement in placements {
        let Some(image) = images.get(&placement.image_id) else {
            continue;
        };
        let Some((dest, crop)) = placement_crop(
            placement,
            grid,
            cw,
            ch,
            pad_x,
            pad_y,
            viewport_start,
            image.width as f32,
            image.height as f32,
        ) else {
            continue;
        };
        blit_cropped_image(dst, image, dest, crop);
    }
}

struct RectBox {
    id: u32,
    col_start: usize,
    col_end: usize,
    row_start: usize,
    row_end: usize,
}

fn row_placeholder_segments(
    row: &Row,
    low24_index: &HashMap<u32, u32>,
) -> Vec<(u32, usize, usize)> {
    if row.placeholders.is_none() {
        return Vec::new();
    }
    let mut segments = Vec::new();
    let mut current: Option<(u32, usize, usize)> = None;
    for (col, cell) in row.cells.iter().enumerate() {
        let matched = (cell.c == KITTY_PLACEHOLDER)
            .then(|| placeholder_image_id(cell.fg) & 0x00FF_FFFF)
            .filter(|&id| id != 0)
            .and_then(|id| low24_index.get(&id).copied());
        match (current, matched) {
            (Some((cid, start, end)), Some(next)) if cid == next && end + 1 == col => {
                current = Some((cid, start, col));
            }
            (Some(prev), _) => {
                segments.push(prev);
                current = matched.map(|id| (id, col, col));
            }
            (None, Some(id)) => current = Some((id, col, col)),
            (None, None) => {}
        }
    }
    if let Some(prev) = current {
        segments.push(prev);
    }
    segments
}

fn fold_placeholder_row(
    row: usize,
    segments: Vec<(u32, usize, usize)>,
    active: &mut Vec<RectBox>,
    completed: &mut Vec<RectBox>,
) -> Vec<RectBox> {
    let mut next_active = Vec::new();
    for (id, col_start, col_end) in segments {
        if let Some(pos) = active.iter().position(|b| {
            b.id == id && b.col_start == col_start && b.col_end == col_end && b.row_end + 1 == row
        }) {
            let mut b = active.swap_remove(pos);
            b.row_end = row;
            next_active.push(b);
        } else {
            next_active.push(RectBox {
                id,
                col_start,
                col_end,
                row_start: row,
                row_end: row,
            });
        }
    }
    completed.append(active);
    next_active
}

fn blit_placeholder_box(
    dst: &mut PixmanImage<'_>,
    image: &CachedImage,
    b: &RectBox,
    grid: &Grid,
    metrics: CellMetrics,
    padding: [u16; 2],
) {
    let cw = metrics.cell_width as f32;
    let ch = metrics.cell_height as f32;
    let pad_x = f32::from(padding[0]);
    let pad_y = f32::from(padding[1]);
    let box_cols = b.col_end - b.col_start + 1;
    let box_rows = b.row_end - b.row_start + 1;
    let (virt_cols, virt_rows) = grid
        .graphics
        .virtual_placements()
        .get(&b.id)
        .copied()
        .unwrap_or((box_cols, box_rows));
    let total_c = virt_cols.max(1) as f32;
    let total_r = virt_rows.max(1) as f32;

    if virt_cols == box_cols && virt_rows == box_rows {
        let dest = [
            pad_x + b.col_start as f32 * cw,
            pad_y + b.row_start as f32 * ch,
            pad_x + (b.col_end + 1) as f32 * cw,
            pad_y + (b.row_end + 1) as f32 * ch,
        ];
        blit_cropped_image(
            dst,
            image,
            dest,
            [[0.0, 0.0], [image.width as f32, image.height as f32]],
        );
        return;
    }

    let cell_count = box_cols * box_rows;
    for cell_idx in 0..cell_count {
        let row = b.row_start + cell_idx / box_cols;
        let col = b.col_start + cell_idx % box_cols;
        let (ir, ic) = grid
            .visible_line(row)
            .placeholders
            .as_ref()
            .and_then(|coords| coords.get(&col))
            .map_or((row - b.row_start, col - b.col_start), |&(r, c, _)| {
                (r as usize, c as usize)
            });
        let dest = [
            pad_x + col as f32 * cw,
            pad_y + row as f32 * ch,
            pad_x + (col + 1) as f32 * cw,
            pad_y + (row + 1) as f32 * ch,
        ];
        let crop = [
            [
                (ic as f32 / total_c) * image.width as f32,
                (ir as f32 / total_r) * image.height as f32,
            ],
            [
                ((ic + 1) as f32 / total_c) * image.width as f32,
                ((ir + 1) as f32 / total_r) * image.height as f32,
            ],
        ];
        blit_cropped_image(dst, image, dest, crop);
    }
}

/// Composites Kitty Unicode placeholder cells (`U+10EEEE`) onto `dst`.
pub fn render_unicode_placeholders(
    dst: &mut PixmanImage<'_>,
    images: &HashMap<u32, CachedImage>,
    grid: &Grid,
    metrics: CellMetrics,
    options: RenderOptions<'_>,
) {
    if images.is_empty() {
        return;
    }
    let low24_index = build_low24_index(images.keys().copied());

    let mut completed = Vec::new();
    let mut active = Vec::new();
    for row in 0..grid.rows {
        let segments = row_placeholder_segments(grid.visible_line(row), &low24_index);
        active = fold_placeholder_row(row, segments, &mut active, &mut completed);
    }
    completed.append(&mut active);

    for b in &completed {
        if let Some(image) = images.get(&b.id) {
            blit_placeholder_box(dst, image, b, grid, metrics, options.padding);
        }
    }
}
