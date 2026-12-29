//! Windows WebRTC ships without its NVIDIA backend. Feed encoded access units
//! through LiveKit's passthrough encoder, keeping all driver work off the UI.
use livekit::webrtc::prelude::{I420Buffer, VideoResolution};
use livekit::webrtc::video_frame::{EncodedFrameType, EncodedVideoCodec, EncodedVideoFrame, VideoBuffer};
use livekit::webrtc::video_source::native::NativeVideoSource;
use rusty_nvenc::{Config, Encoder, HostFrame, PixelFormat, Profile, RateControl, Tuning};
use sivryn_protocol::media::{ScreenShareLimits, VideoCodec};

fn open(codec: VideoCodec, w: u32, h: u32, fps: u32, bitrate: u32) -> Result<Encoder, rusty_nvenc::Error> {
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

#[derive(Default)]
pub(super) struct Stream {
    active: Option<(u32, u32, Encoder)>,
    bitrate: u32,
    force: bool,
}

impl Stream {
    pub fn send(
        &mut self,
        source: &NativeVideoSource,
        codec: VideoCodec,
        limits: &ScreenShareLimits,
        buffer: &I420Buffer,
        timestamp_us: i64,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (w, h) = (buffer.width(), buffer.height());
        let target = source
            .take_rate_control_request()
            .map(|r| r.target_bitrate_bps)
            .filter(|b| *b > 0)
            .unwrap_or(if self.bitrate > 0 { self.bitrate as u64 } else { limits.max_bitrate_bps.min(2_000_000) })
            .min(limits.max_bitrate_bps)
            .clamp(1, u32::MAX as u64) as u32;
        if !matches!(self.active,Some((a,b,_)) if (a,b)==(w,h)) {
            self.active = None;
            self.active = Some((w, h, open(codec, w, h, limits.max_fps, target)?));
            self.bitrate = target;
        }
        let encoder = &mut self.active.as_mut().unwrap().2;
        if target.abs_diff(self.bitrate) > self.bitrate / 20 {
            encoder.reconfigure(RateControl::cbr(target))?;
            self.bitrate = target;
        }
        let (y, u, v) = buffer.data();
        let (sy, su, sv) = buffer.strides();
        let mut frame = HostFrame::yuv420p((y, sy as usize), (u, su as usize), (v, sv as usize), timestamp_us as u64);
        frame.force_keyframe = source.take_keyframe_request() || self.force;
        let packet = encoder.encode_host_frame(&frame)?.ok_or("no low-latency output")?;
        self.force = !source.capture_encoded_frame(&EncodedVideoFrame {
            codec: if codec == VideoCodec::Av1 { EncodedVideoCodec::AV1 } else { EncodedVideoCodec::H264 },
            payload: &packet.data,
            timestamp_us,
            frame_type: if packet.keyframe { EncodedFrameType::Key } else { EncodedFrameType::Delta },
            resolution: VideoResolution { width: w, height: h },
            frame_metadata: None,
        });
        Ok(())
    }
}
