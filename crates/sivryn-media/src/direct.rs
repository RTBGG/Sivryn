//! Both hardware encoders feed the same encrypted WebRTC passthrough track.
use crate::{amf, codec::Direct, nvenc};
use livekit::webrtc::prelude::{I420Buffer, VideoResolution};
use livekit::webrtc::video_frame::{EncodedFrameType, EncodedVideoCodec, EncodedVideoFrame, VideoBuffer};
use livekit::webrtc::video_source::native::NativeVideoSource;
use rusty_nvenc::{HostFrame, RateControl};
use sivryn_protocol::media::{ScreenShareLimits, VideoCodec};

enum Encoder {
    Nvenc(Box<rusty_nvenc::Encoder>),
    Amf(amf::Encoder),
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
        backend: Direct,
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
            self.active = Some((
                w,
                h,
                match backend {
                    Direct::Nvenc => Encoder::Nvenc(Box::new(nvenc::open(codec, w, h, limits.max_fps, target)?)),
                    Direct::Amf => Encoder::Amf(amf::Encoder::open(codec, w, h, limits.max_fps, target)?),
                },
            ));
            self.force = true;
            self.bitrate = target;
        }
        let encoder = &mut self.active.as_mut().unwrap().2;
        let changed = target.abs_diff(self.bitrate) > self.bitrate / 20;
        if changed {
            self.bitrate = target;
        }
        let force = source.take_keyframe_request() || self.force;
        let packet;
        let (payload, key) = match encoder {
            Encoder::Nvenc(enc) => {
                if changed {
                    enc.reconfigure(RateControl::cbr(target))?;
                }
                let (y, u, v) = buffer.data();
                let (sy, su, sv) = buffer.strides();
                let mut frame =
                    HostFrame::yuv420p((y, sy as usize), (u, su as usize), (v, sv as usize), timestamp_us as u64);
                frame.force_keyframe = force;
                packet = enc.encode_host_frame(&frame)?.ok_or("no low-latency output")?;
                (packet.data.as_slice(), packet.keyframe)
            }
            Encoder::Amf(enc) => enc.encode(buffer, if changed { target } else { 0 }, timestamp_us, force)?,
        };
        self.force = !source.capture_encoded_frame(&EncodedVideoFrame {
            codec: if codec == VideoCodec::Av1 { EncodedVideoCodec::AV1 } else { EncodedVideoCodec::H264 },
            payload,
            timestamp_us,
            frame_type: if key { EncodedFrameType::Key } else { EncodedFrameType::Delta },
            resolution: VideoResolution { width: w, height: h },
            frame_metadata: None,
        });
        Ok(())
    }
}
