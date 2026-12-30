//! Screen share: capture → I420 → hardware encoder → LiveKit.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::watch;

use livekit::options::{TrackPublishOptions, VideoEncoding};
use livekit::prelude::{LocalTrack, LocalVideoTrack, Room, TrackSource};
use livekit::webrtc::desktop_capturer::{DesktopCaptureSourceType, DesktopCapturer, DesktopCapturerOptions};
use livekit::webrtc::native::yuv_helper;
use livekit::webrtc::prelude::{I420Buffer, RtcVideoSource, VideoFrame, VideoResolution, VideoRotation};
use livekit::webrtc::rtp_parameters::DegradationPreference;
use livekit::webrtc::video_source::native::NativeVideoSource;
use sivryn_protocol::media::{ContentHint, ScreenShareLimits, VideoCodec};

use crate::MediaError;
use crate::codec::{Capabilities, CodecChoice};

/// A screen or window that can be shared.
#[derive(Clone, Debug)]
pub struct ScreenSource {
    pub id: u64,
    pub title: String,
    pub kind: SourceKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Screen,
    Window,
}

pub(crate) fn capturer(kind: SourceKind) -> Option<DesktopCapturer> {
    let source_type = match kind {
        SourceKind::Screen => DesktopCaptureSourceType::Screen,
        SourceKind::Window => DesktopCaptureSourceType::Window,
    };
    let mut options = DesktopCapturerOptions::new(source_type);
    // The pointer is drawn by `cursor.rs` (libwebrtc's DXGI capturer has none).
    options.set_include_cursor(false);
    DesktopCapturer::new(options)
}

/// Lists screens and windows for the share picker.
pub fn list_sources() -> Vec<ScreenSource> {
    [SourceKind::Screen, SourceKind::Window]
        .into_iter()
        .filter_map(|kind| capturer(kind).map(|c| (kind, c)))
        .flat_map(|(kind, c)| {
            c.get_source_list().into_iter().enumerate().map(move |(i, s)| {
                // Screens usually come without a title.
                let title = match s.title() {
                    t if t.is_empty() && kind == SourceKind::Screen => format!("Screen {}", i + 1),
                    t => t,
                };
                ScreenSource { id: s.id(), title, kind }
            })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CaptureOptions {
    /// Percentage removed from left, top, right and bottom.
    pub crop: [u8; 4],
    pub hide_cursor: bool,
    pub adaptive: bool,
}

/// A running screen share. Dropping it stops capture and unpublishes.
pub struct ScreenShare {
    capture_micros: Arc<std::sync::atomic::AtomicU64>,
    pub source: ScreenSource,
    pub audio_target: Option<crate::LoopbackTarget>,
    paused: Arc<AtomicBool>,
    quality: watch::Sender<(ScreenShareLimits, ContentHint, Option<VideoCodec>)>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    publisher: Option<tokio::task::JoinHandle<()>>,
    pub interrupted: tokio::sync::watch::Receiver<bool>,
    /// A small local preview of what is shared, like a remote feed.
    pub preview: crate::VideoFeed,
}

/// Frame interval of the local screen share preview: the picture as it is
/// sent, in the full stream resolution, at 30 frames per second.
const PREVIEW_INTERVAL: Duration = Duration::from_millis(33);

impl ScreenShare {
    pub fn capture_ms(&self) -> Option<f64> {
        let us = self.capture_micros.load(Ordering::Relaxed);
        (us > 0).then_some(us as f64 / 1000.)
    }
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
    }
    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    /// Queue the most recent request. Capture and audio stay alive across
    /// the video track replacement and the publisher rechecks E2EE.
    pub fn reconfigure(&self, limits: ScreenShareLimits, hint: ContentHint, codec: Option<VideoCodec>) {
        self.quality.send_if_modified(|current| {
            let next = (limits, hint, codec);
            if *current == next {
                false
            } else {
                *current = next;
                true
            }
        });
    }

    pub async fn start(
        room: Arc<Room>,
        source: &ScreenSource,
        limits: &ScreenShareLimits,
        hint: ContentHint,
        preferred: Option<VideoCodec>,
    ) -> Result<Self, MediaError> {
        Self::start_with(room, source, limits, hint, preferred, CaptureOptions::default()).await
    }
    pub async fn start_with(
        room: Arc<Room>,
        source: &ScreenSource,
        limits: &ScreenShareLimits,
        hint: ContentHint,
        preferred: Option<VideoCodec>,
        options: CaptureOptions,
    ) -> Result<Self, MediaError> {
        let mut caps =
            tokio::task::spawn_blocking(Capabilities::local).await.map_err(|_| MediaError::NoCommonCodec)?.clone();
        if options.adaptive {
            caps.for_simulcast();
        }
        let preferred = preferred.or(options.adaptive.then_some(VideoCodec::H264));
        let codec = caps.for_room(&room, &limits.codec_preference, preferred).ok_or(MediaError::NoCommonCodec)?;
        let (video_source, output) = Output::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let budget = Arc::new(AtomicU32::new(100));
        let (preview_tx, preview_rx) = tokio::sync::watch::channel(None);
        let (failed, interrupted) = tokio::sync::watch::channel(false);
        let render = Arc::new(AtomicU32::new(65535));
        let paused = Arc::new(AtomicBool::new(false));
        let preview = crate::VideoFeed {
            original: (limits.max_width, limits.max_height),
            render: render.clone(),
            participant: room.local_participant().identity().to_string(),
            source: TrackSource::Screenshare,
            track_sid: format!("local-screen-{}", video_source_id()),
            frames: preview_rx,
        };
        // Own the stop flag before the first cancellable await. Closing the
        // picker mid-start must also stop the underlying capture thread.
        let (quality, updates) = watch::channel((limits.clone(), hint, preferred));
        let audio_target = match source.kind {
            SourceKind::Window => crate::window_process(source.id).map(crate::LoopbackTarget::Process),
            SourceKind::Screen => Some(crate::LoopbackTarget::AllExcept(std::process::id())),
        };
        let capture_micros = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut share = Self {
            capture_micros: capture_micros.clone(),
            source: source.clone(),
            audio_target,
            paused: paused.clone(),
            quality,
            stop: stop.clone(),
            thread: None,
            publisher: None,
            preview,
            interrupted,
        };
        share.thread = Some(
            spawn_capture(
                source.clone(),
                stop.clone(),
                Delivery {
                    limits: limits.clone(),
                    hint,
                    video_source: output,
                    preview: preview_tx,
                    started: Instant::now(),
                    last_preview: Instant::now() - PREVIEW_INTERVAL,
                    budget: budget.clone(),
                    capture_micros,
                    paused,
                    render,
                    options,
                    pixels: Default::default(),
                },
            )
            .await?,
        );
        let mut publisher = Publisher {
            adaptive: options.adaptive,
            preferred,
            room,
            video_source,
            limits: limits.clone(),
            hint,
            stop,
            budget,
        };
        let (ready, rx) = tokio::sync::oneshot::channel();
        share.publisher = Some(tokio::spawn(async move {
            if let Err(e) = publisher.run(codec, ready, updates).await {
                tracing::warn!(error=%e,"screen share interrupted");
                publisher.stop.store(true, Ordering::Release);
                let _ = failed.send(true);
            }
        }));
        rx.await.map_err(|_| MediaError::CaptureUnavailable)??;
        Ok(share)
    }

    pub async fn stop(mut self) {
        self.shutdown();
        if let Some(task) = self.publisher.take() {
            let _ = task.await;
        }
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for ScreenShare {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn video_source_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// One owner serializes track changes. The underlying capture, preview and
/// separate audio track survive a codec switch.
struct Publisher {
    adaptive: bool,
    preferred: Option<VideoCodec>,
    room: Arc<Room>,
    video_source: watch::Sender<Option<Target>>,
    limits: ScreenShareLimits,
    hint: ContentHint,
    stop: Arc<AtomicBool>,
    budget: Arc<AtomicU32>,
}

impl Publisher {
    async fn publish(&self, codec: CodecChoice) -> Result<livekit::id::TrackSid, MediaError> {
        crate::call::require_encrypted(&self.room)?;
        let limits = &self.limits;
        let hint = self.hint;
        let resolution = VideoResolution { width: limits.max_width, height: limits.max_height };
        let source = if codec.direct.is_some() {
            NativeVideoSource::new_encoded(resolution)
        } else {
            NativeVideoSource::new(resolution, true)
        };
        let track = LocalVideoTrack::create_video_track("screen", RtcVideoSource::Native(source.clone()));
        let (top, layers) = layers(
            limits.max_width,
            limits.max_height,
            limits.max_fps,
            limits.max_bitrate_bps,
            self.adaptive && codec.simulcast(),
        );
        let options = TrackPublishOptions {
            simulcast_layers: layers,
            source: TrackSource::Screenshare,
            video_codec: codec.livekit_codec(),
            video_encoder: codec.encoder_backend(),
            video_encoding: Some(VideoEncoding { max_bitrate: top, max_framerate: limits.max_fps as f64 }),
            scalability_mode: codec.scalability_mode(),
            simulcast: codec.simulcast() && (!self.adaptive || top < limits.max_bitrate_bps),
            // WebRTC semantics: MaintainResolution drops frames to keep text
            // sharp, MaintainFramerate lowers resolution to keep motion smooth.
            degradation_preference: Some(match hint {
                ContentHint::Detail => DegradationPreference::MaintainResolution,
                ContentHint::Motion => DegradationPreference::MaintainFramerate,
            }),
            ..Default::default()
        };
        let publication = self.room.local_participant().publish_track(LocalTrack::Video(track), options).await?;
        self.video_source.send_replace(Some(Target {
            limits: Arc::new(limits.clone()),
            hint,
            source,
            codec,
            failed: Arc::default(),
        }));
        tracing::info!(
            ?codec,
            ?hint,
            max_width = limits.max_width,
            max_height = limits.max_height,
            max_fps = limits.max_fps,
            max_bps = limits.max_bitrate_bps,
            "screen track published"
        );
        Ok(publication.sid())
    }

    async fn publish_with_fallback(
        &self,
        codec: &mut CodecChoice,
        caps: &mut Capabilities,
    ) -> Result<livekit::id::TrackSid, MediaError> {
        match self.publish(*codec).await {
            Err(error) if codec.direct.is_some() => {
                tracing::warn!(%error,"encoded publication failed, retrying with WebRTC");
                caps.nvenc.clear();
                caps.amf.clear();
                *codec = caps
                    .for_room(&self.room, &self.limits.codec_preference, self.preferred)
                    .ok_or(MediaError::NoCommonCodec)?;
                self.publish(*codec).await
            }
            result => result,
        }
    }

    async fn run(
        &mut self,
        mut codec: CodecChoice,
        ready: tokio::sync::oneshot::Sender<Result<(), MediaError>>,
        mut updates: watch::Receiver<(ScreenShareLimits, ContentHint, Option<VideoCodec>)>,
    ) -> Result<(), MediaError> {
        let mut caps = Capabilities::local().clone();
        if self.adaptive {
            caps.for_simulcast();
        }
        let mut sid = match self.publish_with_fallback(&mut codec, &mut caps).await {
            Ok(id) => id,
            Err(e) => {
                let _ = ready.send(Err(e));
                return Ok(());
            }
        };
        let _ = ready.send(Ok(()));
        let mut candidate = None;
        let mut stable = 0;
        while !self.stop.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            let failed = self.video_source.borrow().as_ref().is_some_and(|t| t.failed.load(Ordering::Acquire));
            if failed {
                caps.nvenc.clear();
                caps.amf.clear();
            }
            let mut changed = false;
            if updates.has_changed().unwrap_or(false) {
                let (limits, hint, preferred) = updates.borrow_and_update().clone();
                changed = self.limits != limits || self.hint != hint;
                self.limits = limits;
                self.hint = hint;
                self.preferred = preferred.or(self.adaptive.then_some(VideoCodec::H264));
                if changed {
                    self.budget.store(100, Ordering::Relaxed);
                }
            }
            let choice = caps.for_room(&self.room, &self.limits.codec_preference, self.preferred);
            if candidate == choice {
                stable += 1;
            } else {
                candidate = choice;
                stable = 1;
            }
            // Wait for late participant attributes and ignore brief join/leave churn.
            if changed || (choice != Some(codec) && (failed || stable >= 2)) {
                self.room.local_participant().unpublish_track(&sid).await?;
                if self.stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                codec = choice.ok_or(MediaError::NoCommonCodec)?;
                sid = self.publish_with_fallback(&mut codec, &mut caps).await?;
            }
            // Native WebRTC encoders already adapt resolution/FPS according
            // to degradation_preference. Reducing the input again based on
            // the same estimate can prevent recovery after a slow start.
            if codec.direct.is_none() {
                self.budget.store(100, Ordering::Relaxed);
            } else if let Ok(Ok(stats)) = tokio::time::timeout(Duration::from_secs(1), self.room.get_stats()).await {
                let available = crate::stats::outgoing_capacity(&stats.publisher_stats);
                let next = adjust_budget(self.budget.load(Ordering::Relaxed), available, self.limits.max_bitrate_bps);
                self.budget.store(next, Ordering::Relaxed);
            }
        }
        self.room.local_participant().unpublish_track(&sid).await?;
        Ok(())
    }
}

/// Pre-encoded GPU frames bypass native scaling. Reduce capture load
/// on constrained uplinks, reserving bandwidth for voice.
/// Quantized steps avoid resizing every second as the estimate fluctuates.
fn adjust_budget(current: u32, available: Option<f64>, limit: u64) -> u32 {
    let Some(bps) = available.filter(|v| v.is_finite() && *v > 0.0) else { return (current + 10).min(100) };
    let ratio = ((bps - 160_000.0).max(0.0) / limit.max(1) as f64).clamp(0.0, 1.0);
    let target = if ratio < 0.24 {
        30
    } else if ratio < 0.50 {
        50
    } else if ratio < 0.76 {
        75
    } else {
        100
    };
    if target < current { target } else { (current + 10).min(target) }
}

/// A fresh source per publication keeps raw keepalives out of encoded
/// streams and prevents frames from the previous codec leaking across switches.
#[derive(Clone)]
struct Target {
    limits: Arc<ScreenShareLimits>,
    hint: ContentHint,
    source: NativeVideoSource,
    #[cfg_attr(not(windows), allow(dead_code))]
    codec: CodecChoice,
    failed: Arc<AtomicBool>,
}
struct Output {
    target: watch::Receiver<Option<Target>>,
    #[cfg(windows)]
    encoder: crate::direct::Stream,
}
impl Output {
    fn channel() -> (watch::Sender<Option<Target>>, Self) {
        let (tx, target) = watch::channel(None);
        (
            tx,
            Self {
                target,
                #[cfg(windows)]
                encoder: Default::default(),
            },
        )
    }
    fn send(&mut self, buffer: I420Buffer, timestamp_us: i64) {
        let current = self.target.borrow_and_update();
        let Some(target) = current.clone() else { return };
        #[cfg(windows)]
        let changed = current.has_changed();
        drop(current);
        #[cfg(windows)]
        if changed {
            self.encoder = Default::default();
        }
        #[cfg(windows)]
        if let Some(backend) = target.codec.direct {
            if !target.failed.load(Ordering::Acquire)
                && let Err(error) = self.encoder.send(
                    &target.source,
                    backend,
                    target.codec.codec,
                    &target.limits,
                    &buffer,
                    timestamp_us,
                )
            {
                tracing::warn!(%error,"direct encoder failed, switching screen share to WebRTC");
                target.failed.store(true, Ordering::Release);
                self.encoder = Default::default();
            }
            return;
        }
        let mut out = VideoFrame::new(VideoRotation::VideoRotation0, buffer);
        out.timestamp_us = timestamp_us;
        target.source.capture_frame(&out);
    }
}

struct Delivery {
    options: CaptureOptions,
    capture_micros: Arc<std::sync::atomic::AtomicU64>,
    paused: Arc<AtomicBool>,
    render: Arc<AtomicU32>,
    pixels: crate::video::Pixels,
    limits: ScreenShareLimits,
    video_source: Output,
    preview: tokio::sync::watch::Sender<Option<Arc<crate::RgbaFrame>>>,
    started: Instant,
    last_preview: Instant,
    budget: Arc<AtomicU32>,
    hint: ContentHint,
}

impl Delivery {
    fn frame(&mut self, mut i420: I420Buffer, w: u32, h: u32) {
        if let Some(target) = self.video_source.target.borrow().as_ref() {
            self.hint = target.hint;
            self.limits.max_width = target.limits.max_width;
            self.limits.max_height = target.limits.max_height;
        }
        let (cropped, w, h) = crop_frame(i420, w, h, self.options.crop);
        i420 = cropped;
        let scale = if self.hint == ContentHint::Motion {
            (self.budget.load(Ordering::Relaxed) as f64 / 100.0).sqrt()
        } else {
            1.0
        };
        let (tw, th) = fit(
            w,
            h,
            ((w.min(self.limits.max_width) as f64 * scale) as u32).max(2),
            ((h.min(self.limits.max_height) as f64 * scale) as u32).max(2),
        );
        let mut buffer = if (tw, th) != (w, h) { i420.scale(tw as i32, th as i32) } else { i420 };

        if self.paused.load(Ordering::Acquire) {
            let (y, u, v) = buffer.data_mut();
            y.fill(16);
            u.fill(128);
            v.fill(128);
        }
        let flags = self.render.load(Ordering::Relaxed);
        let preview_interval = if flags > 65535 { Duration::from_millis(100) } else { PREVIEW_INTERVAL };
        if flags & 65535 != 0 && self.last_preview.elapsed() >= preview_interval && self.preview.receiver_count() > 0 {
            self.last_preview = Instant::now();
            let (pw, ph) = if flags > 65535 { fit(tw, th, 640, 360) } else { (tw, th) };
            let scaled;
            let source = if (pw, ph) == (tw, th) {
                &buffer
            } else {
                scaled = buffer.scale(pw as i32, ph as i32);
                &scaled
            };
            let (y, u, v) = source.data();
            let (sy, su, sv) = source.strides();
            self.pixels.publish(&self.preview, pw, ph, |data| {
                yuv_helper::i420_to_abgr(y, sy, u, su, v, sv, data, pw * 4, pw as i32, ph as i32)
            });
        }

        self.video_source.send(buffer, self.started.elapsed().as_micros() as i64);
    }
}

/// Runs the capturer on its own thread: platform capturers are not `Send`
/// and expect to be driven from the thread that created them. Sources on an
/// HDR display use Sivryn's own capture with tone mapping instead.
async fn spawn_capture(
    source: ScreenSource,
    stop: Arc<AtomicBool>,
    mut delivery: Delivery,
) -> Result<JoinHandle<()>, MediaError> {
    // Awaited, not blocked on: callers run on the UI thread.
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();

    let thread = std::thread::Builder::new()
        .name("sivryn-screen-capture".into())
        .spawn(move || {
            let cadence = delivery.budget.clone();
            let paused = delivery.paused.clone();
            let target = delivery.video_source.target.clone();
            let initial_fps = delivery.limits.max_fps;
            let hint = delivery.hint;
            let interval = move || {
                if paused.load(Ordering::Acquire) {
                    return Duration::from_millis(200);
                }
                let (fps, hint) =
                    target.borrow().as_ref().map(|t| (t.limits.max_fps, t.hint)).unwrap_or((initial_fps, hint));
                let percent = if hint == ContentHint::Detail { cadence.load(Ordering::Relaxed) } else { 100 };
                Duration::from_secs_f64(100.0 / (fps.max(1) as f64 * percent as f64))
            };
            let hide_cursor = delivery.options.hide_cursor;
            let mut pointer = crate::cursor::CursorOverlay::new(&source);

            #[cfg(windows)]
            if let Some(hdr_display) = crate::hdr_capture::hdr_display(&source) {
                match crate::hdr_capture::HdrCapture::start(&source, hdr_display) {
                    Ok(mut hdr) => {
                        tracing::info!(
                            sdr_white = hdr_display.sdr_white,
                            peak = hdr_display.peak,
                            "sharing an HDR display, tone-mapped to SDR"
                        );
                        let _ = ready_tx.send(Ok(()));
                        let mut next = Instant::now();
                        let mut last: Option<(Vec<u8>, u32, u32)> = None;
                        while !stop.load(Ordering::Relaxed) {
                            // Without a new picture, the last one goes out again
                            // when only the pointer moved (Windows sends no frame then).
                            let begin = Instant::now();
                            let fresh = hdr.next_frame();
                            let is_fresh = fresh.is_some();
                            if is_fresh {
                                last = fresh;
                            }
                            let current = last.as_ref().filter(|(_, w, h)| {
                                is_fresh || delivery.paused.load(Ordering::Acquire) || pointer.moved(*w, *h)
                            });
                            if let Some((data, w, h)) = current {
                                let (w, h) = (*w, *h);
                                let (ew, eh) = (w & !1, h & !1);
                                if ew > 0 && eh > 0 {
                                    let mut i420 = I420Buffer::new(ew, eh);
                                    let (sy, su, sv) = i420.strides();
                                    let (y, u, v) = i420.data_mut();
                                    // RGBA, which libyuv calls "ABGR".
                                    yuv_helper::abgr_to_i420(data, w * 4, y, sy, u, su, v, sv, ew as i32, eh as i32);
                                    if !hide_cursor {
                                        pointer.draw(&mut i420);
                                    }
                                    delivery.frame(i420, ew, eh);
                                    delivery
                                        .capture_micros
                                        .store(begin.elapsed().as_micros() as u64, Ordering::Relaxed);
                                }
                            }
                            next += interval();
                            match next.checked_duration_since(Instant::now()) {
                                Some(wait) => std::thread::sleep(wait),
                                None => next = Instant::now(),
                            }
                        }
                        return;
                    }
                    Err(e) => tracing::warn!(error = %e, "HDR capture unavailable, sharing without tone mapping"),
                }
            }

            let Some(mut capturer) = capturer(source.kind) else {
                let _ = ready_tx.send(Err(MediaError::CaptureUnavailable));
                return;
            };
            let Some(target) = capturer.get_source_list().into_iter().find(|s| s.id() == source.id) else {
                let _ = ready_tx.send(Err(MediaError::SourceNotFound(source.id)));
                return;
            };

            let begin = Arc::new(std::sync::Mutex::new(Instant::now()));
            let started = begin.clone();
            capturer.start_capture(Some(target), move |result| match result {
                Ok(frame) => {
                    let (w, h) = (frame.width() & !1, frame.height() & !1);
                    if w <= 0 || h <= 0 {
                        return;
                    }
                    // Desktop frames are BGRA, which libyuv calls "ARGB".
                    let mut i420 = I420Buffer::new(w as u32, h as u32);
                    let (sy, su, sv) = i420.strides();
                    let (y, u, v) = i420.data_mut();
                    yuv_helper::argb_to_i420(frame.data(), frame.stride(), y, sy, u, su, v, sv, w, h);
                    if !hide_cursor {
                        pointer.draw(&mut i420);
                    }
                    delivery.frame(i420, w as u32, h as u32);
                    if let Ok(start) = started.lock() {
                        delivery.capture_micros.store(start.elapsed().as_micros() as u64, Ordering::Relaxed);
                    }
                }
                Err(e) => tracing::trace!(?e, "capture frame failed"),
            });
            let _ = ready_tx.send(Ok(()));

            let mut next = Instant::now();
            while !stop.load(Ordering::Relaxed) {
                if let Ok(mut start) = begin.lock() {
                    *start = Instant::now();
                }
                capturer.capture_frame();
                next += interval();
                match next.checked_duration_since(Instant::now()) {
                    Some(wait) => std::thread::sleep(wait),
                    // Capture is slower than the target rate; don't try to catch up.
                    None => next = Instant::now(),
                }
            }
        })
        .map_err(|_| MediaError::CaptureUnavailable)?;

    ready_rx.await.map_err(|_| MediaError::CaptureUnavailable)??;
    Ok(thread)
}

/// Largest even size within `max_w × max_h` that keeps the aspect ratio.
fn layers(w: u32, h: u32, fps: u32, bps: u64, adaptive: bool) -> (u64, Option<Vec<livekit::options::VideoPreset>>) {
    use livekit::options::VideoPreset;
    if !adaptive || bps < 1_500_000 || h <= 360 || w < 640 {
        return (bps, None);
    }
    let mut extra = vec![];
    let mut top = bps;
    for (height, rate, cap) in [(360, 15, 500_000), (720, 30, 2_500_000)] {
        if h <= height || (height == 720 && (bps < 5_000_000 || w < 960)) {
            continue;
        }
        let layer = cap.min(bps / 5);
        extra.push(VideoPreset::new(
            ((u64::from(w) * u64::from(height) / u64::from(h)) as u32 & !1).max(2),
            height,
            layer,
            fps.min(rate) as f64,
        ));
        top -= layer;
    }
    (top, Some(extra))
}

fn crop_frame(frame: I420Buffer, w: u32, h: u32, margins: [u8; 4]) -> (I420Buffer, u32, u32) {
    if margins == [0; 4] || w < 4 || h < 4 {
        return (frame, w, h);
    }
    let edge = |n: u32, p: u8| (n * u32::from(p.min(45))).div_ceil(200) * 2;
    let x = edge(w, margins[0]).min(w - 2);
    let y = edge(h, margins[1]).min(h - 2);
    let cw = (w - x).saturating_sub(edge(w, margins[2])).max(2);
    let ch = (h - y).saturating_sub(edge(h, margins[3])).max(2);
    let mut out = I420Buffer::new(cw, ch);
    let (a, b, c) = frame.strides();
    let (d, e, f) = out.strides();
    let (yy, u, v) = frame.data();
    let (dy, du, dv) = out.data_mut();
    for (src, dst, stride, pitch, div) in [(yy, dy, a, d, 1), (u, du, b, e, 2), (v, dv, c, f, 2)] {
        for row in 0..ch / div {
            let start = ((row + y / div) * stride + x / div) as usize;
            let at = (row * pitch) as usize;
            let width = (cw / div) as usize;
            dst[at..at + width].copy_from_slice(&src[start..start + width]);
        }
    }
    (out, cw, ch)
}

#[test]
fn crop_respects_plane_strides_and_budget() {
    let mut src = I420Buffer::new(100, 50);
    let sy = src.strides().0;
    let (y, u, v) = src.data_mut();
    y[(sy * 6 + 10) as usize] = 57;
    u.fill(123);
    v.fill(42);
    let (out, w, h) = crop_frame(src, 100, 50, [10; 4]);
    assert_eq!((w, h), (80, 38));
    let (y, u, v) = out.data();
    assert_eq!((y[0], u[0], v[0]), (57, 123, 42));
    let (top, low) = layers(2560, 1440, 60, 12_000_000, true);
    let low = low.unwrap();
    assert_eq!(low.len(), 2);
    assert_eq!(top + low.iter().map(|p| p.encoding.max_bitrate).sum::<u64>(), 12_000_000);
    assert!(layers(640, 360, 15, 500_000, true).1.is_none());
}

fn fit(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w <= max_w && h <= max_h {
        return (w, h);
    }
    let scale = (max_w as f64 / w as f64).min(max_h as f64 / h as f64);
    let even = |v: f64| ((v as u32) & !1).max(2);
    (even(w as f64 * scale), even(h as f64 * scale))
}

#[cfg(test)]
mod live_test;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paused_share_blanks_picture_before_delivery() {
        let (_tx, video_source) = Output::channel();
        let (preview, rx) = watch::channel(None);
        let mut delivery = Delivery {
            options: Default::default(),
            preview,
            video_source,
            limits: ScreenShareLimits {
                max_width: 320,
                max_height: 240,
                max_fps: 20,
                max_bitrate_bps: 500_000,
                codec_preference: vec![VideoCodec::H264],
            },
            hint: ContentHint::Detail,
            started: Instant::now(),
            last_preview: Instant::now(),
            budget: Arc::new(AtomicU32::new(100)),
            paused: Arc::new(AtomicBool::new(true)),
            capture_micros: Default::default(),
            render: Arc::new(AtomicU32::new(65535)),
            pixels: Default::default(),
        };
        for paused in [true, false, true] {
            delivery.paused.store(paused, Ordering::Release);
            delivery.last_preview = Instant::now() - Duration::from_secs(1);
            let mut input = I420Buffer::new(320, 240);
            let (y, u, v) = input.data_mut();
            y.fill(235);
            u.fill(128);
            v.fill(128);
            delivery.frame(input, 320, 240);
            assert!(rx.borrow().as_ref().unwrap().data.as_chunks::<4>().0.iter().all(|p| if paused {
                p[..3] == [0; 3]
            } else {
                p[0] >= 250
            }));
        }
    }

    #[test]
    fn budget_responds_to_congestion_and_recovers_gradually() {
        assert_eq!(adjust_budget(100, Some(1_500_000.0), 12_000_000), 30);
        assert_eq!(adjust_budget(30, Some(12_000_000.0), 12_000_000), 40);
        assert_eq!(adjust_budget(100, None, 12_000_000), 100);
        assert_eq!(adjust_budget(100, Some(15_000_000.0), 12_000_000), 100);
    }

    #[test]
    fn fit_keeps_small_frames() {
        assert_eq!(fit(1920, 1080, 2560, 1440), (1920, 1080));
    }

    #[test]
    fn fit_downscales_4k_to_1440p() {
        assert_eq!(fit(3840, 2160, 2560, 1440), (2560, 1440));
    }

    #[test]
    fn fit_handles_ultrawide() {
        assert_eq!(fit(5120, 1440, 2560, 1440), (2560, 720));
    }
}
