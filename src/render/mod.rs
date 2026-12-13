//! Wayland `wl_shm` + `pixman` CPU terminal renderer driven directly by `libghostty-vt`
//! [`VtRenderFrame`] snapshots and `fcft` glyph compositing.

use std::collections::HashMap;

use wayland_client::QueueHandle;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::protocol::wl_surface::WlSurface;

use crate::error::RenderError;
use crate::event_loop::AppState;
use crate::font::FontManager;
use crate::parser::Terminal;
use crate::vt::VtImageLayer;

mod colors;
pub mod image;
pub mod pixman_ffi;
pub mod procedural;
pub mod shm;
pub mod text;

pub use colors::{HoveredHyperlinkSpan, HyperlinkLineSpan, RenderOptions};
pub use image::CachedImage;

use image::{render_image_layer, sync_placement_images};
use pixman_ffi::{PIXMAN_OP_SRC, PixmanColor, PixmanImage};
use shm::{ShmBufferPool, checked_buffer_byte_len};
use text::{FrameContext, cursor_cell, draw_overlays, draw_row_backgrounds, draw_row_foregrounds};

/// Validates non-zero physical buffer dimensions against Wayland SHM integer bounds.
///
/// # Errors
/// Returns [`RenderError::InvalidDimensions`] when dimensions are zero or overflow `i32` strides.
pub fn validate_dimensions([width, height]: [u32; 2]) -> Result<[u32; 2], RenderError> {
    let _ = checked_buffer_byte_len(width, height)?;
    Ok([width, height])
}

/// Renders one complete terminal frame from `terminal` directly into an `XRGB8888` pixel buffer.
///
/// # Errors
/// Returns [`RenderError::InvalidDimensions`] when `size` is invalid or `pixels` is too small.
pub fn render_terminal_to_pixels(
    pixels: &mut [u32],
    size: [u32; 2],
    terminal: &mut Terminal,
    fonts: &FontManager,
    images: &mut HashMap<u32, CachedImage>,
    options: RenderOptions<'_>,
) -> Result<(), RenderError> {
    let [width, height] = validate_dimensions(size)?;
    let frame = terminal.snapshot_frame();
    let (_, viewport_top_abs_line, _) = terminal.vt.scrollbar();
    sync_placement_images(images, terminal, &frame.images);

    let mut dst = PixmanImage::from_xrgb8888_mut(pixels, width, height)
        .ok_or(RenderError::InvalidDimensions(width, height))?;

    // Pass 0: clear entire surface with active terminal background color.
    let bg = PixmanColor::from_rgb(frame.colors.background);
    dst.fill_rect(PIXMAN_OP_SRC, bg, 0, 0, width as i32, height as i32);

    let grid_size = (frame.cols, frame.rows);
    let ctx = FrameContext {
        frame: &frame,
        viewport_top_abs_line,
        fonts,
        metrics: fonts.metrics,
        options,
        cursor: cursor_cell(&frame),
    };

    // Pass 1: Kitty placements below cell backgrounds.
    render_image_layer(
        &mut dst,
        images,
        &frame.images,
        VtImageLayer::BelowBackground,
        grid_size,
        fonts.metrics,
        options,
    );

    // Pass 2: cell backgrounds, selection highlight, and block cursor.
    for row in 0..frame.rows {
        draw_row_backgrounds(&mut dst, row, &ctx);
    }

    // Pass 3: Kitty placements above backgrounds and below text.
    render_image_layer(
        &mut dst,
        images,
        &frame.images,
        VtImageLayer::BelowText,
        grid_size,
        fonts.metrics,
        options,
    );

    // Pass 4: glyphs, ligatures, procedural box/block characters, decorations.
    for row in 0..frame.rows {
        draw_row_foregrounds(&mut dst, row, &ctx);
    }

    // Pass 5: beam/underline cursor and inline IME preedit overlay.
    draw_overlays(&mut dst, &ctx);

    // Pass 6: Kitty placements above text (z >= 0) and virtual/placeholder placements.
    render_image_layer(
        &mut dst,
        images,
        &frame.images,
        VtImageLayer::AboveText,
        grid_size,
        fonts.metrics,
        options,
    );

    Ok(())
}

/// Owns the Wayland SHM double-buffer pool and premultiplied Kitty image cache.
pub struct Renderer {
    pool: ShmBufferPool,
    images: HashMap<u32, CachedImage>,
    pending_buffer: Option<(WlBuffer, [i32; 2])>,
    size: [u32; 2],
}

impl Renderer {
    /// Creates a new SHM/pixman renderer sized to the initial configured window dimensions.
    ///
    /// # Errors
    /// Returns [`RenderError::InvalidDimensions`] when `size` is zero or overflows SHM strides.
    pub fn new(size: [u32; 2]) -> Result<Self, RenderError> {
        let size = validate_dimensions(size)?;
        Ok(Self {
            pool: ShmBufferPool::new(),
            images: HashMap::new(),
            pending_buffer: None,
            size,
        })
    }

    /// Releases cached SHM buffers so the next frame allocates fresh clean buffers.
    pub fn clear_cache(&mut self) {
        self.pool.clear();
        self.pending_buffer = None;
    }

    /// Updates target physical dimensions, invalidating mismatched SHM buffers.
    ///
    /// # Errors
    /// Returns [`RenderError::InvalidDimensions`] when `size` is zero or overflows SHM strides.
    pub fn resize(&mut self, size: [u32; 2]) -> Result<(), RenderError> {
        let size = validate_dimensions(size)?;
        if self.size != size {
            self.size = size;
            self.pool.clear();
            self.pending_buffer = None;
        }
        Ok(())
    }

    /// Renders `terminal` into the next free `wl_shm` buffer and stages it for [`Self::present`].
    ///
    /// # Errors
    /// Returns [`RenderError`] if SHM allocation or dimensions fail.
    #[allow(clippy::too_many_arguments)]
    pub fn render_terminal(
        &mut self,
        shm: &WlShm,
        qh: &QueueHandle<AppState>,
        terminal: &mut Terminal,
        fonts: &FontManager,
        size: [u32; 2],
        options: RenderOptions<'_>,
    ) -> Result<(), RenderError> {
        let size = validate_dimensions(size)?;
        self.size = size;
        let slot = self.pool.acquire(shm, qh, size)?;
        render_terminal_to_pixels(
            slot.pixels_mut(),
            size,
            terminal,
            fonts,
            &mut self.images,
            options,
        )?;
        slot.mark_busy();
        self.pending_buffer = Some((
            slot.wl_buffer().clone(),
            [slot.width() as i32, slot.height() as i32],
        ));
        Ok(())
    }

    /// Attaches the staged SHM buffer, marks full buffer damage, and commits `surface`.
    ///
    /// # Errors
    /// Returns [`RenderError::SurfaceNotInitialized`] if called before a frame was rendered.
    pub fn present(&mut self, surface: &WlSurface) -> Result<(), RenderError> {
        let Some((buffer, [w, h])) = self.pending_buffer.take() else {
            return Err(RenderError::SurfaceNotInitialized);
        };
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, w, h);
        surface.commit();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::color::Rgb;
    use crate::font::FontManager;
    use crate::grid::CursorShape;
    use crate::input::ime::Preedit;
    use crate::input::selection::{Selection, SelectionPoint, SelectionType};
    use crate::parser::Terminal;

    use super::text::ascii_ligature_run;
    use super::*;

    fn test_fonts() -> FontManager {
        FontManager::load(14.0).expect("load monospace via fcft")
    }

    fn render_test_frame(
        term: &mut Terminal,
        fonts: &FontManager,
        options: RenderOptions<'_>,
    ) -> (Vec<u32>, [u32; 2]) {
        let w = (term.cols() as u32) * fonts.metrics.cell_width + u32::from(options.padding[0]) * 2;
        let h =
            (term.rows() as u32) * fonts.metrics.cell_height + u32::from(options.padding[1]) * 2;
        let mut pixels = vec![0u32; (w as usize) * (h as usize)];
        let mut images = HashMap::new();
        render_terminal_to_pixels(&mut pixels, [w, h], term, fonts, &mut images, options)
            .expect("render frame");
        (pixels, [w, h])
    }

    fn rgb_word(rgb: Rgb) -> u32 {
        ((rgb.r as u32) << 16) | ((rgb.g as u32) << 8) | (rgb.b as u32)
    }

    #[test]
    fn renders_default_background_and_visible_text_pixels() {
        let fonts = test_fonts();
        let mut term = Terminal::new(10, 2, 0);
        term.process_bytes(b"\x1b[?25lHi");

        let (pixels, _) = render_test_frame(&mut term, &fonts, RenderOptions::default());
        let bg = rgb_word(term.theme.default_bg());
        let non_bg = pixels
            .iter()
            .filter(|&&px| (px & 0x00FF_FFFF) != bg)
            .count();
        assert!(non_bg > 10, "expected rendered glyph pixels, got {non_bg}");
    }

    #[test]
    fn hidden_text_stays_background_and_reverse_swaps_colors() {
        let fonts = test_fonts();
        let mut term = Terminal::new(4, 1, 0);
        term.process_bytes(b"\x1b[?25l\x1b[8mX");

        let (pixels, _) = render_test_frame(&mut term, &fonts, RenderOptions::default());
        let bg = rgb_word(term.theme.default_bg());
        assert!(pixels.iter().all(|&px| (px & 0x00FF_FFFF) == bg));

        term.process_bytes(b"\x1b[0m\x1b[H\x1b[7m ");
        let (rev_pixels, _) = render_test_frame(&mut term, &fonts, RenderOptions::default());
        let fg = rgb_word(term.theme.default_fg());
        assert_eq!(rev_pixels[0] & 0x00FF_FFFF, fg);
    }

    #[test]
    fn procedural_full_block_fills_entire_cell_without_gaps() {
        let fonts = test_fonts();
        let mut term = Terminal::new(2, 1, 0);
        term.process_bytes("\x1b[?25l\x1b[38;2;255;0;0m\u{2588}".as_bytes());

        let (pixels, [w, _h]) = render_test_frame(&mut term, &fonts, RenderOptions::default());
        let cw = fonts.metrics.cell_width as usize;
        let ch = fonts.metrics.cell_height as usize;
        assert_eq!(pixels[0] & 0x00FF_FFFF, 0x00FF_0000);
        assert_eq!(
            pixels[(ch - 1) * (w as usize) + (cw - 1)] & 0x00FF_FFFF,
            0x00FF_0000
        );
    }

    #[test]
    fn renders_cursor_selection_decorations_and_preedit() {
        let fonts = test_fonts();
        let mut term = Terminal::new(8, 2, 0);
        term.set_cursor_shape(CursorShape::Beam);
        term.process_bytes(b"\x1b[4;9mA");

        let selection = Selection::new(
            SelectionPoint::new(0, 0),
            SelectionPoint::new(0, 2),
            SelectionType::Simple,
        );
        let preedit = Preedit {
            text: "中".to_string(),
            cursor_begin: 0,
            cursor_end: 0,
        };
        let hovered = HoveredHyperlinkSpan::from_segments(vec![
            colors::HyperlinkLineSpan {
                line: 0,
                start_col: 0,
                end_col: 1,
            },
            colors::HyperlinkLineSpan {
                line: 1,
                start_col: 0,
                end_col: 1,
            },
        ])
        .expect("non-empty span");
        assert!(hovered.contains(0, 1));
        assert!(hovered.contains(1, 0));
        assert!(!hovered.contains(0, 2));
        let options = RenderOptions::new([4, 4], Some(&preedit), Some(&selection))
            .with_hovered_span(Some(&hovered));

        let (pixels, _) = render_test_frame(&mut term, &fonts, options);
        let bg = rgb_word(term.theme.default_bg());
        let lit = pixels
            .iter()
            .filter(|&&px| (px & 0x00FF_FFFF) != bg)
            .count();
        assert!(lit > 20);
    }

    #[test]
    fn ligature_run_detection_works_on_vt_render_rows() {
        let mut term = Terminal::new(10, 1, 0);
        term.process_bytes(b"a==b");
        let frame = term.snapshot_frame();
        assert_eq!(ascii_ligature_run(&frame.lines[0], 0), None);
        assert_eq!(ascii_ligature_run(&frame.lines[0], 1), Some(2));
        assert_eq!(ascii_ligature_run(&frame.lines[0], 3), None);
    }

    #[test]
    fn invalid_dimensions_rejected() {
        assert!(Renderer::new([0, 100]).is_err());
        assert!(Renderer::new([100, 0]).is_err());
        assert!(Renderer::new([800, 600]).is_ok());
    }

    #[test]
    fn kitty_image_placement_composites_onto_shm_canvas() {
        let fonts = test_fonts();
        let mut term = Terminal::new(4, 2, 0);
        term.resize(
            4,
            2,
            [
                fonts.metrics.cell_width as u16,
                fonts.metrics.cell_height as u16,
            ],
        );
        // Hide cursor, move to col 2 (1-based), transmit 1x1 green RGBA pixel (0, 255, 0, 255 -> AAD/AP8= is wrong; [0,255,0,255] in base64 = "AP8A/w==")
        term.process_bytes(b"\x1b[?25l\x1b[1;2H\x1b_Ga=T,f=32,s=1,v=1,i=42,c=2,r=1;AP8A/w==\x1b\\");

        let (pixels, [w, _h]) = render_test_frame(&mut term, &fonts, RenderOptions::default());
        let cw = fonts.metrics.cell_width as usize;
        let ch = fonts.metrics.cell_height as usize;
        let sample = pixels[(ch / 2) * (w as usize) + cw + (cw / 2)] & 0x00FF_FFFF;
        assert_eq!(sample, 0x0000_FF00);
    }

    #[test]
    fn procedural_box_drawing_lines_connect_to_cell_edges() {
        let fonts = test_fonts();
        let mut term = Terminal::new(3, 1, 0);
        term.process_bytes("\x1b[?25l\x1b[38;2;255;255;255m\u{2500}\u{253C}".as_bytes());

        let (pixels, [w, _h]) = render_test_frame(&mut term, &fonts, RenderOptions::default());
        let cw = fonts.metrics.cell_width as usize;
        let ch = fonts.metrics.cell_height as usize;
        let mid_y = ch / 2;
        assert_eq!(pixels[mid_y * (w as usize)] & 0x00FF_FFFF, 0x00FF_FFFF);
        assert_eq!(
            pixels[mid_y * (w as usize) + cw + (cw / 2)] & 0x00FF_FFFF,
            0x00FF_FFFF
        );
    }
}
