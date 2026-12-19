//! Dynamic `dlopen("libpipewire-0.3.so.0")` low-latency `PipeWire` playback & microphone capture.
//!
//! Zero C-compiler build dependencies, zero `PulseAudio`/ALSA legacy code, and strictly wait-free
//! SPSC ringbuffer transfers inside the real-time `PipeWire` `process` callback.

#![cfg(target_os = "linux")]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::dsp::AtomicLevelMeter;
use crate::ringbuf::{RingConsumer, RingProducer, spsc_ring};
use crate::{AudioBackend, AudioSpec, StreamDirection};

// Verified against PipeWire 1.6.12 / SPA 0.2 headers on x86_64/aarch64 Linux:
const PW_VERSION_STREAM_EVENTS: u32 = 2;
const PW_ID_ANY: u32 = u32::MAX;
const PW_DIRECTION_INPUT: u32 = 0;
const PW_DIRECTION_OUTPUT: u32 = 1;
const PW_STREAM_FLAG_AUTOCONNECT: u32 = 1 << 0;
const PW_STREAM_FLAG_MAP_BUFFERS: u32 = 1 << 2;
const PW_STREAM_FLAG_RT_PROCESS: u32 = 1 << 4;

#[repr(C)]
struct PwStreamEvents {
    version: u32,
    _pad: u32,
    destroy: Option<unsafe extern "C" fn(*mut c_void)>,
    state_changed: Option<unsafe extern "C" fn(*mut c_void, c_int, c_int, *const c_char)>,
    control_info: Option<unsafe extern "C" fn(*mut c_void, u32, *const c_void)>,
    io_changed: Option<unsafe extern "C" fn(*mut c_void, u32, *mut c_void, u32)>,
    param_changed: Option<unsafe extern "C" fn(*mut c_void, u32, *const c_void)>,
    add_buffer: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    remove_buffer: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    process: Option<unsafe extern "C" fn(*mut c_void)>,
    drained: Option<unsafe extern "C" fn(*mut c_void)>,
    command: Option<unsafe extern "C" fn(*mut c_void, *const c_void)>,
    trigger_done: Option<unsafe extern "C" fn(*mut c_void)>,
}

#[repr(C)]
struct PwBuffer {
    buffer: *mut SpaBuffer,
    user_data: *mut c_void,
    size: u64,
    requested: u64,
    time: u64,
}

#[repr(C)]
struct SpaBuffer {
    n_metas: u32,
    n_datas: u32,
    metas: *mut c_void,
    datas: *mut SpaData,
}

#[repr(C)]
struct SpaData {
    type_: u32,
    flags: u32,
    fd: i64,
    mapoffset: u32,
    maxsize: u32,
    data: *mut c_void,
    chunk: *mut SpaChunk,
}

#[repr(C)]
struct SpaChunk {
    offset: u32,
    size: u32,
    stride: i32,
    flags: i32,
}

#[allow(clippy::type_complexity)]
struct PipeWireFns {
    _lib: *mut c_void,
    pw_init: unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char),
    pw_thread_loop_new: unsafe extern "C" fn(*const c_char, *const c_void) -> *mut c_void,
    pw_thread_loop_get_loop: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    pw_thread_loop_start: unsafe extern "C" fn(*mut c_void) -> c_int,
    pw_thread_loop_lock: unsafe extern "C" fn(*mut c_void),
    pw_thread_loop_unlock: unsafe extern "C" fn(*mut c_void),
    pw_thread_loop_stop: unsafe extern "C" fn(*mut c_void),
    pw_thread_loop_destroy: unsafe extern "C" fn(*mut c_void),
    pw_properties_new: unsafe extern "C" fn(*const c_char, ...) -> *mut c_void,
    pw_stream_new_simple: unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        *mut c_void,
        *const PwStreamEvents,
        *mut c_void,
    ) -> *mut c_void,
    pw_stream_connect:
        unsafe extern "C" fn(*mut c_void, u32, u32, u32, *mut *const c_void, u32) -> c_int,
    pw_stream_dequeue_buffer: unsafe extern "C" fn(*mut c_void) -> *mut PwBuffer,
    pw_stream_queue_buffer: unsafe extern "C" fn(*mut c_void, *mut PwBuffer) -> c_int,
    pw_stream_destroy: unsafe extern "C" fn(*mut c_void),
}

// SAFETY: `PipeWireFns` contains immutable function pointers loaded via `dlopen`.
unsafe impl Send for PipeWireFns {}
// SAFETY: `PipeWireFns` contains immutable function pointers loaded via `dlopen`.
unsafe impl Sync for PipeWireFns {}

impl PipeWireFns {
    #[allow(clippy::missing_transmute_annotations)]
    fn load() -> io::Result<Self> {
        let name = c"libpipewire-0.3.so.0";
        // SAFETY: loading standard PipeWire shared object dynamically.
        let lib = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if lib.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "libpipewire-0.3.so.0 not found",
            ));
        }

        macro_rules! sym {
            ($sym:literal) => {{
                // SAFETY: resolving exported PipeWire symbol from live dlopen handle.
                let ptr = unsafe { libc::dlsym(lib, $sym.as_ptr()) };
                if ptr.is_null() {
                    return Err(io::Error::other(format!(
                        "missing PipeWire symbol {:?}",
                        CStr::from_bytes_with_nul($sym.to_bytes_with_nul())
                    )));
                }
                // SAFETY: transmuting symbol address to its exact C ABI signature.
                unsafe { std::mem::transmute(ptr) }
            }};
        }

        Ok(Self {
            _lib: lib,
            pw_init: sym!(c"pw_init"),
            pw_thread_loop_new: sym!(c"pw_thread_loop_new"),
            pw_thread_loop_get_loop: sym!(c"pw_thread_loop_get_loop"),
            pw_thread_loop_start: sym!(c"pw_thread_loop_start"),
            pw_thread_loop_lock: sym!(c"pw_thread_loop_lock"),
            pw_thread_loop_unlock: sym!(c"pw_thread_loop_unlock"),
            pw_thread_loop_stop: sym!(c"pw_thread_loop_stop"),
            pw_thread_loop_destroy: sym!(c"pw_thread_loop_destroy"),
            pw_properties_new: sym!(c"pw_properties_new"),
            pw_stream_new_simple: sym!(c"pw_stream_new_simple"),
            pw_stream_connect: sym!(c"pw_stream_connect"),
            pw_stream_dequeue_buffer: sym!(c"pw_stream_dequeue_buffer"),
            pw_stream_queue_buffer: sym!(c"pw_stream_queue_buffer"),
            pw_stream_destroy: sym!(c"pw_stream_destroy"),
        })
    }
}

struct RtCallbackState {
    stream: *mut c_void,
    direction: StreamDirection,
    spec: AudioSpec,
    dequeue_fn: unsafe extern "C" fn(*mut c_void) -> *mut PwBuffer,
    queue_fn: unsafe extern "C" fn(*mut c_void, *mut PwBuffer) -> c_int,
    playback_rx: Option<RingConsumer>,
    capture_tx: Option<RingProducer>,
    frames_processed: Arc<AtomicU64>,
    level: Arc<AtomicLevelMeter>,
}

// SAFETY: `RtCallbackState` is owned exclusively by the PipeWire RT thread after registration.
unsafe impl Send for RtCallbackState {}

unsafe extern "C" fn on_pipewire_process(user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    // SAFETY: `user_data` points to live `Box<RtCallbackState>` kept alive until stream stop.
    let state = unsafe { &mut *user_data.cast::<RtCallbackState>() };
    if state.stream.is_null() {
        return;
    }
    // SAFETY: PipeWire guarantees dequeue/queue validity inside `process` callback.
    let pw_buf = unsafe { (state.dequeue_fn)(state.stream) };
    if pw_buf.is_null() {
        return;
    }

    // SAFETY: PipeWire `pw_buffer` and `spa_buffer` pointers are non-null when dequeued.
    let spa_buf = unsafe { (*pw_buf).buffer };
    if !spa_buf.is_null() && unsafe { (*spa_buf).n_datas } > 0 {
        let data = unsafe { &mut *(*spa_buf).datas };
        if !data.data.is_null() && !data.chunk.is_null() {
            let channels = usize::from(state.spec.channels.max(1));
            let stride = channels * size_of::<f32>();
            match state.direction {
                StreamDirection::Output => {
                    let max_frames = (data.maxsize as usize) / stride;
                    let req = unsafe { (*pw_buf).requested } as usize;
                    let frames = if req > 0 {
                        req.min(max_frames)
                    } else {
                        max_frames.min(1024)
                    };
                    let total_samples = frames * channels;
                    // SAFETY: `data.data` has at least `data.maxsize` mapped bytes.
                    let dst = unsafe {
                        std::slice::from_raw_parts_mut(data.data.cast::<f32>(), total_samples)
                    };
                    let read = state
                        .playback_rx
                        .as_mut()
                        .map_or(0, |rx| rx.read_slice(dst));
                    if read < total_samples {
                        dst[read..].fill(0.0);
                    }
                    state.level.observe(dst);
                    state
                        .frames_processed
                        .fetch_add(frames as u64, Ordering::Relaxed);
                    // SAFETY: writing chunk metadata for PipeWire playback delivery.
                    unsafe {
                        (*data.chunk).offset = 0;
                        (*data.chunk).stride = stride as i32;
                        (*data.chunk).size = (frames * stride) as u32;
                    }
                }
                StreamDirection::Input => {
                    // SAFETY: reading captured microphone PCM bytes from mapped SPA chunk.
                    let chunk = unsafe { &*data.chunk };
                    let bytes = (chunk.size as usize).min(data.maxsize as usize);
                    let offset = (chunk.offset as usize).min(data.maxsize as usize);
                    let avail_bytes = bytes.min((data.maxsize as usize).saturating_sub(offset));
                    let sample_count = avail_bytes / size_of::<f32>();
                    if sample_count > 0 && offset.is_multiple_of(size_of::<f32>()) {
                        let ptr = unsafe { data.data.cast::<f32>().add(offset / size_of::<f32>()) };
                        let src = unsafe { std::slice::from_raw_parts(ptr, sample_count) };
                        state.level.observe(src);
                        if let Some(tx) = state.capture_tx.as_mut() {
                            let _ = tx.write_slice(src);
                        }
                        state
                            .frames_processed
                            .fetch_add((sample_count / channels) as u64, Ordering::Relaxed);
                    }
                }
            }
        }
    }

    // SAFETY: returning dequeued buffer back to PipeWire graph.
    unsafe {
        let _ = (state.queue_fn)(state.stream, pw_buf);
    }
}

/// Builds a binary SPA-POD `SPA_TYPE_OBJECT_Format` for interleaved `F32` audio (`rate`, `channels`).
fn build_audio_format_pod(spec: AudioSpec) -> [u32; 34] {
    // 8-byte aligned SPA object matching `spa_format_audio_raw_build` (without channel positions
    // so arbitrary mono/stereo/multichannel counts negotiate cleanly with PipeWire).
    [
        128,     // body size in bytes (32 * 4)
        15,      // SPA_TYPE_Object
        262_147, // SPA_TYPE_OBJECT_Format
        3,       // SPA_PARAM_EnumFormat
        // Prop 1: mediaType = audio
        1,
        0,
        4,
        3,
        1,
        0,
        // Prop 2: mediaSubtype = raw
        2,
        0,
        4,
        3,
        1,
        0,
        // Prop 3: AUDIO_format = F32 (283)
        65_537,
        0,
        4,
        3,
        283,
        0,
        // Prop 4: AUDIO_rate = sample_rate (Int = type 4)
        65_539,
        0,
        4,
        4,
        spec.sample_rate,
        0,
        // Prop 5: AUDIO_channels = channels (Int = type 4)
        65_540,
        0,
        4,
        4,
        u32::from(spec.channels),
        0,
    ]
}

/// Native Linux `PipeWire` low-latency audio stream backend (playback & microphone capture).
pub struct PipeWireBackend {
    fns: PipeWireFns,
    thread_loop: *mut c_void,
    stream: *mut c_void,
    events: Box<PwStreamEvents>,
    cb_state: Option<Box<RtCallbackState>>,
    playback_tx: Option<RingProducer>,
    capture_rx: Option<RingConsumer>,
    spec: AudioSpec,
    frames_processed: Arc<AtomicU64>,
    level: Arc<AtomicLevelMeter>,
}

impl std::fmt::Debug for PipeWireBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PipeWireBackend")
            .field("spec", &self.spec)
            .field("active", &(!self.stream.is_null()))
            .finish_non_exhaustive()
    }
}

impl PipeWireBackend {
    /// Dynamically loads `libpipewire-0.3.so.0` and initializes the `PipeWire` runtime.
    pub fn new() -> io::Result<Self> {
        let fns = PipeWireFns::load()?;
        // SAFETY: `pw_init(NULL, NULL)` is safe and idempotent in PipeWire.
        unsafe {
            (fns.pw_init)(ptr::null_mut(), ptr::null_mut());
        }
        Ok(Self {
            fns,
            thread_loop: ptr::null_mut(),
            stream: ptr::null_mut(),
            events: Box::new(PwStreamEvents {
                version: PW_VERSION_STREAM_EVENTS,
                _pad: 0,
                destroy: None,
                state_changed: None,
                control_info: None,
                io_changed: None,
                param_changed: None,
                add_buffer: None,
                remove_buffer: None,
                process: Some(on_pipewire_process),
                drained: None,
                command: None,
                trigger_done: None,
            }),
            cb_state: None,
            playback_tx: None,
            capture_rx: None,
            spec: AudioSpec::default(),
            frames_processed: Arc::new(AtomicU64::new(0)),
            level: Arc::new(AtomicLevelMeter::new()),
        })
    }

    /// Reads captured microphone samples (for `StreamDirection::Input` streams).
    pub fn read_captured_f32(&mut self, dst: &mut [f32]) -> usize {
        self.capture_rx.as_mut().map_or(0, |rx| rx.read_slice(dst))
    }

    /// Returns live lock-free RMS/peak meter updated directly by the `PipeWire` RT thread.
    pub fn level_meter(&self) -> Arc<AtomicLevelMeter> {
        Arc::clone(&self.level)
    }

    fn close_stream(&mut self) {
        if !self.thread_loop.is_null() {
            // SAFETY: locking and stopping live PipeWire thread loop before tearing down stream.
            unsafe {
                (self.fns.pw_thread_loop_lock)(self.thread_loop);
                if !self.stream.is_null() {
                    (self.fns.pw_stream_destroy)(self.stream);
                    self.stream = ptr::null_mut();
                }
                (self.fns.pw_thread_loop_unlock)(self.thread_loop);
                (self.fns.pw_thread_loop_stop)(self.thread_loop);
                (self.fns.pw_thread_loop_destroy)(self.thread_loop);
            }
            self.thread_loop = ptr::null_mut();
        }
        self.cb_state = None;
        self.playback_tx = None;
        self.capture_rx = None;
    }
}

impl AudioBackend for PipeWireBackend {
    fn open_stream(&mut self, direction: StreamDirection, spec: AudioSpec) -> io::Result<()> {
        self.close_stream();
        self.spec = spec;
        self.frames_processed.store(0, Ordering::Relaxed);

        let loop_name = CString::new("iney-audio-pw").expect("valid cstr");
        // SAFETY: creating PipeWire threaded event loop.
        let tloop = unsafe { (self.fns.pw_thread_loop_new)(loop_name.as_ptr(), ptr::null()) };
        if tloop.is_null() {
            return Err(io::Error::other("pw_thread_loop_new failed"));
        }

        // SAFETY: querying underlying `pw_loop` from live thread loop.
        let pw_loop = unsafe { (self.fns.pw_thread_loop_get_loop)(tloop) };

        let ring_samples = (spec.sample_rate as usize * usize::from(spec.channels) / 4).max(4096);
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

        let mut cb_state = Box::new(RtCallbackState {
            stream: ptr::null_mut(),
            direction,
            spec,
            dequeue_fn: self.fns.pw_stream_dequeue_buffer,
            queue_fn: self.fns.pw_stream_queue_buffer,
            playback_rx,
            capture_tx,
            frames_processed: Arc::clone(&self.frames_processed),
            level: Arc::clone(&self.level),
        });
        let cb_ptr: *mut c_void = (&raw mut *cb_state).cast();

        let (stream_name, role_val) = match direction {
            StreamDirection::Output => (c"iney-playback", c"Playback"),
            StreamDirection::Input => (c"iney-capture", c"Capture"),
        };

        // SAFETY: constructing PipeWire properties & simple stream with valid null-terminated C strings.
        let props = unsafe {
            (self.fns.pw_properties_new)(
                c"media.type".as_ptr(),
                c"Audio".as_ptr(),
                c"media.category".as_ptr(),
                role_val.as_ptr(),
                c"media.role".as_ptr(),
                c"Music".as_ptr(),
                ptr::null::<c_char>(),
            )
        };
        let stream = unsafe {
            (self.fns.pw_stream_new_simple)(
                pw_loop,
                stream_name.as_ptr(),
                props,
                &raw const *self.events,
                cb_ptr,
            )
        };
        if stream.is_null() {
            // SAFETY: destroying thread loop on failure.
            unsafe { (self.fns.pw_thread_loop_destroy)(tloop) };
            return Err(io::Error::other("pw_stream_new_simple failed"));
        }
        cb_state.stream = stream;

        let pod = build_audio_format_pod(spec);
        let mut params_ptr: *const c_void = pod.as_ptr().cast();
        let pw_dir = match direction {
            StreamDirection::Output => PW_DIRECTION_OUTPUT,
            StreamDirection::Input => PW_DIRECTION_INPUT,
        };
        let flags =
            PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS | PW_STREAM_FLAG_RT_PROCESS;

        // SAFETY: connecting stream with valid SPA-POD format parameter before starting thread loop.
        let rc = unsafe {
            (self.fns.pw_stream_connect)(stream, pw_dir, PW_ID_ANY, flags, &raw mut params_ptr, 1)
        };
        if rc < 0 {
            // SAFETY: cleaning up failed PipeWire stream and loop.
            unsafe {
                (self.fns.pw_stream_destroy)(stream);
                (self.fns.pw_thread_loop_destroy)(tloop);
            }
            return Err(io::Error::other(format!(
                "pw_stream_connect failed with code {rc}"
            )));
        }

        // SAFETY: starting PipeWire RT thread loop.
        let start_rc = unsafe { (self.fns.pw_thread_loop_start)(tloop) };
        if start_rc < 0 {
            // SAFETY: cleaning up failed PipeWire thread start.
            unsafe {
                (self.fns.pw_stream_destroy)(stream);
                (self.fns.pw_thread_loop_destroy)(tloop);
            }
            return Err(io::Error::other(format!(
                "pw_thread_loop_start failed with code {start_rc}"
            )));
        }

        self.thread_loop = tloop;
        self.stream = stream;
        self.cb_state = Some(cb_state);
        Ok(())
    }

    fn write_interleaved_f32(&mut self, samples: &[f32]) -> usize {
        self.playback_tx
            .as_mut()
            .map_or(0, |tx| tx.write_slice(samples))
    }

    fn playback_clock_ns(&self) -> u64 {
        let frames = self.frames_processed.load(Ordering::Relaxed);
        let rate = u64::from(self.spec.sample_rate.max(1));
        frames.saturating_mul(1_000_000_000) / rate
    }
}

impl Drop for PipeWireBackend {
    fn drop(&mut self) {
        self.close_stream();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_pipewire_dlopen_and_stream_smoke_test() {
        let Ok(mut pw) = PipeWireBackend::new() else {
            return; // skip cleanly on headless CI without libpipewire
        };
        // Attempt opening an output stream; on headless CI without running PipeWire daemon
        // `open_stream` may fail cleanly — either way verify zero crashes & valid state.
        if pw
            .open_stream(StreamDirection::Output, AudioSpec::default())
            .is_ok()
        {
            let silence = [0.0_f32; 960];
            let written = pw.write_interleaved_f32(&silence);
            assert_eq!(written, silence.len());
            std::thread::sleep(std::time::Duration::from_millis(25));
            let _clock = pw.playback_clock_ns();
        }
    }
}
