//! A voice channel session: LiveKit room, microphone, camera and remote media.

use std::sync::Arc;

use livekit::DisconnectReason;
use livekit::e2ee::key_provider::{KeyProvider, KeyProviderOptions};
use livekit::e2ee::{E2eeOptions, EncryptionType};
use livekit::options::{AudioEncoding, TrackPublishOptions};
use livekit::prelude::*;
use livekit::webrtc::audio_source::AudioSourceOptions;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use sivryn_protocol::api::VoiceJoinResponse;
use tokio::sync::mpsc;

use crate::MediaError;
use crate::audio::{AudioEngine, Sound, dsp};
use crate::video::{VideoFeed, spawn_feed};

/// Events the UI cares about during a call.
pub enum CallEvent {
    ParticipantJoined {
        identity: String,
        name: String,
    },
    ParticipantLeft {
        identity: String,
    },
    VideoAdded(VideoFeed),
    VideoRemoved {
        track_sid: String,
    },
    /// A participant's microphone was muted or unmuted.
    MuteChanged {
        identity: String,
        muted: bool,
    },
    /// A participant started or stopped sharing their screen.
    ShareChanged {
        identity: String,
        sharing: bool,
    },
    /// A participant turned their sound off or on again.
    DeafenChanged {
        identity: String,
        deafened: bool,
    },
    UnencryptedTrack,
    Reconnecting,
    Reconnected,
    Disconnected {
        retry: bool,
    },
}

// LiveKit already resumes short outages. A new token and room are only
// appropriate after transport errors, never after removal or a rejected join.
fn can_rejoin(reason: DisconnectReason) -> bool {
    matches!(
        reason,
        DisconnectReason::UnknownReason
            | DisconnectReason::ServerShutdown
            | DisconnectReason::StateMismatch
            | DisconnectReason::Migration
            | DisconnectReason::SignalClose
            | DisconnectReason::ConnectionTimeout
            | DisconnectReason::MediaFailure
    )
}

#[test]
fn only_transport_failures_allow_a_fresh_join() {
    use DisconnectReason::*;
    for reason in [ServerShutdown, SignalClose, MediaFailure, ConnectionTimeout, UnknownReason] {
        assert!(can_rejoin(reason));
    }
    for reason in
        [ParticipantRemoved, DuplicateIdentity, ClientInitiated, RoomDeleted, RoomClosed, JoinFailure, UserRejected]
    {
        assert!(!can_rejoin(reason));
    }
}

/// Participant attribute set to "1" while someone's sound is off (the server
/// reads it for the channel list).
pub const DEAFENED_ATTRIBUTE: &str = "deafened";

/// Remote participants' screen share audio gets its own volume key.
pub fn screen_volume_key(identity: &str) -> String {
    format!("{identity}:screen")
}

pub struct VoiceCall {
    pub room: Arc<Room>,
    mic: Option<LocalAudioTrack>,
    engine: AudioEngine,
    /// Opus bitrate for the microphone, set by the guild.
    audio_bitrate: u32,
}

pub(crate) fn require_encrypted(room: &Room) -> Result<(), MediaError> {
    let manager = room.e2ee_manager();
    if manager.enabled() && manager.encryption_type() == EncryptionType::Gcm {
        Ok(())
    } else {
        Err(MediaError::Encryption)
    }
}

pub(crate) fn encrypted_options(key: Vec<u8>) -> Result<RoomOptions, MediaError> {
    if key.len() != 32 {
        return Err(MediaError::Encryption);
    }
    let provider = KeyProvider::with_shared_key(KeyProviderOptions::default(), key);
    if provider.get_shared_key(0).is_none() {
        return Err(MediaError::Encryption);
    }
    let mut options = RoomOptions::default();
    options.encryption = Some(E2eeOptions { encryption_type: EncryptionType::Gcm, key_provider: provider });
    Ok(options)
}

impl VoiceCall {
    /// Every call requires the MLS media key, even when a legacy server
    /// advertises an unencrypted channel.
    pub async fn join(
        join: &VoiceJoinResponse,
        media_key: Vec<u8>,
        engine: AudioEngine,
    ) -> Result<(Self, mpsc::UnboundedReceiver<CallEvent>), MediaError> {
        let mut options = encrypted_options(media_key)?;

        options.auto_subscribe = true;
        // Adaptive stream picks layers from the size of the rendering element,
        // which this client doesn't report, so it would stick to the lowest
        // quality. The SFU's bandwidth estimation still adapts per viewer.
        options.adaptive_stream = false;
        options.dynacast = true;
        let (room, mut room_events) = Room::connect(&join.livekit_url, &join.token, options).await?;
        let room = Arc::new(room);
        require_encrypted(&room)?;
        room.e2ee_manager().key_provider().ok_or(MediaError::Encryption)?;
        tokio::spawn(crate::codec::announce(room.clone()));
        engine.set_in_call(true);
        engine.play(Sound::Join);

        let (tx, rx) = mpsc::unbounded_channel();
        // People already in the room.
        for p in room.remote_participants().values() {
            let _ = tx.send(CallEvent::ParticipantJoined { identity: p.identity().to_string(), name: p.name() });
            if p.attributes().get(DEAFENED_ATTRIBUTE).is_some_and(|v| v == "1") {
                let _ = tx.send(CallEvent::DeafenChanged { identity: p.identity().to_string(), deafened: true });
            }
            for publication in p.track_publications().values() {
                match publication.source() {
                    TrackSource::Microphone => {
                        let _ = tx.send(CallEvent::MuteChanged {
                            identity: p.identity().to_string(),
                            muted: publication.is_muted(),
                        });
                    }
                    TrackSource::Screenshare => {
                        let _ = tx.send(CallEvent::ShareChanged { identity: p.identity().to_string(), sharing: true });
                    }
                    _ => {}
                }
            }
        }

        let events_engine = engine.clone();
        tokio::spawn(async move {
            let engine = events_engine;
            while let Some(event) = room_events.recv().await {
                let out = match event {
                    RoomEvent::ParticipantConnected(p) => {
                        engine.play(Sound::Join);
                        CallEvent::ParticipantJoined { identity: p.identity().to_string(), name: p.name() }
                    }
                    RoomEvent::ParticipantDisconnected(p) => {
                        engine.play(Sound::Leave);
                        CallEvent::ParticipantLeft { identity: p.identity().to_string() }
                    }
                    RoomEvent::TrackSubscribed { publication, .. }
                        if publication.encryption_type() != EncryptionType::Gcm =>
                    {
                        publication.set_subscribed(false);
                        CallEvent::UnencryptedTrack
                    }
                    RoomEvent::TrackSubscribed { track: RemoteTrack::Video(video), publication, participant } => {
                        CallEvent::VideoAdded(spawn_feed(
                            participant.identity().to_string(),
                            publication.source(),
                            video,
                        ))
                    }
                    RoomEvent::TrackSubscribed { track: RemoteTrack::Audio(audio), publication, participant } => {
                        let identity = participant.identity().to_string();
                        let (key, speaker) = match publication.source() {
                            TrackSource::ScreenshareAudio => (screen_volume_key(&identity), None),
                            _ => (identity.clone(), Some(identity)),
                        };
                        let stream = NativeAudioStream::new(audio.rtc_track(), dsp::RATE as i32, 2);
                        engine.add_remote(audio.sid().to_string(), key, speaker, stream);
                        continue;
                    }
                    RoomEvent::TrackUnsubscribed { track: RemoteTrack::Video(video), .. } => {
                        CallEvent::VideoRemoved { track_sid: video.sid().to_string() }
                    }
                    RoomEvent::TrackUnsubscribed { track: RemoteTrack::Audio(audio), .. } => {
                        engine.remove_remote(&audio.sid().to_string());
                        continue;
                    }
                    RoomEvent::TrackPublished { publication, participant } => match publication.source() {
                        TrackSource::Screenshare => {
                            CallEvent::ShareChanged { identity: participant.identity().to_string(), sharing: true }
                        }
                        TrackSource::Microphone => CallEvent::MuteChanged {
                            identity: participant.identity().to_string(),
                            muted: publication.is_muted(),
                        },
                        _ => continue,
                    },
                    RoomEvent::TrackUnpublished { publication, participant } => match publication.source() {
                        TrackSource::Screenshare => {
                            CallEvent::ShareChanged { identity: participant.identity().to_string(), sharing: false }
                        }
                        TrackSource::Microphone => {
                            CallEvent::MuteChanged { identity: participant.identity().to_string(), muted: true }
                        }
                        _ => continue,
                    },
                    RoomEvent::TrackMuted { participant, publication }
                        if publication.source() == TrackSource::Microphone =>
                    {
                        CallEvent::MuteChanged { identity: participant.identity().to_string(), muted: true }
                    }
                    RoomEvent::TrackUnmuted { participant, publication }
                        if publication.source() == TrackSource::Microphone =>
                    {
                        CallEvent::MuteChanged { identity: participant.identity().to_string(), muted: false }
                    }
                    RoomEvent::ParticipantAttributesChanged { participant, changed_attributes } => {
                        let Some(value) = changed_attributes.get(DEAFENED_ATTRIBUTE) else { continue };
                        CallEvent::DeafenChanged {
                            identity: participant.identity().to_string(),
                            deafened: value == "1",
                        }
                    }
                    RoomEvent::Reconnecting => CallEvent::Reconnecting,
                    RoomEvent::Reconnected => CallEvent::Reconnected,
                    RoomEvent::Disconnected { reason } => {
                        tracing::info!(?reason, "voice room disconnected");
                        CallEvent::Disconnected { retry: can_rejoin(reason) }
                    }
                    _ => continue,
                };
                if tx.send(out).is_err() {
                    break;
                }
            }
        });

        Ok((Self { room, mic: None, engine, audio_bitrate: join.audio_bitrate }, rx))
    }

    /// Publishes the microphone through Sivryn's audio engine (noise filter,
    /// echo cancellation, voice activity or push-to-talk).
    pub async fn enable_microphone(&mut self) -> Result<(), MediaError> {
        require_encrypted(&self.room)?;
        if self.mic.is_some() {
            return Ok(());
        }
        // The engine already processes the audio; WebRTC must not do it twice.
        // No queue: frames go straight to the encoder for the lowest latency.
        let source = NativeAudioSource::new(AudioSourceOptions::default(), dsp::RATE, 1, 0);
        let track = LocalAudioTrack::create_audio_track("microphone", RtcAudioSource::Native(source.clone()));
        let options = TrackPublishOptions {
            source: TrackSource::Microphone,
            // The guild's bitrate (128 kbit/s by default): well above the
            // 32 kbit/s typical for voice chat, still tiny next to screen sharing.
            audio_encoding: Some(AudioEncoding { max_bitrate: u64::from(self.audio_bitrate) }),
            dtx: true,
            red: true,
            ..Default::default()
        };
        self.room.local_participant().publish_track(LocalTrack::Audio(track.clone()), options).await?;
        self.engine.attach_microphone(Some(source));
        self.mic = Some(track);
        Ok(())
    }

    /// Mutes the microphone; others see the muted state.
    pub fn set_muted(&self, muted: bool) {
        self.engine.set_muted(muted);
        if let Some(mic) = &self.mic {
            if muted { mic.mute() } else { mic.unmute() }
        }
    }

    /// Tells the others whether this user's sound is off (in the background;
    /// must be called inside the Tokio runtime).
    pub fn set_deafened(&self, deafened: bool) {
        let room = self.room.clone();
        tokio::spawn(async move {
            let mut attributes = room.local_participant().attributes();
            attributes.insert(DEAFENED_ATTRIBUTE.into(), if deafened { "1" } else { "0" }.into());
            if let Err(e) = room.local_participant().set_attributes(attributes).await {
                tracing::debug!(error = %e, "could not announce deafen state");
            }
        });
    }

    pub fn identity(&self) -> String {
        self.room.local_participant().identity().to_string()
    }

    /// New LiveKit tracks and late joiners start with slot zero. Replace that
    /// active slot for all tracks when MLS exports a fresh group secret.
    pub fn update_media_key(room: &Room, key: Vec<u8>) -> Result<(), MediaError> {
        require_encrypted(room)?;
        let provider = room.e2ee_manager().key_provider().ok_or(MediaError::Encryption)?;
        if key.len() != 32 || !provider.set_shared_key(key, 0) {
            return Err(MediaError::Encryption);
        }
        Ok(())
    }

    /// Changes the microphone bitrate; a published microphone is published
    /// again so the new bitrate applies right away.
    pub async fn set_audio_bitrate(&mut self, bitrate: u32) -> Result<(), MediaError> {
        if bitrate == self.audio_bitrate {
            return Ok(());
        }
        self.audio_bitrate = bitrate;
        let Some(track) = self.mic.take() else { return Ok(()) };
        let muted = track.is_muted();
        self.engine.attach_microphone(None);
        self.room.local_participant().unpublish_track(&track.sid()).await?;
        self.enable_microphone().await?;
        self.set_muted(muted);
        Ok(())
    }

    pub async fn leave(self) {
        self.engine.attach_microphone(None);
        self.engine.clear_remotes();
        self.engine.play(Sound::Leave);
        self.engine.set_in_call(false);
        match tokio::time::timeout(std::time::Duration::from_secs(5), self.room.close()).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!(error = %e, "error while leaving call"),
            Err(_) => tracing::warn!("timed out closing voice room"),
        }
    }
}

#[test]
fn media_encryption_requires_an_mls_export() {
    for size in [0, 16, 31, 33] {
        assert!(matches!(encrypted_options(vec![42; size]), Err(MediaError::Encryption)));
    }
}
