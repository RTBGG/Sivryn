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

async fn check_receiver_modes(room: &Room) {
    use crate::video::{Demand, Receive, Viewport, apply_demand, spawn_feed};
    use livekit::prelude::RemoteTrack;
    let (owner, publication, video) = room
        .remote_participants()
        .into_values()
        .find_map(|p| {
            p.track_publications().into_values().filter(|v| v.source() == TrackSource::Screenshare).find_map(|v| {
                let RemoteTrack::Video(video) = v.track()? else { return None };
                Some((p.identity().to_string(), v, video))
            })
        })
        .expect("subscribed screen");
    let mut feed = spawn_feed(owner, TrackSource::Screenshare, video, publication.dimension());
    for (mode, view, on) in [
        (Receive::Auto, Viewport::Hidden, false),
        (Receive::Auto, Viewport::Tile, true),
        (Receive::Paused, Viewport::Large, false),
        (Receive::Audio, Viewport::Large, false),
        (Receive::P720, Viewport::Large, true),
        (Receive::Original, Viewport::Large, true),
    ] {
        feed.frames.borrow_and_update();
        apply_demand(room, &feed, Demand { mode, view });
        assert_eq!(publication.is_enabled(), on);
        if on {
            tokio::time::timeout(Duration::from_secs(6), feed.frames.changed()).await.unwrap().unwrap();
            let frame = feed.frames.borrow();
            let frame = frame.as_ref().unwrap();
            assert!(frame.rgba().len() == frame.width as usize * frame.height as usize * 4);
            if view == Viewport::Tile {
                assert!(frame.height <= 360);
            }
        }
    }
    check_decoded_audio(room).await;
}

async fn encrypted_pair(instance: &str) -> (Arc<Room>, Arc<Room>) {
    let mut rooms = encrypted_rooms(instance, 2).await;
    (rooms.remove(0), rooms.remove(0))
}

async fn encrypted_rooms(instance: &str, total: usize) -> Vec<Arc<Room>> {
    let host = client(instance).await;
    let guild = host.create_guild("Test", "Text", "Call").await.unwrap();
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
    let mut rooms = vec![join(&host).await];
    for _ in 1..total {
        let viewer = client(instance).await;
        viewer.accept_invite(&host.create_invite(guild.guild.id).await.unwrap()).await.unwrap();
        rooms.push(join(&viewer).await);
    }
    rooms
}

#[tokio::test]
async fn live_codec_change_and_measured_streams() {
    if std::env::var("SIVRYN_TEST_LIVEKIT").as_deref() != Ok("1") {
        return;
    }
    let instance = std::env::var("SIVRYN_TEST_INSTANCE").unwrap();
    let expected = std::env::var("SIVRYN_TEST_DECODER").unwrap_or_default();
    if expected == "software" {
        crate::codec::hardware_decode(false);
    }
    sivryn_client_core::install_crypto_provider();
    tokio::time::timeout(Duration::from_secs(110), async {
        let (room, remote) = encrypted_pair(&instance).await;
        crate::codec::announce(remote.clone()).await;
        let hardware_available = |codec| Capabilities::local().direct(codec).is_some();
        let high = hardware_available(VideoCodec::H264);
        let direct = hardware_available(VideoCodec::Av1);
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
        let mut publisher = Publisher {
            adaptive: false,
            preferred: None,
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
        let choice = Capabilities::local().for_room(&room, &publisher.limits.codec_preference, None).unwrap();
        if direct {
            assert_eq!(choice.codec, VideoCodec::Av1);
        }
        let (ready, rx) = tokio::sync::oneshot::channel();
        let (quality, updates) = watch::channel((limits.clone(), ContentHint::Detail, None));
        let task = tokio::spawn(async move { publisher.run(choice, ready, updates).await });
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
                    let large = high
                        && output
                            .target
                            .borrow()
                            .as_ref()
                            .is_some_and(|t| t.codec.direct.is_some() && t.limits.max_height == 1440);
                    let mut pixels = if large { I420Buffer::new(2560, 1440) } else { I420Buffer::new(640, 360) };
                    let (y, u, v) = pixels.data_mut();
                    y.fill((i % 200 + 20) as u8);
                    // Force multi-packet frames, including after a key rotation.
                    for (n, px) in y.iter_mut().take(16_384).enumerate() {
                        *px = ((n * 197 + n / 7 + i * 19) % 220 + 16) as u8;
                    }
                    u.fill(100);
                    v.fill(140);
                    output.send(pixels, start.elapsed().as_micros() as i64);
                }
            }
        });
        let mut tx = Sampler::default();
        let mut rx = Sampler::default();
        let mut stages = vec![("H264", "h264"), ("VP8", "vp8"), ("VP9", "vp9"), ("AV1", "av1"), ("H264", "h264,vp8")];
        if choice.codec == VideoCodec::Av1 {
            stages.insert(0, ("AV1", ""));
        }
        if hardware_available(VideoCodec::H264) {
            stages.push(("H264", "fallback"));
            stages.push(("AV1", "av1"));
        }
        stages.push(("H264", "quality"));
        let mut software = false;
        let mut key = 42;
        for (codec, advertised) in stages {
            let mut rotated = false;
            let fallback = advertised == "fallback";
            if advertised == "quality" {
                quality.send_modify(|(limits, hint, preferred)| {
                    limits.max_fps = 15;
                    limits.max_bitrate_bps = 720_000;
                    limits.max_width = 640;
                    limits.max_height = 360;
                    *hint = ContentHint::Motion;
                    *preferred = Some(VideoCodec::H264);
                });
                remote
                    .local_participant()
                    .set_attributes(std::collections::HashMap::from([(
                        crate::codec::ATTRIBUTE.into(),
                        "h264,av1".into(),
                    )]))
                    .await
                    .unwrap();
            } else if fallback {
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
                let hardware = hardware_available(current.codec) && !software;
                if advertised == "quality" && source.borrow().as_ref().unwrap().limits.max_fps != 15 {
                    assert!(attempt < 24, "quality change timed out");
                    continue;
                }
                if current.direct.is_some() == hardware
                    && sent.screens.iter().any(|s| {
                        s.codec == codec
                            && matches!(s.encoder.as_str(), "NVIDIA NVENC" | "AMD AMF") == hardware
                            && !s.encoder.is_empty()
                            && s.bps.is_some_and(|b| b > 0.0)
                    })
                    && received.screens.iter().any(|s| {
                        s.codec == codec
                            && (!hardware || !high || s.height == 1440 || advertised == "quality")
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
                    assert!(sent.encrypted && received.encrypted);
                    if matches!(codec, "AV1" | "H264") {
                        check_decoded_screen(&remote).await;
                        check_decoded_audio(&remote).await;
                    }
                    println!("confirmed {codec}, {current:?}, {:?}, {:?}", sent.screens, received.screens);
                    if !expected.is_empty() && matches!(codec, "AV1" | "H264") {
                        let decoded = received.screens.iter().find(|s| s.codec == codec).unwrap();
                        let gpu = decoded.decoder.starts_with("D3D11") || decoded.decoder.contains("NVDEC");
                        assert_eq!(
                            gpu,
                            matches!(expected.as_str(), "hardware" | "handoff"),
                            "{} {}",
                            codec,
                            decoded.decoder
                        );
                        if expected == "handoff" && decoded.height == 1440 {
                            crate::codec::hardware_decode(false);
                            tokio::time::timeout(Duration::from_secs(12), async {
                                loop {
                                    tokio::time::sleep(Duration::from_millis(500)).await;
                                    let sample = rx.sample(&remote).await.unwrap();
                                    assert!(sample.encrypted);
                                    if let Some(software) = sample.screens.iter().find(|s| {
                                        s.codec == codec
                                            && !s.decoder.is_empty()
                                            && !s.decoder.starts_with("D3D11")
                                            && s.fps > 0.0
                                    }) {
                                        check_decoded_screen(&remote).await;
                                        println!("handoff {codec} {}", software.decoder);
                                        break;
                                    }
                                }
                            })
                            .await
                            .expect("failed live decoder switch");
                            crate::codec::hardware_decode(true);
                        }
                    }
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
        check_receiver_modes(&remote).await;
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

/// Optional loopback benchmark. Software by default, opt in to GPU layers.
/// A scrolling textured strip creates sustained demand without capturing
/// the user's desktop. Throughput is measured, not fixed by the test.
#[tokio::test]
async fn live_1440p_motion() {
    if std::env::var("SIVRYN_TEST_MOTION").as_deref() != Ok("1") {
        return;
    }
    let instance = std::env::var("SIVRYN_TEST_INSTANCE").unwrap();
    sivryn_client_core::install_crypto_provider();
    let (room, remote) = encrypted_pair(&instance).await;
    let limits = ScreenShareLimits { max_fps: 30, ..Default::default() };
    let (source, mut output) = Output::channel();
    let publisher = Publisher {
        adaptive: true,
        preferred: None,
        room: room.clone(),
        video_source: source,
        limits: limits.clone(),
        hint: ContentHint::Motion,
        stop: Arc::default(),
        budget: Arc::new(AtomicU32::new(100)),
    };
    let hardware = std::env::var("SIVRYN_TEST_SIMULCAST").as_deref() == Ok("1");
    if hardware {
        assert!(Capabilities::local().direct(VideoCodec::H264).is_some());
    }
    let codec = CodecChoice { codec: VideoCodec::H264, hardware, direct: None };
    let sid = publisher.publish(codec).await.unwrap();
    let frames = tokio::spawn(async move {
        let start = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_secs_f64(1. / 30.));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut pattern = vec![0; 2560 * (1440 + 24)];
        let mut seed = 123u32;
        for v in &mut pattern {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *v = (seed >> 24) as u8;
        }
        for i in 0..1800 {
            tick.tick().await;
            let mut pixels = I420Buffer::new(2560, 1440);
            let (y, u, v) = pixels.data_mut();
            let offset = (i * 91_387) % (2560 * 1440);
            y.fill(95);
            let strip = (i * 8 % 1300) * 2560;
            y[strip..strip + 2560 * 24].copy_from_slice(&pattern[offset..offset + 2560 * 24]);
            u.fill(101);
            v.fill(137);
            output.send(pixels, start.elapsed().as_micros() as i64);
        }
    });
    let mut tx = Sampler::default();
    let mut rx = Sampler::default();
    let mut peak = 0f64;
    let mut target_peak = 0f64;
    let mut layers = 0;
    for _ in 0..16 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let sent = tx.sample(&room).await.unwrap();
        let received = rx.sample(&remote).await.unwrap();
        println!(
            "motion send {:?}, receive {:?}, available {:?}",
            sent.screens, received.screens, sent.available_outgoing_bps
        );
        assert!(sent.encrypted && received.encrypted);
        if let Some(s) = sent.screens.first() {
            layers = layers.max(s.encoder.matches("NVIDIA NVENC").count() + s.encoder.matches("AMD AMF").count());
        }
        if let Some(bps) = sent.screens.first().and_then(|s| s.target_bps) {
            target_peak = target_peak.max(bps);
        }
        if let Some(bps) = received.screens.first().filter(|s| s.height == 1440).and_then(|s| s.bps) {
            peak = peak.max(bps);
        }
    }
    if hardware {
        let publication = remote
            .remote_participants()
            .values()
            .flat_map(|p| p.track_publications().into_values())
            .find(|p| p.source() == TrackSource::Screenshare)
            .unwrap();
        assert_eq!(publication.encryption_type(), livekit::e2ee::EncryptionType::Gcm);
        println!("simulcast {} {:?}", publication.simulcasted(), publication.dimension());
        for h in [360, 720, 1440] {
            publication.update_video_dimensions(livekit::track::TrackDimension(h * 16 / 9, h));
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    let received = rx.sample(&remote).await.unwrap();
                    assert!(received.encrypted);
                    if let Some(s) = received.screens.first() {
                        println!("select {h}: {} {} {}", s.height, s.fps, s.decoder);
                        if s.height == h && s.fps > 0. && s.bps.is_some_and(|b| b > 0.) {
                            break;
                        }
                    }
                }
            })
            .await
            .expect("simulcast layer selection");
        }
    }
    frames.abort();
    room.local_participant().unpublish_track(&sid).await.unwrap();
    remote.close().await.unwrap();
    room.close().await.unwrap();
    println!("1440p receive peak {peak:.0}, encoder target peak {target_peak:.0}");
    assert!(peak > 0. && target_peak > 0.);
    if hardware {
        assert_eq!(layers, if std::env::var_os("SIVRYN_TEST_LAYER_FAILURE").is_some() { 2 } else { 3 });
    }
}

#[tokio::test]
async fn two_encrypted_screens_keep_independent_demand() {
    use crate::video::{Demand, Receive, Viewport, apply_demand, spawn_feed};
    use livekit::prelude::RemoteTrack;
    if std::env::var("SIVRYN_TEST_LIVEKIT").as_deref() != Ok("1") {
        return;
    }
    sivryn_client_core::install_crypto_provider();
    tokio::time::timeout(Duration::from_secs(40), async {
        let rooms = encrypted_rooms(&std::env::var("SIVRYN_TEST_INSTANCE").unwrap(), 3).await;
        let viewer = &rooms[2];
        let mut jobs = tokio::task::JoinSet::new();
        for room in &rooms[..2] {
            let source = NativeVideoSource::new(VideoResolution { width: 640, height: 480 }, true);
            let video = LocalVideoTrack::create_video_track("generated", RtcVideoSource::Native(source.clone()));
            let options =
                TrackPublishOptions { source: TrackSource::Screenshare, simulcast: false, ..Default::default() };
            let publication = room.local_participant().publish_track(LocalTrack::Video(video), options).await.unwrap();
            assert_eq!(publication.encryption_type(), livekit::e2ee::EncryptionType::Gcm);
            jobs.spawn(async move {
                let start = Instant::now();
                for n in 0..500 {
                    let mut buf = I420Buffer::new(640, 480);
                    let (y, u, v) = buf.data_mut();
                    y.fill(50 + (n % 120) as u8);
                    u.fill(100);
                    v.fill(140);
                    let mut frame = VideoFrame::new(VideoRotation::VideoRotation0, buf);
                    frame.timestamp_us = start.elapsed().as_micros() as i64;
                    source.capture_frame(&frame);
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }
            });
        }
        let mut feeds = loop {
            let feeds = viewer
                .remote_participants()
                .into_values()
                .filter_map(|p| {
                    let publication =
                        p.track_publications().into_values().find(|p| p.source() == TrackSource::Screenshare)?;
                    let RemoteTrack::Video(video) = publication.track()? else { return None };
                    Some((
                        spawn_feed(p.identity().to_string(), TrackSource::Screenshare, video, publication.dimension()),
                        publication,
                    ))
                })
                .collect::<Vec<_>>();
            if feeds.len() == 2 {
                break feeds;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        for active in [0, 1, 0, 1] {
            for (i, (feed, publication)) in feeds.iter().enumerate() {
                let view = if i == active { Viewport::Large } else { Viewport::Hidden };
                apply_demand(viewer, feed, Demand { mode: Receive::Auto, view });
                assert_eq!(publication.is_enabled(), i == active);
            }
            let frames = &mut feeds[active].0.frames;
            frames.borrow_and_update();
            frames.changed().await.unwrap();
            assert_eq!(frames.borrow().as_ref().unwrap().height, 480);
        }
        for (feed, _) in &mut feeds {
            apply_demand(viewer, feed, Demand { mode: Receive::Auto, view: Viewport::Tile });
            feed.frames.wait_for(|f| f.as_ref().is_some_and(|f| f.height == 360)).await.unwrap();
        }
        jobs.shutdown().await;
        drop(feeds);
        for room in rooms {
            room.close().await.unwrap();
        }
    })
    .await
    .expect("two encrypted screen shares");
}

#[tokio::test]
async fn isolated_preflight_reports_only_transport() {
    if std::env::var("SIVRYN_TEST_LIVEKIT").as_deref() != Ok("1") {
        return;
    }
    sivryn_client_core::install_crypto_provider();
    let api = client(&std::env::var("SIVRYN_TEST_INSTANCE").unwrap()).await;
    let (url, token) = api.voice_probe().await.unwrap();
    let path = crate::stats::probe(&url, &token, vec![42; 32]).await.unwrap();
    assert!(matches!(path.as_str(), "UDP" | "TCP" | "TURN · TCP" | "TURN · UDP" | "TURN · TLS"));
    println!("ICE {path}");
}
