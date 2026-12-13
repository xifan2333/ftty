//! Font loading, multi-family fallback chaining, and dynamic text metrics calculation.

use std::cell::RefCell;
use std::io;

use fontconfig::Fontconfig;

use crate::grid::CellFlags;

pub mod atlas;
pub mod cache;
mod face;
mod fallback;
pub mod fcft_ffi;

use fallback::FallbackCache;

pub use atlas::GlyphAtlas;
pub use cache::{save_cache, try_load_cache};

pub use face::{Font, RasterizedGlyph};
pub use fallback::{fontconfig, load_font_file, match_family};

/// Cell size and baseline alignment metrics for the active font and font size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellMetrics {
    pub cell_width: u32,
    pub cell_height: u32,
    pub ascent: i32,
}

/// Stable identity of a rasterized glyph: which face supplied it and in which style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FaceKey {
    /// `0` is the styled primary face; `1..=num_fallbacks` is a user fallback; subsequent values select dynamic fallbacks.
    pub face: u16,
    pub glyph: u16,
    pub style: u8,
}

/// An immutable chain of font faces for a single style (Regular, Bold, Italic, or BoldItalic).
#[derive(Clone)]
pub struct StyleChain {
    pub primary: Font,
    pub fallbacks: Vec<Font>,
}

/// Minimum font size in points/pixels supported by the terminal.
pub const MIN_FONT_SIZE: f32 = 6.0;
/// Maximum user-facing font size in points/pixels supported by the terminal.
pub const MAX_FONT_SIZE: f32 = 72.0;
/// Maximum physical raster font size accounting for display scale factors (up to 4x HiDPI).
pub const MAX_RASTER_FONT_SIZE: f32 = MAX_FONT_SIZE * 4.0;

pub(crate) fn style_index(flags: CellFlags) -> usize {
    usize::from(flags.contains(CellFlags::BOLD))
        | (usize::from(flags.contains(CellFlags::ITALIC)) << 1)
}

/// Loads configured font chain and on-demand fallback faces with cell metrics calculation.
pub struct FontManager {
    pub regular: StyleChain,
    regular_slots: Vec<Option<Font>>,
    chains: RefCell<[Option<StyleChain>; 4]>,
    fallbacks: RefCell<FallbackCache>,
    families: Vec<String>,
    pub font_size: f32,
    pub subpixel: bool,
    pub bgr: bool,
    /// Vertical line spacing multiplier applied to `metrics.cell_height` (default 1.0).
    pub line_height: f32,
    /// Unscaled cell height; `metrics.cell_height` is `raw_cell_height * line_height`.
    raw_cell_height: u32,
    pub metrics: CellMetrics,
}

impl FontManager {
    fn ensure_chain(&self, style: u8) {
        let idx = (style as usize).min(3);
        if self.chains.borrow()[idx].is_some() {
            return;
        }
        let fc = fontconfig();
        let chain = match style {
            1 => self.load_styled_chain(fc, true, false, &self.regular.primary),
            2 => self.load_styled_chain(fc, false, true, &self.regular.primary),
            3 => {
                self.ensure_chain(1);
                let binding = self.chains.borrow();
                let bold_primary = binding[1]
                    .as_ref()
                    .map(|c| &c.primary)
                    .unwrap_or(&self.regular.primary);
                self.load_styled_chain(fc, true, true, bold_primary)
            }
            _ => return,
        };
        self.chains.borrow_mut()[idx] = Some(chain);
    }

    fn load_styled_chain(
        &self,
        fc: Option<&Fontconfig>,
        bold: bool,
        italic: bool,
        fallback_primary: &Font,
    ) -> StyleChain {
        let primary_name = &self.families[0];
        let fallback_names = &self.families[1..];

        let primary = fc
            .and_then(|fc| match_family(fc, primary_name, bold, italic))
            .and_then(|(path, index)| load_font_file(&path, index).ok())
            .unwrap_or_else(|| fallback_primary.clone());

        let fallbacks = fallback_names
            .iter()
            .enumerate()
            .filter_map(|(i, name)| {
                fc.and_then(|fc| match_family(fc, name, bold, italic))
                    .and_then(|(path, index)| load_font_file(&path, index).ok())
                    .or_else(|| self.regular_slots.get(i).and_then(|opt| opt.clone()))
            })
            .collect();

        StyleChain { primary, fallbacks }
    }

    /// Discovers and loads an ordered list of font families at a size in pixels per em.
    ///
    /// # Errors
    /// Returns an error for an invalid size, missing font, or unreadable font data.
    pub fn load_with_families(families: &[String], font_size: f32) -> io::Result<Self> {
        Self::load_with_families_and_subpixel(families, font_size, true)
    }

    /// Discovers and loads an ordered list of font families with explicit subpixel setting.
    ///
    /// # Errors
    /// Returns an error for an invalid size, missing font, or unreadable font data.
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

        if let Some(cached) = try_load_cache(&valid_families, font_size, subpixel)
            && let Ok(primary_regular) = load_font_file(&cached.primary.path, cached.primary.index)
        {
            let regular_slots: Vec<Option<Font>> = cached
                .fallbacks
                .iter()
                .map(|opt| {
                    opt.as_ref()
                        .and_then(|f| load_font_file(&f.path, f.index).ok())
                })
                .collect();
            let regular_fallbacks: Vec<Font> = regular_slots.iter().flatten().cloned().collect();
            let regular = StyleChain {
                primary: primary_regular,
                fallbacks: regular_fallbacks,
            };
            return Ok(Self {
                regular: regular.clone(),
                regular_slots,
                chains: RefCell::new([Some(regular), None, None, None]),
                fallbacks: RefCell::new(FallbackCache::default()),
                families: valid_families,
                font_size,
                subpixel,
                bgr: false,
                line_height: 1.0,
                raw_cell_height: cached.metrics.cell_height,
                metrics: cached.metrics,
            });
        }

        let fc = fontconfig()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "fontconfig not available"))?;

        let primary_name = &valid_families[0];
        let fallback_names = &valid_families[1..];

        // 1. Load the primary Regular font (determines CellMetrics)
        let (primary_path, primary_index) = match_family(fc, primary_name, false, false)
            .or_else(|| match_family(fc, "monospace", false, false))
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no monospace font found"))?;
        let primary_regular = load_font_file(&primary_path, primary_index)?;

        // 2. Compute metrics from the primary Regular font tables
        let metrics = primary_regular.compute_cell_metrics(font_size);

        // 3. User fallback regular slots maintain 1:1 index alignment with fallback_names.
        let mut fallback_entries = Vec::with_capacity(fallback_names.len());
        let regular_slots: Vec<Option<Font>> = fallback_names
            .iter()
            .map(|name| {
                let matched = match_family(fc, name, false, false);
                fallback_entries.push(matched.clone());
                matched.and_then(|(path, index)| load_font_file(&path, index).ok())
            })
            .collect();

        let regular_fallbacks: Vec<Font> = regular_slots.iter().flatten().cloned().collect();

        save_cache(
            &valid_families,
            font_size,
            subpixel,
            &primary_path,
            primary_index,
            metrics,
            &fallback_entries,
        );

        let regular = StyleChain {
            primary: primary_regular,
            fallbacks: regular_fallbacks,
        };

        Ok(Self {
            regular: regular.clone(),
            regular_slots,
            chains: RefCell::new([Some(regular), None, None, None]),
            fallbacks: RefCell::new(FallbackCache::default()),
            families: valid_families,
            font_size,
            subpixel,
            bgr: false,
            line_height: 1.0,
            raw_cell_height: metrics.cell_height,
            metrics,
        })
    }

    /// Discovers and loads a font face by family name and size in pixels per em.
    ///
    /// # Errors
    /// Returns an error for an invalid size, missing font, or unreadable font data.
    pub fn load_with_family(family: &str, font_size: f32) -> io::Result<Self> {
        Self::load_with_families(&[family.to_string()], font_size)
    }

    /// Discovers and loads a system monospace face at a size in pixels per em.
    ///
    /// # Errors
    /// Returns an error for an invalid size, missing font, or unreadable font data.
    pub fn load(font_size: f32) -> io::Result<Self> {
        Self::load_with_families(&["monospace".to_string()], font_size)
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

    /// Dynamically scales the font size and recalculates cell metrics in-memory.
    ///
    /// Because `fontdue::Font` maintains vector outlines and supports arbitrary
    /// scale factors during rasterization, this avoids re-reading font files from
    /// disk or re-querying Fontconfig on runtime zoom. Returns `true` if the size changed.
    pub fn set_font_size(&mut self, new_size: f32) -> bool {
        if !new_size.is_finite() || new_size < MIN_FONT_SIZE || new_size > MAX_RASTER_FONT_SIZE {
            return false;
        }
        if (self.font_size - new_size).abs() < f32::EPSILON {
            return false;
        }
        self.font_size = new_size;
        self.metrics = self.regular.primary.compute_cell_metrics(new_size);
        self.raw_cell_height = self.metrics.cell_height;
        self.apply_line_height();
        true
    }

    /// Sets the vertical line spacing multiplier and re-applies it to the cell height.
    pub fn set_line_height(&mut self, line_height: f32) {
        self.line_height = line_height.clamp(0.5, 3.0);
        self.apply_line_height();
    }

    /// Multiplies the unscaled cell height by the configured line spacing.
    fn apply_line_height(&mut self) {
        self.metrics.cell_height = ((self.raw_cell_height as f32) * self.line_height)
            .round()
            .max(1.0) as u32;
    }

    /// Falls back to the regular face if a styled face cannot be loaded.
    #[must_use]
    pub fn font_for_style(&self, flags: CellFlags) -> Font {
        let style = (style_index(flags) as u8).min(3);
        self.ensure_chain(style);
        self.chains.borrow()[style as usize]
            .as_ref()
            .map(|c| c.primary.clone())
            .unwrap_or_else(|| self.regular.primary.clone())
    }

    pub fn regular(&self) -> Font {
        self.regular.primary.clone()
    }

    /// Resolves a character to the face that can actually render it.
    ///
    /// Glyph index `0` is `.notdef`, so a zero index means "no face has this glyph".
    pub fn face_key(&self, c: char, flags: CellFlags) -> FaceKey {
        let style = (style_index(flags) as u8).min(3);
        self.ensure_chain(style);
        let binding = self.chains.borrow();
        let chain = binding[style as usize].as_ref().unwrap_or(&self.regular);

        // Tier 1: Primary font for this style
        let glyph = chain.primary.lookup_glyph_index(c);
        if glyph != 0 {
            return FaceKey {
                face: 0,
                glyph,
                style,
            };
        }

        // Tier 2: User-configured fallback fonts for this style
        for (idx, fallback) in chain.fallbacks.iter().enumerate() {
            let glyph = fallback.lookup_glyph_index(c);
            if glyph != 0 {
                return FaceKey {
                    face: (idx + 1) as u16,
                    glyph,
                    style,
                };
            }
        }

        let num_configured = (1 + chain.fallbacks.len()) as u16;
        drop(binding);

        // Tier 3: Dynamic system fallback discovery
        let mut fallbacks = self.fallbacks.borrow_mut();
        let preferred = self.family();

        match fallbacks.resolve(c, style, preferred) {
            Some((face_idx, glyph)) => FaceKey {
                face: num_configured + face_idx,
                glyph,
                style,
            },
            None => FaceKey {
                face: 0,
                glyph: 0,
                style,
            },
        }
    }

    /// Shapes a multi-codepoint cluster against the font chain.
    ///
    /// Returns `Some(FaceKey)` if a font composes the cluster into a single ligature glyph.
    #[must_use]
    pub fn shape_cluster(&self, cluster: &str, flags: CellFlags) -> Option<FaceKey> {
        let style = (style_index(flags) as u8).min(3);
        self.ensure_chain(style);
        let binding = self.chains.borrow();
        let chain = binding[style as usize].as_ref().unwrap_or(&self.regular);

        // Tier 1: Primary font
        if let Some(glyph) = chain.primary.shape_cluster(cluster) {
            return Some(FaceKey {
                face: 0,
                glyph,
                style,
            });
        }

        // Tier 2: User-configured fallback fonts
        for (idx, fallback) in chain.fallbacks.iter().enumerate() {
            if let Some(glyph) = fallback.shape_cluster(cluster) {
                return Some(FaceKey {
                    face: (idx + 1) as u16,
                    glyph,
                    style,
                });
            }
        }

        let num_configured = (1 + chain.fallbacks.len()) as u16;
        drop(binding);

        // Tier 3: Dynamic fallback discovery
        let mut fallbacks = self.fallbacks.borrow_mut();
        let preferred = self.family();
        let (face_idx, glyph) = fallbacks.resolve_cluster(cluster, style, preferred)?;
        Some(FaceKey {
            face: num_configured + face_idx,
            glyph,
            style,
        })
    }

    /// Rasterizes a resolved glyph.
    pub fn rasterize(&self, key: FaceKey) -> RasterizedGlyph {
        if key.glyph == 0 {
            return RasterizedGlyph::empty();
        }
        let style = key.style.min(3);
        self.ensure_chain(style);
        let binding = self.chains.borrow();
        let chain = binding[style as usize].as_ref().unwrap_or(&self.regular);
        let num_configured = (1 + chain.fallbacks.len()) as u16;

        if key.face == 0 {
            return chain.primary.rasterize_indexed(
                key.glyph,
                self.font_size,
                self.subpixel,
                self.bgr,
            );
        }
        if key.face < num_configured {
            let fallback_idx = (key.face - 1) as usize;
            return chain.fallbacks[fallback_idx].rasterize_indexed(
                key.glyph,
                self.font_size,
                self.subpixel,
                self.bgr,
            );
        }

        let fallback_idx = (key.face - num_configured) as usize;
        drop(binding);
        let fallbacks = self.fallbacks.borrow();
        match fallbacks.faces.get(fallback_idx) {
            Some(face) => {
                face.font
                    .rasterize_indexed(key.glyph, self.font_size, self.subpixel, self.bgr)
            }
            None => {
                self.regular
                    .primary
                    .rasterize_indexed(0, self.font_size, self.subpixel, self.bgr)
            }
        }
    }
}

#[cfg(test)]
mod tests {

    use std::fs;
    use std::io;

    use crate::font::FontManager;
    use crate::font::atlas::{GlyphAtlas, Shelf};
    use crate::font::face::points_to_pixels;
    use crate::font::fallback::{
        FallbackCache, MAX_RESOLVED_CACHE, fontconfig, load_font_bytes, load_font_file,
        match_family,
    };
    use crate::grid::CellFlags;

    fn fonts() -> &'static FontManager {
        thread_local! {
            static CACHED: &'static FontManager = Box::leak(Box::new(
                FontManager::load(14.0).expect("system monospace font")
            ));
        }
        CACHED.with(|&f| f)
    }

    #[test]
    fn font_metrics_and_rasterization() {
        let fonts = fonts();
        assert!(fonts.metrics.cell_width > 0);
        assert!(fonts.metrics.cell_height >= fonts.metrics.ascent as u32);
        let glyph_idx = fonts.regular().lookup_glyph_index('M');
        let raster = fonts
            .regular()
            .rasterize_indexed(glyph_idx, fonts.font_size, false, false);
        assert!(raster.width > 0 && raster.height > 0);
        assert!(raster.pixels.iter().any(|&pixel| pixel != 0));
    }

    #[test]
    fn rejects_invalid_font_sizes() {
        for size in [0.0, -1.0, 5.9, 72.1, f32::NAN, f32::INFINITY] {
            assert!(
                matches!(FontManager::load(size), Err(e) if e.kind() == io::ErrorKind::InvalidInput)
            );
        }
    }

    #[test]
    fn honors_collection_index_for_paths_and_bytes() {
        let fc = fontconfig().expect("fontconfig must be initialized");
        let (path, _) = match_family(fc, "monospace", false, false).expect("system monospace");
        let bytes = fs::read(&path).expect("read font bytes");
        assert!(load_font_bytes(&bytes, 0).is_ok());
        assert!(load_font_bytes(&bytes, u32::MAX).is_err());
        assert!(load_font_file(&path, 0).is_ok());
        assert!(load_font_file(&path, u32::MAX).is_err());
    }

    #[test]
    fn fallback_discovery_is_cached_per_character() {
        let mut cache = FallbackCache::default();
        let first = cache.resolve('中', 0, "monospace");
        let loaded = cache.faces.len();
        assert_eq!(cache.resolved.len(), 1);

        // Repeated lookups must reuse both the resolved answer and the parsed face.
        assert_eq!(cache.resolve('中', 0, "monospace"), first);
        assert_eq!(cache.faces.len(), loaded);
        assert_eq!(cache.resolved.len(), 1);

        if let Some((face_idx, glyph)) = first {
            assert_ne!(glyph, 0);
            assert_ne!(
                cache.faces[face_idx as usize].font.lookup_glyph_index('中'),
                0
            );
            let face = &cache.faces[face_idx as usize];
            assert!(load_font_file(&face.path, face.index).is_ok());
        }
    }

    #[test]
    fn unassigned_codepoints_do_not_resolve_to_a_glyph() {
        // U+0378 is unassigned, so no installed face should claim coverage for it.
        let key = fonts().face_key('\u{0378}', CellFlags::empty());
        assert_eq!(key.glyph, 0);
        assert_eq!(key.face, 0);
    }

    #[test]
    fn cjk_glyphs_resolve_through_a_fallback_face() {
        let fonts = fonts();
        assert_eq!(fonts.face_key('A', CellFlags::empty()).face, 0);
        let primary = fonts.font_for_style(CellFlags::empty());
        if primary.lookup_glyph_index('中') != 0 {
            return; // The primary face already covers CJK on this system.
        }
        let key = fonts.face_key('中', CellFlags::empty());
        if key.face == 0 {
            eprintln!("skipping: no CJK fallback font installed");
            return;
        }
        let mut atlas = GlyphAtlas::new(256, 256);
        let glyph = atlas
            .get_or_insert('中', CellFlags::empty(), fonts)
            .expect("atlas must fit a CJK glyph");
        assert!(
            glyph.width > 0 && glyph.height > 0,
            "CJK fallback produced an empty bitmap"
        );
        assert!(atlas.pixels.iter().any(|&pixel| pixel != 0));
    }

    #[test]
    fn font_chain_prioritizes_configured_families() {
        let chain = FontManager::load_with_families(
            &["monospace".to_string(), "sans-serif".to_string()],
            14.0,
        )
        .expect("load font chain");
        assert!(!chain.families().is_empty());
        let key = chain.face_key('A', CellFlags::empty());
        assert_eq!(key.face, 0, "A should resolve from primary font");
    }

    #[test]
    fn styled_fallback_caching() {
        let mut cache = FallbackCache::default();
        let regular = cache.resolve('中', 0, "monospace");
        let bold = cache.resolve('中', 1, "monospace");
        if regular.is_some() {
            assert_eq!(cache.resolved.len(), 2);
        }
        if let (Some((r_idx, _)), Some((b_idx, _))) = (regular, bold) {
            assert!(r_idx <= b_idx || r_idx == b_idx);
        }
    }

    #[test]
    fn glyph_cache_ignores_color_attributes_and_caches_spaces() {
        let mut atlas = GlyphAtlas::new(32, 32);
        let glyph = atlas
            .get_or_insert('A', CellFlags::empty(), fonts())
            .unwrap();
        assert!(glyph.width > 0 && glyph.height > 0);
        atlas.dirty = false;
        let cached = atlas.get_or_insert('A', CellFlags::DIM | CellFlags::REVERSE, fonts());
        assert_eq!(cached, Some(glyph));
        assert!(!atlas.dirty);
        let space = atlas
            .get_or_insert(' ', CellFlags::empty(), fonts())
            .unwrap();
        assert_eq!(space.width * space.height, 0);
        assert!(!atlas.dirty);
        assert_eq!(atlas.get(' ', CellFlags::empty(), fonts()), Some(space));
    }

    #[test]
    fn styled_glyphs_have_separate_cache_entries() {
        let mut atlas = GlyphAtlas::new(64, 64);
        for flags in [
            CellFlags::empty(),
            CellFlags::BOLD,
            CellFlags::ITALIC,
            CellFlags::BOLD | CellFlags::ITALIC,
        ] {
            assert!(atlas.get_or_insert('A', flags, fonts()).is_some());
        }
        let styled_ascii_count = atlas.ascii_cache.iter().flatten().count();
        assert_eq!(styled_ascii_count, 4);
        assert_eq!(atlas.cache.len(), 0);
    }

    #[test]
    fn growth_preserves_glyph_coordinates_pixels_and_padding() {
        let mut atlas = GlyphAtlas::new(32, 32);
        let first = atlas
            .get_or_insert('A', CellFlags::empty(), fonts())
            .unwrap();
        assert!(
            atlas
                .get_or_insert('W', CellFlags::empty(), fonts())
                .is_some()
        );
        assert!(
            atlas
                .get_or_insert('M', CellFlags::empty(), fonts())
                .is_some()
        );
        let relooked = atlas.get('A', CellFlags::empty(), fonts()).unwrap();
        assert_eq!(first, relooked);
        let [x, y] = relooked.position;
        assert!(x > 0 && y > 0);
        assert_eq!(atlas.pixels[(y * atlas.width + x - 1) as usize], 0);
    }

    #[test]
    fn shelf_accepts_exact_fits_and_preserves_padding() {
        let mut shelf = Shelf::default();
        let first = shelf.allocate(10, 10, [32, 32]).unwrap();
        assert_eq!(first, [1, 1]);
        assert_eq!(shelf.x, 12);
        assert_eq!(shelf.height, 12);
        let second = shelf.allocate(10, 10, [32, 32]).unwrap();
        assert_eq!(second, [13, 1]);
        assert_eq!(shelf.x, 24);
    }

    #[test]
    fn failed_allocation_does_not_consume_space() {
        let mut shelf = Shelf::default();
        let _ = shelf.allocate(10, 10, [32, 32]).unwrap();
        let state_before = (shelf.x, shelf.y, shelf.height);
        assert!(shelf.allocate(30, 30, [32, 32]).is_none());
        assert_eq!((shelf.x, shelf.y, shelf.height), state_before);
    }

    #[test]
    fn atlas_growth_and_full_eviction() {
        let mut atlas = GlyphAtlas::new(16, 16);
        let mut full = false;
        for c in 'A'..='Z' {
            if atlas
                .get_or_insert(c, CellFlags::empty(), fonts())
                .is_none()
            {
                full = true;
                break;
            }
        }
        if full {
            atlas.clear();
            assert!(
                atlas
                    .get_or_insert('A', CellFlags::empty(), fonts())
                    .is_some()
            );
        }
    }

    #[test]
    fn full_atlas_can_be_reused_between_frames() {
        let mut atlas = GlyphAtlas::new(16, 16);
        let _ = atlas.get_or_insert('A', CellFlags::empty(), fonts());
        atlas.clear();
        assert!(atlas.cache.is_empty());
        assert_eq!(atlas.pixels.iter().sum::<u8>(), 0);
        assert!(atlas.dirty);
        assert!(
            atlas
                .get_or_insert('A', CellFlags::empty(), fonts())
                .is_some()
        );
    }

    #[test]
    fn test_set_font_size_updates_metrics_in_memory_without_reloading() {
        let mut fonts = FontManager::load(14.0).expect("load monospace");
        let initial_width = fonts.metrics.cell_width;
        let initial_height = fonts.metrics.cell_height;

        // Scale up to 28.0 (double size)
        assert!(fonts.set_font_size(28.0));
        assert_eq!(fonts.font_size(), 28.0);
        assert!(fonts.metrics.cell_width > initial_width);
        assert!(fonts.metrics.cell_height > initial_height);

        // Setting same size returns false
        assert!(!fonts.set_font_size(28.0));

        // Invalid sizes rejected
        assert!(!fonts.set_font_size(0.0));
        assert!(!fonts.set_font_size(-5.0));
        assert!(!fonts.set_font_size(f32::NAN));
        assert!(!fonts.set_font_size(f32::INFINITY));
        assert_eq!(fonts.font_size(), 28.0);

        // Scale back down
        assert!(fonts.set_font_size(14.0));
        assert_eq!(fonts.font_size(), 14.0);
        assert_eq!(fonts.metrics.cell_width, initial_width);
        assert_eq!(fonts.metrics.cell_height, initial_height);
    }

    #[test]
    fn test_line_height_scales_cell_height_and_survives_font_resize() {
        let mut fonts = FontManager::load(14.0).expect("load monospace");
        let base_height = fonts.metrics.cell_height;

        // 1.5x line spacing multiplies the cell height, leaving width untouched.
        fonts.set_line_height(1.5);
        let scaled = ((base_height as f32) * 1.5).round() as u32;
        assert_eq!(fonts.metrics.cell_height, scaled);

        // Font zoom keeps applying the multiplier: 28 pt × 1.5 vs a plain 28 pt.
        let mut plain = FontManager::load(14.0).expect("load monospace");
        let _ = plain.set_font_size(28.0);
        let _ = fonts.set_font_size(28.0);
        assert_eq!(
            fonts.metrics.cell_height,
            ((plain.metrics.cell_height as f32) * 1.5).round() as u32
        );

        // Back to 1.0 restores the raw metrics.
        let _ = fonts.set_font_size(14.0);
        fonts.set_line_height(1.0);
        assert_eq!(fonts.metrics.cell_height, base_height);
    }

    #[test]
    fn fallback_cache_has_bounded_capacity() {
        let mut cache = FallbackCache::default();
        for i in 0..MAX_RESOLVED_CACHE {
            let c = char::from_u32(0x1000 + i as u32).unwrap_or('A');
            cache.resolved_order.push_back((c, 0));
            cache.resolved.insert((c, 0), None);
        }
        assert_eq!(cache.resolved.len(), MAX_RESOLVED_CACHE);
        let oldest = char::from_u32(0x1000).unwrap();
        assert!(cache.resolved.contains_key(&(oldest, 0)));

        // Resolving a new character evicts the oldest entry (FIFO)
        let _ = cache.resolve('Z', 1, "monospace");
        assert_eq!(cache.resolved.len(), MAX_RESOLVED_CACHE);
        assert!(!cache.resolved.contains_key(&(oldest, 0)));
        assert!(cache.resolved.contains_key(&('Z', 1)));
    }

    #[test]
    fn test_cross_style_fallback_glyph_reuse() {
        let mut cache = FallbackCache::default();
        let regular = cache.resolve('中', 0, "monospace");
        let bold = cache.resolve('中', 1, "monospace");
        if regular.is_some() {
            assert_eq!(cache.resolved.len(), 2);
            assert!(bold.is_some());
        }
    }

    #[test]
    fn test_ascii_direct_cache_consistency() {
        let fonts = fonts();
        let mut atlas = GlyphAtlas::new(256, 256);
        let test_cases = [
            CellFlags::empty(),
            CellFlags::BOLD,
            CellFlags::ITALIC,
            CellFlags::BOLD | CellFlags::ITALIC,
        ]
        .into_iter()
        .flat_map(|flags| {
            ['A', 'z', '0', '$', ' ']
                .into_iter()
                .map(move |c| (flags, c))
        });
        for (flags, c) in test_cases {
            let inserted = atlas.get_or_insert(c, flags, fonts).expect("fit ascii");
            let retrieved = atlas.get(c, flags, fonts).expect("cached ascii");
            assert_eq!(inserted, retrieved);
        }
        // Atlas clear invalidates ASCII cache
        atlas.clear();
        assert_eq!(atlas.get('A', CellFlags::empty(), fonts), None);
    }

    #[test]
    fn test_styled_chain_and_fallback_prewarm() {
        let fonts = FontManager::load(14.0).expect("load monospace");
        assert!(fonts.metrics.cell_width > 0);
        assert!(fonts.metrics.cell_height > 0);

        for flags in [
            CellFlags::empty(),
            CellFlags::BOLD,
            CellFlags::ITALIC,
            CellFlags::BOLD | CellFlags::ITALIC,
        ] {
            let face = fonts.font_for_style(flags);
            assert!(face.horizontal_line_metrics(14.0).is_some());
            let key = fonts.face_key('A', flags);
            assert_eq!(key.glyph, face.lookup_glyph_index('A'));
        }
    }

    #[test]
    fn test_font_cell_metrics_calculation() {
        let fonts = fonts();
        let metrics = fonts.regular.primary.compute_cell_metrics(14.0);
        assert!(metrics.cell_width >= 1);
        assert!(metrics.cell_height >= 1);
        assert!(metrics.ascent > 0);
        assert_eq!(metrics, fonts.metrics);
    }

    #[test]
    fn test_printable_ascii_regular_glyphs_have_nonzero_dimensions() {
        let fonts = fonts();
        let mut atlas = GlyphAtlas::new(1024, 1024);
        for c in '!'..='~' {
            let glyph = atlas
                .get_or_insert(c, CellFlags::empty(), fonts)
                .unwrap_or_else(|| panic!("printable ascii '{c}' must produce a glyph"));
            assert!(
                glyph.width > 0 && glyph.height > 0,
                "printable ascii '{c}' must have non-zero dimensions"
            );
            let retrieved = atlas
                .get(c, CellFlags::empty(), fonts)
                .expect("glyph must be present in atlas");
            assert_eq!(glyph, retrieved);
        }
    }

    #[test]
    fn test_whitespace_and_empty_glyph_safeguards() {
        let fonts = fonts();
        let mut atlas = GlyphAtlas::new(256, 256);
        // Space is whitespace: width * height is 0 and it is successfully cached
        let space = atlas
            .get_or_insert(' ', CellFlags::empty(), fonts)
            .expect("space glyph must be cached");
        assert_eq!(space.width * space.height, 0);
        assert_eq!(atlas.get(' ', CellFlags::empty(), fonts), Some(space));

        // Null char '\0' is not whitespace and has no glyph; get_or_insert must not poison ascii_cache
        let res = atlas.get_or_insert('\0', CellFlags::empty(), fonts);
        assert!(res.is_none());
        assert_eq!(atlas.ascii_cache[0], None);
    }

    #[test]
    fn test_font_manager_initialization_is_fast() {
        let start = std::time::Instant::now();
        let font_mgr = FontManager::load(14.0).expect("load monospace font");
        let elapsed = start.elapsed();
        assert!(font_mgr.metrics.cell_width > 0);
        assert!(font_mgr.metrics.cell_height > 0);
        assert!(
            elapsed < std::time::Duration::from_millis(200),
            "FreeType initialization took {elapsed:?}"
        );
    }

    #[test]
    fn test_subpixel_and_grayscale_rasterization() {
        let fonts_gray =
            FontManager::load_with_families_and_subpixel(&["monospace".to_string()], 14.0, false)
                .expect("load grayscale font");
        assert!(!fonts_gray.subpixel);
        let key = fonts_gray.face_key('M', CellFlags::empty());
        let gray_glyph = fonts_gray.rasterize(key);
        assert!(gray_glyph.width > 0 && gray_glyph.height > 0);
        // Grayscale pixels have identical R, G, B channels
        assert_eq!(gray_glyph.pixels[0], gray_glyph.pixels[1]);
        assert_eq!(gray_glyph.pixels[1], gray_glyph.pixels[2]);

        let fonts_lcd =
            FontManager::load_with_families_and_subpixel(&["monospace".to_string()], 14.0, true)
                .expect("load lcd subpixel font");
        assert!(fonts_lcd.subpixel);
        let lcd_glyph = fonts_lcd.rasterize(key);
        assert!(lcd_glyph.width > 0 && lcd_glyph.height > 0);
        assert!(!lcd_glyph.pixels.is_empty());
    }

    #[test]
    fn test_raw_linear_geometric_coverage_preservation() {
        let fonts =
            FontManager::load_with_families_and_subpixel(&["monospace".to_string()], 14.0, false)
                .expect("load font");
        let key = fonts.face_key('M', CellFlags::empty());
        let glyph = fonts.rasterize(key);
        assert!(glyph.width > 0 && glyph.height > 0);
        let max_val = glyph.pixels.iter().copied().max().unwrap_or(0);
        assert!(max_val >= 250);

        // Compare raw FreeType buffer directly with rasterized pixels to ensure raw linear geometric coverage
        // is preserved identically (1:1), eliminating synthetic sRGB alpha bloat and over-darkening.
        let fc = fontconfig().expect("fontconfig must be initialized");
        let (path, index) = match_family(fc, "monospace", false, false).expect("system monospace");
        let lib = freetype::Library::init().expect("ft init");
        let face = lib.new_face(&path, index as isize).expect("new face");
        face.set_char_size(0, (14.0 * 64.0) as isize, 96, 96)
            .expect("set char size");
        face.load_glyph(
            face.get_char_index('M' as usize).unwrap_or(0),
            freetype::face::LoadFlag::TARGET_LIGHT,
        )
        .expect("load glyph");
        let slot = face.glyph();
        slot.render_glyph(freetype::RenderMode::Normal)
            .expect("render glyph");
        let bmp = slot.bitmap();
        let raw_buf = bmp.buffer();
        let raw_partial = raw_buf
            .iter()
            .copied()
            .find(|&b| (20..=180).contains(&b))
            .expect("glyph must contain edge pixels with partial coverage");

        // Both RGB channels and Alpha must carry raw linear coverage without synthetic expansion
        let contains_raw = glyph
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|chunk| chunk[3] == raw_partial && chunk[0] == raw_partial);
        assert!(
            contains_raw,
            "rasterized glyph pixels must preserve raw FreeType linear coverage {raw_partial}"
        );
    }

    #[test]
    fn test_cell_metrics_uses_round_not_ceil() {
        let fonts = fonts();
        let adv = fonts.regular.primary.glyph_advance_width('0', 12.0);
        let metrics = fonts.regular.primary.compute_cell_metrics(12.0);
        // If advance width is 7.2, round() yields 7 while ceil() would bloat to 8
        assert_eq!(metrics.cell_width, adv.round().max(1.0) as u32);
    }

    #[test]
    fn test_atlas_dirty_rect_tracking_and_full_upload_reset() {
        let mut atlas = GlyphAtlas::new(128, 128);
        assert!(atlas.full_upload);
        assert!(atlas.dirty);
        assert!(atlas.dirty_rect.is_none());

        // Simulate first full upload
        atlas.full_upload = false;
        atlas.dirty = false;

        let fonts = fonts();
        // Insert first glyph
        let g1 = atlas.get_or_insert('A', CellFlags::empty(), fonts);
        assert!(g1.is_some());
        assert!(atlas.dirty);
        assert!(!atlas.full_upload);
        let rect1 = atlas
            .dirty_rect
            .expect("dirty rect must be set on glyph insertion");
        assert!(rect1[2] > rect1[0]);
        assert!(rect1[3] > rect1[1]);

        // Insert second glyph expands bounding box
        let g2 = atlas.get_or_insert('B', CellFlags::empty(), fonts);
        assert!(g2.is_some());
        let rect2 = atlas.dirty_rect.expect("dirty rect must be expanded");
        assert!(rect2[0] <= rect1[0]);
        assert!(rect2[1] <= rect1[1]);
        assert!(rect2[2] >= rect1[2]);
        assert!(rect2[3] >= rect1[3]);

        // Clearing atlas resets to full upload and clears dirty rect
        atlas.clear();
        assert!(atlas.full_upload);
        assert!(atlas.dirty);
        assert!(atlas.dirty_rect.is_none());
    }

    #[test]
    fn test_monochrome_glyph_rasterization_unpacks_bits() {
        let fonts = fonts();
        let glyph_idx = fonts.regular().lookup_glyph_index('M');
        assert!(glyph_idx > 0);

        let raster = fonts
            .regular()
            .rasterize_indexed(glyph_idx, fonts.font_size, false, false);
        assert!(raster.width > 0 && raster.height > 0);
        assert_eq!(
            raster.pixels.len(),
            (raster.width * raster.height * 4) as usize
        );
        assert!(raster.pixels.iter().any(|&p| p > 0));
    }

    #[test]
    fn test_font_size_represents_points_at_standard_dpi() {
        let fonts_9pt =
            FontManager::load_with_families(&["JetBrainsMono Nerd Font".to_string()], 9.0)
                .or_else(|_| FontManager::load_with_families(&["monospace".to_string()], 9.0))
                .expect("load 9.0pt font");
        // At standard 96 DPI, 9.0 pt corresponds to 12.0 px height.
        // For monospace fonts (aspect ratio ~0.6), cell width should be ~7px, not 5px.
        assert!(fonts_9pt.metrics.cell_width >= 6 && fonts_9pt.metrics.cell_width <= 8);
        assert!(fonts_9pt.metrics.cell_height >= 12 && fonts_9pt.metrics.cell_height <= 18);
    }

    #[test]
    fn test_font_fallback_dimensions_use_nominal_pixels() {
        // 9.0 points at 96 DPI equals 12.0 nominal pixels
        assert!((points_to_pixels(9.0) - 12.0).abs() < 1e-4);
        // 72.0 points at 96 DPI equals 96.0 nominal pixels
        assert!((points_to_pixels(72.0) - 96.0).abs() < 1e-4);
    }

    #[test]
    fn lcd_mask_preserves_raw_linear_geometric_coverage() {
        let fonts =
            FontManager::load_with_families_and_subpixel(&["monospace".to_string()], 9.0, true)
                .expect("load lcd font");
        let glyph = fonts.rasterize(fonts.face_key('d', CellFlags::empty()));
        assert!(glyph.width > 0 && glyph.height > 0);
        assert!(glyph.pixels.len() == (glyph.width * glyph.height * 4) as usize);

        let mut checked = 0;
        for px in glyph.pixels.as_chunks::<4>().0 {
            let [r, g, b, a] = *px;
            if a == 0 {
                continue;
            }
            let max_rgb = r.max(g).max(b);
            assert_eq!(
                max_rgb, a,
                "max subpixel stripe {max_rgb} must equal linear alpha {a}"
            );
            checked += 1;
        }
        assert!(checked > 0, "glyph must contain covered pixels");
    }

    #[test]
    fn grayscale_mask_preserves_raw_linear_geometric_coverage() {
        let fonts =
            FontManager::load_with_families_and_subpixel(&["monospace".to_string()], 9.0, false)
                .expect("load gray font");
        let glyph = fonts.rasterize(fonts.face_key('d', CellFlags::empty()));
        assert!(glyph.width > 0 && glyph.height > 0);

        let mut checked = 0;
        for px in glyph.pixels.as_chunks::<4>().0 {
            let [r, g, b, a] = *px;
            assert_eq!(r, g);
            assert_eq!(g, b);
            assert_eq!(b, a);
            checked += 1;
        }
        assert!(checked > 0, "glyph must contain pixels");
    }

    #[test]
    fn emoji_font_strike_selection_and_color_load() {
        let path = std::path::Path::new("/usr/share/fonts/noto/NotoColorEmoji.ttf");
        if !path.exists() {
            return;
        }
        let font = load_font_file(path, 0).expect("load noto color emoji font");
        let glyph_idx = font.lookup_glyph_index('😀');
        assert_ne!(glyph_idx, 0, "emoji codepoint must map to a glyph");
        let raster = font.rasterize_indexed(glyph_idx, 14.0, false, false);
        assert!(
            raster.width > 0 && raster.height > 0,
            "color emoji strike must be loaded and non-empty"
        );
        assert!(raster.colored, "rasterized emoji must be marked colored");
        assert!(
            raster.width <= 36,
            "rasterized emoji must be scaled to cell bounds"
        );
        assert!(
            raster.height <= 36,
            "rasterized emoji must be scaled to cell bounds"
        );
        assert!(
            raster.pixels.iter().any(|&p| p != 0),
            "pixels must not be empty"
        );
    }

    #[test]
    fn emoji_glyph_atlas_caching_and_colored_flag() {
        let path = std::path::Path::new("/usr/share/fonts/noto/NotoColorEmoji.ttf");
        if !path.exists() {
            return;
        }
        let fonts = fonts();
        let mut atlas = GlyphAtlas::new(256, 256);
        let glyph = atlas
            .get_or_insert('😀', CellFlags::empty(), fonts)
            .expect("atlas must fit emoji glyph");
        assert!(glyph.colored, "cached glyph must be marked colored");
        assert!(glyph.width > 0 && glyph.height > 0);

        let fetched = atlas
            .get('😀', CellFlags::empty(), fonts)
            .expect("glyph must be retrievable from atlas cache");
        assert_eq!(fetched, glyph);
        assert!(fetched.colored);
    }

    #[test]
    fn emoji_fallback_chain_resolves_multiple_emojis() {
        let path = std::path::Path::new("/usr/share/fonts/noto/NotoColorEmoji.ttf");
        if !path.exists() {
            return;
        }
        let fonts = fonts();
        let mut atlas = GlyphAtlas::new(256, 256);
        for emoji in ['🎉', '🚀', '🔥'] {
            let key = fonts.face_key(emoji, CellFlags::empty());
            assert_ne!(key.glyph, 0, "emoji {emoji} must resolve to a valid glyph");
            let cached = atlas
                .get_or_insert(emoji, CellFlags::empty(), fonts)
                .unwrap_or_else(|| panic!("atlas must fit emoji {emoji}"));
            assert!(cached.colored, "emoji {emoji} must be colored");
            assert!(cached.width > 0 && cached.height > 0);
        }
    }

    #[test]
    fn emoji_clusters_composed_and_cached_in_atlas() {
        let path = std::path::Path::new("/usr/share/fonts/noto/NotoColorEmoji.ttf");
        if !path.exists() {
            return;
        }
        let fonts = fonts();
        let mut atlas = GlyphAtlas::new(256, 256);

        for cluster in ["🇨🇳", "👨‍👩‍👧‍👦", "1️⃣", "👍🏽", "❤️"] {
            let key = fonts.shape_cluster(cluster, CellFlags::empty());
            assert!(
                key.is_some(),
                "cluster {cluster} must resolve to a composed FaceKey"
            );
            let cached = atlas
                .get_or_insert_cluster(cluster, CellFlags::empty(), fonts)
                .unwrap_or_else(|| panic!("atlas must fit cluster {cluster}"));
            assert!(
                cached.colored,
                "composed emoji cluster {cluster} must be colored"
            );
            assert!(cached.width > 0 && cached.height > 0);

            let retrieved = atlas
                .get_cluster(cluster)
                .expect("retrieved cluster from atlas");
            assert_eq!(retrieved, cached);
        }
    }
}
