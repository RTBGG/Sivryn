//! Personal chat markers, transient typing presence and quick navigation.
use super::{
    AppState,
    icons::{Icon, Svg},
    widgets::IconButton,
};
use crate::i18n::t;
use dioxus_native::prelude::dioxus_core::spawn_forever;
use dioxus_native::prelude::*;
use sivryn_client_core::protocol::{ChannelId, MessageId, UserId, model::ChannelKind, permissions::Permissions};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

#[derive(Clone, Default, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(default)]
pub struct Markers {
    pub recent_emoji: Vec<String>,
    pub favorite_emoji: Vec<String>,
    pub saved: Vec<(ChannelId, MessageId)>,
    pub unread: HashMap<ChannelId, MessageId>,
}

pub(super) fn change(mut state: AppState, edit: impl FnOnce(&mut Markers)) {
    let Some(s) = state.session.peek().clone() else { return };
    let mut markers = state.markers.peek().clone();
    edit(&mut markers);
    if let Err(e) = s.store.save_markers(&markers) {
        state.toast(e.to_string(), true);
        return;
    }
    state.markers.set(markers);
}

pub(super) fn bookmark(state: AppState, ch: ChannelId, id: MessageId) {
    change(state, |m| {
        if let Some(i) = m.saved.iter().position(|v| *v == (ch, id)) {
            m.saved.remove(i);
        } else {
            m.saved.insert(0, (ch, id));
        }
    });
}

pub(super) fn mark_unread(state: AppState, ch: ChannelId, id: MessageId) {
    change(state, |m| {
        m.unread.insert(ch, id);
    });
}

pub type Typing = HashMap<(ChannelId, UserId), Instant>;

pub(super) fn received_typing(mut state: AppState, channel: ChannelId, user: UserId, active: bool) {
    if state.me() == Some(user) {
        return;
    }
    let key = (channel, user);
    if !active {
        if state.typing.peek().contains_key(&key) {
            state.typing.write().remove(&key);
        }
        return;
    }
    if state.find_channel(channel).is_none() {
        return;
    }
    let now = Instant::now();
    state.typing.write().insert(key, now);
    spawn_forever(async move {
        tokio::time::sleep(Duration::from_secs(6)).await;
        if state.typing.peek().get(&key) == Some(&now) {
            state.typing.write().remove(&key);
        }
    });
}

pub(super) fn typing(state: AppState, channel: ChannelId, mut last: Signal<Option<Instant>>, active: bool) {
    let Some(s) = state.session.peek().clone() else { return };
    let previous = *last.peek();
    if active && previous.is_some_and(|at| at.elapsed() < Duration::from_secs(3)) || !active && previous.is_none() {
        return;
    }
    last.set(active.then(Instant::now));
    spawn_forever(async move {
        let _ = s.api.typing(channel, active).await;
    });
}

#[component]
pub(super) fn TypingLine(channel: ChannelId) -> Element {
    let state = use_context::<AppState>();
    let mut names = state
        .typing
        .read()
        .keys()
        .filter(|(ch, _)| *ch == channel)
        .map(|(_, user)| state.display_name_in(state.guild_of(channel), *user))
        .collect::<Vec<_>>();
    names.sort();
    let label = match names.len() {
        0 => String::new(),
        1 => format!("{} {}", names[0], t("typing.one")),
        2 | 3 => format!("{} {}", names.join(", "), t("typing.many")),
        _ => t("typing.several").into(),
    };
    rsx! {div{class:"typing-line","{label}"}}
}

fn channels(state: AppState, query: &str) -> Vec<(ChannelId, String, String)> {
    let query = query.trim().trim_start_matches(['#', '@']).to_lowercase();
    let mut items = vec![];
    for guild in state.guilds.read().iter() {
        for c in &guild.channels {
            if state.channel_permissions(c.id).allows(Permissions::VIEW_CHANNEL) {
                items.push((c.id, c.name.clone(), guild.guild.name.clone()));
            }
        }
    }
    for dm in state.dms.read().iter() {
        items.push((dm.channel.id, state.dm_title(dm), t("jump.dm").to_string()));
    }
    items.retain(|(_, n, g)| {
        let text = format!("{n} {g}").to_lowercase();
        query.split_whitespace().all(|word| text.contains(word))
    });
    items.sort_by_key(|(id, name, _)| {
        let name = name.to_lowercase();
        (name != query, !name.starts_with(&query), state.unread_count(*id) == 0, name)
    });
    items.truncate(50);
    items
}

fn jump(mut state: AppState, channel: ChannelId) {
    state.modal.set(None);
    state.open_channel(channel);
    super::chat_view::focus_composer(channel);
}

#[component]
fn Destination(id: ChannelId, name: String, guild: String, selected: bool) -> Element {
    let state = use_context::<AppState>();
    let icon = match state.channel_kind(id) {
        Some(ChannelKind::Voice) => Icon::Volume,
        Some(ChannelKind::Dm) => Icon::Message,
        Some(ChannelKind::Group) => Icon::Users,
        _ => Icon::Hash,
    };
    let unread = state.unread_count(id);
    rsx! {
        button {
            class: if selected { "jump-item selected" } else { "jump-item" },
            onclick: move |_| jump(state, id),
            Svg { icon, size: 18 }
            span { class: "jump-name", "{name}" }
            if unread > 0 {
                span { class: "count-badge", {super::shell::count_label(unread)} }
            }
            span { class: "jump-guild", "{guild}" }
        }
    }
}

#[component]
pub(super) fn Switcher() -> Element {
    let mut state = use_context::<AppState>();
    let mut query = use_signal(String::new);
    let mut index = use_signal(|| 0usize);
    let items = channels(state, &query.read());
    let last = items.len().saturating_sub(1);
    let selected = (*index.read()).min(last);
    let current = items.get(selected).map(|i| i.0);
    rsx! {
        div { class: "overlay", onclick: move |_| state.modal.set(None),
            div {
                class: "dialog switcher",
                onclick: move |e| e.stop_propagation(),
                div { class: "dialog-header",
                    h2 { {t("jump.title")} }
                    IconButton {
                        icon: Icon::X,
                        size: 18,
                        title: t("common.close"),
                        onclick: move |_| state.modal.set(None),
                    }
                }
                input {
                    class: "input",
                    autofocus: "true",
                    aria_label: t("jump.hint"),
                    placeholder: t("jump.hint"),
                    value: "{query}",
                    oninput: move |e| {
                        query.set(e.value());
                        index.set(0);
                    },
                    onkeydown: move |e| match e.key() {
                        Key::ArrowUp => {
                            e.prevent_default();
                            index.set(selected.saturating_sub(1));
                        }
                        Key::ArrowDown => {
                            e.prevent_default();
                            index.set((selected + 1).min(last));
                        }
                        Key::Enter => {
                            if let Some(ch) = current {
                                jump(state, ch)
                            }
                        }
                        _ => {}
                    },
                }
                if items.is_empty() {
                    div { class: "panel-empty",
                        div { class: "panel-empty-icon",
                            Svg { icon: Icon::Search, size: 25 }
                        }
                        h3 { {t("jump.empty")} }
                        p { {t("jump.empty_hint")} }
                    }
                } else {
                    div { class: "jump-list",
                        for (i, (id, name, guild)) in items.into_iter().enumerate().skip(selected.saturating_sub(6)).take(8) {
                            Destination {
                                key: "{id}",
                                id,
                                name,
                                guild,
                                selected: i == selected,
                            }
                        }
                    }
                    div { class: "jump-help",
                        Svg { icon: Icon::ArrowUp, size: 14 }
                        Svg { icon: Icon::ArrowDown, size: 14 }
                        span { {t("jump.choose")} }
                        span { class: "topbar-spacer" }
                        kbd { "Enter" }
                        span { {t("jump.open")} }
                        kbd { "Esc" }
                        span { {t("common.close")} }
                    }
                }
            }
        }
    }
}
