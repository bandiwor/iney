//! Native Windows WASAPI low-latency shared-mode audio playback & capture backend.
//!
//! Zero external crates: talks directly to COM (`IMMDeviceEnumerator`, `IAudioClient`,
//! `IAudioRenderClient`, `IAudioCaptureClient`, `IAudioClock`) on a dedicated MTA worker thread
//! fed by our wait-free SPSC [`crate::ringbuf::spsc_ring`]. All COM objects live exclusively on
//! the audio thread so they never clash with the GUI thread's Win32 STA apartment.

#[cfg(not(target_os = "windows"))]
use std::io;
#[cfg(not(target_os = "windows"))]
use std::sync::Arc;

use crate::AudioSpec;
#[cfg(not(target_os = "windows"))]
use crate::dsp::AtomicLevelMeter;
#[cfg(not(target_os = "windows"))]
use crate::{AudioBackend, StreamDirection};

/// Standard Microsoft `WAVEFORMATEX` header (18 bytes packed, matching `mmreg.h`).
#[repr(C, packed(1))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaveFormatEx {
    pub format_tag: u16,
    pub channels: u16,
    pub samples_per_sec: u32,
    pub avg_bytes_per_sec: u32,
    pub block_align: u16,
    pub bits_per_sample: u16,
    pub cb_size: u16,
}

/// 16-byte COM `GUID` layout.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

/// Standard Microsoft `WAVEFORMATEXTENSIBLE` structure (40 bytes packed, matching `mmreg.h`).
#[repr(C, packed(1))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaveFormatExtensible {
    pub format: WaveFormatEx,
    pub valid_bits_per_sample: u16,
    pub channel_mask: u32,
    pub sub_format: Guid,
}

const _: () = {
    assert!(size_of::<WaveFormatEx>() == 18);
    assert!(size_of::<Guid>() == 16);
    assert!(size_of::<WaveFormatExtensible>() == 40);
};

/// `WAVE_FORMAT_EXTENSIBLE` tag (`0xFFFE`).
pub const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

/// `KSDATAFORMAT_SUBTYPE_IEEE_FLOAT` (`{00000003-0000-0010-8000-00AA00389B71}`).
pub const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: Guid = Guid {
    data1: 0x0000_0003,
    data2: 0x0000,
    data3: 0x0010,
    data4: [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
};

/// Builds a standard 32-bit IEEE float `WAVEFORMATEXTENSIBLE` descriptor for `spec`.
#[must_use]
pub const fn build_f32_wave_format(spec: AudioSpec) -> WaveFormatExtensible {
    let channels = if spec.channels == 0 { 2 } else { spec.channels };
    let sample_rate = if spec.sample_rate == 0 {
        48_000
    } else {
        spec.sample_rate
    };
    let block_align = channels.saturating_mul(4);
    let avg_bytes_per_sec = sample_rate.saturating_mul(block_align as u32);
    let channel_mask = match channels {
        1 => 0x0000_0004, // SPEAKER_FRONT_CENTER
        2 => 0x0000_0003, // SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT
        4 => 0x0000_0033, // Quad
        6 => 0x0000_003F, // 5.1
        8 => 0x0000_063F, // 7.1
        _ => 0,
    };
    WaveFormatExtensible {
        format: WaveFormatEx {
            format_tag: WAVE_FORMAT_EXTENSIBLE,
            channels,
            samples_per_sec: sample_rate,
            avg_bytes_per_sec,
            block_align,
            bits_per_sample: 32,
            cb_size: 22,
        },
        valid_bits_per_sample: 32,
        channel_mask,
        sub_format: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    }
}

/// Converts a WASAPI `IAudioClock` `(position, frequency)` reading to nanoseconds without overflow.
#[must_use]
pub fn audio_clock_to_ns(position: u64, frequency: u64) -> u64 {
    if frequency == 0 {
        return 0;
    }
    let ns = (u128::from(position) * 1_000_000_000_u128) / u128::from(frequency);
    ns.min(u128::from(u64::MAX)) as u64
}

/// Remaps interleaved `f32` audio frames between differing channel counts (e.g. mono <-> stereo)
/// in-place with zero heap allocations.
pub fn remap_interleaved_f32(
    src: &[f32],
    src_channels: usize,
    dst: &mut [f32],
    dst_channels: usize,
) -> usize {
    if src_channels == 0 || dst_channels == 0 {
        return 0;
    }
    let frames = (src.len() / src_channels).min(dst.len() / dst_channels);
    if src_channels == dst_channels {
        let count = frames * dst_channels;
        dst[..count].copy_from_slice(&src[..count]);
        return frames;
    }
    for f in 0..frames {
        let s_base = f * src_channels;
        let d_base = f * dst_channels;
        if src_channels == 1 {
            let mono = src[s_base];
            for ch in 0..dst_channels {
                dst[d_base + ch] = mono;
            }
        } else if dst_channels == 1 {
            let mut sum = 0.0_f32;
            for ch in 0..src_channels {
                sum += src[s_base + ch];
            }
            dst[d_base] = sum / src_channels as f32;
        } else {
            for ch in 0..dst_channels {
                dst[d_base + ch] = if ch < src_channels {
                    src[s_base + ch]
                } else {
                    0.0
                };
            }
        }
    }
    frames
}

#[cfg(target_os = "windows")]
mod imp {
    use std::ffi::c_void;
    use std::io;
    use std::ptr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::thread::{self, JoinHandle};

    use super::{Guid, WaveFormatEx, audio_clock_to_ns, build_f32_wave_format};
    use crate::dsp::AtomicLevelMeter;
    use crate::ringbuf::{RingConsumer, RingProducer, spsc_ring};
    use crate::{AudioBackend, AudioSpec, StreamDirection};

    type HResult = i32;
    type Handle = *mut c_void;

    const COINIT_MULTITHREADED: u32 = 0x0;
    const RPC_E_CHANGED_MODE: HResult = 0x8001_0106_u32 as i32;
    const CLSCTX_ALL: u32 = 0x17;
    const E_RENDER: u32 = 0;
    const E_CAPTURE: u32 = 1;
    const E_CONSOLE: u32 = 0;
    const AUDCLNT_SHAREMODE_SHARED: u32 = 0;
    const AUDCLNT_STREAMFLAGS_EVENTCALLBACK: u32 = 0x0004_0000;
    const AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY: u32 = 0x0800_0000;
    const AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM: u32 = 0x8000_0000;
    const AUDCLNT_BUFFERFLAGS_SILENT: u32 = 0x2;
    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 0x0000_0102;

    static CLSID_MM_DEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xBCDE_0395,
        data2: 0xE52F,
        data3: 0x467C,
        data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
    };
    static IID_IMM_DEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xA956_64D2,
        data2: 0x9614,
        data3: 0x4F35,
        data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
    };
    static IID_IAUDIO_CLIENT: Guid = Guid {
        data1: 0x1CB9_AD4C,
        data2: 0xDBFA,
        data3: 0x4C32,
        data4: [0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2],
    };
    static IID_IAUDIO_RENDER_CLIENT: Guid = Guid {
        data1: 0xF294_ACFC,
        data2: 0x3146,
        data3: 0x4483,
        data4: [0xA7, 0xBF, 0xAD, 0xDC, 0xA7, 0xC2, 0x60, 0xE2],
    };
    static IID_IAUDIO_CAPTURE_CLIENT: Guid = Guid {
        data1: 0xC8AD_BD64,
        data2: 0xE71E,
        data3: 0x48A0,
        data4: [0xA4, 0xDE, 0x18, 0x5C, 0x39, 0x5C, 0xD3, 0x17],
    };
    static IID_IAUDIO_CLOCK: Guid = Guid {
        data1: 0xCD63_314F,
        data2: 0x3FBA,
        data3: 0x4A1B,
        data4: [0x81, 0x2C, 0xEF, 0x96, 0x35, 0x87, 0x28, 0xE7],
    };

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> HResult;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> HResult;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateEventW(
            attrs: *mut c_void,
            manual_reset: i32,
            initial_state: i32,
            name: *const u16,
        ) -> Handle;
        fn SetEvent(handle: Handle) -> i32;
        fn WaitForMultipleObjects(
            count: u32,
            handles: *const Handle,
            wait_all: i32,
            timeout_ms: u32,
        ) -> u32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    #[inline]
    fn hr_to_io(ctx: &str, hr: HResult) -> io::Result<()> {
        if hr >= 0 {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "WASAPI {ctx} failed with HRESULT 0x{:08X}",
                hr as u32
            )))
        }
    }

    // Minimal COM vtable wrappers matching Microsoft Windows SDK `mmdeviceapi.h` & `audioclient.h`.
    #[repr(C)]
    struct IUnknownVtbl {
        _query_interface: usize,
        _add_ref: usize,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[repr(C)]
    struct ImmDeviceEnumeratorVtbl {
        base: IUnknownVtbl,
        _enum_audio_endpoints: usize,
        get_default_audio_endpoint:
            unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> HResult,
    }

    #[repr(C)]
    struct ImmDeviceVtbl {
        base: IUnknownVtbl,
        activate: unsafe extern "system" fn(
            *mut c_void,
            *const Guid,
            u32,
            *mut c_void,
            *mut *mut c_void,
        ) -> HResult,
    }

    #[repr(C)]
    struct IAudioClientVtbl {
        base: IUnknownVtbl,
        initialize: unsafe extern "system" fn(
            *mut c_void,
            u32,
            u32,
            i64,
            i64,
            *const WaveFormatEx,
            *const Guid,
        ) -> HResult,
        get_buffer_size: unsafe extern "system" fn(*mut c_void, *mut u32) -> HResult,
        _get_stream_latency: usize,
        get_current_padding: unsafe extern "system" fn(*mut c_void, *mut u32) -> HResult,
        _is_format_supported: usize,
        _get_mix_format: usize,
        get_device_period: unsafe extern "system" fn(*mut c_void, *mut i64, *mut i64) -> HResult,
        start: unsafe extern "system" fn(*mut c_void) -> HResult,
        stop: unsafe extern "system" fn(*mut c_void) -> HResult,
        _reset: usize,
        set_event_handle: unsafe extern "system" fn(*mut c_void, Handle) -> HResult,
        get_service:
            unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult,
    }

    #[repr(C)]
    struct IAudioRenderClientVtbl {
        base: IUnknownVtbl,
        get_buffer: unsafe extern "system" fn(*mut c_void, u32, *mut *mut u8) -> HResult,
        release_buffer: unsafe extern "system" fn(*mut c_void, u32, u32) -> HResult,
    }

    #[repr(C)]
    struct IAudioCaptureClientVtbl {
        base: IUnknownVtbl,
        get_buffer: unsafe extern "system" fn(
            *mut c_void,
            *mut *mut u8,
            *mut u32,
            *mut u32,
            *mut u64,
            *mut u64,
        ) -> HResult,
        release_buffer: unsafe extern "system" fn(*mut c_void, u32) -> HResult,
        get_next_packet_size: unsafe extern "system" fn(*mut c_void, *mut u32) -> HResult,
    }

    #[repr(C)]
    struct IAudioClockVtbl {
        base: IUnknownVtbl,
        get_frequency: unsafe extern "system" fn(*mut c_void, *mut u64) -> HResult,
        get_position: unsafe extern "system" fn(*mut c_void, *mut u64, *mut u64) -> HResult,
    }

    /// RAII non-null COM pointer that invokes `IUnknown::Release` on drop (`Option<ComPtr>` = `8 B`).
    struct ComPtr {
        ptr: ptr::NonNull<c_void>,
    }

    const _: () = {
        assert!(size_of::<Option<ComPtr>>() == size_of::<*mut c_void>());
        assert!(size_of::<Option<(ComPtr, u64)>>() == size_of::<*mut c_void>() + size_of::<u64>());
    };

    impl ComPtr {
        fn new(ptr: *mut c_void) -> Option<Self> {
            ptr::NonNull::new(ptr).map(|ptr| Self { ptr })
        }

        #[inline]
        const fn as_ptr(&self) -> *mut c_void {
            self.ptr.as_ptr()
        }

        #[inline]
        unsafe fn vtbl<T>(&self) -> &T {
            // SAFETY: every valid COM object's first pointer-sized field is its vtable pointer.
            unsafe { &*(*self.ptr.as_ptr().cast::<*const T>()) }
        }
    }

    impl Drop for ComPtr {
        fn drop(&mut self) {
            // SAFETY: invoking standard IUnknown::Release on a live non-null COM object.
            unsafe {
                let raw = self.ptr.as_ptr();
                let vtbl = &*(*raw.cast::<*const IUnknownVtbl>());
                (vtbl.release)(raw);
            }
        }
    }

    /// RAII Win32 event handle.
    struct WinEvent {
        handle: Handle,
    }

    // SAFETY: Win32 event `HANDLE`s are thread-safe kernel objects that may be signalled across threads.
    unsafe impl Send for WinEvent {}
    // SAFETY: `SetEvent` on a Win32 event `HANDLE` is atomic and thread-safe.
    unsafe impl Sync for WinEvent {}

    impl WinEvent {
        fn new(manual_reset: bool) -> io::Result<Self> {
            // SAFETY: creating an unnamed Win32 event handle.
            let handle =
                unsafe { CreateEventW(ptr::null_mut(), i32::from(manual_reset), 0, ptr::null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { handle })
        }

        fn signal(&self) {
            // SAFETY: signalling a valid kernel event handle.
            unsafe {
                let _ = SetEvent(self.handle);
            }
        }
    }

    impl Drop for WinEvent {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                // SAFETY: closing an owned Win32 handle once.
                unsafe {
                    let _ = CloseHandle(self.handle);
                }
            }
        }
    }

    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        fn init_mta() -> io::Result<Self> {
            // SAFETY: initializing COM MTA apartment on the dedicated audio worker thread.
            let hr = unsafe { CoInitializeEx(ptr::null_mut(), COINIT_MULTITHREADED) };
            if hr >= 0 {
                Ok(Self {
                    should_uninit: true,
                })
            } else if hr == RPC_E_CHANGED_MODE {
                Ok(Self {
                    should_uninit: false,
                })
            } else {
                Err(io::Error::other(format!(
                    "CoInitializeEx failed with HRESULT 0x{:08X}",
                    hr as u32
                )))
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                // SAFETY: balanced COM uninitialization on the same thread that initialized it.
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    struct WasapiThreadArgs {
        direction: StreamDirection,
        spec: AudioSpec,
        stop_flag: Arc<AtomicBool>,
        stop_event: Arc<WinEvent>,
        playback_rx: Option<RingConsumer>,
        capture_tx: Option<RingProducer>,
        clock_ns: Arc<AtomicU64>,
        level: Arc<AtomicLevelMeter>,
        ready_tx: mpsc::SyncSender<io::Result<()>>,
    }

    struct ActiveWasapiStream {
        client: ComPtr,
        service: ComPtr,
        clock: Option<(ComPtr, u64)>,
        buffer_frames: u32,
        audio_event: WinEvent,
    }

    fn run_wasapi_thread(args: WasapiThreadArgs) {
        let WasapiThreadArgs {
            direction,
            spec,
            stop_flag,
            stop_event,
            mut playback_rx,
            mut capture_tx,
            clock_ns,
            level,
            ready_tx,
        } = args;

        let _com = match ComGuard::init_mta() {
            Ok(g) => g,
            Err(e) => {
                let _ = ready_tx.send(Err(e));
                return;
            }
        };

        let init_res = (|| -> io::Result<ActiveWasapiStream> {
            let mut enum_raw: *mut c_void = ptr::null_mut();
            // SAFETY: creating standard MMDeviceEnumerator COM instance.
            let hr = unsafe {
                CoCreateInstance(
                    &raw const CLSID_MM_DEVICE_ENUMERATOR,
                    ptr::null_mut(),
                    CLSCTX_ALL,
                    &raw const IID_IMM_DEVICE_ENUMERATOR,
                    &raw mut enum_raw,
                )
            };
            hr_to_io("CoCreateInstance(MMDeviceEnumerator)", hr)?;
            let enumerator = ComPtr::new(enum_raw)
                .ok_or_else(|| io::Error::other("null IMMDeviceEnumerator"))?;

            let data_flow = match direction {
                StreamDirection::Output => E_RENDER,
                StreamDirection::Input => E_CAPTURE,
            };
            let mut dev_raw: *mut c_void = ptr::null_mut();
            // SAFETY: calling IMMDeviceEnumerator::GetDefaultAudioEndpoint.
            let hr = unsafe {
                let vtbl = enumerator.vtbl::<ImmDeviceEnumeratorVtbl>();
                (vtbl.get_default_audio_endpoint)(
                    enumerator.as_ptr(),
                    data_flow,
                    E_CONSOLE,
                    &raw mut dev_raw,
                )
            };
            hr_to_io("GetDefaultAudioEndpoint", hr)?;
            let device = ComPtr::new(dev_raw).ok_or_else(|| io::Error::other("null IMMDevice"))?;

            let mut client_raw: *mut c_void = ptr::null_mut();
            // SAFETY: activating IAudioClient from default audio endpoint device.
            let hr = unsafe {
                let vtbl = device.vtbl::<ImmDeviceVtbl>();
                (vtbl.activate)(
                    device.as_ptr(),
                    &raw const IID_IAUDIO_CLIENT,
                    CLSCTX_ALL,
                    ptr::null_mut(),
                    &raw mut client_raw,
                )
            };
            hr_to_io("IMMDevice::Activate(IAudioClient)", hr)?;
            let client =
                ComPtr::new(client_raw).ok_or_else(|| io::Error::other("null IAudioClient"))?;

            let mut default_period: i64 = 100_000; // 10ms fallback in 100ns units
            let mut min_period: i64 = 0;
            // SAFETY: querying device period for shared-mode buffer sizing.
            let _ = unsafe {
                let vtbl = client.vtbl::<IAudioClientVtbl>();
                (vtbl.get_device_period)(
                    client.as_ptr(),
                    &raw mut default_period,
                    &raw mut min_period,
                )
            };
            let buffer_duration = default_period.max(100_000).saturating_mul(2);

            let fmt = build_f32_wave_format(spec);
            let stream_flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            // SAFETY: initializing IAudioClient in shared event-driven mode with auto-PCM conversion.
            let hr = unsafe {
                let vtbl = client.vtbl::<IAudioClientVtbl>();
                (vtbl.initialize)(
                    client.as_ptr(),
                    AUDCLNT_SHAREMODE_SHARED,
                    stream_flags,
                    buffer_duration,
                    0,
                    (&raw const fmt).cast::<WaveFormatEx>(),
                    ptr::null(),
                )
            };
            hr_to_io("IAudioClient::Initialize", hr)?;

            let audio_event = WinEvent::new(false)?;
            // SAFETY: registering Win32 auto-reset event handle for low-latency buffer callbacks.
            let hr = unsafe {
                let vtbl = client.vtbl::<IAudioClientVtbl>();
                (vtbl.set_event_handle)(client.as_ptr(), audio_event.handle)
            };
            hr_to_io("IAudioClient::SetEventHandle", hr)?;

            let mut buffer_frames = 0_u32;
            // SAFETY: querying negotiated shared buffer frame capacity.
            let hr = unsafe {
                let vtbl = client.vtbl::<IAudioClientVtbl>();
                (vtbl.get_buffer_size)(client.as_ptr(), &raw mut buffer_frames)
            };
            hr_to_io("IAudioClient::GetBufferSize", hr)?;

            let service_iid = match direction {
                StreamDirection::Output => &raw const IID_IAUDIO_RENDER_CLIENT,
                StreamDirection::Input => &raw const IID_IAUDIO_CAPTURE_CLIENT,
            };
            let mut svc_raw: *mut c_void = ptr::null_mut();
            // SAFETY: acquiring render/capture client service from initialized IAudioClient.
            let hr = unsafe {
                let vtbl = client.vtbl::<IAudioClientVtbl>();
                (vtbl.get_service)(client.as_ptr(), service_iid, &raw mut svc_raw)
            };
            hr_to_io("IAudioClient::GetService(Render/Capture)", hr)?;
            let service = ComPtr::new(svc_raw)
                .ok_or_else(|| io::Error::other("null render/capture client"))?;

            let mut clock_raw: *mut c_void = ptr::null_mut();
            // SAFETY: optionally querying IAudioClock for hardware-accurate playback timestamps.
            let clock_hr = unsafe {
                let vtbl = client.vtbl::<IAudioClientVtbl>();
                (vtbl.get_service)(
                    client.as_ptr(),
                    &raw const IID_IAUDIO_CLOCK,
                    &raw mut clock_raw,
                )
            };
            let clock = if clock_hr >= 0 {
                ComPtr::new(clock_raw).and_then(|clk| {
                    let mut freq = 0_u64;
                    // SAFETY: querying IAudioClock::GetFrequency.
                    let f_hr = unsafe {
                        let vtbl = clk.vtbl::<IAudioClockVtbl>();
                        (vtbl.get_frequency)(clk.as_ptr(), &raw mut freq)
                    };
                    if f_hr >= 0 && freq > 0 {
                        Some((clk, freq))
                    } else {
                        None
                    }
                })
            } else {
                None
            };

            // SAFETY: starting the WASAPI audio engine.
            let hr = unsafe {
                let vtbl = client.vtbl::<IAudioClientVtbl>();
                (vtbl.start)(client.as_ptr())
            };
            hr_to_io("IAudioClient::Start", hr)?;

            Ok(ActiveWasapiStream {
                client,
                service,
                clock,
                buffer_frames,
                audio_event,
            })
        })();

        let ActiveWasapiStream {
            client,
            service,
            clock,
            buffer_frames,
            audio_event,
        } = match init_res {
            Ok(parts) => {
                let _ = ready_tx.send(Ok(()));
                parts
            }
            Err(err) => {
                let _ = ready_tx.send(Err(err));
                return;
            }
        };

        let channels = usize::from(if spec.channels == 0 { 2 } else { spec.channels });
        let rate = u64::from(if spec.sample_rate == 0 {
            48_000
        } else {
            spec.sample_rate
        });
        let mut frames_processed = 0_u64;
        let handles = [audio_event.handle, stop_event.handle];

        while !stop_flag.load(Ordering::Acquire) {
            // SAFETY: waiting on WASAPI audio period event or shutdown stop event.
            let wait_rc = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, 100) };
            if wait_rc == WAIT_OBJECT_0 + 1 || stop_flag.load(Ordering::Acquire) {
                break;
            }
            if wait_rc != WAIT_OBJECT_0 && wait_rc != WAIT_TIMEOUT {
                break;
            }

            match direction {
                StreamDirection::Output => {
                    let mut padding = 0_u32;
                    // SAFETY: querying currently queued padding frames.
                    let hr = unsafe {
                        let vtbl = client.vtbl::<IAudioClientVtbl>();
                        (vtbl.get_current_padding)(client.as_ptr(), &raw mut padding)
                    };
                    if hr < 0 {
                        break;
                    }
                    let frames_avail = buffer_frames.saturating_sub(padding);
                    if frames_avail == 0 {
                        continue;
                    }
                    let mut data_ptr: *mut u8 = ptr::null_mut();
                    // SAFETY: requesting render buffer slice from WASAPI.
                    let hr = unsafe {
                        let vtbl = service.vtbl::<IAudioRenderClientVtbl>();
                        (vtbl.get_buffer)(service.as_ptr(), frames_avail, &raw mut data_ptr)
                    };
                    if hr < 0 || data_ptr.is_null() {
                        break;
                    }
                    let sample_count = (frames_avail as usize).saturating_mul(channels);
                    let read = if (data_ptr as usize).is_multiple_of(align_of::<f32>()) {
                        #[allow(clippy::cast_ptr_alignment)]
                        // SAFETY: alignment verified above; `IAudioRenderClient::GetBuffer`
                        // guarantees `frames_avail * channels` writable `f32` samples.
                        let dst = unsafe {
                            std::slice::from_raw_parts_mut(data_ptr.cast::<f32>(), sample_count)
                        };
                        let n = playback_rx.as_mut().map_or(0, |rx| rx.read_slice(dst));
                        if n < sample_count {
                            dst[n..].fill(0.0);
                        }
                        level.observe(dst);
                        n
                    } else {
                        0
                    };
                    let flags = if read == 0 {
                        AUDCLNT_BUFFERFLAGS_SILENT
                    } else {
                        0
                    };
                    // SAFETY: releasing render buffer back to WASAPI mixer.
                    let rel_hr = unsafe {
                        let vtbl = service.vtbl::<IAudioRenderClientVtbl>();
                        (vtbl.release_buffer)(service.as_ptr(), frames_avail, flags)
                    };
                    if rel_hr < 0 {
                        break;
                    }
                    frames_processed = frames_processed.saturating_add(u64::from(frames_avail));
                }
                StreamDirection::Input => loop {
                    let mut packet_frames = 0_u32;
                    // SAFETY: querying next available microphone packet size.
                    let hr = unsafe {
                        let vtbl = service.vtbl::<IAudioCaptureClientVtbl>();
                        (vtbl.get_next_packet_size)(service.as_ptr(), &raw mut packet_frames)
                    };
                    if hr < 0 || packet_frames == 0 {
                        break;
                    }
                    let mut data_ptr: *mut u8 = ptr::null_mut();
                    let mut num_frames = 0_u32;
                    let mut flags = 0_u32;
                    let mut dev_pos = 0_u64;
                    let mut qpc_pos = 0_u64;
                    // SAFETY: acquiring next captured audio packet from WASAPI.
                    let hr = unsafe {
                        let vtbl = service.vtbl::<IAudioCaptureClientVtbl>();
                        (vtbl.get_buffer)(
                            service.as_ptr(),
                            &raw mut data_ptr,
                            &raw mut num_frames,
                            &raw mut flags,
                            &raw mut dev_pos,
                            &raw mut qpc_pos,
                        )
                    };
                    if hr < 0 {
                        break;
                    }
                    let sample_count = (num_frames as usize).saturating_mul(channels);
                    if sample_count > 0
                        && !data_ptr.is_null()
                        && (flags & AUDCLNT_BUFFERFLAGS_SILENT) == 0
                        && (data_ptr as usize).is_multiple_of(align_of::<f32>())
                    {
                        #[allow(clippy::cast_ptr_alignment)]
                        // SAFETY: alignment verified above; captured buffer holds
                        // `num_frames * channels` readable `f32` samples.
                        let src = unsafe {
                            std::slice::from_raw_parts(data_ptr.cast::<f32>(), sample_count)
                        };
                        level.observe(src);
                        if let Some(tx) = capture_tx.as_mut() {
                            let _ = tx.write_slice(src);
                        }
                    }
                    // SAFETY: releasing captured packet back to WASAPI.
                    let _ = unsafe {
                        let vtbl = service.vtbl::<IAudioCaptureClientVtbl>();
                        (vtbl.release_buffer)(service.as_ptr(), num_frames)
                    };
                    frames_processed = frames_processed.saturating_add(u64::from(num_frames));
                },
            }

            let ns = if let Some((ref clk, freq)) = clock {
                let mut pos = 0_u64;
                let mut qpc = 0_u64;
                // SAFETY: querying IAudioClock::GetPosition on the owning thread.
                let pos_hr = unsafe {
                    let vtbl = clk.vtbl::<IAudioClockVtbl>();
                    (vtbl.get_position)(clk.as_ptr(), &raw mut pos, &raw mut qpc)
                };
                if pos_hr >= 0 {
                    audio_clock_to_ns(pos, freq)
                } else {
                    audio_clock_to_ns(frames_processed, rate)
                }
            } else {
                audio_clock_to_ns(frames_processed, rate)
            };
            clock_ns.store(ns, Ordering::Relaxed);
        }

        // SAFETY: cleanly stopping WASAPI stream before COM objects drop.
        unsafe {
            let vtbl = client.vtbl::<IAudioClientVtbl>();
            let _ = (vtbl.stop)(client.as_ptr());
        }
    }

    /// Native Windows WASAPI low-latency shared-mode audio backend (playback & microphone capture).
    pub struct WasapiBackend {
        spec: AudioSpec,
        stop_flag: Arc<AtomicBool>,
        stop_event: Option<Arc<WinEvent>>,
        worker: Option<JoinHandle<()>>,
        playback_tx: Option<RingProducer>,
        capture_rx: Option<RingConsumer>,
        clock_ns: Arc<AtomicU64>,
        level: Arc<AtomicLevelMeter>,
    }

    impl Default for WasapiBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl std::fmt::Debug for WasapiBackend {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("WasapiBackend")
                .field("spec", &self.spec)
                .field("active", &self.worker.is_some())
                .finish_non_exhaustive()
        }
    }

    impl WasapiBackend {
        /// Creates a new idle Windows WASAPI audio backend.
        #[must_use]
        pub fn new() -> Self {
            Self {
                spec: AudioSpec::default(),
                stop_flag: Arc::new(AtomicBool::new(false)),
                stop_event: None,
                worker: None,
                playback_tx: None,
                capture_rx: None,
                clock_ns: Arc::new(AtomicU64::new(0)),
                level: Arc::new(AtomicLevelMeter::new()),
            }
        }

        /// Reads captured microphone samples (for [`StreamDirection::Input`] streams).
        pub fn read_captured_f32(&mut self, dst: &mut [f32]) -> usize {
            self.capture_rx.as_mut().map_or(0, |rx| rx.read_slice(dst))
        }

        /// Returns live lock-free RMS/peak meter updated directly by the WASAPI RT thread.
        #[must_use]
        pub fn level_meter(&self) -> Arc<AtomicLevelMeter> {
            Arc::clone(&self.level)
        }

        fn close_stream(&mut self) {
            self.stop_flag.store(true, Ordering::Release);
            if let Some(ev) = self.stop_event.as_ref() {
                ev.signal();
            }
            if let Some(handle) = self.worker.take() {
                let _ = handle.join();
            }
            self.stop_event = None;
            self.playback_tx = None;
            self.capture_rx = None;
        }
    }

    impl AudioBackend for WasapiBackend {
        fn open_stream(&mut self, direction: StreamDirection, spec: AudioSpec) -> io::Result<()> {
            self.close_stream();
            self.spec = spec;
            self.clock_ns.store(0, Ordering::Relaxed);
            self.stop_flag = Arc::new(AtomicBool::new(false));
            let stop_event = Arc::new(WinEvent::new(true)?);

            let eff_channels = usize::from(if spec.channels == 0 { 2 } else { spec.channels });
            let eff_rate = usize::try_from(if spec.sample_rate == 0 {
                48_000
            } else {
                spec.sample_rate
            })
            .unwrap_or(48_000);
            let ring_samples = (eff_rate.saturating_mul(eff_channels) / 4).max(4096);
            let (tx, rx) = spsc_ring(ring_samples);
            let (playback_rx, capture_tx) = match direction {
                StreamDirection::Output => {
                    self.playback_tx = Some(tx);
                    (Some(rx), None)
                }
                StreamDirection::Input => {
                    self.capture_rx = Some(rx);
                    (None, Some(tx))
                }
            };

            let (ready_tx, ready_rx) = mpsc::sync_channel::<io::Result<()>>(1);
            let stop_flag_cl = Arc::clone(&self.stop_flag);
            let stop_event_cl = Arc::clone(&stop_event);
            let clock_cl = Arc::clone(&self.clock_ns);
            let level_cl = Arc::clone(&self.level);

            let worker = thread::Builder::new()
                .name("iney-wasapi-rt".to_string())
                .spawn(move || {
                    run_wasapi_thread(WasapiThreadArgs {
                        direction,
                        spec,
                        stop_flag: stop_flag_cl,
                        stop_event: stop_event_cl,
                        playback_rx,
                        capture_tx,
                        clock_ns: clock_cl,
                        level: level_cl,
                        ready_tx,
                    });
                })?;

            match ready_rx.recv() {
                Ok(Ok(())) => {
                    self.stop_event = Some(stop_event);
                    self.worker = Some(worker);
                    Ok(())
                }
                Ok(Err(err)) => {
                    let _ = worker.join();
                    self.playback_tx = None;
                    self.capture_rx = None;
                    Err(err)
                }
                Err(_) => {
                    let _ = worker.join();
                    self.playback_tx = None;
                    self.capture_rx = None;
                    Err(io::Error::other(
                        "WASAPI worker thread terminated during init",
                    ))
                }
            }
        }

        fn write_interleaved_f32(&mut self, samples: &[f32]) -> usize {
            self.playback_tx
                .as_mut()
                .map_or(0, |tx| tx.write_slice(samples))
        }

        fn playback_clock_ns(&self) -> u64 {
            self.clock_ns.load(Ordering::Relaxed)
        }
    }

    impl Drop for WasapiBackend {
        fn drop(&mut self) {
            self.close_stream();
        }
    }
}

#[cfg(target_os = "windows")]
pub use imp::WasapiBackend;

/// Non-Windows stub for [`WasapiBackend`] so cross-platform callers compile without `#[cfg]`.
#[cfg(not(target_os = "windows"))]
#[derive(Debug)]
pub struct WasapiBackend {
    level: Arc<AtomicLevelMeter>,
}

#[cfg(not(target_os = "windows"))]
impl Default for WasapiBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_os = "windows"))]
impl WasapiBackend {
    #[must_use]
    pub fn new() -> Self {
        Self {
            level: Arc::new(AtomicLevelMeter::new()),
        }
    }

    pub fn read_captured_f32(&mut self, _dst: &mut [f32]) -> usize {
        0
    }

    #[must_use]
    pub fn level_meter(&self) -> Arc<AtomicLevelMeter> {
        Arc::clone(&self.level)
    }
}

#[cfg(not(target_os = "windows"))]
impl AudioBackend for WasapiBackend {
    fn open_stream(&mut self, _direction: StreamDirection, _spec: AudioSpec) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "WASAPI audio backend is only available on Windows",
        ))
    }

    fn write_interleaved_f32(&mut self, _samples: &[f32]) -> usize {
        0
    }

    fn playback_clock_ns(&self) -> u64 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave_format_extensible_matches_win32_mmreg_layout() {
        let fmt = build_f32_wave_format(AudioSpec {
            sample_rate: 48_000,
            channels: 2,
        });
        let tag = { fmt.format.format_tag };
        let channels = { fmt.format.channels };
        let rate = { fmt.format.samples_per_sec };
        let block_align = { fmt.format.block_align };
        let avg_bytes = { fmt.format.avg_bytes_per_sec };
        let bits = { fmt.format.bits_per_sample };
        let cb_size = { fmt.format.cb_size };
        let valid_bits = { fmt.valid_bits_per_sample };
        let mask = { fmt.channel_mask };
        let sub = { fmt.sub_format };

        assert_eq!(tag, WAVE_FORMAT_EXTENSIBLE);
        assert_eq!(channels, 2);
        assert_eq!(rate, 48_000);
        assert_eq!(block_align, 8);
        assert_eq!(avg_bytes, 48_000 * 8);
        assert_eq!(bits, 32);
        assert_eq!(cb_size, 22);
        assert_eq!(valid_bits, 32);
        assert_eq!(mask, 0x3);
        assert_eq!(sub, KSDATAFORMAT_SUBTYPE_IEEE_FLOAT);
    }

    #[test]
    fn audio_clock_conversion_is_overflow_safe() {
        assert_eq!(audio_clock_to_ns(48_000, 48_000), 1_000_000_000);
        assert_eq!(audio_clock_to_ns(24_000, 48_000), 500_000_000);
        assert_eq!(audio_clock_to_ns(123, 0), 0);
        // Large device clock counter (e.g. 10 hours at 48kHz) must not overflow u64 multiplication.
        assert_eq!(
            audio_clock_to_ns(48_000 * 36_000, 48_000),
            36_000_000_000_000
        );
    }

    #[test]
    fn remap_interleaved_handles_mono_stereo_upmix_and_downmix() {
        let mono = [0.25_f32, -0.5, 0.75];
        let mut stereo = [0.0_f32; 6];
        assert_eq!(remap_interleaved_f32(&mono, 1, &mut stereo, 2), 3);
        assert_eq!(stereo, [0.25, 0.25, -0.5, -0.5, 0.75, 0.75]);

        let stereo_in = [1.0_f32, 0.0, -0.5, 0.5];
        let mut mono_out = [0.0_f32; 2];
        assert_eq!(remap_interleaved_f32(&stereo_in, 2, &mut mono_out, 1), 2);
        assert!((mono_out[0] - 0.5).abs() < 1e-6);
        assert!(mono_out[1].abs() < 1e-6);
    }
}
