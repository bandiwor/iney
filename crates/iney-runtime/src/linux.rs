//! Linux event reactor: pure-Rust `io_uring` (multishot poll + nanosecond `EXT_ARG` timeouts)
//! with transparent `epoll` fallback and lock-free `eventfd` cross-thread wakeups.

use std::collections::HashMap;
use std::io;
use std::os::fd::RawFd;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use crate::{Event, Interest, ReactorKind, Token, WAKE_TOKEN, WakeBackend, WakerHandle};

const CANCEL_USER_DATA: u64 = u64::MAX - 1;

/// Owned `eventfd` wrapper shared safely between the reactor and all `WakerHandle` clones.
struct EventFd {
    fd: RawFd,
}

impl EventFd {
    fn new() -> io::Result<Arc<Self>> {
        // SAFETY: eventfd syscall with valid flags.
        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Arc::new(Self { fd }))
    }

    fn drain(&self) {
        let mut buf = 0_u64;
        // SAFETY: reading 8 bytes from a valid non-blocking eventfd.
        unsafe {
            let _ = libc::read(self.fd, (&raw mut buf).cast(), size_of::<u64>());
        }
    }
}

impl WakeBackend for EventFd {
    fn wake(&self) {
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

#[inline]
fn interest_to_poll_mask(interest: Interest) -> u32 {
    let mut mask = 0_u32;
    if interest.is_readable() {
        mask |= libc::POLLIN as u32;
    }
    if interest.is_writable() {
        mask |= libc::POLLOUT as u32;
    }
    mask
}

// ============================================================================
// Pure-Rust Linux io_uring ABI (verified against /usr/include/linux/io_uring.h)
// ============================================================================

const IORING_OP_POLL_ADD: u8 = 6;
const IORING_OP_POLL_REMOVE: u8 = 7;

const IORING_POLL_ADD_MULTI: u32 = 1 << 0;
const IORING_CQE_F_MORE: u32 = 1 << 1;

const IORING_FEAT_SINGLE_MMAP: u32 = 1 << 0;
const IORING_FEAT_EXT_ARG: u32 = 1 << 8;

const IORING_OFF_SQ_RING: i64 = 0;
const IORING_OFF_CQ_RING: i64 = 0x0800_0000;
const IORING_OFF_SQES: i64 = 0x1000_0000;

const IORING_ENTER_GETEVENTS: u32 = 1 << 0;
const IORING_ENTER_EXT_ARG: u32 = 1 << 3;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct IoSqringOffsets {
    head: u32,
    tail: u32,
    ring_mask: u32,
    ring_entries: u32,
    flags: u32,
    dropped: u32,
    array: u32,
    resv1: u32,
    user_addr: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct IoCqringOffsets {
    head: u32,
    tail: u32,
    ring_mask: u32,
    ring_entries: u32,
    overflow: u32,
    cqes: u32,
    flags: u32,
    resv1: u32,
    user_addr: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct IoUringParams {
    sq_entries: u32,
    cq_entries: u32,
    flags: u32,
    sq_thread_cpu: u32,
    sq_thread_idle: u32,
    features: u32,
    wq_fd: u32,
    resv: [u32; 3],
    sq_off: IoSqringOffsets,
    cq_off: IoCqringOffsets,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct IoUringSqe {
    opcode: u8,
    flags: u8,
    ioprio: u16,
    fd: i32,
    off_or_addr2: u64,
    addr: u64,
    len: u32,
    op_flags: u32,
    user_data: u64,
    buf_index: u16,
    personality: u16,
    splice_fd_in: i32,
    addr3: u64,
    _pad2: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct IoUringCqe {
    user_data: u64,
    res: i32,
    flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct KernelTimespec {
    tv_sec: i64,
    tv_nsec: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct IoUringGeteventsArg {
    sigmask: u64,
    sigmask_sz: u32,
    min_wait_usec: u32,
    ts: u64,
}

const _: () = {
    assert!(size_of::<IoUringSqe>() == 64);
    assert!(size_of::<IoUringCqe>() == 16);
    assert!(size_of::<IoUringGeteventsArg>() == 24);
};

pub(crate) struct IoUringBackend {
    ring_fd: RawFd,
    sq_ptr: *mut u8,
    sq_len: usize,
    cq_ptr: *mut u8,
    cq_len: usize,
    single_mmap: bool,
    sqes_ptr: *mut IoUringSqe,
    sqes_len: usize,

    sq_tail: *const AtomicU32,
    sq_ring_mask: u32,
    sq_array: *mut u32,

    cq_head: *const AtomicU32,
    cq_tail: *const AtomicU32,
    cq_ring_mask: u32,
    cqes: *const IoUringCqe,

    pending_sqes: u32,
    eventfd: Arc<EventFd>,
    registered: HashMap<Token, (RawFd, Interest)>,
}

impl IoUringBackend {
    fn new() -> io::Result<Self> {
        let mut params = IoUringParams::default();
        // SAFETY: invoking Linux io_uring_setup syscall with a zero-initialized params struct.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_io_uring_setup,
                128_u32,
                (&raw mut params).cast::<libc::c_void>(),
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let ring_fd = fd as RawFd;

        // Require EXT_ARG support (Linux 5.11+) so timeouts need zero extra SQEs.
        if (params.features & IORING_FEAT_EXT_ARG) == 0 {
            // SAFETY: closing newly created fd on unsupported kernel.
            unsafe { libc::close(ring_fd) };
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "kernel io_uring lacks IORING_FEAT_EXT_ARG",
            ));
        }

        let single_mmap = (params.features & IORING_FEAT_SINGLE_MMAP) != 0;
        let sq_ring_sz =
            params.sq_off.array as usize + (params.sq_entries as usize) * size_of::<u32>();
        let cq_ring_sz =
            params.cq_off.cqes as usize + (params.cq_entries as usize) * size_of::<IoUringCqe>();
        let sq_len = if single_mmap {
            sq_ring_sz.max(cq_ring_sz)
        } else {
            sq_ring_sz
        };

        // SAFETY: mapping SQ ring from valid io_uring fd.
        let sq_map = unsafe {
            libc::mmap(
                ptr::null_mut(),
                sq_len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_POPULATE,
                ring_fd,
                IORING_OFF_SQ_RING,
            )
        };
        if sq_map == libc::MAP_FAILED {
            let err = io::Error::last_os_error();
            // SAFETY: closing owned fd on error.
            unsafe { libc::close(ring_fd) };
            return Err(err);
        }
        let sq_ptr = sq_map.cast::<u8>();

        let (cq_ptr, cq_len) = if single_mmap {
            (sq_ptr, sq_len)
        } else {
            // SAFETY: mapping CQ ring from valid io_uring fd.
            let cq_map = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    cq_ring_sz,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED | libc::MAP_POPULATE,
                    ring_fd,
                    IORING_OFF_CQ_RING,
                )
            };
            if cq_map == libc::MAP_FAILED {
                let err = io::Error::last_os_error();
                // SAFETY: cleaning up previously mapped SQ ring and fd.
                unsafe {
                    libc::munmap(sq_ptr.cast(), sq_len);
                    libc::close(ring_fd);
                }
                return Err(err);
            }
            (cq_map.cast::<u8>(), cq_ring_sz)
        };

        let sqes_len = (params.sq_entries as usize) * size_of::<IoUringSqe>();
        // SAFETY: mapping SQE array from valid io_uring fd.
        let sqes_map = unsafe {
            libc::mmap(
                ptr::null_mut(),
                sqes_len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_POPULATE,
                ring_fd,
                IORING_OFF_SQES,
            )
        };
        if sqes_map == libc::MAP_FAILED {
            let err = io::Error::last_os_error();
            // SAFETY: cleaning up mapped rings and fd.
            unsafe {
                if !single_mmap {
                    libc::munmap(cq_ptr.cast(), cq_len);
                }
                libc::munmap(sq_ptr.cast(), sq_len);
                libc::close(ring_fd);
            }
            return Err(err);
        }

        let eventfd = match EventFd::new() {
            Ok(e) => e,
            Err(err) => {
                // SAFETY: cleaning up mapped rings and fd.
                unsafe {
                    libc::munmap(sqes_map, sqes_len);
                    if !single_mmap {
                        libc::munmap(cq_ptr.cast(), cq_len);
                    }
                    libc::munmap(sq_ptr.cast(), sq_len);
                    libc::close(ring_fd);
                }
                return Err(err);
            }
        };

        // SAFETY: offsets returned by the kernel are guaranteed aligned inside page-aligned mmaps.
        #[allow(clippy::cast_ptr_alignment)]
        let (sq_tail, sq_ring_mask, sq_array, cq_head, cq_tail, cq_ring_mask, cqes) = unsafe {
            let sq_tail = sq_ptr.add(params.sq_off.tail as usize).cast::<AtomicU32>();
            let sq_ring_mask = *sq_ptr.add(params.sq_off.ring_mask as usize).cast::<u32>();
            let sq_array = sq_ptr.add(params.sq_off.array as usize).cast::<u32>();
            let cq_head = cq_ptr.add(params.cq_off.head as usize).cast::<AtomicU32>();
            let cq_tail = cq_ptr.add(params.cq_off.tail as usize).cast::<AtomicU32>();
            let cq_ring_mask = *cq_ptr.add(params.cq_off.ring_mask as usize).cast::<u32>();
            let cqes = cq_ptr.add(params.cq_off.cqes as usize).cast::<IoUringCqe>();
            (
                sq_tail,
                sq_ring_mask,
                sq_array,
                cq_head,
                cq_tail,
                cq_ring_mask,
                cqes,
            )
        };

        let mut backend = Self {
            ring_fd,
            sq_ptr,
            sq_len,
            cq_ptr,
            cq_len,
            single_mmap,
            sqes_ptr: sqes_map.cast::<IoUringSqe>(),
            sqes_len,
            sq_tail,
            sq_ring_mask,
            sq_array,
            cq_head,
            cq_tail,
            cq_ring_mask,
            cqes,
            pending_sqes: 0,
            eventfd,
            registered: HashMap::new(),
        };

        // Arm multishot poll on our internal eventfd waker.
        let efd = backend.eventfd.fd;
        backend.push_poll_add(efd, WAKE_TOKEN, Interest::READABLE);
        Ok(backend)
    }

    fn push_sqe(&mut self, sqe: IoUringSqe) {
        // SAFETY: ring pointers remain valid for the lifetime of `self`.
        unsafe {
            let tail = (*self.sq_tail).load(Ordering::Relaxed);
            let idx = tail & self.sq_ring_mask;
            self.sqes_ptr.add(idx as usize).write(sqe);
            self.sq_array.add(idx as usize).write(idx);
            (*self.sq_tail).store(tail.wrapping_add(1), Ordering::Release);
        }
        self.pending_sqes += 1;
    }

    fn push_poll_add(&mut self, fd: RawFd, token: Token, interest: Interest) {
        let sqe = IoUringSqe {
            opcode: IORING_OP_POLL_ADD,
            fd,
            len: IORING_POLL_ADD_MULTI,
            op_flags: interest_to_poll_mask(interest),
            user_data: token.0,
            ..IoUringSqe::default()
        };
        self.push_sqe(sqe);
    }

    fn push_poll_remove(&mut self, token: Token) {
        let sqe = IoUringSqe {
            opcode: IORING_OP_POLL_REMOVE,
            addr: token.0,
            user_data: CANCEL_USER_DATA,
            ..IoUringSqe::default()
        };
        self.push_sqe(sqe);
    }

    fn waker(&self) -> WakerHandle {
        let efd = Arc::clone(&self.eventfd);
        WakerHandle { inner: efd }
    }

    fn register(&mut self, fd: RawFd, token: Token, interest: Interest) -> io::Result<()> {
        if self.registered.contains_key(&token) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "token already registered in io_uring reactor",
            ));
        }
        self.registered.insert(token, (fd, interest));
        self.push_poll_add(fd, token, interest);
        Ok(())
    }

    fn modify(&mut self, fd: RawFd, token: Token, interest: Interest) {
        self.push_poll_remove(token);
        self.registered.insert(token, (fd, interest));
        self.push_poll_add(fd, token, interest);
    }

    fn deregister(&mut self, token: Token) {
        if self.registered.remove(&token).is_some() {
            self.push_poll_remove(token);
        }
    }

    fn poll(&mut self, events: &mut Vec<Event>, timeout: Option<Duration>) -> io::Result<bool> {
        events.clear();

        let to_submit = self.pending_sqes;
        self.pending_sqes = 0;

        let zero_timeout = timeout == Some(Duration::ZERO);
        let min_complete = u32::from(!zero_timeout);

        let ts = timeout.map(|d| KernelTimespec {
            tv_sec: d.as_secs() as i64,
            tv_nsec: i64::from(d.subsec_nanos()),
        });

        let mut ext_arg = IoUringGeteventsArg {
            sigmask: 0,
            sigmask_sz: 0,
            min_wait_usec: 0,
            ts: ts
                .as_ref()
                .map_or(0, |t| (ptr::from_ref(t) as usize) as u64),
        };

        let (flags, arg_ptr, arg_sz) = if ts.is_some() {
            (
                IORING_ENTER_GETEVENTS | IORING_ENTER_EXT_ARG,
                (&raw mut ext_arg).cast::<libc::c_void>(),
                size_of::<IoUringGeteventsArg>(),
            )
        } else {
            (IORING_ENTER_GETEVENTS, ptr::null_mut(), 0)
        };

        loop {
            // SAFETY: valid ring_fd and ext_arg pointer valid for the duration of the syscall.
            let ret = unsafe {
                libc::syscall(
                    libc::SYS_io_uring_enter,
                    self.ring_fd,
                    to_submit,
                    min_complete,
                    flags,
                    arg_ptr,
                    arg_sz,
                )
            };
            if ret >= 0 {
                break;
            }
            let err = io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::EINTR) => {}
                Some(libc::ETIME) => break, // timeout elapsed cleanly
                _ => return Err(err),
            }
        }

        let mut woke = false;
        let mut rearm_waker = false;
        let mut rearm_tokens = Vec::new();

        // SAFETY: reading CQEs bounded by Acquire load of cq_tail, releasing cq_head afterwards.
        unsafe {
            let mut head = (*self.cq_head).load(Ordering::Relaxed);
            let tail = (*self.cq_tail).load(Ordering::Acquire);

            while head != tail {
                let cqe = *self.cqes.add((head & self.cq_ring_mask) as usize);
                head = head.wrapping_add(1);

                if cqe.user_data == CANCEL_USER_DATA {
                    continue;
                }

                let has_more = (cqe.flags & IORING_CQE_F_MORE) != 0;

                if cqe.user_data == WAKE_TOKEN.0 {
                    self.eventfd.drain();
                    woke = true;
                    if !has_more {
                        rearm_waker = true;
                    }
                    continue;
                }

                let token = Token(cqe.user_data);
                if cqe.res >= 0 {
                    let mask = cqe.res as i16;
                    events.push(Event {
                        token,
                        readable: (mask & libc::POLLIN) != 0,
                        writable: (mask & libc::POLLOUT) != 0,
                        error: (mask & libc::POLLERR) != 0,
                        hangup: (mask & (libc::POLLHUP | libc::POLLRDHUP)) != 0,
                    });
                }
                if !has_more && self.registered.contains_key(&token) {
                    rearm_tokens.push(token);
                }
            }

            (*self.cq_head).store(head, Ordering::Release);
        }

        if rearm_waker {
            let efd = self.eventfd.fd;
            self.push_poll_add(efd, WAKE_TOKEN, Interest::READABLE);
        }
        for tok in rearm_tokens {
            if let Some(&(fd, interest)) = self.registered.get(&tok) {
                self.push_poll_add(fd, tok, interest);
            }
        }

        Ok(woke)
    }
}

impl Drop for IoUringBackend {
    fn drop(&mut self) {
        // SAFETY: all pointers and ring_fd are uniquely owned by `self`.
        unsafe {
            libc::munmap(self.sqes_ptr.cast(), self.sqes_len);
            if !self.single_mmap {
                libc::munmap(self.cq_ptr.cast(), self.cq_len);
            }
            libc::munmap(self.sq_ptr.cast(), self.sq_len);
            libc::close(self.ring_fd);
        }
    }
}

// ============================================================================
// Epoll fallback backend (for restricted sandboxes / containers)
// ============================================================================

pub(crate) struct EpollBackend {
    ep_fd: RawFd,
    eventfd: Arc<EventFd>,
    buf: Vec<libc::epoll_event>,
}

impl EpollBackend {
    fn new() -> io::Result<Self> {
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

    fn waker(&self) -> WakerHandle {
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

    fn register(&mut self, fd: RawFd, token: Token, interest: Interest) -> io::Result<()> {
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

    fn modify(&mut self, fd: RawFd, token: Token, interest: Interest) -> io::Result<()> {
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

    fn deregister(&mut self, fd: RawFd, _token: Token) -> io::Result<()> {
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

    fn poll(&mut self, events: &mut Vec<Event>, timeout: Option<Duration>) -> io::Result<bool> {
        events.clear();
        let timeout_ms: i32 = match timeout {
            None => -1,
            Some(d) => d.as_millis().min(i32::MAX as u128) as i32,
        };

        let n = loop {
            // SAFETY: valid epoll fd and writable buffer slice.
            let rc = unsafe {
                libc::epoll_wait(
                    self.ep_fd,
                    self.buf.as_mut_ptr(),
                    self.buf.len() as i32,
                    timeout_ms,
                )
            };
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
