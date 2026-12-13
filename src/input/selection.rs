//! Text selection state, coordinate normalization, word boundaries, and text extraction.

use crate::parser::Terminal;
use crate::vt::{VtTextCell, append_text_cells_range};

/// Coordinates of a selection endpoint in absolute screen space (0 = oldest scrollback row).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct SelectionPoint {
    pub line: usize,
    pub col: usize,
}

impl SelectionPoint {
    #[must_use]
    pub fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

/// Granularity of text selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SelectionType {
    #[default]
    Simple,
    Word,
    Line,
}

/// Represents an active or completed text selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub start: SelectionPoint,
    pub end: SelectionPoint,
    pub kind: SelectionType,
}

impl Default for Selection {
    fn default() -> Self {
        Self {
            start: SelectionPoint::new(0, 0),
            end: SelectionPoint::new(0, 0),
            kind: SelectionType::Simple,
        }
    }
}

impl Selection {
    #[must_use]
    pub fn new(start: SelectionPoint, end: SelectionPoint, kind: SelectionType) -> Self {
        Self { start, end, kind }
    }

    /// Normalizes the selection range into `(start, end)` where `start <= end` in reading order.
    #[must_use]
    pub fn normalized(&self) -> (SelectionPoint, SelectionPoint) {
        if self.start <= self.end {
            (self.start, self.end)
        } else {
            (self.end, self.start)
        }
    }

    /// Clears the selection by resetting start and end to (0, 0).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Checks whether the selection spans zero characters.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.start == self.end && self.kind == SelectionType::Simple
    }

    /// Returns `true` if `line` intersects this selection.
    #[must_use]
    pub fn spans_line(&self, line: usize) -> bool {
        if self.is_empty() {
            return false;
        }
        let (start, end) = self.normalized();
        line >= start.line && line <= end.line
    }

    /// Returns the inclusive `(start_col, end_col)` span on `line`, if intersected.
    #[must_use]
    pub fn line_span(&self, line: usize, cols: usize) -> Option<(usize, usize)> {
        if self.is_empty() || cols == 0 {
            return None;
        }
        let (start, end) = self.normalized();
        if line < start.line || line > end.line {
            return None;
        }
        if self.kind == SelectionType::Line {
            return Some((0, cols - 1));
        }
        let sc = if line == start.line {
            if start.col >= cols {
                return None;
            }
            start.col
        } else {
            0
        };
        let ec = if line == end.line {
            end.col.min(cols - 1)
        } else {
            cols - 1
        };
        (sc <= ec).then_some((sc, ec))
    }

    /// Returns `true` if the cell at `(line, col)` is inside the selection.
    #[must_use]
    pub fn contains(&self, line: usize, col: usize) -> bool {
        if self.is_empty() {
            return false;
        }
        let (start, end) = self.normalized();
        let point = SelectionPoint::new(line, col);
        match self.kind {
            SelectionType::Simple | SelectionType::Word => point >= start && point <= end,
            SelectionType::Line => line >= start.line && line <= end.line,
        }
    }

    /// Extracts selected text from `terminal` across scrollback and live screen rows.
    #[must_use]
    pub fn extract_text(&self, terminal: &Terminal) -> String {
        if self.is_empty() {
            return String::new();
        }
        let (start, end) = self.normalized();
        let total_lines = terminal.total_rows();
        if total_lines == 0 {
            return String::new();
        }

        let mut result = String::new();
        let mut line_str = String::with_capacity(terminal.cols());
        let last_line = end.line.min(total_lines - 1);

        for line_idx in start.line..=last_line {
            let Some((cells, wrapped)) = terminal.screen_row_cells(line_idx) else {
                break;
            };
            let Some((start_col, end_col)) = selected_column_range(
                start.line,
                start.col,
                end.line,
                end.col,
                self.kind,
                line_idx,
                cells.len(),
            ) else {
                continue;
            };

            line_str.clear();
            append_text_cells_range(&cells, start_col, end_col, &mut line_str);
            if line_idx == end.line || !wrapped {
                let trimmed = line_str.trim_end_matches(' ').len();
                line_str.truncate(trimmed);
            }
            result.push_str(&line_str);
            if !wrapped && line_idx < end.line {
                result.push('\n');
            }
        }
        result
    }
}

/// Identifies word boundaries `(start_col, end_col)` around `col` in a row's cells.
#[must_use]
pub fn find_word_boundaries(cells: &[VtTextCell], col: usize) -> (usize, usize) {
    if cells.is_empty() {
        return (0, 0);
    }
    let col = col.min(cells.len() - 1);
    let target_char = cells[col].c;
    let is_word_char = |c: char| c.is_alphanumeric() || c == '_';
    let target_is_word = is_word_char(target_char);

    let mut start = col;
    while start > 0 {
        let prev = cells[start - 1].c;
        if is_word_char(prev) == target_is_word && !prev.is_whitespace() {
            start -= 1;
        } else {
            break;
        }
    }

    let mut end = col;
    while end + 1 < cells.len() {
        let next = cells[end + 1].c;
        if is_word_char(next) == target_is_word && !next.is_whitespace() {
            end += 1;
        } else {
            break;
        }
    }
    (start, end)
}

fn selected_column_range(
    start_line: usize,
    start_col: usize,
    end_line: usize,
    end_col: usize,
    kind: SelectionType,
    line_idx: usize,
    row_len: usize,
) -> Option<(usize, usize)> {
    let start = if line_idx == start_line && kind != SelectionType::Line {
        start_col.min(row_len)
    } else {
        0
    };
    let end = if line_idx == end_line && kind != SelectionType::Line {
        (end_col + 1).min(row_len)
    } else {
        row_len
    };
    (start < end).then_some((start, end))
}
