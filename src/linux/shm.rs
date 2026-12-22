//! Shared memory with the compositor (memfd + mmap) and a timed Wayland event wait.

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{MemfdFlags, ftruncate, memfd_create};
use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};
use wayland_client::EventQueue;
use wayland_client::backend::{ReadEventsGuard, WaylandError};

fn would_block(e: &WaylandError) -> bool {
    matches!(e, WaylandError::Io(io) if io.kind() == std::io::ErrorKind::WouldBlock)
}

/// Reads whatever is in the socket. Nothing there is not an error: `poll` can wake up without data, and it happens in
/// Hyprland (the capsule was closing with «Resource temporarily unavailable»).
pub fn read_events(guard: ReadEventsGuard) -> Result<(), String> {
    match guard.read() {
        Ok(_) => Ok(()),
        Err(e) if would_block(&e) => Ok(()),
        Err(e) => Err(format!("wayland: {e}")),
    }
}

/// Sends the pending data to the compositor. False if the socket is full: the rest is sent when it can be written.
pub fn flush(result: Result<(), WaylandError>) -> Result<bool, String> {
    match result {
        Ok(()) => Ok(true),
        Err(e) if would_block(&e) => Ok(false),
        Err(e) => Err(format!("wayland: {e}")),
    }
}

pub struct Shm {
    fd: OwnedFd,
    ptr: *mut u8,
    len: usize,
}

// The pointer is from a private projection that is only touched by the owner of the `Shm`.
unsafe impl Send for Shm {}

impl Shm {
    pub fn new(len: usize) -> Result<Shm, String> {
        let fd = memfd_create(crate::brand::TECH, MemfdFlags::CLOEXEC).map_err(|e| format!("memfd: {e}"))?;
        ftruncate(&fd, len as u64).map_err(|e| format!("memfd: {e}"))?;
        // SAFETY: a new projection of a private file, of the size just assigned.
        let ptr = unsafe { mmap(std::ptr::null_mut(), len, ProtFlags::READ | ProtFlags::WRITE, MapFlags::SHARED, &fd, 0) }
            .map_err(|e| format!("mmap: {e}"))?;
        Ok(Shm { fd, ptr: ptr.cast(), len })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn bytes(&self) -> &[u8] {
        // SAFETY: the projection lives as long as `self` and measures `len`.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    pub fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: like `bytes`, with exclusive access via `&mut self`.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}

impl Drop for Shm {
    fn drop(&mut self) {
        // SAFETY: the projection made in `new`, once.
        unsafe {
            let _ = munmap(self.ptr.cast(), self.len);
        }
    }
}

/// Dispatches whatever arrives in at most `ms`. Err if the connection to the compositor was lost.
pub fn dispatch_for<S>(queue: &mut EventQueue<S>, state: &mut S, ms: f64) -> Result<(), String> {
    queue.dispatch_pending(state).map_err(|e| format!("wayland: {e}"))?;
    let sent = flush(queue.flush())?;
    if let Some(guard) = queue.prepare_read() {
        let ready = {
            let fd = guard.connection_fd();
            let flags = if sent { PollFlags::IN } else { PollFlags::IN | PollFlags::OUT };
            let mut fds = [PollFd::new(&fd, flags)];
            let ms = ms.max(0.0);
            let timeout = Timespec { tv_sec: (ms / 1000.0) as i64, tv_nsec: ((ms % 1000.0) * 1e6) as i64 };
            match poll(&mut fds, Some(&timeout)) {
                Ok(n) => n > 0,
                Err(rustix::io::Errno::INTR) => false,
                Err(e) => return Err(format!("wayland: {e}")),
            }
        };
        if ready {
            read_events(guard)?;
        }
    }
    if !sent {
        flush(queue.flush())?;
    }
    queue.dispatch_pending(state).map_err(|e| format!("wayland: {e}"))?;
    Ok(())
}
