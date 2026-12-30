//! Remote video for the UI: decoded frames converted to RGBA.

use livekit::e2ee::EncryptionType;
use livekit::track::TrackDimension;

use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};
use std::time::{Duration, Instant};

use futures::StreamExt;
use livekit::prelude::{RemoteVideoTrack, TrackSource};
use livekit::webrtc::video_frame::VideoFormatType;
use livekit::webrtc::video_stream::native::NativeVideoStream;
use tokio::sync::watch;

/// One decoded frame. Even-sized remote screens keep I420 until the final GPU draw.
#[derive(Clone)]
pub struct RgbaFrame {
    pub packed_i420: bool,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl RgbaFrame {
    /// CPU consumers such as PiP and explicit clipboard captures need RGB.
    pub fn rgba(&self) -> std::borrow::Cow<'_, [u8]> {
        if !self.packed_i420 {
            return std::borrow::Cow::Borrowed(&self.data);
        }
        let (w, h) = (self.width, self.height);
        let mut out = vec![0; w as usize * h as usize * 4];
        let (y, uv) = self.data.split_at(w as usize * h as usize);
        let (u, v) = uv.split_at(uv.len() / 2);
        livekit::webrtc::native::yuv_helper::i420_to_abgr(
            y,
            w,
            u,
            w / 2,
            v,
            w / 2,
            &mut out,
            w * 4,
            w as i32,
            h as i32,
        );
        std::borrow::Cow::Owned(out)
    }
}

/// Keep the returned watch value for reuse only when no renderer still
/// reads it. Never overwrite pixels visible to another thread.
#[derive(Default)]
pub(crate) struct Pixels(Option<Arc<RgbaFrame>>);
impl Pixels {
    pub fn publish(
        &mut self,
        tx: &watch::Sender<Option<Arc<RgbaFrame>>>,
        width: u32,
        height: u32,
        fill: impl FnOnce(&mut [u8]),
    ) {
        self.write(tx, width, height, false, fill);
    }
    fn write(
        &mut self,
        tx: &watch::Sender<Option<Arc<RgbaFrame>>>,
        width: u32,
        height: u32,
        packed: bool,
        fill: impl FnOnce(&mut [u8]),
    ) {
        let mut frame = self
            .0
            .take()
            .filter(|v| Arc::strong_count(v) == 1 && Arc::weak_count(v) == 0)
            .unwrap_or_else(|| Arc::new(RgbaFrame { packed_i420: false, width, height, data: Vec::new() }));
        let dst = Arc::make_mut(&mut frame);
        dst.width = width;
        dst.height = height;
        dst.packed_i420 = packed;
        let area = width as usize * height as usize;
        dst.data.resize(if packed { area * 3 / 2 } else { area * 4 }, 0);
        fill(&mut dst.data);
        self.0 = tx.send_replace(Some(frame));
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Receive {
    #[default]
    Auto,
    Original,
    P1080,
    P720,
    Audio,
    Paused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Viewport {
    Hidden,
    Tile,
    Large,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Demand {
    pub mode: Receive,
    pub view: Viewport,
}
impl Demand {
    pub fn video(self) -> bool {
        self.view != Viewport::Hidden && !matches!(self.mode, Receive::Audio | Receive::Paused)
    }
    fn height(self) -> u32 {
        if !self.video() {
            return 0;
        }
        match (self.mode, self.view) {
            (Receive::P720, _) => 720,
            (Receive::P1080, _) => 1080,
            (Receive::Auto, Viewport::Tile) => 360,
            _ => u32::MAX,
        }
    }
}

/// Apply only to already accepted encrypted tracks. Voice is independent of
/// stream audio. Dimensions request an SFU layer where one exists.
pub fn apply_demand(room: &livekit::Room, feed: &VideoFeed, demand: Demand) {
    feed.set_demand(demand);
    for participant in room.remote_participants().into_values().filter(|p| p.identity().to_string() == feed.participant)
    {
        for publication in participant.track_publications().into_values() {
            if publication.encryption_type() != EncryptionType::Gcm || !publication.is_subscribed() {
                continue;
            }
            if publication.sid().to_string() == feed.track_sid {
                publication.set_enabled(demand.video());
                if !demand.video() || !publication.simulcasted() {
                    continue;
                }
                let (w, h) = feed.original;
                let (w, h) = if w == 0 || h == 0 { (3840, 2160) } else { (w, h) };
                let height = demand.height().min(h);
                let dim = TrackDimension((w as f64 * height as f64 / h as f64).round() as u32, height);
                if publication.dimension() != dim {
                    publication.update_video_dimensions(dim);
                }
            } else if feed.source == TrackSource::Screenshare && publication.source() == TrackSource::ScreenshareAudio {
                publication.set_enabled(demand.mode != Receive::Paused);
            }
        }
    }
}

/// A remote camera or screen share. The UI reads the latest frame from
/// `frames`; older frames are dropped, so a slow renderer never builds up lag.
#[derive(Clone)]
pub struct VideoFeed {
    pub participant: String,
    pub source: TrackSource,
    pub track_sid: String,
    pub(crate) original: (u32, u32),
    pub(crate) render: Arc<AtomicU32>,
    pub frames: watch::Receiver<Option<Arc<RgbaFrame>>>,
}

impl PartialEq for VideoFeed {
    fn eq(&self, other: &Self) -> bool {
        self.track_sid == other.track_sid
    }
}

impl VideoFeed {
    pub fn set_demand(&self, demand: Demand) {
        let flags = if demand.view == Viewport::Tile { 1 << 16 } else { 0 };
        self.render.store(demand.height().min(65535) | flags, Ordering::Relaxed);
    }
}

pub(crate) fn spawn_feed(
    participant: String,
    source: TrackSource,
    track: RemoteVideoTrack,
    TrackDimension(w, h): TrackDimension,
) -> VideoFeed {
    let (tx, frames) = watch::channel(None);
    let track_sid = track.sid().to_string();
    let mut stream = NativeVideoStream::new(track.rtc_track());
    let track_sid_log = track_sid.clone();

    let render = Arc::new(AtomicU32::new(65535));
    let demand = render.clone();
    tokio::spawn(async move {
        let mut pixels = Pixels::default();
        let mut last = Instant::now() - Duration::from_secs(1);
        let mut logged_first = false;
        loop {
            let frame = tokio::select! {
                _=tx.closed()=>break,
                next=stream.next()=>match next{Some(f)=>f,None=>break},
            };
            let flags = demand.load(Ordering::Relaxed);
            let max_h = flags & 65535;
            if max_h == 0 || (flags > 65535 && last.elapsed() < Duration::from_millis(60)) {
                continue;
            }
            last = Instant::now();
            let (width, height) = (frame.buffer.width(), frame.buffer.height());
            if !logged_first {
                tracing::info!(%track_sid_log, width, height, "first remote video frame decoded");
                logged_first = true;
            }
            if source == TrackSource::Screenshare
                && width.is_multiple_of(2)
                && height.is_multiple_of(2)
                && height <= max_h
                && width >= 2
                && (2..=4096).contains(&height)
            {
                let src = frame.buffer.to_i420();
                let (y, u, v) = src.data();
                let (sy, su, sv) = src.strides();
                pixels.write(&tx, width, height, true, |out| {
                    let mut offset = 0;
                    for (data, stride, w, h) in
                        [(y, sy, width, height), (u, su, width / 2, height / 2), (v, sv, width / 2, height / 2)]
                    {
                        for row in 0..h {
                            let i = (row * stride) as usize;
                            let end = offset + w as usize;
                            out[offset..end].copy_from_slice(&data[i..i + w as usize]);
                            offset = end;
                        }
                    }
                });
            } else if height > max_h {
                let target = ((width as u64 * max_h as u64 / height as u64) as u32 & !1).max(2);
                let scaled = frame.buffer.to_i420().scale(target as i32, max_h as i32);
                pixels.publish(&tx, target, max_h, |data| {
                    let (y, u, v) = scaled.data();
                    let (sy, su, sv) = scaled.strides();
                    livekit::webrtc::native::yuv_helper::i420_to_abgr(
                        y,
                        sy,
                        u,
                        su,
                        v,
                        sv,
                        data,
                        target * 4,
                        target as i32,
                        max_h as i32,
                    )
                });
            } else {
                pixels.publish(&tx, width, height, |data| {
                    frame.buffer.to_argb(VideoFormatType::ABGR, data, width * 4, width as i32, height as i32)
                });
            }
        }
    });
    VideoFeed { participant, source, track_sid, frames, original: (w, h), render }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ten_thousand_frames_reuse_memory_without_touching_a_held_frame() {
        let (tx, rx) = watch::channel(None);
        let mut pool = Pixels::default();
        pool.publish(&tx, 128, 72, |p| p.fill(42));
        let held = rx.borrow().clone().unwrap();
        let mut pointers = std::collections::HashSet::new();
        for n in 0..10000 {
            pool.publish(&tx, 128, 72, |p| {
                p.fill(n as u8);
                pointers.insert(p.as_ptr());
            });
        }
        assert!(pointers.len() <= 2);
        assert!(held.data.iter().all(|v| *v == 42));
        assert_eq!(rx.borrow().as_ref().unwrap().data[0], 9999u32 as u8);
    }
    #[test]
    fn demand_prioritises_visible_streams() {
        use Viewport::*;
        let mut d = Demand { mode: Receive::Auto, view: Large };
        assert_eq!(d.height(), u32::MAX);
        d.view = Tile;
        assert_eq!(d.height(), 360);
        d.mode = Receive::P1080;
        assert_eq!(d.height(), 1080);
        d.view = Hidden;
        assert!(!d.video());
        for mode in [Receive::Paused, Receive::Audio] {
            assert!(!Demand { mode, view: Large }.video());
        }
    }
}
