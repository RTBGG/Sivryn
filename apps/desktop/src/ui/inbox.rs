//! Local, permission-scoped inbox and sliding chat viewport.
use super::{
    AppState,
    icons::{Icon, Svg},
    widgets::{Avatar, IconButton},
};
use crate::{
    chat::HISTORY_PAGE,
    i18n::t,
    messages::{ChatMessage, Record, fold},
};
use dioxus_native::prelude::*;
use sivryn_client_core::protocol::{ChannelId, MessageId, UserId, model::MessageKind, permissions::Permissions};
use std::collections::HashSet;
use tokio::sync::watch;

#[derive(Clone, Copy, Default)]
pub struct Position {
    end: Option<MessageId>,
    y: Option<f32>,
}

pub fn remember_unread(mut state: AppState, ch: ChannelId) {
    if state.unread_count(ch) == 0 {
        return;
    }
    let id = state
        .markers
        .peek()
        .unread
        .get(&ch)
        .copied()
        .or_else(|| state.session.peek().as_ref()?.store.first_after(ch, state.acked.peek().get(&ch).copied()));
    if let Some(id) = id {
        state.first_unread.write().insert(ch, id);
    }
}

fn visible(state: AppState, ch: ChannelId) -> bool {
    state.find_channel(ch).is_some() && state.channel_permissions(ch).allows(Permissions::VIEW_CHANNEL)
}

pub fn go(mut state: AppState, ch: ChannelId, id: MessageId) {
    if !visible(state, ch) {
        return;
    }
    state.jump.set(Some((ch, id)));
    state.modal.set(None);
    state.open_channel(ch);
    if state.find_channel(ch).is_some_and(|c| c.kind == sivryn_client_core::protocol::model::ChannelKind::Voice) {
        state.voice_chat.set(true);
    }
}

fn range(len: usize, end: Option<usize>) -> std::ops::Range<usize> {
    let end = end.unwrap_or(len).clamp(HISTORY_PAGE.min(len), len);
    end.saturating_sub(HISTORY_PAGE)..end
}

fn older(mut state: AppState, ch: ChannelId, amount: usize) -> usize {
    let Some(s) = state.session.peek().clone() else { return 0 };
    let before = state.messages.peek().get(&ch).and_then(|v| v.first()).map(|m| m.id);
    let Ok(batch) = s.store.records_before(ch, amount, before) else { return 0 };
    let mut rows = fold(&batch);
    let n = rows.len();
    if n > 0 {
        state.messages.write().entry(ch).or_default().splice(0..0, rows.drain(..));
    }
    n
}

pub struct Window {
    pub range: std::ops::Range<usize>,
    pub restore: Option<f32>,
    pub follow: bool,
    pub watch: String,
    pub target: Signal<String>,
    pub below: bool,
}

pub fn use_window(mut state: AppState, ch: ChannelId) -> Window {
    let id = format!("chat-{ch}");
    let mut target = use_signal(String::new);
    let watch_id = id.clone();
    let rx = use_hook(move || {
        let (tx, rx) = watch::channel((0., 0.));
        blitz_dom::watch_scroll(watch_id, move |y, _, max| {
            tx.send_replace((y, max));
        });
        rx
    });
    use_drop(move || blitz_dom::unwatch_scroll(&format!("chat-{ch}")));
    use_future(move || {
        let mut rx = rx.clone();
        async move {
            while rx.changed().await.is_ok() {
                let (y, max) = *rx.borrow_and_update();
                let mut pos = state.positions.peek().get(&ch).copied().unwrap_or_default();
                if y < 140. {
                    // Avoid reading and decrypting another page while scrolling
                    // back through a window already present in memory.
                    let near_start = state.messages.peek().get(&ch).is_some_and(|rows| {
                        let end = pos.end.and_then(|m| rows.iter().position(|v| v.id == m)).map(|i| i + 1);
                        range(rows.len(), end).start < 64
                    });
                    if near_start {
                        older(state, ch, 64);
                    }
                }
                let data = state.messages.peek();
                let Some(rows) = data.get(&ch) else { continue };
                let old = range(rows.len(), pos.end.and_then(|m| rows.iter().position(|v| v.id == m)).map(|i| i + 1));
                let next = if y < 140. && old.start > 0 {
                    old.end.saturating_sub(64).max(HISTORY_PAGE)
                } else if max - y < 140. {
                    (old.end + 64).min(rows.len())
                } else {
                    old.end
                };
                pos.end = if next < rows.len() { Some(rows[next - 1].id) } else { None };
                pos.y = (pos.end.is_some() || max - y > 2.).then_some(y);
                drop(data);
                state.positions.write().insert(ch, pos);
                if old.end != next {
                    tokio::time::sleep(std::time::Duration::from_millis(45)).await;
                }
            }
        }
    });
    use_effect(move || {
        let Some((channel, id)) = *state.jump.read() else { return };
        if channel != ch {
            return;
        }
        state.jump.set(None);
        spawn(async move {
            // Read in bounded chunks and yield to the UI on long jumps.
            loop {
                let found = state.messages.peek().get(&ch).and_then(|v| v.iter().position(|m| m.id == id));
                if let Some(i) = found {
                    let end =
                        state.messages.peek()[&ch].get((i + HISTORY_PAGE / 2).max(HISTORY_PAGE - 1)).map(|m| m.id);
                    state.positions.write().insert(ch, Position { end, y: Some(0.) });
                    target.set(id.to_string());
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    if *target.peek() == id.to_string() {
                        target.set(String::new());
                    }
                    break;
                }
                if older(state, ch, 100) == 0 {
                    state.toast(t("inbox.missing"), true);
                    break;
                }
                tokio::task::yield_now().await;
            }
        });
    });
    // Keep the exact offset for remounts without rendering the entire chat
    // for every pixel of native scrolling.
    let viewport = use_memo(move || {
        let p = state.positions.read().get(&ch).copied().unwrap_or_default();
        (p.end, p.y.is_some())
    });
    let (last, scrolled) = viewport();
    let data = state.messages.read();
    let rows = data.get(&ch).map(Vec::as_slice).unwrap_or_default();
    let end = last.and_then(|m| rows.iter().position(|v| v.id == m)).map(|i| i + 1);
    Window {
        range: range(rows.len(), end),
        restore: state.positions.peek().get(&ch).and_then(|p| p.y),
        follow: end.is_none(),
        watch: id,
        target,
        below: scrolled || end.is_some(),
    }
}

pub fn latest(mut state: AppState, ch: ChannelId, mut target: Signal<String>) {
    state.positions.write().remove(&ch);
    state.first_unread.write().remove(&ch);
    target.set("end".into());
    spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        if *target.peek() == "end" {
            target.set(String::new());
        }
    });
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Section {
    Unread,
    Mentions,
    Replies,
    Reactions,
    Saved,
}
impl Section {
    const ALL: [Self; 5] = [Self::Unread, Self::Mentions, Self::Replies, Self::Reactions, Self::Saved];

    fn label(self) -> &'static str {
        t(match self {
            Self::Unread => "inbox.unread",
            Self::Mentions => "inbox.mentions",
            Self::Replies => "inbox.replies",
            Self::Reactions => "inbox.reactions",
            Self::Saved => "inbox.saved",
        })
    }

    fn empty(self) -> (Icon, &'static str, &'static str) {
        match self {
            Self::Unread => (Icon::InboxRead, "inbox.all_read", "inbox.unread_hint"),
            Self::Mentions => (Icon::AtSign, "inbox.no_mentions", "inbox.mentions_hint"),
            Self::Replies => (Icon::Reply, "inbox.no_replies", "inbox.replies_hint"),
            Self::Reactions => (Icon::Smile, "inbox.no_reactions", "inbox.reactions_hint"),
            Self::Saved => (Icon::Bookmark, "inbox.no_saved", "inbox.saved_hint"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Scope {
    Everywhere,
    Server,
    Direct,
    Chat,
}

impl Scope {
    fn label(self) -> &'static str {
        t(match self {
            Self::Everywhere => "inbox.everywhere",
            Self::Server => "inbox.here",
            Self::Direct => "home.direct_messages",
            Self::Chat => "inbox.channel",
        })
    }
}

/// A DM can be open while the last guild is still selected. Filter by
/// the actual workspace, and never include inaccessible channels.
fn channels(state: AppState, scope: Scope) -> Vec<ChannelId> {
    let guild = *state.guild.read();
    let current = *state.channel.read();
    let mut list = Vec::new();
    if scope != Scope::Direct {
        for g in state.guilds.read().iter() {
            if scope == Scope::Server && Some(g.guild.id) != guild {
                continue;
            }
            list.extend(
                g.channels
                    .iter()
                    .filter(|ch| {
                        g.channel_permissions
                            .get(&ch.id)
                            .copied()
                            .unwrap_or(g.permissions)
                            .allows(Permissions::VIEW_CHANNEL)
                    })
                    .map(|ch| ch.id),
            );
        }
    }
    if scope != Scope::Server {
        list.extend(state.dms.read().iter().map(|d| d.channel.id));
    }
    if scope == Scope::Chat {
        list.retain(|ch| Some(*ch) == current);
    }
    list
}

fn unread(state: AppState, scope: Scope) -> u32 {
    channels(state, scope).into_iter().map(|ch| state.unread_count(ch)).sum()
}

#[component]
pub(super) fn InboxButton() -> Element {
    let mut state = use_context::<AppState>();
    let count = unread(state, Scope::Everywhere);
    let active = *state.modal.read() == Some(super::Modal::Inbox);
    rsx! {
        span { class: "inbox-divider" }
        button {
            class: if active { "icon-button inbox-button active" } else { "icon-button inbox-button" },
            "data-tooltip": t("inbox.title"),
            aria_label: t("inbox.title"),
            aria_expanded: active,
            onclick: move |_| {
                state.picker.set(None);
                state.modal.set((!active).then_some(super::Modal::Inbox));
            },
            Svg { icon: Icon::Inbox, size: 21 }
            if count > 0 {
                span { class: "inbox-badge", {super::shell::count_label(count)} }
            }
        }
    }
}

#[derive(PartialEq, Clone)]
struct Entry {
    time: i64,
    channel: ChannelId,
    // A channel can have unread messages before this device has synced them.
    message: Option<MessageId>,
    author: Option<UserId>,
    reaction: Option<String>,
    preview: String,
}

impl Entry {
    fn message(state: AppState, channel: ChannelId, msg: &ChatMessage) -> Self {
        Self {
            channel,
            message: Some(msg.id),
            author: Some(msg.author),
            time: msg.created_at,
            preview: super::chat_view::excerpt_in(state, channel, msg),
            reaction: None,
        }
    }
}

// Attribute the event to the latest other person whose reaction is still
// active. A later removal is already reflected in the folded message.
fn latest_reaction(records: &[Record], msg: &ChatMessage, me: UserId) -> Option<(UserId, i64, String)> {
    if msg.author != me || msg.reactions.is_empty() {
        return None;
    }
    let (record, emoji) = records
        .iter()
        .filter_map(|record| {
            if record.kind != MessageKind::Reaction || record.author == me || record.target != Some(msg.id) {
                return None;
            }
            let r = record.content.as_ref()?.reaction.as_ref()?;
            (!r.remove
                && msg.reactions.iter().any(|(emoji, users)| *emoji == r.emoji && users.contains(&record.author)))
            .then_some((record, &r.emoji))
        })
        .max_by_key(|(r, _)| r.id)?;
    Some((record.author, record.created_at, emoji.clone()))
}

#[derive(Default)]
struct Feed {
    entries: Vec<Entry>,
    incomplete: bool,
}

async fn entries(state: AppState, list: Vec<ChannelId>, section: Section) -> Feed {
    let Some(s) = state.session.peek().clone() else { return Feed::default() };
    let me = s.user.id;
    let mention = crate::mentions::Token::User(me).encode();
    let mut result = Feed::default();
    if section == Section::Saved {
        // Fetch only bookmarked IDs and their edits, even in very long chats.
        let allowed: HashSet<_> = list.into_iter().collect();
        let saved = state.markers.peek().saved.clone();
        for (index, (ch, id)) in saved.into_iter().enumerate() {
            if index > 0 && index % 48 == 0 {
                tokio::task::yield_now().await;
            }
            if !allowed.contains(&ch) {
                continue;
            }
            match s.store.context(ch, id, 0) {
                Ok(messages) => {
                    if let Some(msg) = messages.first() {
                        result.entries.push(Entry::message(state, ch, msg));
                    }
                }
                Err(_) => result.incomplete = true,
            }
        }
        // Keep bookmark order, as in the detailed saved-messages view.
        return result;
    }
    for ch in list {
        let unread_count = state.unread_count(ch) as usize;
        if section == Section::Unread && unread_count == 0 {
            continue;
        }
        let marker = state.markers.peek().unread.get(&ch).copied();
        let ack = state.acked.peek().get(&ch).copied();
        let mut before = None;
        let start = result.entries.len();
        // A newly synced device may know the count without having the old
        // read position. Do not present its entire local archive as unread.
        let by_count = section == Section::Unread && marker.is_none() && ack.is_none();
        'pages: loop {
            let Ok(batch) = s.store.records_before(ch, 48, before) else {
                result.incomplete = true;
                break;
            };
            let rows = fold(&batch);
            before = rows.iter().map(|m| m.id).min();
            let stop = rows.len() < 48
                || (section == Section::Unread && before.is_some_and(|i| marker.or(ack).is_some_and(|a| i <= a)));
            for msg in rows.into_iter().rev() {
                let mut reaction = None;
                let hit = match section {
                    Section::Unread => {
                        marker.map_or_else(|| ack.is_none_or(|a| msg.id > a), |m| msg.id >= m)
                            && (me != msg.author || marker == Some(msg.id))
                    }
                    Section::Mentions => msg.body().is_some_and(|b| b.contains(&mention)) && me != msg.author,
                    Section::Replies => {
                        me != msg.author
                            && msg.content.as_ref().and_then(|c| c.reply_to).is_some_and(|id| {
                                s.store.context(ch, id, 0).ok().is_some_and(|v| v.iter().any(|m| m.author == me))
                            })
                    }
                    Section::Reactions => {
                        reaction = latest_reaction(&batch, &msg, me);
                        reaction.is_some()
                    }
                    Section::Saved => unreachable!("bookmarks are queried by ID"),
                };
                if hit {
                    let mut entry = Entry::message(state, ch, &msg);
                    if let Some((actor, time, emoji)) = reaction {
                        entry.author = Some(actor);
                        entry.time = time;
                        entry.reaction = Some(emoji);
                    }
                    result.entries.push(entry);
                    if by_count && result.entries.len() - start >= unread_count {
                        break 'pages;
                    }
                }
            }
            if stop {
                break;
            }
            tokio::task::yield_now().await;
        }
        if section == Section::Unread && result.entries.len() == start {
            result.entries.push(Entry {
                channel: ch,
                message: None,
                author: None,
                time: 0,
                reaction: None,
                preview: t("inbox.sync").into(),
            });
        }
    }
    result.entries.sort_by_key(|e| std::cmp::Reverse((e.time, e.message)));
    result
}

#[component]
fn Item(entry: Entry, saved: bool) -> Element {
    let mut state = use_context::<AppState>();
    let ch = entry.channel;
    // A previous query can remain visible during a permission refresh.
    if !visible(state, ch) {
        return rsx! {};
    }
    let guild = state.guild_of(ch);
    let name = state.channel_name(ch);
    let path = match guild.and_then(|id| state.guild(id)) {
        Some(g) => format!("{}  ·  #{}", g.name, name),
        None => format!("{}  ·  {}", t("home.direct_messages"), name),
    };
    let author = entry.author.map(|id| state.display_name_in(guild, id)).unwrap_or_else(|| name.clone());
    let time = if entry.time > 0 {
        let day = super::chat_view::day_label(entry.time);
        let hour = super::chat_view::time_label(entry.time);
        if day == t("chat.today") { hour } else { format!("{day}  {hour}") }
    } else {
        String::new()
    };
    let open = move |_| {
        if let Some(id) = entry.message {
            go(state, ch, id)
        } else if visible(state, ch) {
            state.modal.set(None);
            state.open_channel(ch);
        }
    };
    rsx! {
        div { class: "inbox-item",
            button { class: "inbox-link", onclick: open,
                Avatar { name: author.clone(), id: entry.author, size: 36 }
                div { class: "inbox-content",
                    div { class: "inbox-line",
                        span { class: "inbox-author", "{author}" }
                        if let Some(glyph) = entry.reaction {
                            span {
                                class: "inbox-reaction",
                                "data-tooltip": crate::emoji::label(&glyph),
                                "{t(\"inbox.reacted\")} {glyph}"
                            }
                        }
                        span { class: "topbar-spacer" }
                        span { class: "inbox-time", "{time}" }
                    }
                    div { class: "inbox-preview", "{entry.preview}" }
                    div { class: "inbox-path", "{path}" }
                }
            }
            if saved && let Some(id) = entry.message {
                IconButton {
                    icon: Icon::Bookmark,
                    size: 17,
                    class: "active",
                    title: t("saved.remove"),
                    onclick: move |_| super::comfort::bookmark(state, ch, id),
                }
            }
        }
    }
}

#[component]
fn InboxList(section: Section, scope: Scope, onreset: EventHandler<()>) -> Element {
    let mut state = use_context::<AppState>();
    let mut limit = use_signal(|| 60usize);
    let results = use_resource(move || {
        let _ = state.unread.read();
        let _ = state.mutes.read();
        let _ = state.markers.read();
        let _ = state.messages.read();
        let _ = state.acked.read();
        entries(state, channels(state, scope), section)
    });
    let count = unread(state, scope);
    let (icon, title, hint) = section.empty();
    let channel = *state.channel.read();
    rsx! {
        if let Some(feed) = results.read().as_ref() {
            if feed.incomplete {
                div { class: "form-error", {t("inbox.read_error")} }
            }
            if feed.entries.is_empty() && !feed.incomplete {
                div { class: "panel-empty",
                    div { class: "panel-empty-icon",
                        Svg { icon, size: 32 }
                    }
                    h3 { {t(title)} }
                    if scope == Scope::Everywhere {
                        p { {t(hint)} }
                    } else {
                        button {
                            class: "text-action",
                            onclick: move |_| onreset.call(()),
                            {t("inbox.show_all")}
                            Svg { icon: Icon::ArrowRight, size: 14 }
                        }
                    }
                }
            } else {
                div { class: "inbox-list",
                    for entry in feed.entries.iter().take(*limit.read()) {
                        Item {
                            key: "{entry.channel}-{entry.message:?}",
                            entry: entry.clone(),
                            saved: section == Section::Saved,
                        }
                    }
                    if feed.entries.len() > *limit.read() {
                        button {
                            class: "button ghost",
                            onclick: move |_| limit += 60,
                            {t("find.more")}
                        }
                    }
                }
                if section == Section::Unread && count > 0 {
                    div { class: "inbox-footer",
                        span { class: "inbox-total", "{count} {t(\"inbox.count_unread\")}" }
                        button {
                            class: "text-action",
                            onclick: move |_| {
                                for ch in channels(state, scope) {
                                    if state.unread_count(ch) > 0 {
                                        state.mark_read(ch);
                                    }
                                }
                            },
                            Svg { icon: Icon::Check, size: 16 }
                            {t(if scope == Scope::Everywhere { "inbox.read" } else { "inbox.scope_read" })}
                        }
                    }
                } else if section == Section::Saved && scope == Scope::Everywhere && let Some(ch) = channel {
                    div { class: "inbox-footer",
                        button {
                            class: "text-action",
                            onclick: move |_| state.modal.set(Some(super::Modal::Saved(ch))),
                            {t("inbox.open_saved")}
                            Svg { icon: Icon::ArrowRight, size: 16 }
                        }
                    }
                }
            }
        } else {
            div { class: "panel-empty",
                div { class: "spinner" }
            }
        }
    }
}

#[component]
pub fn Inbox() -> Element {
    let mut state = use_context::<AppState>();
    let mut section = use_signal(|| Section::Unread);
    let mut scope = use_signal(|| Scope::Everywhere);
    let mut filter = use_signal(|| false);
    let current = *section.read();
    let selected = *scope.read();
    let mut options = vec![Scope::Everywhere];
    if !*state.home.read() && state.guild.read().is_some() {
        options.push(Scope::Server);
    }
    options.push(Scope::Direct);
    if state.channel.read().is_some() {
        options.push(Scope::Chat);
    }
    rsx! {
        div { class: "popover-dismiss", onclick: move |_| state.modal.set(None) }
        div {
            class: "inbox-panel popover",
            role: "dialog",
            aria_label: t("inbox.title"),
            div { class: "inbox-head",
                span { class: "inbox-symbol",
                    Svg { icon: Icon::Inbox, size: 22 }
                }
                h2 { {t("inbox.title")} }
                span { class: "topbar-spacer" }
                button {
                    class: if selected == Scope::Everywhere { "scope-button" } else { "scope-button selected" },
                    aria_label: t("inbox.scope"),
                    aria_expanded: *filter.read(),
                    onclick: move |_| filter.toggle(),
                    Svg { icon: Icon::Filter, size: 16 }
                    {selected.label()}
                    Svg { icon: Icon::ChevronDown, size: 14 }
                }
                IconButton {
                    icon: Icon::X,
                    size: 18,
                    title: t("common.close"),
                    onclick: move |_| state.modal.set(None),
                }
            }
            div { class: "panel-tabs inbox-sections",
                for tab in Section::ALL {
                    button {
                        key: "{tab:?}",
                        class: if current == tab { "panel-tab selected" } else { "panel-tab" },
                        aria_pressed: current == tab,
                        onclick: move |_| section.set(tab),
                        {tab.label()}
                    }
                }
            }
            // The keyed list owns the asynchronous query, page limit and scroll offset.
            // Switching a filter cancels the previous query and starts at the top.
            for (section, view) in [(current, selected)] {
                InboxList {
                    key: "{section:?}-{view:?}",
                    section,
                    scope: view,
                    onreset: move |_| scope.set(Scope::Everywhere),
                }
            }
            if *filter.read() {
                div {
                    class: "popover-dismiss",
                    onclick: move |_| filter.set(false),
                }
                div { class: "scope-options popover",
                    for option in options {
                        button {
                            class: if selected == option { "scope-option selected" } else { "scope-option" },
                            aria_pressed: selected == option,
                            onclick: move |_| {
                                scope.set(option);
                                filter.set(false);
                            },
                            span { {option.label()} }
                            if selected == option {
                                Svg { icon: Icon::Check, size: 16 }
                            }
                        }
                    }
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlapping_pages_are_bounded() {
        assert_eq!(range(0, None), 0..0);
        assert_eq!(range(300, None), 150..300);
        assert_eq!(range(300, Some(236)), 86..236);
        assert_eq!(range(300, Some(2)), 0..150);
        assert_eq!(range(30, Some(500)), 0..30);
    }
}
