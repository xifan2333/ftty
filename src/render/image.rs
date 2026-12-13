//! Kitty Graphics CPU image cache (`PIXMAN_a8r8g8b8`) and placement compositing from `libghostty-vt`.

use std::collections::HashMap;

use crate::font::CellMetrics;
use crate::parser::Terminal;
use crate::vt::{VtImageFormat, VtImageLayer, VtImagePlacement, VtImageRef};

use super::colors::RenderOptions;
use super::pixman_ffi::{PixmanImage, PixmanTransform, rgba8_to_premultiplied_argb32};

/// Decoded Kitty image cached as premultiplied native-endian `PIXMAN_a8r8g8b8` pixels.
pub struct CachedImage {
    pub width: u32,
    pub height: u32,
    pub generation: u64,
    pub pixels: Vec<u32>,
}

fn image_pixels_to_argb32(img: &VtImageRef<'_>) -> Vec<u32> {
    match img.format {
        VtImageFormat::Rgba => rgba8_to_premultiplied_argb32(img.pixels),
        VtImageFormat::Rgb => {
            let mut out = Vec::with_capacity(img.pixels.len() / 3);
            for px in img.pixels.as_chunks::<3>().0 {
                out.push(
                    0xFF00_0000
                        | (u32::from(px[0]) << 16)
                        | (u32::from(px[1]) << 8)
                        | u32::from(px[2]),
                );
            }
            out
        }
        VtImageFormat::GrayAlpha => {
            let mut out = Vec::with_capacity(img.pixels.len() / 2);
            for px in img.pixels.as_chunks::<2>().0 {
                let a = u32::from(px[1]);
                let g = (u32::from(px[0]) * a + 127) / 255;
                out.push((a << 24) | (g << 16) | (g << 8) | g);
            }
            out
        }
        VtImageFormat::Gray => img
            .pixels
            .iter()
            .map(|&g| {
                let g = u32::from(g);
                0xFF00_0000 | (g << 16) | (g << 8) | g
            })
            .collect(),
    }
}

/// Ensures every image referenced by `placements` is cached at its current generation,
/// and evicts images no longer referenced on screen.
pub fn sync_placement_images(
    cache: &mut HashMap<u32, CachedImage>,
    terminal: &Terminal,
    placements: &[VtImagePlacement],
) {
    cache.retain(|id, entry| {
        placements
            .iter()
            .any(|p| p.image_id == *id && p.image_generation == entry.generation)
    });

    for p in placements {
        let up_to_date = cache
            .get(&p.image_id)
            .is_some_and(|c| c.generation == p.image_generation);
        if up_to_date {
            continue;
        }
        if let Some(img) = terminal.kitty_image(p.image_id) {
            cache.insert(
                p.image_id,
                CachedImage {
                    width: img.width,
                    height: img.height,
                    generation: img.generation,
                    pixels: image_pixels_to_argb32(&img),
                },
            );
        }
    }
}

fn clip_placement(
    p: &VtImagePlacement,
    cols: usize,
    rows: usize,
    metrics: CellMetrics,
    padding: [u16; 2],
    img: &CachedImage,
) -> Option<([f32; 4], [[f32; 2]; 2])> {
    let cw = metrics.cell_width as f32;
    let ch = metrics.cell_height as f32;
    let pad_x = f32::from(padding[0]);
    let pad_y = f32::from(padding[1]);

    let orig_x0 = pad_x + (p.viewport_col as f32) * cw + (p.cell_offset_x as f32);
    let orig_y0 = pad_y + (p.viewport_row as f32) * ch + (p.cell_offset_y as f32);
    let orig_w = (p.pixel_width as f32).max(1.0);
    let orig_h = (p.pixel_height as f32).max(1.0);
    let orig_x1 = orig_x0 + orig_w;
    let orig_y1 = orig_y0 + orig_h;

    let clip_max_x = pad_x + (cols as f32) * cw;
    let clip_max_y = pad_y + (rows as f32) * ch;
    let x0 = orig_x0.clamp(pad_x, clip_max_x);
    let x1 = orig_x1.clamp(pad_x, clip_max_x);
    let y0 = orig_y0.clamp(pad_y, clip_max_y);
    let y1 = orig_y1.clamp(pad_y, clip_max_y);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }

    let sx0 = p.source_x as f32;
    let sy0 = p.source_y as f32;
    let sw = if p.source_width > 0 {
        (p.source_width as f32).min(img.width as f32 - sx0)
    } else {
        img.width as f32 - sx0
    };
    let sh = if p.source_height > 0 {
        (p.source_height as f32).min(img.height as f32 - sy0)
    } else {
        img.height as f32 - sy0
    };
    if sw <= 0.0 || sh <= 0.0 {
        return None;
    }

    let crop = [
        [
            sx0 + sw * ((x0 - orig_x0) / orig_w),
            sy0 + sh * ((y0 - orig_y0) / orig_h),
        ],
        [
            sx0 + sw * ((x1 - orig_x0) / orig_w),
            sy0 + sh * ((y1 - orig_y0) / orig_h),
        ],
    ];
    Some(([x0, y0, x1, y1], crop))
}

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

/// Composites all placements belonging to `layer`, ordered from lowest to highest z-index.
pub fn render_image_layer(
    dst: &mut PixmanImage<'_>,
    cache: &HashMap<u32, CachedImage>,
    placements: &[VtImagePlacement],
    layer: VtImageLayer,
    grid_size: (usize, usize),
    metrics: CellMetrics,
    options: RenderOptions<'_>,
) {
    if cache.is_empty() || placements.is_empty() {
        return;
    }
    let mut layer_items: Vec<&VtImagePlacement> =
        placements.iter().filter(|p| p.layer == layer).collect();
    if layer_items.is_empty() {
        return;
    }
    layer_items.sort_by_key(|p| p.z);

    let (cols, rows) = grid_size;
    for p in layer_items {
        let Some(img) = cache.get(&p.image_id) else {
            continue;
        };
        if let Some((dest, crop)) = clip_placement(p, cols, rows, metrics, options.padding, img) {
            blit_cropped_image(dst, img, dest, crop);
        }
    }
}
