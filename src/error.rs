//! Domain-specific error types for Wayland protocol handling and SHM/pixman rendering.

use std::fmt;
use std::io;

/// Top-level domain error enum encapsulating ftty runtime failure modes.
#[derive(Debug)]
pub enum FttyError {
    /// Wayland connection, protocol dispatch, or window state machine violation.
    Wayland(WaylandError),
    /// Wayland SHM buffer allocation or pixman rendering failure.
    Render(RenderError),
    /// General I/O, PTY, font, or configuration system call failure.
    Io(io::Error),
}

impl fmt::Display for FttyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wayland(err) => write!(f, "Wayland error: {err}"),
            Self::Render(err) => write!(f, "Render error: {err}"),
            Self::Io(err) => write!(f, "I/O error: {err}"),
        }
    }
}

impl std::error::Error for FttyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Wayland(err) => Some(err),
            Self::Render(err) => Some(err),
            Self::Io(err) => Some(err),
        }
    }
}

impl From<WaylandError> for FttyError {
    fn from(err: WaylandError) -> Self {
        Self::Wayland(err)
    }
}

impl From<RenderError> for FttyError {
    fn from(err: RenderError) -> Self {
        Self::Render(err)
    }
}

impl From<io::Error> for FttyError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<FttyError> for io::Error {
    fn from(err: FttyError) -> Self {
        match err {
            FttyError::Wayland(e) => e.into(),
            FttyError::Render(e) => e.into(),
            FttyError::Io(e) => e,
        }
    }
}

/// Errors originating from Wayland client connection and protocol state machines.
#[derive(Debug)]
pub enum WaylandError {
    /// Required Wayland global interface not advertised by compositor.
    MissingGlobal(&'static str),
    /// Attempted action before window surface was created.
    WindowNotCreated,
    /// Invalid window lifecycle transition.
    InvalidStateTransition {
        from: &'static str,
        to: &'static str,
    },
    /// Wayland queue dispatch error.
    Dispatch(String),
}

impl fmt::Display for WaylandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingGlobal(name) => write!(f, "required Wayland global missing: {name}"),
            Self::WindowNotCreated => write!(f, "Wayland window surface not created"),
            Self::InvalidStateTransition { from, to } => {
                write!(f, "invalid window state transition from {from} to {to}")
            }
            Self::Dispatch(msg) => write!(f, "Wayland dispatch error: {msg}"),
        }
    }
}

impl std::error::Error for WaylandError {}

impl From<WaylandError> for io::Error {
    fn from(err: WaylandError) -> Self {
        match err {
            WaylandError::MissingGlobal(name) => {
                io::Error::new(io::ErrorKind::NotFound, format!("missing global: {name}"))
            }
            WaylandError::WindowNotCreated => {
                io::Error::new(io::ErrorKind::NotConnected, err.to_string())
            }
            WaylandError::InvalidStateTransition { .. } => {
                io::Error::new(io::ErrorKind::InvalidInput, err.to_string())
            }
            WaylandError::Dispatch(msg) => io::Error::other(msg),
        }
    }
}

/// Errors originating from Wayland SHM buffer allocation or pixman rendering.
#[derive(Debug)]
pub enum RenderError {
    /// Invalid window dimensions (e.g. non-positive or exceeding maximum integer range).
    InvalidDimensions(u32, u32),
    /// Window surface or staged SHM frame is not initialized.
    SurfaceNotInitialized,
    /// Shared memory (`memfd_create`, `ftruncate`, `mmap`) or pixman failure.
    Shm(String),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDimensions(w, h) => write!(f, "invalid render dimensions: {w}x{h}"),
            Self::SurfaceNotInitialized => write!(f, "render surface is not initialized"),
            Self::Shm(msg) => write!(f, "SHM/pixman render error: {msg}"),
        }
    }
}

impl std::error::Error for RenderError {}

impl From<RenderError> for io::Error {
    fn from(err: RenderError) -> Self {
        match err {
            RenderError::InvalidDimensions(w, h) => io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid dimensions: {w}x{h}"),
            ),
            _ => io::Error::other(err.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;
    use std::io::ErrorKind;

    #[test]
    fn test_ftty_error_display_source_and_io_conversion() {
        let ftty_wayland: FttyError = WaylandError::MissingGlobal("wl_compositor").into();
        assert_eq!(
            ftty_wayland.to_string(),
            "Wayland error: required Wayland global missing: wl_compositor"
        );
        assert!(ftty_wayland.source().is_some());
        let io_wl: io::Error = ftty_wayland.into();
        assert_eq!(io_wl.kind(), ErrorKind::NotFound);

        let ftty_render: FttyError = RenderError::SurfaceNotInitialized.into();
        assert_eq!(
            ftty_render.to_string(),
            "Render error: render surface is not initialized"
        );
        assert!(ftty_render.source().is_some());

        let ftty_io: FttyError = io::Error::new(ErrorKind::NotFound, "file not found").into();
        assert_eq!(ftty_io.to_string(), "I/O error: file not found");
        assert!(ftty_io.source().is_some());
        let io_back: io::Error = ftty_io.into();
        assert_eq!(io_back.kind(), ErrorKind::NotFound);
    }

    #[test]
    fn test_wayland_and_render_error_variants() {
        let win_err: io::Error = WaylandError::WindowNotCreated.into();
        assert_eq!(win_err.kind(), ErrorKind::NotConnected);

        let trans_err = WaylandError::InvalidStateTransition {
            from: "Uninitialized",
            to: "Ready",
        };
        assert!(trans_err.to_string().contains("Uninitialized"));
        assert_eq!(io::Error::from(trans_err).kind(), ErrorKind::InvalidInput);

        let dispatch_err: io::Error = WaylandError::Dispatch("broken pipe".into()).into();
        assert_eq!(dispatch_err.to_string(), "broken pipe");

        let dim_err: io::Error = RenderError::InvalidDimensions(0, 100).into();
        assert_eq!(dim_err.kind(), ErrorKind::InvalidInput);

        let shm_err: io::Error = RenderError::Shm("mmap failed".into()).into();
        assert!(shm_err.to_string().contains("mmap failed"));
    }
}
