//! Wayland `wl_shm` shared-memory pixel buffer pool with double/multi-buffering.
//!
//! Replaces EGL/OpenGL window surfaces with anonymous `memfd` mappings attached directly
//! to `wl_surface` via `wl_shm_pool` / `wl_buffer`. Because pixel storage stays in host
//! RAM and is re-committed on every frame, screen lock/unlock and GPU resets can never
//! wipe cached glyph textures.

#![allow(unsafe_code)]
// Removed when `Renderer` switches over to `ShmBufferPool` in the cutover commit.
#![allow(dead_code)]

use std::num::NonZeroUsize;
use std::os::fd::{AsFd, OwnedFd};
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use nix::sys::memfd::{MFdFlags, memfd_create};
use nix::sys::mman::{MapFlags, ProtFlags, mmap, munmap};
use nix::unistd::ftruncate;
use wayland_client::QueueHandle;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_shm::{Format, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;

use crate::error::RenderError;
use crate::event_loop::AppState;

/// Hard cap on simultaneous SHM slots so misbehaving compositors cannot grow memory unboundedly.
const MAX_SHM_SLOTS: usize = 4;

/// Anonymous shared-memory backing store mapped read/write as `XRGB8888` `u32` pixels.
pub struct ShmMapping {
    fd: OwnedFd,
    ptr: NonNull<u32>,
    byte_len: usize,
    width: u32,
    height: u32,
}

impl ShmMapping {
    /// Allocates and maps a `width x height` 32-bit pixel buffer backed by `memfd_create`.
    ///
    /// # Errors
    /// Returns [`RenderError::InvalidDimensions`] for zero or overflowing dimensions, or
    /// [`RenderError::Gl`] if `memfd_create`, `ftruncate`, or `mmap` fails.
    pub fn new(width: u32, height: u32) -> Result<Self, RenderError> {
        let byte_len = checked_buffer_byte_len(width, height)?;
        let non_zero_len =
            NonZeroUsize::new(byte_len).ok_or(RenderError::InvalidDimensions(width, height))?;

        let fd = memfd_create(c"ftty-shm", MFdFlags::MFD_CLOEXEC)
            .map_err(|e| RenderError::Gl(format!("memfd_create failed: {e}")))?;

        let file_len =
            i64::try_from(byte_len).map_err(|_| RenderError::InvalidDimensions(width, height))?;
        ftruncate(&fd, file_len)
            .map_err(|e| RenderError::Gl(format!("ftruncate({byte_len}) failed: {e}")))?;

        // SAFETY: `fd` is a freshly sized anonymous memfd owned by this struct; requesting a
        // shared RW mapping of `non_zero_len` bytes returns page-aligned memory suitable for `u32`.
        let raw_ptr = unsafe {
            mmap(
                None,
                non_zero_len,
                ProtFlags::PROT_READ | ProtFlags::PROT_WRITE,
                MapFlags::MAP_SHARED,
                &fd,
                0,
            )
        }
        .map_err(|e| RenderError::Gl(format!("mmap({byte_len}) failed: {e}")))?;

        Ok(Self {
            fd,
            ptr: raw_ptr.cast::<u32>(),
            byte_len,
            width,
            height,
        })
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    #[must_use]
    pub const fn stride_bytes(&self) -> i32 {
        (self.width as i32) * 4
    }

    #[must_use]
    pub const fn byte_len(&self) -> usize {
        self.byte_len
    }

    /// Returns a mutable slice over the mapped `XRGB8888` pixels (`width * height` elements).
    pub fn pixels_mut(&mut self) -> &mut [u32] {
        let len = (self.width as usize) * (self.height as usize);
        // SAFETY: `self.ptr` is page-aligned, non-null, uniquely borrowed via `&mut self`,
        // and covers `self.byte_len == len * 4` mapped bytes for the lifetime of `self`.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), len) }
    }

    /// Returns an immutable slice over the mapped pixels.
    #[must_use]
    pub fn pixels(&self) -> &[u32] {
        let len = (self.width as usize) * (self.height as usize);
        // SAFETY: `self.ptr` covers `len` initialized/zeroed `u32` pixels for the lifetime of `self`.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), len) }
    }
}

impl Drop for ShmMapping {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` and `self.byte_len` came directly from `mmap` in `ShmMapping::new`
        // and are unmapped exactly once before `self.fd` closes.
        let _ = unsafe { munmap(self.ptr.cast(), self.byte_len) };
    }
}

/// Computes `width * height * 4` while enforcing Wayland `i32` stride/size bounds.
pub fn checked_buffer_byte_len(width: u32, height: u32) -> Result<usize, RenderError> {
    if width == 0 || height == 0 {
        return Err(RenderError::InvalidDimensions(width, height));
    }
    let stride = width
        .checked_mul(4)
        .filter(|&s| s <= i32::MAX as u32)
        .ok_or(RenderError::InvalidDimensions(width, height))?;
    let total = (stride as usize)
        .checked_mul(height as usize)
        .filter(|&b| b <= i32::MAX as usize)
        .ok_or(RenderError::InvalidDimensions(width, height))?;
    Ok(total)
}

/// One Wayland `wl_buffer` paired with its host-mapped `ShmMapping` and busy flag.
pub struct ShmSlot {
    mapping: ShmMapping,
    pool: WlShmPool,
    buffer: WlBuffer,
    busy: Arc<AtomicBool>,
}

impl ShmSlot {
    fn new(
        shm: &WlShm,
        qh: &QueueHandle<AppState>,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        let mapping = ShmMapping::new(width, height)?;
        let pool_size = i32::try_from(mapping.byte_len())
            .map_err(|_| RenderError::InvalidDimensions(width, height))?;
        let pool = shm.create_pool(mapping.fd.as_fd(), pool_size, qh, ());
        let busy = Arc::new(AtomicBool::new(false));
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            mapping.stride_bytes(),
            Format::Xrgb8888,
            qh,
            Arc::clone(&busy),
        );
        Ok(Self {
            mapping,
            pool,
            buffer,
            busy,
        })
    }

    #[must_use]
    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    /// Marks this buffer as owned by the compositor until `wl_buffer.release` arrives.
    pub fn mark_busy(&self) {
        self.busy.store(true, Ordering::Release);
    }

    #[must_use]
    pub fn wl_buffer(&self) -> &WlBuffer {
        &self.buffer
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.mapping.width()
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.mapping.height()
    }

    #[must_use]
    pub const fn stride_bytes(&self) -> i32 {
        self.mapping.stride_bytes()
    }

    pub fn pixels_mut(&mut self) -> &mut [u32] {
        self.mapping.pixels_mut()
    }
}

impl Drop for ShmSlot {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}

/// Manages a small pool of same-sized `ShmSlot`s for tear-free double buffering.
#[derive(Default)]
pub struct ShmBufferPool {
    slots: Vec<ShmSlot>,
    size: [u32; 2],
}

impl ShmBufferPool {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            size: [0, 0],
        }
    }

    /// Discards all allocated SHM buffers (used on resize or forced cache reset).
    pub fn clear(&mut self) {
        self.slots.clear();
        self.size = [0, 0];
    }

    /// Acquires a writable `ShmSlot` matching `size`, allocating a fresh slot if needed.
    ///
    /// # Errors
    /// Returns [`RenderError`] if dimensions are invalid or shared memory allocation fails.
    pub fn acquire(
        &mut self,
        shm: &WlShm,
        qh: &QueueHandle<AppState>,
        size: [u32; 2],
    ) -> Result<&mut ShmSlot, RenderError> {
        if self.size != size {
            self.slots.clear();
            self.size = size;
        }

        if let Some(idx) = self.slots.iter().position(|slot| !slot.is_busy()) {
            return Ok(&mut self.slots[idx]);
        }

        if self.slots.len() < MAX_SHM_SLOTS {
            let slot = ShmSlot::new(shm, qh, size[0], size[1])?;
            self.slots.push(slot);
            let last = self.slots.len() - 1;
            return Ok(&mut self.slots[last]);
        }

        // All slots are still marked busy by a slow compositor; reuse slot 0 rather than OOM.
        Ok(&mut self.slots[0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_buffer_byte_len_rejects_zero_and_overflow() {
        assert!(checked_buffer_byte_len(0, 100).is_err());
        assert!(checked_buffer_byte_len(100, 0).is_err());
        assert!(checked_buffer_byte_len(u32::MAX, 2).is_err());
        assert_eq!(checked_buffer_byte_len(800, 600).unwrap(), 800 * 600 * 4);
    }

    #[test]
    fn shm_mapping_allocates_zeroed_rw_buffer() {
        let mut mapping = ShmMapping::new(64, 32).expect("allocate shm mapping");
        assert_eq!(mapping.width(), 64);
        assert_eq!(mapping.height(), 32);
        assert_eq!(mapping.stride_bytes(), 256);
        assert_eq!(mapping.pixels().len(), 64 * 32);
        assert!(mapping.pixels().iter().all(|&px| px == 0));

        mapping.pixels_mut()[0] = 0xFF11_2233;
        mapping.pixels_mut()[64 * 32 - 1] = 0xFF44_5566;
        assert_eq!(mapping.pixels()[0], 0xFF11_2233);
        assert_eq!(mapping.pixels()[64 * 32 - 1], 0xFF44_5566);
    }
}
