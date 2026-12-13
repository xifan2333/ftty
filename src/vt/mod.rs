//! Safe Rust adapter around `libghostty-vt` (`>= 1.0.0`).
//!
//! Owns a `GhosttyTerminal` and reusable `RenderState` iterators, wires PTY replies,
//! title/bell/clipboard/render-hold callbacks, registers a `png`-crate decoder for
//! Kitty Graphics Protocol PNG payloads, and exposes pure-Rust render snapshots and
//! grid queries for selection, hyperlinks, and URL detection.

pub mod ffi;

use std::ffi::{c_int, c_void};
use std::io::Cursor;
use std::sync::Once;

use crate::color::Rgb;
use crate::grid::{CellFlags, CursorShape};
use crate::input::mouse::{MouseEncoding, MouseTracking};

use ffi::{
    CELL_DATA_CODEPOINT, CELL_DATA_HAS_HYPERLINK, CELL_DATA_WIDE, CELL_WIDE_SPACER_HEAD,
    CELL_WIDE_SPACER_TAIL, CELL_WIDE_WIDE, CURSOR_STYLE_BAR, CURSOR_STYLE_BLOCK,
    CURSOR_STYLE_BLOCK_HOLLOW, CURSOR_STYLE_UNDERLINE, GHOSTTY_OUT_OF_SPACE, GHOSTTY_SUCCESS,
    GhosttyAllocatorPtr, GhosttyCell, GhosttyClipboardWrite, GhosttyCodepointBuffer,
    GhosttyColorRgb, GhosttyGridRef, GhosttyKittyGraphics, GhosttyKittyGraphicsImage, GhosttyMode,
    GhosttyPoint, GhosttyPointCoordinate, GhosttyPointValue, GhosttyRenderState,
    GhosttyRenderStateColors, GhosttyRenderStateCursor, GhosttyRenderStateImageIterator,
    GhosttyRenderStateRowCells, GhosttyRenderStateRowIterator, GhosttyRow,
    GhosttyScrollViewportValue, GhosttyString, GhosttyStyle, GhosttySysImage, GhosttyTerminal,
    GhosttyTerminalModeConfig, GhosttyTerminalScrollViewport, GhosttyTerminalScrollbar,
    IMAGE_LAYER_ABOVE_TEXT, IMAGE_LAYER_BELOW_BACKGROUND, IMAGE_LAYER_BELOW_TEXT,
    KITTY_IMAGE_FORMAT_GRAY, KITTY_IMAGE_FORMAT_GRAY_ALPHA, KITTY_IMAGE_FORMAT_RGB,
    KITTY_IMAGE_FORMAT_RGBA, KITTY_IMG_DATA_FORMAT, KITTY_IMG_DATA_GENERATION,
    KITTY_IMG_DATA_HEIGHT, KITTY_IMG_DATA_PIXELS, KITTY_IMG_DATA_WIDTH, MODE_BRACKETED_PASTE,
    MODE_CURSOR_KEYS, MODE_FOCUS_EVENT, MODE_GRAPHEME_CLUSTER, MODE_IN_BAND_SIZE_REPORTS,
    MODE_MOUSE_ALT_SCROLL, MODE_MOUSE_ANY, MODE_MOUSE_BUTTON, MODE_MOUSE_NORMAL, MODE_MOUSE_SGR,
    MODE_MOUSE_URXVT, MODE_MOUSE_UTF8, MODE_MOUSE_X10, MODE_SYNCHRONIZED_OUTPUT, POINT_SCREEN,
    POINT_VIEWPORT, ROW_DATA_WRAP, RS_CELL_DATA_BG_COLOR, RS_CELL_DATA_FG_COLOR,
    RS_CELL_DATA_GRAPHEMES_BUF, RS_CELL_DATA_RAW, RS_CELL_DATA_STYLE, RS_DATA_COLORS, RS_DATA_COLS,
    RS_DATA_CURSOR, RS_DATA_IMAGE_ITERATOR, RS_DATA_ROW_ITERATOR, RS_DATA_ROWS,
    RS_IMG_DATA_CELL_OFFSET_X, RS_IMG_DATA_CELL_OFFSET_Y, RS_IMG_DATA_IMAGE_GENERATION,
    RS_IMG_DATA_IMAGE_ID, RS_IMG_DATA_LAYER, RS_IMG_DATA_PIXEL_HEIGHT, RS_IMG_DATA_PIXEL_WIDTH,
    RS_IMG_DATA_SOURCE_HEIGHT, RS_IMG_DATA_SOURCE_WIDTH, RS_IMG_DATA_SOURCE_X,
    RS_IMG_DATA_SOURCE_Y, RS_IMG_DATA_VIEWPORT_COL, RS_IMG_DATA_VIEWPORT_ROW, RS_IMG_DATA_Z,
    RS_ROW_DATA_CELLS, RS_ROW_DATA_RAW, SCREEN_ALTERNATE, SCROLL_BOTTOM, SCROLL_DELTA,
    SCROLL_DELTA_PROMPT, SCROLL_TOP, SGR_UNDERLINE_CURLY, SGR_UNDERLINE_DASHED,
    SGR_UNDERLINE_DOTTED, SGR_UNDERLINE_DOUBLE, SGR_UNDERLINE_NONE, STYLE_COLOR_PALETTE,
    STYLE_COLOR_RGB, STYLE_FLAG_BOLD, STYLE_FLAG_FAINT, STYLE_FLAG_INVERSE, STYLE_FLAG_INVISIBLE,
    STYLE_FLAG_ITALIC, STYLE_FLAG_STRIKETHROUGH, STYLE_UNDERLINE_MASK, STYLE_UNDERLINE_SHIFT,
    SYS_OPT_DECODE_PNG, TERM_DATA_ACTIVE_SCREEN, TERM_DATA_COLS, TERM_DATA_CURSOR_VISIBLE,
    TERM_DATA_CURSOR_X, TERM_DATA_CURSOR_Y, TERM_DATA_KITTY_GRAPHICS,
    TERM_DATA_KITTY_KEYBOARD_FLAGS, TERM_DATA_MODE, TERM_DATA_MOUSE_TRACKING, TERM_DATA_PWD,
    TERM_DATA_ROWS, TERM_DATA_SCROLLBACK_ROWS, TERM_DATA_SCROLLBAR, TERM_DATA_TITLE,
    TERM_DATA_TOTAL_ROWS, TERM_DATA_VIEWPORT_ACTIVE, TERM_OPT_BELL, TERM_OPT_CLIPBOARD_WRITE,
    TERM_OPT_COLOR_BACKGROUND, TERM_OPT_COLOR_CURSOR, TERM_OPT_COLOR_FOREGROUND,
    TERM_OPT_COLOR_PALETTE, TERM_OPT_DEFAULT_CURSOR_STYLE, TERM_OPT_KITTY_IMAGE_MEDIUM_FILE,
    TERM_OPT_KITTY_IMAGE_MEDIUM_SHARED_MEM, TERM_OPT_KITTY_IMAGE_MEDIUM_TEMP_FILE,
    TERM_OPT_KITTY_IMAGE_STORAGE_LIMIT, TERM_OPT_MODE, TERM_OPT_MODE_DEFAULT, TERM_OPT_RENDER_HOLD,
    TERM_OPT_SCROLLBACK_MAX_LINES, TERM_OPT_TITLE_CHANGED, TERM_OPT_USERDATA, TERM_OPT_WRITE_PTY,
};

/// Default Kitty Graphics image cache budget (64 MiB).
const KITTY_IMAGE_STORAGE_LIMIT_BYTES: u64 = 64 * 1024 * 1024;

static SYS_PNG_INIT: Once = Once::new();

/// Ensures the global `libghostty-vt` PNG decoder callback is installed once per process.
pub fn ensure_png_decoder_registered() {
    SYS_PNG_INIT.call_once(|| {
        let cb: ffi::GhosttySysDecodePngFn = decode_png_callback;
        // SAFETY: `ghostty_sys_set` expects the function pointer itself for `SYS_OPT_DECODE_PNG`.
        // Called once via `Once` before any terminal processes Kitty PNG payloads.
        unsafe {
            let _ = ffi::ghostty_sys_set(SYS_OPT_DECODE_PNG, cb as *const c_void);
        }
    });
}

/// Decodes a PNG buffer into 8-bit RGBA pixels using the `png` crate for `libghostty-vt`.
unsafe extern "C" fn decode_png_callback(
    _userdata: *mut c_void,
    allocator: GhosttyAllocatorPtr,
    data: *const u8,
    data_len: usize,
    out: *mut GhosttySysImage,
) -> bool {
    if data.is_null() || out.is_null() || data_len == 0 {
        return false;
    }
    // SAFETY: `data` points to `data_len` valid PNG bytes for the duration of this callback.
    let bytes = unsafe { std::slice::from_raw_parts(data, data_len) };
    let Ok((width, height, rgba)) = decode_png_rgba(bytes) else {
        return false;
    };
    let len = rgba.len();
    // SAFETY: `allocator` is provided by `libghostty-vt` and must be used via `ghostty_alloc`.
    let dst = unsafe { ffi::ghostty_alloc(allocator, len) };
    if dst.is_null() {
        return false;
    }
    // SAFETY: `dst` holds `len` writable bytes; `out` is a valid non-null output pointer.
    unsafe {
        std::ptr::copy_nonoverlapping(rgba.as_ptr(), dst, len);
        (*out).width = width;
        (*out).height = height;
        (*out).data = dst;
        (*out).data_len = len;
    }
    true
}

fn decode_png_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), png::DecodingError> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info()?;
    let Some(buf_size) = reader.output_buffer_size() else {
        return Err(png::DecodingError::LimitsExceeded);
    };
    let mut buf = vec![0u8; buf_size];
    let info = reader.next_frame(&mut buf)?;
    let raw = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => raw.to_vec(),
        png::ColorType::Rgb => rgb_to_rgba(raw),
        png::ColorType::GrayscaleAlpha => gray_alpha_to_rgba(raw),
        png::ColorType::Grayscale => gray_to_rgba(raw),
        png::ColorType::Indexed => return Err(png::DecodingError::LimitsExceeded),
    };
    Ok((info.width, info.height, rgba))
}

fn rgb_to_rgba(rgb: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity((rgb.len() / 3) * 4);
    for px in rgb.as_chunks::<3>().0 {
        out.extend_from_slice(&[px[0], px[1], px[2], 255]);
    }
    out
}

fn gray_alpha_to_rgba(ga: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity((ga.len() / 2) * 4);
    for px in ga.as_chunks::<2>().0 {
        out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
    }
    out
}

fn gray_to_rgba(gray: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(gray.len() * 4);
    for &g in gray {
        out.extend_from_slice(&[g, g, g, 255]);
    }
    out
}

/// Side effects collected synchronously during `VtTerminal::vt_write`.
#[derive(Debug, Default)]
pub struct VtEffects {
    pub pty_writes: Vec<Vec<u8>>,
    pub title_changed: bool,
    pub bell: bool,
    pub clipboard_write: Option<String>,
    pub render_hold: Option<bool>,
    pub allow_osc52_write: bool,
}

unsafe extern "C" fn on_write_pty(
    _term: GhosttyTerminal,
    userdata: *mut c_void,
    data: *const u8,
    len: usize,
) {
    if userdata.is_null() || data.is_null() || len == 0 {
        return;
    }
    // SAFETY: `userdata` is our pinned `Box<VtEffects>` and `data` has `len` valid bytes.
    unsafe {
        let effects = &mut *userdata.cast::<VtEffects>();
        effects
            .pty_writes
            .push(std::slice::from_raw_parts(data, len).to_vec());
    }
}

unsafe extern "C" fn on_bell(_term: GhosttyTerminal, userdata: *mut c_void) {
    if userdata.is_null() {
        return;
    }
    // SAFETY: `userdata` is our live `Box<VtEffects>`.
    unsafe {
        (*userdata.cast::<VtEffects>()).bell = true;
    }
}

unsafe extern "C" fn on_title_changed(_term: GhosttyTerminal, userdata: *mut c_void) {
    if userdata.is_null() {
        return;
    }
    // SAFETY: `userdata` is our live `Box<VtEffects>`.
    unsafe {
        (*userdata.cast::<VtEffects>()).title_changed = true;
    }
}

unsafe extern "C" fn on_render_hold(_term: GhosttyTerminal, userdata: *mut c_void, held: bool) {
    if userdata.is_null() {
        return;
    }
    // SAFETY: `userdata` is our live `Box<VtEffects>`.
    unsafe {
        (*userdata.cast::<VtEffects>()).render_hold = Some(held);
    }
}

unsafe extern "C" fn on_clipboard_write(
    _term: GhosttyTerminal,
    userdata: *mut c_void,
    write: *const GhosttyClipboardWrite,
) {
    if userdata.is_null() || write.is_null() {
        return;
    }
    // SAFETY: `userdata` is our live `Box<VtEffects>` and `write` is valid for this callback.
    unsafe {
        let effects = &mut *userdata.cast::<VtEffects>();
        if !effects.allow_osc52_write {
            return;
        }
        let w = &*write;
        if w.contents.is_null() || w.contents_len == 0 {
            return;
        }
        let entries = std::slice::from_raw_parts(w.contents, w.contents_len);
        for entry in entries {
            if !entry.data.ptr.is_null() {
                let bytes = std::slice::from_raw_parts(entry.data.ptr, entry.data.len);
                if let Ok(text) = std::str::from_utf8(bytes) {
                    effects.clipboard_write = Some(text.to_string());
                    break;
                }
            }
        }
    }
}

/// Z-layer ordering reported by `libghostty-vt` for an image placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VtImageLayer {
    BelowBackground,
    BelowText,
    AboveText,
}

/// Resolved drawing geometry of one Kitty Graphics placement in viewport pixel/cell units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VtImagePlacement {
    pub image_id: u32,
    pub image_generation: u64,
    pub layer: VtImageLayer,
    pub z: i32,
    pub viewport_col: i32,
    pub viewport_row: i32,
    pub cell_offset_x: u32,
    pub cell_offset_y: u32,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub source_x: u32,
    pub source_y: u32,
    pub source_width: u32,
    pub source_height: u32,
}

/// Pixel format of a stored Kitty Graphics image in `libghostty-vt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VtImageFormat {
    Rgb,
    Rgba,
    GrayAlpha,
    Gray,
}

/// Borrowed pixel view of a Kitty Graphics image stored inside `VtTerminal`.
pub struct VtImageRef<'a> {
    pub width: u32,
    pub height: u32,
    pub generation: u64,
    pub format: VtImageFormat,
    pub pixels: &'a [u8],
}

/// One resolved cell inside a render-state viewport row.
#[derive(Debug, Clone)]
pub struct VtRenderCell {
    pub c: char,
    pub cluster: Option<String>,
    pub fg: Rgb,
    pub bg: Rgb,
    pub underline_color: Option<Rgb>,
    pub flags: CellFlags,
    pub has_hyperlink: bool,
}

/// One viewport row captured from `libghostty-vt`'s `RenderState`.
#[derive(Debug, Clone)]
pub struct VtRenderRow {
    pub cells: Vec<VtRenderCell>,
    pub wrapped: bool,
}

/// Cursor snapshot captured from `RenderState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VtRenderCursor {
    pub visible: bool,
    pub viewport_pos: Option<(usize, usize)>,
    pub wide_tail: bool,
    pub shape: CursorShape,
}

/// Active theme colors captured from `RenderState` (incorporating OSC 4/10/11 overrides).
#[derive(Debug, Clone, Copy)]
pub struct VtRenderColors {
    pub foreground: Rgb,
    pub background: Rgb,
    pub palette: [Rgb; 256],
}

/// Minimal cell text metadata extracted via `grid_ref` for selection and URL detection.
#[derive(Debug, Clone)]
pub struct VtTextCell {
    pub c: char,
    pub cluster: Option<String>,
    pub flags: CellFlags,
}

/// Complete immutable snapshot of one viewport frame for `pixman` rendering.
pub struct VtRenderFrame {
    pub cols: usize,
    pub rows: usize,
    pub colors: VtRenderColors,
    pub cursor: VtRenderCursor,
    pub lines: Vec<VtRenderRow>,
    pub images: Vec<VtImagePlacement>,
}

/// Owned `libghostty-vt` terminal emulator instance with reusable render iterators.
pub struct VtTerminal {
    raw: GhosttyTerminal,
    render_state: GhosttyRenderState,
    row_iter: GhosttyRenderStateRowIterator,
    cell_iter: GhosttyRenderStateRowCells,
    img_iter: GhosttyRenderStateImageIterator,
    effects: Box<VtEffects>,
    /// Tracks synchronized output (Mode 2026) state.
    pub synchronized_output: bool,
}

impl VtTerminal {
    /// Creates a new `libghostty-vt` terminal instance with Kitty Graphics and callbacks wired.
    ///
    /// # Errors
    /// Returns an error string if `libghostty-vt` fails to allocate handles.
    pub fn new(cols: u16, rows: u16, max_scrollback_lines: usize) -> Result<Self, &'static str> {
        ensure_png_decoder_registered();

        let cols = cols.max(1);
        let rows = rows.max(1);
        let mut raw: GhosttyTerminal = std::ptr::null_mut();
        let mut render_state: GhosttyRenderState = std::ptr::null_mut();
        let mut row_iter: GhosttyRenderStateRowIterator = std::ptr::null_mut();
        let mut cell_iter: GhosttyRenderStateRowCells = std::ptr::null_mut();
        let mut img_iter: GhosttyRenderStateImageIterator = std::ptr::null_mut();

        // SAFETY: passing null allocator selects `libghostty-vt`'s default allocator;
        // every out pointer is valid stack storage. On failure, partial handles are freed.
        unsafe {
            if ffi::ghostty_terminal_new(std::ptr::null(), &mut raw, cols, rows) != GHOSTTY_SUCCESS
            {
                return Err("ghostty_terminal_new failed");
            }
            let init_ok = ffi::ghostty_render_state_new(std::ptr::null(), &mut render_state)
                == GHOSTTY_SUCCESS
                && ffi::ghostty_render_state_row_iterator_new(std::ptr::null(), &mut row_iter)
                    == GHOSTTY_SUCCESS
                && ffi::ghostty_render_state_row_cells_new(std::ptr::null(), &mut cell_iter)
                    == GHOSTTY_SUCCESS
                && ffi::ghostty_render_state_image_iterator_new(std::ptr::null(), &mut img_iter)
                    == GHOSTTY_SUCCESS;
            if !init_ok {
                cleanup_partial_handles(raw, render_state, row_iter, cell_iter, img_iter);
                return Err("ghostty_render_state init failed");
            }
        }

        let effects = Box::new(VtEffects {
            allow_osc52_write: true,
            ..VtEffects::default()
        });

        let mut term = Self {
            raw,
            render_state,
            row_iter,
            cell_iter,
            img_iter,
            effects,
            synchronized_output: false,
        };
        term.install_callbacks_and_defaults(max_scrollback_lines);
        Ok(term)
    }

    fn install_callbacks_and_defaults(&mut self, max_scrollback_lines: usize) {
        let userdata: *mut c_void = std::ptr::from_mut(self.effects.as_mut()).cast();
        let write_cb: ffi::GhosttyTerminalWritePtyFn = on_write_pty;
        let bell_cb: ffi::GhosttyTerminalBellFn = on_bell;
        let title_cb: ffi::GhosttyTerminalTitleChangedFn = on_title_changed;
        let hold_cb: ffi::GhosttyTerminalRenderHoldFn = on_render_hold;
        let clip_cb: ffi::GhosttyTerminalClipboardWriteFn = on_clipboard_write;
        let storage_limit = KITTY_IMAGE_STORAGE_LIMIT_BYTES;
        let enable_medium = true;
        let temp_dir = b"/tmp";
        let temp_dir_str = GhosttyString {
            ptr: temp_dir.as_ptr(),
            len: temp_dir.len(),
        };
        let grapheme_mode = GhosttyTerminalModeConfig {
            mode: MODE_GRAPHEME_CLUSTER,
            value: true,
        };

        // SAFETY: `self.raw` is valid and `userdata` points to `self.effects` (heap Box)
        // which outlives `self.raw` (freed in `Drop` before `self.effects` drops).
        unsafe {
            let _ = ffi::ghostty_terminal_set(self.raw, TERM_OPT_USERDATA, userdata);
            let _ = ffi::ghostty_terminal_set(self.raw, TERM_OPT_WRITE_PTY, write_cb as *const _);
            let _ = ffi::ghostty_terminal_set(self.raw, TERM_OPT_BELL, bell_cb as *const _);
            let _ =
                ffi::ghostty_terminal_set(self.raw, TERM_OPT_TITLE_CHANGED, title_cb as *const _);
            let _ = ffi::ghostty_terminal_set(self.raw, TERM_OPT_RENDER_HOLD, hold_cb as *const _);
            let _ =
                ffi::ghostty_terminal_set(self.raw, TERM_OPT_CLIPBOARD_WRITE, clip_cb as *const _);
            let _ = ffi::ghostty_terminal_set(
                self.raw,
                TERM_OPT_KITTY_IMAGE_STORAGE_LIMIT,
                std::ptr::from_ref(&storage_limit).cast(),
            );
            let _ = ffi::ghostty_terminal_set(
                self.raw,
                TERM_OPT_KITTY_IMAGE_MEDIUM_FILE,
                std::ptr::from_ref(&enable_medium).cast(),
            );
            let _ = ffi::ghostty_terminal_set(
                self.raw,
                TERM_OPT_KITTY_IMAGE_MEDIUM_TEMP_FILE,
                std::ptr::from_ref(&temp_dir_str).cast(),
            );
            let _ = ffi::ghostty_terminal_set(
                self.raw,
                TERM_OPT_KITTY_IMAGE_MEDIUM_SHARED_MEM,
                std::ptr::from_ref(&enable_medium).cast(),
            );
            let _ = ffi::ghostty_terminal_set(
                self.raw,
                TERM_OPT_MODE_DEFAULT,
                std::ptr::from_ref(&grapheme_mode).cast(),
            );
        }
        self.set_max_scrollback(max_scrollback_lines);
    }

    /// Configures whether OSC 52 clipboard writes are accepted.
    pub fn set_allow_osc52_write(&mut self, allow: bool) {
        self.effects.allow_osc52_write = allow;
    }

    /// Sets the scrollback line cap (`0` disables scrollback).
    pub fn set_max_scrollback(&mut self, lines: usize) {
        // SAFETY: `lines` is a valid stack `usize` (`size_t`) copied by `ghostty_terminal_set`.
        unsafe {
            let _ = ffi::ghostty_terminal_set(
                self.raw,
                TERM_OPT_SCROLLBACK_MAX_LINES,
                std::ptr::from_ref(&lines).cast(),
            );
        }
    }

    /// Configures default foreground and background colors (does not override OSC 10/11).
    pub fn set_default_colors(&mut self, fg: Rgb, bg: Rgb) {
        let fg_c = to_ghostty_rgb(fg);
        let bg_c = to_ghostty_rgb(bg);
        // SAFETY: stack `GhosttyColorRgb` values copied synchronously by `ghostty_terminal_set`.
        unsafe {
            let _ = ffi::ghostty_terminal_set(
                self.raw,
                TERM_OPT_COLOR_FOREGROUND,
                std::ptr::from_ref(&fg_c).cast(),
            );
            let _ = ffi::ghostty_terminal_set(
                self.raw,
                TERM_OPT_COLOR_BACKGROUND,
                std::ptr::from_ref(&bg_c).cast(),
            );
            let _ = ffi::ghostty_terminal_set(
                self.raw,
                TERM_OPT_COLOR_CURSOR,
                std::ptr::from_ref(&fg_c).cast(),
            );
        }
    }

    /// Configures the default 256-color palette (does not override OSC 4 entries).
    pub fn set_default_palette(&mut self, palette: &[Rgb; 256]) {
        let mut raw_pal = [GhosttyColorRgb::default(); 256];
        for (dst, &src) in raw_pal.iter_mut().zip(palette.iter()) {
            *dst = to_ghostty_rgb(src);
        }
        // SAFETY: `raw_pal` is an array of exactly 256 `GhosttyColorRgb` values.
        unsafe {
            let _ = ffi::ghostty_terminal_set(
                self.raw,
                TERM_OPT_COLOR_PALETTE,
                raw_pal.as_ptr().cast(),
            );
        }
    }

    /// Configures the default cursor style restored on DECSCUSR 0 / reset.
    pub fn set_default_cursor_shape(&mut self, shape: CursorShape) {
        let style = match shape {
            CursorShape::Block => CURSOR_STYLE_BLOCK,
            CursorShape::Beam => CURSOR_STYLE_BAR,
            CursorShape::Underline => CURSOR_STYLE_UNDERLINE,
        };
        // SAFETY: `style` is a valid `GhosttyCursorStyle` (`c_int`).
        unsafe {
            let _ = ffi::ghostty_terminal_set(
                self.raw,
                TERM_OPT_DEFAULT_CURSOR_STYLE,
                std::ptr::from_ref(&style).cast(),
            );
        }
    }

    /// Feeds raw PTY bytes into `libghostty-vt` and updates synchronized output state.
    pub fn vt_write(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        // SAFETY: `self.raw` is valid and `bytes` is a live slice for the duration of the call.
        unsafe {
            ffi::ghostty_terminal_vt_write(self.raw, bytes.as_ptr(), bytes.len());
        }
        if let Some(held) = self.effects.render_hold.take() {
            self.synchronized_output = held;
        }
    }

    /// Drains all PTY responses accumulated by `vt_write` / `resize`.
    pub fn drain_pty_writes(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.effects.pty_writes)
    }

    /// Takes the latest OSC 52 clipboard write if one arrived.
    pub fn take_clipboard_write(&mut self) -> Option<String> {
        self.effects.clipboard_write.take()
    }

    /// Returns `true` (and clears the flag) if OSC 0/2 updated the window title.
    pub fn take_title_changed(&mut self) -> bool {
        std::mem::take(&mut self.effects.title_changed)
    }

    /// Returns `true` (and clears the flag) if BEL arrived.
    pub fn take_bell(&mut self) -> bool {
        std::mem::take(&mut self.effects.bell)
    }

    /// Resizes the terminal grid and cell pixel geometry (reflows primary screen, emits Mode 2048).
    pub fn resize(&mut self, cols: u16, rows: u16, cell_width_px: u32, cell_height_px: u32) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        // SAFETY: `self.raw` is valid and dimensions are >= 1.
        unsafe {
            let _ = ffi::ghostty_terminal_resize(
                self.raw,
                cols,
                rows,
                cell_width_px.max(1),
                cell_height_px.max(1),
            );
        }
        if let Some(held) = self.effects.render_hold.take() {
            self.synchronized_output = held;
        }
    }

    /// Forces synchronized output (Mode 2026) off (e.g. on timeout).
    pub fn clear_synchronized_output(&mut self) {
        let cfg = GhosttyTerminalModeConfig {
            mode: MODE_SYNCHRONIZED_OUTPUT,
            value: false,
        };
        // SAFETY: `cfg` is a valid `GhosttyTerminalModeConfig`.
        unsafe {
            let _ =
                ffi::ghostty_terminal_set(self.raw, TERM_OPT_MODE, std::ptr::from_ref(&cfg).cast());
        }
        self.synchronized_output = false;
    }

    /// Full terminal reset (RIS).
    pub fn reset(&mut self) {
        // SAFETY: `self.raw` is valid.
        unsafe { ffi::ghostty_terminal_reset(self.raw) };
        self.synchronized_output = false;
    }

    /// Scrolls the viewport by `delta` lines (negative = up into history, positive = down).
    pub fn scroll_viewport_delta(&mut self, delta: isize) {
        let behavior = GhosttyTerminalScrollViewport {
            tag: SCROLL_DELTA,
            value: GhosttyScrollViewportValue { delta },
        };
        // SAFETY: `self.raw` is valid and `behavior.tag == SCROLL_DELTA` matches `value.delta`.
        unsafe {
            let _ = ffi::ghostty_terminal_scroll_viewport(self.raw, behavior);
        }
    }

    /// Scrolls to the top of scrollback history.
    pub fn scroll_viewport_top(&mut self) {
        let behavior = GhosttyTerminalScrollViewport {
            tag: SCROLL_TOP,
            value: GhosttyScrollViewportValue { delta: 0 },
        };
        // SAFETY: `self.raw` is valid.
        unsafe {
            let _ = ffi::ghostty_terminal_scroll_viewport(self.raw, behavior);
        }
    }

    /// Pins the viewport back to the active bottom screen.
    pub fn scroll_viewport_bottom(&mut self) {
        let behavior = GhosttyTerminalScrollViewport {
            tag: SCROLL_BOTTOM,
            value: GhosttyScrollViewportValue { delta: 0 },
        };
        // SAFETY: `self.raw` is valid.
        unsafe {
            let _ = ffi::ghostty_terminal_scroll_viewport(self.raw, behavior);
        }
    }

    /// Scrolls the viewport by `delta` OSC 133 semantic prompts (negative = previous, positive = next).
    pub fn scroll_to_prompt(&mut self, delta: isize) {
        let behavior = GhosttyTerminalScrollViewport {
            tag: SCROLL_DELTA_PROMPT,
            value: GhosttyScrollViewportValue { delta },
        };
        // SAFETY: `self.raw` is valid and `SCROLL_DELTA_PROMPT` reads `delta_prompt` (isize).
        unsafe {
            let _ = ffi::ghostty_terminal_scroll_viewport(self.raw, behavior);
        }
    }

    #[must_use]
    pub fn cols(&self) -> usize {
        let mut out: u16 = 0;
        // SAFETY: `out` matches `TERM_DATA_COLS` (`uint16_t*`).
        unsafe {
            let _ = ffi::ghostty_terminal_get(
                self.raw,
                TERM_DATA_COLS,
                std::ptr::from_mut(&mut out).cast(),
            );
        }
        usize::from(out)
    }

    #[must_use]
    pub fn rows(&self) -> usize {
        let mut out: u16 = 0;
        // SAFETY: `out` matches `TERM_DATA_ROWS` (`uint16_t*`).
        unsafe {
            let _ = ffi::ghostty_terminal_get(
                self.raw,
                TERM_DATA_ROWS,
                std::ptr::from_mut(&mut out).cast(),
            );
        }
        usize::from(out)
    }

    #[must_use]
    pub fn total_rows(&self) -> usize {
        let mut out: usize = 0;
        // SAFETY: `out` matches `TERM_DATA_TOTAL_ROWS` (`size_t*`).
        unsafe {
            let _ = ffi::ghostty_terminal_get(
                self.raw,
                TERM_DATA_TOTAL_ROWS,
                std::ptr::from_mut(&mut out).cast(),
            );
        }
        out
    }

    #[must_use]
    pub fn scrollback_rows(&self) -> usize {
        let mut out: usize = 0;
        // SAFETY: `out` matches `TERM_DATA_SCROLLBACK_ROWS` (`size_t*`).
        unsafe {
            let _ = ffi::ghostty_terminal_get(
                self.raw,
                TERM_DATA_SCROLLBACK_ROWS,
                std::ptr::from_mut(&mut out).cast(),
            );
        }
        out
    }

    /// Returns `(total_rows, viewport_top_offset, viewport_len)` from `libghostty-vt`.
    #[must_use]
    pub fn scrollbar(&self) -> (usize, usize, usize) {
        let mut sb = GhosttyTerminalScrollbar::default();
        // SAFETY: `sb` matches `TERM_DATA_SCROLLBAR` (`GhosttyTerminalScrollbar*`).
        unsafe {
            let _ = ffi::ghostty_terminal_get(
                self.raw,
                TERM_DATA_SCROLLBAR,
                std::ptr::from_mut(&mut sb).cast(),
            );
        }
        (sb.total as usize, sb.offset as usize, sb.len as usize)
    }

    /// Distance in rows between the viewport bottom and the live active screen bottom.
    #[must_use]
    pub fn viewport_offset(&self) -> usize {
        let (total, top, len) = self.scrollbar();
        total.saturating_sub(top.saturating_add(len))
    }

    #[must_use]
    pub fn is_viewport_active(&self) -> bool {
        let mut out = true;
        // SAFETY: `out` matches `TERM_DATA_VIEWPORT_ACTIVE` (`bool*`).
        unsafe {
            let _ = ffi::ghostty_terminal_get(
                self.raw,
                TERM_DATA_VIEWPORT_ACTIVE,
                std::ptr::from_mut(&mut out).cast(),
            );
        }
        out
    }

    #[must_use]
    pub fn cursor_x(&self) -> usize {
        let mut out: u16 = 0;
        // SAFETY: `out` matches `TERM_DATA_CURSOR_X` (`uint16_t*`).
        unsafe {
            let _ = ffi::ghostty_terminal_get(
                self.raw,
                TERM_DATA_CURSOR_X,
                std::ptr::from_mut(&mut out).cast(),
            );
        }
        usize::from(out)
    }

    #[must_use]
    pub fn cursor_y(&self) -> usize {
        let mut out: u16 = 0;
        // SAFETY: `out` matches `TERM_DATA_CURSOR_Y` (`uint16_t*`).
        unsafe {
            let _ = ffi::ghostty_terminal_get(
                self.raw,
                TERM_DATA_CURSOR_Y,
                std::ptr::from_mut(&mut out).cast(),
            );
        }
        usize::from(out)
    }

    #[must_use]
    pub fn is_cursor_visible(&self) -> bool {
        let mut out = true;
        // SAFETY: `out` matches `TERM_DATA_CURSOR_VISIBLE` (`bool*`).
        unsafe {
            let _ = ffi::ghostty_terminal_get(
                self.raw,
                TERM_DATA_CURSOR_VISIBLE,
                std::ptr::from_mut(&mut out).cast(),
            );
        }
        out
    }

    #[must_use]
    pub fn is_alt_screen(&self) -> bool {
        let mut screen: c_int = 0;
        // SAFETY: `screen` matches `TERM_DATA_ACTIVE_SCREEN` (`GhosttyTerminalScreen*`).
        unsafe {
            let _ = ffi::ghostty_terminal_get(
                self.raw,
                TERM_DATA_ACTIVE_SCREEN,
                std::ptr::from_mut(&mut screen).cast(),
            );
        }
        screen == SCREEN_ALTERNATE
    }

    #[must_use]
    pub fn mode(&self, mode: GhosttyMode) -> bool {
        let mut cfg = GhosttyTerminalModeConfig { mode, value: false };
        // SAFETY: `cfg` matches `TERM_DATA_MODE` (`GhosttyTerminalModeConfig*`).
        let res = unsafe {
            ffi::ghostty_terminal_get(
                self.raw,
                TERM_DATA_MODE,
                std::ptr::from_mut(&mut cfg).cast(),
            )
        };
        res == GHOSTTY_SUCCESS && cfg.value
    }

    #[must_use]
    pub fn bracketed_paste(&self) -> bool {
        self.mode(MODE_BRACKETED_PASTE)
    }

    #[must_use]
    pub fn focus_reporting(&self) -> bool {
        self.mode(MODE_FOCUS_EVENT)
    }

    #[must_use]
    pub fn application_cursor(&self) -> bool {
        self.mode(MODE_CURSOR_KEYS)
    }

    #[must_use]
    pub fn alternate_scroll(&self) -> bool {
        self.mode(MODE_MOUSE_ALT_SCROLL)
    }

    #[must_use]
    pub fn in_band_resize(&self) -> bool {
        self.mode(MODE_IN_BAND_SIZE_REPORTS)
    }

    #[must_use]
    pub fn kitty_keyboard_flags(&self) -> u8 {
        let mut flags: u8 = 0;
        // SAFETY: `flags` matches `TERM_DATA_KITTY_KEYBOARD_FLAGS` (`uint8_t*`).
        unsafe {
            let _ = ffi::ghostty_terminal_get(
                self.raw,
                TERM_DATA_KITTY_KEYBOARD_FLAGS,
                std::ptr::from_mut(&mut flags).cast(),
            );
        }
        flags
    }

    #[must_use]
    pub fn is_mouse_tracking(&self) -> bool {
        let mut out = false;
        // SAFETY: `out` matches `TERM_DATA_MOUSE_TRACKING` (`bool*`).
        unsafe {
            let _ = ffi::ghostty_terminal_get(
                self.raw,
                TERM_DATA_MOUSE_TRACKING,
                std::ptr::from_mut(&mut out).cast(),
            );
        }
        out
    }

    #[must_use]
    pub fn mouse_tracking(&self) -> MouseTracking {
        if self.mode(MODE_MOUSE_ANY) {
            return MouseTracking::Motion;
        }
        if self.mode(MODE_MOUSE_BUTTON) {
            return MouseTracking::Drag;
        }
        if self.mode(MODE_MOUSE_NORMAL) || self.mode(MODE_MOUSE_X10) {
            return MouseTracking::Click;
        }
        MouseTracking::Disabled
    }

    #[must_use]
    pub fn mouse_encoding(&self) -> MouseEncoding {
        if self.mode(MODE_MOUSE_SGR) {
            return MouseEncoding::Sgr;
        }
        if self.mode(MODE_MOUSE_URXVT) {
            return MouseEncoding::Urxvt;
        }
        if self.mode(MODE_MOUSE_UTF8) {
            return MouseEncoding::Utf8;
        }
        MouseEncoding::X10
    }

    #[must_use]
    pub fn title(&self) -> String {
        self.read_string_data(TERM_DATA_TITLE)
    }

    #[must_use]
    pub fn pwd(&self) -> String {
        self.read_string_data(TERM_DATA_PWD)
    }

    fn read_string_data(&self, key: c_int) -> String {
        let mut gs = GhosttyString {
            ptr: std::ptr::null(),
            len: 0,
        };
        // SAFETY: `gs` matches `GhosttyString*` for `TERM_DATA_TITLE` / `TERM_DATA_PWD`.
        let res =
            unsafe { ffi::ghostty_terminal_get(self.raw, key, std::ptr::from_mut(&mut gs).cast()) };
        if res != GHOSTTY_SUCCESS || gs.ptr.is_null() || gs.len == 0 {
            return String::new();
        }
        // SAFETY: returned borrowed slice is valid until the next mutating call on `self.raw`.
        let bytes = unsafe { std::slice::from_raw_parts(gs.ptr, gs.len) };
        String::from_utf8_lossy(bytes).into_owned()
    }

    /// Reads the OSC 8 hyperlink URI at a viewport coordinate `(row, col)`, if any.
    #[must_use]
    pub fn hyperlink_at_viewport(&self, row: usize, col: usize) -> Option<String> {
        let mut grid_ref = GhosttyGridRef::default();
        let point = GhosttyPoint {
            tag: POINT_VIEWPORT,
            value: GhosttyPointValue {
                coordinate: GhosttyPointCoordinate {
                    x: u16::try_from(col).ok()?,
                    y: u32::try_from(row).ok()?,
                },
            },
        };
        // SAFETY: `self.raw` is valid and `grid_ref` is initialized output storage.
        let res = unsafe { ffi::ghostty_terminal_grid_ref(self.raw, point, &mut grid_ref) };
        if res != GHOSTTY_SUCCESS {
            return None;
        }
        let mut cell: GhosttyCell = 0;
        let mut has_link = false;
        // SAFETY: `grid_ref` came from `ghostty_terminal_grid_ref` on `self.raw`.
        unsafe {
            if ffi::ghostty_grid_ref_cell(&grid_ref, &mut cell) != GHOSTTY_SUCCESS {
                return None;
            }
            if ffi::ghostty_cell_get(
                cell,
                CELL_DATA_HAS_HYPERLINK,
                std::ptr::from_mut(&mut has_link).cast(),
            ) != GHOSTTY_SUCCESS
                || !has_link
            {
                return None;
            }
        }
        read_grid_ref_uri(&grid_ref)
    }

    /// Reads the OSC 8 hyperlink span `(start_col, end_col, uri)` at viewport `(row, col)`.
    #[must_use]
    pub fn hyperlink_span_at_viewport(
        &self,
        row: usize,
        col: usize,
    ) -> Option<(usize, usize, String)> {
        let uri = self.hyperlink_at_viewport(row, col)?;
        let cols = self.cols();
        let mut start = col;
        while start > 0 && self.hyperlink_at_viewport(row, start - 1).as_deref() == Some(&uri) {
            start -= 1;
        }
        let mut end = col;
        while end + 1 < cols && self.hyperlink_at_viewport(row, end + 1).as_deref() == Some(&uri) {
            end += 1;
        }
        Some((start, end, uri))
    }

    /// Reads text cells and wrap flag for one row in `point_tag` coordinates (`POINT_VIEWPORT` or `POINT_SCREEN`).
    #[must_use]
    fn row_cells_in_space(&self, point_tag: c_int, row: usize) -> Option<(Vec<VtTextCell>, bool)> {
        let cols = self.cols();
        let y = u32::try_from(row).ok()?;
        let mut cells = Vec::with_capacity(cols);
        let mut wrapped = false;
        for col in 0..cols {
            let mut grid_ref = GhosttyGridRef::default();
            let point = GhosttyPoint {
                tag: point_tag,
                value: GhosttyPointValue {
                    coordinate: GhosttyPointCoordinate { x: col as u16, y },
                },
            };
            // SAFETY: `self.raw` is live and `grid_ref` is stack output storage.
            if unsafe { ffi::ghostty_terminal_grid_ref(self.raw, point, &mut grid_ref) }
                != GHOSTTY_SUCCESS
            {
                return None;
            }
            if col == 0 {
                wrapped = read_grid_ref_row_wrapped(&grid_ref);
            }
            cells.push(read_grid_ref_text_cell(&grid_ref));
        }
        Some((cells, wrapped))
    }

    /// Reads text cells and wrap flag for a visible viewport row (`0..rows`).
    #[must_use]
    pub fn viewport_row_cells(&self, row: usize) -> Option<(Vec<VtTextCell>, bool)> {
        self.row_cells_in_space(POINT_VIEWPORT, row)
    }

    /// Reads text cells and wrap flag for an absolute screen row (`0..total_rows`).
    #[must_use]
    pub fn screen_row_cells(&self, abs_line: usize) -> Option<(Vec<VtTextCell>, bool)> {
        self.row_cells_in_space(POINT_SCREEN, abs_line)
    }

    /// Extracts plain text across all currently visible viewport rows.
    #[must_use]
    pub fn extract_visible_text(&self) -> String {
        let rows = self.rows();
        let mut out = String::new();
        for r in 0..rows {
            let Some((cells, wrapped)) = self.viewport_row_cells(r) else {
                break;
            };
            append_text_cells_trimmed(&cells, wrapped, r + 1 < rows, &mut out);
        }
        out
    }

    /// Extracts plain text across scrollback history plus visible screen rows.
    #[must_use]
    pub fn extract_scrollback_text(&self) -> String {
        let total = self.total_rows();
        let mut out = String::new();
        for abs_line in 0..total {
            let Some((cells, wrapped)) = self.screen_row_cells(abs_line) else {
                break;
            };
            append_text_cells_trimmed(&cells, wrapped, abs_line + 1 < total, &mut out);
        }
        out
    }

    /// Reads plain text of a single screen-space line (`0` = oldest scrollback row).
    #[must_use]
    pub fn screen_row_text(&self, abs_line: usize) -> Option<(String, bool)> {
        let (cells, wrapped) = self.screen_row_cells(abs_line)?;
        let mut out = String::with_capacity(cells.len());
        append_text_cells_range(&cells, 0, cells.len(), &mut out);
        Some((out, wrapped))
    }

    /// Looks up a Kitty Graphics image stored inside `libghostty-vt` by `image_id`.
    #[must_use]
    pub fn kitty_image(&self, image_id: u32) -> Option<VtImageRef<'_>> {
        let mut graphics: GhosttyKittyGraphics = std::ptr::null_mut();
        // SAFETY: `graphics` matches `TERM_DATA_KITTY_GRAPHICS` (`GhosttyKittyGraphics*`).
        let res = unsafe {
            ffi::ghostty_terminal_get(
                self.raw,
                TERM_DATA_KITTY_GRAPHICS,
                std::ptr::from_mut(&mut graphics).cast(),
            )
        };
        if res != GHOSTTY_SUCCESS || graphics.is_null() {
            return None;
        }
        // SAFETY: `graphics` is borrowed from `self.raw` while `&self` is held.
        let img = unsafe { ffi::ghostty_kitty_graphics_image(graphics, image_id) };
        if img.is_null() {
            return None;
        }
        read_kitty_image_ref(img)
    }

    /// Updates `RenderState` from `self.raw` and extracts a complete [`VtRenderFrame`].
    pub fn snapshot_frame(&mut self) -> VtRenderFrame {
        // SAFETY: `self.render_state` and `self.raw` are live owned handles.
        unsafe {
            let _ = ffi::ghostty_render_state_update(self.render_state, self.raw);
        }

        let (cols, rows, colors, cursor) = self.read_render_header();
        let lines = self.read_render_rows(cols, &colors);
        let images = self.read_render_images();

        // SAFETY: mark render state clean after capturing the full frame.
        unsafe {
            let _ = ffi::ghostty_render_state_clean(self.render_state);
        }

        VtRenderFrame {
            cols,
            rows,
            colors,
            cursor,
            lines,
            images,
        }
    }

    fn read_render_header(&self) -> (usize, usize, VtRenderColors, VtRenderCursor) {
        let mut cols: u16 = 0;
        let mut rows: u16 = 0;
        let mut raw_colors = GhosttyRenderStateColors::default();
        let mut raw_cursor = GhosttyRenderStateCursor::default();
        // SAFETY: each out pointer matches its documented `GhosttyRenderStateData` type,
        // and sized structs have `.size = size_of::<T>()` initialized via `Default`.
        unsafe {
            let _ = ffi::ghostty_render_state_get(
                self.render_state,
                RS_DATA_COLS,
                std::ptr::from_mut(&mut cols).cast(),
            );
            let _ = ffi::ghostty_render_state_get(
                self.render_state,
                RS_DATA_ROWS,
                std::ptr::from_mut(&mut rows).cast(),
            );
            let _ = ffi::ghostty_render_state_get(
                self.render_state,
                RS_DATA_COLORS,
                std::ptr::from_mut(&mut raw_colors).cast(),
            );
            let _ = ffi::ghostty_render_state_get(
                self.render_state,
                RS_DATA_CURSOR,
                std::ptr::from_mut(&mut raw_cursor).cast(),
            );
        }

        let mut palette = [Rgb::new(0, 0, 0); 256];
        for (dst, src) in palette.iter_mut().zip(raw_colors.palette.iter()) {
            *dst = from_ghostty_rgb(*src);
        }
        let colors = VtRenderColors {
            foreground: from_ghostty_rgb(raw_colors.foreground),
            background: from_ghostty_rgb(raw_colors.background),
            palette,
        };
        let shape = match raw_cursor.visual_style {
            CURSOR_STYLE_BAR => CursorShape::Beam,
            CURSOR_STYLE_UNDERLINE => CursorShape::Underline,
            CURSOR_STYLE_BLOCK | CURSOR_STYLE_BLOCK_HOLLOW => CursorShape::Block,
            _ => CursorShape::Block,
        };
        let cursor = VtRenderCursor {
            visible: raw_cursor.visible,
            viewport_pos: raw_cursor.viewport_has_value.then_some((
                usize::from(raw_cursor.viewport_y),
                usize::from(raw_cursor.viewport_x),
            )),
            wide_tail: raw_cursor.wide_tail,
            shape,
        };
        (usize::from(cols), usize::from(rows), colors, cursor)
    }

    fn read_render_rows(&mut self, cols: usize, colors: &VtRenderColors) -> Vec<VtRenderRow> {
        // SAFETY: binds `self.row_iter` to the current `self.render_state` snapshot.
        let res = unsafe {
            ffi::ghostty_render_state_get(
                self.render_state,
                RS_DATA_ROW_ITERATOR,
                std::ptr::from_mut(&mut self.row_iter).cast(),
            )
        };
        if res != GHOSTTY_SUCCESS {
            return Vec::new();
        }
        let mut lines = Vec::new();
        // SAFETY: `self.row_iter` was bound above and stays live for this loop.
        while unsafe { ffi::ghostty_render_state_row_iterator_next(self.row_iter) } {
            let wrapped = read_row_iter_wrapped(self.row_iter);
            let cells = self.read_current_row_cells(cols, colors);
            lines.push(VtRenderRow { cells, wrapped });
        }
        lines
    }

    fn read_current_row_cells(
        &mut self,
        cols: usize,
        colors: &VtRenderColors,
    ) -> Vec<VtRenderCell> {
        // SAFETY: binds `self.cell_iter` to the current row in `self.row_iter`.
        let res = unsafe {
            ffi::ghostty_render_state_row_get(
                self.row_iter,
                RS_ROW_DATA_CELLS,
                std::ptr::from_mut(&mut self.cell_iter).cast(),
            )
        };
        if res != GHOSTTY_SUCCESS {
            return Vec::new();
        }
        let mut cells = Vec::with_capacity(cols);
        // SAFETY: `self.cell_iter` is valid for the current row.
        while unsafe { ffi::ghostty_render_state_row_cells_next(self.cell_iter) } {
            cells.push(read_render_cell(self.cell_iter, colors));
        }
        cells
    }

    fn read_render_images(&mut self) -> Vec<VtImagePlacement> {
        // SAFETY: binds `self.img_iter` to `self.render_state`.
        let res = unsafe {
            ffi::ghostty_render_state_get(
                self.render_state,
                RS_DATA_IMAGE_ITERATOR,
                std::ptr::from_mut(&mut self.img_iter).cast(),
            )
        };
        if res != GHOSTTY_SUCCESS {
            return Vec::new();
        }
        let mut images = Vec::new();
        // SAFETY: `self.img_iter` is live for this loop.
        while unsafe { ffi::ghostty_render_state_image_iterator_next(self.img_iter) } {
            images.push(read_image_placement(self.img_iter));
        }
        images
    }
}

impl Drop for VtTerminal {
    fn drop(&mut self) {
        // SAFETY: free all child iterators and render state before the terminal itself;
        // `self.effects` stays alive until after `ghostty_terminal_free`.
        unsafe {
            cleanup_partial_handles(
                self.raw,
                self.render_state,
                self.row_iter,
                self.cell_iter,
                self.img_iter,
            );
        }
    }
}

unsafe fn cleanup_partial_handles(
    term: GhosttyTerminal,
    rs: GhosttyRenderState,
    row_iter: GhosttyRenderStateRowIterator,
    cell_iter: GhosttyRenderStateRowCells,
    img_iter: GhosttyRenderStateImageIterator,
) {
    // SAFETY: each handle is either null or owned by `VtTerminal` and freed once.
    unsafe {
        if !img_iter.is_null() {
            ffi::ghostty_render_state_image_iterator_free(img_iter);
        }
        if !cell_iter.is_null() {
            ffi::ghostty_render_state_row_cells_free(cell_iter);
        }
        if !row_iter.is_null() {
            ffi::ghostty_render_state_row_iterator_free(row_iter);
        }
        if !rs.is_null() {
            ffi::ghostty_render_state_free(rs);
        }
        if !term.is_null() {
            ffi::ghostty_terminal_free(term);
        }
    }
}

#[inline]
const fn to_ghostty_rgb(c: Rgb) -> GhosttyColorRgb {
    GhosttyColorRgb {
        r: c.r,
        g: c.g,
        b: c.b,
    }
}

#[inline]
const fn from_ghostty_rgb(c: GhosttyColorRgb) -> Rgb {
    Rgb::new(c.r, c.g, c.b)
}

fn read_row_iter_wrapped(row_iter: GhosttyRenderStateRowIterator) -> bool {
    let mut raw_row: GhosttyRow = 0;
    let mut wrapped = false;
    // SAFETY: `row_iter` is positioned on a valid row.
    unsafe {
        if ffi::ghostty_render_state_row_get(
            row_iter,
            RS_ROW_DATA_RAW,
            std::ptr::from_mut(&mut raw_row).cast(),
        ) == GHOSTTY_SUCCESS
        {
            let _ = ffi::ghostty_row_get(
                raw_row,
                ROW_DATA_WRAP,
                std::ptr::from_mut(&mut wrapped).cast(),
            );
        }
    }
    wrapped
}

fn read_cell_graphemes(cell_iter: GhosttyRenderStateRowCells) -> (char, Option<String>) {
    let mut stack = [0u32; 16];
    let mut buf = GhosttyCodepointBuffer {
        ptr: stack.as_mut_ptr(),
        cap: stack.len(),
        len: 0,
    };
    // SAFETY: `buf.ptr` points to `buf.cap` writable `u32` elements.
    let res = unsafe {
        ffi::ghostty_render_state_row_cells_get(
            cell_iter,
            RS_CELL_DATA_GRAPHEMES_BUF,
            std::ptr::from_mut(&mut buf).cast(),
        )
    };
    if res == GHOSTTY_SUCCESS {
        return codepoints_to_cell_text(&stack[..buf.len.min(stack.len())]);
    }
    if res == GHOSTTY_OUT_OF_SPACE && buf.len > 0 {
        let mut heap = vec![0u32; buf.len];
        let mut heap_buf = GhosttyCodepointBuffer {
            ptr: heap.as_mut_ptr(),
            cap: heap.len(),
            len: 0,
        };
        // SAFETY: `heap_buf.ptr` points to `heap_buf.cap` writable `u32` elements.
        let res2 = unsafe {
            ffi::ghostty_render_state_row_cells_get(
                cell_iter,
                RS_CELL_DATA_GRAPHEMES_BUF,
                std::ptr::from_mut(&mut heap_buf).cast(),
            )
        };
        if res2 == GHOSTTY_SUCCESS {
            return codepoints_to_cell_text(&heap[..heap_buf.len.min(heap.len())]);
        }
    }
    (' ', None)
}

fn codepoints_to_cell_text(cps: &[u32]) -> (char, Option<String>) {
    let Some(&first) = cps.first() else {
        return (' ', None);
    };
    let base = char::from_u32(first).filter(|&c| c != '\0').unwrap_or(' ');
    if cps.len() <= 1 {
        return (base, None);
    }
    let cluster: String = cps
        .iter()
        .filter_map(|&cp| char::from_u32(cp).filter(|&c| c != '\0'))
        .collect();
    if cluster.chars().count() > 1 {
        (base, Some(cluster))
    } else {
        (base, None)
    }
}

fn style_flags_to_cell_flags(style: &GhosttyStyle, wide: c_int) -> CellFlags {
    let mut flags = CellFlags::empty();
    let f = style.flags;
    if (f & STYLE_FLAG_BOLD) != 0 {
        flags |= CellFlags::BOLD;
    }
    if (f & STYLE_FLAG_ITALIC) != 0 {
        flags |= CellFlags::ITALIC;
    }
    if (f & STYLE_FLAG_FAINT) != 0 {
        flags |= CellFlags::DIM;
    }
    if (f & STYLE_FLAG_INVERSE) != 0 {
        flags |= CellFlags::REVERSE;
    }
    if (f & STYLE_FLAG_INVISIBLE) != 0 {
        flags |= CellFlags::HIDDEN;
    }
    if (f & STYLE_FLAG_STRIKETHROUGH) != 0 {
        flags |= CellFlags::STRIKETHROUGH;
    }
    let ul = (f & STYLE_UNDERLINE_MASK) >> STYLE_UNDERLINE_SHIFT;
    if ul != SGR_UNDERLINE_NONE {
        flags |= CellFlags::UNDERLINE;
        match ul {
            SGR_UNDERLINE_DOUBLE => flags |= CellFlags::UNDERLINE_DOUBLE,
            SGR_UNDERLINE_CURLY => flags |= CellFlags::UNDERLINE_CURLY,
            SGR_UNDERLINE_DOTTED => flags |= CellFlags::UNDERLINE_DOTTED,
            SGR_UNDERLINE_DASHED => flags |= CellFlags::UNDERLINE_DASHED,
            _ => {}
        }
    }
    match wide {
        CELL_WIDE_WIDE => flags |= CellFlags::WIDE_CHAR,
        CELL_WIDE_SPACER_TAIL => flags |= CellFlags::WIDE_CHAR_SPACER,
        CELL_WIDE_SPACER_HEAD => flags |= CellFlags::WRAP_SPACER,
        _ => {}
    }
    flags
}

fn resolve_style_color(sc: &ffi::GhosttyStyleColor, palette: &[Rgb; 256]) -> Option<Rgb> {
    match sc.tag {
        STYLE_COLOR_PALETTE => {
            // SAFETY: `tag == STYLE_COLOR_PALETTE` guarantees `value.palette` is active.
            let idx = unsafe { sc.value.palette };
            Some(palette[usize::from(idx)])
        }
        STYLE_COLOR_RGB => {
            // SAFETY: `tag == STYLE_COLOR_RGB` guarantees `value.rgb` is active.
            Some(from_ghostty_rgb(unsafe { sc.value.rgb }))
        }
        _ => None,
    }
}

fn read_render_cell(
    cell_iter: GhosttyRenderStateRowCells,
    colors: &VtRenderColors,
) -> VtRenderCell {
    let mut raw_cell: GhosttyCell = 0;
    let mut style = GhosttyStyle::default();
    let mut fg_raw = GhosttyColorRgb::default();
    let mut bg_raw = GhosttyColorRgb::default();
    let mut wide: c_int = 0;
    let mut has_hyperlink = false;

    // SAFETY: `cell_iter` is positioned on a valid cell; out pointers match documented types.
    let (fg_res, bg_res) = unsafe {
        let _ = ffi::ghostty_render_state_row_cells_get(
            cell_iter,
            RS_CELL_DATA_RAW,
            std::ptr::from_mut(&mut raw_cell).cast(),
        );
        let _ = ffi::ghostty_render_state_row_cells_get(
            cell_iter,
            RS_CELL_DATA_STYLE,
            std::ptr::from_mut(&mut style).cast(),
        );
        let fg_res = ffi::ghostty_render_state_row_cells_get(
            cell_iter,
            RS_CELL_DATA_FG_COLOR,
            std::ptr::from_mut(&mut fg_raw).cast(),
        );
        let bg_res = ffi::ghostty_render_state_row_cells_get(
            cell_iter,
            RS_CELL_DATA_BG_COLOR,
            std::ptr::from_mut(&mut bg_raw).cast(),
        );
        let _ = ffi::ghostty_cell_get(
            raw_cell,
            CELL_DATA_WIDE,
            std::ptr::from_mut(&mut wide).cast(),
        );
        let _ = ffi::ghostty_cell_get(
            raw_cell,
            CELL_DATA_HAS_HYPERLINK,
            std::ptr::from_mut(&mut has_hyperlink).cast(),
        );
        (fg_res, bg_res)
    };

    let (c, cluster) = read_cell_graphemes(cell_iter);
    let fg = if fg_res == GHOSTTY_SUCCESS {
        from_ghostty_rgb(fg_raw)
    } else {
        colors.foreground
    };
    let bg = if bg_res == GHOSTTY_SUCCESS {
        from_ghostty_rgb(bg_raw)
    } else {
        colors.background
    };
    let underline_color = resolve_style_color(&style.underline_color, &colors.palette);
    let flags = style_flags_to_cell_flags(&style, wide);

    VtRenderCell {
        c,
        cluster,
        fg,
        bg,
        underline_color,
        flags,
        has_hyperlink,
    }
}

fn read_image_placement(img_iter: GhosttyRenderStateImageIterator) -> VtImagePlacement {
    let mut image_id = 0u32;
    let mut image_generation = 0u64;
    let mut layer_raw: c_int = IMAGE_LAYER_ABOVE_TEXT;
    let mut z = 0i32;
    let mut viewport_col = 0i32;
    let mut viewport_row = 0i32;
    let mut cell_offset_x = 0u32;
    let mut cell_offset_y = 0u32;
    let mut pixel_width = 0u32;
    let mut pixel_height = 0u32;
    let mut source_x = 0u32;
    let mut source_y = 0u32;
    let mut source_width = 0u32;
    let mut source_height = 0u32;

    // SAFETY: `img_iter` is positioned on a valid placement and every out pointer matches its key.
    unsafe {
        let _ = ffi::ghostty_render_state_image_get(
            img_iter,
            RS_IMG_DATA_IMAGE_ID,
            std::ptr::from_mut(&mut image_id).cast(),
        );
        let _ = ffi::ghostty_render_state_image_get(
            img_iter,
            RS_IMG_DATA_IMAGE_GENERATION,
            std::ptr::from_mut(&mut image_generation).cast(),
        );
        let _ = ffi::ghostty_render_state_image_get(
            img_iter,
            RS_IMG_DATA_LAYER,
            std::ptr::from_mut(&mut layer_raw).cast(),
        );
        let _ = ffi::ghostty_render_state_image_get(
            img_iter,
            RS_IMG_DATA_Z,
            std::ptr::from_mut(&mut z).cast(),
        );
        let _ = ffi::ghostty_render_state_image_get(
            img_iter,
            RS_IMG_DATA_VIEWPORT_COL,
            std::ptr::from_mut(&mut viewport_col).cast(),
        );
        let _ = ffi::ghostty_render_state_image_get(
            img_iter,
            RS_IMG_DATA_VIEWPORT_ROW,
            std::ptr::from_mut(&mut viewport_row).cast(),
        );
        let _ = ffi::ghostty_render_state_image_get(
            img_iter,
            RS_IMG_DATA_CELL_OFFSET_X,
            std::ptr::from_mut(&mut cell_offset_x).cast(),
        );
        let _ = ffi::ghostty_render_state_image_get(
            img_iter,
            RS_IMG_DATA_CELL_OFFSET_Y,
            std::ptr::from_mut(&mut cell_offset_y).cast(),
        );
        let _ = ffi::ghostty_render_state_image_get(
            img_iter,
            RS_IMG_DATA_PIXEL_WIDTH,
            std::ptr::from_mut(&mut pixel_width).cast(),
        );
        let _ = ffi::ghostty_render_state_image_get(
            img_iter,
            RS_IMG_DATA_PIXEL_HEIGHT,
            std::ptr::from_mut(&mut pixel_height).cast(),
        );
        let _ = ffi::ghostty_render_state_image_get(
            img_iter,
            RS_IMG_DATA_SOURCE_X,
            std::ptr::from_mut(&mut source_x).cast(),
        );
        let _ = ffi::ghostty_render_state_image_get(
            img_iter,
            RS_IMG_DATA_SOURCE_Y,
            std::ptr::from_mut(&mut source_y).cast(),
        );
        let _ = ffi::ghostty_render_state_image_get(
            img_iter,
            RS_IMG_DATA_SOURCE_WIDTH,
            std::ptr::from_mut(&mut source_width).cast(),
        );
        let _ = ffi::ghostty_render_state_image_get(
            img_iter,
            RS_IMG_DATA_SOURCE_HEIGHT,
            std::ptr::from_mut(&mut source_height).cast(),
        );
    }

    let layer = match layer_raw {
        IMAGE_LAYER_BELOW_BACKGROUND => VtImageLayer::BelowBackground,
        IMAGE_LAYER_BELOW_TEXT => VtImageLayer::BelowText,
        _ => VtImageLayer::AboveText,
    };

    VtImagePlacement {
        image_id,
        image_generation,
        layer,
        z,
        viewport_col,
        viewport_row,
        cell_offset_x,
        cell_offset_y,
        pixel_width,
        pixel_height,
        source_x,
        source_y,
        source_width,
        source_height,
    }
}

fn read_kitty_image_ref<'a>(img: GhosttyKittyGraphicsImage) -> Option<VtImageRef<'a>> {
    let mut width = 0u32;
    let mut height = 0u32;
    let mut format_raw: c_int = KITTY_IMAGE_FORMAT_RGBA;
    let mut generation = 0u64;
    let mut pixels_str = GhosttyString {
        ptr: std::ptr::null(),
        len: 0,
    };
    // SAFETY: `img` is borrowed from a live `VtTerminal` for lifetime `'a`.
    let ok = unsafe {
        ffi::ghostty_kitty_graphics_image_get(
            img,
            KITTY_IMG_DATA_WIDTH,
            std::ptr::from_mut(&mut width).cast(),
        ) == GHOSTTY_SUCCESS
            && ffi::ghostty_kitty_graphics_image_get(
                img,
                KITTY_IMG_DATA_HEIGHT,
                std::ptr::from_mut(&mut height).cast(),
            ) == GHOSTTY_SUCCESS
            && ffi::ghostty_kitty_graphics_image_get(
                img,
                KITTY_IMG_DATA_FORMAT,
                std::ptr::from_mut(&mut format_raw).cast(),
            ) == GHOSTTY_SUCCESS
            && ffi::ghostty_kitty_graphics_image_get(
                img,
                KITTY_IMG_DATA_GENERATION,
                std::ptr::from_mut(&mut generation).cast(),
            ) == GHOSTTY_SUCCESS
            && ffi::ghostty_kitty_graphics_image_get(
                img,
                KITTY_IMG_DATA_PIXELS,
                std::ptr::from_mut(&mut pixels_str).cast(),
            ) == GHOSTTY_SUCCESS
    };
    if !ok || pixels_str.ptr.is_null() {
        return None;
    }
    let format = match format_raw {
        KITTY_IMAGE_FORMAT_RGB => VtImageFormat::Rgb,
        KITTY_IMAGE_FORMAT_RGBA => VtImageFormat::Rgba,
        KITTY_IMAGE_FORMAT_GRAY_ALPHA => VtImageFormat::GrayAlpha,
        KITTY_IMAGE_FORMAT_GRAY => VtImageFormat::Gray,
        _ => return None,
    };
    // SAFETY: `pixels_str` borrows pixel storage owned by `VtTerminal` for `'a`.
    let pixels = unsafe { std::slice::from_raw_parts(pixels_str.ptr, pixels_str.len) };
    Some(VtImageRef {
        width,
        height,
        generation,
        format,
        pixels,
    })
}

fn read_grid_ref_uri(grid_ref: &GhosttyGridRef) -> Option<String> {
    let mut needed = 0usize;
    // SAFETY: probing required buffer size with null pointer and len 0.
    let res = unsafe {
        ffi::ghostty_grid_ref_hyperlink_uri(grid_ref, std::ptr::null_mut(), 0, &mut needed)
    };
    if (res != GHOSTTY_SUCCESS && res != GHOSTTY_OUT_OF_SPACE) || needed == 0 {
        return None;
    }
    let mut buf = vec![0u8; needed];
    let mut written = 0usize;
    // SAFETY: `buf` has `needed` writable bytes.
    let res2 = unsafe {
        ffi::ghostty_grid_ref_hyperlink_uri(grid_ref, buf.as_mut_ptr(), buf.len(), &mut written)
    };
    if res2 != GHOSTTY_SUCCESS || written == 0 {
        return None;
    }
    buf.truncate(written);
    String::from_utf8(buf).ok()
}

fn read_grid_ref_row_wrapped(grid_ref: &GhosttyGridRef) -> bool {
    let mut raw_row: GhosttyRow = 0;
    let mut wrapped = false;
    // SAFETY: `grid_ref` is valid.
    unsafe {
        if ffi::ghostty_grid_ref_row(grid_ref, &mut raw_row) == GHOSTTY_SUCCESS {
            let _ = ffi::ghostty_row_get(
                raw_row,
                ROW_DATA_WRAP,
                std::ptr::from_mut(&mut wrapped).cast(),
            );
        }
    }
    wrapped
}

/// Appends printable text from `cells[from..to]`, skipping wide/wrap spacers.
pub fn append_text_cells_range(cells: &[VtTextCell], from: usize, to: usize, out: &mut String) {
    let end = to.min(cells.len());
    for cell in &cells[from.min(end)..end] {
        if cell
            .flags
            .intersects(CellFlags::WIDE_CHAR_SPACER | CellFlags::WRAP_SPACER)
        {
            continue;
        }
        if let Some(cluster) = &cell.cluster {
            out.push_str(cluster);
        } else {
            out.push(cell.c);
        }
    }
}

fn append_text_cells_trimmed(
    cells: &[VtTextCell],
    wrapped: bool,
    has_next: bool,
    out: &mut String,
) {
    let mut line = String::with_capacity(cells.len());
    append_text_cells_range(cells, 0, cells.len(), &mut line);
    if !wrapped {
        let trimmed = line.trim_end_matches(' ').len();
        line.truncate(trimmed);
    }
    out.push_str(&line);
    if !wrapped && has_next {
        out.push('\n');
    }
}

fn read_grid_ref_text_cell(grid_ref: &GhosttyGridRef) -> VtTextCell {
    let mut cell: GhosttyCell = 0;
    let mut wide: c_int = 0;
    let mut style = GhosttyStyle::default();
    // SAFETY: `grid_ref` is valid.
    unsafe {
        if ffi::ghostty_grid_ref_cell(grid_ref, &mut cell) != GHOSTTY_SUCCESS {
            return VtTextCell {
                c: ' ',
                cluster: None,
                flags: CellFlags::empty(),
            };
        }
        let _ = ffi::ghostty_cell_get(cell, CELL_DATA_WIDE, std::ptr::from_mut(&mut wide).cast());
        let _ = ffi::ghostty_grid_ref_style(grid_ref, &mut style);
    }
    let flags = style_flags_to_cell_flags(&style, wide);
    let mut cps = [0u32; 16];
    let mut written = 0usize;
    // SAFETY: `cps` holds 16 writable `u32` slots.
    let res = unsafe {
        ffi::ghostty_grid_ref_graphemes(grid_ref, cps.as_mut_ptr(), cps.len(), &mut written)
    };
    let (c, cluster) = if res == GHOSTTY_SUCCESS && written > 0 {
        codepoints_to_cell_text(&cps[..written.min(cps.len())])
    } else {
        let mut cp = 0u32;
        // SAFETY: `cell` is valid.
        unsafe {
            let _ = ffi::ghostty_cell_get(
                cell,
                CELL_DATA_CODEPOINT,
                std::ptr::from_mut(&mut cp).cast(),
            );
        }
        (
            char::from_u32(cp).filter(|&ch| ch != '\0').unwrap_or(' '),
            None,
        )
    };
    VtTextCell { c, cluster, flags }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vt_parses_text_sgr_and_renders_snapshot() {
        let mut vt = VtTerminal::new(20, 4, 100).expect("create vt");
        vt.set_default_colors(Rgb::new(0xEE, 0xEE, 0xEE), Rgb::new(0x11, 0x11, 0x11));
        vt.vt_write(b"\x1b[1;38;2;255;0;0mHi\x1b[0m");

        let frame = vt.snapshot_frame();
        assert_eq!(frame.cols, 20);
        assert_eq!(frame.rows, 4);
        assert_eq!(frame.lines[0].cells[0].c, 'H');
        assert!(frame.lines[0].cells[0].flags.contains(CellFlags::BOLD));
        assert_eq!(frame.lines[0].cells[0].fg, Rgb::new(255, 0, 0));
        assert_eq!(frame.lines[0].cells[1].c, 'i');
    }

    #[test]
    fn vt_handles_title_bell_pty_queries_and_osc52() {
        let mut vt = VtTerminal::new(40, 10, 100).expect("create vt");
        // OSC 2 title, BEL, DECRQM query for wraparound mode 7, OSC 52 clipboard ("hello" = aGVsbG8=)
        vt.vt_write(b"\x1b]2;ftty-test\x07\x07\x1b[?7$p\x1b]52;c;aGVsbG8=\x07");

        assert!(vt.take_title_changed());
        assert_eq!(vt.title(), "ftty-test");
        assert!(vt.take_bell());
        let replies = vt.drain_pty_writes();
        assert!(!replies.is_empty(), "expected DECRQM PTY response");
        assert_eq!(vt.take_clipboard_write().as_deref(), Some("hello"));
    }

    #[test]
    fn vt_reflows_and_scrolls_history() {
        let mut vt = VtTerminal::new(10, 2, 100).expect("create vt");
        vt.vt_write(b"line1\r\nline2\r\nline3\r\nline4");
        assert!(vt.scrollback_rows() >= 2);
        assert!(vt.is_viewport_active());

        vt.scroll_viewport_delta(-2);
        assert!(!vt.is_viewport_active());
        assert!(vt.viewport_offset() > 0);

        vt.scroll_viewport_bottom();
        assert!(vt.is_viewport_active());
        assert_eq!(vt.viewport_offset(), 0);
    }

    #[test]
    fn vt_decodes_kitty_rgba_image_and_emits_render_placement() {
        let mut vt = VtTerminal::new(10, 4, 100).expect("create vt");
        vt.resize(10, 4, 8, 16);
        // Transmit & display 1x1 red RGBA pixel (base64 of [255, 0, 0, 255] = "/wAA/w==")
        vt.vt_write(b"\x1b_Ga=T,f=32,s=1,v=1,i=7,c=2,r=1;/wAA/w==\x1b\\");

        let frame = vt.snapshot_frame();
        assert_eq!(frame.images.len(), 1);
        assert_eq!(frame.images[0].image_id, 7);
        assert_eq!(frame.images[0].pixel_width, 16);
        assert_eq!(frame.images[0].pixel_height, 16);

        let img = vt.kitty_image(7).expect("stored kitty image");
        assert_eq!(img.width, 1);
        assert_eq!(img.height, 1);
        assert_eq!(img.format, VtImageFormat::Rgba);
        assert_eq!(img.pixels, &[255, 0, 0, 255]);
    }
}
