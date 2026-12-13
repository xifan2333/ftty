//! Plaintext URL detection across wrapped lines in `libghostty-vt` screens.

use crate::grid::CellFlags;
use crate::parser::Terminal;
use crate::render::{HoveredHyperlinkSpan, HyperlinkLineSpan};
use crate::vt::VtTextCell;

/// Maximum rows scanned upward or downward from the target row for wrapped URLs.
const MAX_WRAP_SCAN_ROWS: usize = 32;

/// Maximum RFC 3986 scheme length accepted before `://`.
const MAX_SCHEME_LEN: usize = 32;

/// Extracts a plaintext URL and its multi-line grid span containing `(target_line, target_col)`.
#[must_use]
pub fn find_url_in_terminal(
    terminal: &Terminal,
    target_line: usize,
    target_col: usize,
) -> Option<(HoveredHyperlinkSpan, String)> {
    let total_rows = terminal.total_rows();
    let cols = terminal.cols();
    if target_line >= total_rows || target_col >= cols {
        return None;
    }

    let rows = collect_soft_wrapped_rows(terminal, target_line)?;
    let (text, coords) = collect_rows_text(&rows);
    find_url_hit(&text, &coords, target_line, target_col)
}

fn collect_soft_wrapped_rows(
    terminal: &Terminal,
    target_line: usize,
) -> Option<Vec<(usize, Vec<VtTextCell>)>> {
    let total_rows = terminal.total_rows();
    let (target_cells, mut tail_wrapped) = terminal.vt.screen_row_cells(target_line)?;

    let mut above = Vec::new();
    let mut line = target_line;
    let mut steps = 0;
    while line > 0 && steps < MAX_WRAP_SCAN_ROWS {
        let Some((prev_cells, prev_wrapped)) = terminal.vt.screen_row_cells(line - 1) else {
            break;
        };
        if !prev_wrapped {
            break;
        }
        line -= 1;
        steps += 1;
        above.push((line, prev_cells));
    }
    above.reverse();

    let mut rows = above;
    rows.push((target_line, target_cells));

    let mut next_line = target_line + 1;
    let mut down_steps = 0;
    while tail_wrapped && next_line < total_rows && down_steps < MAX_WRAP_SCAN_ROWS {
        let Some((next_cells, next_wrapped)) = terminal.vt.screen_row_cells(next_line) else {
            break;
        };
        rows.push((next_line, next_cells));
        tail_wrapped = next_wrapped;
        next_line += 1;
        down_steps += 1;
    }

    Some(rows)
}

fn collect_rows_text(rows: &[(usize, Vec<VtTextCell>)]) -> (String, Vec<(usize, usize, usize)>) {
    let mut text = String::new();
    let mut coords = Vec::new();
    for (abs_line, cells) in rows {
        push_row_slice(cells, 0, cells.len(), *abs_line, &mut text, &mut coords);
    }
    (text, coords)
}

fn push_row_slice(
    cells: &[VtTextCell],
    start_col: usize,
    end_col: usize,
    abs_line: usize,
    text: &mut String,
    coords: &mut Vec<(usize, usize, usize)>,
) {
    let end = end_col.min(cells.len());
    for (offset, cell) in cells[start_col.min(end)..end].iter().enumerate() {
        push_cell_text(start_col + offset, cell, abs_line, text, coords);
    }
}

fn push_cell_text(
    c_idx: usize,
    cell: &VtTextCell,
    abs_line: usize,
    text: &mut String,
    coords: &mut Vec<(usize, usize, usize)>,
) {
    if cell.flags.contains(CellFlags::HIDDEN) {
        text.push(' ');
        coords.push((abs_line, c_idx, 1));
        return;
    }
    if cell
        .flags
        .intersects(CellFlags::WIDE_CHAR_SPACER | CellFlags::WRAP_SPACER)
    {
        return;
    }
    let width = if cell.flags.contains(CellFlags::WIDE_CHAR) {
        2
    } else {
        1
    };
    if let Some(cluster) = &cell.cluster {
        for ch in cluster.chars() {
            text.push(ch);
            coords.push((abs_line, c_idx, width));
        }
    } else {
        text.push(cell.c);
        coords.push((abs_line, c_idx, width));
    }
}

/// RFC 3986 §2.1–2.3 valid URI characters (unreserved, gen-delims, sub-delims, and `%`).
#[inline]
fn is_url_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '-' | '.'
                | '_'
                | '~'
                | ':'
                | '/'
                | '?'
                | '#'
                | '['
                | ']'
                | '@'
                | '!'
                | '$'
                | '&'
                | '\''
                | '('
                | ')'
                | '*'
                | '+'
                | ','
                | ';'
                | '='
                | '%'
        )
}

/// RFC 3986 §3.1 valid URI scheme continuation character (`ALPHA / DIGIT / "+" / "-" / "."`).
#[inline]
fn is_scheme_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')
}

/// Finds the start byte offset of a valid RFC 3986 scheme immediately preceding `anchor` (`://`).
fn find_scheme_start(text: &str, anchor: usize) -> Option<usize> {
    let mut start = anchor;
    for (idx, ch) in text[..anchor].char_indices().rev() {
        if is_scheme_char(ch) {
            start = idx;
        } else {
            break;
        }
    }
    let scheme = &text[start..anchor];
    if scheme.is_empty() || scheme.len() > MAX_SCHEME_LEN {
        return None;
    }
    scheme
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        .then_some(start)
}

/// Scans forward from `after_anchor` over RFC 3986 characters while balancing `()` and `[]`.
fn scan_url_end(text: &str, after_anchor: usize) -> usize {
    let mut end = after_anchor;
    let mut open_parens: usize = 0;
    let mut open_brackets: usize = 0;
    for (rel_idx, ch) in text[after_anchor..].char_indices() {
        if !is_url_char(ch) {
            break;
        }
        match ch {
            '(' => open_parens += 1,
            ')' => {
                if open_parens == 0 {
                    break;
                }
                open_parens -= 1;
            }
            '[' => open_brackets += 1,
            ']' => {
                if open_brackets == 0 {
                    break;
                }
                open_brackets -= 1;
            }
            _ => {}
        }
        end = after_anchor + rel_idx + ch.len_utf8();
    }
    end
}

/// Retracts trailing sentence punctuation and unbalanced opening brackets from a URL candidate.
fn trim_url_end(text: &str, start: usize, after_anchor: usize, mut end: usize) -> usize {
    while end > after_anchor {
        let Some(last) = text[start..end].chars().next_back() else {
            break;
        };
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '(' | '[') {
            end -= last.len_utf8();
        } else {
            break;
        }
    }
    end
}

fn find_url_hit(
    text: &str,
    coords: &[(usize, usize, usize)],
    target_line: usize,
    target_col: usize,
) -> Option<(HoveredHyperlinkSpan, String)> {
    let mut search_from = 0;
    while let Some(rel_anchor) = text[search_from..].find("://") {
        let anchor = search_from + rel_anchor;
        let after_anchor = anchor + 3;
        let Some(start) = find_scheme_start(text, anchor) else {
            search_from = after_anchor;
            continue;
        };
        let raw_end = scan_url_end(text, after_anchor);
        let end = trim_url_end(text, start, after_anchor, raw_end);
        if end <= after_anchor {
            search_from = after_anchor;
            continue;
        }
        if let Some(hit) = match_url_coords(text, coords, start, end, target_line, target_col) {
            return Some(hit);
        }
        search_from = end;
    }
    None
}

fn match_url_coords(
    text: &str,
    coords: &[(usize, usize, usize)],
    start: usize,
    end: usize,
    target_line: usize,
    target_col: usize,
) -> Option<(HoveredHyperlinkSpan, String)> {
    let start_idx = text[..start].chars().count();
    let end_idx = text[..end].chars().count();
    if start_idx >= coords.len() || end_idx > coords.len() {
        return None;
    }
    let url_coords = &coords[start_idx..end_idx];
    let is_hit = url_coords
        .iter()
        .any(|&(line, c, w)| line == target_line && target_col >= c && target_col < c + w);
    if !is_hit {
        return None;
    }
    let span = url_span_segments(url_coords)?;
    Some((span, text[start..end].to_string()))
}

fn url_span_segments(url_coords: &[(usize, usize, usize)]) -> Option<HoveredHyperlinkSpan> {
    let mut segments: Vec<HyperlinkLineSpan> = Vec::new();
    for &(line, col, width) in url_coords {
        let end_col = col + width.saturating_sub(1);
        if let Some(last) = segments.last_mut()
            && last.line == line
        {
            last.start_col = last.start_col.min(col);
            last.end_col = last.end_col.max(end_col);
        } else {
            segments.push(HyperlinkLineSpan {
                line,
                start_col: col,
                end_col,
            });
        }
    }
    HoveredHyperlinkSpan::from_segments(segments)
}
