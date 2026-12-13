//! PulseAudio simple playback ABI, also served by PipeWire's PulseAudio server.
use anyhow::{ensure, Context, Result};
use libloading::Library;
use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    ptr::{self, NonNull},
};
#[repr(C)]
struct SampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}
#[repr(C)]
struct BufferAttr {
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    fragsize: u32,
}
type Open = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    c_int,
    *const c_char,
    *const c_char,
    *const SampleSpec,
    *const c_void,
    *const BufferAttr,
    *mut c_int,
) -> *mut c_void;
type Write = unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int;
type Drain = unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int;
type Free = unsafe extern "C" fn(*mut c_void);
pub(super) struct Sink {
    stream: NonNull<c_void>,
    write: Write,
    free: Free,
    drain: Drain,
    // The stream and function pointers remain valid until Drop closes it.
    _library: Library,
}

// libpulse-simple connects with default flags. After an output failure
// each new attempt can fork the entire scene to start a missing daemon,
// write-protecting gigabytes of pages on the rendering thread as well.
// Let the first connection use the desktop's normal autostart policy.
// On recovery, resolve a running server with autospawn disabled and give
// simple playback that explicit address. This also honours remote servers,
// user configuration and changes to the default server.
//
// SAFETY: library is the live libpulse-simple handle (and thus retains
// libpulse). Signatures and constants follow pulse/{mainloop,context,def}.h.
unsafe fn running_server(library: &Library) -> Result<CString> {
    type Handle = *mut c_void;
    type New = unsafe extern "C" fn() -> Handle;
    type Api = unsafe extern "C" fn(Handle) -> Handle;
    type Iterate = unsafe extern "C" fn(Handle, c_int, *mut c_int) -> c_int;
    type Create = unsafe extern "C" fn(Handle, *const c_char) -> Handle;
    type Connect = unsafe extern "C" fn(Handle, *const c_char, u32, Handle) -> c_int;
    type State = unsafe extern "C" fn(Handle) -> c_int;
    type Server = unsafe extern "C" fn(Handle) -> *const c_char;
    const NO_AUTOSPAWN: u32 = 1;
    const READY: c_int = 4;
    unsafe {
        let new = library.get::<New>(b"pa_mainloop_new\0")?;
        let api = library.get::<Api>(b"pa_mainloop_get_api\0")?;
        let iter = library.get::<Iterate>(b"pa_mainloop_iterate\0")?;
        let free = library.get::<Free>(b"pa_mainloop_free\0")?;
        let create = library.get::<Create>(b"pa_context_new\0")?;
        let connect = library.get::<Connect>(b"pa_context_connect\0")?;
        let state = library.get::<State>(b"pa_context_get_state\0")?;
        let server = library.get::<Server>(b"pa_context_get_server\0")?;
        let disconnect = library.get::<Free>(b"pa_context_disconnect\0")?;
        let release = library.get::<Free>(b"pa_context_unref\0")?;

        let pump = new();
        ensure!(!pump.is_null(), "creating PulseAudio main loop");
        let context = create(api(pump), c"LongVoxel".as_ptr());
        let mut address = None;
        if !context.is_null() {
            if connect(context, ptr::null(), NO_AUTOSPAWN, ptr::null_mut()) >= 0 {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
                while matches!(state(context), 1..=3) && std::time::Instant::now() < deadline {
                    match iter(pump, 0, ptr::null_mut()) {
                        -1 => break,
                        0 => std::thread::sleep(std::time::Duration::from_millis(2)),
                        _ => (),
                    }
                }
                if state(context) == READY {
                    let name = server(context);
                    if !name.is_null() {
                        address = Some(CStr::from_ptr(name).to_owned());
                    }
                }
                disconnect(context);
            }
            release(context);
        }
        free(pump);
        address.context("no running PulseAudio server")
    }
}

impl Sink {
    pub fn open(retry: bool) -> Result<Self> {
        // The ABI here corresponds to pulse/simple.h, pulse/sample.h and pulse/def.h.
        unsafe {
            let library = Library::new("libpulse-simple.so.0")
                .context("loading the PulseAudio client library")?;
            let open: Open = *library.get(b"pa_simple_new\0")?;
            let write = *library.get(b"pa_simple_write\0")?;
            let drain = *library.get(b"pa_simple_drain\0")?;
            let free = *library.get(b"pa_simple_free\0")?;
            const FLOAT32_LE: c_int = 5;
            const FLOAT32_BE: c_int = 6;
            const PLAYBACK: c_int = 1;
            let spec = SampleSpec {
                format: if cfg!(target_endian = "little") {
                    FLOAT32_LE
                } else {
                    FLOAT32_BE
                },
                rate: super::super::RATE,
                channels: 2,
            };
            let bytes = 480 * 2 * 4;
            let attr = BufferAttr {
                maxlength: u32::MAX,
                tlength: 4 * bytes,
                prebuf: u32::MAX,
                minreq: bytes,
                fragsize: u32::MAX,
            };
            let mut error = 0;
            let server = retry.then(|| running_server(&library)).transpose()?;
            let raw = open(
                server.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                c"LongVoxel".as_ptr(),
                PLAYBACK,
                ptr::null(),
                c"Scene".as_ptr(),
                &spec,
                ptr::null(),
                &attr,
                &mut error,
            );
            let stream = NonNull::new(raw).with_context(|| {
                format!("opening the default playback sink (PulseAudio error {error})")
            })?;
            Ok(Self {
                stream,
                write,
                free,
                drain,
                _library: library,
            })
        }
    }
    pub fn drain(&self) -> Result<()> {
        let mut error = 0;
        let result = unsafe { (self.drain)(self.stream.as_ptr(), &mut error) };
        ensure!(
            result >= 0,
            "draining the playback sink (PulseAudio error {error})"
        );
        Ok(())
    }
    pub fn write(&self, samples: &[[f32; 2]]) -> Result<()> {
        let mut error = 0;
        let bytes: &[u8] = bytemuck::cast_slice(samples);
        // pa_simple_write consumes the slice synchronously on the owning thread.
        let r = unsafe {
            (self.write)(
                self.stream.as_ptr(),
                bytes.as_ptr().cast(),
                bytes.len(),
                &mut error,
            )
        };
        ensure!(
            r >= 0,
            "writing to the playback sink (PulseAudio error {error})"
        );
        Ok(())
    }
}
impl Drop for Sink {
    fn drop(&mut self) {
        unsafe { (self.free)(self.stream.as_ptr()) }
    }
}
