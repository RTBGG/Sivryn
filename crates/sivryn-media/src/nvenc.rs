//! Windows WebRTC ships without its NVIDIA backend. Feed encoded access units
//! through LiveKit's passthrough encoder, keeping all driver work off the UI.
use rusty_nvenc::{Config, Encoder, HostFrame, PixelFormat, Profile, RateControl, Tuning};
use sivryn_protocol::media::VideoCodec;

pub(super) fn open(codec: VideoCodec, w: u32, h: u32, fps: u32, bitrate: u32) -> Result<Encoder, rusty_nvenc::Error> {
    let mut config = match codec {
        VideoCodec::Av1 => Config::av1(w, h),
        VideoCodec::H264 => {
            let mut c = Config::h264(w, h);
            c.profile = Profile::H264Baseline;
            c
        }
        _ => unreachable!(),
    };
    config.pixel_format = PixelFormat::Yuv420p;
    config.frame_rate = (fps, 1);
    config.rate_control = RateControl::cbr(bitrate);
    config.tuning = Tuning::UltraLowLatency;
    config.gop_length = Some(fps * 3);
    config.zero_reorder_delay = Some(true);
    config.b_frames = Some(0);
    config.output_delay = Some(0);
    Encoder::new(&config)
}

pub(crate) fn probe(codec: VideoCodec) -> bool {
    let result = open(codec, 640, 360, 30, 800_000).and_then(|mut enc| {
        let y = vec![80; 640 * 360];
        let uv = vec![128; 320 * 180];
        enc.encode_host_frame(&HostFrame::yuv420p((&y, 640), (&uv, 320), (&uv, 320), 0))
    });
    let ok = matches!(&result,Ok(Some(p)) if p.keyframe && !p.data.is_empty());
    tracing::info!(?codec,ok,error=?result.err(),"NVENC screen encoder probe");
    ok
}
