//! Audited C ABI declarations for `libghostty-vt` (`>= 1.0.0`, tested against `1.1.0`).
//!
//! Linked statically from the prebuilt archive (`target/vendor/libghostty-vt/lib/libghostty-vt.a`
//! or `GHOSTTY_VT_LIB_DIR`) or dynamically from system `libghostty-vt` via `pkg-config`.

// Removed once `session.rs`, `render/`, and `event_loop.rs` switch over to `vt`.
#![allow(dead_code)]

use std::ffi::{c_int, c_void};

pub type GhosttyResult = c_int;
pub const GHOSTTY_SUCCESS: GhosttyResult = 0;
pub const GHOSTTY_OUT_OF_SPACE: GhosttyResult = -3;
pub const GHOSTTY_NO_VALUE: GhosttyResult = -4;

pub type GhosttyTerminal = *mut c_void;
pub type GhosttyRenderState = *mut c_void;
pub type GhosttyRenderStateRowIterator = *mut c_void;
pub type GhosttyRenderStateRowCells = *mut c_void;
pub type GhosttyRenderStateImageIterator = *mut c_void;
pub type GhosttyKittyGraphics = *mut c_void;
pub type GhosttyKittyGraphicsImage = *const c_void;
pub type GhosttyAllocatorPtr = *const c_void;

pub type GhosttyCell = u64;
pub type GhosttyRow = u64;
pub type GhosttyMode = u16;

#[inline]
pub const fn ghostty_mode_new(value: u16, ansi: bool) -> GhosttyMode {
    (value & 0x7FFF) | ((ansi as u16) << 15)
}

// DEC private modes (ansi = false)
pub const MODE_CURSOR_KEYS: GhosttyMode = ghostty_mode_new(1, false);
pub const MODE_MOUSE_X10: GhosttyMode = ghostty_mode_new(9, false);
pub const MODE_CURSOR_VISIBLE: GhosttyMode = ghostty_mode_new(25, false);
pub const MODE_MOUSE_NORMAL: GhosttyMode = ghostty_mode_new(1000, false);
pub const MODE_MOUSE_BUTTON: GhosttyMode = ghostty_mode_new(1002, false);
pub const MODE_MOUSE_ANY: GhosttyMode = ghostty_mode_new(1003, false);
pub const MODE_FOCUS_EVENT: GhosttyMode = ghostty_mode_new(1004, false);
pub const MODE_MOUSE_UTF8: GhosttyMode = ghostty_mode_new(1005, false);
pub const MODE_MOUSE_SGR: GhosttyMode = ghostty_mode_new(1006, false);
pub const MODE_MOUSE_ALT_SCROLL: GhosttyMode = ghostty_mode_new(1007, false);
pub const MODE_MOUSE_URXVT: GhosttyMode = ghostty_mode_new(1015, false);
pub const MODE_BRACKETED_PASTE: GhosttyMode = ghostty_mode_new(2004, false);
pub const MODE_SYNCHRONIZED_OUTPUT: GhosttyMode = ghostty_mode_new(2026, false);
pub const MODE_IN_BAND_SIZE_REPORTS: GhosttyMode = ghostty_mode_new(2048, false);

// Cursor styles (GhosttyCursorStyle)
pub const CURSOR_STYLE_BAR: c_int = 0;
pub const CURSOR_STYLE_BLOCK: c_int = 1;
pub const CURSOR_STYLE_UNDERLINE: c_int = 2;
pub const CURSOR_STYLE_BLOCK_HOLLOW: c_int = 3;

// Image layers (GhosttyImageLayer)
pub const IMAGE_LAYER_BELOW_BACKGROUND: c_int = 0;
pub const IMAGE_LAYER_BELOW_TEXT: c_int = 1;
pub const IMAGE_LAYER_ABOVE_TEXT: c_int = 2;

// Kitty image formats (GhosttyKittyImageFormat)
pub const KITTY_IMAGE_FORMAT_RGB: c_int = 0;
pub const KITTY_IMAGE_FORMAT_RGBA: c_int = 1;
pub const KITTY_IMAGE_FORMAT_PNG: c_int = 2;
pub const KITTY_IMAGE_FORMAT_GRAY_ALPHA: c_int = 3;
pub const KITTY_IMAGE_FORMAT_GRAY: c_int = 4;

// Sys options (GhosttySysOption)
pub const SYS_OPT_DECODE_PNG: c_int = 2;

// Terminal options (GhosttyTerminalOption)
pub const TERM_OPT_USERDATA: c_int = 1;
pub const TERM_OPT_WRITE_PTY: c_int = 2;
pub const TERM_OPT_BELL: c_int = 3;
pub const TERM_OPT_TITLE_CHANGED: c_int = 6;
pub const TERM_OPT_COLOR_FOREGROUND: c_int = 12;
pub const TERM_OPT_COLOR_BACKGROUND: c_int = 13;
pub const TERM_OPT_COLOR_CURSOR: c_int = 14;
pub const TERM_OPT_COLOR_PALETTE: c_int = 15;
pub const TERM_OPT_KITTY_IMAGE_STORAGE_LIMIT: c_int = 16;
pub const TERM_OPT_KITTY_IMAGE_MEDIUM_FILE: c_int = 17;
pub const TERM_OPT_KITTY_IMAGE_MEDIUM_TEMP_FILE: c_int = 18;
pub const TERM_OPT_KITTY_IMAGE_MEDIUM_SHARED_MEM: c_int = 19;
pub const TERM_OPT_DEFAULT_CURSOR_STYLE: c_int = 23;
pub const TERM_OPT_CLIPBOARD_WRITE: c_int = 27;
pub const TERM_OPT_SCROLLBACK_MAX_LINES: c_int = 29;
pub const TERM_OPT_MODE: c_int = 35;
pub const TERM_OPT_RENDER_HOLD: c_int = 42;

// Terminal data keys (GhosttyTerminalData)
pub const TERM_DATA_COLS: c_int = 1;
pub const TERM_DATA_ROWS: c_int = 2;
pub const TERM_DATA_CURSOR_X: c_int = 3;
pub const TERM_DATA_CURSOR_Y: c_int = 4;
pub const TERM_DATA_ACTIVE_SCREEN: c_int = 6;
pub const TERM_DATA_CURSOR_VISIBLE: c_int = 7;
pub const TERM_DATA_KITTY_KEYBOARD_FLAGS: c_int = 8;
pub const TERM_DATA_SCROLLBAR: c_int = 9;
pub const TERM_DATA_MOUSE_TRACKING: c_int = 11;
pub const TERM_DATA_TITLE: c_int = 12;
pub const TERM_DATA_PWD: c_int = 13;
pub const TERM_DATA_TOTAL_ROWS: c_int = 14;
pub const TERM_DATA_SCROLLBACK_ROWS: c_int = 15;
pub const TERM_DATA_KITTY_GRAPHICS: c_int = 30;
pub const TERM_DATA_VIEWPORT_ACTIVE: c_int = 32;
pub const TERM_DATA_MODE: c_int = 37;

// Active screen enum (GhosttyTerminalScreen)
pub const SCREEN_PRIMARY: c_int = 0;
pub const SCREEN_ALTERNATE: c_int = 1;

// Scroll viewport tags (GhosttyTerminalScrollViewportTag)
pub const SCROLL_TOP: c_int = 0;
pub const SCROLL_BOTTOM: c_int = 1;
pub const SCROLL_DELTA: c_int = 2;

// Point tags (GhosttyPointTag)
pub const POINT_ACTIVE: c_int = 0;
pub const POINT_VIEWPORT: c_int = 1;
pub const POINT_SCREEN: c_int = 2;

// Cell data keys (GhosttyCellData)
pub const CELL_DATA_CODEPOINT: c_int = 1;
pub const CELL_DATA_WIDE: c_int = 3;
pub const CELL_DATA_HAS_HYPERLINK: c_int = 7;

// Cell wide enum (GhosttyCellWide)
pub const CELL_WIDE_NARROW: c_int = 0;
pub const CELL_WIDE_WIDE: c_int = 1;
pub const CELL_WIDE_SPACER_TAIL: c_int = 2;
pub const CELL_WIDE_SPACER_HEAD: c_int = 3;

// Row data keys (GhosttyRowData)
pub const ROW_DATA_WRAP: c_int = 1;

// Render state data keys (GhosttyRenderStateData)
pub const RS_DATA_COLS: c_int = 1;
pub const RS_DATA_ROWS: c_int = 2;
pub const RS_DATA_ROW_ITERATOR: c_int = 4;
pub const RS_DATA_CURSOR: c_int = 18;
pub const RS_DATA_COLORS: c_int = 19;
pub const RS_DATA_IMAGE_ITERATOR: c_int = 22;

// Render state row data keys (GhosttyRenderStateRowData)
pub const RS_ROW_DATA_RAW: c_int = 2;
pub const RS_ROW_DATA_CELLS: c_int = 3;
pub const RS_ROW_DATA_VIEWPORT_Y: c_int = 6;

// Render state row cells data keys (GhosttyRenderStateRowCellsData)
pub const RS_CELL_DATA_RAW: c_int = 1;
pub const RS_CELL_DATA_STYLE: c_int = 2;
pub const RS_CELL_DATA_GRAPHEMES_BUF: c_int = 4;
pub const RS_CELL_DATA_BG_COLOR: c_int = 5;
pub const RS_CELL_DATA_FG_COLOR: c_int = 6;

// Render state image data keys (GhosttyRenderStateImageData)
pub const RS_IMG_DATA_IMAGE_ID: c_int = 2;
pub const RS_IMG_DATA_IMAGE_GENERATION: c_int = 3;
pub const RS_IMG_DATA_LAYER: c_int = 4;
pub const RS_IMG_DATA_Z: c_int = 5;
pub const RS_IMG_DATA_VIEWPORT_COL: c_int = 6;
pub const RS_IMG_DATA_VIEWPORT_ROW: c_int = 7;
pub const RS_IMG_DATA_CELL_OFFSET_X: c_int = 10;
pub const RS_IMG_DATA_CELL_OFFSET_Y: c_int = 11;
pub const RS_IMG_DATA_PIXEL_WIDTH: c_int = 12;
pub const RS_IMG_DATA_PIXEL_HEIGHT: c_int = 13;
pub const RS_IMG_DATA_SOURCE_X: c_int = 14;
pub const RS_IMG_DATA_SOURCE_Y: c_int = 15;
pub const RS_IMG_DATA_SOURCE_WIDTH: c_int = 16;
pub const RS_IMG_DATA_SOURCE_HEIGHT: c_int = 17;

// Kitty graphics image data keys (GhosttyKittyGraphicsImageData)
pub const KITTY_IMG_DATA_WIDTH: c_int = 3;
pub const KITTY_IMG_DATA_HEIGHT: c_int = 4;
pub const KITTY_IMG_DATA_FORMAT: c_int = 5;
pub const KITTY_IMG_DATA_PIXELS: c_int = 7;
pub const KITTY_IMG_DATA_GENERATION: c_int = 9;

// Style flags bitmask (GhosttyStyleFlags)
pub const STYLE_FLAG_BOLD: u16 = 1 << 0;
pub const STYLE_FLAG_ITALIC: u16 = 1 << 1;
pub const STYLE_FLAG_FAINT: u16 = 1 << 2;
pub const STYLE_FLAG_INVERSE: u16 = 1 << 4;
pub const STYLE_FLAG_INVISIBLE: u16 = 1 << 5;
pub const STYLE_FLAG_STRIKETHROUGH: u16 = 1 << 6;
pub const STYLE_UNDERLINE_SHIFT: u16 = 8;
pub const STYLE_UNDERLINE_MASK: u16 = 0x7 << STYLE_UNDERLINE_SHIFT;

// SGR underline values (GhosttySgrUnderline)
pub const SGR_UNDERLINE_NONE: u16 = 0;
pub const SGR_UNDERLINE_SINGLE: u16 = 1;
pub const SGR_UNDERLINE_DOUBLE: u16 = 2;
pub const SGR_UNDERLINE_CURLY: u16 = 3;
pub const SGR_UNDERLINE_DOTTED: u16 = 4;
pub const SGR_UNDERLINE_DASHED: u16 = 5;

// Style color tags
pub const STYLE_COLOR_NONE: u8 = 0;
pub const STYLE_COLOR_PALETTE: u8 = 1;
pub const STYLE_COLOR_RGB: u8 = 2;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GhosttyColorRgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GhosttyString {
    pub ptr: *const u8,
    pub len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GhosttyCodepointBuffer {
    pub ptr: *mut u32,
    pub cap: usize,
    pub len: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union GhosttyStyleColorValue {
    pub palette: u8,
    pub rgb: GhosttyColorRgb,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyStyleColor {
    pub tag: u8,
    pub value: GhosttyStyleColorValue,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyStyle {
    pub fg_color: GhosttyStyleColor,
    pub bg_color: GhosttyStyleColor,
    pub underline_color: GhosttyStyleColor,
    pub flags: u16,
    pub reserved: u16,
}

impl Default for GhosttyStyle {
    fn default() -> Self {
        Self {
            fg_color: GhosttyStyleColor {
                tag: 0,
                value: GhosttyStyleColorValue { palette: 0 },
            },
            bg_color: GhosttyStyleColor {
                tag: 0,
                value: GhosttyStyleColorValue { palette: 0 },
            },
            underline_color: GhosttyStyleColor {
                tag: 0,
                value: GhosttyStyleColorValue { palette: 0 },
            },
            flags: 0,
            reserved: 0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct GhosttyTerminalModeConfig {
    pub mode: GhosttyMode,
    pub value: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct GhosttyTerminalScrollbar {
    pub total: u64,
    pub offset: u64,
    pub len: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union GhosttyScrollViewportValue {
    pub delta: isize,
    pub row: usize,
    pub _padding: [u64; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyTerminalScrollViewport {
    pub tag: c_int,
    pub value: GhosttyScrollViewportValue,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct GhosttyPointCoordinate {
    pub x: u16,
    pub y: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union GhosttyPointValue {
    pub coordinate: GhosttyPointCoordinate,
    pub _padding: [u64; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyPoint {
    pub tag: c_int,
    pub value: GhosttyPointValue,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GhosttyGridRef {
    pub node: *mut c_void,
    pub x: u16,
    pub y: u16,
}

impl Default for GhosttyGridRef {
    fn default() -> Self {
        Self {
            node: std::ptr::null_mut(),
            x: 0,
            y: 0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GhosttyRenderStateCursor {
    pub size: usize,
    pub viewport_has_value: bool,
    pub viewport_x: u16,
    pub viewport_y: u16,
    pub wide_tail: bool,
    pub visible: bool,
    pub blinking: bool,
    pub password_input: bool,
    pub visual_style: c_int,
}

impl Default for GhosttyRenderStateCursor {
    fn default() -> Self {
        Self {
            size: std::mem::size_of::<Self>(),
            viewport_has_value: false,
            viewport_x: 0,
            viewport_y: 0,
            wide_tail: false,
            visible: true,
            blinking: false,
            password_input: false,
            visual_style: CURSOR_STYLE_BLOCK,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyRenderStateColors {
    pub size: usize,
    pub background: GhosttyColorRgb,
    pub foreground: GhosttyColorRgb,
    pub cursor: GhosttyColorRgb,
    pub cursor_has_value: bool,
    pub palette: [GhosttyColorRgb; 256],
}

impl Default for GhosttyRenderStateColors {
    fn default() -> Self {
        Self {
            size: std::mem::size_of::<Self>(),
            background: GhosttyColorRgb::default(),
            foreground: GhosttyColorRgb::default(),
            cursor: GhosttyColorRgb::default(),
            cursor_has_value: false,
            palette: [GhosttyColorRgb::default(); 256],
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GhosttySysImage {
    pub width: u32,
    pub height: u32,
    pub data: *mut u8,
    pub data_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GhosttyClipboardContent {
    pub mime: GhosttyString,
    pub data: GhosttyString,
}

#[repr(C)]
pub struct GhosttyClipboardWrite {
    pub location: c_int,
    pub contents: *const GhosttyClipboardContent,
    pub contents_len: usize,
    pub name: GhosttyString,
    pub granted: bool,
    pub can_remember: bool,
    pub ctx: *const c_void,
    pub reply: Option<unsafe extern "C" fn(*const GhosttyClipboardWrite, *const c_void)>,
}

pub type GhosttySysDecodePngFn = unsafe extern "C" fn(
    userdata: *mut c_void,
    allocator: GhosttyAllocatorPtr,
    data: *const u8,
    data_len: usize,
    out: *mut GhosttySysImage,
) -> bool;

pub type GhosttyTerminalWritePtyFn = unsafe extern "C" fn(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    data: *const u8,
    len: usize,
);

pub type GhosttyTerminalBellFn =
    unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void);

pub type GhosttyTerminalTitleChangedFn =
    unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void);

pub type GhosttyTerminalRenderHoldFn =
    unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void, held: bool);

pub type GhosttyTerminalClipboardWriteFn = unsafe extern "C" fn(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    write: *const GhosttyClipboardWrite,
);

unsafe extern "C" {
    pub fn ghostty_alloc(allocator: GhosttyAllocatorPtr, len: usize) -> *mut u8;
    pub fn ghostty_free(allocator: GhosttyAllocatorPtr, ptr: *mut u8, len: usize);
    pub fn ghostty_sys_set(option: c_int, value: *const c_void) -> GhosttyResult;

    pub fn ghostty_terminal_new(
        allocator: GhosttyAllocatorPtr,
        terminal: *mut GhosttyTerminal,
        cols: u16,
        rows: u16,
    ) -> GhosttyResult;
    pub fn ghostty_terminal_free(terminal: GhosttyTerminal);
    pub fn ghostty_terminal_reset(terminal: GhosttyTerminal);
    pub fn ghostty_terminal_resize(
        terminal: GhosttyTerminal,
        cols: u16,
        rows: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    ) -> GhosttyResult;
    pub fn ghostty_terminal_set(
        terminal: GhosttyTerminal,
        option: c_int,
        value: *const c_void,
    ) -> GhosttyResult;
    pub fn ghostty_terminal_get(
        terminal: GhosttyTerminal,
        data: c_int,
        out: *mut c_void,
    ) -> GhosttyResult;
    pub fn ghostty_terminal_vt_write(terminal: GhosttyTerminal, data: *const u8, len: usize);
    pub fn ghostty_terminal_scroll_viewport(
        terminal: GhosttyTerminal,
        behavior: GhosttyTerminalScrollViewport,
    ) -> GhosttyResult;
    pub fn ghostty_terminal_grid_ref(
        terminal: GhosttyTerminal,
        point: GhosttyPoint,
        out_ref: *mut GhosttyGridRef,
    ) -> GhosttyResult;

    pub fn ghostty_grid_ref_cell(
        ref_: *const GhosttyGridRef,
        out_cell: *mut GhosttyCell,
    ) -> GhosttyResult;
    pub fn ghostty_grid_ref_row(
        ref_: *const GhosttyGridRef,
        out_row: *mut GhosttyRow,
    ) -> GhosttyResult;
    pub fn ghostty_grid_ref_graphemes(
        ref_: *const GhosttyGridRef,
        buf: *mut u32,
        buf_len: usize,
        out_written: *mut usize,
    ) -> GhosttyResult;
    pub fn ghostty_grid_ref_hyperlink_uri(
        ref_: *const GhosttyGridRef,
        buf: *mut u8,
        buf_len: usize,
        out_written: *mut usize,
    ) -> GhosttyResult;

    pub fn ghostty_cell_get(cell: GhosttyCell, data: c_int, out: *mut c_void) -> GhosttyResult;
    pub fn ghostty_row_get(row: GhosttyRow, data: c_int, out: *mut c_void) -> GhosttyResult;

    pub fn ghostty_render_state_new(
        allocator: GhosttyAllocatorPtr,
        state: *mut GhosttyRenderState,
    ) -> GhosttyResult;
    pub fn ghostty_render_state_free(state: GhosttyRenderState);
    pub fn ghostty_render_state_update(
        state: GhosttyRenderState,
        terminal: GhosttyTerminal,
    ) -> GhosttyResult;
    pub fn ghostty_render_state_clean(state: GhosttyRenderState) -> GhosttyResult;
    pub fn ghostty_render_state_get(
        state: GhosttyRenderState,
        data: c_int,
        out: *mut c_void,
    ) -> GhosttyResult;

    pub fn ghostty_render_state_row_iterator_new(
        allocator: GhosttyAllocatorPtr,
        out_iterator: *mut GhosttyRenderStateRowIterator,
    ) -> GhosttyResult;
    pub fn ghostty_render_state_row_iterator_free(iterator: GhosttyRenderStateRowIterator);
    pub fn ghostty_render_state_row_iterator_next(iterator: GhosttyRenderStateRowIterator) -> bool;
    pub fn ghostty_render_state_row_get(
        iterator: GhosttyRenderStateRowIterator,
        data: c_int,
        out: *mut c_void,
    ) -> GhosttyResult;

    pub fn ghostty_render_state_row_cells_new(
        allocator: GhosttyAllocatorPtr,
        out_cells: *mut GhosttyRenderStateRowCells,
    ) -> GhosttyResult;
    pub fn ghostty_render_state_row_cells_free(cells: GhosttyRenderStateRowCells);
    pub fn ghostty_render_state_row_cells_next(cells: GhosttyRenderStateRowCells) -> bool;
    pub fn ghostty_render_state_row_cells_get(
        cells: GhosttyRenderStateRowCells,
        data: c_int,
        out: *mut c_void,
    ) -> GhosttyResult;

    pub fn ghostty_render_state_image_iterator_new(
        allocator: GhosttyAllocatorPtr,
        out_iterator: *mut GhosttyRenderStateImageIterator,
    ) -> GhosttyResult;
    pub fn ghostty_render_state_image_iterator_free(iterator: GhosttyRenderStateImageIterator);
    pub fn ghostty_render_state_image_iterator_next(
        iterator: GhosttyRenderStateImageIterator,
    ) -> bool;
    pub fn ghostty_render_state_image_get(
        iterator: GhosttyRenderStateImageIterator,
        data: c_int,
        out: *mut c_void,
    ) -> GhosttyResult;

    pub fn ghostty_kitty_graphics_image(
        graphics: GhosttyKittyGraphics,
        image_id: u32,
    ) -> GhosttyKittyGraphicsImage;
    pub fn ghostty_kitty_graphics_image_get(
        image: GhosttyKittyGraphicsImage,
        data: c_int,
        out: *mut c_void,
    ) -> GhosttyResult;
}
