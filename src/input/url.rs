//! Plaintext URL detection across wrapped lines in `libghostty-vt` viewports.

use std::sync::LazyLock;

use regex::Regex;

use crate::grid::CellFlags;
use crate::parser::Terminal;
use crate::vt::VtTextCell;

static URL_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    match Regex::new(
        r"(?:^|[^a-zA-Z0-9+.-])(?P<url>[a-zA-Z][a-zA-Z0-9+.-]*://(?:[0-9a-zA-Z:/?#@!$&*+,;=.~_%^\-]+|\([^()\s]*\)|\[[^\[\]\s]*\])*(?:[0-9a-zA-Z/#@$&*+=~_%^\-]|\([^()\s]*\)|\[[^\[\]\s]*\]))",
    ) {
        Ok(re) => re,
        Err(_) => panic!("valid URL regex pattern"),
    }
});

/// Extracts a plaintext URL across wrapped lines in `terminal` containing
/// `(target_line, target_screen_row, target_col)`.
#[must_use]
pub fn find_url_in_terminal(
    terminal: &Terminal,
    target_line: usize,
    target_screen_row: usize,
    target_col: usize,
) -> Option<(usize, usize, String)> {
    let rows = terminal.rows();
    if target_screen_row >= rows {
        return None;
    }

    let mut viewport_rows: Vec<(Vec<VtTextCell>, bool)> = Vec::with_capacity(rows);
    for r in 0..rows {
        viewport_rows.push(terminal.viewport_row_cells(r)?);
    }

    let mut start_row = target_screen_row;
    while start_row > 0 && viewport_rows[start_row - 1].1 {
        start_row -= 1;
    }
    let mut end_row = target_screen_row;
    while end_row + 1 < rows && viewport_rows[end_row].1 {
        end_row += 1;
    }

    let (_, viewport_top, _) = terminal.vt.scrollbar();
    let (text, coords) = collect_rows_text(&viewport_rows, start_row, end_row, viewport_top);
    find_url_hit(&text, &coords, target_line, target_col)
}

fn collect_rows_text(
    viewport_rows: &[(Vec<VtTextCell>, bool)],
    start_row: usize,
    end_row: usize,
    viewport_top: usize,
) -> (String, Vec<(usize, usize, usize)>) {
    let mut text = String::new();
    let mut coords = Vec::new();
    for (offset, (cells, _)) in viewport_rows[start_row..=end_row].iter().enumerate() {
        let abs_line = viewport_top + start_row + offset;
        push_row_cells(cells, abs_line, &mut text, &mut coords);
    }
    (text, coords)
}

fn push_row_cells(
    cells: &[VtTextCell],
    abs_line: usize,
    text: &mut String,
    coords: &mut Vec<(usize, usize, usize)>,
) {
    for (c_idx, cell) in cells.iter().enumerate() {
        push_cell_text(c_idx, cell, abs_line, text, coords);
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
    if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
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

fn find_url_hit(
    text: &str,
    coords: &[(usize, usize, usize)],
    target_line: usize,
    target_col: usize,
) -> Option<(usize, usize, String)> {
    for cap in URL_REGEX.captures_iter(text) {
        let Some(m) = cap.name("url") else {
            continue;
        };
        let start_idx = text[..m.start()].chars().count();
        let end_idx = text[..m.end()].chars().count();
        if start_idx >= coords.len() || end_idx > coords.len() {
            continue;
        }
        let url_coords = &coords[start_idx..end_idx];
        let is_hit = url_coords
            .iter()
            .any(|&(line, c, w)| line == target_line && target_col >= c && target_col < c + w);
        if !is_hit {
            continue;
        }
        if let Some((min_col, max_col)) = url_span_on_line(url_coords, target_line) {
            return Some((min_col, max_col, m.as_str().to_string()));
        }
    }
    None
}

fn url_span_on_line(
    url_coords: &[(usize, usize, usize)],
    target_line: usize,
) -> Option<(usize, usize)> {
    let mut min_col = usize::MAX;
    let mut max_col = 0;
    for &(line, c, w) in url_coords {
        if line == target_line {
            min_col = min_col.min(c);
            max_col = max_col.max(c + w - 1);
        }
    }
    (min_col <= max_col).then_some((min_col, max_col))
}
