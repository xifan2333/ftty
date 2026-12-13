# ftty Architecture & Rust Safety Standards

`ftty` is an ultra-lightweight, minimalist Wayland terminal emulator with native Kitty graphics protocol support, written in modern Rust.

---

## 1. Supreme Architecture Principles (最高原则)

1. **Unix Philosophy in Terminal Emulation**:
   - **Do One Thing Well**: `ftty` is strictly a PTY terminal surface. No built-in tabs, no split panes, no multiplexing. Tiling belongs to the window manager (`xwm` / `xrwm`), session multiplexing belongs to `herdr` or `tmux`.
   - **Text as the Universal Interface**: Configuration is simple declarative TOML with recursive `include` support and hot-reload.
2. **Minimalist & Bloat-Free**:
   - **No Heavy GUI Frameworks**: No GPUI, no GTK, no Qt. Direct native Wayland client (`wayland-client` + `wl_shm` + `pixman` + `fcft` + `libghostty-vt`).
   - **Resource Constrained**: Stripped release binary < 3 MB, idle memory < 15 MB, cold launch < 3 ms.
   - **Cognitive Maintainability**: Keep code small and readable. Mechanism over policy.
3. **Core Protocol First-Class Citizens**:
   - **Native Kitty Graphics Protocol**: `libghostty-vt` APC `\x1b_G` engine with PNG decoding, file/temp/shm zero-copy transfers, and `pixman` image compositing (for `yazi`, `image.nvim`).
   - **Fcitx5 IME First-Class Citizen**: Wayland `text-input-v3` integration for precise candidate box cursor tracking.
   - **Theme Hot-Reloading**: Signal-driven (`SIGUSR1`) dynamic palette switching with zero flicker.

---

## 2. Module Layout & Responsibilities

| Module | Purpose | Key Responsibilities |
| :--- | :--- | :--- |
| `src/event_loop.rs` | Main event loop & orchestration | Calloop event loop, Wayland dispatch, PTY master reading, paste handling, clipboard synchronization, `SIGUSR1` reload. |
| `src/wayland/` | Wayland protocol adapters | `mod.rs` holds `WaylandState`/`WindowState`; `registry` binds globals, `window` owns surface + XDG + scaling, `input` the seat devices, `pointer` the controller bridges, `ime` `zwp_text_input_v3`, `clipboard` `wl_data_device`. |
| `src/vt/` | `libghostty-vt` FFI & safe wrapper | `ffi.rs` declares C ABI bindings; `mod.rs` wraps `VtTerminal`, render snapshots, callbacks (PTY write, title, bell, OSC 52, Mode 2026), PNG decoder, and Kitty image lookups. |
| `src/parser.rs` | High-level `Terminal` facade | Combines `VtTerminal` with `Theme`, configuration policies, and query/scroll convenience methods. |
| `src/session.rs` | `TerminalSession` orchestrator | Coordinates PTY I/O, bracketed paste encoding, Mode 2026 synchronized output timeout, and `SessionOutcome`. |
| `src/render/` | `wl_shm` + `pixman` renderer | `shm.rs` double-buffered `memfd` pool; `pixman_ffi.rs` C FFI; `text.rs` glyphs/ligatures/decorations/preedit; `procedural.rs` box/block drawing; `image.rs` Kitty image compositing; `colors.rs` render options & multi-line hover spans. |
| `src/font/` | `fcft` font & shaping subsystem | `fcft_ffi.rs` C FFI; `mod.rs` `FontManager` with Fontconfig fallback chains, lazy styled faces, subpixel modes, and cell metrics. |
| `src/input/` | Input controllers & protocols | `keyboard.rs`/`keys.rs` XKB & Kitty Keyboard (`CSI u`); `pointer.rs` pointer/selection/click controller; `mouse.rs` SGR/UTF-8/urxvt/X10 encoders; `selection.rs` text extraction; `url.rs` RFC 3986 & pane-aware wrapped URL / OSC 8 detection; `ime.rs` preedit state & cursor rect. |
| `src/grid/mod.rs` | Shared cell style primitives | `CellFlags` bitflags and `CursorShape` enum. |
| `src/color/` | Colors & 256-color palette | RGB channels, hex parsing, default 256-color palette. |
| `src/theme.rs` | Configured palette owner | Holds active configured palette, default fg/bg, and monotonic revision counter. |
| `src/pty.rs` | Pseudo-terminal master/slave | Unix PTY allocation (`openpty`, `fork`), window size ioctls, non-blocking I/O. |
| `src/config.rs` | Declarative TOML configuration | Config parsing, circular `include` detection, keybindings, dynamic theme overrides. |
| `src/error.rs` | Domain error types | `FttyError`, `WaylandError`, and `RenderError` with `io::Error` conversions. |

---

## 3. Strict Rust Safety & Lints Policy

The codebase enforces strict compile-time checks configured in `Cargo.toml`:

```toml
[lints.rust]
unsafe_code = "deny"
unused = "deny"

[lints.clippy]
unwrap_used = "deny"
expect_used = "deny"
undocumented_unsafe_blocks = "deny"
```

### Safety Rules:
1. **Unsafe Isolation**:
   - `unsafe` blocks are strictly forbidden in all modules except audited FFI boundaries (`src/vt/`, `src/font/fcft_ffi.rs`, `src/render/` for `pixman`/`wl_shm`, `src/pty.rs` for POSIX PTY, and `src/alloc.rs` for allocator tuning).
   - Every `unsafe` block must be accompanied by an audited safety justification comment (`// SAFETY: ...`).
2. **No Unwraps / Panics in Production**:
   - `unwrap()` and `expect()` are denied by Clippy across production code (explicitly permitted only in `#[cfg(test)]` modules via `src/lib.rs`).
   - All production errors must be handled gracefully: propagate via `?`, fallback to safe defaults, or log and recover.
3. **Non-blocking I/O Guardrails**:
   - The PTY master file descriptor is strictly non-blocking (`O_NONBLOCK`).
   - Never perform unbounded blocking writes on the event-loop thread. Use bounded poll readiness (`PollFd` with <= 100ms timeout) for control sequences and small fallback pastes (<= 4KB). Wayland offers and large fallback pastes (> 4KB) must write from background threads.
4. **Resource Bounds**:
   - Caches and pools (Kitty image storage limit = 64 MiB, SHM buffer pool, wrap scan rows) **must** have bounded capacity to prevent unbounded memory growth.
