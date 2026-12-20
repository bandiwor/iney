//! Anonymous `memfd_create` shared-memory buffers for zero-copy `wl_shm` CPU fallback.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::ptr;

/// Memory-mapped anonymous shared-memory pixel buffer backed by Linux `memfd_create`.
pub struct ShmBuffer {
    fd: OwnedFd,
    ptr: *mut u8,
    len: usize,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

impl std::fmt::Debug for ShmBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShmBuffer")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

impl ShmBuffer {
    /// Allocates an anonymous `memfd` sized for `width * height * 4` BGRA/ARGB8888 pixels.
    pub fn new(width: u32, height: u32) -> io::Result<Self> {
        let w = width.max(1);
        let h = height.max(1);
        let stride = w * 4;
        let len = (stride as usize) * (h as usize);

        let name = CString::new("iney-wl-shm").expect("static cstring");
        // SAFETY: memfd_create with valid NUL-terminated name and MFD_CLOEXEC.
        let raw_fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        if raw_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: raw_fd is newly created and exclusively owned.
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };

        // SAFETY: resizing owned memfd to `len` bytes.
        if unsafe { libc::ftruncate(fd.as_raw_fd(), len as libc::off_t) } < 0 {
            return Err(io::Error::last_os_error());
        }

        // SAFETY: mapping `len` bytes read/write from owned memfd.
        let mapped = unsafe {
            libc::mmap(
                ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                0,
            )
        };
        if mapped == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }

        Ok(Self {
            fd,
            ptr: mapped.cast::<u8>(),
            len,
            width: w,
            height: h,
            stride,
        })
    }

    pub fn raw_fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    pub fn byte_len(&self) -> usize {
        self.len
    }

    /// Mutable access to the mapped pixel bytes (`WL_SHM_FORMAT_ARGB8888`: little-endian `[B, G, R, A]`).
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: `self.ptr` points to a valid `self.len`-byte mapping exclusively borrowed by `&mut self`.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }

    /// Converts RGBA8 pixels into little-endian Wayland `ARGB8888` (`[B, G, R, A]`) directly into SHM.
    pub fn write_rgba8(&mut self, rgba: &[u8]) {
        let dst = self.bytes_mut();
        let src_px = rgba.as_chunks::<4>().0;
        let dst_px = dst.as_chunks_mut::<4>().0;
        for (d, s) in dst_px.iter_mut().zip(src_px.iter()) {
            *d = [s[2], s[1], s[0], s[3]];
        }
    }

    /// Copies little-endian Wayland `ARGB8888` (`[B, G, R, A]`) pixels directly into SHM.
    pub fn write_bgra8(&mut self, bgra: &[u8]) {
        let dst = self.bytes_mut();
        let len = bgra.len().min(dst.len());
        dst[..len].copy_from_slice(&bgra[..len]);
    }
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` was returned by `mmap` with length `self.len`.
        unsafe {
            libc::munmap(self.ptr.cast(), self.len);
        }
    }
}
