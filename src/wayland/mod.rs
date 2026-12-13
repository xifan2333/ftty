//! Wayland protocol adapters: shared client state and the window lifecycle state machine.

use wayland_client::protocol::{
    wl_compositor::WlCompositor,
    wl_data_device::WlDataDevice,
    wl_data_device_manager::WlDataDeviceManager,
    wl_data_offer::WlDataOffer,
    wl_data_source::WlDataSource,
    wl_keyboard::WlKeyboard,
    wl_output::{Subpixel, WlOutput},
    wl_pointer::WlPointer,
    wl_seat::WlSeat,
    wl_shm::WlShm,
    wl_surface::WlSurface,
};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::WpCursorShapeDeviceV1;
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1;
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_manager_v3::ZwpTextInputManagerV3;
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::ZwpTextInputV3;
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::XdgSurface, xdg_toplevel::XdgToplevel, xdg_wm_base::XdgWmBase,
};

use crate::error::WaylandError;

pub mod clipboard;
mod ime;
mod input;
mod pointer;
mod registry;
pub mod window;

// --- Window Lifecycle State Machine ---

/// Formal window lifecycle states for Wayland surfaces and XDG Shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowState {
    /// Window surface is unmapped or not yet created.
    #[default]
    Unmapped,
    /// Globals bound and surface requested, awaiting initial configure.
    Initializing,
    /// Received initial configure event from compositor, ready for rendering.
    Configured,
    /// Surface actively rendering and presenting frames to compositor.
    Active,
    /// Window close requested or surface destroyed.
    Closed,
}

impl WindowState {
    /// Human-readable label for error diagnostics and logs.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unmapped => "Unmapped",
            Self::Initializing => "Initializing",
            Self::Configured => "Configured",
            Self::Active => "Active",
            Self::Closed => "Closed",
        }
    }

    /// Validates whether transitioning from `self` to `next` is permitted.
    #[must_use]
    pub const fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Unmapped, Self::Initializing)
                | (Self::Initializing, Self::Configured)
                | (Self::Configured, Self::Active)
                | (Self::Active, Self::Active)
                | (Self::Active, Self::Configured)
                | (Self::Configured, Self::Configured)
                | (Self::Initializing, Self::Initializing)
                | (_, Self::Closed)
        )
    }

    /// Transitions to the next state, or returns [`WaylandError::InvalidStateTransition`].
    ///
    /// # Errors
    /// Returns an error if the transition violates the protocol state machine.
    pub fn transition_to(&mut self, next: Self) -> Result<(), WaylandError> {
        if self.can_transition_to(next) {
            *self = next;
            Ok(())
        } else {
            Err(WaylandError::InvalidStateTransition {
                from: self.as_str(),
                to: next.as_str(),
            })
        }
    }
}

// --- Wayland State ---

/// An incoming clipboard selection offer together with its advertised MIME types.
#[derive(Debug, Clone)]
pub struct OfferData {
    pub offer: WlDataOffer,
    pub mime_types: Vec<String>,
}

/// Tracks the lifecycle and handles of Wayland client globals and window surfaces.
#[derive(Debug, Default)]
pub struct WaylandState {
    pub compositor: Option<WlCompositor>,
    pub shm: Option<WlShm>,
    pub xdg_wm_base: Option<XdgWmBase>,
    pub seat: Option<WlSeat>,
    pub keyboard: Option<WlKeyboard>,
    pub pointer: Option<WlPointer>,
    pub text_input_manager: Option<ZwpTextInputManagerV3>,
    pub text_input: Option<ZwpTextInputV3>,
    pub cursor_shape_manager: Option<WpCursorShapeManagerV1>,
    pub cursor_shape_device: Option<WpCursorShapeDeviceV1>,
    pub fractional_scale_manager: Option<WpFractionalScaleManagerV1>,
    pub fractional_scale: Option<WpFractionalScaleV1>,
    pub viewporter: Option<WpViewporter>,
    pub viewport: Option<WpViewport>,
    pub scale_factor: f64,
    pub preferred_scale_120: u32,
    pub data_device_manager: Option<WlDataDeviceManager>,
    pub data_device: Option<WlDataDevice>,
    pub data_source: Option<WlDataSource>,
    pub current_offer: Option<OfferData>,

    pub surface: Option<WlSurface>,
    pub xdg_surface: Option<XdgSurface>,
    pub xdg_toplevel: Option<XdgToplevel>,

    pub outputs: Vec<WlOutput>,
    pub output_subpixel: Option<Subpixel>,

    pub width: u32,
    pub height: u32,
    pub app_id: String,
    pub title: String,
    pub configured: bool,
    pub window_state: WindowState,
    pub close_requested: bool,
}

impl WaylandState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            width: 720,
            height: 480,
            scale_factor: 1.0,
            preferred_scale_120: 120,
            output_subpixel: Some(Subpixel::HorizontalRgb),
            app_id: "ftty".to_string(),
            title: "ftty".to_string(),
            ..Default::default()
        }
    }

    /// Returns `true` if both fractional scale and viewport extensions are active on the surface.
    #[must_use]
    pub fn is_fractional_scale_active(&self) -> bool {
        (self.fractional_scale.is_some() && self.viewport.is_some())
            || (self.fractional_scale.is_none() && (self.scale_factor - 1.0).abs() > 0.001)
    }

    /// Transitions the window lifecycle state machine.
    ///
    /// # Errors
    /// Returns [`crate::error::WaylandError::InvalidStateTransition`] if the transition violates the lifecycle model.
    pub fn transition_window_to(
        &mut self,
        next: WindowState,
    ) -> Result<(), crate::error::WaylandError> {
        self.window_state.transition_to(next)?;
        self.configured = matches!(
            self.window_state,
            WindowState::Configured | WindowState::Active
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {

    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    use wayland_client::protocol::wl_compositor::WlCompositor;
    use wayland_client::protocol::wl_data_device_manager::WlDataDeviceManager;
    use wayland_client::protocol::wl_registry::WlRegistry;
    use wayland_client::protocol::wl_seat::WlSeat;
    use wayland_client::{Connection, Proxy, QueueHandle};
    use wayland_protocols::xdg::shell::client::xdg_wm_base::XdgWmBase;

    use crate::event_loop::AppState;
    use crate::input::mouse::{MouseEncoding, MouseTracking};
    use crate::input::selection::SelectionPoint;
    use crate::parser::Terminal;
    use crate::pty::Pty;
    use crate::session::TerminalSession;
    use crate::wayland::{WaylandState, WindowState};

    /// Boots a wire-test harness: a connected client/server socket pair, its event
    /// queue and registry, and a freshly spawned app. No compositor globals are bound yet.
    fn test_app() -> (
        Connection,
        wayland_client::EventQueue<AppState>,
        QueueHandle<AppState>,
        WlRegistry,
        UnixStream,
        AppState,
    ) {
        let (client, server) = UnixStream::pair().expect("socketpair");
        let conn = Connection::from_socket(client).expect("conn");
        let queue = conn.new_event_queue::<AppState>();
        let qh = queue.handle();
        let registry = conn.display().get_registry(&qh, ());
        let term = Terminal::new(80, 24, 100);
        let pty = Pty::spawn(Some(&["/bin/sh"]), 80, 24).expect("PTY spawn");
        let app = AppState::new(TerminalSession::new(term, pty)).expect("app");
        (conn, queue, qh, registry, server, app)
    }

    /// Binds the compositor and xdg-shell globals and creates the toplevel window.
    fn with_window(app: &mut AppState, registry: &WlRegistry, qh: &QueueHandle<AppState>) {
        let comp = registry.bind::<WlCompositor, _, _>(1, 4, qh, ());
        app.wayland.compositor = Some(comp);
        let xdg = registry.bind::<XdgWmBase, _, _>(2, 1, qh, ());
        app.wayland.xdg_wm_base = Some(xdg);
        app.wayland.init_window(qh);
    }

    /// Drains one round-trip of compositor wire events into the app.
    fn dispatch_wire(
        conn: &Connection,
        queue: &mut wayland_client::EventQueue<AppState>,
        app: &mut AppState,
    ) {
        conn.prepare_read()
            .expect("prepare read")
            .read()
            .expect("read");
        queue.dispatch_pending(app).expect("dispatch");
    }

    /// Writes a sequence of 32-bit little-endian words to the mock compositor.
    fn write_words(server: &mut UnixStream, words: &[u32]) {
        let mut events = Vec::new();
        for word in words {
            events.extend_from_slice(&word.to_ne_bytes());
        }
        server.write_all(&events).expect("write wire events");
    }

    #[test]
    fn test_wayland_state_initialization() {
        let state = WaylandState::new();
        assert_eq!(state.width, 720);
        assert_eq!(state.height, 480);
        assert_eq!(state.app_id, "ftty");
        assert_eq!(state.title, "ftty");
        assert!(!state.configured);
        assert_eq!(state.window_state, WindowState::Unmapped);
        assert!(!state.close_requested);
        assert!(state.surface.is_none());
    }

    #[test]
    fn test_wayland_custom_app_id_and_title() {
        let mut state = WaylandState::new();
        state.app_id = "my-floating-terminal".to_string();
        state.title = "Build Logs".to_string();

        assert_eq!(state.app_id, "my-floating-terminal");
        assert_eq!(state.title, "Build Logs");
    }

    #[test]
    fn test_pty_spawn_with_custom_working_directory() {
        let temp_dir = std::env::temp_dir();
        let pty = Pty::spawn_with_dir(Some(&["pwd"]), 80, 24, Some(&temp_dir));
        assert!(pty.is_ok());
        let mut pty = pty.unwrap();

        let mut output = Vec::new();
        let mut buf = [0u8; 1024];
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            if let Ok(n) = pty.read(&mut buf)
                && n > 0
            {
                output.extend_from_slice(&buf[..n]);
                if output.contains(&b'\n') {
                    break;
                }
            }
        }
        let text = String::from_utf8_lossy(&output);
        let canonical = temp_dir.canonicalize().unwrap();
        assert!(
            text.contains(&temp_dir.to_string_lossy().to_string())
                || text.contains(&canonical.to_string_lossy().to_string()),
            "output {text} must contain temp directory {}",
            temp_dir.display()
        );
    }

    #[test]
    fn test_window_state_lifecycle_transitions() {
        let mut state = WaylandState::new();
        assert_eq!(state.window_state, WindowState::Unmapped);
        assert!(!state.configured);

        // Valid progression: Unmapped -> Initializing -> Configured -> Active
        assert!(
            state
                .transition_window_to(WindowState::Initializing)
                .is_ok()
        );
        assert_eq!(state.window_state, WindowState::Initializing);
        assert!(!state.configured);

        assert!(state.transition_window_to(WindowState::Configured).is_ok());
        assert_eq!(state.window_state, WindowState::Configured);
        assert!(state.configured);

        assert!(state.transition_window_to(WindowState::Active).is_ok());
        assert_eq!(state.window_state, WindowState::Active);
        assert!(state.configured);

        // Re-configure during active state
        assert!(state.transition_window_to(WindowState::Configured).is_ok());
        assert_eq!(state.window_state, WindowState::Configured);
        assert!(state.configured);

        assert!(state.transition_window_to(WindowState::Active).is_ok());

        // Close
        assert!(state.transition_window_to(WindowState::Closed).is_ok());
        assert_eq!(state.window_state, WindowState::Closed);
        assert!(!state.configured);
    }

    #[test]
    fn test_invalid_window_state_transitions_rejected() {
        let mut state = WaylandState::new();

        // Cannot jump Unmapped -> Active
        let err = state.transition_window_to(WindowState::Active).unwrap_err();
        assert!(
            err.to_string()
                .contains("invalid window state transition from Unmapped to Active")
        );

        // Cannot jump Unmapped -> Configured
        assert!(state.transition_window_to(WindowState::Configured).is_err());

        // Initializing -> Active without configure must be rejected
        assert!(
            state
                .transition_window_to(WindowState::Initializing)
                .is_ok()
        );
        assert!(state.transition_window_to(WindowState::Active).is_err());

        // Closed cannot transition back to Initializing
        assert!(state.transition_window_to(WindowState::Closed).is_ok());
        assert!(
            state
                .transition_window_to(WindowState::Initializing)
                .is_err()
        );
    }

    #[test]
    fn test_window_state_as_str() {
        assert_eq!(WindowState::Unmapped.as_str(), "Unmapped");
        assert_eq!(WindowState::Initializing.as_str(), "Initializing");
        assert_eq!(WindowState::Configured.as_str(), "Configured");
        assert_eq!(WindowState::Active.as_str(), "Active");
        assert_eq!(WindowState::Closed.as_str(), "Closed");
    }

    #[test]
    fn test_xdg_toplevel_configure_sizing_behavior() {
        use wayland_protocols::xdg::shell::client::xdg_toplevel::{Event, XdgToplevel};

        let (conn, _queue, qh, registry, _server, mut app) = test_app();
        with_window(&mut app, &registry, &qh);
        let toplevel = app.wayland.xdg_toplevel.clone().expect("toplevel");

        // 1. Positive configure event dispatched through production handler schedules 1351x735
        <AppState as wayland_client::Dispatch<XdgToplevel, ()>>::event(
            &mut app,
            &toplevel,
            Event::Configure {
                width: 1351,
                height: 735,
                states: Vec::new(),
            },
            &(),
            &conn,
            &qh,
        );
        assert_eq!(app.pending_size, Some([1351, 735]));

        // 2. Zero-sized configure event supersedes queued size and preserves active dimensions
        <AppState as wayland_client::Dispatch<XdgToplevel, ()>>::event(
            &mut app,
            &toplevel,
            Event::Configure {
                width: 0,
                height: 0,
                states: Vec::new(),
            },
            &(),
            &conn,
            &qh,
        );
        assert_eq!(
            app.pending_size,
            Some([app.wayland.width, app.wayland.height])
        );
    }

    #[test]
    fn clipboard_offer_is_created_and_dispatched_from_the_wire() {
        let (conn, mut queue, qh, registry, mut server, mut app) = test_app();
        let manager = registry.bind::<WlDataDeviceManager, _, _>(1, 3, &qh, ());
        let seat = registry.bind::<WlSeat, _, _>(2, 5, &qh, ());
        let device = manager.get_data_device(&seat, &qh, ());

        // Encode the startup clipboard sequence from a compositor without requiring
        // a desktop session in CI: data_offer(new_id), offer(MIME), selection(id).
        let offer_id = 0xff00_0000u32;
        let device_id = device.id().protocol_id();
        let mime = b"text/plain;charset=utf-8\0";
        let mut events = Vec::new();
        for word in [device_id, 12 << 16, offer_id] {
            events.extend_from_slice(&word.to_ne_bytes());
        }
        let padded_len = mime.len().next_multiple_of(4);
        for word in [
            offer_id,
            ((12 + padded_len) as u32) << 16,
            mime.len() as u32,
        ] {
            events.extend_from_slice(&word.to_ne_bytes());
        }
        events.extend_from_slice(mime);
        events.resize(events.len() + padded_len - mime.len(), 0);
        for word in [device_id, (12 << 16) | 5, offer_id] {
            events.extend_from_slice(&word.to_ne_bytes());
        }
        server.write_all(&events).unwrap();
        dispatch_wire(&conn, &mut queue, &mut app);

        let offer = app.wayland.current_offer.as_ref().unwrap();
        assert_eq!(offer.offer.id().protocol_id(), offer_id);
        assert_eq!(offer.mime_types, ["text/plain;charset=utf-8"]);
        assert!(app.pending_offers.is_empty());
    }

    #[test]
    fn pointer_events_from_the_wire_drive_mouse_reports() {
        let (conn, mut queue, qh, registry, mut server, mut app) = test_app();
        let seat = registry.bind::<WlSeat, _, _>(1, 5, &qh, ());
        write_words(&mut server, &[seat.id().protocol_id(), 12 << 16, 1]);
        dispatch_wire(&conn, &mut queue, &mut app);

        app.session.terminal.mouse.tracking = MouseTracking::Drag;
        app.session.terminal.mouse.encoding = MouseEncoding::Sgr;
        conn.prepare_read().unwrap().read().unwrap();
        queue.dispatch_pending(&mut app).unwrap();

        let pointer = app.wayland.pointer.clone().expect("wl_pointer bound");
        let pointer_id = pointer.id().protocol_id();
        let cw = app.font_mgr.metrics.cell_width as f64;
        let ch = app.font_mgr.metrics.cell_height as f64;
        let pad_x = app.config.padding_x() as f64;
        let pad_y = app.config.padding_y() as f64;
        let x = (((cw * 2.5) + pad_x) * 256.0) as i32 as u32;
        let y = (((ch * 1.5) + pad_y) * 256.0) as i32 as u32;

        // wl_pointer.motion(time, x, y) followed by wl_pointer.button(serial, time, BTN_LEFT, pressed).
        write_words(&mut server, &[pointer_id, (20 << 16) | 2, 7, x, y]);
        write_words(&mut server, &[pointer_id, (24 << 16) | 3, 9, 9, 0x110, 1]);
        dispatch_wire(&conn, &mut queue, &mut app);

        assert!(app.pointer.mouse_reported, "left press was not forwarded");
        assert_eq!(app.pointer.mouse_button, 0);
        assert!(
            !app.pointer.mouse_pressed,
            "local selection must stay idle while reporting"
        );
        assert_eq!(app.last_serial, 9);

        // Turning tracking off hands the very same press back to local selection.
        app.session.terminal.mouse.tracking = MouseTracking::Disabled;
        app.pointer.mouse_reported = false;
        app.pointer.mouse_pos = [(cw * 2.5) + pad_x, (ch * 1.5) + pad_y];
        write_words(
            &mut server,
            &[pointer_id, (24 << 16) | 3, 10, 400, 0x110, 1],
        );
        dispatch_wire(&conn, &mut queue, &mut app);
        assert!(app.pointer.mouse_pressed);
        assert!(!app.pointer.mouse_reported);
        assert_eq!(app.pointer.selection.start, SelectionPoint::new(1, 2));
    }

    #[test]
    fn test_find_url_at_col() {
        use crate::grid::Row;
        use crate::input::pointer::find_url_at_col;

        let mut row = Row::new(50);
        let s = "Check https://github.com/xifan2333/ftty. Great!";
        for (i, c) in s.chars().enumerate() {
            row.cells[i].c = c;
        }

        // Col 5 is on " " before URL -> None
        assert_eq!(find_url_at_col(&row, 5), None);

        // Col 10 is on "https://..." -> Some
        let url_opt = find_url_at_col(&row, 10);
        assert!(url_opt.is_some());
        let (start, end, url) = url_opt.unwrap();
        assert_eq!(url, "https://github.com/xifan2333/ftty");
        assert_eq!(start, 6);
        assert_eq!(end, 38);

        // Col 45 is on "Great!" -> None
        assert_eq!(find_url_at_col(&row, 45), None);
    }

    #[test]
    fn test_find_url_in_grid_wrapped_lines() {
        use crate::grid::Grid;
        use crate::input::pointer::find_url_in_grid;

        let mut grid = Grid::new(20, 2, 0);
        for (i, c) in "https://example.com/".chars().enumerate() {
            grid.lines[0].cells[i].c = c;
        }
        grid.lines[0].wrapped = true;
        for (i, c) in "repo/page and more".chars().enumerate() {
            grid.lines[1].cells[i].c = c;
        }

        let hit0 = find_url_in_grid(&grid, 0, 0, 5);
        assert!(hit0.is_some());
        let (_, _, url0) = hit0.unwrap();
        assert_eq!(url0, "https://example.com/repo/page");

        let hit1 = find_url_in_grid(&grid, 1, 1, 2);
        assert!(hit1.is_some());
        let (_, _, url1) = hit1.unwrap();
        assert_eq!(url1, "https://example.com/repo/page");
    }

    #[test]
    fn test_find_url_hidden_and_wide_char() {
        use crate::grid::{CellFlags, Grid};
        use crate::input::pointer::find_url_in_grid;

        let mut grid = Grid::new(30, 1, 0);
        let prefix = "https://example.com/";
        for (i, c) in prefix.chars().enumerate() {
            grid.lines[0].cells[i].c = c;
        }
        grid.lines[0].cells[20].c = '文';
        grid.lines[0].cells[20].flags = CellFlags::WIDE_CHAR;
        grid.lines[0].cells[21].c = ' ';
        grid.lines[0].cells[21].flags = CellFlags::WIDE_CHAR_SPACER;

        // Col 5 is within "https://example.com/", which terminates before the wide CJK char '文'
        let hit = find_url_in_grid(&grid, 0, 0, 5);
        assert!(hit.is_some());
        let (min_col, max_col, url) = hit.unwrap();
        assert_eq!(url, "https://example.com/");
        assert_eq!(min_col, 0);
        assert_eq!(max_col, 19);

        // Col 20 is on '文', which is non-ASCII text following the URL and must not be hit
        assert_eq!(find_url_in_grid(&grid, 0, 0, 20), None);

        let mut grid_hidden = Grid::new(30, 1, 0);
        for (i, c) in "https://secret.com/page".chars().enumerate() {
            grid_hidden.lines[0].cells[i].c = c;
            if (8..=13).contains(&i) {
                grid_hidden.lines[0].cells[i].flags = CellFlags::HIDDEN;
            }
        }
        assert_eq!(find_url_in_grid(&grid_hidden, 0, 0, 2), None);
    }

    #[test]
    fn surface_enter_forces_redraw_immediately() {
        let (conn, _queue, qh, registry, _server, mut app) = test_app();
        with_window(&mut app, &registry, &qh);

        let surface = app.wayland.surface.clone().expect("wl_surface bound");
        let output =
            registry.bind::<wayland_client::protocol::wl_output::WlOutput, _, _>(3, 4, &qh, ());

        // Simulate the settled post-frame state: the last frame was presented before the
        // surface became hidden, so the redraw flag has settled to false and a frame callback
        // is still in flight (the compositor may have stopped dispatching Done while hidden).
        app.needs_redraw = false;
        let pending_cb = surface.frame(&qh, ());
        app.frame_callback = Some(pending_cb);
        conn.flush().expect("flush");

        // Unlock: the compositor reports the surface re-entering a visible output.
        <AppState as wayland_client::Dispatch<
            wayland_client::protocol::wl_surface::WlSurface,
            (),
        >>::event(
            &mut app,
            &surface,
            wayland_client::protocol::wl_surface::Event::Enter { output },
            &(),
            &conn,
            &qh,
        );

        // A full repaint must be scheduled immediately: the stale frame callback is cleared
        // (so the frame loop is unblocked), caches invalidated, atlas marked for full upload,
        // and a redraw flag is set, without waiting for input.
        assert!(app.frame_callback.is_none());
        assert!(app.frame_callback_scheduled_at.is_none());
        assert!(app.needs_redraw);
        assert!(app.atlas.full_upload);
        assert!(app.atlas.dirty);
    }

    #[test]
    fn keyboard_enter_forces_redraw_and_recovers_from_lock_screen() {
        let (conn, _queue, qh, registry, _server, mut app) = test_app();
        with_window(&mut app, &registry, &qh);
        let seat = registry.bind::<WlSeat, _, _>(1, 5, &qh, ());
        let keyboard = seat.get_keyboard(&qh, ());
        app.wayland.keyboard = Some(keyboard.clone());

        let surface = app.wayland.surface.clone().expect("wl_surface bound");

        // Simulate post-lock state: surface remained on output (no wl_surface.enter emitted),
        // but frame callback is in-flight and needs_redraw is false.
        app.needs_redraw = false;
        app.atlas.full_upload = false;
        app.atlas.dirty = false;
        let pending_cb = surface.frame(&qh, ());
        app.frame_callback = Some(pending_cb);
        app.frame_callback_scheduled_at = Some(std::time::Instant::now());
        conn.flush().expect("flush");

        // Unlock: River/compositor gives back keyboard focus via wl_keyboard.enter.
        <AppState as wayland_client::Dispatch<
            wayland_client::protocol::wl_keyboard::WlKeyboard,
            (),
        >>::event(
            &mut app,
            &keyboard,
            wayland_client::protocol::wl_keyboard::Event::Enter {
                serial: 42,
                surface,
                keys: Vec::new(),
            },
            &(),
            &conn,
            &qh,
        );

        // A full repaint must be scheduled: frame callback unblocked, caches invalidated,
        // and atlas flagged for full re-upload so no text disappears.
        assert!(app.frame_callback.is_none());
        assert!(app.frame_callback_scheduled_at.is_none());
        assert!(app.needs_redraw);
        assert!(app.atlas.full_upload);
        assert!(app.atlas.dirty);
    }

    #[test]
    fn stalled_frame_callback_times_out_and_allows_redraw() {
        let (conn, _queue, qh, registry, _server, mut app) = test_app();
        with_window(&mut app, &registry, &qh);
        let surface = app.wayland.surface.clone().expect("wl_surface bound");

        app.needs_redraw = true;
        let pending_cb = surface.frame(&qh, ());
        app.frame_callback = Some(pending_cb);
        app.frame_callback_scheduled_at =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(300));
        conn.flush().expect("flush");

        // When 250ms has elapsed without Done, should_render_frame must clear the
        // stalled callback and return true so rendering does not deadlock.
        assert!(app.should_render_frame());
        assert!(app.frame_callback.is_none());
        assert!(app.frame_callback_scheduled_at.is_none());
    }

    #[test]
    fn adapter_module_paths_stay_reachable() {
        use crate::input::pointer::{find_url_at_col, find_url_in_grid, x11_button_index};
        use crate::wayland::clipboard::best_text_mime;
        use crate::wayland::window::WindowState as WindowModuleState;

        // The window adapter must expose the lifecycle enum under its own module path.
        assert_eq!(WindowModuleState::default(), WindowState::Unmapped);
        // The clipboard adapter owns MIME negotiation.
        assert_eq!(
            best_text_mime(&["text/plain".to_string()]),
            Some("text/plain")
        );
        // The seat shim keeps re-exporting the pointer grid helpers.
        let helpers = (find_url_at_col, find_url_in_grid, x11_button_index);
        let _ = helpers;
    }

    #[test]
    fn keyboard_capability_churn_rebinds_the_keyboard() {
        fn send_capabilities(
            server: &mut UnixStream,
            conn: &Connection,
            queue: &mut wayland_client::EventQueue<AppState>,
            app: &mut AppState,
            seat_id: u32,
            caps: u32,
        ) {
            write_words(server, &[seat_id, 12 << 16, caps]);
            dispatch_wire(conn, queue, app);
        }

        let (conn, mut queue, qh, registry, mut server, mut app) = test_app();
        // A legacy seat creates a wl_keyboard that predates the `release` request (version 3).
        let seat = registry.bind::<WlSeat, _, _>(1, 2, &qh, ());
        let seat_id = seat.id().protocol_id();

        let keyboard_capability = 2;
        send_capabilities(
            &mut server,
            &conn,
            &mut queue,
            &mut app,
            seat_id,
            keyboard_capability,
        );
        let first = app.wayland.keyboard.clone().expect("keyboard bound");

        // Capability removal must drop the stale handle even for pre-v3 keyboards,
        // otherwise a re-advertised keyboard capability never rebinds.
        send_capabilities(&mut server, &conn, &mut queue, &mut app, seat_id, 0);
        assert!(app.wayland.keyboard.is_none());

        send_capabilities(
            &mut server,
            &conn,
            &mut queue,
            &mut app,
            seat_id,
            keyboard_capability,
        );
        let second = app.wayland.keyboard.clone().expect("keyboard rebound");
        assert_ne!(first.id().protocol_id(), second.id().protocol_id());
    }
}
