use super::{AppState, CallState, Focus, Modal, fullscreen::FullView, icons::Icon, widgets::IconButton};
use crate::i18n::t;
use dioxus_native::prelude::*;
use sivryn_media::{
    TrackSource, VideoFeed,
    video::{Demand, Receive, Viewport},
};

pub(super) fn mode(state: AppState, sid: &str) -> Receive {
    state
        .call
        .read()
        .as_ref()
        .and_then(|c| {
            let f = c.feeds.iter().find(|f| f.track_sid == sid)?;
            c.receive.get(&f.participant).copied()
        })
        .unwrap_or_default()
}

pub(super) fn label(mode: Receive) -> &'static str {
    match mode {
        Receive::Auto => t("rx.auto"),
        Receive::Original => t("rx.original"),
        Receive::P1080 => "1080p",
        Receive::P720 => "720p",
        Receive::Audio => t("rx.audio"),
        Receive::Paused => t("rx.pause"),
    }
}

#[component]
pub(super) fn Controls(sid: String) -> Element {
    let mut state = use_context::<AppState>();
    let active = state.popout.read().as_ref() == Some(&sid);
    let select = sid.clone();
    let visible = !matches!(mode(state, &sid), Receive::Audio | Receive::Paused);
    rsx! {
        IconButton{icon:Icon::Settings,size:17,title:t("rx.title"),onclick:move|e:MouseEvent|{
            e.stop_propagation();
            state.receive_sid.set(select.clone());
            state.modal.set(Some(Modal::Receive));
        }}
        if cfg!(windows)&&visible {
            IconButton{icon:Icon::External,size:17,class:if active{"active"}else{""},title:t("pip.open"),onclick:move|e:MouseEvent|{
                e.stop_propagation();
                state.popout.set((!active).then(||sid.clone()));
            }}
        }
    }
}

#[component]
pub(super) fn ReceiveDialog() -> Element {
    let mut state = use_context::<AppState>();
    let current = mode(state, &state.receive_sid.read());
    rsx! {
        div{class:"overlay",onclick:move |_|state.modal.set(None),
            div{class:"dialog",onclick:move|e:MouseEvent|e.stop_propagation(),
                div{class:"dialog-header",h2{{t("rx.title")}} IconButton{icon:Icon::X,onclick:move |_|state.modal.set(None)}}
                for option in [Receive::Auto,Receive::Original,Receive::P1080,Receive::P720,Receive::Audio,Receive::Paused]{
                    button{class:if current==option{"button primary"}else{"button ghost"},onclick:move |_|{
                        let sid=state.receive_sid.peek().clone();
                        if let Some(c)=state.call.write().as_mut() && let Some(f)=c.feeds.iter().find(|f| f.track_sid==sid){
                            c.receive.insert(f.participant.clone(),option);
                        }
                        state.modal.set(None);
                    },{label(option)}}
                }
                p{class:"muted",{t("rx.help")}}
                if cfg!(windows){p{class:"muted",{t("pip.help")}}}
            }
        }
    }
}

fn focused(f: &VideoFeed, focus: &Focus) -> bool {
    match focus {
        Focus::User(id) => f.source == TrackSource::Camera && f.participant == *id,
        Focus::Screen(sid) => f.track_sid == *sid,
    }
}

fn viewport(
    c: &CallState,
    feed: &VideoFeed,
    focus: Option<&Focus>,
    full: Option<&FullView>,
    visible: bool,
    player: Option<&str>,
) -> Viewport {
    let sid = &feed.track_sid;
    if player == Some(sid) {
        return Viewport::Large;
    }
    if !visible {
        return Viewport::Hidden;
    }
    if let Some(full) = full {
        return if matches!(full,FullView::Feed(id) if sid==id) { Viewport::Large } else { Viewport::Hidden };
    }
    match focus {
        Some(f) if focused(feed, f) => Viewport::Large,
        Some(_) if c.strip_hidden => Viewport::Hidden,
        None if c.feeds.len() <= 1 => Viewport::Large,
        _ => Viewport::Tile,
    }
}

#[cfg(windows)]
#[derive(Default)]
struct Player {
    active: Option<(String, sivryn_media::pip::Player)>,
    automatic: bool,
    away: bool,
}

#[cfg(windows)]
impl Player {
    fn sync(&mut self, mut state: AppState, c: &CallState, focus: Option<&Focus>, away: bool) {
        let enabled = state.settings.peek().video.auto_pip;
        let eligible = |f: &&VideoFeed| {
            f.source == TrackSource::Screenshare
                && f.participant != c.identity
                && !matches!(c.receive.get(&f.participant), Some(Receive::Audio | Receive::Paused))
        };
        if self.automatic && (!away || !enabled) {
            self.automatic = false;
            state.popout.set(None);
        }
        if enabled
            && away
            && !self.away
            && state.popout.peek().is_none()
            && let Some(feed) = c.feeds.iter().filter(eligible).max_by_key(|f| focus.is_some_and(|x| focused(f, x)))
        {
            self.automatic = true;
            state.popout.set(Some(feed.track_sid.clone()));
        }
        self.away = away;
        let sid = state.popout.peek().clone();
        let Some(feed) = c.feeds.iter().filter(eligible).find(|f| Some(&f.track_sid) == sid.as_ref()) else {
            self.active = None;
            self.automatic = false;
            if sid.is_some() {
                state.popout.set(None)
            }
            return;
        };
        let key = sivryn_media::screen_volume_key(&feed.participant);
        let volume = {
            let s = state.settings.peek();
            if s.muted_users.contains(&key) {
                0
            } else {
                (s.volumes.get(&key).copied().unwrap_or(1.) * 100.).round() as i32
            }
        };
        if let Some((id, window)) = &self.active
            && id == &feed.track_sid
        {
            if window.closed() {
                self.active = None;
                state.popout.set(None);
            } else if let Some(change) = window.volume(volume) {
                state.update_settings(|s| {
                    s.muted_users.remove(&key);
                    s.volumes.insert(key, change as f32 / 100.);
                });
            }
        } else {
            self.active = sivryn_media::pip::Player::open(feed, volume).ok().map(|w| (feed.track_sid.clone(), w));
            if self.active.is_none() {
                state.popout.set(None)
            }
        }
    }
}

#[component]
pub(super) fn StreamManager() -> Element {
    let mut state = use_context::<AppState>();
    use_future(move || async move {
        #[cfg(windows)]
        let mut player = Player::default();
        let mut generation = *state.voice_generation.peek();
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            if generation != *state.voice_generation.peek() || state.call.peek().is_none() {
                generation = *state.voice_generation.peek();
                #[cfg(windows)]
                {
                    player = Player::default();
                }
                if state.popout.peek().is_some() {
                    state.popout.set(None)
                }
            }
            let call = state.call.peek();
            let Some(c) = call.as_ref() else { continue };
            let focus = super::call::stage_focus(c);
            let away = *state.channel.peek() != Some(c.channel);
            #[cfg(windows)]
            player.sync(state, c, focus.as_ref(), away);
            let visible = !away
                && !crate::window::minimized()
                && state.settings_page.peek().is_none()
                && state.viewer.peek().is_none();
            let room = c.call.borrow().as_ref().map(|vc| vc.room.clone());
            for feed in &c.feeds {
                let view = viewport(
                    c,
                    feed,
                    focus.as_ref(),
                    state.full_view.peek().as_ref(),
                    visible,
                    state.popout.peek().as_deref(),
                );
                // Republish on a quality/codec change can replace the track ID while
                // the viewer's choice still applies to the same person's screen.
                let mode = if feed.source == TrackSource::Screenshare {
                    c.receive.get(&feed.participant).copied().unwrap_or_default()
                } else {
                    Receive::Auto
                };
                let demand = Demand { mode, view };
                if let Some(room) = &room
                    && feed.participant != c.identity
                {
                    sivryn_media::video::apply_demand(room, feed, demand);
                } else {
                    feed.set_demand(demand)
                }
            }
        }
    });
    rsx! {}
}
