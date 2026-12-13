//! Font loading, fallback chaining, and cell metrics backed by the system `fcft` library.

use std::cell::RefCell;
use std::io;

use crate::grid::CellFlags;

pub mod fcft_ffi;

pub use fcft_ffi::{FcftFont, FcftGlyphRef, FcftSubpixel};

/// Cell size and baseline alignment metrics for the active font and font size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellMetrics {
    pub cell_width: u32,
    pub cell_height: u32,
    pub ascent: i32,
}

/// Minimum font size in points supported by the terminal.
pub const MIN_FONT_SIZE: f32 = 6.0;
/// Maximum user-facing font size in points supported by the terminal.
pub const MAX_FONT_SIZE: f32 = 72.0;
/// Maximum physical raster font size accounting for display scale factors (up to 4x HiDPI).
pub const MAX_RASTER_FONT_SIZE: f32 = MAX_FONT_SIZE * 4.0;

/// Converts typographic points to physical pixels at the standard 96 DPI baseline.
#[must_use]
pub fn points_to_pixels(points: f32) -> f32 {
    points * (96.0 / 72.0)
}

pub(crate) fn style_index(flags: CellFlags) -> usize {
    usize::from(flags.contains(CellFlags::BOLD))
        | (usize::from(flags.contains(CellFlags::ITALIC)) << 1)
}

/// Computes terminal [`CellMetrics`] from an instantiated regular `fcft` font.
fn compute_metrics(font: &FcftFont) -> CellMetrics {
    let advance = font
        .rasterize_char('M', FcftSubpixel::None)
        .map(|g| g.advance_x())
        .filter(|&adv| adv > 0)
        .unwrap_or_else(|| font.max_advance_x());
    let cell_width = advance.max(1) as u32;
    let cell_height = font.height().max(1) as u32;
    let ascent = font.ascent().max(0);
    CellMetrics {
        cell_width,
        cell_height,
        ascent,
    }
}

/// Manages `fcft` font chains (Regular, Bold, Italic, BoldItalic) and terminal cell metrics.
pub struct FontManager {
    regular: FcftFont,
    styled: RefCell<[Option<FcftFont>; 3]>,
    families: Vec<String>,
    pub font_size: f32,
    pub subpixel: bool,
    pub bgr: bool,
    /// Vertical line spacing multiplier applied to `metrics.cell_height` (default 1.0).
    pub line_height: f32,
    /// Unscaled cell height; `metrics.cell_height` is `raw_cell_height * line_height`.
    raw_cell_height: u32,
    /// Unscaled baseline ascent from top of raw cell.
    raw_ascent: i32,
    pub metrics: CellMetrics,
}

impl FontManager {
    /// Discovers and loads an ordered list of font families at a point size (96 DPI baseline).
    ///
    /// # Errors
    /// Returns an error for an invalid size or when `fcft` cannot resolve any matching font.
    pub fn load_with_families(families: &[String], font_size: f32) -> io::Result<Self> {
        Self::load_with_families_and_subpixel(families, font_size, true)
    }

    /// Discovers and loads an ordered list of font families with explicit subpixel setting.
    ///
    /// # Errors
    /// Returns an error for an invalid size or when `fcft` cannot resolve any matching font.
    pub fn load_with_families_and_subpixel(
        families: &[String],
        font_size: f32,
        subpixel: bool,
    ) -> io::Result<Self> {
        if !font_size.is_finite() || font_size < MIN_FONT_SIZE || font_size > MAX_FONT_SIZE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("font size must be between {MIN_FONT_SIZE} and {MAX_FONT_SIZE}"),
            ));
        }
        let valid_families: Vec<String> = if families.is_empty() {
            vec!["monospace".to_string()]
        } else {
            families.to_vec()
        };

        let pixel_size = points_to_pixels(font_size);
        let regular = FcftFont::load(&valid_families, pixel_size, false, false)?;
        let metrics = compute_metrics(&regular);

        Ok(Self {
            regular,
            styled: RefCell::new([None, None, None]),
            families: valid_families,
            font_size,
            subpixel,
            bgr: false,
            line_height: 1.0,
            raw_cell_height: metrics.cell_height,
            raw_ascent: metrics.ascent,
            metrics,
        })
    }

    /// Discovers and loads a single font family at `font_size` points.
    ///
    /// # Errors
    /// Returns an error for an invalid size or when `fcft` fails to load the font.
    pub fn load_with_family(family: &str, font_size: f32) -> io::Result<Self> {
        Self::load_with_families(&[family.to_string()], font_size)
    }

    /// Discovers and loads the default system monospace font at `font_size` points.
    ///
    /// # Errors
    /// Returns an error for an invalid size or when `fcft` fails to load the font.
    pub fn load(font_size: f32) -> io::Result<Self> {
        Self::load_with_family("monospace", font_size)
    }

    #[must_use]
    pub fn family(&self) -> &str {
        self.families
            .first()
            .map(String::as_str)
            .unwrap_or("monospace")
    }

    #[must_use]
    pub fn families(&self) -> &[String] {
        &self.families
    }

    #[must_use]
    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    /// Current `fcft` subpixel antialiasing mode derived from `subpixel` and `bgr`.
    #[must_use]
    pub const fn subpixel_mode(&self) -> FcftSubpixel {
        FcftSubpixel::from_flags(self.subpixel, self.bgr)
    }

    /// Updates font size dynamically (supporting up to 4x HiDPI scaling) and recomputes metrics.
    pub fn set_font_size(&mut self, new_size: f32) -> bool {
        if !new_size.is_finite()
            || new_size < MIN_FONT_SIZE
            || new_size > MAX_RASTER_FONT_SIZE
            || (self.font_size - new_size).abs() < f32::EPSILON
        {
            return false;
        }
        let pixel_size = points_to_pixels(new_size);
        let Ok(regular) = FcftFont::load(&self.families, pixel_size, false, false) else {
            return false;
        };
        let metrics = compute_metrics(&regular);
        self.regular = regular;
        *self.styled.borrow_mut() = [None, None, None];
        self.font_size = new_size;
        self.raw_cell_height = metrics.cell_height;
        self.raw_ascent = metrics.ascent;
        self.metrics = metrics;
        self.apply_line_height();
        true
    }

    /// Updates the line height multiplier and recalculates `metrics.cell_height` and baseline.
    pub fn set_line_height(&mut self, line_height: f32) {
        self.line_height = line_height.clamp(0.5, 3.0);
        self.apply_line_height();
    }

    /// Applies `self.line_height` to `self.raw_cell_height` and centers the baseline vertically.
    fn apply_line_height(&mut self) {
        let scaled = ((self.raw_cell_height as f32) * self.line_height)
            .round()
            .max(1.0) as u32;
        self.metrics.cell_height = scaled;
        let extra = scaled as i32 - self.raw_cell_height as i32;
        self.metrics.ascent = (self.raw_ascent + extra / 2).max(0);
    }

    /// Returns the regular `fcft` font handle.
    #[must_use]
    pub fn regular_font(&self) -> &FcftFont {
        &self.regular
    }

    /// Invokes `f` with the `fcft` font chain matching `flags` (Regular, Bold, Italic, BoldItalic),
    /// lazily instantiating styled variants on first use and falling back to Regular if unavailable.
    pub fn with_style_font<R>(&self, flags: CellFlags, f: impl FnOnce(&FcftFont) -> R) -> R {
        let style = style_index(flags);
        if style == 0 {
            return f(&self.regular);
        }
        let slot = style - 1;
        {
            let mut styled = self.styled.borrow_mut();
            if styled[slot].is_none() {
                let bold = (style & 1) != 0;
                let italic = (style & 2) != 0;
                let pixel_size = points_to_pixels(self.font_size);
                styled[slot] = FcftFont::load(&self.families, pixel_size, bold, italic).ok();
            }
        }
        let styled = self.styled.borrow();
        let font = styled[slot].as_ref().unwrap_or(&self.regular);
        f(font)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_metrics_and_rasterization() {
        let mgr = FontManager::load(14.0).expect("load default monospace");
        assert!(mgr.metrics.cell_width > 0);
        assert!(mgr.metrics.cell_height > 0);
        assert!(mgr.metrics.ascent > 0);

        let ok = mgr.with_style_font(CellFlags::empty(), |font| {
            font.rasterize_char('A', mgr.subpixel_mode())
                .is_some_and(|g| g.width() > 0 && g.height() > 0)
        });
        assert!(ok);
    }

    #[test]
    fn rejects_invalid_font_sizes() {
        for size in [0.0, -1.0, 5.9, 72.1, f32::NAN, f32::INFINITY] {
            assert!(FontManager::load(size).is_err());
        }
    }

    #[test]
    fn set_font_size_and_line_height_update_metrics() {
        let mut mgr = FontManager::load(12.0).expect("load 12pt");
        let base_h = mgr.metrics.cell_height;
        assert!(mgr.set_font_size(24.0));
        assert_eq!(mgr.font_size(), 24.0);
        assert!(mgr.metrics.cell_height > base_h);

        let raw_h = mgr.metrics.cell_height;
        mgr.set_line_height(1.5);
        assert_eq!(
            mgr.metrics.cell_height,
            ((raw_h as f32) * 1.5).round() as u32
        );
    }

    #[test]
    fn styled_variants_and_points_to_pixels() {
        assert!((points_to_pixels(9.0) - 12.0).abs() < 1e-4);
        assert!((points_to_pixels(72.0) - 96.0).abs() < 1e-4);

        let mgr = FontManager::load(14.0).expect("load 14pt");
        for flags in [
            CellFlags::BOLD,
            CellFlags::ITALIC,
            CellFlags::BOLD | CellFlags::ITALIC,
        ] {
            let has_glyph = mgr.with_style_font(flags, |font| {
                font.rasterize_char('W', mgr.subpixel_mode()).is_some()
            });
            assert!(has_glyph);
        }
    }
}
