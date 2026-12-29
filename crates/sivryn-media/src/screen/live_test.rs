//! Exercise WebRTC and a local SFU with generated frames only. No desktop,
//! sound device or microphone is opened by this test.
use super::*;
use crate::stats::Sampler;
use livekit::prelude::LocalAudioTrack;
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource, native::NativeAudioSource};
use sivryn_client_core::ApiClient;
use sivryn_protocol::{MessageId, api::RegisterRequest, media::VideoCodec, model::ChannelKind};

async fn client(instance: &str) -> ApiClient {
    let mut api = ApiClient::new(instance).unwrap();
    let username = format!("rtc{}", &MessageId::new().to_string()[24..]);
    api.register(&RegisterRequest { username, password: "local-test-password".into(), invite_code: None })
        .await
        .unwrap();
    api
}

/// Make sure the microphone still delivers non-silent PCM after rekeying.
async fn check_decoded_audio(room: &Room) {
    use futures::StreamExt;
    use livekit::prelude::RemoteTrack;
    use livekit::webrtc::audio_stream::native::NativeAudioStream;
    let track = room
        .remote_participants()
        .values()
        .flat_map(|p| p.track_publications().into_values())
        .filter(|p| p.source() == TrackSource::Microphone)
        .find_map(|p| match p.track()? {
            RemoteTrack::Audio(audio) => Some(audio),
            _ => None,
        })
        .expect("subscribed microphone");
    let mut stream = NativeAudioStream::new(track.rtc_track(), 48000, 1);
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(frame) = stream.next().await {
            if frame.data.iter().any(|s| s.unsigned_abs() > 300) {
                return;
            }
        }
        panic!("audio ended before decoded samples arrived");
    })
    .await
    .expect("audible samples after rekey");
}

/// Check actual decoded pixels after the key change. Inbound RTP and
/// positive receive statistics alone do not prove a usable picture.
async fn check_decoded_screen(room: &Room) {
    use futures::StreamExt;
    use livekit::prelude::RemoteTrack;
    use livekit::webrtc::video_stream::native::NativeVideoStream;
    let track = room
        .remote_participants()
        .values()
        .flat_map(|p| p.track_publications().into_values())
        .filter(|p| p.source() == TrackSource::Screenshare)
        .find_map(|p| match p.track()? {
            RemoteTrack::Video(video) => Some(video),
            _ => None,
        })
        .expect("subscribed screen");
    let mut stream = NativeVideoStream::new(track.rtc_track());
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut previous = None;
        while let Some(frame) = stream.next().await {
            let buffer = frame.buffer.to_i420();
            let (y, u, v) = buffer.data();
            let value = y[y.len() / 2];
            if u[u.len() / 2].abs_diff(100) < 10 && v[v.len() / 2].abs_diff(140) < 10 {
                if previous.is_some_and(|last: u8| value.abs_diff(last) > 2) {
                    return;
                }
                previous = Some(value);
            }
        }
        panic!("video ended before decoded frames arrived");
    })
    .await
    .expect("moving test pattern after AV1 rekey");
}

#[tokio::test]
async fn live_codec_change_and_measured_streams() {
    if std::env::var("SIVRYN_TEST_LIVEKIT").as_deref() != Ok("1") {
        return;
    }
    let instance = std::env::var("SIVRYN_TEST_INSTANCE").unwrap();
    sivryn_client_core::install_crypto_provider();
    tokio::time::timeout(Duration::from_secs(110), async {
        let host = client(&instance).await;
        let viewer = client(&instance).await;
        let guild = host.create_guild("Test", "Text", "Call").await.unwrap();
        viewer.accept_invite(&host.create_invite(guild.guild.id).await.unwrap()).await.unwrap();
        let channel = guild.channels.iter().find(|c| c.kind == ChannelKind::Voice).unwrap().id;
        let join = async |api: &ApiClient| {
            let info = api.join_voice(channel).await.unwrap();
            let (room, _) =
                Room::connect(&info.livekit_url, &info.token, crate::call::encrypted_options(vec![42; 32]).unwrap())
                    .await
                    .unwrap();
            crate::call::require_encrypted(&room).unwrap();
            Arc::new(room)
        };
        let room = join(&host).await;
        let remote = join(&viewer).await;
        crate::codec::announce(remote.clone()).await;
        let nvenc = &Capabilities::local().nvenc;
        let high = nvenc.contains(&VideoCodec::H264);
        let direct = nvenc.contains(&VideoCodec::Av1);
        tokio::time::timeout(Duration::from_secs(5), async {
            while !room.remote_participants().values().any(|p| p.attributes().contains_key(crate::codec::ATTRIBUTE)) {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        let limits = ScreenShareLimits {
            max_width: if high { 2560 } else { 640 },
            max_height: if high { 1440 } else { 360 },
            max_fps: 20,
            max_bitrate_bps: if high { 6_000_000 } else { 800_000 },
            codec_preference: vec![VideoCodec::Av1, VideoCodec::H264, VideoCodec::Vp8],
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (source, mut output) = Output::channel();
        let publisher = Publisher {
            room: room.clone(),
            video_source: source.clone(),
            limits: limits.clone(),
            hint: ContentHint::Detail,
            stop: stop.clone(),
            budget: Arc::new(AtomicU32::new(100)),
        };
        let audio = NativeAudioSource::new(AudioSourceOptions::default(), 48000, 1, 0);
        let mic = LocalAudioTrack::create_audio_track("test-audio", RtcAudioSource::Native(audio.clone()));
        let options = TrackPublishOptions { source: TrackSource::Microphone, ..Default::default() };
        room.local_participant().publish_track(LocalTrack::Audio(mic), options).await.unwrap();
        let choice = Capabilities::local().for_room(&room, &publisher.limits.codec_preference).unwrap();
        if direct {
            assert_eq!(choice.codec, VideoCodec::Av1);
        }
        let (ready, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move { publisher.run(choice, ready).await });
        rx.await.unwrap().unwrap();
        let frames = tokio::spawn(async move {
            let start = Instant::now();
            let mut tick = tokio::time::interval(Duration::from_millis(10));
            for i in 0..11000 {
                tick.tick().await;
                let data = (0..480).map(|j| ((j % 120 - 60) * 48) as i16).collect::<Vec<_>>();
                let _ = audio
                    .capture_frame(&AudioFrame {
                        data: data.into(),
                        sample_rate: 48000,
                        num_channels: 1,
                        samples_per_channel: 480,
                    })
                    .await;
                if i % 5 == 0 {
                    let large = high && output.target.borrow().as_ref().is_some_and(|t| t.codec.nvenc);
                    let mut pixels = if large { I420Buffer::new(2560, 1440) } else { I420Buffer::new(640, 360) };
                    let (y, u, v) = pixels.data_mut();
                    y.fill((i % 200 + 20) as u8);
                    // Force multi-packet frames, including after a key rotation.
                    for (n, px) in y.iter_mut().take(16_384).enumerate() {
                        *px = ((n * 197 + n / 7 + i * 19) % 220 + 16) as u8;
                    }
                    u.fill(100);
                    v.fill(140);
                    output.send(pixels, start.elapsed().as_micros() as i64, &limits);
                }
            }
        });
        let mut tx = Sampler::default();
        let mut rx = Sampler::default();
        let mut stages = vec![("H264", "h264"), ("VP8", "vp8"), ("VP9", "vp9"), ("AV1", "av1"), ("H264", "h264,vp8")];
        if choice.codec == VideoCodec::Av1 {
            stages.insert(0, ("AV1", ""));
        }
        if nvenc.contains(&VideoCodec::H264) {
            stages.push(("H264", "fallback"));
            stages.push(("AV1", "av1"));
        }
        let mut software = false;
        let mut key = 42;
        for (codec, advertised) in stages {
            let mut rotated = false;
            let fallback = advertised == "fallback";
            if fallback {
                software = true;
                source.borrow().as_ref().unwrap().failed.store(true, Ordering::Release);
            } else if !advertised.is_empty() {
                remote
                    .local_participant()
                    .set_attributes(std::collections::HashMap::from([(
                        crate::codec::ATTRIBUTE.into(),
                        advertised.to_owned(),
                    )]))
                    .await
                    .unwrap();
            }
            for attempt in 0..25 {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let sent = tx.sample(&room).await.unwrap();
                let received = rx.sample(&remote).await.unwrap();
                if attempt == 24 {
                    println!("send {sent:?} receive {received:?}");
                }
                let current = source.borrow().as_ref().unwrap().codec;
                let hardware = nvenc.contains(&current.codec) && !software;
                if current.nvenc == hardware
                    && sent.screens.iter().any(|s| {
                        s.codec == codec
                            && (s.encoder == "NVIDIA NVENC") == hardware
                            && !s.encoder.is_empty()
                            && s.bps.is_some_and(|b| b > 0.0)
                    })
                    && received.screens.iter().any(|s| {
                        s.codec == codec
                            && (!hardware || !high || s.height == 1440)
                            && s.width > 0
                            && s.height > 0
                            && s.fps > 0.0
                            && s.bps.is_some_and(|b| b > 0.0)
                    })
                    && sent.audio_bps.is_some_and(|b| b > 0.0)
                    && received.loss_percent.is_some()
                    && received.jitter_ms.is_some()
                {
                    if codec == "AV1" && !rotated {
                        assert!(attempt < 24);
                        key += 1;
                        for endpoint in [&room, &remote] {
                            crate::call::VoiceCall::update_media_key(endpoint, vec![key; 32]).unwrap();
                        }
                        rotated = true;
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        continue;
                    }
                    if codec == "AV1" {
                        check_decoded_screen(&remote).await;
                        check_decoded_audio(&remote).await;
                    }
                    println!("confirmed {codec}, {current:?}, {:?}, {:?}", sent.screens, received.screens);
                    break;
                }
                assert!(attempt < 24, "missing real {codec} measurements");
            }
        }
        assert!(
            room.local_participant()
                .track_publications()
                .values()
                .all(|p| p.encryption_type() == livekit::e2ee::EncryptionType::Gcm)
        );
        assert!(room.e2ee_manager().frame_cryptors().len() >= 2);
        stop.store(true, Ordering::Release);
        task.await.unwrap().unwrap();
        frames.abort();
        assert!(room.local_participant().track_publications().values().all(|p| p.source() != TrackSource::Screenshare));
        remote.close().await.unwrap();
        room.close().await.unwrap();
    })
    .await
    .expect("LiveKit media loop");
}
