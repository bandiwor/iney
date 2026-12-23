//! Pure-Rust Linux event reactor (`io_uring` primary + automatic `epoll` fallback + `eventfd`).

mod epoll;
mod io_uring;

use std::io;
use std::os::fd::RawFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::{Event, Interest, ReactorKind, Token, WakeBackend, WakerHandle};
use epoll::EpollBackend;
use io_uring::IoUringBackend;

pub(super) struct EventFd {
    fd: RawFd,
    signaled: AtomicBool,
}

impl EventFd {
    fn new() -> io::Result<Arc<Self>> {
        // SAFETY: eventfd syscall with valid flags.
        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Arc::new(Self {
            fd,
            signaled: AtomicBool::new(false),
        }))
    }

    fn drain(&self) {
        let mut buf = 0_u64;
        // SAFETY: reading 8 bytes from a valid non-blocking eventfd.
        unsafe {
            let _ = libc::read(self.fd, (&raw mut buf).cast(), size_of::<u64>());
        }
        // Clear after draining so any wake that coalesced prior to this point is served by the
        // current poll's `woke = true` return, and any subsequent wake writes a fresh notification.
        self.signaled.store(false, Ordering::SeqCst);
    }
}

impl WakeBackend for EventFd {
    fn wake(&self) {
        if self.signaled.swap(true, Ordering::SeqCst) {
            return;
        }
        let one = 1_u64;
        // SAFETY: writing an 8-byte increment to a live eventfd is thread-safe and lock-free.
        unsafe {
            let _ = libc::write(self.fd, (&raw const one).cast(), size_of::<u64>());
        }
    }
}

impl Drop for EventFd {
    fn drop(&mut self) {
        // SAFETY: EventFd uniquely owns `self.fd` until the final Arc drops.
        unsafe {
            libc::close(self.fd);
        }
    }
}

pub(super) fn interest_to_poll_mask(interest: Interest) -> u32 {
    let mut mask = 0_u32;
    if interest.is_readable() {
        mask |= libc::POLLIN as u32;
    }
    if interest.is_writable() {
        mask |= libc::POLLOUT as u32;
    }
    mask
}

pub(crate) enum LinuxReactor {
    IoUring(IoUringBackend),
    Epoll(EpollBackend),
}

impl std::fmt::Debug for LinuxReactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinuxReactor")
            .field("kind", &self.kind())
            .finish()
    }
}

impl LinuxReactor {
    pub fn new() -> io::Result<Self> {
        match IoUringBackend::new() {
            Ok(ring) => Ok(Self::IoUring(ring)),
            Err(_) => Ok(Self::Epoll(EpollBackend::new()?)),
        }
    }

    pub fn new_epoll() -> io::Result<Self> {
        Ok(Self::Epoll(EpollBackend::new()?))
    }

    pub fn kind(&self) -> ReactorKind {
        match self {
            Self::IoUring(_) => ReactorKind::IoUring,
            Self::Epoll(_) => ReactorKind::Epoll,
        }
    }

    pub fn waker(&self) -> WakerHandle {
        match self {
            Self::IoUring(r) => r.waker(),
            Self::Epoll(r) => r.waker(),
        }
    }

    pub fn register(&mut self, fd: RawFd, token: Token, interest: Interest) -> io::Result<()> {
        match self {
            Self::IoUring(r) => r.register(fd, token, interest),
            Self::Epoll(r) => r.register(fd, token, interest),
        }
    }

    pub fn modify(&mut self, fd: RawFd, token: Token, interest: Interest) -> io::Result<()> {
        match self {
            Self::IoUring(r) => {
                r.modify(fd, token, interest);
                Ok(())
            }
            Self::Epoll(r) => r.modify(fd, token, interest),
        }
    }

    pub fn deregister(&mut self, fd: RawFd, token: Token) -> io::Result<()> {
        match self {
            Self::IoUring(r) => {
                r.deregister(token);
                Ok(())
            }
            Self::Epoll(r) => r.deregister(fd, token),
        }
    }

    pub fn poll(&mut self, events: &mut Vec<Event>, timeout: Option<Duration>) -> io::Result<bool> {
        match self {
            Self::IoUring(r) => r.poll(events, timeout),
            Self::Epoll(r) => r.poll(events, timeout),
        }
    }
}
