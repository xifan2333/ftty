//! Thin, audited FFI wrapper around the system `pixman-1` C library (`>= 0.32.0`).
//!
//! Provides zero-copy wrapping of `wl_shm` `XRGB8888` pixel buffers, SIMD-accelerated
//! solid fills, alpha/subpixel glyph compositing directly from `fcft`'s `pixman_image_t*`,
//! and bilinear-scaled `ARGB8888` image compositing for Kitty Graphics placements.

#![allow(unsafe_code)]
// Removed when `Renderer` switches over to `pixman_ffi` in the cutover commit.
#![allow(dead_code)]

use std::ffi::{c_int, c_void};
use std::marker::PhantomData;

use crate::color::Rgb;

pub const PIXMAN_OP_SRC: u32 = 0x01;
pub const PIXMAN_OP_OVER: u32 = 0x03;

/// `PIXMAN_FORMAT(32, PIXMAN_TYPE_ARGB, 8, 8, 8, 8)`
pub const PIXMAN_A8R8G8B8: u32 = 0x2002_8888;
/// `PIXMAN_FORMAT(32, PIXMAN_TYPE_ARGB, 0, 8, 8, 8)`
pub const PIXMAN_X8R8G8B8: u32 = 0x2002_0888;

pub const PIXMAN_FILTER_NEAREST: u32 = 3;
pub const PIXMAN_FILTER_BILINEAR: u32 = 4;

/// Premultiplied 16-bit-per-channel color passed to `pixman` operations.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixmanColor {
    pub red: u16,
    pub green: u16,
    pub blue: u16,
    pub alpha: u16,
}

impl PixmanColor {
    /// Creates an opaque `PixmanColor` from 8-bit sRGB channels.
    #[must_use]
    pub const fn from_rgb(rgb: Rgb) -> Self {
        Self {
            red: (rgb.r as u16) * 0x0101,
            green: (rgb.g as u16) * 0x0101,
            blue: (rgb.b as u16) * 0x0101,
            alpha: 0xFFFF,
        }
    }

    /// Creates a premultiplied `PixmanColor` from 8-bit RGB and alpha `[0..=255]`.
    #[must_use]
    pub const fn from_rgba(rgb: Rgb, alpha: u8) -> Self {
        let a = (alpha as u32) * 0x0101;
        let r = (((rgb.r as u32) * (alpha as u32) + 127) / 255) * 0x0101;
        let g = (((rgb.g as u32) * (alpha as u32) + 127) / 255) * 0x0101;
        let b = (((rgb.b as u32) * (alpha as u32) + 127) / 255) * 0x0101;
        Self {
            red: r as u16,
            green: g as u16,
            blue: b as u16,
            alpha: a as u16,
        }
    }
}

/// 32-bit integer bounding box `[x1, x2) x [y1, y2)` for `pixman_image_fill_boxes`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixmanBox32 {
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}

/// 3x3 fixed-point (16.16) projective transform matrix for scaled/cropped image compositing.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct PixmanTransform {
    pub matrix: [[i32; 3]; 3],
}

impl PixmanTransform {
    /// Builds a destination-to-source affine transform mapping `[0, dst_w] x [0, dst_h]`
    /// onto `[src_x0, src_x1] x [src_y0, src_y1]`.
    #[must_use]
    pub fn crop_scale(
        src_x0: f32,
        src_y0: f32,
        src_x1: f32,
        src_y1: f32,
        dst_w: f32,
        dst_h: f32,
    ) -> Self {
        let sx = if dst_w > 0.0 {
            (src_x1 - src_x0) / dst_w
        } else {
            1.0
        };
        let sy = if dst_h > 0.0 {
            (src_y1 - src_y0) / dst_h
        } else {
            1.0
        };
        Self {
            matrix: [
                [f32_to_fixed(sx), 0, f32_to_fixed(src_x0)],
                [0, f32_to_fixed(sy), f32_to_fixed(src_y0)],
                [0, 0, 0x0001_0000],
            ],
        }
    }
}

#[inline]
fn f32_to_fixed(value: f32) -> i32 {
    (f64::from(value) * 65536.0)
        .round()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

unsafe extern "C" {
    fn pixman_image_create_solid_fill(color: *const PixmanColor) -> *mut c_void;
    fn pixman_image_create_bits_no_clear(
        format: u32,
        width: c_int,
        height: c_int,
        bits: *mut u32,
        rowstride_bytes: c_int,
    ) -> *mut c_void;
    fn pixman_image_unref(image: *mut c_void) -> c_int;
    fn pixman_image_set_transform(image: *mut c_void, transform: *const PixmanTransform) -> c_int;
    fn pixman_image_set_filter(
        image: *mut c_void,
        filter: u32,
        filter_params: *const i32,
        n_filter_params: c_int,
    ) -> c_int;
    fn pixman_image_fill_boxes(
        op: u32,
        dest: *mut c_void,
        color: *const PixmanColor,
        n_boxes: c_int,
        boxes: *const PixmanBox32,
    ) -> c_int;
    fn pixman_image_composite32(
        op: u32,
        src: *mut c_void,
        mask: *mut c_void,
        dest: *mut c_void,
        src_x: i32,
        src_y: i32,
        mask_x: i32,
        mask_y: i32,
        dest_x: i32,
        dest_y: i32,
        width: i32,
        height: i32,
    );
}

/// Owned `pixman_image_t*` borrowing its underlying pixel slice for lifetime `'a`.
pub struct PixmanImage<'a> {
    raw: *mut c_void,
    width: i32,
    height: i32,
    _pixels: PhantomData<&'a mut [u32]>,
}

fn validated_bits_layout(len: usize, width: u32, height: u32) -> Option<(i32, i32, i32)> {
    let expected = (width as usize).checked_mul(height as usize)?;
    if width == 0 || height == 0 || len < expected {
        return None;
    }
    let stride = i32::try_from(width.checked_mul(4)?).ok()?;
    let w = i32::try_from(width).ok()?;
    let h = i32::try_from(height).ok()?;
    Some((w, h, stride))
}

impl<'a> PixmanImage<'a> {
    /// Wraps a mutable `XRGB8888` pixel buffer without copying or clearing it.
    #[must_use]
    pub fn from_xrgb8888_mut(pixels: &'a mut [u32], width: u32, height: u32) -> Option<Self> {
        let (w, h, stride) = validated_bits_layout(pixels.len(), width, height)?;
        // SAFETY: `pixels` stays exclusively borrowed for `'a` and contains at least
        // `width * height` `u32` elements matching `stride == width * 4`.
        let raw = unsafe {
            pixman_image_create_bits_no_clear(PIXMAN_X8R8G8B8, w, h, pixels.as_mut_ptr(), stride)
        };
        if raw.is_null() {
            return None;
        }
        Some(Self {
            raw,
            width: w,
            height: h,
            _pixels: PhantomData,
        })
    }

    /// Wraps an immutable premultiplied `ARGB8888` source pixel buffer (read-only by callers).
    #[must_use]
    pub fn from_argb8888_ref(pixels: &'a [u32], width: u32, height: u32) -> Option<Self> {
        let (w, h, stride) = validated_bits_layout(pixels.len(), width, height)?;
        // SAFETY: `pixman` only reads from source images passed to `pixman_image_composite32`;
        // `pixels` stays borrowed for `'a` and covers `width * height` `u32` elements.
        let raw = unsafe {
            pixman_image_create_bits_no_clear(
                PIXMAN_A8R8G8B8,
                w,
                h,
                pixels.as_ptr().cast_mut(),
                stride,
            )
        };
        if raw.is_null() {
            return None;
        }
        Some(Self {
            raw,
            width: w,
            height: h,
            _pixels: PhantomData,
        })
    }

    /// Creates a 1x1 repeating solid-fill image for tinting glyph masks.
    #[must_use]
    pub fn solid(color: PixmanColor) -> Option<PixmanImage<'static>> {
        // SAFETY: `color` is a valid stack `PixmanColor` copied by `pixman_image_create_solid_fill`.
        let raw = unsafe { pixman_image_create_solid_fill(&color) };
        if raw.is_null() {
            return None;
        }
        Some(PixmanImage {
            raw,
            width: 1,
            height: 1,
            _pixels: PhantomData,
        })
    }

    #[must_use]
    pub const fn width(&self) -> i32 {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> i32 {
        self.height
    }

    /// Sets a source projective transform and filter for scaled image blits.
    pub fn set_transform_and_filter(&mut self, transform: &PixmanTransform, bilinear: bool) {
        let filter = if bilinear {
            PIXMAN_FILTER_BILINEAR
        } else {
            PIXMAN_FILTER_NEAREST
        };
        // SAFETY: `self.raw` is a valid `pixman_image_t` and `transform` is copied by pixman.
        unsafe {
            let _ = pixman_image_set_transform(self.raw, transform);
            let _ = pixman_image_set_filter(self.raw, filter, std::ptr::null(), 0);
        }
    }

    /// Fills one or more 32-bit boxes on this destination image using `PIXMAN_OP_SRC` or `OVER`.
    pub fn fill_boxes(&mut self, op: u32, color: PixmanColor, boxes: &[PixmanBox32]) {
        if boxes.is_empty() {
            return;
        }
        let Ok(count) = c_int::try_from(boxes.len()) else {
            return;
        };
        // SAFETY: `self.raw` is uniquely borrowed via `&mut self` and `boxes` has `count` elements.
        unsafe {
            let _ = pixman_image_fill_boxes(op, self.raw, &color, count, boxes.as_ptr());
        }
    }

    /// Fills a single rectangle `[x, x + w) x [y, y + h)` clipped to this image.
    pub fn fill_rect(&mut self, op: u32, color: PixmanColor, x: i32, y: i32, w: i32, h: i32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let bx = PixmanBox32 {
            x1: x,
            y1: y,
            x2: x.saturating_add(w),
            y2: y.saturating_add(h),
        };
        self.fill_boxes(op, color, &[bx]);
    }

    /// Composites a monochrome/subpixel glyph mask (`fcft_glyph.pix`) tinted with `fg`.
    ///
    /// # Safety
    /// `glyph_pix` must be a valid, live `pixman_image_t*` owned by `fcft`.
    pub unsafe fn composite_glyph_mask(
        &mut self,
        fg_solid: &PixmanImage<'_>,
        glyph_pix: *mut c_void,
        dest_x: i32,
        dest_y: i32,
        width: i32,
        height: i32,
    ) {
        if glyph_pix.is_null() || width <= 0 || height <= 0 {
            return;
        }
        // SAFETY: caller guarantees `glyph_pix` is a valid `pixman_image_t*`; `fg_solid.raw`
        // and `self.raw` are live `pixman_image_t*` handles.
        unsafe {
            pixman_image_composite32(
                PIXMAN_OP_OVER,
                fg_solid.raw,
                glyph_pix,
                self.raw,
                0,
                0,
                0,
                0,
                dest_x,
                dest_y,
                width,
                height,
            );
        }
    }

    /// Composites a color glyph (`fcft_glyph.pix` with `is_color_glyph == true`) directly.
    ///
    /// # Safety
    /// `color_pix` must be a valid, live `pixman_image_t*` owned by `fcft`.
    pub unsafe fn composite_color_glyph(
        &mut self,
        color_pix: *mut c_void,
        dest_x: i32,
        dest_y: i32,
        width: i32,
        height: i32,
    ) {
        if color_pix.is_null() || width <= 0 || height <= 0 {
            return;
        }
        // SAFETY: caller guarantees `color_pix` is a valid `pixman_image_t*`; `self.raw` is live.
        unsafe {
            pixman_image_composite32(
                PIXMAN_OP_OVER,
                color_pix,
                std::ptr::null_mut(),
                self.raw,
                0,
                0,
                0,
                0,
                dest_x,
                dest_y,
                width,
                height,
            );
        }
    }

    /// Composites a transformed source `PixmanImage` (e.g. a Kitty image placement) onto `self`.
    pub fn composite_image(
        &mut self,
        src: &PixmanImage<'_>,
        dest_x: i32,
        dest_y: i32,
        width: i32,
        height: i32,
    ) {
        if width <= 0 || height <= 0 {
            return;
        }
        // SAFETY: both `src.raw` and `self.raw` are live `pixman_image_t*` handles.
        unsafe {
            pixman_image_composite32(
                PIXMAN_OP_OVER,
                src.raw,
                std::ptr::null_mut(),
                self.raw,
                0,
                0,
                0,
                0,
                dest_x,
                dest_y,
                width,
                height,
            );
        }
    }
}

impl Drop for PixmanImage<'_> {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: `self.raw` was created by `pixman_image_create_*` and is unref'd once.
            unsafe {
                let _ = pixman_image_unref(self.raw);
            }
            self.raw = std::ptr::null_mut();
        }
    }
}

/// Converts unpremultiplied RGBA8 bytes (from Kitty Graphics decoding) into premultiplied
/// native-endian `PIXMAN_a8r8g8b8` `u32` words for zero-copy pixman compositing.
#[must_use]
pub fn rgba8_to_premultiplied_argb32(rgba: &[u8]) -> Vec<u32> {
    let mut out = Vec::with_capacity(rgba.len() / 4);
    for px in rgba.as_chunks::<4>().0 {
        let a = u32::from(px[3]);
        let r = (u32::from(px[0]) * a + 127) / 255;
        let g = (u32::from(px[1]) * a + 127) / 255;
        let b = (u32::from(px[2]) * a + 127) / 255;
        out.push((a << 24) | (r << 16) | (g << 8) | b);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::fcft_ffi::{FcftFont, FcftSubpixel};

    #[test]
    fn pixman_fill_and_alpha_over_composite() {
        let mut buf = vec![0u32; 16 * 16];
        let mut dst = PixmanImage::from_xrgb8888_mut(&mut buf, 16, 16).expect("wrap dst");
        let bg = PixmanColor::from_rgb(Rgb::new(0x10, 0x20, 0x30));
        dst.fill_rect(PIXMAN_OP_SRC, bg, 0, 0, 16, 16);

        let overlay = PixmanColor::from_rgba(Rgb::new(0xFF, 0x00, 0x00), 128);
        dst.fill_rect(PIXMAN_OP_OVER, overlay, 4, 4, 8, 8);
        drop(dst);

        assert_eq!(buf[0] & 0x00FF_FFFF, 0x0010_2030);
        let blended = buf[4 * 16 + 4];
        let r = (blended >> 16) & 0xFF;
        let b = blended & 0xFF;
        assert!(r > 0x70, "expected red blend, got {blended:#010x}");
        assert!(b < 0x20, "expected dimmed blue, got {blended:#010x}");
    }

    #[test]
    fn pixman_composites_fcft_glyph_directly_onto_xrgb_canvas() {
        let families = vec!["monospace".to_string()];
        let font = FcftFont::load(&families, 16.0, false, false).expect("load monospace");
        let glyph = font
            .rasterize_char('M', FcftSubpixel::HorizontalRgb)
            .expect("rasterize 'M'");

        let mut buf = vec![0u32; 32 * 32];
        let mut dst = PixmanImage::from_xrgb8888_mut(&mut buf, 32, 32).expect("wrap dst");
        let bg = PixmanColor::from_rgb(Rgb::new(0x00, 0x00, 0x00));
        dst.fill_rect(PIXMAN_OP_SRC, bg, 0, 0, 32, 32);

        let fg = PixmanImage::solid(PixmanColor::from_rgb(Rgb::new(0xFF, 0xFF, 0xFF)))
            .expect("solid fg");
        // SAFETY: `glyph` borrows live `font` and exposes a valid `fcft` `pixman_image_t*`.
        unsafe {
            dst.composite_glyph_mask(
                &fg,
                glyph.pixman_image_ptr(),
                4,
                4,
                glyph.width(),
                glyph.height(),
            );
        }
        drop(dst);

        let lit_pixels = buf.iter().filter(|&&px| (px & 0x00FF_FFFF) != 0).count();
        assert!(
            lit_pixels > 10,
            "expected lit glyph pixels, got {lit_pixels}"
        );
    }

    #[test]
    fn pixman_scales_premultiplied_kitty_image() {
        let rgba = [
            255u8, 0, 0, 255, // red
            0, 255, 0, 255, // green
            0, 0, 255, 255, // blue
            255, 255, 0, 128, // half-alpha yellow
        ];
        let argb = rgba8_to_premultiplied_argb32(&rgba);
        assert_eq!(argb[0], 0xFFFF_0000);
        assert_eq!(argb[3] >> 24, 0x80);

        let mut src = PixmanImage::from_argb8888_ref(&argb, 2, 2).expect("src");
        let xform = PixmanTransform::crop_scale(0.0, 0.0, 2.0, 2.0, 8.0, 8.0);
        src.set_transform_and_filter(&xform, false);

        let mut dst_buf = vec![0u32; 8 * 8];
        let mut dst = PixmanImage::from_xrgb8888_mut(&mut dst_buf, 8, 8).expect("dst");
        dst.composite_image(&src, 0, 0, 8, 8);
        drop(dst);

        assert_eq!(dst_buf[0] & 0x00FF_FFFF, 0x00FF_0000);
        assert_eq!(dst_buf[7] & 0x00FF_FFFF, 0x0000_FF00);
    }
}
