//! Wayland `wl_shm` + `pixman` CPU terminal renderer with `fcft` glyph compositing
//! and native Kitty Graphics Protocol image support.

use std::collections::HashMap;

use wayland_client::QueueHandle;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::protocol::wl_surface::WlSurface;

use crate::error::RenderError;
use crate::event_loop::AppState;
use crate::font::FontManager;
use crate::grid::Grid;

mod colors;
pub mod image;
pub mod pixman_ffi;
pub mod procedural;
pub mod shm;
pub mod text;

pub use colors::{ColorScheme, HoveredHyperlinkSpan, RenderOptions};
pub use image::CachedImage;

use image::{render_image_placements, render_unicode_placeholders, sync_cached_images};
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

/// Renders one complete terminal frame directly into an `XRGB8888` pixel buffer.
///
/// This pure-CPU entrypoint is shared by the live Wayland `wl_shm` renderer and headless
/// unit tests that inspect rendered pixels without a Wayland compositor.
///
/// # Errors
/// Returns [`RenderError::InvalidDimensions`] when `size` is invalid or `pixels` is too small.
pub fn render_grid_to_pixels(
    pixels: &mut [u32],
    size: [u32; 2],
    grid: &mut Grid,
    colors: ColorScheme<'_>,
    fonts: &FontManager,
    images: &mut HashMap<u32, CachedImage>,
    options: RenderOptions<'_>,
) -> Result<(), RenderError> {
    let [width, height] = validate_dimensions(size)?;
    sync_cached_images(images, &mut grid.graphics);

    let mut dst = PixmanImage::from_xrgb8888_mut(pixels, width, height)
        .ok_or(RenderError::InvalidDimensions(width, height))?;

    // Pass 0: clear entire surface with default background color.
    let bg = PixmanColor::from_rgb(colors.background);
    dst.fill_rect(PIXMAN_OP_SRC, bg, 0, 0, width as i32, height as i32);

    let ctx = FrameContext {
        grid,
        colors,
        fonts,
        metrics: fonts.metrics,
        options,
        cursor: cursor_cell(grid),
    };

    // Pass 1: cell backgrounds, selection highlight, and block cursor.
    for row in 0..grid.rows {
        draw_row_backgrounds(&mut dst, row, &ctx);
    }

    // Pass 2: Kitty graphics placements behind text (z < 0).
    render_image_placements(&mut dst, images, grid, true, fonts.metrics, options);

    // Pass 3: glyphs, ligatures, procedural box/block characters, underlines, strikethrough.
    for row in 0..grid.rows {
        draw_row_foregrounds(&mut dst, row, &ctx);
    }

    // Pass 4: beam/underline cursor and inline IME preedit overlay.
    draw_overlays(&mut dst, &ctx);

    // Pass 5: Kitty graphics placements above text (z >= 0) and Unicode placeholders.
    render_image_placements(&mut dst, images, grid, false, fonts.metrics, options);
    render_unicode_placeholders(&mut dst, images, grid, fonts.metrics, options);

    for row in 0..grid.rows {
        grid.visible_line(row).dirty.set(false);
    }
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

    /// Renders `grid` into the next free `wl_shm` buffer and stages it for [`Self::present`].
    ///
    /// # Errors
    /// Returns [`RenderError`] if SHM allocation or dimensions fail.
    #[allow(clippy::too_many_arguments)]
    pub fn render_grid(
        &mut self,
        shm: &WlShm,
        qh: &QueueHandle<AppState>,
        grid: &mut Grid,
        colors: ColorScheme<'_>,
        fonts: &FontManager,
        size: [u32; 2],
        options: RenderOptions<'_>,
    ) -> Result<(), RenderError> {
        let size = validate_dimensions(size)?;
        self.size = size;
        let slot = self.pool.acquire(shm, qh, size)?;
        render_grid_to_pixels(
            slot.pixels_mut(),
            size,
            grid,
            colors,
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

    use crate::color::{Color, Rgb};
    use crate::font::FontManager;
    use crate::grid::{CellFlags, CursorShape, Grid};
    use crate::input::ime::Preedit;
    use crate::input::selection::{Selection, SelectionPoint, SelectionType};
    use crate::theme::Theme;

    use super::image::build_low24_index;
    use super::text::ascii_ligature_run;
    use super::*;

    fn test_fonts() -> FontManager {
        FontManager::load(14.0).expect("load monospace via fcft")
    }

    fn render_test_frame(
        grid: &mut Grid,
        fonts: &FontManager,
        options: RenderOptions<'_>,
    ) -> (Vec<u32>, [u32; 2]) {
        let theme = Theme::default();
        let colors = ColorScheme::from(&theme);
        let w = (grid.cols as u32) * fonts.metrics.cell_width + u32::from(options.padding[0]) * 2;
        let h = (grid.rows as u32) * fonts.metrics.cell_height + u32::from(options.padding[1]) * 2;
        let mut pixels = vec![0u32; (w as usize) * (h as usize)];
        let mut images = HashMap::new();
        render_grid_to_pixels(
            &mut pixels,
            [w, h],
            grid,
            colors,
            fonts,
            &mut images,
            options,
        )
        .expect("render frame");
        (pixels, [w, h])
    }

    fn rgb_word(rgb: Rgb) -> u32 {
        ((rgb.r as u32) << 16) | ((rgb.g as u32) << 8) | (rgb.b as u32)
    }

    #[test]
    fn renders_default_background_and_visible_text_pixels() {
        let fonts = test_fonts();
        let mut grid = Grid::new(10, 2, 0);
        grid.cursor.visible = false;
        grid.lines[0].cells[0].c = 'H';
        grid.lines[0].cells[1].c = 'i';

        let (pixels, _) = render_test_frame(&mut grid, &fonts, RenderOptions::default());
        let bg = rgb_word(Theme::default().default_bg());
        let non_bg = pixels
            .iter()
            .filter(|&&px| (px & 0x00FF_FFFF) != bg)
            .count();
        assert!(non_bg > 10, "expected rendered glyph pixels, got {non_bg}");
    }

    #[test]
    fn hidden_text_stays_background_and_reverse_swaps_colors() {
        let fonts = test_fonts();
        let mut grid = Grid::new(4, 1, 0);
        grid.cursor.visible = false;
        grid.lines[0].cells[0].c = 'X';
        grid.lines[0].cells[0].flags = CellFlags::HIDDEN;

        let (pixels, _) = render_test_frame(&mut grid, &fonts, RenderOptions::default());
        let bg = rgb_word(Theme::default().default_bg());
        assert!(pixels.iter().all(|&px| (px & 0x00FF_FFFF) == bg));

        grid.lines[0].cells[0].c = ' ';
        grid.lines[0].cells[0].flags = CellFlags::REVERSE;
        let (rev_pixels, _) = render_test_frame(&mut grid, &fonts, RenderOptions::default());
        let fg = rgb_word(Theme::default().default_fg());
        assert_eq!(rev_pixels[0] & 0x00FF_FFFF, fg);
    }

    #[test]
    fn procedural_full_block_fills_entire_cell_without_gaps() {
        let fonts = test_fonts();
        let mut grid = Grid::new(2, 1, 0);
        grid.cursor.visible = false;
        grid.lines[0].cells[0].c = '\u{2588}';
        grid.lines[0].cells[0].fg = Color::Rgb(0xFF, 0x00, 0x00);

        let (pixels, [w, _h]) = render_test_frame(&mut grid, &fonts, RenderOptions::default());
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
        let mut grid = Grid::new(8, 2, 0);
        grid.cursor.visible = true;
        grid.cursor.shape = CursorShape::Beam;
        grid.lines[0].cells[0].c = 'A';
        grid.lines[0].cells[0].flags = CellFlags::UNDERLINE | CellFlags::STRIKETHROUGH;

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
        let options = RenderOptions::new([4, 4], Some(&preedit), Some(&selection))
            .with_hovered_span(Some(HoveredHyperlinkSpan {
                line: 0,
                start_col: 0,
                end_col: 1,
            }));

        let (pixels, _) = render_test_frame(&mut grid, &fonts, options);
        let bg = rgb_word(Theme::default().default_bg());
        let lit = pixels
            .iter()
            .filter(|&&px| (px & 0x00FF_FFFF) != bg)
            .count();
        assert!(lit > 20);
    }

    #[test]
    fn ligature_run_detection_and_low24_index_precedence() {
        let mut grid = Grid::new(10, 1, 0);
        for (i, c) in "a==b".chars().enumerate() {
            grid.lines[0].cells[i].c = c;
        }
        let line = grid.visible_line(0);
        assert_eq!(ascii_ligature_run(line, 0), None);
        assert_eq!(ascii_ligature_run(line, 1), Some(2));
        assert_eq!(ascii_ligature_run(line, 3), None);

        let index = build_low24_index([0x0100_0005, 0x0000_0005].into_iter());
        assert_eq!(index.get(&5), Some(&5));
    }

    #[test]
    fn invalid_dimensions_rejected() {
        assert!(Renderer::new([0, 100]).is_err());
        assert!(Renderer::new([100, 0]).is_err());
        assert!(Renderer::new([800, 600]).is_ok());
    }

    #[test]
    fn kitty_image_placement_composites_onto_shm_canvas() {
        use std::collections::HashSet;

        use crate::kitty::model::{ImageData, ImagePlacement};

        let fonts = test_fonts();
        let mut grid = Grid::new(4, 2, 0);
        grid.cursor.visible = false;

        let rgba = vec![
            0x00, 0xFF, 0x00, 0xFF, // green
            0x00, 0xFF, 0x00, 0xFF, // green
            0x00, 0xFF, 0x00, 0xFF, // green
            0x00, 0xFF, 0x00, 0xFF, // green
        ];
        grid.graphics
            .add_image(ImageData::new(42, 2, 2, rgba), &HashSet::new());
        grid.graphics.add_placement(ImagePlacement {
            image_id: 42,
            placement_id: 1,
            line: 0,
            col: 1,
            cols: 2,
            rows: 1,
            z_index: 1,
            ..ImagePlacement::default()
        });

        let (pixels, [w, _h]) = render_test_frame(&mut grid, &fonts, RenderOptions::default());
        let cw = fonts.metrics.cell_width as usize;
        let ch = fonts.metrics.cell_height as usize;
        // Cell (0, 1) center must be pure green from the Kitty image placement.
        let sample = pixels[(ch / 2) * (w as usize) + cw + (cw / 2)] & 0x00FF_FFFF;
        assert_eq!(sample, 0x0000_FF00);
    }

    #[test]
    fn procedural_box_drawing_lines_connect_to_cell_edges() {
        let fonts = test_fonts();
        let mut grid = Grid::new(3, 1, 0);
        grid.cursor.visible = false;
        grid.lines[0].cells[0].c = '\u{2500}';
        grid.lines[0].cells[0].fg = Color::Rgb(0xFF, 0xFF, 0xFF);
        grid.lines[0].cells[1].c = '\u{253C}';
        grid.lines[0].cells[1].fg = Color::Rgb(0xFF, 0xFF, 0xFF);

        let (pixels, [w, _h]) = render_test_frame(&mut grid, &fonts, RenderOptions::default());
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
