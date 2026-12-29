//! On-demand WebRTC measurements. Never export ICE addresses, tokens or SDP.
pub use livekit::prelude::ConnectionQuality;
use livekit::prelude::{Room, TrackSource};
use livekit::webrtc::stats::{CandidatePairStats, RtcStats};
use std::collections::HashMap;
use std::time::Instant;

#[derive(Clone, Debug, Default)]
pub struct ScreenStats {
    pub sender: Option<String>,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub codec: String,
    pub encoder: String,
    pub bps: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct CallStats {
    pub quality: ConnectionQuality,
    pub ping_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub loss_percent: Option<f64>,
    pub audio_bps: Option<f64>,
    pub encrypted: bool,
    pub screens: Vec<ScreenStats>,
}

fn pair(stats: &[RtcStats]) -> Option<&CandidatePairStats> {
    let selected = stats.iter().find_map(|s| match s {
        RtcStats::Transport(t) if !t.transport.selected_candidate_pair_id.is_empty() => {
            Some(&t.transport.selected_candidate_pair_id)
        }
        _ => None,
    });
    stats.iter().find_map(|s| match s {
        RtcStats::CandidatePair(p) if selected.map_or(p.candidate_pair.nominated, |id| id == &p.rtc.id) => Some(p),
        _ => None,
    })
}

pub(crate) fn outgoing_capacity(stats: &[RtcStats]) -> Option<f64> {
    pair(stats).map(|p| p.candidate_pair.available_outgoing_bitrate).filter(|n| *n > 0.0)
}

#[derive(Default)]
pub struct Sampler {
    previous: HashMap<String, (Instant, u64)>,
    packets: HashMap<u32, (u64, i64)>,
}

impl Sampler {
    fn rate(&mut self, key: String, bytes: u64, now: Instant) -> Option<f64> {
        let (last, old) = self.previous.insert(key, (now, bytes))?;
        let seconds = now.saturating_duration_since(last).as_secs_f64();
        if seconds <= 0.0 {
            return None;
        }
        Some(bytes.checked_sub(old)? as f64 * 8.0 / seconds)
    }

    fn network(&mut self, stats: &[RtcStats]) -> (Option<f64>, Option<f64>) {
        let mut received = 0u64;
        let mut lost = 0u64;
        let mut jitter: Option<f64> = None;
        let mut current = HashMap::new();
        for row in stats {
            let RtcStats::InboundRtp(r) = row else { continue };
            let count = r.received.packets_received;
            let missing = r.received.packets_lost;
            current.insert(r.stream.ssrc, (count, missing));
            if let Some(&(last, old)) = self.packets.get(&r.stream.ssrc)
                && count >= last
            {
                received += count - last;
                lost += missing.saturating_sub(old).max(0) as u64;
                if count > last && r.stream.kind == "audio" {
                    jitter = Some(jitter.unwrap_or_default().max(r.received.jitter * 1000.0));
                }
            }
        }
        self.packets = current;
        let total = received + lost;
        (jitter, (total > 0).then(|| 100.0 * lost as f64 / total as f64))
    }

    fn screen(&mut self, sid: String, sender: Option<String>, rows: &[RtcStats], now: Instant) -> ScreenStats {
        let mut result = ScreenStats { sender, ..Default::default() };
        let mut bytes = 0;
        let mut codec_id = "";
        let mut seen = false;
        for row in rows {
            match row {
                RtcStats::OutboundRtp(v) if result.sender.is_none() && v.stream.kind == "video" => {
                    seen = true;
                    bytes += v.sent.bytes_sent;
                    let stream = &v.outbound;
                    if result.width == 0 || (stream.active && stream.frame_width >= result.width) {
                        result.width = stream.frame_width;
                        result.height = stream.frame_height;
                        result.fps = stream.frames_per_second;
                        // Sivryn only feeds pre-encoded frames from NVENC.
                        result.encoder = match stream.encoder_implementation.as_str() {
                            "LiveKit pre-encoded passthrough" => "NVIDIA NVENC".into(),
                            other => other.to_owned(),
                        };
                        codec_id = &v.stream.codec_id;
                    }
                }
                RtcStats::InboundRtp(v) if result.sender.is_some() && v.stream.kind == "video" => {
                    seen = true;
                    bytes += v.inbound.bytes_received;
                    result.width = v.inbound.frame_width;
                    result.height = v.inbound.frame_height;
                    result.fps = v.inbound.frames_per_second;
                    codec_id = &v.stream.codec_id;
                }
                _ => {}
            }
        }
        if seen {
            result.bps = self.rate(sid, bytes, now);
            if let Some(c) = rows.iter().find_map(|s| match s {
                RtcStats::Codec(c) if c.rtc.id == codec_id => Some(c),
                _ => None,
            }) {
                result.codec = c.codec.mime_type.rsplit('/').next().unwrap_or_default().to_uppercase();
            }
        }
        result
    }

    pub async fn sample(&mut self, room: &Room) -> Option<CallStats> {
        let report = room.get_stats().await.ok()?;
        let now = Instant::now();
        let tx = &report.publisher_stats;
        let rx = &report.subscriber_stats;
        // A single peer connection can contain both directions.
        let (jitter_ms, loss_percent) =
            self.network(if rx.iter().any(|r| matches!(r, RtcStats::InboundRtp(_))) { rx } else { tx });
        let ping_ms = [tx, rx]
            .into_iter()
            .filter_map(|s| pair(s))
            .map(|p| &p.candidate_pair)
            .find(|p| p.responses_received > 0 || p.current_round_trip_time > 0.0)
            .map(|p| p.current_round_trip_time * 1000.0);
        let mut screens = Vec::new();
        let mut audio_bps = None;
        let local = room.local_participant();
        for publication in local.track_publications().values() {
            if !matches!(publication.source(), TrackSource::Screenshare | TrackSource::Microphone) {
                continue;
            }
            let Some(track) = publication.track() else { continue };
            let Ok(stats) = track.get_stats().await else { continue };
            let sid = publication.sid().to_string();
            if publication.source() == TrackSource::Screenshare {
                screens.push(self.screen(sid, None, &stats, now));
            } else {
                let mut bytes = stats
                    .iter()
                    .filter_map(|r| match r {
                        RtcStats::OutboundRtp(a) if a.stream.kind == "audio" => Some(a.sent.bytes_sent),
                        _ => None,
                    })
                    .peekable();
                if bytes.peek().is_some() {
                    audio_bps = self.rate(sid, bytes.sum(), now);
                }
            }
        }
        for p in room.remote_participants().values() {
            for publication in p.track_publications().values().filter(|t| t.source() == TrackSource::Screenshare) {
                let Some(track) = publication.track() else { continue };
                let Ok(stats) = track.get_stats().await else { continue };
                screens.push(self.screen(publication.sid().to_string(), Some(p.identity().to_string()), &stats, now));
            }
        }
        self.previous.retain(|_, (time, _)| *time == now);
        screens.sort_by(|a, b| a.sender.cmp(&b.sender));
        Some(CallStats {
            quality: local.connection_quality(),
            ping_ms,
            jitter_ms,
            loss_percent,
            audio_bps,
            encrypted: room.e2ee_manager().encryption_type() != livekit::e2ee::EncryptionType::None,
            screens,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use livekit::webrtc::stats::*;
    use std::time::Duration;

    #[test]
    fn interval_loss_jitter_and_counter_resets() {
        let mut sampler = Sampler::default();
        let audio = |n, l| {
            let mut s = InboundRtpStats::default();
            s.stream.kind = "audio".into();
            s.received.packets_received = n;
            s.received.packets_lost = l;
            s.received.jitter = 0.003;
            RtcStats::InboundRtp(s)
        };
        assert_eq!(sampler.network(&[audio(40, 2)]), (None, None));
        assert_eq!(sampler.network(&[audio(139, 3)]), (Some(3.0), Some(1.0)));
        assert_eq!(sampler.network(&[audio(139, 3)]), (None, None));
        assert_eq!(sampler.network(&[audio(1, 0)]), (None, None));
        assert_eq!(sampler.network(&[audio(10, -1)]), (Some(3.0), Some(0.0)));
        let t = Instant::now();
        assert_eq!(sampler.rate("a".into(), 200, t), None);
        assert_eq!(sampler.rate("a".into(), 32200, t + Duration::from_secs(2)), Some(128000.0));
        assert_eq!(sampler.rate("a".into(), 0, t + Duration::from_secs(3)), None);
    }

    #[test]
    fn selected_transport_and_actual_received_layer() {
        let mut p = CandidatePairStats::default();
        p.rtc.id = "old".into();
        p.candidate_pair.nominated = true;
        let mut selected = p.clone();
        selected.rtc.id = "new".into();
        selected.candidate_pair.available_outgoing_bitrate = 3000000.0;
        let mut t = TransportStats::default();
        t.transport.selected_candidate_pair_id = "new".into();
        let ice = [RtcStats::CandidatePair(p), RtcStats::CandidatePair(selected), RtcStats::Transport(t)];
        assert_eq!(outgoing_capacity(&ice), Some(3000000.0));
        let mut v = InboundRtpStats::default();
        v.stream.kind = "video".into();
        v.stream.codec_id = "v".into();
        v.inbound.frame_width = 1280;
        v.inbound.frame_height = 720;
        v.inbound.frames_per_second = 29.0;
        let mut c = CodecStats::default();
        c.rtc.id = "v".into();
        c.codec.mime_type = "video/VP8".into();
        let screen = Sampler::default().screen(
            "sid".into(),
            Some("participant".into()),
            &[RtcStats::InboundRtp(v), RtcStats::Codec(c)],
            Instant::now(),
        );
        assert_eq!((screen.width, screen.height, screen.fps, screen.codec), (1280, 720, 29.0, "VP8".into()));
    }
}
