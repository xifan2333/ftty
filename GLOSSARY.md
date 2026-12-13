# ftty Domain Glossary

Canonical vocabulary for the `ftty` terminal emulator domain model.

## Language

**PointerController**:
The stateful controller that maintains pointer interactions, text selection lifecycles, and mouse protocol state.
_Avoid_: MouseManager, PointerHandler, InputService

**PointerOutcome**:
The composite set of semantic actions and compositor cursor updates produced by evaluating a pointer event.
_Avoid_: PointerEvent, MouseAction, InputResult

**Selection**:
A continuous or rectangular span of terminal grid cells marked for clipboard operations and visual highlighting.
_Avoid_: Highlight, Range, TextRange, SelectionRegion

**MouseTracking**:
The terminal mode negotiated by client applications through escape sequences to receive pointer events from the terminal.
_Avoid_: MouseProtocol, XtermMouse, PointerReporting

**VtTerminal**:
The safe Rust wrapper around `libghostty-vt` owning escape sequence parsing, terminal grid/reflow, scrollback, OSC protocols, and Kitty graphics storage.
_Avoid_: GhosttyWrapper, VtEngine, ParserCore

**RenderPipeline**:
The `wl_shm` + `pixman` rendering system translating `VtRenderFrame` snapshots, `fcft` glyphs, Kitty images, and overlays into Wayland SHM buffers.
_Avoid_: RenderService, DrawingContext, FrameRenderer

**ProceduralGlyphs**:
The procedural geometric generation subsystem synthesizing Unicode Box Drawing and Block Element rectangles directly onto the `pixman` canvas without font rasterization.
_Avoid_: BoxDrawer, ProceduralRenderer, VectorGlyphs

**TerminalSession**:
The orchestrator coordinating the pseudo-terminal (PTY) communication channel, `libghostty-vt` terminal emulation state, and synchronized output timeouts.
_Avoid_: SessionManager, TermSession, PtyBridge

**SessionOutcome**:
The composite set of platform notifications produced by evaluating terminal PTY input and escape sequences.
_Avoid_: TerminalEvent, SessionUpdate, ProcessResult

**FontManager**:
The `fcft`-backed font subsystem owning fallback chains, styled face variants (regular/bold/italic/bold-italic), subpixel mode, and cell metrics.
_Avoid_: FontIndex, GlyphStore, FontRegistry

**Theme**:
The single owner of the configured 256-entry palette, default foreground/background colors, and monotonic reload revision.
_Avoid_: Palette, ColorScheme, ColorConfig

**PastePayload**:
Clipboard text encoded for the PTY, wrapped in bracketed-paste markers when DEC mode 2004 is active.
_Avoid_: ClipboardBuffer, PasteText, InputBlob

**ProtocolAdapter**:
A module owning one Wayland protocol extension's dispatch surface for `AppState`, translating wire events into session, pointer, or compositor actions.
_Avoid_: ProtocolHandler, WaylandService, ExtensionManager
