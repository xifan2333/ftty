//! Minimal shared terminal style flags and cursor shape types.

use bitflags::bitflags;
use serde::{Deserialize, Serialize};

bitflags! {
    /// Visual style and layout flags for a rendered terminal cell.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
    pub struct CellFlags: u16 {
        const BOLD             = 1 << 0;
        const ITALIC           = 1 << 1;
        const UNDERLINE        = 1 << 2;
        const REVERSE          = 1 << 3;
        const STRIKETHROUGH    = 1 << 4;
        const DIM              = 1 << 5;
        const HIDDEN           = 1 << 6;
        const WIDE_CHAR        = 1 << 7;
        const WIDE_CHAR_SPACER = 1 << 8;
        const WRAP_SPACER      = 1 << 9;
        const UNDERLINE_DOUBLE = 1 << 10;
        const UNDERLINE_CURLY  = 1 << 11;
        const UNDERLINE_DOTTED = 1 << 12;
        const UNDERLINE_DASHED = 1 << 13;
    }
}

/// Terminal cursor visual shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorShape {
    #[default]
    Block,
    Beam,
    Underline,
}
