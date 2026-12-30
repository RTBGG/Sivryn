//! One low-latency session per H.264 simulcast layer. WebRTC keeps its
//! software fallback per layer and owns all frame encryption and transport.
use crate::{amf, codec::Direct, nvenc};
use rusty_nvenc::{HostFrame, RateControl};
use sivryn_protocol::media::VideoCodec;
use std::ffi::c_void;

type Open = unsafe extern "C" fn(i32, i32, i32, i32, i32) -> *mut c_void;
type Close = unsafe extern "C" fn(*mut c_void);
type Encode = unsafe extern "C" fn(
    *mut c_void,
    *const u8,
    i32,
    *const u8,
    i32,
    *const u8,
    i32,
    i32,
    i64,
    i32,
    *mut *const u8,
    *mut i32,
) -> usize;

pub(super) fn register(backend: Direct) {
    unsafe extern "C" {
        fn sivryn_register_encoder(open: Open, close: Close, encode: Encode, amd: bool);
    }
    // The factory retains only static function pointers for a probed driver.
    unsafe {
        match backend {
            Direct::Nvenc => sivryn_register_encoder(open, close, encode, false),
            Direct::Amf => {
                sivryn_register_encoder(amf::sivryn_amf_open, amf::sivryn_amf_close, amf::sivryn_amf_encode, true)
            }
        }
    }
}

struct Layer {
    encoder: rusty_nvenc::Encoder,
    width: usize,
    height: usize,
    packet: Vec<u8>,
}

unsafe extern "C" fn open(_: i32, w: i32, h: i32, fps: i32, rate: i32) -> *mut c_void {
    if !(16..=4096).contains(&w)
        || !(16..=4096).contains(&h)
        || (w | h) & 1 != 0
        || !(1..=120).contains(&fps)
        || rate <= 0
    {
        return std::ptr::null_mut();
    }
    #[cfg(test)]
    if h == 720 && std::env::var_os("SIVRYN_TEST_LAYER_FAILURE").is_some() {
        return std::ptr::null_mut();
    }
    let Ok(encoder) = nvenc::open(VideoCodec::H264, w as u32, h as u32, fps as u32, rate as u32) else {
        return std::ptr::null_mut();
    };
    Box::into_raw(Box::new(Layer { encoder, width: w as usize, height: h as usize, packet: Vec::new() })).cast()
}
unsafe extern "C" fn close(ptr: *mut c_void) {
    // The C++ layer calls close exactly once after the last encode.
    unsafe { drop(Box::from_raw(ptr.cast::<Layer>())) }
}

unsafe extern "C" fn encode(
    ptr: *mut c_void,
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
) -> usize {
    // All calls on a layer run serially on WebRTC's encoder queue. The caller
    // owns an I420 buffer of the configured size through the callback.
    let layer = unsafe { &mut *ptr.cast::<Layer>() };
    let (w, h) = (layer.width, layer.height);
    if y.is_null()
        || u.is_null()
        || v.is_null()
        || !(w as i32..=65536).contains(&sy)
        || !(w as i32 / 2..=65536).contains(&su)
        || !(w as i32 / 2..=65536).contains(&sv)
    {
        return 0;
    }
    if rate > 0 && layer.encoder.reconfigure(RateControl::cbr(rate as u32)).is_err() {
        return 0;
    }
    let plane = |p, stride: i32, width, height| {
        let stride = stride as usize;
        (unsafe { std::slice::from_raw_parts(p, stride * (height - 1) + width) }, stride)
    };
    let mut frame = HostFrame::yuv420p(
        plane(y, sy, w, h),
        plane(u, su, w / 2, h / 2),
        plane(v, sv, w / 2, h / 2),
        (pts.max(0) / 10) as u64,
    );
    frame.force_keyframe = force != 0;
    let Ok(Some(packet)) = layer.encoder.encode_host_frame(&frame) else { return 0 };
    layer.packet = packet.data;
    // The wrapper copies the packet synchronously before the next encode.
    unsafe {
        *output = layer.packet.as_ptr();
        *key = packet.keyframe.into();
    }
    layer.packet.len()
}
