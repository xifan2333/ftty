//! Single source of truth for the configured terminal palette and default colors.

use crate::color::Rgb;

/// Owns the configured 256-entry palette and default foreground/background colors.
/// Every `apply` bumps a monotonic revision so consumers detect theme reloads without
/// maintaining separate dirty flags.
#[derive(Debug, Clone)]
pub struct Theme {
    palette: [Rgb; 256],
    default_fg: Rgb,
    default_bg: Rgb,
    revision: u64,
}

impl Theme {
    /// Creates a theme from a configured palette and default colors.
    #[must_use]
    pub fn new(palette: [Rgb; 256], default_fg: Rgb, default_bg: Rgb) -> Self {
        Self {
            palette,
            default_fg,
            default_bg,
            revision: 0,
        }
    }

    /// Returns the active palette.
    #[must_use]
    pub fn palette(&self) -> &[Rgb; 256] {
        &self.palette
    }

    /// Returns the active default foreground color.
    #[must_use]
    pub fn default_fg(&self) -> Rgb {
        self.default_fg
    }

    /// Returns the active default background color.
    #[must_use]
    pub fn default_bg(&self) -> Rgb {
        self.default_bg
    }

    /// Returns the monotonic revision, bumped on every `apply`.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Applies a configured theme and bumps the revision counter.
    pub fn apply(&mut self, palette: [Rgb; 256], default_fg: Rgb, default_bg: Rgb) {
        self.palette = palette;
        self.default_fg = default_fg;
        self.default_bg = default_bg;
        self.revision = self.revision.wrapping_add(1);
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::new(
            crate::color::default_256_palette(),
            Rgb::new(220, 220, 220),
            Rgb::new(24, 24, 24),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::default_256_palette;

    const FG: Rgb = Rgb::new(0x20, 0x21, 0x22);
    const BG: Rgb = Rgb::new(0x10, 0x11, 0x12);

    #[test]
    fn test_theme_apply_replaces_colors_and_bumps_revision() {
        let mut theme = Theme::new(default_256_palette(), FG, BG);
        assert_eq!(theme.default_fg(), FG);
        assert_eq!(theme.default_bg(), BG);
        assert_eq!(theme.revision(), 0);

        let new_palette = [Rgb::new(0x40, 0x50, 0x60); 256];
        let new_fg = Rgb::new(0xaa, 0xaa, 0xaa);
        let new_bg = Rgb::new(0x0a, 0x0b, 0x0c);
        theme.apply(new_palette, new_fg, new_bg);

        assert_eq!(theme.default_fg(), new_fg);
        assert_eq!(theme.default_bg(), new_bg);
        assert_eq!(theme.palette(), &new_palette);
        assert_eq!(theme.revision(), 1);
    }

    #[test]
    fn test_theme_default_matches_terminal_defaults() {
        let theme = Theme::default();
        assert_eq!(theme.default_fg(), Rgb::new(220, 220, 220));
        assert_eq!(theme.default_bg(), Rgb::new(24, 24, 24));
        assert_eq!(theme.palette(), &default_256_palette());
    }
}
