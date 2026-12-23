//! Zero-dependency POSIX PTY backend for Linux (`#[cfg(target_os = "linux")]`) with a clean
//! compile-time stub on other platforms so cross-platform workspace checks stay 100% green.

use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};

use iney::reactive::SignalSender;

use super::vt::TerminalScreen;

#[cfg(target_os = "linux")]
mod imp {
    use std::ffi::{CStr, CString, c_char, c_int, c_ulong, c_void};
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::process::{Child, Command};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use iney::reactive::SignalSender;

    use crate::terminal::vt::TerminalScreen;

    const O_RDWR: c_int = 0x2;
    const O_NOCTTY: c_int = 0x100;
    const O_CLOEXEC: c_int = 0x80000;
    const TIOCSCTTY: c_ulong = 0x540E;
    const TIOCSWINSZ: c_ulong = 0x5414;
    const SIGHUP: c_int = 1;
    const SIGKILL: c_int = 9;
    const EINTR: c_int = 4;

    #[repr(C)]
    struct Winsize {
        row: u16,
        col: u16,
        xpixel: u16,
        ypixel: u16,
    }

    unsafe extern "C" {
        fn posix_openpt(flags: c_int) -> c_int;
        fn grantpt(fd: c_int) -> c_int;
        fn unlockpt(fd: c_int) -> c_int;
        fn ptsname_r(fd: c_int, buf: *mut c_char, buflen: usize) -> c_int;
        fn open(path: *const c_char, oflag: c_int, ...) -> c_int;
        fn close(fd: c_int) -> c_int;
        fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
        fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
        fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
        fn setsid() -> c_int;
        fn dup2(oldfd: c_int, newfd: c_int) -> c_int;
        fn kill(pid: c_int, sig: c_int) -> c_int;
    }

    /// Live Linux POSIX PTY session owning the master file descriptor, child shell process,
    /// and background reader thread.
    pub struct PtyBackend {
        master_fd: OwnedFd,
        child: Child,
        reader: Option<JoinHandle<()>>,
        shell_name: String,
    }

    impl PtyBackend {
        pub fn spawn(
            shell_override: Option<&str>,
            cwd: Option<&Path>,
            cols: u16,
            rows: u16,
            screen: Arc<Mutex<TerminalScreen>>,
            rev_tx: SignalSender<u64>,
            exited_tx: SignalSender<bool>,
        ) -> io::Result<Self> {
            // 1. Open master PTY with O_CLOEXEC so the descriptor never leaks into children.
            // SAFETY: Standard POSIX libc call with valid flags.
            let master_raw = unsafe { posix_openpt(O_RDWR | O_NOCTTY | O_CLOEXEC) };
            if master_raw < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `master_raw` is a freshly opened valid file descriptor.
            let master_fd = unsafe { OwnedFd::from_raw_fd(master_raw) };

            // SAFETY: `master_fd` is a valid PTY master descriptor.
            if unsafe { grantpt(master_fd.as_raw_fd()) } != 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `master_fd` is a valid PTY master descriptor.
            if unsafe { unlockpt(master_fd.as_raw_fd()) } != 0 {
                return Err(io::Error::last_os_error());
            }

            let mut name_buf = [0 as c_char; 256];
            // SAFETY: `name_buf` is a writable 256-byte buffer; `ptsname_r` NUL-terminates it.
            let rc =
                unsafe { ptsname_r(master_fd.as_raw_fd(), name_buf.as_mut_ptr(), name_buf.len()) };
            if rc != 0 {
                return Err(io::Error::from_raw_os_error(rc));
            }
            // SAFETY: `ptsname_r` succeeded and NUL-terminated `name_buf`.
            let slave_cstr = unsafe { CStr::from_ptr(name_buf.as_ptr()) };
            let slave_path = CString::new(slave_cstr.to_bytes())
                .map_err(|_| io::Error::other("invalid PTY slave path"))?;

            // SAFETY: `slave_path` is a valid NUL-terminated path returned by `ptsname_r`.
            let slave_raw = unsafe { open(slave_path.as_ptr(), O_RDWR | O_NOCTTY | O_CLOEXEC) };
            if slave_raw < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `slave_raw` is a freshly opened valid descriptor.
            let slave_fd = unsafe { OwnedFd::from_raw_fd(slave_raw) };

            set_winsize(master_fd.as_raw_fd(), cols, rows);

            let shell = resolve_shell(shell_override);
            let shell_name = Path::new(&shell)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("sh")
                .to_owned();

            let mut cmd = Command::new(&shell);
            cmd.env("TERM", "xterm-256color")
                .env("COLORTERM", "truecolor");
            if std::env::var_os("LANG").is_none() {
                cmd.env("LANG", "C.UTF-8");
            }
            if let Some(dir) = cwd
                && dir.is_dir()
            {
                cmd.current_dir(dir);
            }

            let slave_for_child = slave_fd.as_raw_fd();
            // SAFETY: Closure performs strictly async-signal-safe POSIX syscalls (`setsid`,
            // `ioctl`, `dup2`, `close`) between `fork` and `exec` without allocations or locks.
            unsafe {
                cmd.pre_exec(move || {
                    if setsid() < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    let _ = ioctl(slave_for_child, TIOCSCTTY, 0 as c_int);
                    if dup2(slave_for_child, 0) < 0
                        || dup2(slave_for_child, 1) < 0
                        || dup2(slave_for_child, 2) < 0
                    {
                        return Err(io::Error::last_os_error());
                    }
                    if slave_for_child > 2 {
                        let _ = close(slave_for_child);
                    }
                    Ok(())
                });
            }

            let child = cmd.spawn()?;
            // Close parent's copy of slave fd immediately so child exit delivers clean EOF/EIO.
            drop(slave_fd);

            let reader_fd = master_fd.try_clone()?;
            let reader = thread::Builder::new()
                .name(String::from("iney-pty-reader"))
                .spawn(move || {
                    let mut buf = vec![0_u8; 32_768];
                    let mut rev: u64 = 1;
                    let raw = reader_fd.as_raw_fd();
                    loop {
                        // SAFETY: `raw` is owned by `reader_fd` for the entire thread lifetime,
                        // and `buf` is valid writable memory of length `buf.len()`.
                        let n = unsafe { read(raw, buf.as_mut_ptr().cast::<c_void>(), buf.len()) };
                        match n.cmp(&0) {
                            std::cmp::Ordering::Greater => {
                                let replies = if let Ok(mut scr) = screen.lock() {
                                    scr.feed(&buf[..n.cast_unsigned()])
                                } else {
                                    Vec::new()
                                };
                                if !replies.is_empty() {
                                    let _ = write_all_fd(raw, &replies);
                                }
                                rev = rev.wrapping_add(1);
                                rev_tx.set(rev);
                            }
                            std::cmp::Ordering::Less => {
                                let err = io::Error::last_os_error();
                                if err.raw_os_error() == Some(EINTR) {
                                    continue;
                                }
                                break;
                            }
                            std::cmp::Ordering::Equal => break,
                        }
                    }
                    exited_tx.set(true);
                    rev_tx.set(rev.wrapping_add(1));
                })?;

            Ok(Self {
                master_fd,
                child,
                reader: Some(reader),
                shell_name,
            })
        }

        pub fn shell_name(&self) -> &str {
            &self.shell_name
        }

        pub fn write_bytes(&self, data: &[u8]) -> io::Result<()> {
            write_all_fd(self.master_fd.as_raw_fd(), data)
        }

        pub fn resize(&self, cols: u16, rows: u16) {
            set_winsize(self.master_fd.as_raw_fd(), cols, rows);
        }
    }

    impl Drop for PtyBackend {
        fn drop(&mut self) {
            let pid = self.child.id().cast_signed();
            if pid > 0 {
                // Send SIGHUP to the entire PTY session process group so child jobs terminate cleanly.
                // SAFETY: `pid > 0` is a valid live child process ID owned by `self.child`.
                unsafe {
                    let _ = kill(-pid, SIGHUP);
                    let _ = kill(pid, SIGHUP);
                }
            }
            let deadline = Instant::now() + Duration::from_millis(60);
            let mut reaped = false;
            while Instant::now() < deadline {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    reaped = true;
                    break;
                }
                thread::sleep(Duration::from_millis(2));
            }
            if !reaped {
                if pid > 0 {
                    // SAFETY: `pid > 0` is still running; escalate to SIGKILL on its process group.
                    unsafe {
                        let _ = kill(-pid, SIGKILL);
                    }
                }
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
            // Join the reader thread briefly now that child & slave side are closed.
            if let Some(handle) = self.reader.take() {
                let _ = handle.join();
            }
        }
    }

    fn set_winsize(fd: c_int, cols: u16, rows: u16) {
        let ws = Winsize {
            row: rows.max(4),
            col: cols.max(10),
            xpixel: 0,
            ypixel: 0,
        };
        // SAFETY: `fd` is a valid PTY descriptor and `&ws` is a valid `Winsize` struct.
        unsafe {
            let _ = ioctl(fd, TIOCSWINSZ, &raw const ws);
        }
    }

    fn write_all_fd(fd: c_int, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            // SAFETY: `fd` is open and `data` points to `data.len()` readable bytes.
            let n = unsafe { write(fd, data.as_ptr().cast::<c_void>(), data.len()) };
            match n.cmp(&0) {
                std::cmp::Ordering::Greater => {
                    data = &data[n.cast_unsigned()..];
                }
                std::cmp::Ordering::Less => {
                    let err = io::Error::last_os_error();
                    if err.raw_os_error() == Some(EINTR) {
                        continue;
                    }
                    return Err(err);
                }
                std::cmp::Ordering::Equal => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "PTY master write returned 0",
                    ));
                }
            }
        }
        Ok(())
    }

    fn resolve_shell(shell_override: Option<&str>) -> String {
        if let Some(s) = shell_override
            && !s.is_empty()
        {
            return s.to_owned();
        }
        if let Ok(env_shell) = std::env::var("SHELL")
            && !env_shell.is_empty()
            && Path::new(&env_shell).exists()
        {
            return env_shell;
        }
        for candidate in ["/bin/bash", "/usr/bin/bash", "/bin/sh"] {
            if Path::new(candidate).exists() {
                return candidate.to_owned();
            }
        }
        String::from("/bin/sh")
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::io;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use iney::reactive::SignalSender;

    use crate::terminal::vt::TerminalScreen;

    pub struct PtyBackend;

    impl PtyBackend {
        pub fn spawn(
            _shell_override: Option<&str>,
            _cwd: Option<&Path>,
            _cols: u16,
            _rows: u16,
            _screen: Arc<Mutex<TerminalScreen>>,
            _rev_tx: SignalSender<u64>,
            _exited_tx: SignalSender<bool>,
        ) -> io::Result<Self> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Integrated PTY terminal is currently available on Linux.",
            ))
        }

        pub const fn shell_name(&self) -> &'static str {
            "sh"
        }

        pub fn write_bytes(&self, _data: &[u8]) -> io::Result<()> {
            Ok(())
        }

        pub fn resize(&self, _cols: u16, _rows: u16) {}
    }
}

pub use imp::PtyBackend;

/// Spawns the platform PTY backend (real POSIX PTY on Linux, graceful `Unsupported` stub elsewhere).
pub fn spawn_pty(
    shell_override: Option<&str>,
    cwd: Option<&Path>,
    cols: u16,
    rows: u16,
    screen: Arc<Mutex<TerminalScreen>>,
    rev_tx: SignalSender<u64>,
    exited_tx: SignalSender<bool>,
) -> io::Result<PtyBackend> {
    PtyBackend::spawn(shell_override, cwd, cols, rows, screen, rev_tx, exited_tx)
}
