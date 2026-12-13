//! ftty - Ultra-lightweight, minimalist Wayland terminal emulator with native Kitty graphics protocol

// `unwrap`/`expect` are only acceptable inside the test suite; production paths must
// propagate errors. Cargo.toml enables `clippy::unwrap_used`/`expect_used` crate-wide.
#![cfg_attr(
    test,
    allow(clippy::unwrap_used, clippy::expect_used, clippy::needless_range_loop)
)]

mod color;
mod config;
mod error;
mod event_loop;
mod font;
mod grid;
mod input;
mod kitty;
mod parser;
mod session;
mod theme;
// Audited FFI boundaries: fcft/pixman/SHM, POSIX PTY, and GNU allocator tuning.
#[allow(unsafe_code)]
mod alloc;
#[allow(unsafe_code)]
mod pty;
#[allow(unsafe_code)]
mod render;
#[allow(unsafe_code)]
mod vt;
mod wayland;
mod width;

// Crate prelude: only names the binary or the test suite reaches for at the root.
// Everything else is addressed through its module (`grid::Grid`, `error::FttyError`), so
// each item keeps exactly one path. Adding a name here for convenience gives it a second
// one; add it where it is defined instead.
pub use alloc::trim_memory;
pub use config::{AmbiguousWidth, Config};
pub use event_loop::{AppState, run_event_loop_with_connection};
pub use font::FontManager;
pub use parser::Terminal;
pub use pty::Pty;
pub use session::TerminalSession;
pub use theme::Theme;
