//! Codec selection for screen share: AV1 when the GPU can encode it, else H.264.

use livekit::options::VideoCodec as LkCodec;
use livekit::webrtc::rtp_sender::VideoEncoderBackend;
use sivryn_protocol::media::VideoCodec;

/// Only affects incoming video. The Windows factory keeps the standard
/// WebRTC decoder available for every format when hardware is unavailable.
pub fn hardware_decode(allow: bool) {
    #[cfg(windows)]
    unsafe {
        unsafe extern "C" {
            fn sivryn_hardware_decode(allow: bool);
        }
        sivryn_hardware_decode(allow)
    }
    #[cfg(not(windows))]
    let _ = allow;
}

/// Video codecs the local GPU can encode in hardware.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HardwareEncoders {
    pub av1: bool,
    pub h264: bool,
    pub hevc: bool,
}

impl HardwareEncoders {
    pub fn supports(&self, codec: VideoCodec) -> bool {
        match codec {
            VideoCodec::Av1 => self.av1,
            VideoCodec::H264 => self.h264,
            VideoCodec::Vp8 | VideoCodec::Vp9 => false,
        }
    }

    /// Asks Media Foundation which hardware encoders are installed.
    #[cfg(windows)]
    pub fn detect() -> Self {
        if !crate::media_foundation_available() {
            return Self::default();
        }
        windows_mf::detect().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "hardware encoder detection failed; assuming none");
            Self::default()
        })
    }

    // TODO: VideoToolbox (macOS) and VAAPI/NVENC (Linux) detection.
    #[cfg(not(windows))]
    pub fn detect() -> Self {
        Self::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direct {
    Nvenc,
    Amf,
}

/// What the screen share will be encoded with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodecChoice {
    pub codec: VideoCodec,
    pub hardware: bool,
    pub direct: Option<Direct>,
}

// Only peers with the encrypted AV1 OBU adapter may negotiate AV1.
pub(crate) const ATTRIBUTE: &str = "sivryn.video.decoders.v2";
const ALL: [VideoCodec; 4] = [VideoCodec::Av1, VideoCodec::H264, VideoCodec::Vp8, VideoCodec::Vp9];

fn name(codec: VideoCodec) -> &'static str {
    CodecChoice { codec, hardware: false, direct: None }.livekit_codec().as_str()
}

/// Use the same WebRTC runtime as the call. A Media Foundation transform
/// alone doesn't mean this build of WebRTC can use it.
#[derive(Debug, Clone)]
pub struct Capabilities {
    pub decode: Vec<VideoCodec>,
    pub encode: Vec<VideoCodec>,
    pub hardware: Vec<VideoCodec>,
    pub nvenc: Vec<VideoCodec>,
    pub amf: Vec<VideoCodec>,
}

impl Capabilities {
    pub fn local() -> &'static Self {
        static CAPS: std::sync::OnceLock<Capabilities> = std::sync::OnceLock::new();
        CAPS.get_or_init(|| {
            let runtime = livekit::rtc_engine::lk_runtime::LkRuntime::instance();
            let factory = runtime.pc_factory();
            let caps = factory.get_rtp_receiver_capabilities(livekit::webrtc::MediaType::Video);
            let decode = ALL
                .into_iter()
                .filter(|c| {
                    caps.codecs.iter().any(|entry| {
                        entry.mime_type.rsplit('/').next().is_some_and(|v| v.eq_ignore_ascii_case(name(*c)))
                    })
                })
                .collect();
            let encoders = |backend| -> Vec<VideoCodec> {
                let codes = factory.video_encoder_codecs(backend);
                ALL.into_iter().filter(|c| codes.iter().any(|v| v.as_str() == name(*c))).collect()
            };
            let encode = encoders(VideoEncoderBackend::Auto);
            let hardware = encoders(VideoEncoderBackend::Hardware);
            #[cfg(windows)]
            let (mut nvenc, mut amf) = (Vec::new(), Vec::new());
            #[cfg(windows)]
            {
                let passthrough = encoders(VideoEncoderBackend::PreEncoded);
                tracing::info!(?passthrough, ?hardware, "WebRTC screen encoder backends");
                for codec in [VideoCodec::Av1, VideoCodec::H264] {
                    if encode.contains(&codec) && !hardware.contains(&codec) && passthrough.contains(&codec) {
                        if crate::nvenc::probe(codec) {
                            nvenc.push(codec);
                        } else if crate::amf::probe(codec) {
                            amf.push(codec);
                        }
                    }
                }
            }
            #[cfg(not(windows))]
            let (nvenc, amf) = (vec![], vec![]);
            let caps = Self { decode, encode, hardware, nvenc, amf };
            #[cfg(windows)]
            if let Some(backend) = caps.direct(VideoCodec::H264) {
                crate::simulcast::register(backend);
            }
            caps
        })
    }

    pub(crate) fn for_simulcast(&mut self) {
        // Use the WebRTC adapter so every layer gets its own rate control,
        // keyframe requests and per-layer fallback.
        if self.direct(VideoCodec::H264).is_some() {
            self.hardware.push(VideoCodec::H264);
        }
        self.nvenc.clear();
        self.amf.clear();
    }

    pub fn direct(&self, codec: VideoCodec) -> Option<Direct> {
        if self.nvenc.contains(&codec) {
            Some(Direct::Nvenc)
        } else if self.amf.contains(&codec) {
            Some(Direct::Amf)
        } else {
            None
        }
    }

    /// Intersect every viewer with the real local encoder list. Legacy
    /// clients don't advertise codecs. Use the baseline pair for those.
    pub fn choose(&self, preference: &[VideoCodec], viewers: &[Option<String>]) -> Option<CodecChoice> {
        self.select(preference, viewers, None)
    }

    fn select(
        &self,
        preference: &[VideoCodec],
        viewers: &[Option<String>],
        preferred: Option<VideoCodec>,
    ) -> Option<CodecChoice> {
        let common = |c: &VideoCodec| {
            self.encode.contains(c)
                && viewers.iter().all(|list| match list {
                    None => matches!(c, VideoCodec::H264 | VideoCodec::Vp8),
                    Some(values) => values.split(',').any(|v| v.trim().eq_ignore_ascii_case(name(*c))),
                })
        };
        let hardware = |c: &VideoCodec| self.hardware.contains(c) || self.direct(*c).is_some();
        preferred
            .filter(|c| preference.contains(c) && common(c))
            .or_else(|| preference.iter().copied().find(|c| common(c) && hardware(c)))
            .or_else(|| preference.iter().copied().filter(|c| *c != VideoCodec::Av1).find(common))
            .or_else(|| [VideoCodec::H264, VideoCodec::Vp8, VideoCodec::Vp9, VideoCodec::Av1].into_iter().find(common))
            .map(|codec| CodecChoice { codec, hardware: hardware(&codec), direct: self.direct(codec) })
    }

    pub(crate) fn for_room(
        &self,
        room: &livekit::Room,
        preference: &[VideoCodec],
        preferred: Option<VideoCodec>,
    ) -> Option<CodecChoice> {
        let viewers = room.remote_participants().values().map(|p| p.attributes().remove(ATTRIBUTE)).collect::<Vec<_>>();
        self.select(preference, &viewers, preferred)
    }
}

pub(crate) async fn announce(room: std::sync::Arc<livekit::Room>) {
    let Ok(caps) = tokio::task::spawn_blocking(Capabilities::local).await else { return };
    if caps.decode.is_empty() {
        return;
    }
    let list = caps.decode.iter().copied().map(name).collect::<Vec<_>>().join(",");
    let legacy =
        caps.decode.iter().copied().filter(|codec| *codec != VideoCodec::Av1).map(name).collect::<Vec<_>>().join(",");
    let attributes =
        std::collections::HashMap::from([(ATTRIBUTE.to_owned(), list), ("sivryn.video.decoders".to_owned(), legacy)]);
    if let Err(e) = room.local_participant().set_attributes(attributes).await {
        tracing::warn!(error=%e,"could not announce video decoders");
    }
}

impl CodecChoice {
    pub fn livekit_codec(&self) -> LkCodec {
        match self.codec {
            VideoCodec::Av1 => LkCodec::AV1,
            VideoCodec::H264 => LkCodec::H264,
            VideoCodec::Vp9 => LkCodec::VP9,
            VideoCodec::Vp8 => LkCodec::VP8,
        }
    }

    pub fn encoder_backend(&self) -> VideoEncoderBackend {
        if self.direct.is_some() {
            VideoEncoderBackend::PreEncoded
        } else if self.hardware {
            VideoEncoderBackend::Hardware
        } else {
            VideoEncoderBackend::Software
        }
    }

    /// AV1/VP9 use SVC with temporal layers only: weak viewers get fewer
    /// frames per second but always full resolution, which keeps text sharp.
    /// H.264 has no SVC in WebRTC and uses simulcast instead.
    pub fn scalability_mode(&self) -> Option<String> {
        match self.codec {
            VideoCodec::Av1 | VideoCodec::Vp9 => Some(if self.direct.is_some() { "L1T1" } else { "L1T3" }.to_owned()),
            VideoCodec::H264 | VideoCodec::Vp8 => None,
        }
    }

    pub fn simulcast(&self) -> bool {
        self.direct.is_none() && self.scalability_mode().is_none()
    }
}

#[cfg(windows)]
mod windows_mf {
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::core::GUID;

    use super::HardwareEncoders;

    pub fn detect() -> windows::core::Result<HardwareEncoders> {
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE)? };
        let result = HardwareEncoders {
            av1: has_hw_encoder(MFVideoFormat_AV1),
            h264: has_hw_encoder(MFVideoFormat_H264),
            hevc: has_hw_encoder(MFVideoFormat_HEVC),
        };
        unsafe { MFShutdown()? };
        Ok(result)
    }

    fn has_hw_encoder(subtype: GUID) -> bool {
        let output = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype };
        let mut activates: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        let ok = unsafe {
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                None,
                Some(&output),
                &mut activates,
                &mut count,
            )
        }
        .is_ok();

        if !activates.is_null() {
            // Release the COM objects, then the array Media Foundation allocated.
            unsafe {
                for i in 0..count as usize {
                    std::ptr::drop_in_place(activates.add(i));
                }
                CoTaskMemFree(Some(activates as *const _));
            }
        }
        ok && count > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PREF: &[VideoCodec] = &[VideoCodec::Av1, VideoCodec::H264];

    #[test]
    fn compatible_codec_follows_the_whole_room() {
        use VideoCodec::*;
        let caps = Capabilities {
            amf: vec![],
            nvenc: vec![],
            decode: vec![],
            encode: ALL.to_vec(),
            hardware: vec![Av1, H264],
        };
        let all = Some("av1,h264,vp8".to_string());
        let next = |viewers: &[Option<String>]| caps.choose(PREF, viewers).map(|c| c.codec);
        assert_eq!(next(std::slice::from_ref(&all)), Some(Av1));
        assert_eq!(next(&[all.clone(), None]), Some(H264));
        assert_eq!(next(&[all.clone(), Some("h264".into())]), Some(H264));
        assert_eq!(next(&[all.clone(), Some("vp8".into())]), Some(Vp8));
        assert_eq!(next(&[all.clone(), Some("vp9".into())]), None);
        assert_eq!(next(&[all]), Some(Av1));
        assert_eq!(next(&[Some("not-av1".into())]), None);
        assert_eq!(caps.choose(PREF, &[]).unwrap().scalability_mode().as_deref(), Some("L1T3"));
    }

    #[test]
    fn amd_and_explicit_preferences_still_require_a_compatible_receiver() {
        use VideoCodec::*;
        let caps = Capabilities {
            amf: vec![Av1, H264],
            nvenc: vec![],
            encode: ALL.to_vec(),
            decode: vec![],
            hardware: vec![],
        };
        let choice = caps.select(&ALL, &[Some("av1,h264".into())], Some(H264)).unwrap();
        assert_eq!(choice.direct, Some(Direct::Amf));
        assert_eq!(choice.codec, H264);
        assert!(!choice.simulcast());
        assert_eq!(caps.select(&ALL, &[None], Some(Av1)).unwrap().codec, H264);
        assert_eq!(caps.select(&ALL, &[Some("av1".into())], None).unwrap().scalability_mode().as_deref(), Some("L1T1"));
    }
    #[test]
    fn software_and_missing_encoders() {
        use VideoCodec::*;
        let mut caps =
            Capabilities { amf: vec![], nvenc: vec![], decode: vec![], encode: vec![H264, Vp8, Av1], hardware: vec![] };
        let choice = caps.choose(PREF, &[]).unwrap();
        assert_eq!(choice, CodecChoice { codec: H264, hardware: false, direct: None });
        assert!(choice.simulcast());
        caps.encode = vec![Vp8];
        assert_eq!(caps.choose(PREF, &[None]).unwrap().codec, Vp8);
    }

    #[test]
    fn local_codecs_come_from_the_runtime() {
        let caps = Capabilities::local();
        println!("{caps:?}");
        assert!(caps.decode.contains(&VideoCodec::Vp8));
        assert!(caps.encode.contains(&VideoCodec::Vp8));
        assert!(caps.choose(PREF, &[None]).is_some());
    }
}
