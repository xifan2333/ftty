//! Per-frame render options and hovered hyperlink span types.

use crate::input::ime::Preedit;
use crate::input::selection::Selection;

/// Represents a single-row column span belonging to a hovered hyperlink.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HyperlinkLineSpan {
    pub line: usize,
    pub start_col: usize,
    pub end_col: usize,
}

/// Represents the grid span of a hovered hyperlink across one or more wrapped lines.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HoveredHyperlinkSpan {
    pub segments: Vec<HyperlinkLineSpan>,
}

impl HoveredHyperlinkSpan {
    /// Creates a hovered hyperlink span covering a single row segment.
    #[must_use]
    pub fn single_line(line: usize, start_col: usize, end_col: usize) -> Self {
        Self {
            segments: vec![HyperlinkLineSpan {
                line,
                start_col,
                end_col,
            }],
        }
    }

    /// Creates a hovered hyperlink span from one or more per-line segments.
    #[must_use]
    pub fn from_segments(segments: Vec<HyperlinkLineSpan>) -> Option<Self> {
        (!segments.is_empty()).then_some(Self { segments })
    }

    /// Returns whether `(line, col)` falls inside any segment of this hyperlink span.
    #[must_use]
    pub fn contains(&self, line: usize, col: usize) -> bool {
        self.segments
            .iter()
            .any(|seg| seg.line == line && col >= seg.start_col && col <= seg.end_col)
    }
}

/// Options controlling frame layout, window padding, active IME composition, and text selection.
#[derive(Debug, Clone, Copy)]
pub struct RenderOptions<'a> {
    pub padding: [u16; 2],
    pub preedit: Option<&'a Preedit>,
    pub selection: Option<&'a Selection>,
    pub hovered_span: Option<&'a HoveredHyperlinkSpan>,
    /// Enables programming ligatures for adjacent ASCII symbol runs (default: true).
    pub ligatures: bool,
}

impl Default for RenderOptions<'_> {
    fn default() -> Self {
        Self {
            padding: [0, 0],
            preedit: None,
            selection: None,
            hovered_span: None,
            ligatures: true,
        }
    }
}

impl<'a> RenderOptions<'a> {
    #[must_use]
    pub fn new(
        padding: [u16; 2],
        preedit: Option<&'a Preedit>,
        selection: Option<&'a Selection>,
    ) -> Self {
        Self {
            padding,
            preedit,
            selection,
            hovered_span: None,
            ligatures: true,
        }
    }

    #[must_use]
    pub fn with_hovered_span(mut self, hovered_span: Option<&'a HoveredHyperlinkSpan>) -> Self {
        self.hovered_span = hovered_span;
        self
    }

    #[must_use]
    pub fn with_ligatures(mut self, ligatures: bool) -> Self {
        self.ligatures = ligatures;
        self
    }
}
