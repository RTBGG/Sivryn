//! Pins contain IDs only. Search runs over the local, encrypted store and
//! folds edits before matching, so superseded text is never indexed.
use dioxus_native::prelude::dioxus_core::spawn_forever;
use dioxus_native::prelude::*;
use sivryn_client_core::protocol::{ChannelId, MessageId, permissions::Permissions};
use std::time::Duration;

use super::{
    AppState, Modal, chat_view,
    icons::{Icon, Svg},
    widgets::IconButton,
};
use crate::{
    i18n::t,
    messages::{ChatMessage, fold},
};

pub(super) fn use_pins(mut state: AppState, channel: ChannelId) {
    use_resource(use_reactive!(|channel| {
        let session = state.session.cloned();
        let _ = *state.connection.read();
        let _ = *state.pin_revision.read();
        async move {
            let Some(s) = session else { return };
            let ids = s.api.pins(channel).await.ok();
            if state.session.peek().as_ref().is_some_and(|active| std::rc::Rc::ptr_eq(&s.store, &active.store)) {
                state.pins.write().insert(channel, ids);
            }
        }
    }));
}

pub(super) fn pinned(state: AppState, channel: ChannelId, id: MessageId) -> bool {
    state.pins.read().get(&channel).and_then(Option::as_ref).is_some_and(|ids| ids.contains(&id))
}

pub(super) fn set_pin(mut state: AppState, channel: ChannelId, id: MessageId, pin: bool) {
    let Some(s) = state.session.peek().clone() else { return };
    spawn_forever(async move {
        let result = s.api.set_pin(channel, id, pin).await;
        if state.session.peek().as_ref().is_some_and(|active| std::rc::Rc::ptr_eq(&s.store, &active.store)) {
            match result {
                Ok(()) => *state.pin_revision.write() += 1,
                Err(e) => state.toast(e.to_string(), true),
            }
        }
    });
}

#[component]
pub(super) fn HistoryButtons(channel: ChannelId) -> Element {
    let mut state = use_context::<AppState>();
    rsx! {
        IconButton {
            icon: Icon::Image,
            size: 18,
            title: t("library.title"),
            onclick: move |_| state.modal.set(Some(Modal::Gallery(channel))),
        }
        IconButton {
            icon: Icon::Pin,
            size: 18,
            title: t("pins.title"),
            onclick: move |_| state.modal.set(Some(Modal::History(channel, true))),
        }
        IconButton {
            icon: Icon::Search,
            size: 18,
            title: t("find.title"),
            onclick: move |_| state.modal.set(Some(Modal::History(channel, false))),
        }
    }
}

type Hit = (ChannelId, MessageId);
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Image,
    Video,
    Media,
    File,
    Link,
    Pins,
}
impl Kind {
    fn matches(self, c: &sivryn_client_core::protocol::model::MessageContent) -> bool {
        match self {
            Self::Image => {
                c.attachments.iter().any(|a| a.mime.starts_with("image/"))
                    || c.embeds.iter().any(|e| e.image_only && e.image.is_some())
                    || crate::klipy::shared(&c.body).is_some()
            }
            Self::Video => c.attachments.iter().any(|a| a.mime.starts_with("video/")),
            Self::Media => Self::Image.matches(c) || Self::Video.matches(c),
            Self::File => !c.attachments.is_empty(),
            Self::Link => links(&c.body).next().is_some(),
            Self::Pins => true,
        }
    }
}

fn links(body: &str) -> impl Iterator<Item = &str> {
    crate::markdown::outside_code(body).into_iter().flat_map(crate::preview::segments).filter_map(|s| match s {
        crate::preview::Segment::Link(link) => Some(link),
        _ => None,
    })
}

#[derive(Default)]
struct Query<'a> {
    words: Vec<&'a str>,
    author: Option<&'a str>,
    room: Option<&'a str>,
    kinds: Vec<Kind>,
    before: Option<chrono::NaiveDate>,
    after: Option<chrono::NaiveDate>,
}
impl<'a> Query<'a> {
    fn parse(text: &'a str) -> Result<Self, String> {
        let mut q = Self::default();
        let invalid = || t("find.invalid").to_owned();
        for token in text.split_whitespace() {
            let Some((key, value)) = token.split_once(':') else {
                q.words.push(token);
                continue;
            };
            match key {
                "von" | "from" => q.author = Some(value.trim_start_matches('@')),
                "in" => q.room = Some(value.trim_start_matches('#')),
                "vor" | "before" => q.before = Some(value.parse().map_err(|_| invalid())?),
                "nach" | "after" => q.after = Some(value.parse().map_err(|_| invalid())?),
                "hat" | "has" => q.kinds.push(match value {
                    "bild" | "image" => Kind::Image,
                    "video" => Kind::Video,
                    "datei" | "file" => Kind::File,
                    "link" => Kind::Link,
                    _ => return Err(invalid()),
                }),
                _ => q.words.push(token),
            }
        }
        if q.author == Some("") || q.room == Some("") {
            return Err(invalid());
        }
        Ok(q)
    }
    fn matches(&self, msg: &ChatMessage, label: impl Fn(crate::mentions::Token) -> String) -> bool {
        let Some(c) = &msg.content else { return false };
        if !self.kinds.iter().all(|kind| kind.matches(c)) {
            return false;
        }
        if self.before.is_some() || self.after.is_some() {
            let Some(day) = chrono::DateTime::from_timestamp_millis(msg.created_at)
                .map(|d| d.with_timezone(&chrono::Local).date_naive())
            else {
                return false;
            };
            if self.before.is_some_and(|end| day >= end) || self.after.is_some_and(|start| day <= start) {
                return false;
            }
        }
        if self.words.is_empty() {
            return true;
        }
        let mut text = crate::mentions::plain(&c.body, label);
        for term in c.poll.iter().chain(c.attachments.iter().map(|a| &a.name)) {
            text.push(' ');
            text.push_str(term);
        }
        let text = text.to_lowercase();
        self.words.iter().all(|word| text.contains(word))
    }
}
async fn search(
    state: AppState,
    channel: ChannelId,
    all: bool,
    query: String,
    limit: usize,
    category: Option<Kind>,
    gallery: bool,
) -> Result<Vec<Hit>, String> {
    let Some(s) = state.session.peek().clone() else { return Ok(vec![]) };
    let query = crate::emoji::expand(&query).to_lowercase();
    let mut terms = Query::parse(&query)?;
    if let Some(kind) = category {
        terms.kinds.push(kind);
    }
    if query.trim().is_empty() && category.is_none() {
        return Ok(vec![]);
    }
    tokio::time::sleep(Duration::from_millis(180)).await;
    let channels = if all || (!gallery && terms.room.is_some()) {
        state
            .guilds
            .peek()
            .iter()
            .flat_map(|g| g.channels.iter().map(|c| c.id))
            .chain(state.dms.peek().iter().map(|dm| dm.channel.id))
            .collect()
    } else {
        vec![channel]
    };
    let mut hits = vec![];
    for channel in channels {
        if !state.channel_permissions(channel).allows(Permissions::VIEW_CHANNEL) {
            continue;
        }
        if terms.room.is_some_and(|room| state.channel_name(channel).to_lowercase() != room) {
            continue;
        }
        let guild = state.guild_of(channel);
        let mut before = None;
        loop {
            // Bound decryption work per turn. A new query or closing the
            // dialog cancels the scoped resource between batches.
            let records = s.store.records_before(channel, 32, before).map_err(|e| e.to_string())?;
            let mut rows = fold(&records);
            rows.sort_by_key(|m| std::cmp::Reverse(m.id.0));
            before = rows.last().map(|m| m.id);
            let short = rows.len() < 32;
            for msg in rows {
                if terms.author.is_some_and(|name| {
                    state.username(msg.author).to_lowercase() != name
                        && state.display_name_in(guild, msg.author).to_lowercase() != name
                }) {
                    continue;
                }
                if terms.matches(&msg, |token| state.mention_label(guild, token)) {
                    hits.push((channel, msg.id));
                    if hits.len() > limit {
                        return Ok(hits);
                    }
                }
            }
            if short {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    Ok(hits)
}

#[component]
pub(super) fn HistoryDialog(
    channel: ChannelId,
    pins: bool,
    #[props(default)] saved: bool,
    #[props(default)] gallery: bool,
) -> Element {
    let mut state = use_context::<AppState>();
    let mut query = use_signal(String::new);
    let mut category = use_signal(|| Kind::Media);
    let mut quick_filter = use_signal(|| None::<Kind>);
    let mut help = use_signal(|| false);
    let tab = *category.read();
    let pins = pins || gallery && tab == Kind::Pins;
    let album = use_hook(super::media::Album::default);
    use_context_provider(|| album.clone());
    let mut all = use_signal(|| false);
    let mut limit = use_signal(|| 40usize);
    let mut focus = use_signal(|| None::<Hit>);
    let result = use_resource(move || {
        let text = query.cloned();
        let all = *all.read();
        let limit = *limit.read();
        let _ = state.messages.read();
        let tab = *category.read();
        let kind = if gallery { (tab != Kind::Pins).then_some(tab) } else { *quick_filter.read() };
        search(state, channel, all, text, limit, kind, gallery)
    });
    let Some(s) = state.session.cloned() else { return rsx! {} };
    let completed = result.read();
    let mut hint = None;
    let mut hits = Vec::new();
    if let Some((ch, id)) = *focus.read() {
        hits.push((ch, id));
    } else if saved {
        hits = state.markers.read().saved.clone();
        if hits.is_empty() {
            hint = Some(t("saved.none"));
        }
    } else if pins {
        match state.pins.read().get(&channel) {
            None => hint = Some("…"),
            Some(None) => hint = Some(t("pins.error")),
            Some(Some(ids)) if ids.is_empty() => hint = Some(t("pins.none")),
            Some(Some(ids)) => hits.extend(ids.iter().map(|id| (channel, *id))),
        }
    } else if !gallery && quick_filter.read().is_none() && query.read().trim().is_empty() {
        hint = Some(t("find.hint"));
    } else if result.pending() {
        hint = Some("…");
    } else {
        match completed.as_ref() {
            Some(Ok(found)) if found.is_empty() => hint = Some(t("find.none")),
            Some(Ok(found)) => hits = found.clone(),
            Some(Err(_)) => hint = Some(t("find.invalid")),
            _ => hint = Some(t("find.missing")),
        }
    }
    let more = !pins && hits.len() > *limit.read();
    if more {
        hits.truncate(*limit.read());
    }
    let mut rows = vec![];
    for (ch, id) in hits {
        if state.find_channel(ch).is_none() || !state.channel_permissions(ch).allows(Permissions::VIEW_CHANNEL) {
            continue;
        }
        let messages = s.store.context(ch, id, if focus.read().is_some() { 4 } else { 0 }).unwrap_or_default();
        if messages.iter().any(|m| m.id == id) {
            rows.extend(messages.into_iter().map(|m| (ch, m.id, Some(m))));
        } else {
            rows.push((ch, id, None));
        }
    }
    let mut previous = None;
    let mut months = std::collections::HashMap::new();
    let mut images = Vec::new();
    for (_, id, msg) in &rows {
        let Some(msg) = msg else { continue };
        if let Some(c) = &msg.content {
            images.extend(super::media::album_images(c));
        }
        if gallery
            && focus.read().is_none()
            && let Some(date) = chrono::DateTime::from_timestamp_millis(msg.created_at)
        {
            let month = date.with_timezone(&chrono::Local).format("%m / %Y").to_string();
            if previous.as_ref() != Some(&month) {
                months.insert(*id, month.clone());
                previous = Some(month);
            }
        }
    }
    *album.0.borrow_mut() = images;
    let icon = if gallery {
        Icon::Image
    } else if pins {
        Icon::Pin
    } else if saved {
        Icon::Bookmark
    } else {
        Icon::Search
    };
    let heading = if gallery {
        t("library.title")
    } else if pins {
        t("pins.title")
    } else if saved {
        t("saved.title")
    } else {
        t("find.title")
    };
    rsx! {
        div {
            class: "overlay drawer-overlay",
            onclick: move |_| state.modal.set(None),
            div {
                class: if gallery { "dialog history-dialog gallery-drawer" } else { "dialog history-dialog" },
                onclick: move |e| e.stop_propagation(),
                div { class: "dialog-header",
                    div { class: "panel-title",
                        Svg { icon, size: 21 }
                        h2 { {heading} }
                    }
                    IconButton {
                        icon: Icon::X,
                        size: 18,
                        title: t("common.close"),
                        onclick: move |_| state.modal.set(None),
                    }
                }
                if gallery && focus.read().is_none() {
                    div { class: "panel-tabs gallery-tabs",
                        for (k, name) in [
                            (Kind::Media, "library.media"),
                            (Kind::File, "library.files"),
                            (Kind::Link, "library.links"),
                            (Kind::Pins, "pins.pinned"),
                        ]
                        {
                            button {
                                class: if tab == k { "panel-tab selected" } else { "panel-tab" },
                                aria_pressed: tab == k,
                                onclick: move |_| {
                                    category.set(k);
                                    limit.set(40);
                                    query.set(String::new());
                                },
                                {t(name)}
                            }
                        }
                    }
                }
                if focus.read().is_some() {
                    button {
                        class: "text-action",
                        onclick: move |_| focus.set(None),
                        {t("find.back")}
                    }
                } else if !pins && !saved {
                    div { class: "picker-search history-search",
                        Svg { icon: Icon::Search, size: 16 }
                        input {
                            autofocus: !gallery,
                            aria_label: if gallery { t("library.filter") } else { t("find.title") },
                            placeholder: if gallery { t("library.filter") } else { t("find.title") },
                            value: "{query}",
                            oninput: move |e| {
                                query.set(e.value());
                                limit.set(40);
                            },
                        }
                        if !gallery {
                            button {
                                class: if *all.read() { "scope-button selected" } else { "scope-button" },
                                "data-tooltip": t("find.scope"),
                                aria_pressed: *all.read(),
                                onclick: move |_| {
                                    all.toggle();
                                    limit.set(40);
                                },
                                Svg { icon: Icon::Filter, size: 14 }
                                if *all.read() {
                                    {t("find.all")}
                                } else {
                                    {t("inbox.channel")}
                                }
                            }
                        }
                    }
                }
                if !gallery && !pins && !saved && focus.read().is_none() {
                    div { class: "search-filters",
                        for (kind, label, symbol) in [
                            (Kind::Image, "find.images", Icon::Image),
                            (Kind::Video, "find.videos", Icon::Video),
                            (Kind::File, "library.files", Icon::File),
                            (Kind::Link, "library.links", Icon::Link),
                        ]
                        {
                            button {
                                class: if *quick_filter.read() == Some(kind) { "small-tab selected" } else { "small-tab" },
                                aria_pressed: *quick_filter.read() == Some(kind),
                                onclick: move |_| {
                                    let selected = *quick_filter.peek();
                                    quick_filter.set((selected != Some(kind)).then_some(kind));
                                    limit.set(40);
                                },
                                Svg { icon: symbol, size: 15 }
                                {t(label)}
                            }
                        }
                        span { class: "topbar-spacer" }
                        IconButton {
                            icon: Icon::Info,
                            size: 17,
                            title: t("find.filters"),
                            class: if help() { "active" } else { "" },
                            onclick: move |_| help.toggle(),
                        }
                    }
                    if help() {
                        span { class: "hint search-syntax", {t("find.syntax")} }
                    }
                }
                if let Some(hint) = hint {
                    div { class: "panel-empty",
                        if hint == "…" {
                            div { class: "spinner" }
                        } else {
                            div { class: "panel-empty-icon",
                                Svg { icon, size: 28 }
                            }
                            p { "{hint}" }
                        }
                    }
                }
                div { class: "history-list",
                    for (ch, id, msg) in rows {
                        div {
                            key: "{ch}-{id}",
                            class: if *focus.read() == Some((ch, id)) { "history-hit selected" } else { "history-hit" },
                            if let Some(month) = months.get(&id) {
                                div { class: "gallery-month", "{month}" }
                            }
                            if pins && pinned(state, ch, id) && msg.as_ref().is_none_or(|m| m.content.is_none()) {
                                OlderPin { channel: ch, id }
                            } else if let Some(msg) = msg {
                                div { class: "history-author",
                                    {state.display_name_in(state.guild_of(ch), msg.author)}
                                    span { class: "muted",
                                        "  ·  {state.channel_name(ch)}  ·  {chat_view::day_label(msg.created_at)} {chat_view::time_label(msg.created_at)}"
                                    }
                                }
                                if gallery && focus.read().is_none() && !pins {
                                    if let Some(c) = msg.content.as_ref() {
                                        if tab == Kind::File {
                                            for a in &c.attachments {
                                                super::media::FileAttachment {
                                                    key: "{a.file_id}",
                                                    attachment: a.clone(),
                                                }
                                            }
                                        } else if tab == Kind::Link {
                                            for link in links(&c.body) {
                                                {
                                                    let url = link.to_string();
                                                    rsx! {
                                                        div { class: "link", onclick: move |_| crate::files::open_link(&url), "{link}" }
                                                    }
                                                }
                                            }
                                        } else {
                                            div { class: "gallery-grid",
                                                for a in super::media::album_images(c) {
                                                    super::media::ImageAttachment {
                                                        key: "{a.file_id}",
                                                        attachment: a,
                                                    }
                                                }
                                            }
                                            for a in c.attachments.iter().filter(|a| a.mime.starts_with("video/")) {
                                                super::media::VideoAttachment {
                                                    key: "{a.file_id}",
                                                    attachment: a.clone(),
                                                }
                                            }
                                            if let Some(slug) = crate::klipy::shared(&c.body) {
                                                super::gifs::SharedGif {
                                                    key: "{id}-{slug}-{state.settings.read().auto_load_klipy}",
                                                    slug: slug.to_string(),
                                                    automatic: state.settings.read().auto_load_klipy,
                                                    onready: move |_| {},
                                                }
                                            }
                                        }
                                    }
                                } else {
                                    chat_view::MessageBody { channel: ch, msg }
                                }
                            } else {
                                p { class: "muted", {t("find.missing")} }
                            }
                            div { class: "history-actions",
                                if focus.read().is_none() {
                                    button {
                                        class: "text-action",
                                        onclick: move |_| super::inbox::go(state, ch, id),
                                        {t("library.goto")}
                                        Svg { icon: Icon::ArrowRight, size: 14 }
                                    }
                                    button {
                                        class: "button ghost",
                                        onclick: move |_| focus.set(Some((ch, id))),
                                        {t("find.context")}
                                    }
                                }
                                span { class: "topbar-spacer" }
                                if state.markers.read().saved.contains(&(ch, id)) {
                                    IconButton {
                                        icon: Icon::Bookmark,
                                        class: "active",
                                        size: 16,
                                        title: t("saved.remove"),
                                        onclick: move |_| super::comfort::bookmark(state, ch, id),
                                    }
                                } else if !saved {
                                    IconButton {
                                        icon: Icon::Bookmark,
                                        size: 16,
                                        title: t("saved.add"),
                                        onclick: move |_| super::comfort::bookmark(state, ch, id),
                                    }
                                }
                                if ch == channel
                                    && (state.channel_kind(ch).is_some_and(|k| k.is_private())
                                        || state.channel_permissions(ch).allows(Permissions::MANAGE_MESSAGES))
                                {
                                    if pinned(state, ch, id) {
                                        IconButton {
                                            icon: Icon::Pin,
                                            class: "active",
                                            size: 16,
                                            title: t("pins.unpin"),
                                            onclick: move |_| set_pin(state, ch, id, false),
                                        }
                                    } else if !pins {
                                        IconButton {
                                            icon: Icon::Pin,
                                            size: 16,
                                            title: t("pins.pin"),
                                            onclick: move |_| set_pin(state, ch, id, true),
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if more {
                        button {
                            class: "button ghost",
                            onclick: move |_| limit += 40,
                            {t("find.more")}
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn OlderPin(channel: ChannelId, id: MessageId) -> Element {
    let state = use_context::<AppState>();
    let result = use_resource(use_reactive!(|channel, id| async move {
        let session = state.session.peek().clone()?;
        crate::chat::older_pin(&session, channel, id).await
    }));
    match result.read().as_ref() {
        Some(Some(msg)) => rsx! {
            div{class:"history-author",
                {state.display_name_in(state.guild_of(channel),msg.author)}
                span{class:"muted","  ·  {chat_view::day_label(msg.created_at)} {chat_view::time_label(msg.created_at)}"}
            }
            chat_view::MessageBody{channel,msg:msg.clone()}
        },
        Some(None) => rsx! {p{class:"muted",{t("find.missing")}}},
        None => rsx! {p{class:"muted","…"}},
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sivryn_client_core::protocol::{UserId, model::MessageContent};

    #[test]
    fn filter_ten_thousand_rows_with_reactions_and_gif_links() {
        let q = Query::parse("von:@alice in:#lobby hat:bild hat:link vor:2026-01-03 nach:2025-12-30 morning").unwrap();
        assert_eq!((q.author, q.room), (Some("alice"), Some("lobby")));
        for invalid in ["von:", "in:#", "hat:nichts", "nach:2025-02-29", "before:today"] {
            assert!(Query::parse(invalid).is_err());
        }
        let author = UserId::new();
        let mut count = 0;
        for i in 0..10_000 {
            let msg = ChatMessage {
                id: MessageId::new(),
                author,
                created_at: 1767268800000,
                edited: false,
                leaving: false,
                arrived: None,
                local_id: None,
                reactions: vec![("🙂".to_owned(), vec![author])],
                content: Some(MessageContent {
                    body: if i % 3 == 0 {
                        "https://klipy.com/gifs/good-morning-morning-104--k6YGvbOs0"
                    } else {
                        "morning https://example.test"
                    }
                    .to_owned(),
                    ..Default::default()
                }),
            };
            count += usize::from(q.matches(&msg, |_| String::new()));
        }
        assert_eq!(count, 3334);
    }
}
