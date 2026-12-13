//! Deep module orchestrating terminal emulation (`libghostty-vt`), PTY I/O, and protocol timers.

use std::io::{self, Read};
use std::os::fd::{AsFd, OwnedFd};
use std::time::{Duration, Instant};

use nix::errno::Errno;

use crate::parser::Terminal;
use crate::pty::Pty;

/// Maximum duration (150ms) before Mode 2026 synchronized output is automatically disabled.
pub const SYNC_OUTPUT_TIMEOUT: Duration = Duration::from_millis(150);

/// Maximum clipboard payload accepted for a single paste (10 MiB), bounding memory use.
pub const MAX_PASTE_BYTES: usize = 10 * 1024 * 1024;

/// Time budget for a single interactive input write before bytes are dropped.
const INPUT_WRITE_BUDGET: Duration = Duration::from_millis(100);

/// Time budget for draining a pasted payload to the PTY.
const PASTE_WRITE_BUDGET: Duration = Duration::from_secs(5);

/// Payloads at or below this size are written synchronously on the event loop.
const SYNC_PASTE_THRESHOLD: usize = 4096;

/// Poll readiness slice used while waiting for PTY write capacity.
const POLL_SLICE_MS: u16 = 20;

/// Bracketed paste mode (DEC 2004) opening marker.
const PASTE_OPEN: &[u8] = b"\x1b[200~";

/// Bracketed paste mode (DEC 2004) closing marker.
const PASTE_CLOSE: &[u8] = b"\x1b[201~";

/// Wraps `bytes` in bracketed-paste markers when `enabled`.
#[must_use]
pub fn wrap_bracketed_paste(bytes: &[u8], enabled: bool) -> Vec<u8> {
    if !enabled {
        return bytes.to_vec();
    }
    let mut wrapped = Vec::with_capacity(bytes.len() + PASTE_OPEN.len() + PASTE_CLOSE.len());
    wrapped.extend_from_slice(PASTE_OPEN);
    wrapped.extend_from_slice(bytes);
    wrapped.extend_from_slice(PASTE_CLOSE);
    wrapped
}

/// Writes `bytes` to a PTY master, retrying on readiness until `budget` is exhausted.
pub fn write_all_to_pty(fd: impl AsFd, mut bytes: &[u8], budget: Duration) {
    let start = Instant::now();
    while !bytes.is_empty() && start.elapsed() < budget {
        let borrowed = fd.as_fd();
        match nix::unistd::write(borrowed, bytes) {
            Ok(0) => break,
            Ok(written) => bytes = &bytes[written..],
            Err(Errno::EINTR) => continue,
            Err(Errno::EAGAIN) => {
                let mut fds = [nix::poll::PollFd::new(
                    borrowed,
                    nix::poll::PollFlags::POLLOUT,
                )];
                match nix::poll::poll(&mut fds, POLL_SLICE_MS) {
                    Ok(_) | Err(Errno::EINTR) => continue,
                    Err(_) => break,
                }
            }
            Err(_) => break,
        }
    }
}

/// Semantic actions and notifications emitted after processing terminal or user input.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SessionOutcome {
    /// Whether the terminal screen content or cursor changed and requires a redraw.
    pub needs_redraw: bool,
    /// Updated window title if set via OSC escape sequences.
    pub title_update: Option<String>,
    /// Clipboard update requested via OSC 52: `Some(Some(text))` for set, `Some(None)` for clear.
    pub clipboard_update: Option<Option<String>>,
    /// Whether the theme palette or default colors changed since the last report.
    pub theme_changed: bool,
    /// Updated Kitty keyboard protocol flags (for keyboard input translation).
    pub kitty_keyboard_flags: u8,
    /// Whether the session process has terminated (EOF on PTY read).
    pub process_exited: bool,
}

/// The stateful orchestrator managing `libghostty-vt` terminal emulation and PTY I/O.
pub struct TerminalSession {
    pub terminal: Terminal,
    pub pty: Pty,
    sync_output_start: Option<Instant>,
    last_sync_gen: u64,
    last_theme_revision: u64,
}

impl TerminalSession {
    /// Creates a new `TerminalSession` combining the terminal model and PTY channel.
    #[must_use]
    pub fn new(terminal: Terminal, pty: Pty) -> Self {
        Self {
            terminal,
            pty,
            sync_output_start: None,
            last_sync_gen: 0,
            last_theme_revision: 0,
        }
    }

    #[must_use]
    pub fn terminal(&self) -> &Terminal {
        &self.terminal
    }

    pub fn terminal_mut(&mut self) -> &mut Terminal {
        &mut self.terminal
    }

    #[must_use]
    pub fn pty(&self) -> &Pty {
        &self.pty
    }

    pub fn pty_mut(&mut self) -> &mut Pty {
        &mut self.pty
    }

    /// Writes user input bytes directly to the PTY master.
    pub fn write_input_bytes(&mut self, bytes: &[u8]) {
        write_all_to_pty(self.pty.as_fd(), bytes, INPUT_WRITE_BUDGET);
    }

    /// Wraps clipboard bytes in bracketed-paste markers when DEC mode 2004 is active.
    #[must_use]
    pub fn encode_paste(&self, bytes: &[u8]) -> Vec<u8> {
        wrap_bracketed_paste(bytes, self.terminal.bracketed_paste())
    }

    /// Pastes in-memory clipboard text, handing oversized payloads to a background writer.
    pub fn paste(&mut self, bytes: &[u8]) {
        let bytes = &bytes[..bytes.len().min(MAX_PASTE_BYTES)];
        if bytes.is_empty() {
            return;
        }
        let payload = self.encode_paste(bytes);
        if payload.len() <= SYNC_PASTE_THRESHOLD {
            self.write_input_bytes(&payload);
            return;
        }
        match self.pty.try_clone_master() {
            Ok(fd) => {
                std::thread::spawn(move || write_all_to_pty(&fd, &payload, PASTE_WRITE_BUDGET));
            }
            Err(_) => self.write_input_bytes(&payload[..SYNC_PASTE_THRESHOLD]),
        }
    }

    /// Pastes clipboard text read from `fd`, draining at most [`MAX_PASTE_BYTES`] off the loop.
    pub fn paste_from_fd(&mut self, fd: OwnedFd) {
        let bracketed = self.terminal.bracketed_paste();
        let Ok(pty_fd) = self.pty.try_clone_master() else {
            return;
        };
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = std::fs::File::from(fd)
                .take(MAX_PASTE_BYTES as u64)
                .read_to_end(&mut bytes);
            if read.is_err() || bytes.is_empty() {
                return;
            }
            write_all_to_pty(
                &pty_fd,
                &wrap_bracketed_paste(&bytes, bracketed),
                PASTE_WRITE_BUDGET,
            );
        });
    }

    /// Applies an IME completion batch: surrounding-text erasure, then the committed text.
    pub fn ime_commit(&mut self, delete: Option<(u32, u32)>, commit: Option<String>) {
        let bytes = crate::input::ime::encode_ime_edits(delete, commit.as_deref());
        if !bytes.is_empty() {
            self.write_input_bytes(&bytes);
        }
    }

    /// Atomically updates terminal dimensions and the PTY master window size.
    ///
    /// # Errors
    /// Returns [`io::Error`] if the kernel ioctl `TIOCSWINSZ` fails.
    pub fn resize(
        &mut self,
        cols: u16,
        rows: u16,
        cell_pixels: [u16; 2],
        viewport_pixels: [u16; 2],
    ) -> io::Result<()> {
        self.pty
            .resize(cols, rows, viewport_pixels[0], viewport_pixels[1])?;
        self.terminal.resize(cols, rows, cell_pixels);

        for response in self.terminal.take_responses() {
            self.write_input_bytes(&response);
        }
        Ok(())
    }

    /// Returns `true` if Mode 2026 synchronized output is active and has not timed out.
    pub fn is_synchronized_output_active(&mut self) -> bool {
        if self.terminal.sync_output_gen != self.last_sync_gen {
            self.last_sync_gen = self.terminal.sync_output_gen;
            self.sync_output_start = Some(Instant::now());
        }

        if self.terminal.synchronized_output {
            let start = *self.sync_output_start.get_or_insert_with(Instant::now);
            if start.elapsed() > SYNC_OUTPUT_TIMEOUT {
                self.terminal.clear_synchronized_output();
                self.sync_output_start = None;
                false
            } else {
                true
            }
        } else {
            self.sync_output_start = None;
            false
        }
    }

    /// Processes an incoming raw slice of bytes from the PTY via `libghostty-vt`.
    pub fn process_incoming_bytes(
        &mut self,
        incoming: &[u8],
        _cell_width: f32,
        _cell_height: f32,
        auto_scroll: bool,
    ) -> SessionOutcome {
        if incoming.is_empty() {
            return SessionOutcome::default();
        }

        let mut outcome = SessionOutcome {
            needs_redraw: true,
            ..Default::default()
        };

        self.terminal.process_bytes(incoming);

        if self.terminal.sync_output_gen != self.last_sync_gen {
            self.last_sync_gen = self.terminal.sync_output_gen;
            self.sync_output_start = Some(Instant::now());
        }

        for response in self.terminal.take_responses() {
            self.write_input_bytes(&response);
        }

        if let Some(title) = self.terminal.take_title_update() {
            outcome.title_update = Some(title);
        }
        if let Some(clip) = self.terminal.take_clipboard_write() {
            outcome.clipboard_update = Some(clip);
        }

        let rev = self.terminal.theme.revision();
        if rev != self.last_theme_revision {
            self.last_theme_revision = rev;
            outcome.theme_changed = true;
        }

        if auto_scroll && !self.terminal.is_alt_screen() {
            self.terminal.scroll_viewport_bottom();
        }

        outcome.kitty_keyboard_flags = self.terminal.kitty_keyboard_flags();
        outcome
    }

    /// Reads up to 64 KiB from the PTY and processes all available terminal data.
    ///
    /// # Errors
    /// Returns [`io::Error`] if reading from the PTY encounters an unrecoverable failure.
    pub fn read_and_process_pty(
        &mut self,
        cell_width: f32,
        cell_height: f32,
        auto_scroll: bool,
    ) -> io::Result<SessionOutcome> {
        let mut buf = [0u8; 65536];
        let mut total_read = 0;
        let mut aggregated = SessionOutcome::default();

        loop {
            match self.pty.read(&mut buf) {
                Ok(n) if n > 0 => {
                    total_read += n;
                    let step = self.process_incoming_bytes(
                        &buf[..n],
                        cell_width,
                        cell_height,
                        auto_scroll,
                    );
                    merge_outcome(&mut aggregated, &step);
                    if total_read >= 65536 {
                        break;
                    }
                }
                Ok(_) => {
                    aggregated.process_exited = true;
                    return Ok(aggregated);
                }
                Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    aggregated.process_exited = true;
                    return Err(e);
                }
            }
        }

        if total_read > 0 {
            aggregated.needs_redraw = true;
        }
        Ok(aggregated)
    }
}

fn merge_outcome(dst: &mut SessionOutcome, src: &SessionOutcome) {
    dst.needs_redraw |= src.needs_redraw;
    dst.theme_changed |= src.theme_changed;
    dst.process_exited |= src.process_exited;
    dst.kitty_keyboard_flags = src.kitty_keyboard_flags;
    if let Some(title) = &src.title_update {
        dst.title_update = Some(title.clone());
    }
    if let Some(clip) = &src.clipboard_update {
        dst.clipboard_update = Some(clip.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encode_paste_wraps_only_when_bracketed_mode_active() {
        assert_eq!(wrap_bracketed_paste(b"hi", false), b"hi");
        assert_eq!(wrap_bracketed_paste(b"hi", true), b"\x1b[200~hi\x1b[201~");
    }

    #[test]
    fn test_session_title_osc52_and_resize_via_libghostty_vt() {
        let term = Terminal::new(40, 10, 100);
        let pty = Pty::spawn(Some(&["/bin/sh"]), 40, 10).expect("spawn pty");
        let mut session = TerminalSession::new(term, pty);

        let out = session.process_incoming_bytes(
            b"\x1b]2;ftty-vt\x07\x1b]52;c;aGVsbG8=\x07",
            8.0,
            16.0,
            true,
        );
        assert!(out.needs_redraw);
        assert_eq!(out.title_update.as_deref(), Some("ftty-vt"));
        assert_eq!(out.clipboard_update, Some(Some("hello".to_string())));

        session
            .resize(80, 24, [8, 16], [640, 384])
            .expect("atomic resize");
        assert_eq!(session.terminal.cols(), 80);
        assert_eq!(session.terminal.rows(), 24);
    }

    #[test]
    fn test_session_mode_2026_synchronized_output_timeout() {
        let term = Terminal::new(40, 10, 100);
        let pty = Pty::spawn(Some(&["/bin/sh"]), 40, 10).expect("spawn pty");
        let mut session = TerminalSession::new(term, pty);

        session.process_incoming_bytes(b"\x1b[?2026h", 8.0, 16.0, true);
        assert!(session.is_synchronized_output_active());

        session.sync_output_start =
            Some(Instant::now() - SYNC_OUTPUT_TIMEOUT - Duration::from_millis(5));
        assert!(!session.is_synchronized_output_active());
    }
}
