//! Plaintext URL and OSC 8 hyperlink detection across wrapped lines and TUI/multiplexer panes.

use crate::grid::CellFlags;
use crate::parser::Terminal;
use crate::render::{HoveredHyperlinkSpan, HyperlinkLineSpan};
use crate::vt::VtTextCell;

/// Maximum rows scanned upward or downward from the target row for wrapped links.
const MAX_WRAP_SCAN_ROWS: usize = 32;

/// Maximum RFC 3986 scheme length accepted before `://`.
const MAX_SCHEME_LEN: usize = 32;

/// Maximum leading indent columns stripped when joining padded or indented TUI rows.
const MAX_INDENT_STRIP: usize = 8;

/// Horizontal column slice of a terminal pane delimited by vertical box-drawing borders.
#[derive(Debug, Clone, Copy)]
struct PaneBounds {
    left_border: Option<usize>,
    right_border: Option<usize>,
    left: usize,
    right: usize,
}

/// A collected screen row along with the `[start_col, end_col)` slice to include in URL text.
struct SlicedRow {
    abs_line: usize,
    cells: Vec<VtTextCell>,
    start_col: usize,
    end_col: usize,
}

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

    let soft_rows = collect_soft_wrapped_rows(terminal, target_line)?;
    if soft_rows.len() > 1 {
        let (text, coords) = collect_sliced_rows_text(&soft_rows);
        return find_url_hit(&text, &coords, target_line, target_col);
    }

    let target_cells = &soft_rows[0].cells;
    if is_vertical_pane_border(target_cells[target_col].c) {
        return None;
    }
    let pane = detect_pane_bounds(target_cells, target_col);
    let pane_rows = collect_pane_wrapped_rows(terminal, target_line, pane, soft_rows)?;
    let (text, coords) = collect_sliced_rows_text(&pane_rows);
    find_url_hit(&text, &coords, target_line, target_col)
}

/// Resolves an OSC 8 hyperlink and its multi-line hover span at viewport `(target_screen_row, target_col)`.
#[must_use]
pub fn find_osc8_hyperlink_in_terminal(
    terminal: &Terminal,
    target_line: usize,
    target_screen_row: usize,
    target_col: usize,
) -> Option<(HoveredHyperlinkSpan, String)> {
    let uri = terminal
        .vt
        .hyperlink_at_viewport(target_screen_row, target_col)?;
    let (target_cells, target_wrapped) = terminal.viewport_row_cells(target_screen_row)?;
    let pane = detect_pane_bounds(&target_cells, target_col);
    let (start_col, end_col) = osc8_row_run_at(terminal, target_screen_row, target_col, pane, &uri);

    let (_, viewport_top, _) = terminal.vt.scrollbar();
    let mut segments = Vec::new();
    collect_osc8_above(
        terminal,
        target_screen_row,
        &target_cells,
        start_col,
        pane,
        &uri,
        viewport_top,
        &mut segments,
    );
    segments.push(HyperlinkLineSpan {
        line: target_line,
        start_col,
        end_col,
    });
    collect_osc8_below(
        terminal,
        target_screen_row,
        &target_cells,
        target_wrapped,
        end_col,
        pane,
        &uri,
        viewport_top,
        &mut segments,
    );

    let span = HoveredHyperlinkSpan::from_segments(segments)?;
    Some((span, uri))
}

fn osc8_row_run_at(
    terminal: &Terminal,
    row: usize,
    col: usize,
    pane: PaneBounds,
    uri: &str,
) -> (usize, usize) {
    let mut start = col;
    while start > pane.left
        && terminal.vt.hyperlink_at_viewport(row, start - 1).as_deref() == Some(uri)
    {
        start -= 1;
    }
    let mut end = col;
    while end + 1 < pane.right
        && terminal.vt.hyperlink_at_viewport(row, end + 1).as_deref() == Some(uri)
    {
        end += 1;
    }
    (start, end)
}

#[allow(clippy::too_many_arguments)]
fn collect_osc8_above(
    terminal: &Terminal,
    target_row: usize,
    target_cells: &[VtTextCell],
    mut curr_start: usize,
    pane: PaneBounds,
    uri: &str,
    viewport_top: usize,
    out: &mut Vec<HyperlinkLineSpan>,
) {
    let mut above = Vec::new();
    let mut row = target_row;
    let mut curr_cells_buf: Option<Vec<VtTextCell>> = None;
    let mut steps = 0;
    while row > 0 && steps < MAX_WRAP_SCAN_ROWS {
        let curr_cells = curr_cells_buf.as_deref().unwrap_or(target_cells);
        let Some((prev_cells, prev_wrapped)) = terminal.viewport_row_cells(row - 1) else {
            break;
        };
        if !row_matches_pane(&prev_cells, pane) {
            break;
        }
        let Some((prev_start, prev_end)) = osc8_adjacent_upper_run(
            terminal,
            row - 1,
            &prev_cells,
            prev_wrapped,
            curr_cells,
            curr_start,
            pane,
            uri,
        ) else {
            break;
        };
        above.push(HyperlinkLineSpan {
            line: viewport_top + row - 1,
            start_col: prev_start,
            end_col: prev_end,
        });
        curr_start = prev_start;
        curr_cells_buf = Some(prev_cells);
        row -= 1;
        steps += 1;
    }
    above.reverse();
    out.extend(above);
}

#[allow(clippy::too_many_arguments)]
fn collect_osc8_below(
    terminal: &Terminal,
    target_row: usize,
    target_cells: &[VtTextCell],
    mut curr_wrapped: bool,
    mut curr_end: usize,
    pane: PaneBounds,
    uri: &str,
    viewport_top: usize,
    out: &mut Vec<HyperlinkLineSpan>,
) {
    let rows = terminal.rows();
    let mut row = target_row;
    let mut curr_cells_buf: Option<Vec<VtTextCell>> = None;
    let mut steps = 0;
    while row + 1 < rows && steps < MAX_WRAP_SCAN_ROWS {
        let curr_cells = curr_cells_buf.as_deref().unwrap_or(target_cells);
        let Some((next_cells, next_wrapped)) = terminal.viewport_row_cells(row + 1) else {
            break;
        };
        if !row_matches_pane(&next_cells, pane) {
            break;
        }
        let Some((next_start, next_end)) = osc8_adjacent_lower_run(
            terminal,
            row + 1,
            curr_cells,
            curr_wrapped,
            curr_end,
            &next_cells,
            pane,
            uri,
        ) else {
            break;
        };
        out.push(HyperlinkLineSpan {
            line: viewport_top + row + 1,
            start_col: next_start,
            end_col: next_end,
        });
        curr_end = next_end;
        curr_wrapped = next_wrapped;
        curr_cells_buf = Some(next_cells);
        row += 1;
        steps += 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn osc8_adjacent_upper_run(
    terminal: &Terminal,
    prev_row: usize,
    prev_cells: &[VtTextCell],
    prev_wrapped: bool,
    curr_cells: &[VtTextCell],
    curr_start: usize,
    pane: PaneBounds,
    uri: &str,
) -> Option<(usize, usize)> {
    let curr_first = first_visible_non_space(curr_cells, pane.left, pane.right)?;
    if curr_start > curr_first {
        return None;
    }
    let prev_last = last_visible_non_space(prev_cells, pane.left, pane.right)?;
    let anchor_col = if prev_wrapped
        && terminal
            .vt
            .hyperlink_at_viewport(prev_row, pane.right - 1)
            .as_deref()
            == Some(uri)
    {
        pane.right - 1
    } else if terminal
        .vt
        .hyperlink_at_viewport(prev_row, prev_last)
        .as_deref()
        == Some(uri)
    {
        prev_last
    } else {
        return None;
    };
    Some(osc8_row_run_at(terminal, prev_row, anchor_col, pane, uri))
}

#[allow(clippy::too_many_arguments)]
fn osc8_adjacent_lower_run(
    terminal: &Terminal,
    next_row: usize,
    curr_cells: &[VtTextCell],
    curr_wrapped: bool,
    curr_end: usize,
    next_cells: &[VtTextCell],
    pane: PaneBounds,
    uri: &str,
) -> Option<(usize, usize)> {
    let curr_last = last_visible_non_space(curr_cells, pane.left, pane.right)?;
    if !curr_wrapped && curr_end < curr_last {
        return None;
    }
    let next_first = first_visible_non_space(next_cells, pane.left, pane.right)?;
    let anchor_col = if curr_wrapped
        && terminal
            .vt
            .hyperlink_at_viewport(next_row, pane.left)
            .as_deref()
            == Some(uri)
    {
        pane.left
    } else if terminal
        .vt
        .hyperlink_at_viewport(next_row, next_first)
        .as_deref()
        == Some(uri)
    {
        next_first
    } else {
        return None;
    };
    Some(osc8_row_run_at(terminal, next_row, anchor_col, pane, uri))
}

fn collect_soft_wrapped_rows(terminal: &Terminal, target_line: usize) -> Option<Vec<SlicedRow>> {
    let total_rows = terminal.total_rows();
    let (target_cells, mut tail_wrapped) = terminal.vt.screen_row_cells(target_line)?;
    let cols = target_cells.len();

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
        let len = prev_cells.len();
        above.push(SlicedRow {
            abs_line: line,
            cells: prev_cells,
            start_col: 0,
            end_col: len,
        });
    }
    above.reverse();

    let mut rows = above;
    rows.push(SlicedRow {
        abs_line: target_line,
        cells: target_cells,
        start_col: 0,
        end_col: cols,
    });

    let mut next_line = target_line + 1;
    let mut down_steps = 0;
    while tail_wrapped && next_line < total_rows && down_steps < MAX_WRAP_SCAN_ROWS {
        let Some((next_cells, next_wrapped)) = terminal.vt.screen_row_cells(next_line) else {
            break;
        };
        let len = next_cells.len();
        rows.push(SlicedRow {
            abs_line: next_line,
            cells: next_cells,
            start_col: 0,
            end_col: len,
        });
        tail_wrapped = next_wrapped;
        next_line += 1;
        down_steps += 1;
    }

    Some(rows)
}

fn collect_pane_wrapped_rows(
    terminal: &Terminal,
    target_line: usize,
    pane: PaneBounds,
    mut single_row: Vec<SlicedRow>,
) -> Option<Vec<SlicedRow>> {
    let mut target = single_row.pop()?;
    target.start_col = pane.left;
    target.end_col = pane.right;

    let mut above = Vec::new();
    let mut line = target_line;
    let mut steps = 0;
    while line > 0 && steps < MAX_WRAP_SCAN_ROWS {
        let Some((prev_cells, _)) = terminal.vt.screen_row_cells(line - 1) else {
            break;
        };
        let curr = above.last_mut().unwrap_or(&mut target);
        let Some((prev_end, curr_start)) = hard_wrap_join_bounds(&prev_cells, &curr.cells, pane)
        else {
            break;
        };
        curr.start_col = curr_start;
        line -= 1;
        steps += 1;
        above.push(SlicedRow {
            abs_line: line,
            cells: prev_cells,
            start_col: pane.left,
            end_col: prev_end,
        });
    }
    above.reverse();

    let mut rows = above;
    rows.push(target);

    let total_rows = terminal.total_rows();
    let mut next_line = target_line + 1;
    let mut down_steps = 0;
    while next_line < total_rows && down_steps < MAX_WRAP_SCAN_ROWS {
        let Some((next_cells, _)) = terminal.vt.screen_row_cells(next_line) else {
            break;
        };
        let Some(curr) = rows.last_mut() else {
            break;
        };
        let Some((curr_end, next_start)) = hard_wrap_join_bounds(&curr.cells, &next_cells, pane)
        else {
            break;
        };
        curr.end_col = curr_end;
        rows.push(SlicedRow {
            abs_line: next_line,
            cells: next_cells,
            start_col: next_start,
            end_col: pane.right,
        });
        next_line += 1;
        down_steps += 1;
    }

    Some(rows)
}

/// Determines whether `upper` hard-wraps a URL into `lower` inside `pane`, returning the
/// exclusive end column of `upper` and inclusive start column of `lower` to splice together.
fn hard_wrap_join_bounds(
    upper: &[VtTextCell],
    lower: &[VtTextCell],
    pane: PaneBounds,
) -> Option<(usize, usize)> {
    if !rows_share_valid_pane(upper, lower, pane) {
        return None;
    }

    let upper_first = first_visible_non_space(upper, pane.left, pane.right)?;
    let upper_last = last_visible_non_space(upper, pane.left, pane.right)?;
    let lower_first = first_visible_non_space(lower, pane.left, pane.right)?;

    if !cells_continue_url(upper, upper_last, lower, lower_first, pane.right) {
        return None;
    }

    let right_gap = (pane.right - 1) - upper_last;
    let upper_indent = upper_first - pane.left;
    let lower_indent = lower_first - pane.left;

    // Rule 1: Exact flush pane wrap (herdr / tmux / zellij inner PTY wrap).
    if right_gap == 0 && lower_indent == 0 {
        return Some((pane.right, pane.left));
    }

    indented_wrap_join_bounds(
        upper,
        upper_first,
        upper_last,
        lower_first,
        pane.right,
        right_gap,
        upper_indent,
        lower_indent,
    )
}

fn rows_share_valid_pane(upper: &[VtTextCell], lower: &[VtTextCell], pane: PaneBounds) -> bool {
    pane.left < pane.right && row_matches_pane(upper, pane) && row_matches_pane(lower, pane)
}

fn cells_continue_url(
    upper: &[VtTextCell],
    upper_last: usize,
    lower: &[VtTextCell],
    lower_first: usize,
    pane_right: usize,
) -> bool {
    is_narrow_url_cell(&upper[upper_last])
        && is_narrow_url_cell(&lower[lower_first])
        && !starts_with_url_scheme(lower, lower_first, pane_right)
}

#[allow(clippy::too_many_arguments)]
fn indented_wrap_join_bounds(
    upper: &[VtTextCell],
    upper_first: usize,
    upper_last: usize,
    lower_first: usize,
    pane_right: usize,
    right_gap: usize,
    upper_indent: usize,
    lower_indent: usize,
) -> Option<(usize, usize)> {
    if right_gap > 1 || lower_indent > MAX_INDENT_STRIP {
        return None;
    }

    // Rule 2: Symmetric padded box / indented block wrap (e.g. `│ text │`, `git log`).
    let symmetric_indent = upper_indent >= 1 && lower_indent == upper_indent;
    // Rule 3: List item hanging indent wrap (e.g. `- text...` -> `  cont...`).
    let list_hanging_indent = lower_indent > upper_indent
        && lower_indent <= upper_indent + 4
        && is_list_marker(upper, upper_first, pane_right);

    (symmetric_indent || list_hanging_indent).then_some((upper_last + 1, lower_first))
}

fn detect_pane_bounds(cells: &[VtTextCell], target_col: usize) -> PaneBounds {
    let left_border = (0..target_col)
        .rev()
        .find(|&c| is_vertical_pane_border(cells[c].c));
    let right_border = (target_col + 1..cells.len()).find(|&c| is_vertical_pane_border(cells[c].c));
    let left = left_border.map_or(0, |b| b + 1);
    let right = right_border.unwrap_or(cells.len());
    PaneBounds {
        left_border,
        right_border,
        left,
        right,
    }
}

fn row_matches_pane(cells: &[VtTextCell], pane: PaneBounds) -> bool {
    if pane.right > cells.len() {
        return false;
    }
    if let Some(lb) = pane.left_border
        && !is_vertical_pane_border(cells[lb].c)
    {
        return false;
    }
    if let Some(rb) = pane.right_border
        && !is_vertical_pane_border(cells[rb].c)
    {
        return false;
    }
    !is_horizontal_border_row(&cells[pane.left..pane.right])
}

fn is_horizontal_border_row(slice: &[VtTextCell]) -> bool {
    let mut non_space = 0usize;
    let mut border_chars = 0usize;
    let mut first_is_border = false;
    for cell in slice {
        if cell.c == ' '
            || cell.flags.intersects(
                CellFlags::HIDDEN | CellFlags::WIDE_CHAR_SPACER | CellFlags::WRAP_SPACER,
            )
        {
            continue;
        }
        if non_space == 0 {
            first_is_border = is_horizontal_border_char(cell.c);
        }
        non_space += 1;
        if is_horizontal_border_char(cell.c) {
            border_chars += 1;
        }
    }
    first_is_border && border_chars >= 2 && border_chars * 2 >= non_space
}

fn is_vertical_pane_border(c: char) -> bool {
    matches!(
        c,
        '│' | '┃'
            | '║'
            | '┆'
            | '┇'
            | '┊'
            | '┋'
            | '╎'
            | '╏'
            | '▏'
            | '▎'
            | '▍'
            | '▌'
            | '▋'
            | '▊'
            | '▉'
            | '▕'
            | '├'
            | '┝'
            | '┞'
            | '┟'
            | '┠'
            | '┡'
            | '┢'
            | '┣'
            | '┤'
            | '┥'
            | '┦'
            | '┧'
            | '┨'
            | '┩'
            | '┪'
            | '┫'
            | '┼'
            | '┽'
            | '┾'
            | '┿'
            | '╀'
            | '╁'
            | '╂'
            | '╃'
            | '╄'
            | '╅'
            | '╆'
            | '╇'
            | '╈'
            | '╉'
            | '╊'
            | '╋'
            | '╞'
            | '╟'
            | '╠'
            | '╡'
            | '╢'
            | '╣'
            | '╪'
            | '╫'
            | '╬'
    )
}

fn is_horizontal_border_char(c: char) -> bool {
    matches!(
        c,
        '─' | '━'
            | '═'
            | '┄'
            | '┅'
            | '┈'
            | '┉'
            | '╌'
            | '╍'
            | '┌'
            | '┐'
            | '└'
            | '┘'
            | '╭'
            | '╮'
            | '╰'
            | '╯'
            | '┏'
            | '┓'
            | '┗'
            | '┛'
            | '╔'
            | '╗'
            | '╚'
            | '╝'
            | '┬'
            | '┴'
            | '┳'
            | '┻'
            | '╦'
            | '╩'
            | '▀'
            | '▄'
    )
}

fn is_visible_non_space(cell: &VtTextCell) -> bool {
    !cell
        .flags
        .intersects(CellFlags::HIDDEN | CellFlags::WIDE_CHAR_SPACER | CellFlags::WRAP_SPACER)
        && (cell.cluster.is_some() || cell.c != ' ')
}

fn first_visible_non_space(cells: &[VtTextCell], left: usize, right: usize) -> Option<usize> {
    (left..right.min(cells.len())).find(|&i| is_visible_non_space(&cells[i]))
}

fn last_visible_non_space(cells: &[VtTextCell], left: usize, right: usize) -> Option<usize> {
    (left..right.min(cells.len()))
        .rev()
        .find(|&i| is_visible_non_space(&cells[i]))
}

fn is_narrow_url_cell(cell: &VtTextCell) -> bool {
    cell.cluster.is_none()
        && !cell.flags.intersects(
            CellFlags::HIDDEN
                | CellFlags::WIDE_CHAR
                | CellFlags::WIDE_CHAR_SPACER
                | CellFlags::WRAP_SPACER,
        )
        && is_url_char(cell.c)
}

/// Checks whether `cells[start..end]` begins with a valid RFC 3986 `scheme://` prefix.
fn starts_with_url_scheme(cells: &[VtTextCell], start: usize, end: usize) -> bool {
    let limit = end.min(cells.len());
    if start >= limit || !cells[start].c.is_ascii_alphabetic() {
        return false;
    }
    let mut i = start;
    while i < limit && i - start < MAX_SCHEME_LEN && is_scheme_char(cells[i].c) {
        i += 1;
    }
    i + 2 < limit && cells[i].c == ':' && cells[i + 1].c == '/' && cells[i + 2].c == '/'
}

/// Checks whether `cells[start..end]` starts with a markdown/plain list marker (`- `, `* `, `1. `).
fn is_list_marker(cells: &[VtTextCell], start: usize, end: usize) -> bool {
    let limit = end.min(cells.len());
    if start + 1 >= limit {
        return false;
    }
    let first = cells[start].c;
    if matches!(first, '-' | '*' | '+' | '•') && cells[start + 1].c == ' ' {
        return true;
    }
    if first.is_ascii_digit() {
        let mut i = start;
        while i < limit && i - start < 3 && cells[i].c.is_ascii_digit() {
            i += 1;
        }
        return i + 1 < limit && matches!(cells[i].c, '.' | ')') && cells[i + 1].c == ' ';
    }
    false
}

fn collect_sliced_rows_text(rows: &[SlicedRow]) -> (String, Vec<(usize, usize, usize)>) {
    let mut text = String::new();
    let mut coords = Vec::new();
    for row in rows {
        push_row_slice(
            &row.cells,
            row.start_col,
            row.end_col,
            row.abs_line,
            &mut text,
            &mut coords,
        );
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
