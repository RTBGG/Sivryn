//! Calls: voice channels and DM calls, the participant grid, controls,
//! incoming calls, the AFK move and the screen picker.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use dioxus_native::prelude::dioxus_core::spawn_forever;
use dioxus_native::prelude::*;
use dioxus_native::use_wgpu;
use sivryn_client_core::protocol::ChannelId;
use sivryn_client_core::protocol::media::ContentHint;
use sivryn_media::{
    CallEvent, CameraShare, LoopbackTarget, ScreenAudio, ScreenShare, ScreenSource, Sound, SourceKind, SourcePreviews,
    TrackSource, VideoFeed, VoiceCall, list_sources, screen_volume_key, window_process,
};

use super::icons::{Icon, Svg};
use super::media::{FrameCanvas, Frames};
use super::widgets::{Avatar, IconButton, Toggle};
use super::{AppState, CallState, Focus, Modal, Participant, Services};
use crate::chat;
use crate::i18n::t;
use crate::settings::{SCREEN_FPS, ScreenProfile, ScreenResolution};
use crate::video_surface::{SharedView, VideoSurface, View};

/// Joins a voice channel and shows it, after asking when that means leaving
/// another one (unless the user turned the question off).
pub fn join_channel(mut state: AppState, channel: ChannelId) {
    let elsewhere = state.call.peek().as_ref().is_some_and(|c| c.channel != channel);
    if elsewhere && state.settings.peek().confirm_voice_switch {
        state.modal.set(Some(Modal::SwitchVoice(channel)));
        return;
    }
    show_and_join(state, channel);
}

fn show_and_join(mut state: AppState, channel: ChannelId) {
    state.home.set(false);
    if let Some(g) = state.guild_of(channel) {
        state.guild.set(Some(g));
    }
    state.channel.set(Some(channel));
    if !state.call.peek().as_ref().is_some_and(|c| c.channel == channel) {
        start(state, channel, false);
    }
}

/// "Join this voice channel?", for a channel mentioned in the chat.
#[component]
pub fn JoinVoiceDialog(channel: ChannelId) -> Element {
    let mut state = use_context::<AppState>();
    let name = state.channel_name(channel);
    let join = move |_| {
        state.modal.set(None);
        show_and_join(state, channel);
    };
    rsx! {
        div { class: "overlay", onclick: move |_| state.modal.set(None),
            div { class: "dialog", onclick: move |e| e.stop_propagation(),
                div { class: "dialog-header",
                    h2 { {t("call.join_title")} }
                    IconButton { icon: Icon::X, size: 18, onclick: move |_| state.modal.set(None) }
                }
                p { class: "muted", "„{name}“ {t(\"call.join_text\")}" }
                div { class: "dialog-actions",
                    button { class: "button ghost", onclick: move |_| state.modal.set(None), {t("common.cancel")} }
                    button { class: "button primary", autofocus: "true", onclick: join, {t("call.join")} }
                }
            }
        }
    }
}

/// "You're in another voice channel. Switch?"
#[component]
pub fn SwitchVoiceDialog(channel: ChannelId) -> Element {
    let mut state = use_context::<AppState>();
    let mut dont_ask = use_signal(|| false);
    let name = state.channel_name(channel);
    let current = state.call.read().as_ref().map(|c| state.channel_name(c.channel)).unwrap_or_default();
    let switch = move |_| {
        if *dont_ask.peek() {
            state.update_settings(|s| s.confirm_voice_switch = false);
        }
        state.modal.set(None);
        show_and_join(state, channel);
    };
    rsx! {
        div { class: "overlay", onclick: move |_| state.modal.set(None),
            div { class: "dialog", onclick: move |e| e.stop_propagation(),
                div { class: "dialog-header",
                    h2 { {t("call.switch_title")} }
                    IconButton { icon: Icon::X, size: 18, onclick: move |_| state.modal.set(None) }
                }
                p { class: "muted", "{t(\"call.switch_text_1\")} „{current}“{t(\"call.switch_text_2\")} „{name}“ {t(\"call.switch_text_3\")}" }
                div { class: "check-row", onclick: move |_| dont_ask.toggle(),
                    div { class: if *dont_ask.read() { "checkbox on" } else { "checkbox" },
                        if *dont_ask.read() { Svg { icon: Icon::Check, size: 13 } }
                    }
                    span { {t("call.dont_ask_again")} }
                }
                div { class: "dialog-actions",
                    button { class: "button ghost", onclick: move |_| state.modal.set(None), {t("common.cancel")} }
                    button { class: "button primary", autofocus: "true", onclick: switch, {t("call.switch_action")} }
                }
            }
        }
    }
}

/// A voice channel: its call (or who is there while not connected), with
/// its chat at the side when opened.
#[component]
pub fn VoiceArea(channel: ChannelId) -> Element {
    let state = use_context::<AppState>();
    let in_call = state.call.read().as_ref().is_some_and(|c| c.channel == channel);
    let chat = *state.voice_chat.read();
    rsx! {
        div { class: "voice-area",
            if in_call {
                CallView {}
            } else {
                VoiceIdle { channel }
            }
            if chat {
                div { class: "voice-chat-panel", style: "width: {super::resize::width(&state, super::resize::Pane::VoiceChat)}px;",
                    for c in [channel] {
                        super::chat_view::ChatView { key: "{c}", channel: c, side: true }
                    }
                    // Last: Blitz paints and hit-tests later siblings over it otherwise.
                    super::resize::ResizeHandle { pane: super::resize::Pane::VoiceChat }
                }
            }
        }
    }
}

/// A voice channel you aren't connected to (connecting, or only reading its chat).
#[component]
fn VoiceIdle(channel: ChannelId) -> Element {
    let state = use_context::<AppState>();
    let name = state.channel_name(channel);
    let present = state.voice.read().get(&channel).cloned().unwrap_or_default();
    let connecting = *state.connecting.read() == Some(channel);
    rsx! {
        div { class: "join",
            if !*state.voice_chat.read() {
                div { class: "standalone-inbox", super::inbox::InboxButton {} }
            }
            div { class: "join-card",
                div { class: "join-icon",
                    Svg { icon: Icon::Volume, size: 34 }
                }
                h2 { "{name}" }
                if present.is_empty() {
                    p { class: "muted", {t("call.nobody_here")} }
                } else {
                    div { class: "join-present",
                        for p in present.iter() {
                            Avatar {
                                key: "{p.user_id}",
                                name: state.username(p.user_id),
                                id: Some(p.user_id),
                                size: 32,
                            }
                        }
                    }
                    p { class: "muted", "{present.len()} {t(\"call.people_here\")}" }
                }
                button {
                    class: if connecting { "button primary large busy" } else { "button primary large" },
                    onclick: move |_| {
                        if connecting {
                            hang_up(state);
                        } else {
                            join_channel(state, channel);
                        }
                    },
                    if connecting {
                        {t("common.cancel")}
                    } else {
                        {t("call.join")}
                    }
                }
                if !connecting {
                    super::call_stats::Preflight {}
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum JoinMode {
    User { camera: bool },
    Recover,
    Afk,
}

const RETRY_SECONDS: &[u64] = &[1, 2, 4, 8, 15];

/// Also invalidates old event and speaker loops when returning to the same channel.
pub(super) fn cancel_connection(mut state: AppState) {
    *state.voice_generation.write() += 1;
    state.recent_shares.write().clear();
    state.switch_source.set(None);
    state.connecting.set(None);
    state.reconnecting.set(false);
}

fn begin(mut state: AppState, channel: ChannelId, engine: sivryn_media::AudioEngine, mode: JoinMode) {
    if *state.connecting.peek() == Some(channel) || state.session.peek().is_none() {
        return;
    }
    cancel_connection(state);
    let generation = *state.voice_generation.peek();
    state.connecting.set(Some(channel));
    state.reconnecting.set(mode == JoinMode::Recover);
    let old = state.call.take();
    let repick = mode == JoinMode::Recover && old.as_ref().is_some_and(|c| c.sharing);
    let lock = state.voice_lock.peek().clone();
    spawn_forever(async move {
        if let Some(old) = old {
            let _guard = lock.lock().await;
            leave(old).await;
        }
        let delays = if mode == JoinMode::Recover { RETRY_SECONDS } else { &[0][..] };
        for (index, seconds) in delays.iter().enumerate() {
            if *seconds > 0 {
                tokio::time::sleep(Duration::from_secs(*seconds)).await;
            }
            let _guard = lock.lock().await;
            if *state.voice_generation.peek() != generation {
                return;
            }
            let result = connect_inner(state, channel, engine.clone(), generation, mode == JoinMode::Recover).await;
            if *state.voice_generation.peek() != generation {
                return;
            }
            match result {
                Ok(()) => {
                    state.connecting.set(None);
                    state.reconnecting.set(false);
                    if repick && state.modal.peek().is_none() {
                        state.toast(t("share.restore"), false);
                        state.modal.set(Some(Modal::PickScreen));
                    }
                    match mode {
                        JoinMode::User { camera: true } => toggle_camera(state),
                        JoinMode::Afk => state.toast(t("call.moved_afk"), false),
                        _ => {}
                    }
                    return;
                }
                Err((retry, error)) => {
                    tracing::warn!(attempt = index + 1, retry, "voice connection failed");
                    if !retry || index + 1 == delays.len() {
                        state.connecting.set(None);
                        state.reconnecting.set(false);
                        if mode == JoinMode::Recover && retry {
                            state.toast(t("call.retry_failed"), true);
                        } else {
                            state.report(Err(error));
                        }
                        return;
                    }
                }
            }
        }
    });
}

async fn connect_inner(
    mut state: AppState,
    channel: ChannelId,
    engine: sivryn_media::AudioEngine,
    generation: u64,
    recovering: bool,
) -> Result<(), (bool, String)> {
    let Some(s) = state.session.cloned() else { return Ok(()) };
    let response = if recovering { s.api.rejoin_voice(channel).await } else { s.api.join_voice(channel).await };
    let join = response.map_err(|e| {
        let retry = e.is_transient()
            || matches!(&e, sivryn_client_core::ClientError::Api{status,..} if status.is_server_error());
        (retry, e.to_string())
    })?;
    if *state.voice_generation.peek() != generation {
        return Ok(());
    }
    if !chat::ensure_group(&s, channel).await.map_err(|e| (false, e))? {
        return Err((true, t("call.waiting_for_key").into()));
    }
    let mut changes = s.mls_changes.subscribe();
    let media_key = s.mls.borrow().media_key(channel).map_err(|_| (false, t("call.waiting_for_key").to_owned()))?;
    let mut epoch = s.mls.borrow().epoch(channel);
    if *state.voice_generation.peek() != generation {
        return Ok(());
    }
    let voices = engine.clone();
    let (mut call, mut events) =
        tokio::time::timeout(Duration::from_secs(20), VoiceCall::join(&join, media_key, engine))
            .await
            .map_err(|_| (true, t("call.timeout").into()))?
            .map_err(|e| (true, e.to_string()))?;
    if *state.voice_generation.peek() != generation {
        call.leave().await;
        return Ok(());
    }
    // Never transmit while waiting for the publish acknowledgement.
    call.set_muted(true);
    // Integration tests join real rooms but must never capture the host microphone.
    let mic = if cfg!(test) {
        Ok(Ok(()))
    } else {
        tokio::time::timeout(Duration::from_secs(12), call.enable_microphone()).await
    };
    if *state.voice_generation.peek() != generation {
        call.leave().await;
        return Ok(());
    }
    match mic {
        Ok(Ok(())) => {}
        Ok(Err(e)) => state.report(Err(format!("{}: {e}", t("call.mic_unavailable")))),
        Err(_) => state.toast(t("call.mic_unavailable"), true),
    }
    // A group change may have completed while connecting or publishing.
    let active_room = std::sync::Arc::downgrade(&call.room);
    let sync_key = move |epoch: &mut Option<u64>| {
        let Some(room) = active_room.upgrade() else { return false };
        let mls = s.mls.borrow();
        let latest = mls.epoch(channel);
        if latest.is_none() {
            return false;
        }
        if latest != *epoch {
            let Ok(key) = mls.media_key(channel) else { return false };
            if VoiceCall::update_media_key(&room, key).is_err() {
                return false;
            }
            *epoch = latest;
        }
        true
    };
    if !sync_key(&mut epoch) {
        call.leave().await;
        return Err((false, t("call.waiting_for_key").into()));
    }
    // The AFK channel keeps the microphone off.
    let silenced = *state.muted.peek() || *state.deafened.peek() || state.is_afk_channel(channel);
    call.set_muted(silenced);
    let deafened = *state.deafened.peek();
    if deafened {
        call.set_deafened(true);
    }

    let identity = call.identity();
    let me = Participant {
        identity: identity.clone(),
        name: s.user.username.clone(),
        muted: silenced,
        deafened,
        sharing: false,
    };
    state.call.set(Some(CallState {
        channel,
        join,
        call: Rc::new(RefCell::new(Some(call))),
        share: Rc::new(RefCell::new(None)),
        share_audio: Rc::new(RefCell::new(None)),
        camera: Rc::new(RefCell::new(None)),
        identity,
        participants: vec![me],
        feeds: Vec::new(),
        speakers: Vec::new(),
        sharing: false,
        camera_on: false,
        focus: None,
        auto_focus: true,
        strip_hidden: false,
        receive: Default::default(),
        audio_busy: false,
    }));
    spawn_forever(state.refresh_voice());

    // Who is speaking, from the audio itself: your own voice detection and
    // the voices being played. The server's report lags by half a second.
    let me = state.call.peek().as_ref().map(|c| c.identity.clone()).unwrap_or_default();
    spawn_forever(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            if *state.voice_generation.peek() != generation {
                break;
            }
            let mut now = voices.speaking();
            if voices.transmitting() {
                now.push(me.clone());
            }
            now.sort();
            let changed = match state.call.peek().as_ref() {
                Some(c) if c.channel == channel => c.speakers != now,
                _ => break,
            };
            if changed && let Some(c) = state.call.write().as_mut() {
                c.speakers = now;
            }
        }
    });

    spawn_forever(async move {
        // Give the SDK its normal ICE restart after a network change. Do not
        // stay stuck on Reconnecting when resuming from a long sleep.
        let mut stalled = None;
        let mut watch = tokio::time::interval(Duration::from_secs(3));
        watch.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let event = tokio::select! {
                _=watch.tick()=>{
                    if *state.voice_generation.peek()!=generation{break;}
                    if *state.reconnecting.peek(){
                        if stalled.get_or_insert_with(tokio::time::Instant::now).elapsed()>=Duration::from_secs(30){
                            begin(state,channel,super::use_services_engine(),JoinMode::Recover);
                            break;
                        }
                    }else{stalled=None;}
                    continue;
                }
                changed=changes.changed()=>{
                    if changed.is_err()||*state.voice_generation.peek()!=generation{break;}
                    if !sync_key(&mut epoch){
                        hang_up(state);
                        state.toast(t("call.waiting_for_key"),true);
                        break;
                    }
                    continue;
                }
                event=events.recv()=>{let Some(event)=event else{break};event}
            };
            if *state.voice_generation.peek() != generation {
                break;
            }
            // Look up names before taking the write lock on the call.
            let joined_name = match &event {
                CallEvent::ParticipantJoined { identity, name } => {
                    Some(identity.parse().ok().map(|id| state.username(id)).unwrap_or_else(|| name.clone()))
                }
                _ => None,
            };
            let mut call = state.call.write();
            let Some(c) = call.as_mut().filter(|c| c.channel == channel) else { break };
            match event {
                CallEvent::VideoAdded(feed) => c.feeds.push(feed),
                CallEvent::VideoRemoved { track_sid } => {
                    c.feeds.retain(|f| f.track_sid != track_sid);
                    if c.focus == Some(Focus::Screen(track_sid.clone())) {
                        c.focus = None;
                    }
                }
                CallEvent::ParticipantJoined { identity, .. } => {
                    if !c.participants.iter().any(|p| p.identity == identity) {
                        let name = joined_name.unwrap_or_default();
                        c.participants.push(Participant {
                            identity,
                            name,
                            muted: false,
                            deafened: false,
                            sharing: false,
                        });
                    }
                }
                CallEvent::ParticipantLeft { identity } => {
                    c.participants.retain(|p| p.identity != identity);
                    c.receive.remove(&identity);
                }
                CallEvent::MuteChanged { identity, muted } => {
                    if let Some(p) = c.participants.iter_mut().find(|p| p.identity == identity) {
                        p.muted = muted;
                    }
                }
                CallEvent::DeafenChanged { identity, deafened } => {
                    if let Some(p) = c.participants.iter_mut().find(|p| p.identity == identity) {
                        p.deafened = deafened;
                    }
                }
                CallEvent::ShareChanged { identity, sharing } => {
                    if let Some(p) = c.participants.iter_mut().find(|p| p.identity == identity) {
                        p.sharing = sharing;
                    }
                }
                CallEvent::UnencryptedTrack => {
                    drop(call);
                    state.toast(t("call.unencrypted"), true);
                }
                CallEvent::Reconnecting => {
                    if c.sharing {
                        pause(c, true);
                    }
                    state.reconnecting.set(true)
                }
                CallEvent::Reconnected => {
                    stalled = None;
                    state.reconnecting.set(false);
                    let resume = c.sharing;
                    drop(call);
                    if resume && state.modal.peek().is_none() {
                        state.modal.set(Some(Modal::StreamQuality));
                    }
                    spawn_forever(state.refresh_voice());
                }
                CallEvent::Disconnected { retry } => {
                    let had_video = c.camera_on || c.sharing;
                    drop(call);
                    if retry {
                        if had_video {
                            state.toast(t("call.media_stopped"), false);
                        }
                        begin(state, channel, super::use_services_engine(), JoinMode::Recover);
                    } else {
                        hang_up(state);
                        state.toast(t("call.disconnected"), true);
                    }
                    break;
                }
            }
        }
    });
    Ok(())
}

pub async fn leave(call: CallState) {
    // Dropping stops capture. Closing the entire room unpublishes all
    // tracks, even if a dead transport cannot acknowledge individual stops.
    drop(call.camera.borrow_mut().take());
    drop(call.share_audio.borrow_mut().take());
    drop(call.share.borrow_mut().take());
    let vc = call.call.borrow_mut().take();
    if let Some(vc) = vc {
        vc.leave().await;
    }
}

pub fn hang_up(mut state: AppState) {
    cancel_connection(state);
    let lock = state.voice_lock.peek().clone();
    if let Some(call) = state.call.take() {
        // The call view unmounts right away; leaving must still finish.
        spawn_forever(async move {
            {
                let _guard = lock.lock().await;
                leave(call).await;
            }
            state.refresh_voice().await;
        });
    }
}

fn take_share(mut state: AppState) -> Option<(Option<ScreenShare>, Option<ScreenAudio>)> {
    state.call.write().as_mut().map(|c| {
        c.sharing = false;
        if let Some(share) = c.share.borrow().as_ref() {
            let sid = share.preview.track_sid.clone();
            c.feeds.retain(|f| f.track_sid != sid);
        }
        let me = c.identity.clone();
        if let Some(p) = c.participants.iter_mut().find(|p| p.identity == me) {
            p.sharing = false;
        }
        (c.share.borrow_mut().take(), c.share_audio.borrow_mut().take())
    })
}
pub fn stop_share(state: AppState) {
    let parts = take_share(state);
    if let Some((share, audio)) = parts {
        if share.is_some() {
            super::use_services_engine().play(Sound::ShareStop);
        }
        spawn_forever(async move {
            if let Some(audio) = audio {
                audio.stop().await;
            }
            if let Some(share) = share {
                share.stop().await;
            }
        });
    }
}

pub fn toggle_camera(mut state: AppState) {
    let Some(c) = state.call.cloned() else { return };
    if c.camera_on {
        let camera = c.camera.borrow_mut().take();
        if let Some(call) = state.call.write().as_mut() {
            call.camera_on = false;
            if let Some(cam) = &camera {
                let sid = cam.preview.track_sid.clone();
                call.feeds.retain(|f| f.track_sid != sid);
            }
        }
        if let Some(camera) = camera {
            spawn_forever(camera.stop());
        }
        return;
    }
    let Some(room) = c.call.borrow().as_ref().map(|vc| vc.room.clone()) else { return };
    let video = state.settings.peek().video.clone();
    let limits = c.join.camera.clone();
    if let Some(call) = state.call.write().as_mut() {
        call.camera_on = true;
    }
    spawn_forever(async move {
        match CameraShare::start(room, video.camera.as_deref(), video.camera_quality, &limits).await {
            Ok(camera) => {
                if !state
                    .call
                    .peek()
                    .as_ref()
                    .is_some_and(|active| active.camera_on && Rc::ptr_eq(&active.call, &c.call))
                {
                    camera.stop().await;
                    return;
                }
                let preview = camera.preview.clone();
                *c.camera.borrow_mut() = Some(camera);
                if let Some(call) = state.call.write().as_mut() {
                    call.feeds.push(preview);
                }
            }
            Err(e) => {
                if let Some(call) = state.call.write().as_mut().filter(|active| Rc::ptr_eq(&active.call, &c.call)) {
                    call.camera_on = false;
                } else {
                    return;
                }
                let reason = match e {
                    sivryn_media::MediaError::NoCamera => t("video.no_camera").to_string(),
                    sivryn_media::MediaError::NoMediaFoundation => t("video.no_mf").to_string(),
                    other => other.to_string(),
                };
                state.report(Err(format!("{}: {reason}", t("call.camera_failed"))));
            }
        }
    });
}

pub(super) fn stage_focus(c: &CallState) -> Option<Focus> {
    c.focus
        .clone()
        .filter(|f| match f {
            Focus::Screen(sid) => c.feeds.iter().any(|s| &s.track_sid == sid),
            Focus::User(id) => c.participants.iter().any(|p| &p.identity == id),
        })
        // Others' screens come up large by themselves, your own preview doesn't.
        .or_else(|| {
            c.feeds
                .iter()
                .find(|s| s.source == TrackSource::Screenshare && s.participant != c.identity)
                .filter(|_| c.auto_focus)
                .map(|s| Focus::Screen(s.track_sid.clone()))
        })
}
/// The call grid with controls. `compact` is the version above a DM's chat.
#[component]
pub fn CallView(#[props(default)] compact: bool) -> Element {
    let mut state = use_context::<AppState>();
    let call = state.call.read();
    let Some(c) = call.as_ref() else { return rsx! {} };
    let name = state.channel_name(c.channel);
    let channel = c.channel;

    // One screen share or participant can be shown large; the rest go into
    // a strip below (which can be hidden).
    let screens: Vec<VideoFeed> = c.feeds.iter().filter(|f| f.source == TrackSource::Screenshare).cloned().collect();
    let focus = stage_focus(c);
    let participants = c.participants.clone();
    let speakers = c.speakers.clone();
    let cameras: Vec<VideoFeed> = c.feeds.iter().filter(|f| f.source == TrackSource::Camera).cloned().collect();
    let strip_hidden = c.strip_hidden;
    let (sharing, camera_on) = (c.sharing, c.camera_on);
    // Every tile in one keyed list with the focused one first: a tile that
    // moves between the big spot and the strip is moved, not rebuilt
    // (rebuilding video surfaces made quick focus changes get lost).
    let mut tiles: Vec<StageTile> = screens.iter().cloned().map(StageTile::Screen).collect();
    tiles.extend(participants.iter().cloned().map(StageTile::Person));
    if let Some(i) = tiles.iter().position(|t| Some(t.focus()) == focus) {
        let big = tiles.remove(i);
        tiles.insert(0, big);
    }
    drop(call);
    let muted = *state.muted.read() || *state.deafened.read() || state.in_afk_channel();
    let deafened = *state.deafened.read();
    let count = participants.len();
    let grid = state.settings.read().video.grid;

    rsx! {
        div { class: if compact { "call compact" } else { "call" },
            if !compact {
            header { class: "topbar",
                span { class: "topbar-icon", Svg { icon: Icon::Volume, size: 20 } }
                span { class: "topbar-title", "{name}" }
                span { class: "e2ee-badge", Svg { icon: Icon::ShieldCheck, size: 14 } {t("call.e2ee")} }
                span { class: "topbar-spacer" }
                span { class: "muted small", "{count} {t(\"call.in_call\")}" }
                IconButton{icon:Icon::Grid,size:18,title:t("watch.grid"),onclick:move |_|state.update_settings(|s|s.video.grid=(grid+1)%3)}
                // Voice channels have a chat of their own.
                if state.channel_kind(channel) == Some(sivryn_client_core::protocol::model::ChannelKind::Voice) {
                    IconButton { icon: Icon::Message, size: 18, title: t("channels.open_chat"), onclick: move |_| state.voice_chat.toggle() }
                }
                if !*state.voice_chat.read() {super::inbox::InboxButton{}}
            }
            }
            div { class: if focus.is_some() { "stage focus" } else { "stage" },
                div {
                    class: match (focus.is_some(), strip_hidden) {
                        (true, true) => "stage-tiles focus strip-hidden",
                        (true, false) => "stage-tiles focus",
                        _ => match grid{1=>"stage-tiles small-grid",2=>"stage-tiles big-grid",_=>"stage-tiles"},
                    },
                    // First in the flow, so it sits above the (centred) strip.
                    if focus.is_some() {
                        div { class: "strip-toggle-row",
                            div { class: "strip-toggle",
                                onclick: move |_| {
                                    if let Some(c) = state.call.write().as_mut() {
                                        c.strip_hidden = !c.strip_hidden;
                                    }
                                },
                                if strip_hidden { Svg { icon: Icon::ChevronDown, size: 14 } } else { Svg { icon: Icon::ChevronRight, size: 14 } }
                                if strip_hidden { {t("call.show_members")} } else { {t("call.hide_members")} }
                            }
                        }
                    }
                    for (i, tile) in tiles.into_iter().enumerate() {
                        {
                            let big = focus.is_some() && i == 0;
                            let in_strip = focus.is_some() && i > 0;
                            match tile {
                                StageTile::Screen(feed) => rsx! {
                                    if !(in_strip && strip_hidden) {
                                        VideoTile { key: "{feed.track_sid}", feed: feed.clone(), large: big }
                                    }
                                },
                                StageTile::Person(p) => rsx! {
                                    if !(in_strip && strip_hidden) {
                                        ParticipantTile {
                                            key: "{p.identity}",
                                            camera: cameras.iter().find(|f| f.participant == p.identity).cloned(),
                                            speaking: speakers.contains(&p.identity),
                                            participant: p,
                                            large: big,
                                            strip: in_strip,
                                        }
                                    }
                                },
                            }
                        }
                    }
                }
            }
            div { class: "controls",
                if muted {
                    IconButton { icon: Icon::MicOff, class: "control alert", title: t("call.unmute"), onclick: move |_| state.set_muted(false) }
                } else {
                    IconButton { icon: Icon::Mic, class: "control", title: t("call.mute"), onclick: move |_| state.set_muted(true) }
                }
                if deafened {
                    IconButton { icon: Icon::HeadphonesOff, class: "control alert", title: t("call.undeafen"), onclick: move |_| state.set_deafened(false) }
                } else {
                    IconButton { icon: Icon::Headphones, class: "control", title: t("call.deafen"), onclick: move |_| state.set_deafened(true) }
                }
                if camera_on {
                    IconButton { icon: Icon::Video, class: "control on", title: t("call.camera_off"), onclick: move |_| toggle_camera(state) }
                } else {
                    IconButton { icon: Icon::VideoOff, class: "control", title: t("call.camera_on"), onclick: move |_| toggle_camera(state) }
                }
                if sharing {
                    IconButton { icon: Icon::Settings,class:"control",size:18,title:t("share.change"),onclick:move |_|state.modal.set(Some(Modal::StreamQuality)) }
                    IconButton { icon: Icon::MonitorOff, class: "control on", title: t("call.stop_share"), onclick: move |_| stop_share(state) }
                } else {
                    IconButton { icon: Icon::MonitorUp, class: "control", title: t("call.share"), onclick: move |_| state.modal.set(Some(Modal::PickScreen)) }
                }
                IconButton { icon: Icon::PhoneOff, class: "control danger", title: t("call.leave"), onclick: move |_| hang_up(state) }
            }
        }
    }
}

/// A tile on the call stage.
#[derive(Clone, PartialEq)]
enum StageTile {
    Screen(VideoFeed),
    Person(Participant),
}

impl StageTile {
    fn focus(&self) -> Focus {
        match self {
            StageTile::Screen(feed) => Focus::Screen(feed.track_sid.clone()),
            StageTile::Person(p) => Focus::User(p.identity.clone()),
        }
    }
}

/// A participant: their camera if it's on, otherwise their avatar.
#[component]
fn ParticipantTile(
    participant: Participant,
    camera: Option<VideoFeed>,
    speaking: bool,
    large: bool,
    #[props(default)] strip: bool,
) -> Element {
    let state = use_context::<AppState>();
    let call_channel = state.call.read().as_ref().map(|c| c.channel);
    let id: Option<sivryn_client_core::protocol::UserId> = participant.identity.parse().ok();
    let class = match (large, camera.is_some()) {
        (true, true) => "tile participant large has-video",
        (true, false) => "tile participant large",
        (false, true) => "tile participant has-video",
        (false, false) => "tile participant",
    };
    // A camera tile takes the video's shape, so no grey bars remain beside it.
    let aspect = use_video_aspect(camera.clone());
    let style = match (aspect, large) {
        (Some(a), false) => format!("width: auto; aspect-ratio: {a:.4};"),
        _ => String::new(),
    };
    let (identity, sharing) = (participant.identity.clone(), participant.sharing);
    // The name on this server (nickname or display name).
    let name = id
        .map(|id| state.display_name_in(call_channel.and_then(|c| state.guild_of(c)), id))
        .unwrap_or(participant.name.clone());
    let open_menu = move |e: MouseEvent| {
        let Some(user) = id else { return };
        let p = e.client_coordinates();
        let guild = call_channel.and_then(|c| state.guild_of(c));
        let mut items = super::menu::user_items(state, user, guild, call_channel);
        if sharing && Some(user) != state.me() {
            items.insert(
                items.iter().position(|i| matches!(i, super::MenuItem::Check { .. })).unwrap_or(items.len()),
                super::MenuItem::Volume { label: t("call.stream_volume").into(), key: screen_volume_key(&identity) },
            );
        }
        super::menu::open(state, p.x, p.y, items);
    };

    let focus_key = Focus::User(participant.identity.clone());
    let (hovered, mark) = super::widgets::use_hover();
    let camera_sid = camera.as_ref().map(|f| f.track_sid.clone());
    rsx! {
        div { class: "{class}", style: "{style}",
            onmousemove: mark,
            // Left click shows this person large (again: back to the grid).
            onclick: move |_| toggle_focus(state, focus_key.clone()),
            onmousedown: move |e| {
                if super::menu::right_click(&e).is_some() {
                    open_menu(e);
                }
            },
            match camera {
                Some(feed) => rsx! { VideoCanvas { key: "{feed.track_sid}", feed } },
                None => rsx! {
                    div { class: "tile-avatar",
                        Avatar { name: name.clone(), id, size: if large { 160 } else if strip { 64 } else { 96 }, speaking }
                    }
                },
            }
            div { class: "name-tag",
                if participant.deafened {
                    span { class: "tag-muted", Svg { icon: Icon::HeadphonesOff, size: 13 } }
                } else if participant.muted {
                    span { class: "tag-muted", Svg { icon: Icon::MicOff, size: 13 } }
                }
                span { "{name}" }
                if participant.sharing {
                    span { class: "live-badge", "LIVE" }
                }
            }
            if let (true, Some(sid)) = (hovered, camera_sid) {
                div { class: "tile-controls", FullscreenButton { sid } }
            }
            // A ring over the picture; a background or inset shadow was
            // hidden behind the video or showed as a green fill.
            if speaking {
                div { class: "speaking-ring" }
            }
        }
    }
}

/// The width-to-height ratio of a camera's picture, once frames arrive.
fn use_video_aspect(camera: Option<VideoFeed>) -> Option<f32> {
    let mut current = use_signal(|| camera.clone());
    if *current.peek() != camera {
        current.set(camera);
    }
    let mut aspect = use_signal(|| None::<f32>);
    use_future(move || async move {
        loop {
            let now = current.peek().as_ref().and_then(|feed| {
                feed.frames.borrow().as_ref().filter(|f| f.height > 0).map(|f| f.width as f32 / f.height as f32)
            });
            let changed = match (*aspect.peek(), now) {
                (Some(old), Some(new)) => (old - new).abs() > 0.01,
                (old, new) => old.is_some() != new.is_some(),
            };
            if changed {
                aspect.set(now);
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
    });
    *aspect.read()
}

/// The volume of someone's stream sound (their screen's audio), 0–200 %.
/// The speaker mutes it; hovering it shows a slider above it, or `inline`
/// next to it (the fullscreen bar has the room).
#[component]
pub(super) fn StreamVolume(identity: String, #[props(default)] inline: bool) -> Element {
    let state = use_context::<AppState>();
    // A drag keeps the pop-up open when the pointer leaves it.
    let mut dragging = use_signal(|| false);
    let key = screen_volume_key(&identity);
    let (value, muted) = {
        let s = state.settings.read();
        (s.volumes.get(&key).copied().unwrap_or(1.0), s.muted_users.contains(&key))
    };
    let shown = if muted { 0.0 } else { value };
    let toggle = {
        let key = key.clone();
        move |e: MouseEvent| {
            e.stop_propagation();
            let key = key.clone();
            state.update_settings(|s| {
                if !s.muted_users.remove(&key) {
                    s.muted_users.insert(key);
                }
            });
        }
    };
    // Moving the slider also unmutes.
    let set = move |v: f32| {
        dragging.set(true);
        let key = key.clone();
        state.update_settings(|s| {
            s.muted_users.remove(&key);
            s.volumes.insert(key, v);
        });
    };
    let slider = rsx! {
        super::widgets::Slider {
            value: shown,
            min: 0.0,
            max: 2.0,
            steps: 40,
            vertical: !inline,
            onchange: set,
            onrelease: move |_| dragging.set(false),
        }
    };
    let speaker = rsx! {
        div { class: "icon-button", "data-tooltip": t("call.stream_volume"), onclick: toggle,
            if shown <= 0.0 { Svg { icon: Icon::VolumeX, size: 16 } } else { Svg { icon: Icon::Volume, size: 16 } }
        }
    };
    let percent = (shown * 100.0).round();
    if inline {
        return rsx! {
            div { class: "stream-volume inline", onclick: move |e| e.stop_propagation(),
                {speaker}
                div { class: "stream-volume-slider", {slider} }
                span { class: "stream-volume-value", "{percent} %" }
            }
        };
    }
    rsx! {
        div {
            class: if *dragging.read() { "volume-hover open" } else { "volume-hover" },
            onclick: move |e| e.stop_propagation(),
            div { class: "volume-pop", {slider} }
            {speaker}
        }
    }
}

/// Shows a tile's video over the whole screen (on hover, bottom right).
#[component]
fn FullscreenButton(sid: String) -> Element {
    let state = use_context::<AppState>();
    rsx! {
        div {
            class: "tile-fullscreen",
            "data-tooltip": t("media.fullscreen"),
            onclick: move |e| {
                e.stop_propagation();
                super::fullscreen::open(state, super::fullscreen::FullView::Feed(sid.clone()));
            },
            Svg { icon: Icon::Maximize, size: 16 }
        }
    }
}

/// Shows a tile large, or goes back to the grid when it already is.
fn toggle_focus(mut state: AppState, key: Focus) {
    if let Some(c) = state.call.write().as_mut() {
        let current = c.focus.clone().or_else(|| {
            c.feeds
                .iter()
                .find(|f| f.source == TrackSource::Screenshare)
                .filter(|_| c.auto_focus)
                .map(|f| Focus::Screen(f.track_sid.clone()))
        });
        if current.as_ref() == Some(&key) {
            c.focus = None;
            c.auto_focus = false;
        } else {
            c.focus = Some(key);
        }
    }
}

/// Zoom steps for a screen share (mouse wheel over the large tile).
const ZOOM_STEPS: [f32; 6] = [1.0, 1.5, 2.0, 3.0, 4.0, 6.0];
/// Width of the overview in the corner while zoomed (CSS pixels).
const MINIMAP_WIDTH: f32 = 200.0;

static NEXT_ZOOM_TARGET: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
/// The zoomable tile under the mouse, which takes wheel notches.
static ZOOM_TARGET: std::sync::Mutex<Option<(u64, tokio::sync::mpsc::UnboundedSender<f64>)>> =
    std::sync::Mutex::new(None);

/// The window's wheel handler: zooms the screen share under the mouse.
pub fn wheel_zoom(notches: f64) -> bool {
    let target = ZOOM_TARGET.lock().unwrap_or_else(|e| e.into_inner());
    target.as_ref().is_some_and(|(_, tx)| tx.send(notches).is_ok())
}

fn set_zoom_target(id: u64, target: Option<&tokio::sync::mpsc::UnboundedSender<f64>>) {
    let mut current = ZOOM_TARGET.lock().unwrap_or_else(|e| e.into_inner());
    match target {
        Some(tx) if current.as_ref().is_none_or(|(i, _)| *i != id) => *current = Some((id, tx.clone())),
        None if current.as_ref().is_some_and(|(i, _)| *i == id) => *current = None,
        _ => {}
    }
}

/// The next zoom step up (notches > 0) or down.
fn step_zoom(zoom: f32, notches: f64) -> f32 {
    let at = ZOOM_STEPS.iter().rposition(|z| *z <= zoom + 1e-3).unwrap_or(0);
    let next = if notches > 0.0 { (at + 1).min(ZOOM_STEPS.len() - 1) } else { at.saturating_sub(1) };
    ZOOM_STEPS[next]
}

/// Dragging the frame in the overview.
#[derive(Clone, Copy)]
struct MinimapDrag {
    view: Signal<View>,
    /// Where the drag started (client coordinates) and the centre then.
    start: (f64, f64),
    centre: (f32, f32),
    /// The overview's size in CSS pixels.
    size: (f32, f32),
}

thread_local! {
    static MINIMAP_DRAG: std::cell::Cell<Option<MinimapDrag>> = const { std::cell::Cell::new(None) };
}

/// Called by the window root on every mouse move: moves a dragged frame.
pub fn minimap_pointer_move(e: &MouseEvent) {
    MINIMAP_DRAG.with(|d| {
        let Some(MinimapDrag { mut view, start, centre, size }) = d.get() else { return };
        // The button was let go somewhere else.
        if e.held_buttons().is_empty() {
            d.set(None);
            return;
        }
        let p = e.client_coordinates();
        let dx = (p.x - start.0) as f32 / size.0;
        let dy = (p.y - start.1) as f32 / size.1;
        let mut next = *view.peek();
        next.centre = (centre.0 + dx, centre.1 + dy);
        // Keep the centre where the frame stays inside the picture.
        let ((u0, v0), (u1, v1)) = next.bounds();
        next.centre = ((u0 + u1) / 2.0, (v0 + v1) / 2.0);
        if next != *view.peek() {
            view.set(next);
        }
    });
}

/// Called by the window root when the mouse button is released.
pub fn minimap_pointer_up() {
    MINIMAP_DRAG.with(|d| d.set(None));
}

#[component]
fn VideoTile(feed: VideoFeed, large: bool) -> Element {
    let state = use_context::<AppState>();
    let guild = state.call.read().as_ref().and_then(|c| state.guild_of(c.channel));
    let name = feed.participant.parse().map(|id| state.display_name_in(guild, id)).unwrap_or(feed.participant.clone());
    let sid = feed.track_sid.clone();
    let full_sid = feed.track_sid.clone();
    let feed_owner = feed.participant.clone();
    let own_identity = state.me().map(|id| id.to_string());
    let (hovered, mark) = super::widgets::use_hover();

    // Zoom (wheel over the large tile) and the shown part, shared with the
    // video surface.
    let mut view = use_signal(View::default);
    let shared = use_hook(SharedView::default);
    let zoom_id = use_hook(|| NEXT_ZOOM_TARGET.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let zoom_tx = use_hook(|| {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<f64>();
        spawn(async move {
            while let Some(notches) = rx.recv().await {
                let mut next = *view.peek();
                next.native = false;
                next.zoom = step_zoom(next.zoom, notches);
                if next != *view.peek() {
                    view.set(next);
                }
            }
        });
        tx
    });
    if !large && *view.peek() != View::default() {
        view.set(View::default());
    }
    set_zoom_target(zoom_id, (hovered && large).then_some(&zoom_tx));
    use_drop(move || set_zoom_target(zoom_id, None));
    let current = View { sharpness: state.settings.read().video.screen_sharpness, ..*view.read() };
    if shared.set(current) {
        blitz_shell::canvas_frames::request_frame();
    }
    let aspect = use_video_aspect(Some(feed.clone())).unwrap_or(16.0 / 9.0);
    let (map_w, map_h) = (MINIMAP_WIDTH, MINIMAP_WIDTH / aspect);
    let ((u0, v0), (u1, v1)) = current.bounds();
    let frame_style = format!(
        "left: {:.1}px; top: {:.1}px; width: {:.1}px; height: {:.1}px;",
        u0 * map_w,
        v0 * map_h,
        (u1 - u0) * map_w,
        (v1 - v0) * map_h
    );
    let minimap_feed = feed.clone();
    let mode = super::streams::mode(state, &sid);
    let showing = !matches!(mode, sivryn_media::video::Receive::Audio | sivryn_media::video::Receive::Paused);
    let controls = full_sid.clone();
    let dbl = full_sid.clone();
    let capture = feed.frames.clone();
    let placement = state.settings.read().video.controls;
    let paused = Some(feed_owner.as_str()) == own_identity.as_deref()
        && state.call.read().as_ref().is_some_and(|c| c.share.borrow().as_ref().is_some_and(|s| s.paused()));

    rsx! {
        div {
            class: if large { "tile screen large" } else { "tile screen" },
            onmousemove: mark,
            ondoubleclick:move |e|{e.stop_propagation();if showing && !paused{super::fullscreen::open(state,super::fullscreen::FullView::Feed(dbl.clone()));}},
            onclick: move |_| toggle_focus(state, Focus::Screen(sid.clone())),
            if paused {span{{t("share.paused")}}}else if showing {VideoCanvas { feed, view: Some(shared.clone()) }} else {span{{super::streams::label(mode)}}}
            if state.settings.read().video.stream_overlay{
                super::call_stats::Metrics{owner:feed_owner.clone()}
            }
            div { class: "name-tag",
                Svg { icon: Icon::Monitor, size: 13 }
                span { "{name}" }
            }
            if hovered {
                div { class: if placement==1{"tile-controls left"}else{"tile-controls"},onclick:move|e|e.stop_propagation(),ondoubleclick:move|e|e.stop_propagation(),
                    if large{
                        button{class:"button","data-tooltip":t("watch.controls"),aria_label:t("watch.controls"),onclick:move |_|state.update_settings(|s|s.video.controls=(placement+1)%3),"⋯"}
                    }
                    if !large || placement!=2{
                    if large && showing && !paused{
                        button{class:"button","data-tooltip":t(if current.native{"watch.fit"}else{"watch.native"}),aria_pressed:current.native,onclick:move |_|{let native=!view.peek().native;view.set(View{native,..View::default()});},if current.native{"↔"}else{"1:1"}}
                        IconButton{icon:Icon::Copy,size:16,title:t("watch.copy"),onclick:move |_|{
                            if let Some(frame)=capture.borrow().clone(){
                                spawn(async move{
                                    let ok=tokio::task::spawn_blocking(move || arboard::Clipboard::new().and_then(|mut cb|cb.set_image(arboard::ImageData{width:frame.width as usize,height:frame.height as usize,bytes:frame.rgba()})).is_ok()).await.unwrap_or(false);
                                    state.toast(t(if ok{"watch.copied"}else{"watch.error"}),!ok);
                                });
                            }
                        }}
                    }
                    // The sound of someone else's stream (one's own isn't played).
                    if Some(feed_owner.as_str()) != own_identity.as_deref() {
                        super::streams::Controls{sid:controls} StreamVolume { identity: feed_owner.clone() }
                    }
                    if showing && !paused{FullscreenButton { sid: full_sid }}}
                }
            }
            // While zoomed: the whole picture with a frame for the shown part,
            // which can be dragged around.
            if showing && !paused && current.zoom > 1.0 {
                div {
                    class: "minimap",
                    style: "width: {map_w:.0}px; height: {map_h:.0}px;",
                    onclick: move |e| e.stop_propagation(),
                    onmousedown: move |e| {
                        e.stop_propagation();
                        let p = e.client_coordinates();
                        let centre = view.peek().centre;
                        let drag = MinimapDrag { view, start: (p.x, p.y), centre, size: (map_w, map_h) };
                        MINIMAP_DRAG.with(|d| d.set(Some(drag)));
                    },
                    VideoCanvas { feed: minimap_feed }
                    div { class: "minimap-frame", style: "{frame_style}" }
                    div { class: "minimap-zoom", "{current.zoom}×" }
                }
            }
        }
    }
}

#[component]
fn VideoCanvas(feed: VideoFeed, #[props(default)] view: Option<SharedView>) -> Element {
    let frames = feed.frames.clone();
    let paint_source = use_wgpu(move || match view {
        Some(view) => VideoSurface::new(frames).with_view(view),
        None => VideoSurface::new(frames),
    });
    rsx! {
        canvas { class: "video", "src": "{paint_source}" }
    }
}

#[component]
pub(super) fn QualityControls(#[props(default)] draft: Option<Signal<crate::settings::VideoSettings>>) -> Element {
    use sivryn_client_core::protocol::media::VideoCodec;
    let state = use_context::<AppState>();
    let video = draft.map(|d| d.read().clone()).unwrap_or_else(|| state.settings.read().video.clone());
    let edit = move |f: &dyn Fn(&mut crate::settings::VideoSettings)| {
        if let Some(mut draft) = draft {
            f(&mut draft.write());
        } else {
            state.update_settings(|s| f(&mut s.video));
        }
    };
    let server = state.call.read().as_ref().map(|c| c.join.screen_share.clone()).unwrap_or_default();
    let effective = video.screen_limits(&server);
    let mbps = effective.max_bitrate_bps as f32 / 1e6;
    let ceiling = (server.max_bitrate_bps as f32 / 1e6).max(0.1);
    let custom = !ScreenProfile::ALL.into_iter().any(|p| p.matches(&video));
    rsx! {
        div { class: "share-option",
            span { class: "field-label",
                {t("share.profile")}
                if custom {
                    " · "
                    {t("share.custom")}
                }
            }
            div { class: "segmented",
                for preset in ScreenProfile::ALL {
                    div {
                        key: "{preset:?}",
                        class: if preset.matches(&video) { "seg active" } else { "seg" },
                        onclick: move |_| edit(&|v| preset.apply(v)),
                        {
                            match preset {
                                ScreenProfile::Saver => t("share.saver"),
                                ScreenProfile::Balanced => t("share.balanced"),
                                ScreenProfile::Gaming => "Gaming",
                                ScreenProfile::High => t("share.high"),
                                ScreenProfile::Text => t("share.text"),
                            }
                        }
                    }
                }
            }
        }
        div { class: "share-pair",
            div { class: "share-option",
                span { class: "field-label", {t("share.resolution")} }
                div { class: "segmented",
                    for r in ScreenResolution::ALL {
                        div {
                            key: "{r:?}",
                            class: if video.screen_resolution == r { "seg active" } else { "seg" },
                            onclick: move |_| edit(&|v| v.screen_resolution = r),
                            "{r.label()}"
                        }
                    }
                }
            }
            div { class: "share-option",
                span { class: "field-label", {t("share.fps")} }
                div { class: "segmented",
                    for fps in SCREEN_FPS {
                        div {
                            key: "{fps}",
                            class: if video.screen_fps == fps { "seg active" } else { "seg" },
                            onclick: move |_| edit(&|v| v.screen_fps = fps),
                            "{fps} FPS"
                        }
                    }
                }
            }
        }
        div { class: "share-pair",
            div { class: "share-option",
                span { class: "field-label", {t("share.optimize")} }
                div { class: "segmented",
                    div {
                        class: if video.screen_hint == ContentHint::Detail { "seg active" } else { "seg" },
                        onclick: move |_| edit(&|v| v.screen_hint = ContentHint::Detail),
                        {t("share.detail")}
                    }
                    div {
                        class: if video.screen_hint == ContentHint::Motion { "seg active" } else { "seg" },
                        onclick: move |_| edit(&|v| v.screen_hint = ContentHint::Motion),
                        {t("share.motion")}
                    }
                }
            }

            div { class: "share-option",
                span { class: "field-label", {t("share.codec")} }
                div { class: "segmented",
                    for (codec, label) in [(None, "Auto"), (Some(VideoCodec::Av1), "AV1"), (Some(VideoCodec::H264), "H.264")] {
                        div {
                            key: "{label}",
                            class: if video.screen_codec == codec { "seg active" } else { "seg" },
                            onclick: move |_| edit(&|v| v.screen_codec = codec),
                            "{label}"
                        }
                    }
                }
            }
        }
        div { class: "share-option",
            span { class: "field-label",
                {t("stats.bitrate")}
                " · {mbps:.2} Mbit/s"
            }
            div { class: "quality-rate",
                super::widgets::Slider {
                    value: mbps,
                    min: 0.,
                    max: ceiling,
                    steps: (ceiling * 4.).ceil().clamp(2., 120.) as u32,
                    onchange: move |rate: f32| edit(&|v| v.screen_kbps = (rate.max(0.1) * 1000.).round() as u32),
                }
                div {
                    class: if video.screen_kbps == 0 { "seg active" } else { "seg" },
                    onclick: move |_| edit(&|v| v.screen_kbps = 0),
                    {t("share.server")}
                }
            }
        }
        span { class: "quality-summary",
            "{effective.max_width} × {effective.max_height} · {effective.max_fps} FPS · {mbps:.2} Mbit/s "
            {t("share.maximum")}
        }
    }
}

pub(super) fn pause(c: &CallState, value: bool) {
    if let Some(audio) = c.share_audio.borrow().as_ref() {
        audio.paused.store(value, std::sync::atomic::Ordering::Release);
    }
    if let Some(share) = c.share.borrow().as_ref() {
        share.set_paused(value);
    }
}

fn switch_audio(mut state: AppState) {
    let Some(c) = state.call.peek().clone() else { return };
    if c.audio_busy {
        return;
    }
    let Some(room) = c.call.borrow().as_ref().map(|vc| vc.room.clone()) else { return };
    let Some((sid, target, source)) =
        c.share.borrow().as_ref().map(|s| (s.preview.track_sid.clone(), s.audio_target, s.source.clone()))
    else {
        return;
    };
    let previous = c.share_audio.borrow_mut().take();
    if let Some(call) = state.call.write().as_mut() {
        call.audio_busy = true;
    }
    spawn_forever(async move {
        if let Some(audio) = previous {
            audio.stop().await;
        } else if let Some(target) = target.filter(|target| match target {
            LoopbackTarget::Process(pid) => window_process(source.id) == Some(*pid),
            LoopbackTarget::AllExcept(_) => true,
        }) {
            match ScreenAudio::start_paused(room, target).await {
                Ok(audio) => {
                    let current = state.call.peek().as_ref().filter(|a| Rc::ptr_eq(&a.call, &c.call)).and_then(|a| {
                        a.share.borrow().as_ref().filter(|s| s.preview.track_sid == sid).map(|s| s.paused())
                    });
                    if let Some(paused) = current {
                        audio.paused.store(paused, std::sync::atomic::Ordering::Release);
                        *c.share_audio.borrow_mut() = Some(audio);
                    } else {
                        audio.stop().await;
                    }
                }
                Err(e) => state.toast(format!("{}: {e}", t("share.audio_failed")), true),
            }
        } else {
            state.toast(t("share.audio_failed"), true);
        }
        if let Some(active) = state.call.write().as_mut().filter(|a| Rc::ptr_eq(&a.call, &c.call)) {
            active.audio_busy = false;
        }
    });
}

#[component]
pub(super) fn StreamQuality() -> Element {
    let mut state = use_context::<AppState>();
    let draft = use_signal(|| state.settings.peek().video.clone());
    let (paused, audio, busy) = state
        .call
        .read()
        .as_ref()
        .map(|c| {
            (c.share.borrow().as_ref().is_some_and(|s| s.paused()), c.share_audio.borrow().is_some(), c.audio_busy)
        })
        .unwrap_or_default();
    let original = use_hook(|| {
        state.call.peek().as_ref().and_then(|c| c.share.borrow().as_ref().map(|s| s.preview.track_sid.clone()))
    });
    rsx! {
        div{class:"overlay",onclick:move |_|state.modal.set(None),
            div{class:"dialog wide",onclick:move |e|e.stop_propagation(),
                div{class:"dialog-header",h2{{t("share.change")}} IconButton{icon:Icon::X,size:18,onclick:move |_|state.modal.set(None)}}
                div{class:"dialog-actions",
                    button{class:"button ghost",disabled:busy,onclick:move |_|state.modal.set(Some(Modal::PickScreen)),{t("share.switch")}}
                    button{class:"button ghost",disabled:busy,onclick:move |_|switch_audio(state),{t(if audio{"share.audio_off"}else{"share.audio_on"})}}
                    button{class:"button primary",onclick:move |_|{
                        if let Some(c)=state.call.write().as_ref(){pause(c,!paused)}
                    },{t(if paused{"share.resume"}else{"share.pause"})}}
                }
                div{class:"share-options",QualityControls{draft:Some(draft)}}
                div{class:"dialog-actions",
                    button{class:"button ghost",onclick:move |_|state.modal.set(None),{t("common.cancel")}}
                    button{class:"button primary",onclick:move |_|{
                        if let Some(c)=state.call.peek().as_ref() && let Some(share)=c.share.borrow().as_ref()
                            && original.as_ref()==Some(&share.preview.track_sid){
                            let v=draft.peek();
                            share.reconfigure(v.screen_limits(&c.join.screen_share),v.screen_hint,v.screen_codec);
                            state.update_settings(|s|{
                                s.video.screen_resolution=v.screen_resolution;
                                s.video.screen_fps=v.screen_fps;
                                s.video.screen_hint=v.screen_hint;
                                s.video.screen_codec=v.screen_codec;
                                s.video.screen_kbps=v.screen_kbps;
                                #[cfg(windows)]
                                if share.source.kind==SourceKind::Window && s.video.remember_profile && let Some(app)=sivryn_media::pip::app_name(share.source.id){s.share_profiles.insert(app,s.video.clone());}
                            });
                        }
                        state.modal.set(None);
                    },{t("share.apply")}}
                }
            }
        }
    }
}

#[component]
fn ShareSwitch(label: String, value: bool, #[props(default)] hint: String, onchange: EventHandler<bool>) -> Element {
    rsx! {
        div {
            class: "share-switch",
            "data-tooltip": (!hint.is_empty()).then_some(hint.as_str()),
            span { "{label}" }
            Toggle { on: value, onchange }
        }
    }
}

/// Keep source selection and audio visible. The details are still available
/// before sharing and do not require a separate trip to settings.
#[component]
pub(super) fn SharePreferences() -> Element {
    let state = use_context::<AppState>();
    let video = state.settings.read().video.clone();
    let mut details = use_signal(|| false);
    let cropped = video.crop != [0; 4];
    let mut crop = use_signal(|| cropped);
    rsx! {
        div { class: "share-preferences",
            div { class: "share-switches",
                ShareSwitch {
                    label: t("share.audio").to_owned(),
                    value: video.screen_audio,
                    onchange: move |v| state.update_settings(|s| s.video.screen_audio = v),
                }
                ShareSwitch {
                    label: t("share.privacy").to_owned(),
                    value: video.privacy,
                    onchange: move |v| state.update_settings(|s| s.video.privacy = v),
                }
            }
            button {
                class: "disclosure share-details",
                aria_expanded: *details.read(),
                onclick: move |_| details.toggle(),
                Svg { icon: Icon::Sliders, size: 17 }
                span { {t("share.preferences")} }
                span { class: "topbar-spacer" }
                span { class: "share-summary",
                    "{video.screen_label()}"
                    if cropped {
                        " · "
                        {t("share.cropped")}
                    }
                }
                Svg {
                    icon: if *details.read() { Icon::ChevronDown } else { Icon::ChevronRight },
                    size: 17,
                }
            }
            if *details.read() {
                div { class: "share-options",
                    QualityControls {}
                    div { class: "share-switches",
                        ShareSwitch {
                            label: t("share.pointer").to_owned(),
                            value: video.cursor,
                            onchange: move |v| state.update_settings(|s| s.video.cursor = v),
                        }
                        ShareSwitch {
                            label: t("share.profiles").to_owned(),
                            value: video.remember_profile,
                            onchange: move |v| state.update_settings(|s| s.video.remember_profile = v),
                        }
                        ShareSwitch {
                            label: "Simulcast".to_owned(),
                            hint: t("share.simulcast").to_owned(),
                            value: video.adaptive,
                            onchange: move |v| state.update_settings(|s| s.video.adaptive = v),
                        }
                        button {
                            class: "disclosure crop-toggle",
                            aria_expanded: *crop.read(),
                            onclick: move |_| crop.toggle(),
                            {t("share.crop")}
                            Svg {
                                icon: if *crop.read() { Icon::ChevronDown } else { Icon::ChevronRight },
                                size: 16,
                            }
                        }
                    }
                    if *crop.read() {
                        div { class: "crop-tools",
                            for (i, key) in ["share.left", "share.top", "share.right", "share.bottom"].into_iter().enumerate() {
                                div { class: "crop-control",
                                    span { class: "muted small", {t(key)} }
                                    div { class: "crop-stepper",
                                        button {
                                            aria_label: format!("{} −", t(key)),
                                            onclick: move |_| {
                                                state.update_settings(|s| s.video.crop[i] = s.video.crop[i].saturating_sub(5))
                                            },
                                            "−"
                                        }
                                        span { "{video.crop[i]}%" }
                                        button {
                                            aria_label: format!("{} +", t(key)),
                                            onclick: move |_| state.update_settings(|s| s.video.crop[i] = (s.video.crop[i] + 5).min(45)),
                                            "+"
                                        }
                                    }
                                }
                            }
                            if cropped {
                                button {
                                    class: "text-action",
                                    onclick: move |_| state.update_settings(|s| s.video.crop = [0; 4]),
                                    {t("common.reset")}
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub fn ScreenPicker() -> Element {
    let mut state = use_context::<AppState>();
    let services = use_context::<Services>();
    let sources = use_hook(list_sources);
    // Live thumbnails while the picker is open (dropped with it).
    let previews = use_hook({
        let sources = sources.clone();
        move || Rc::new(SourcePreviews::start(&sources))
    });
    let video = state.settings.read().video.clone();
    let mut starting = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);

    // The picker stays open until the share has started; closing it earlier
    // would cancel the task spawned here.
    let pick = use_callback(move |source: ScreenSource| {
        if *starting.read() {
            return;
        }
        let Some(c) = state.call.cloned() else { return };
        let Some(room) = c.call.borrow().as_ref().map(|vc| vc.room.clone()) else { return };
        let mut video = state.settings.peek().video.clone();
        #[cfg(windows)]
        let app = (source.kind == SourceKind::Window).then(|| sivryn_media::pip::app_name(source.id)).flatten();
        #[cfg(not(windows))]
        let app: Option<String> = None;
        if let Some(app) = app
            && video.remember_profile
        {
            if let Some(old) = state.settings.peek().share_profiles.get(&app) {
                video.screen_resolution = old.screen_resolution;
                video.screen_fps = old.screen_fps;
                video.screen_kbps = old.screen_kbps;
                video.screen_hint = old.screen_hint;
                video.screen_codec = old.screen_codec;
            }
            state.update_settings(|s| {
                s.share_profiles.insert(app, video.clone());
            });
        }
        let limits = video.screen_limits(&c.join.screen_share);
        let engine = services.engine.clone();
        starting.set(true);
        error.set(None);
        let previous = if c.sharing { take_share(state) } else { None };
        let (done, wait) = tokio::sync::oneshot::channel();
        spawn_forever(async move {
            if let Some((share, audio)) = previous {
                if let Some(audio) = audio {
                    audio.stop().await;
                }
                if let Some(share) = share {
                    share.stop().await;
                }
            }
            let _ = done.send(());
        });
        spawn(async move {
            if wait.await.is_err()
                || !state.call.peek().as_ref().is_some_and(|active| Rc::ptr_eq(&active.call, &c.call))
            {
                starting.set(false);
                return;
            }
            let result = ScreenShare::start_with(
                room.clone(),
                &source,
                &limits,
                video.screen_hint,
                video.screen_codec,
                sivryn_media::screen::CaptureOptions {
                    hide_cursor: !video.cursor,
                    crop: video.crop,
                    adaptive: video.adaptive,
                },
            )
            .await;
            match result {
                Ok(share) => {
                    if !state.call.peek().as_ref().is_some_and(|active| Rc::ptr_eq(&active.call, &c.call)) {
                        share.stop().await;
                        starting.set(false);
                        return;
                    }
                    let mut interrupted = share.interrupted.clone();
                    let preview_id = share.preview.track_sid.clone();
                    let preview = share.preview.clone();
                    if video.screen_audio {
                        let target = share.audio_target.filter(|target| match target {
                            LoopbackTarget::Process(pid) => window_process(source.id) == Some(*pid),
                            LoopbackTarget::AllExcept(_) => true,
                        });
                        if let Some(target) = target {
                            match ScreenAudio::start_paused(room, target).await {
                                Ok(audio)
                                    if state
                                        .call
                                        .peek()
                                        .as_ref()
                                        .is_some_and(|active| Rc::ptr_eq(&active.call, &c.call)) =>
                                {
                                    audio.paused.store(false, std::sync::atomic::Ordering::Release);
                                    *c.share_audio.borrow_mut() = Some(audio)
                                }
                                Ok(audio) => {
                                    audio.stop().await;
                                    starting.set(false);
                                    return;
                                }
                                Err(e) => {
                                    if !state
                                        .call
                                        .peek()
                                        .as_ref()
                                        .is_some_and(|active| Rc::ptr_eq(&active.call, &c.call))
                                    {
                                        starting.set(false);
                                        return;
                                    }
                                    state.toast(format!("{}: {e}", t("share.audio_failed")), true);
                                }
                            }
                        }
                    }
                    *c.share.borrow_mut() = Some(share);
                    if let Some(call) = state.call.write().as_mut() {
                        call.feeds.push(preview);
                    }
                    if let Some(call) = state.call.write().as_mut().filter(|active| Rc::ptr_eq(&active.call, &c.call)) {
                        call.sharing = true;
                        let me = call.identity.clone();
                        if let Some(p) = call.participants.iter_mut().find(|p| p.identity == me) {
                            p.sharing = true;
                        }
                    }
                    spawn_forever(async move {
                        if interrupted.wait_for(|v| *v).await.is_ok() {
                            let active = state.call.peek().as_ref().is_some_and(|call| {
                                call.share.borrow().as_ref().is_some_and(|s| s.preview.track_sid == preview_id)
                            });
                            if active {
                                stop_share(state);
                                state.toast(t("share.interrupted"), true);
                            }
                        }
                    });
                    if source.kind == SourceKind::Window {
                        let mut recent = state.recent_shares.write();
                        recent.retain(|(id, _)| *id != source.id);
                        recent.insert(0, (source.id, window_process(source.id)));
                        recent.truncate(2);
                    }
                    engine.play(Sound::ShareStart);
                    starting.set(false);
                    state.modal.set(None);
                }
                Err(e) => {
                    starting.set(false);
                    error.set(Some(match e {
                        sivryn_media::MediaError::NoCommonCodec => t("share.incompatible").to_owned(),
                        _ => e.to_string(),
                    }));
                }
            }
        });
    });

    let choices = sources.clone();
    use_effect(move || {
        let switch = state.switch_source.write().take();
        if let Some(id) = switch
            && let Some(source) = choices.iter().find(|s| s.kind == SourceKind::Window && s.id == id)
        {
            pick.call(source.clone());
        }
    });
    let windows_tab = video.share_windows_tab;
    let kind = if windows_tab { SourceKind::Window } else { SourceKind::Screen };
    let shown: Vec<ScreenSource> = sources.iter().filter(|s| s.kind == kind).cloned().collect();
    let quality_label = video.screen_label();

    rsx! {
        div { class: "overlay", onclick: move |_| state.modal.set(None),
            div { class: "dialog share-dialog", onclick: move |e| e.stop_propagation(),
                div { class: "dialog-header",
                    div{class:"panel-title",Svg{icon:Icon::MonitorUp,size:21}h2 { {t("share.title")} }}
                    IconButton { icon: Icon::X, size: 18, onclick: move |_| state.modal.set(None) }
                }
                div { class: "panel-tabs share-tabs",
                    button { class: if !windows_tab { "panel-tab selected" } else { "panel-tab" },
                        onclick: move |_| state.update_settings(|s| s.video.share_windows_tab = false),
                        Svg { icon: Icon::Monitor, size: 16 }
                        {t("share.screens")}
                    }
                    button { class: if windows_tab { "panel-tab selected" } else { "panel-tab" },
                        onclick: move |_| state.update_settings(|s| s.video.share_windows_tab = true),
                        Svg { icon: Icon::Maximize, size: 16 }
                        {t("share.windows")}
                    }
                }
                // The empty case outside the grid: Blitz counted the empty
                // placeholder as a grid item, which shifted the first row.
                if shown.is_empty() {
                    div { class: "panel-empty",p{{t("share.none")}} }
                } else {
                div { class: "share-grid",
                    for source in shown {
                        {
                            let thumb = previews.frames.get(&source.id).cloned();
                            let s2 = source.clone();
                            rsx! {
                                div {
                                    key: "{source.id}",
                                    class: "share-card",
                                    onclick: move |_| pick.call(s2.clone()),
                                    div { class: "share-thumb",
                                        if let Some(frames) = thumb {
                                            FrameCanvas { frames: Frames(frames) }
                                        }
                                    }
                                    div { class: "share-card-title",
                                        if source.kind == SourceKind::Screen {
                                            Svg { icon: Icon::Monitor, size: 14 }
                                        } else {
                                            Svg { icon: Icon::Maximize, size: 14 }
                                        }
                                        span { class: "source-title", "{source.title}" }
                                    }
                                }
                            }
                        }
                    }
                }
                }
                if windows_tab{span{class:"hint",{t("share.hotkey")}}}
                SharePreferences{}
                if *starting.read() {
                    div { class: "share-status", div { class: "spinner small" } span { "{t(\"share.starting\")} ({quality_label})" } }
                }
                if let Some(err) = error.read().as_ref() {
                    div { class: "form-error", "{err}" }
                }
            }
        }
    }
}

/// Starts or joins the call in a channel (voice channel or DM), optionally
/// with the camera on.
pub fn start(state: AppState, channel: ChannelId, camera: bool) {
    if state.call.peek().as_ref().is_some_and(|c| c.channel == channel) {
        if camera && !state.call.peek().as_ref().is_some_and(|c| c.camera_on) {
            toggle_camera(state);
        }
        return;
    }
    begin(state, channel, super::use_services_engine(), JoinMode::User { camera });
}

/// The call area above a DM's messages: the call itself while connected,
/// otherwise a banner when others are in it.
#[component]
pub fn DmCall(channel: ChannelId) -> Element {
    let state = use_context::<AppState>();
    let in_call = state.call.read().as_ref().is_some_and(|c| c.channel == channel);
    let mut others = use_signal(Vec::<sivryn_client_core::protocol::UserId>::new);
    use_future(move || async move {
        loop {
            if let Some(s) = state.session.cloned()
                && !state.call.peek().as_ref().is_some_and(|c| c.channel == channel)
            {
                let now: Vec<_> = match s.api.channel_voice_state(channel).await {
                    Ok(v) => v.participants.into_iter().map(|p| p.user_id).collect(),
                    Err(_) => Vec::new(),
                };
                if *others.peek() != now {
                    others.set(now);
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    });
    if in_call {
        return rsx! { div { class: "dm-call", CallView { compact: true } } };
    }
    let present = others.read().clone();
    if present.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "dm-call-banner",
            div { class: "join-present",
                for u in present.iter() {
                    Avatar { key: "{u}", name: state.username(*u), id: Some(*u), size: 28 }
                }
            }
            span { {t("call.ongoing")} }
            span { class: "topbar-spacer" }
            button { class: "button primary small", onclick: move |_| start(state, channel, false),
                Svg { icon: Icon::Phone, size: 15 }
                {t("call.join")}
            }
        }
    }
}

/// Rings until the call is answered, declined or 30 seconds have passed.
pub fn ring(mut state: AppState) {
    static RINGING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if RINGING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let engine = super::use_services_engine();
    spawn_forever(async move {
        let started = std::time::Instant::now();
        let first = *state.ringing.peek();
        while state.ringing.peek().is_some() && *state.ringing.peek() == first {
            if started.elapsed() > std::time::Duration::from_secs(30) {
                state.ringing.set(None);
                break;
            }
            engine.play(Sound::Ring);
            tokio::time::sleep(std::time::Duration::from_millis(2200)).await;
        }
        RINGING.store(false, std::sync::atomic::Ordering::SeqCst);
    });
}

#[component]
pub fn IncomingCall() -> Element {
    let mut state = use_context::<AppState>();
    let Some((channel, caller)) = *state.ringing.read() else { return rsx! {} };
    let name = state.username(caller);
    let group = state
        .dm(channel)
        .filter(|d| d.channel.kind == sivryn_client_core::protocol::model::ChannelKind::Group)
        .map(|d| state.dm_title(&d));
    let subtitle = match group {
        Some(group) => format!("{} {group}", t("call.incoming_group")),
        None => t("call.incoming").to_string(),
    };

    rsx! {
        div { class: "incoming-call",
            Avatar { name: name.clone(), id: Some(caller), size: 72 }
            div { class: "incoming-name", "{name}" }
            div { class: "muted small", "{subtitle}" }
            div { class: "incoming-actions",
                IconButton { icon: Icon::PhoneOff, class: "control danger", title: t("call.decline"), onclick: move |_| state.ringing.set(None) }
                IconButton {
                    icon: Icon::Video,
                    class: "control accept",
                    title: t("call.accept_video"),
                    onclick: move |_| {
                        state.ringing.set(None);
                        state.open_channel(channel);
                        start(state, channel, true);
                    },
                }
                IconButton {
                    icon: Icon::Phone,
                    class: "control accept",
                    title: t("call.accept"),
                    onclick: move |_| {
                        state.ringing.set(None);
                        state.open_channel(channel);
                        start(state, channel, false);
                    },
                }
            }
        }
    }
}

/// Milliseconds since the last keyboard or mouse input anywhere.
#[cfg(windows)]
fn idle_ms() -> u64 {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: plain query into a correctly sized struct.
    if unsafe { GetLastInputInfo(&mut info) }.as_bool() {
        // SAFETY: no arguments.
        u64::from(unsafe { GetTickCount() }.wrapping_sub(info.dwTime))
    } else {
        0
    }
}

#[cfg(not(windows))]
fn idle_ms() -> u64 {
    0
}

/// Moves you to the guild's AFK channel after its timeout without input and
/// without speaking.
pub async fn afk_watch(state: AppState) {
    let engine = super::use_services_engine();
    let mut last_spoke = std::time::Instant::now();
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        if engine.transmitting() {
            last_spoke = std::time::Instant::now();
        }
        let Some(channel) = state.call.peek().as_ref().map(|c| c.channel) else { continue };
        let Some(guild) = state.guild_of(channel).and_then(|g| state.guild(g)) else { continue };
        let Some(afk) = guild.afk_channel_id.filter(|afk| *afk != channel) else { continue };
        let timeout = u64::from(guild.afk_timeout_minutes.max(1)) * 60_000;
        if idle_ms() >= timeout && last_spoke.elapsed().as_millis() as u64 >= timeout {
            tracing::info!("idle, moving to the AFK channel");
            begin(state, afk, engine.clone(), JoinMode::Afk);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stream_volume_stays_open_across_the_speaker_boundary() {
        use blitz_dom::Document;
        use blitz_traits::events::{BlitzMouseButtonEvent, MouseEventButton, MouseEventButtons, UiEvent};
        use dioxus_native::DioxusDocument;
        fn view() -> Element {
            let state = super::super::use_app_state(crate::settings::Settings::default);
            use_context_provider(|| state);
            rsx! {
                style{{super::super::STYLE}}
                div{class:"root theme-dark",
                    div{class:"tile screen",div{class:"tile-controls",StreamVolume{identity:"viewer"}}}
                }
            }
        }
        let mut doc = DioxusDocument::new(VirtualDom::new(view), Default::default());
        doc.initial_build();
        doc.viewport_mut().window_size = (1024, 720);
        doc.resolve(0.);
        let speaker = doc.query_selector(".volume-hover .icon-button").unwrap().unwrap();
        let popup = doc.query_selector(".volume-pop").unwrap().unwrap();
        let pos = doc.get_node(speaker).unwrap().absolute_position(16., 0.);
        let mouse = |dy: f32| BlitzMouseButtonEvent {
            x: pos.x,
            y: pos.y + dy,
            button: MouseEventButton::Main,
            buttons: MouseEventButtons::None,
            mods: Default::default(),
        };
        for dy in (-82..=16).rev() {
            doc.handle_ui_event(UiEvent::MouseMove(mouse(dy as f32)));
            while doc.poll(None) {}
            doc.resolve((17 - dy) as f64 / 100.);
            assert!(doc.get_node(popup).unwrap().final_layout.size.height > 0., "popup lost at {dy}");
        }
        // Exercising the real change handler writes settings. Only do that
        // when explicitly running in an isolated integration-test profile.
        if crate::settings::profile().as_deref() == Some("TestDev31") {
            let state = doc.vdom.in_scope(ScopeId::APP, consume_context::<AppState>);
            doc.handle_ui_event(UiEvent::MouseDown(mouse(-82.)));
            while doc.poll(None) {}
            assert!(state.settings.peek().volumes[&screen_volume_key("viewer")] > 1.0);
            doc.vdom.in_scope(ScopeId::APP, super::super::widgets::slider_pointer_up);
        }
    }

    #[tokio::test]
    async fn recovery_survives_a_failed_attempt_and_hangup_invalidates_pending_joins() {
        use blitz_dom::Document;
        use dioxus_native::DioxusDocument;
        use sivryn_client_core::protocol::model::ChannelKind;
        use sivryn_media::{AudioConfig, AudioEngine};
        if std::env::var("SIVRYN_TEST_LIVEKIT").as_deref() != Ok("1") {
            return;
        }
        sivryn_client_core::install_crypto_provider();
        let session = chat::tests::session(&std::env::var("SIVRYN_TEST_INSTANCE").unwrap(), "recover").await;
        let guild = session.api.create_guild("Test", "Chat", "Voice").await.unwrap();
        let channel = guild.channels.iter().find(|c| c.kind == ChannelKind::Voice).unwrap().id;
        fn view() -> Element {
            let state = super::super::use_app_state(crate::settings::Settings::default);
            use_context_provider(|| state);
            rsx! {
                style { {super::super::STYLE} }
                if *state.modal.read()==Some(Modal::CallStats) {super::super::call_stats::Statistics {}}
            }
        }
        let mut doc = DioxusDocument::new(VirtualDom::new(view), Default::default());
        doc.initial_build();
        let mut state = doc.vdom.in_scope(ScopeId::APP, consume_context::<AppState>);
        let engine = AudioEngine::new(AudioConfig { sounds: false, ..Default::default() });
        state.muted.set(true);
        state.guilds.set(vec![guild]);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut unavailable = session.clone();
        unavailable.api = sivryn_client_core::ApiClient::new(&format!("http://{}", listener.local_addr().unwrap()))
            .unwrap()
            .with_token("test".into());
        state.session.set(Some(unavailable));
        doc.vdom.in_scope(ScopeId::APP, || begin(state, channel, engine.clone(), JoinMode::Recover));
        assert!(*state.reconnecting.peek());
        let (seen, mut request) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0; 2048];
            let n = socket.read(&mut buf).await.unwrap();
            socket.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n").await.unwrap();
            seen.send(String::from_utf8_lossy(&buf[..n]).contains("voice/join?reconnect=true")).unwrap();
        });
        tokio::time::timeout(Duration::from_secs(18), async {
            loop {
                while doc.poll(None) {}
                if let Ok(rejoin) = request.try_recv() {
                    assert!(rejoin);
                    state.session.set(Some(session.clone()));
                }
                if state.call.peek().is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("fresh LiveKit connection");
        assert!(!*state.reconnecting.peek());
        assert!(state.call.peek().as_ref().unwrap().participants[0].muted);
        state.modal.set(Some(Modal::CallStats));
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                while doc.poll(None) {}
                if let Some(id) = doc.query_selector(".stat-group.network").unwrap() {
                    let text = doc.get_node(id).unwrap().text_content();
                    assert!(text.contains("Ping") && text.contains(t("stats.encryption")));
                    assert!(doc.query_selector(".network-history").unwrap().is_some());
                    let perf = doc.query_selector(".stat-group.performance").unwrap().unwrap();
                    let perf = doc.get_node(perf).unwrap().text_content();
                    assert!(perf.contains(t("perf.frames")) && perf.contains(t("perf.cache")));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("stats dialog");
        doc.vdom.in_scope(ScopeId::APP, || {
            begin(state, channel, engine.clone(), JoinMode::Recover);
            hang_up(state);
        });
        let until = tokio::time::Instant::now() + Duration::from_millis(1600);
        while tokio::time::Instant::now() < until {
            while doc.poll(None) {}
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(state.call.peek().is_none() && state.connecting.peek().is_none() && !*state.reconnecting.peek());
        assert!(state.modal.peek().is_none());
    }

    #[test]
    fn zoom_goes_in_steps_and_stays_in_the_picture() {
        assert_eq!(step_zoom(1.0, 1.0), 1.5);
        assert_eq!(step_zoom(1.5, 3.0), 2.0);
        assert_eq!(step_zoom(6.0, 1.0), 6.0);
        assert_eq!(step_zoom(2.0, -1.0), 1.5);
        assert_eq!(step_zoom(1.0, -1.0), 1.0);
        // At 2× the shown half can't move past the edges.
        let view = View { native: false, sharpness: 50, zoom: 2.0, centre: (0.95, 0.1) };
        assert_eq!(view.bounds(), ((0.5, 0.0), (1.0, 0.5)));
    }
}
