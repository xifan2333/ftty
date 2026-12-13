//! Thin, audited FFI wrapper around the system `fcft` C library (`>= 3.0.0`).
//!
//! `fcft` owns Fontconfig discovery, user fallback chains, FreeType 2 rasterization,
//! HarfBuzz grapheme/text-run shaping, LCD subpixel rendering, color emoji bitmaps,
//! and internal glyph caching.

#![allow(unsafe_code)]
// Removed when `FontManager` switches over to `fcft_ffi` in the cutover commit.
#![allow(dead_code)]

use std::ffi::{CString, c_char, c_int, c_void};
use std::io;
use std::marker::PhantomData;
use std::sync::Once;

/// Pixel subpixel antialiasing mode passed to `fcft` rasterization functions.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FcftSubpixel {
    #[default]
    Default = 0,
    None = 1,
    HorizontalRgb = 2,
    HorizontalBgr = 3,
}

impl FcftSubpixel {
    /// Maps the terminal's subpixel and BGR flags into the corresponding `fcft` mode.
    #[must_use]
    pub const fn from_flags(subpixel: bool, bgr: bool) -> Self {
        if !subpixel {
            Self::None
        } else if bgr {
            Self::HorizontalBgr
        } else {
            Self::HorizontalRgb
        }
    }
}

/// Optional shaping and rendering capabilities compiled into the loaded `fcft` library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FcftCapabilities {
    pub grapheme_shaping: bool,
    pub text_run_shaping: bool,
    pub svg: bool,
}

const FCFT_LOG_COLORIZE_NEVER: c_int = 0;
const FCFT_LOG_CLASS_NONE: c_int = 0;
const FCFT_CAPABILITY_GRAPHEME_SHAPING: c_int = 0x1;
const FCFT_CAPABILITY_TEXT_RUN_SHAPING: c_int = 0x2;
const FCFT_CAPABILITY_SVG: c_int = 0x4;

#[repr(C)]
struct FcftAdvance {
    x: c_int,
    y: c_int,
}

#[repr(C)]
struct FcftLineMetrics {
    position: c_int,
    thickness: c_int,
}

#[repr(C)]
struct FcftFontRaw {
    name: *const c_char,
    height: c_int,
    descent: c_int,
    ascent: c_int,
    max_advance: FcftAdvance,
    underline: FcftLineMetrics,
    strikeout: FcftLineMetrics,
    antialias: bool,
    subpixel: c_int,
}

#[repr(C)]
struct FcftGlyphRaw {
    cp: u32,
    cols: c_int,
    font_name: *const c_char,
    pix: *mut c_void,
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    advance: FcftAdvance,
    is_color_glyph: bool,
}

#[repr(C)]
struct FcftGraphemeRaw {
    cols: c_int,
    count: usize,
    glyphs: *const *const FcftGlyphRaw,
}

#[repr(C)]
struct FcftTextRunRaw {
    glyphs: *const *const FcftGlyphRaw,
    cluster: *mut c_int,
    count: usize,
}

unsafe extern "C" {
    fn fcft_init(colorize: c_int, do_syslog: bool, log_level: c_int) -> bool;
    fn fcft_capabilities() -> c_int;
    fn fcft_from_name(
        count: usize,
        names: *const *const c_char,
        attributes: *const c_char,
    ) -> *mut FcftFontRaw;
    fn fcft_destroy(font: *mut FcftFontRaw);
    fn fcft_rasterize_char_utf32(
        font: *mut FcftFontRaw,
        cp: u32,
        subpixel: c_int,
    ) -> *const FcftGlyphRaw;
    fn fcft_rasterize_grapheme_utf32(
        font: *mut FcftFontRaw,
        len: usize,
        cluster: *const u32,
        subpixel: c_int,
    ) -> *const FcftGraphemeRaw;
    fn fcft_rasterize_text_run_utf32(
        font: *mut FcftFontRaw,
        len: usize,
        text: *const u32,
        subpixel: c_int,
    ) -> *mut FcftTextRunRaw;
    fn fcft_text_run_destroy(run: *mut FcftTextRunRaw);
}

static FCFT_INIT: Once = Once::new();

/// Ensures UTF-8 `LC_CTYPE` locale and `fcft_init` have been called once per process.
pub fn ensure_initialized() {
    FCFT_INIT.call_once(|| {
        // SAFETY: `setlocale` with `""` initializes `LC_CTYPE` from process environment
        // so `fcft`'s internal `wcwidth` calls handle UTF-8 properly; `fcft_init` is
        // documented as safe to call once before creating any fonts.
        unsafe {
            libc::setlocale(libc::LC_CTYPE, c"".as_ptr());
            let _ = fcft_init(FCFT_LOG_COLORIZE_NEVER, false, FCFT_LOG_CLASS_NONE);
        }
    });
}

/// Queries optional shaping and SVG capabilities compiled into `fcft`.
#[must_use]
pub fn capabilities() -> FcftCapabilities {
    ensure_initialized();
    // SAFETY: `fcft_capabilities` takes no pointers and returns a bitmask of compile-time flags.
    let mask = unsafe { fcft_capabilities() };
    FcftCapabilities {
        grapheme_shaping: (mask & FCFT_CAPABILITY_GRAPHEME_SHAPING) != 0,
        text_run_shaping: (mask & FCFT_CAPABILITY_TEXT_RUN_SHAPING) != 0,
        svg: (mask & FCFT_CAPABILITY_SVG) != 0,
    }
}

/// Formats one font family entry into a Fontconfig pattern string with explicit pixel size.
fn format_family_spec(family: &str, pixel_size: f32) -> String {
    let trimmed = family.trim();
    let base = if trimmed.is_empty() {
        "monospace"
    } else {
        trimmed
    };
    if base.contains(":pixelsize=") || base.contains(":size=") {
        base.to_string()
    } else {
        format!("{base}:pixelsize={pixel_size:.2}")
    }
}

/// Formats the optional Fontconfig attribute string for bold/italic style variants.
fn style_attributes(bold: bool, italic: bool) -> Option<&'static str> {
    match (bold, italic) {
        (false, false) => None,
        (true, false) => Some("weight=bold"),
        (false, true) => Some("slant=italic"),
        (true, true) => Some("weight=bold:slant=italic"),
    }
}

/// Owned handle to a loaded `fcft` font chain (primary family + fallback chain).
pub struct FcftFont {
    raw: *mut FcftFontRaw,
}

impl FcftFont {
    /// Loads a font chain via `fcft_from_name` for the given families, pixel size, and style.
    ///
    /// # Errors
    /// Returns an `io::Error` if the family list contains interior NUL bytes or `fcft` fails
    /// to resolve any matching font.
    pub fn load(
        families: &[String],
        pixel_size: f32,
        bold: bool,
        italic: bool,
    ) -> io::Result<Self> {
        ensure_initialized();

        let specs: Vec<String> = if families.is_empty() {
            vec![format_family_spec("monospace", pixel_size)]
        } else {
            families
                .iter()
                .map(|f| format_family_spec(f, pixel_size))
                .collect()
        };

        let c_names: Vec<CString> = specs
            .iter()
            .map(|s| {
                CString::new(s.as_str()).map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "font family contains interior NUL byte",
                    )
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        let ptrs: Vec<*const c_char> = c_names.iter().map(|s| s.as_ptr()).collect();

        let c_attrs = style_attributes(bold, italic)
            .map(CString::new)
            .transpose()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid font attributes"))?;
        let attrs_ptr = c_attrs.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());

        // SAFETY: `ptrs` holds `ptrs.len()` valid NUL-terminated C strings for the duration of
        // `fcft_from_name`, and `attrs_ptr` is either null or a valid NUL-terminated C string.
        let raw = unsafe { fcft_from_name(ptrs.len(), ptrs.as_ptr(), attrs_ptr) };
        if raw.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("fcft failed to load font chain: {}", specs.join(", ")),
            ));
        }

        Ok(Self { raw })
    }

    #[inline]
    fn raw_ref(&self) -> &FcftFontRaw {
        // SAFETY: `self.raw` is non-null and kept alive for the lifetime of `self`.
        unsafe { &*self.raw }
    }

    /// Line height reported by `fcft` (in physical pixels).
    #[must_use]
    pub fn height(&self) -> i32 {
        self.raw_ref().height
    }

    /// Distance from top of cell to baseline (in physical pixels).
    #[must_use]
    pub fn ascent(&self) -> i32 {
        self.raw_ref().ascent
    }

    /// Distance from baseline to bottom of cell (in physical pixels).
    #[must_use]
    pub fn descent(&self) -> i32 {
        self.raw_ref().descent
    }

    /// Horizontal advance of the widest primary glyph (in physical pixels).
    #[must_use]
    pub fn max_advance_x(&self) -> i32 {
        self.raw_ref().max_advance.x
    }

    /// Underline `(position, thickness)` reported by `fcft`.
    #[must_use]
    pub fn underline(&self) -> (i32, i32) {
        let u = &self.raw_ref().underline;
        (u.position, u.thickness)
    }

    /// Strikeout `(position, thickness)` reported by `fcft`.
    #[must_use]
    pub fn strikeout(&self) -> (i32, i32) {
        let s = &self.raw_ref().strikeout;
        (s.position, s.thickness)
    }

    /// Rasterizes a single Unicode scalar value using `fcft`'s internal glyph cache.
    #[must_use]
    pub fn rasterize_char(&self, c: char, subpixel: FcftSubpixel) -> Option<FcftGlyphRef<'_>> {
        // SAFETY: `self.raw` is a valid `fcft_font`; the returned glyph pointer is owned by
        // `self.raw`'s internal cache and stays valid while `self` is borrowed.
        let ptr = unsafe { fcft_rasterize_char_utf32(self.raw, c as u32, subpixel as c_int) };
        if ptr.is_null() {
            return None;
        }
        Some(FcftGlyphRef {
            raw: ptr,
            _owner: PhantomData,
        })
    }

    /// Rasterizes a Unicode grapheme cluster (e.g. ZWJ emoji, combining marks) when supported.
    #[must_use]
    pub fn rasterize_grapheme(
        &self,
        cluster: &[u32],
        subpixel: FcftSubpixel,
    ) -> Option<FcftGraphemeRef<'_>> {
        if cluster.is_empty() || !capabilities().grapheme_shaping {
            return None;
        }
        // SAFETY: `self.raw` is valid and `cluster` points to `cluster.len()` valid `u32` values.
        // Returned grapheme pointer lives inside `self.raw`'s cache for borrow lifetime `'_`.
        let ptr = unsafe {
            fcft_rasterize_grapheme_utf32(
                self.raw,
                cluster.len(),
                cluster.as_ptr(),
                subpixel as c_int,
            )
        };
        if ptr.is_null() {
            return None;
        }
        Some(FcftGraphemeRef {
            raw: ptr,
            _owner: PhantomData,
        })
    }

    /// Shapes and rasterizes a contiguous text run (e.g. programming ligatures) when supported.
    #[must_use]
    pub fn rasterize_text_run(
        &self,
        text: &[u32],
        subpixel: FcftSubpixel,
    ) -> Option<FcftTextRun<'_>> {
        if text.is_empty() || !capabilities().text_run_shaping {
            return None;
        }
        // SAFETY: `self.raw` is valid and `text` points to `text.len()` valid `u32` code points.
        // Returned `fcft_text_run` is heap-allocated by `fcft` and freed in `FcftTextRun::drop`.
        let ptr = unsafe {
            fcft_rasterize_text_run_utf32(self.raw, text.len(), text.as_ptr(), subpixel as c_int)
        };
        if ptr.is_null() {
            return None;
        }
        Some(FcftTextRun {
            raw: ptr,
            _owner: PhantomData,
        })
    }
}

impl Drop for FcftFont {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: `self.raw` was allocated by `fcft_from_name` and is destroyed once here.
            unsafe { fcft_destroy(self.raw) };
            self.raw = std::ptr::null_mut();
        }
    }
}

/// Borrowed view of one rasterized glyph cached inside `FcftFont` or `FcftTextRun`.
#[derive(Clone, Copy)]
pub struct FcftGlyphRef<'a> {
    raw: *const FcftGlyphRaw,
    _owner: PhantomData<&'a FcftFont>,
}

impl<'a> FcftGlyphRef<'a> {
    #[inline]
    fn raw_ref(&self) -> &'a FcftGlyphRaw {
        // SAFETY: `self.raw` is non-null and borrowed from a live `FcftFont` or `FcftTextRun`.
        unsafe { &*self.raw }
    }

    #[must_use]
    pub fn x(&self) -> i32 {
        self.raw_ref().x
    }

    #[must_use]
    pub fn y(&self) -> i32 {
        self.raw_ref().y
    }

    #[must_use]
    pub fn width(&self) -> i32 {
        self.raw_ref().width
    }

    #[must_use]
    pub fn height(&self) -> i32 {
        self.raw_ref().height
    }

    #[must_use]
    pub fn advance_x(&self) -> i32 {
        self.raw_ref().advance.x
    }

    #[must_use]
    pub fn cols(&self) -> i32 {
        self.raw_ref().cols
    }

    /// `true` for color emoji/bitmap glyphs that must be composited directly instead of as a mask.
    #[must_use]
    pub fn is_color_glyph(&self) -> bool {
        self.raw_ref().is_color_glyph
    }

    /// Raw `pixman_image_t*` owned by `fcft`'s cache, valid for the lifetime `'a`.
    #[must_use]
    pub fn pixman_image_ptr(&self) -> *mut c_void {
        self.raw_ref().pix
    }
}

/// Borrowed view of a shaped grapheme cluster cached inside `FcftFont`.
pub struct FcftGraphemeRef<'a> {
    raw: *const FcftGraphemeRaw,
    _owner: PhantomData<&'a FcftFont>,
}

impl<'a> FcftGraphemeRef<'a> {
    #[inline]
    fn raw_ref(&self) -> &'a FcftGraphemeRaw {
        // SAFETY: `self.raw` is non-null and lives in `FcftFont`'s internal cache for `'a`.
        unsafe { &*self.raw }
    }

    #[must_use]
    pub fn cols(&self) -> i32 {
        self.raw_ref().cols
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.raw_ref().count
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the `index`-th glyph inside the shaped grapheme cluster.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<FcftGlyphRef<'a>> {
        let raw = self.raw_ref();
        if index >= raw.count || raw.glyphs.is_null() {
            return None;
        }
        // SAFETY: `index < raw.count` and `raw.glyphs` points to `raw.count` glyph pointers.
        let glyph_ptr = unsafe { *raw.glyphs.add(index) };
        if glyph_ptr.is_null() {
            return None;
        }
        Some(FcftGlyphRef {
            raw: glyph_ptr,
            _owner: PhantomData,
        })
    }
}

/// Owned shaped text run returned by `fcft_rasterize_text_run_utf32`.
pub struct FcftTextRun<'a> {
    raw: *mut FcftTextRunRaw,
    _owner: PhantomData<&'a FcftFont>,
}

impl<'a> FcftTextRun<'a> {
    #[inline]
    fn raw_ref(&self) -> &FcftTextRunRaw {
        // SAFETY: `self.raw` is non-null until `Drop`.
        unsafe { &*self.raw }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.raw_ref().count
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the `(glyph, cluster_index)` pair at `index`.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<(FcftGlyphRef<'_>, i32)> {
        let raw = self.raw_ref();
        if index >= raw.count || raw.glyphs.is_null() || raw.cluster.is_null() {
            return None;
        }
        // SAFETY: `index < raw.count`, so both `glyphs.add(index)` and `cluster.add(index)` are in bounds.
        let (glyph_ptr, cluster) = unsafe { (*raw.glyphs.add(index), *raw.cluster.add(index)) };
        if glyph_ptr.is_null() {
            return None;
        }
        Some((
            FcftGlyphRef {
                raw: glyph_ptr,
                _owner: PhantomData,
            },
            cluster,
        ))
    }
}

impl Drop for FcftTextRun<'_> {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: `self.raw` was allocated by `fcft_rasterize_text_run_utf32` and is freed once.
            unsafe { fcft_text_run_destroy(self.raw) };
            self.raw = std::ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fcft_loads_monospace_and_rasterizes_ascii_glyph() {
        let families = vec!["monospace".to_string()];
        let font = FcftFont::load(&families, 16.0, false, false).expect("load monospace via fcft");
        assert!(font.height() > 0);
        assert!(font.ascent() > 0);

        let glyph = font
            .rasterize_char('A', FcftSubpixel::None)
            .expect("rasterize 'A'");
        assert!(glyph.width() > 0);
        assert!(glyph.height() > 0);
        assert!(glyph.advance_x() > 0);
        assert!(!glyph.pixman_image_ptr().is_null());
        assert!(!glyph.is_color_glyph());
    }

    #[test]
    fn fcft_loads_bold_and_italic_variants() {
        let families = vec!["monospace".to_string()];
        let bold = FcftFont::load(&families, 14.0, true, false).expect("load bold");
        let italic = FcftFont::load(&families, 14.0, false, true).expect("load italic");
        let bold_italic = FcftFont::load(&families, 14.0, true, true).expect("load bold italic");
        assert!(bold.height() > 0);
        assert!(italic.height() > 0);
        assert!(bold_italic.height() > 0);
    }

    #[test]
    fn fcft_rasterizes_grapheme_and_text_run_when_supported() {
        let caps = capabilities();
        let families = vec!["monospace".to_string()];
        let font = FcftFont::load(&families, 16.0, false, false).expect("load monospace");

        if caps.grapheme_shaping {
            let cluster = ['e' as u32, '\u{0301}' as u32];
            let grapheme = font
                .rasterize_grapheme(&cluster, FcftSubpixel::None)
                .expect("rasterize grapheme");
            assert!(!grapheme.is_empty());
            assert!(grapheme.get(0).is_some());
        }

        if caps.text_run_shaping {
            let run_chars: Vec<u32> = "->".chars().map(|c| c as u32).collect();
            let run = font
                .rasterize_text_run(&run_chars, FcftSubpixel::HorizontalRgb)
                .expect("rasterize text run");
            assert!(!run.is_empty());
            assert!(run.get(0).is_some());
        }
    }

    #[test]
    fn fcft_subpixel_flag_mapping() {
        assert_eq!(FcftSubpixel::from_flags(false, false), FcftSubpixel::None);
        assert_eq!(FcftSubpixel::from_flags(false, true), FcftSubpixel::None);
        assert_eq!(
            FcftSubpixel::from_flags(true, false),
            FcftSubpixel::HorizontalRgb
        );
        assert_eq!(
            FcftSubpixel::from_flags(true, true),
            FcftSubpixel::HorizontalBgr
        );
    }
}
