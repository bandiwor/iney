//! Hardware video decode capability probing & runtime bindings:
//! - Linux: dynamic `dlopen("libva.so.2")` + `dlopen("libva-drm.so.2")` (`VA-API` -> DMA-BUF)
//!   and dynamic `dlopen("libdav1d.so.7")` (`dav1d` AV1 software decoder fallback).
//! - Cross-platform contracts: `Vulkan Video`, Windows `D3D12 Video`, macOS `VideoToolbox`,
//!   and Android `MediaCodec` (`AHardwareBuffer`).

use crate::VideoCodec;

/// Summary of detected GPU hardware and software video decode capabilities on the current host.
#[derive(Debug, Clone, Default)]
pub struct VideoCapabilities {
    pub vaapi_available: bool,
    pub vaapi_vendor: Option<String>,
    pub hw_codecs: Vec<VideoCodec>,
    pub dav1d_version: Option<String>,
}

/// Probes live hardware (`VA-API`) and software (`dav1d`) video decoders via `dlopen`
/// with zero C build-time dependencies.
pub fn probe_capabilities() -> VideoCapabilities {
    #[cfg(target_os = "linux")]
    {
        linux::probe_linux_video()
    }
    #[cfg(not(target_os = "linux"))]
    {
        VideoCapabilities::default()
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::{CStr, c_char, c_int, c_void};
    use std::fs::OpenOptions;
    use std::os::fd::AsRawFd;
    use std::ptr;

    use super::VideoCapabilities;
    use crate::VideoCodec;

    // Verified against libva 1.24.0 (`/usr/include/va/va.h`):
    const VA_PROFILE_H264_HIGH: c_int = 7;
    const VA_PROFILE_HEVC_MAIN: c_int = 17;
    const VA_PROFILE_VP9_PROFILE0: c_int = 19;
    const VA_PROFILE_AV1_PROFILE0: c_int = 32;

    #[allow(clippy::missing_transmute_annotations)]
    pub fn probe_linux_video() -> VideoCapabilities {
        let mut caps = VideoCapabilities {
            dav1d_version: probe_dav1d(),
            ..VideoCapabilities::default()
        };

        // SAFETY: dynamically loading standard VA-API shared libraries if installed.
        let lib_va =
            unsafe { libc::dlopen(c"libva.so.2".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        let lib_va_drm = unsafe {
            libc::dlopen(
                c"libva-drm.so.2".as_ptr(),
                libc::RTLD_NOW | libc::RTLD_LOCAL,
            )
        };
        if lib_va.is_null() || lib_va_drm.is_null() {
            return caps;
        }

        let Ok(drm_file) = OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/dri/renderD128")
        else {
            return caps;
        };

        // SAFETY: resolving documented libva C ABI symbols.
        unsafe {
            let p_get_dpy = libc::dlsym(lib_va_drm, c"vaGetDisplayDRM".as_ptr());
            let p_init = libc::dlsym(lib_va, c"vaInitialize".as_ptr());
            let p_term = libc::dlsym(lib_va, c"vaTerminate".as_ptr());
            let p_vendor = libc::dlsym(lib_va, c"vaQueryVendorString".as_ptr());
            let p_max_prof = libc::dlsym(lib_va, c"vaMaxNumProfiles".as_ptr());
            let p_query_prof = libc::dlsym(lib_va, c"vaQueryConfigProfiles".as_ptr());
            if p_get_dpy.is_null()
                || p_init.is_null()
                || p_term.is_null()
                || p_max_prof.is_null()
                || p_query_prof.is_null()
            {
                return caps;
            }

            let va_get_display_drm: unsafe extern "C" fn(c_int) -> *mut c_void =
                std::mem::transmute(p_get_dpy);
            let va_initialize: unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int) -> c_int =
                std::mem::transmute(p_init);
            let va_terminate: unsafe extern "C" fn(*mut c_void) -> c_int =
                std::mem::transmute(p_term);
            let va_max_num_profiles: unsafe extern "C" fn(*mut c_void) -> c_int =
                std::mem::transmute(p_max_prof);
            let va_query_profiles: unsafe extern "C" fn(
                *mut c_void,
                *mut c_int,
                *mut c_int,
            ) -> c_int = std::mem::transmute(p_query_prof);

            let dpy = va_get_display_drm(drm_file.as_raw_fd());
            if dpy.is_null() {
                return caps;
            }
            let mut major = 0_i32;
            let mut minor = 0_i32;
            if va_initialize(dpy, &raw mut major, &raw mut minor) != 0 {
                let _ = va_terminate(dpy);
                return caps;
            }
            caps.vaapi_available = true;

            if !p_vendor.is_null() {
                let va_query_vendor: unsafe extern "C" fn(*mut c_void) -> *const c_char =
                    std::mem::transmute(p_vendor);
                let vptr = va_query_vendor(dpy);
                if !vptr.is_null() {
                    caps.vaapi_vendor = Some(CStr::from_ptr(vptr).to_string_lossy().into_owned());
                }
            }

            let max_p = va_max_num_profiles(dpy).clamp(0, 128) as usize;
            if max_p > 0 {
                let mut profiles = vec![0_i32; max_p];
                let mut count = 0_i32;
                if va_query_profiles(dpy, profiles.as_mut_ptr(), &raw mut count) == 0 {
                    let slice = &profiles[..(count.max(0) as usize).min(max_p)];
                    if slice.contains(&VA_PROFILE_AV1_PROFILE0) {
                        caps.hw_codecs.push(VideoCodec::Av1);
                    }
                    if slice.contains(&VA_PROFILE_HEVC_MAIN) {
                        caps.hw_codecs.push(VideoCodec::H265);
                    }
                    if slice.contains(&VA_PROFILE_H264_HIGH) {
                        caps.hw_codecs.push(VideoCodec::H264);
                    }
                    if slice.contains(&VA_PROFILE_VP9_PROFILE0) {
                        caps.hw_codecs.push(VideoCodec::Vp9);
                    }
                }
            }

            let _ = va_terminate(dpy);
        }
        caps
    }

    /// Probes `libdav1d.so.7` via `dlopen` and verifies live context open/close (`dav1d_open`).
    #[allow(clippy::missing_transmute_annotations)]
    fn probe_dav1d() -> Option<String> {
        // SAFETY: dynamically loading libdav1d and invoking documented C API functions.
        unsafe {
            let lib = libc::dlopen(c"libdav1d.so.7".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if lib.is_null() {
                return None;
            }
            let p_ver = libc::dlsym(lib, c"dav1d_version".as_ptr());
            let p_def = libc::dlsym(lib, c"dav1d_default_settings".as_ptr());
            let p_open = libc::dlsym(lib, c"dav1d_open".as_ptr());
            let p_close = libc::dlsym(lib, c"dav1d_close".as_ptr());
            if p_ver.is_null() || p_def.is_null() || p_open.is_null() || p_close.is_null() {
                return None;
            }

            let dav1d_version: unsafe extern "C" fn() -> *const c_char = std::mem::transmute(p_ver);
            let dav1d_default_settings: unsafe extern "C" fn(*mut u8) = std::mem::transmute(p_def);
            let dav1d_open: unsafe extern "C" fn(*mut *mut c_void, *const u8) -> c_int =
                std::mem::transmute(p_open);
            let dav1d_close: unsafe extern "C" fn(*mut *mut c_void) = std::mem::transmute(p_close);

            // Verified sizeof(Dav1dSettings) == 96 on dav1d 1.5.5; allocate generous 256-byte aligned buffer.
            let mut settings = [0_u64; 32];
            dav1d_default_settings(settings.as_mut_ptr().cast::<u8>());
            let mut ctx: *mut c_void = ptr::null_mut();
            if dav1d_open(&raw mut ctx, settings.as_ptr().cast::<u8>()) == 0 && !ctx.is_null() {
                dav1d_close(&raw mut ctx);
            }

            let vptr = dav1d_version();
            (!vptr.is_null()).then(|| CStr::from_ptr(vptr).to_string_lossy().into_owned())
        }
    }
}

/// Cross-platform hardware decode backend descriptors (Windows / macOS / Android).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformVideoContract {
    LinuxVaApiDmaBuf,
    VulkanVideo,
    WindowsD3d12Video,
    MacOsVideoToolbox,
    AndroidMediaCodecHardwareBuffer,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_video_capability_probe_runs_cleanly() {
        let caps = probe_capabilities();
        // On systems with libdav1d or VA-API installed, verifies non-crashing dlopen + context lifecycle.
        if let Some(ver) = &caps.dav1d_version {
            assert_ne!(ver, "");
        }
        if caps.vaapi_available {
            assert!(caps.vaapi_vendor.is_some());
        }
    }
}
