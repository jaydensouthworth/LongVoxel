//! PulseAudio simple playback ABI, also served by PipeWire's PulseAudio server.
use anyhow::{ensure, Context, Result};
use libloading::Library;
use std::{
    ffi::{c_char, c_int, c_void},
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
impl Sink {
    pub fn open() -> Result<Self> {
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
            let raw = open(
                ptr::null(),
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
