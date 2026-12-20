//! Linux `epoll` fallback reactor backend for restricted containers/sandboxes.

use std::io;
use std::os::fd::RawFd;
use std::ptr;
use std::sync::Arc;
use std::time::Duration;

use super::EventFd;
use crate::{Event, Interest, Token, WAKE_TOKEN, WakerHandle};

pub(crate) struct EpollBackend {
    ep_fd: RawFd,
    eventfd: Arc<EventFd>,
    buf: Vec<libc::epoll_event>,
}

impl EpollBackend {
    pub(super) fn new() -> io::Result<Self> {
        // SAFETY: valid epoll_create1 flag.
        let ep_fd = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
        if ep_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let eventfd = match EventFd::new() {
            Ok(e) => e,
            Err(err) => {
                // SAFETY: closing newly opened epoll fd on failure.
                unsafe { libc::close(ep_fd) };
                return Err(err);
            }
        };

        let mut ev = libc::epoll_event {
            events: libc::EPOLLIN as u32,
            u64: WAKE_TOKEN.0,
        };
        // SAFETY: registering owned eventfd on owned epoll fd.
        let rc = unsafe { libc::epoll_ctl(ep_fd, libc::EPOLL_CTL_ADD, eventfd.fd, &raw mut ev) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            // SAFETY: closing owned epoll fd on failure.
            unsafe { libc::close(ep_fd) };
            return Err(err);
        }

        Ok(Self {
            ep_fd,
            eventfd,
            buf: vec![libc::epoll_event { events: 0, u64: 0 }; 64],
        })
    }

    pub(super) fn waker(&self) -> WakerHandle {
        let efd = Arc::clone(&self.eventfd);
        WakerHandle { inner: efd }
    }

    fn epoll_flags(interest: Interest) -> u32 {
        let mut flags = 0_u32;
        if interest.is_readable() {
            flags |= libc::EPOLLIN as u32;
        }
        if interest.is_writable() {
            flags |= libc::EPOLLOUT as u32;
        }
        flags
    }

    pub(super) fn register(
        &mut self,
        fd: RawFd,
        token: Token,
        interest: Interest,
    ) -> io::Result<()> {
        let mut ev = libc::epoll_event {
            events: Self::epoll_flags(interest),
            u64: token.0,
        };
        // SAFETY: valid epoll_ctl parameters.
        let rc = unsafe { libc::epoll_ctl(self.ep_fd, libc::EPOLL_CTL_ADD, fd, &raw mut ev) };
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub(super) fn modify(&mut self, fd: RawFd, token: Token, interest: Interest) -> io::Result<()> {
        let mut ev = libc::epoll_event {
            events: Self::epoll_flags(interest),
            u64: token.0,
        };
        // SAFETY: valid epoll_ctl parameters.
        let rc = unsafe { libc::epoll_ctl(self.ep_fd, libc::EPOLL_CTL_MOD, fd, &raw mut ev) };
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub(super) fn deregister(&mut self, fd: RawFd, _token: Token) -> io::Result<()> {
        // SAFETY: valid epoll_ctl delete call.
        let rc = unsafe { libc::epoll_ctl(self.ep_fd, libc::EPOLL_CTL_DEL, fd, ptr::null_mut()) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ENOENT) {
                return Ok(());
            }
            Err(err)
        } else {
            Ok(())
        }
    }

    pub(super) fn poll(
        &mut self,
        events: &mut Vec<Event>,
        timeout: Option<Duration>,
    ) -> io::Result<bool> {
        events.clear();
        let deadline = timeout.map(|d| std::time::Instant::now() + d);

        let n = loop {
            let remaining =
                deadline.map(|dl| dl.saturating_duration_since(std::time::Instant::now()));
            let mut ts = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            let ts_ptr = match remaining {
                None => ptr::null::<libc::timespec>(),
                Some(d) => {
                    ts.tv_sec = d.as_secs().min(i64::MAX as u64) as libc::time_t;
                    ts.tv_nsec = libc::c_long::from(d.subsec_nanos());
                    &raw const ts
                }
            };
            // Prefer `epoll_pwait2` (Linux 5.11+) for exact nanosecond timeouts without ms truncation.
            // SAFETY: valid epoll fd, writable event buffer, valid optional timespec pointer.
            let mut rc = unsafe {
                libc::syscall(
                    libc::SYS_epoll_pwait2,
                    self.ep_fd,
                    self.buf.as_mut_ptr(),
                    self.buf.len() as i32,
                    ts_ptr,
                    ptr::null::<libc::sigset_t>(),
                    size_of::<libc::sigset_t>(),
                )
            } as i32;

            if rc < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ENOSYS) {
                let timeout_ms: i32 = match remaining {
                    None => -1,
                    Some(d) if d.is_zero() => 0,
                    Some(d) => d.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32,
                };
                // SAFETY: valid epoll fd and writable buffer slice.
                rc = unsafe {
                    libc::epoll_wait(
                        self.ep_fd,
                        self.buf.as_mut_ptr(),
                        self.buf.len() as i32,
                        timeout_ms,
                    )
                };
            }
            if rc >= 0 {
                break rc as usize;
            }
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return Err(err);
        };

        let mut woke = false;
        for ev in &self.buf[..n] {
            if ev.u64 == WAKE_TOKEN.0 {
                self.eventfd.drain();
                woke = true;
                continue;
            }
            let mask = ev.events;
            events.push(Event {
                token: Token(ev.u64),
                readable: (mask & (libc::EPOLLIN as u32)) != 0,
                writable: (mask & (libc::EPOLLOUT as u32)) != 0,
                error: (mask & (libc::EPOLLERR as u32)) != 0,
                hangup: (mask & ((libc::EPOLLHUP | libc::EPOLLRDHUP) as u32)) != 0,
            });
        }
        Ok(woke)
    }
}

impl Drop for EpollBackend {
    fn drop(&mut self) {
        // SAFETY: EpollBackend uniquely owns `self.ep_fd`.
        unsafe {
            libc::close(self.ep_fd);
        }
    }
}
