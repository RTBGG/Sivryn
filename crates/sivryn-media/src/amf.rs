//! Synchronous low-latency AMF encoder. Owned exclusively by the capture thread.
use livekit::webrtc::{prelude::I420Buffer, video_frame::VideoBuffer};
use sivryn_protocol::media::VideoCodec;
use std::{ffi::c_void, ptr::NonNull};

unsafe extern "C" {
    pub(super) fn sivryn_amf_open(av1: i32, w: i32, h: i32, fps: i32, rate: i32) -> *mut c_void;
    pub(super) fn sivryn_amf_close(encoder: *mut c_void);
    pub(super) fn sivryn_amf_encode(
        encoder: *mut c_void,
        y: *const u8,
        sy: i32,
        u: *const u8,
        su: i32,
        v: *const u8,
        sv: i32,
        rate: i32,
        pts: i64,
        force: i32,
        output: *mut *const u8,
        key: *mut i32,
    ) -> usize;
}

pub(super) struct Encoder {
    ptr: NonNull<c_void>,
    size: (u32, u32),
}

// The DX11 device uses multithread protection by default and the instance is
// exclusively owned (never Sync). No borrowed input survives encode().
unsafe impl Send for Encoder {}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: this is the unique owner of the handle returned by open.
        unsafe { sivryn_amf_close(self.ptr.as_ptr()) }
    }
}

impl Encoder {
    pub fn open(codec: VideoCodec, w: u32, h: u32, fps: u32, rate: u32) -> Result<Self, &'static str> {
        if w == 0
            || h == 0
            || !w.is_multiple_of(2)
            || !h.is_multiple_of(2)
            || w > 16384
            || h > 16384
            || fps > 240
            || rate > i32::MAX as u32
        {
            return Err("unsupported AMF configuration");
        }
        // SAFETY: arguments passed by value, no references retained.
        let ptr = unsafe {
            sivryn_amf_open(i32::from(codec == VideoCodec::Av1), w as i32, h as i32, fps as i32, rate as i32)
        };
        Ok(Self { ptr: NonNull::new(ptr).ok_or("AMF not available")?, size: (w, h) })
    }

    pub fn encode(
        &mut self,
        frame: &I420Buffer,
        rate: u32,
        timestamp_us: i64,
        force: bool,
    ) -> Result<(&[u8], bool), &'static str> {
        let (w, h) = self.size;
        let (y, u, v) = frame.data();
        let (sy, su, sv) = frame.strides();
        for (plane, stride, width, height) in [(y, sy, w, h), (u, su, w / 2, h / 2), (v, sv, w / 2, h / 2)] {
            if (frame.width(), frame.height()) != self.size
                || stride < width
                || stride > 65536
                || plane.len() < (stride * (height - 1) + width) as usize
                || rate > i32::MAX as u32
            {
                return Err("invalid AMF input");
            }
        }
        let mut key = 0;
        let mut output = std::ptr::null();
        // SAFETY: the three planes above cover all rows, including padding.
        // The returned packet belongs to this encoder until its next mutable use.
        let size = unsafe {
            sivryn_amf_encode(
                self.ptr.as_ptr(),
                y.as_ptr(),
                sy as i32,
                u.as_ptr(),
                su as i32,
                v.as_ptr(),
                sv as i32,
                rate as i32,
                timestamp_us.saturating_mul(10),
                force.into(),
                &mut output,
                &mut key,
            )
        };
        if size == 0 || size > 64 * 1024 * 1024 || output.is_null() || (force && key == 0) {
            return Err("no valid AMF output");
        }
        Ok((unsafe { std::slice::from_raw_parts(output, size) }, key != 0))
    }
}

pub(super) fn probe(codec: VideoCodec) -> bool {
    let ok = Encoder::open(codec, 1280, 720, 30, 2_000_000).is_ok_and(|mut encoder| {
        let mut frame = I420Buffer::new(1280, 720);
        let (y, u, v) = frame.data_mut();
        y.fill(80);
        u.fill(128);
        v.fill(128);
        encoder.encode(&frame, 0, 0, true).is_ok() && encoder.encode(&frame, 1_500_000, 33333, false).is_ok()
    });
    tracing::info!(?codec, ok, "AMD AMF screen encoder probe");
    ok
}
