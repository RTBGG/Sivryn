//! On-demand WebRTC measurements. Never export ICE addresses, tokens or SDP.
pub use livekit::prelude::ConnectionQuality;
use livekit::prelude::{Room, TrackSource};
pub use livekit::webrtc::stats::QualityLimitationReason;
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
    pub processing_ms: Option<f64>,
    pub dropped: Option<u32>,
    pub decoder: String,
    pub efficient_decoder: bool,
    /// Measured across all transmitted layers, or the layer received.
    pub bps: Option<f64>,
    /// Encoder target for the displayed outgoing layer, when reported.
    pub target_bps: Option<f64>,
    pub limitation: Option<QualityLimitationReason>,
}

#[derive(Clone, Debug)]
pub struct CallStats {
    pub quality: ConnectionQuality,
    pub ping_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub loss_percent: Option<f64>,
    pub audio_bps: Option<f64>,
    pub available_outgoing_bps: Option<f64>,
    pub encrypted: bool,
    pub ice: Option<String>,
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

fn ice_path(stats: &[RtcStats]) -> Option<String> {
    use livekit::webrtc::stats::IceCandidateType;
    let pair = &pair(stats)?.candidate_pair;
    let mut relay = false;
    let mut transport = None;
    for s in stats {
        let candidate = match s {
            RtcStats::LocalCandidate(c) if c.rtc.id == pair.local_candidate_id => &c.local_candidate,
            RtcStats::RemoteCandidate(c) if c.rtc.id == pair.remote_candidate_id => &c.remote_candidate,
            _ => continue,
        };
        relay |= candidate.candidate_type == Some(IceCandidateType::Relay);
        if let Some(protocol) = candidate.relay_protocol {
            transport = Some(format!("{protocol:?}").to_ascii_uppercase());
        } else if transport.is_none() {
            transport = match candidate.protocol.to_ascii_lowercase().as_str() {
                "udp" => Some("UDP".to_string()),
                "tcp" => Some("TCP".to_string()),
                _ => None,
            };
        }
    }
    transport.map(|p| if relay { format!("TURN · {p}") } else { p })
}

/// Only transport telemetry leaves this function. The caller supplies an
/// ephemeral key for the isolated room. There are no published tracks.
pub async fn probe(url: &str, token: &str, key: Vec<u8>) -> Option<String> {
    use tokio::time::{Duration, timeout};
    let mut options = crate::call::encrypted_options(key).ok()?;
    options.auto_subscribe = false;
    let (room, _events) = timeout(Duration::from_secs(8), Room::connect(url, token, options)).await.ok()?.ok()?;
    let result = timeout(Duration::from_secs(5), async {
        crate::call::require_encrypted(&room).ok()?;
        for _ in 0..15 {
            let report = room.get_stats().await.ok()?;
            for rows in [&report.subscriber_stats, &report.publisher_stats] {
                if let Some(path) = ice_path(rows) {
                    return Some(path);
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        None
    })
    .await
    .ok()
    .flatten();
    let _ = timeout(Duration::from_secs(2), room.close()).await;
    result
}

pub(crate) fn outgoing_capacity(stats: &[RtcStats]) -> Option<f64> {
    pair(stats).map(|p| p.candidate_pair.available_outgoing_bitrate).filter(|n| n.is_finite() && *n > 0.0)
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
        let mut active = false;
        for row in rows {
            match row {
                RtcStats::OutboundRtp(v) if result.sender.is_none() && v.stream.kind == "video" => {
                    seen = true;
                    bytes += v.sent.bytes_sent;
                    let stream = &v.outbound;
                    if result.width == 0 || (stream.active && (!active || stream.frame_width >= result.width)) {
                        active = stream.active;
                        result.target_bps =
                            (stream.active && stream.target_bitrate.is_finite() && stream.target_bitrate > 0.)
                                .then_some(stream.target_bitrate);
                        result.limitation = stream.active.then_some(stream.quality_limitation_reason);
                        result.width = stream.frame_width;
                        result.height = stream.frame_height;
                        result.fps = stream.frames_per_second;
                        result.processing_ms = (stream.frames_encoded > 0)
                            .then(|| 1000. * stream.total_encode_time / stream.frames_encoded as f64);
                        result.encoder = stream.encoder_implementation.clone();
                        codec_id = &v.stream.codec_id;
                    }
                }
                RtcStats::InboundRtp(v) if result.sender.is_some() && v.stream.kind == "video" => {
                    seen = true;
                    bytes += v.inbound.bytes_received;
                    result.width = v.inbound.frame_width;
                    result.height = v.inbound.frame_height;
                    result.fps = v.inbound.frames_per_second;
                    result.processing_ms = (v.inbound.frames_decoded > 0)
                        .then(|| 1000. * v.inbound.total_decode_time / v.inbound.frames_decoded as f64);
                    result.dropped = Some(v.inbound.frames_dropped);
                    result.decoder = v.inbound.decoder_implementation.clone();
                    result.efficient_decoder = v.inbound.power_efficient_decoder;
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
                if result.encoder == "LiveKit pre-encoded passthrough" {
                    let caps = crate::codec::Capabilities::local();
                    // WebRTC passthrough time excludes the hardware encoder.
                    result.processing_ms = None;
                    result.encoder =
                        if caps.amf.iter().any(|codec| format!("{codec:?}").eq_ignore_ascii_case(&result.codec)) {
                            "AMD AMF"
                        } else {
                            "NVIDIA NVENC"
                        }
                        .into();
                }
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
            ice: ice_path(tx).or_else(|| ice_path(rx)),
            quality: local.connection_quality(),
            ping_ms,
            jitter_ms,
            loss_percent,
            audio_bps,
            available_outgoing_bps: outgoing_capacity(tx),
            encrypted: crate::call::require_encrypted(room).is_ok(),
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
    fn report_active_layer_even_after_a_larger_layer_was_paused() {
        let layer = |width, active, rate| {
            let mut s = OutboundRtpStats::default();
            s.stream.kind = "video".into();
            s.outbound.frame_width = width;
            s.outbound.active = active;
            s.outbound.target_bitrate = rate;
            s.outbound.quality_limitation_reason = QualityLimitationReason::Bandwidth;
            RtcStats::OutboundRtp(s)
        };
        let report = Sampler::default().screen(
            "sid".into(),
            None,
            &[layer(2560, false, 12e6), layer(1280, true, 3e6)],
            Instant::now(),
        );
        assert_eq!(report.width, 1280);
        assert_eq!(report.target_bps, Some(3e6));
        assert_eq!(report.limitation, Some(QualityLimitationReason::Bandwidth));
    }

    #[test]
    fn selected_transport_and_actual_received_layer() {
        let mut p = CandidatePairStats::default();
        p.rtc.id = "old".into();
        p.candidate_pair.nominated = true;
        let mut selected = p.clone();
        selected.rtc.id = "new".into();
        selected.candidate_pair.local_candidate_id = "chosen".into();
        let mut candidate = livekit::webrtc::stats::LocalCandidateStats::default();
        candidate.rtc.id = "chosen".into();
        candidate.local_candidate.protocol = "udp".into();
        candidate.local_candidate.candidate_type = Some(livekit::webrtc::stats::IceCandidateType::Relay);
        assert_eq!(
            ice_path(&[RtcStats::CandidatePair(selected.clone()), RtcStats::LocalCandidate(candidate)]).as_deref(),
            Some("TURN · UDP")
        );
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
