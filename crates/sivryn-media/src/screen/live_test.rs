//! Exercise WebRTC and a local SFU with generated frames only. No desktop,
//! sound device or microphone is opened by this test.
use super::*;
use crate::stats::Sampler;
use livekit::prelude::{LocalAudioTrack, RoomOptions};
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

#[tokio::test]
async fn live_codec_change_and_measured_streams() {
    if std::env::var("SIVRYN_TEST_LIVEKIT").as_deref() != Ok("1") {
        return;
    }
    let instance = std::env::var("SIVRYN_TEST_INSTANCE").unwrap();
    sivryn_client_core::install_crypto_provider();
    tokio::time::timeout(Duration::from_secs(75), async {
        let host = client(&instance).await;
        let viewer = client(&instance).await;
        let guild = host.create_guild("Test", "Text", "Call").await.unwrap();
        viewer.accept_invite(&host.create_invite(guild.guild.id).await.unwrap()).await.unwrap();
        let channel = guild.channels.iter().find(|c| c.kind == ChannelKind::Voice).unwrap().id;
        let join = async |api: &ApiClient| {
            let info = api.join_voice(channel).await.unwrap();
            let (room, _) = Room::connect(&info.livekit_url, &info.token, RoomOptions::default()).await.unwrap();
            Arc::new(room)
        };
        let room = join(&host).await;
        let remote = join(&viewer).await;
        crate::codec::announce(remote.clone()).await;
        let nvenc = &Capabilities::local().nvenc;
        let high = nvenc.contains(&VideoCodec::Av1);
        let limits = ScreenShareLimits {
            max_width: if high { 2560 } else { 640 },
            max_height: if high { 1440 } else { 360 },
            max_fps: 20,
            max_bitrate_bps: if high { 6_000_000 } else { 800_000 },
            codec_preference: vec![VideoCodec::H264, VideoCodec::Vp8],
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
        assert_eq!(choice.codec, VideoCodec::H264);
        let (ready, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move { publisher.run(choice, ready).await });
        rx.await.unwrap().unwrap();
        let frames = tokio::spawn(async move {
            let start = Instant::now();
            let mut tick = tokio::time::interval(Duration::from_millis(10));
            for i in 0..7500 {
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
                    u.fill(100);
                    v.fill(140);
                    output.send(pixels, start.elapsed().as_micros() as i64, &limits);
                }
            }
        });
        let mut tx = Sampler::default();
        let mut rx = Sampler::default();
        let mut stages = vec![("H264", ""), ("VP8", "vp8"), ("AV1", "av1"), ("H264", "h264,vp8")];
        if nvenc.contains(&VideoCodec::H264) {
            stages.push(("H264", "fallback"));
        }
        for (codec, advertised) in stages {
            let fallback = advertised == "fallback";
            if fallback {
                source.borrow().as_ref().unwrap().failed.store(true, Ordering::Release);
            } else if !advertised.is_empty() {
                remote
                    .local_participant()
                    .set_attributes(std::collections::HashMap::from([(
                        "sivryn.video.decoders".into(),
                        advertised.to_owned(),
                    )]))
                    .await
                    .unwrap();
            }
            for attempt in 0..15 {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let sent = tx.sample(&room).await.unwrap();
                let received = rx.sample(&remote).await.unwrap();
                if attempt == 14 {
                    println!("send {sent:?} receive {received:?}");
                }
                let current = source.borrow().as_ref().unwrap().codec;
                let hardware = nvenc.contains(&current.codec) && !fallback;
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
                    println!("confirmed {codec}, {current:?}, {:?}, {:?}", sent.screens, received.screens);
                    break;
                }
                assert!(attempt < 14, "missing real {codec} measurements");
            }
        }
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
