//! A text channel or DM: header, messages and the message box.

use chrono::{DateTime, Local, TimeZone};
use dioxus_native::prelude::dioxus_core::spawn_forever;
use dioxus_native::prelude::*;
use sivryn_client_core::protocol::model::{ChannelKind, MessageContent};
use sivryn_client_core::protocol::{ChannelId, MessageId, UserId};
use std::cell::RefCell;
use std::rc::Rc;

use super::custom_emoji;
use super::icons::{Icon, Svg};
use super::media::{AttachmentView, EmbedView};
use super::widgets::{Avatar, IconButton};
use super::{AppState, Modal, call, emoji_picker, members, menu, outbox};
use crate::chat;
use crate::emoji;
use crate::files::{self, PendingFile};
use crate::i18n::t;
use crate::messages::{ChatMessage, Delivery, fold};
use crate::preview::{self, Segment};

/// Messages from the same author within this window share one header.
const GROUP_WINDOW_MS: i64 = 5 * 60 * 1000;

/// A channel's messages. `side` is the narrow chat of a voice channel,
/// shown next to the call.
#[component]
pub fn ChatView(channel: ChannelId, #[props(default)] side: bool) -> Element {
    let mut state = use_context::<AppState>();
    super::history_view::use_pins(state, channel);
    let opened = use_hook(std::time::Instant::now);

    // Show the stored history right away, then join the channel's MLS group
    // and fetch anything newer.
    use_effect(use_reactive!(|channel| {
        let Some(s) = state.session.cloned() else { return };
        if !state.composer.peek().contains_key(&channel) {
            state.restore_draft(channel);
        }
        state.mark_read(channel);
        if !state.messages.peek().contains_key(&channel) {
            let stored = fold(&chat::history(&s, channel));
            state.messages.write().insert(channel, stored);
        }
        spawn(async move {
            match chat::ensure_group(&s, channel).await {
                Ok(true) => {
                    state.groups_ready.write().insert(channel);
                }
                Ok(false) => return,
                Err(e) => return state.report(Err(e)),
            }
            match chat::catch_up(&s, channel).await {
                Ok(new) => state.on_new_records(&s, channel, new, Delivery::History),
                Err(e) => state.report(Err(e)),
            }
        });
    }));

    let Some(info) = state.find_channel(channel) else { return rsx! {} };
    let kind = info.kind;
    let name = state.channel_name(channel);
    let ready = state.groups_ready.read().contains(&channel);
    let show_members = !side && state.settings.read().member_list && kind != ChannelKind::Dm;
    let view = super::inbox::use_window(state, channel);
    let watch = view.watch;
    let restore = view.restore.map(|y| y.to_string());
    let follow = if view.follow { "on" } else { "off" };
    let target = view.target;
    let point = target.read().clone();
    let messages = state.messages.read();
    let list = messages.get(&channel).map(Vec::as_slice).unwrap_or_default();
    let queue = state.outbox.read();
    let rows: Vec<_> = list[view.range]
        .iter()
        .chain(queue.iter().filter(|p| view.follow && p.channel == channel).map(|p| &p.row))
        .collect();
    let compact = state.settings.read().appearance.compact;
    let me = state.me();
    let icon = match kind {
        ChannelKind::Dm => Icon::AtSign,
        ChannelKind::Group => Icon::Users,
        ChannelKind::Voice => Icon::Volume,
        ChannelKind::Text => Icon::Hash,
    };
    let dm_partner = (kind == ChannelKind::Dm)
        .then(|| state.dm(channel).and_then(|d| d.members.iter().find(|u| Some(u.id) != me).map(|u| u.id)))
        .flatten();

    rsx! {
        div { class: if side { "chat side" } else { "chat" },
            if side {
                header { class: "topbar",
                    span { class: "topbar-icon",
                        Svg { icon: Icon::Message, size: 18 }
                    }
                    span { class: "topbar-title", "{name}" }
                    span { class: "topbar-spacer" }
                    super::history_view::HistoryButtons { channel }
                    IconButton {
                        icon: Icon::X,
                        size: 18,
                        title: t("channels.close_chat"),
                        onclick: move |_| state.voice_chat.set(false),
                    }
                    super::inbox::InboxButton {}
                }
            } else {
                header { class: "topbar",
                    span { class: "topbar-icon",
                        Svg { icon, size: 20 }
                    }
                    span {
                        class: "topbar-title",
                        onmousedown: move |e| {
                            if let Some((x, y)) = menu::right_click(&e) {
                                menu::open(state, x, y, menu::channel_items(state, channel));
                            }
                        },
                        "{name}"
                    }
                    if let Some(partner) = dm_partner {
                        super::widgets::StatusDot { status: state.status_of(partner), class: "inline" }
                    }
                    span {
                        class: "e2ee-badge",
                        "data-tooltip": t("chat.e2ee_hint"),
                        Svg { icon: Icon::ShieldCheck, size: 14 }
                        {t("chat.e2ee")}
                    }
                    span { class: "topbar-spacer" }
                    super::history_view::HistoryButtons { channel }
                    if kind.is_private() {
                        IconButton {
                            icon: Icon::Phone,
                            size: 18,
                            title: t("call.start"),
                            onclick: move |_| call::start(state, channel, false),
                        }
                        IconButton {
                            icon: Icon::Video,
                            size: 18,
                            title: t("call.start_video"),
                            onclick: move |_| call::start(state, channel, true),
                        }
                        IconButton {
                            icon: Icon::UserPlus,
                            size: 18,
                            title: t("dm.add_people"),
                            onclick: move |_| state.modal.set(Some(Modal::AddToDm(channel))),
                        }
                    }
                    if kind != ChannelKind::Dm {
                        IconButton {
                            icon: Icon::Users,
                            size: 18,
                            class: if show_members { "members-toggle active" } else { "members-toggle" },
                            title: if show_members { t("members.hide") } else { t("members.show") },
                            onclick: move |_| state.update_settings(|s| s.member_list = !s.member_list),
                        }
                    }
                    super::inbox::InboxButton {}
                }
            }
            if kind.is_private() {
                call::DmCall { channel }
            }
            div { class: "chat-body",
                div { class: "chat-column",
                    div { class: "message-viewport",
                        div {
                            class: "messages",
                            "data-stick-bottom": "{channel}",
                            "data-motion": "{state.settings.read().appearance.motion}",
                            "data-scroll-watch": "{watch}",
                            "data-scroll-to": "{point}",
                            "data-restore": restore,
                            "data-follow": "{follow}",
                            // Pushes a short history to the bottom, next to the message box.
                            div { class: "messages-spacer" }
                            if rows.is_empty() {
                                ChannelIntro {
                                    kind,
                                    name: name.clone(),
                                    partner: dm_partner,
                                }
                            }
                            for (i, msg) in rows.iter().copied().enumerate() {
                                Fragment { key: "{msg.local_id.unwrap_or(msg.id)}",
                                    if starts_day(&rows, i) {
                                        div {
                                            class: "day-divider",
                                            "data-row-key": "day-{day_label(msg.created_at)}",
                                            div { class: "day-line" }
                                            span { "{day_label(msg.created_at)}" }
                                            div { class: "day-line" }
                                        }
                                    }
                                    if state.markers.read().unread.get(&channel) == Some(&msg.id) {
                                        div {
                                            class: "manual-unread",
                                            onclick: move |_| state.mark_read(channel),
                                            {t("mark.from_here")}
                                        }
                                    }
                                    MessageView {
                                        channel,
                                        msg: msg.clone(),
                                        reply: reply_preview(state, list, msg),
                                        grouped: !compact && continues_group(&rows, i),
                                        arriving: msg.arrived.is_some_and(|at| at >= opened),
                                        compact,
                                        focused: point == msg.id.to_string(),
                                    }
                                }
                            }
                            div { class: "messages-end" }
                        }
                        if view.below {
                            button {
                                class: "button primary jump-latest",
                                onclick: move |_| super::inbox::latest(state, channel, target),
                                {t("inbox.latest")}
                            }
                        }
                        if let Some(id) = state.first_unread.read().get(&channel).copied() {
                            button {
                                class: "button jump-unread",
                                onclick: move |_| {
                                    state.first_unread.write().remove(&channel);
                                    state.jump.set(Some((channel, id)));
                                },
                                {t("inbox.first")}
                            }
                        }
                    }
                    if ready {
                        ComposerView { channel, name: name.clone(), kind }
                    } else {
                        div { class: "composer-wrap",
                            div { class: "composer waiting",
                                Svg { icon: Icon::Lock, size: 16 }
                                span { {t("chat.waiting_for_key")} }
                            }
                        }
                    }
                }
                if show_members {
                    members::MemberList { channel }
                }
            }
        }
    }
}

#[component]
fn ChannelIntro(kind: ChannelKind, name: String, partner: Option<UserId>) -> Element {
    match kind {
        ChannelKind::Dm => rsx! {
            div { class: "channel-intro",
                Avatar { name: name.clone(), id: partner, size: 72 }
                h2 { "{name}" }
                p { class: "muted", "{t(\"chat.dm_start\")} {name}." }
            }
        },
        ChannelKind::Group => rsx! {
            div { class: "channel-intro",
                div { class: "intro-icon", Svg { icon: Icon::Users, size: 32 } }
                h2 { "{name}" }
                p { class: "muted", {t("chat.group_start")} }
            }
        },
        ChannelKind::Voice => rsx! {
            div { class: "channel-intro",
                div { class: "intro-icon", Svg { icon: Icon::Volume, size: 32 } }
                h2 { "{t(\"chat.welcome\")} {name}" }
                p { class: "muted", {t("chat.voice_chat_hint")} }
            }
        },
        _ => rsx! {
            div { class: "channel-intro",
                div { class: "intro-icon", Svg { icon: Icon::Hash, size: 32 } }
                h2 { "{t(\"chat.welcome\")} #{name}" }
                p { class: "muted", {t("chat.welcome_hint")} }
            }
        },
    }
}

/// Author and a short excerpt of the message this one replies to.
fn reply_preview(state: AppState, list: &[ChatMessage], msg: &ChatMessage) -> Option<(Option<UserId>, String)> {
    let target = msg.content.as_ref()?.reply_to?;
    match list.iter().find(|m| m.id == target) {
        Some(m) => Some((Some(m.author), excerpt(state, m))),
        // Older than what is loaded: look in the local store.
        None => {
            let stored = state.session.peek().as_ref().and_then(|s| s.store.record(target).ok().flatten());
            match stored.map(|r| fold(&[r])).and_then(|mut m| m.pop()) {
                Some(m) => Some((Some(m.author), excerpt(state, &m))),
                None => Some((None, t("chat.reply_missing").into())),
            }
        }
    }
}

fn excerpt(state: AppState, m: &ChatMessage) -> String {
    excerpt_for_guild(state, state.channel.peek().and_then(|c| state.guild_of(c)), m)
}
pub(super) fn excerpt_in(state: AppState, channel: ChannelId, m: &ChatMessage) -> String {
    excerpt_for_guild(state, state.guild_of(channel), m)
}
fn excerpt_for_guild(state: AppState, guild: Option<sivryn_client_core::protocol::GuildId>, m: &ChatMessage) -> String {
    let Some(content) = &m.content else { return t("chat.locked").into() };
    if content.body.contains("||") {
        return t("format.spoiler").to_owned();
    }
    let body: String =
        crate::mentions::plain(&content.body, |token| state.mention_label(guild, token)).chars().take(90).collect();
    if !body.trim().is_empty() {
        body.replace('\n', " ")
    } else if let Some(a) = content.attachments.first() {
        a.name.clone()
    } else {
        String::new()
    }
}

#[component]
fn MessageView(
    #[props(default)] focused: bool,
    channel: ChannelId,
    msg: ChatMessage,
    reply: Option<(Option<UserId>, String)>,
    grouped: bool,
    arriving: bool,
    compact: bool,
) -> Element {
    let state = use_context::<AppState>();
    let guild = state.guild_of(channel);
    let author = state.display_name_in(guild, msg.author);
    // In the color of the author's highest colored role.
    let author_style =
        state.role_color(guild, msg.author).map(|c| format!("color: {};", super::roles::hex(c))).unwrap_or_default();
    let time = time_label(msg.created_at);
    let me = state.me();
    let mine = Some(msg.author) == me;
    let editing = state.composer.read().get(&channel).and_then(|c| c.editing) == Some(msg.id);
    let replying = state.composer.read().get(&channel).and_then(|c| c.reply_to) == Some(msg.id);
    let id = msg.id;
    let key = msg.local_id.unwrap_or(id);
    let pending = msg.local_id == Some(id);
    let author_id = msg.author;

    let link = msg.body().and_then(preview::first_link).map(str::to_owned);
    let context = {
        let msg = msg.clone();
        move |e: MouseEvent| {
            if pending {
                return;
            }
            if let Some((x, y)) = menu::right_click(&e) {
                e.stop_propagation();
                menu::open(state, x, y, menu::message_items(state, channel, &msg, link.clone()));
            }
        }
    };
    let user_menu = move |e: MouseEvent| {
        if let Some((x, y)) = menu::right_click(&e) {
            e.stop_propagation();
            menu::open(state, x, y, menu::user_items(state, author_id, state.guild_of(channel), None));
        }
    };
    let open_profile = move |_| {
        let mut state = state;
        state.modal.set(Some(Modal::Profile(author_id)));
    };

    let grouped = grouped && reply.is_none();
    let class = match (compact, grouped) {
        (true, _) => "msg compact",
        (false, true) => "msg grouped",
        (false, false) => "msg",
    };
    let highlight = if focused || editing || replying { " highlight" } else { "" };
    let motion = if msg.leaving {
        " leaving"
    } else if arriving {
        " arriving"
    } else {
        ""
    };
    let end_key = msg.leaving.then(|| id.to_string());

    let body = rsx! {
        if super::history_view::pinned(state,channel,id){
            span { class:"pin-marker", title:t("pins.title"), Svg{icon:Icon::Pin,size:13} {t("pins.pinned")} }
        }
        MessageBody { channel, msg: msg.clone() }
        if pending { SendStatus { id } }
    };
    let actions = rsx! {
        div { class: "msg-actions",
            for glyph in emoji::QUICK.into_iter().take(3){
                div{class:"msg-action emoji","data-tooltip":emoji::label(glyph),onclick:move |_|toggle_reaction(state,channel,id,glyph.to_owned()),"{glyph}"}
            }
            div { class: "msg-action", "data-tooltip": t("menu.add_reaction"), onclick: move |_| emoji_picker::open_for_reaction(state, channel, id),
                Svg { icon: Icon::Smile, size: 18 }
            }
            if !mine {
                div { class: "msg-action", "data-tooltip": t("menu.reply"), onclick: move |_| reply_to(state, channel, id),
                    Svg { icon: Icon::Reply, size: 18 }
                }
            }
            if mine && msg.content.as_ref().is_some_and(|c|c.poll.is_empty()) {
                div { class: "msg-action", "data-tooltip": t("menu.edit"), onclick: move |_| start_edit(state, channel, id),
                    Svg { icon: Icon::Pencil, size: 18 }
                }
            }
        }
    };
    let reply_line = reply.map(|(user, text)| {
        let name = user.map(|u| state.display_name_in(guild, u)).unwrap_or_default();
        rsx! {
            div { class: "msg-reply",
                div { class: "reply-spine" }
                Svg { icon: Icon::Reply, size: 13 }
                if !name.is_empty() {
                    span { class: "reply-author", "{name}" }
                }
                span { class: "reply-text", "{text}" }
            }
        }
    });

    if compact {
        return rsx! {
            div { class: "msg-wrap{motion}", "data-row-key": "{key}", "data-animation-end": end_key,
                {reply_line}
                div { class: "{class}{highlight}", onmousedown: context,
                    span { class: "msg-time", "{time}" }
                    span { class: "msg-author", style: "{author_style}", onclick: open_profile, onmousedown: user_menu, "{author}" }
                    div { class: "msg-content", {body} }
                    if !pending { {actions} }
                }
            }
        };
    }
    // Keep the row and body mounted when a deletion moves the group header.
    // Replacing the whole row would replay its entrance animation.
    rsx! {
        div { class: "{class}{highlight}{motion}", "data-row-key": "{key}", "data-animation-end": end_key, onmousedown: context,
            if grouped {
                span { class: "msg-gutter", "{time}" }
            } else {
                div { class: "msg-avatar", onclick: open_profile, onmousedown: user_menu,
                    Avatar { name: author.clone(), id: Some(msg.author), size: 38 }
                }
            }
            div { class: "msg-content",
                {reply_line}
                if !grouped {
                    div { class: "msg-head",
                        span { class: "msg-author", style: "{author_style}", onclick: open_profile, onmousedown: user_menu, "{author}" }
                        span { class: "msg-time", "{time}" }
                    }
                }
                {body}
            }
            if !pending { {actions} }
        }
    }
}

#[component]
fn SendStatus(id: MessageId) -> Element {
    let state = use_context::<AppState>();
    let queue = state.outbox.read();
    let Some(p) = queue.iter().find(|p| p.row.id == id) else { return rsx! {} };
    rsx! {
        div { class: "send-status",
            if p.editing.is_some() { span { {t("chat.editing")} } }
            for file in &p.files {
                span { class: "send-file", "{file.name}" }
            }
            match &p.status {
                outbox::Status::Queued => rsx! { span { {t("chat.queued")} } },
                outbox::Status::Sending => rsx! {
                    if let Some((label,cancel))=p.transfer.clone(){
                        span{"{label}"}
                        button{class:"button small ghost",onclick:move |_|{cancel.send_replace(true);},{t("common.cancel")}}
                    }else{span{{t("chat.sending")}}}
                },
                outbox::Status::Failed(error) => rsx! {
                    span { class: "send-error", {t("chat.send_failed")} " · {error}" }
                    button { class: "button small primary", onclick: move |_| outbox::resolve(state,id,true), {t("chat.retry")} }
                    button { class: "button small ghost", onclick: move |_| outbox::resolve(state,id,false), {t("chat.discard")} }
                },
            }
        }
    }
}

struct ReactionBadge {
    emoji: String,
    users: Vec<UserId>,
    motion: BadgeMotion,
}

enum BadgeMotion {
    Still,
    Added,
    Count,
    Restored,
    Removing(String),
}

impl ReactionBadge {
    fn render(&self, state: AppState, channel: ChannelId, id: MessageId, me: Option<UserId>) -> Element {
        let mine = if me.is_some_and(|user| self.users.contains(&user)) { " mine" } else { "" };
        let (motion, end_key) = match &self.motion {
            BadgeMotion::Still => ("", None),
            BadgeMotion::Added => (" added", None),
            BadgeMotion::Count => (" counted", None),
            BadgeMotion::Restored => (" restored", None),
            BadgeMotion::Removing(key) => (" removing", Some(key.clone())),
        };
        let names = self.users.iter().map(|u| state.username(*u)).collect::<Vec<_>>();
        let tip = reaction_tip(&self.emoji, &names);
        let emoji = self.emoji.clone();
        rsx! {
            div {
                class: "reaction{mine}{motion}",
                "data-badge-key": "{self.emoji}",
                "data-animation-end": end_key,
                "data-tooltip": "{tip}",
                onclick: move |_| toggle_reaction(state, channel, id, emoji.clone()),
                if let Some(file)=custom_emoji::lookup(&custom_emoji::available(state,channel),&self.emoji){
                    custom_emoji::Glyph{file,size:18}
                }else{ span { class: "emoji", "{self.emoji}" } }
                span { class: "reaction-count", "{self.users.len()}" }
            }
        }
    }
}

// Keep disappearing badges in the view only. The message model must already
// reflect the removal so another click can add the same emoji again.
fn use_reaction_badges(reactions: &[(String, Vec<UserId>)]) -> Rc<RefCell<Vec<ReactionBadge>>> {
    let badges = use_hook(|| {
        Rc::new(RefCell::new(
            reactions
                .iter()
                .map(|(emoji, users)| ReactionBadge {
                    emoji: emoji.clone(),
                    users: users.clone(),
                    motion: BadgeMotion::Still,
                })
                .collect::<Vec<_>>(),
        ))
    });
    let mut visible = badges.borrow_mut();
    for badge in visible.iter_mut() {
        if let Some((_, users)) = reactions.iter().find(|(e, _)| e == &badge.emoji) {
            if matches!(badge.motion, BadgeMotion::Removing(_)) {
                badge.motion = BadgeMotion::Restored;
            } else if badge.users.len() != users.len() {
                badge.motion = BadgeMotion::Count;
            }
            if badge.users != *users {
                badge.users.clone_from(users);
            }
        } else if !matches!(badge.motion, BadgeMotion::Removing(_)) {
            // A new token for each exit keeps an old completion from removing
            // a badge that was re-added and removed again in the meantime.
            let key = format!("reaction-{}", MessageId::new());
            badge.motion = BadgeMotion::Removing(key.clone());
            let (done, finished) = tokio::sync::oneshot::channel();
            let subscription = blitz_dom::animation_end::subscribe(key.clone(), move || {
                let _ = done.send(());
            });
            let badges = badges.clone();
            let refresh = dioxus_native::prelude::dioxus_core::schedule_update();
            spawn(async move {
                let _ = tokio::time::timeout(std::time::Duration::from_secs(1), finished).await;
                drop(subscription);
                let mut badges = badges.borrow_mut();
                if let Some(i) = badges.iter().position(|b| matches!(&b.motion, BadgeMotion::Removing(k) if k == &key))
                {
                    badges.remove(i);
                    refresh();
                }
            });
        }
    }
    for (emoji, users) in reactions {
        if !visible.iter().any(|b| b.emoji == *emoji) {
            visible.push(ReactionBadge { emoji: emoji.clone(), users: users.clone(), motion: BadgeMotion::Added });
        }
    }
    drop(visible);
    badges
}

/// Text with clickable links, attachments, previews and reactions.
#[component]
fn Spoiler(text: String) -> Element {
    let mut visible = use_signal(|| false);
    rsx! {span{class:"spoiler",onclick:move |_|visible.toggle(),if *visible.read(){"{text}"}else{" ░░ Spoiler ░░ "}}}
}

fn formatted_body(state: AppState, channel: ChannelId, body: &str, jumbo: bool, edited: bool) -> Element {
    let list = if body.contains(':') { custom_emoji::available(state, channel) } else { Vec::new() };
    let jumbo = jumbo || custom_emoji::jumbo(&list, body);
    if let Some(parts) = crate::markdown::spoiler_parts(body) {
        return rsx! {div{class:"msg-body selectable",for (i,part) in parts.into_iter().enumerate(){
            if i%2==1{Spoiler{key:"{i}-{part}",text:part.to_owned()}}else{span{"{part}"}}
        }
        if edited {span{class:"msg-edited"," ({t(\"chat.edited\")})"}}
        }};
    }
    let blocks = crate::markdown::blocks(body);
    let count = blocks.len();
    let size = if jumbo { "jumbo" } else { "" };
    rsx! {
        for (i,block) in blocks.into_iter().enumerate(){
            if let Some((language,code))=block.code{
                div{key:"code-{i}",class:"msg-body md-block",
                    div{class:"md-bar",
                        span{"{language}"}
                        IconButton{icon:Icon::Copy,size:15,title:t("menu.copy_text"),onclick:{
                            let code=code.clone();
                            move |_|menu::copy_to_clipboard(&code)
                        }}
                    }
                    div{class:"selectable",for (text,kind) in crate::markdown::highlight(code.strip_suffix('\n').unwrap_or(&code)){span{class:"{kind}","{text}"}}}
                    if edited && i+1==count{span{class:"msg-edited",{t("chat.edited")}}}
                }
            }else{
                div {key:"text-{i}",class:"msg-body selectable {size} {block.class}",
                    for run in block.runs{
                        if run.literal{
                            span{class:"{run.class}","{run.text}"}
                        }else{
                            for segment in preview::segments(&run.text){
                                match segment {
                                    Segment::Text(text)=>custom_emoji::render(&list,text,&run.class,jumbo),
                                    Segment::Mention(token)=>{
                                        let label=state.mention_label(state.guild_of(channel),token);
                                        rsx!{span{class:"link mention {run.class}",onclick:move |_|open_mention(state,token),"{label}"}}
                                    }
                                    Segment::Link(url)=>{
                                        let open=url.to_owned();
                                        rsx!{span{class:"link {run.class}",title:"{url}",onclick:move |_|files::open_link(&open),"{url}"}}
                                    }
                                }
                            }
                        }
                    }
                    if edited && i+1==count{span{class:"msg-edited"," ({t(\"chat.edited\")})"}}
                }
            }
        }
    }
}

/// Keep the source message intact for editing, quoting and copying. Only
/// suppress actual loaded links, never identical text in a code block.
fn caption<'a>(body: &'a str, loaded: impl Fn(&str) -> bool) -> std::borrow::Cow<'a, str> {
    let mut result = std::borrow::Cow::Borrowed(body);
    for part in crate::markdown::outside_code(body).into_iter().flat_map(preview::segments).rev() {
        if let Segment::Link(url) = part
            && loaded(url)
            && let Some(range) = body.substr_range(url)
        {
            result.to_mut().replace_range(range, "");
        }
    }
    result
}

#[component]
fn PendingPreview(file: PendingFile, channel: ChannelId) -> Element {
    let mut state = use_context::<AppState>();
    let frames = use_hook(|| {
        super::media::Frames(tokio::sync::watch::channel(file.thumbnail.as_deref().and_then(files::preview_frame)).1)
    });
    let can_crop = matches!(file.mime.as_str(), "image/png" | "image/jpeg" | "image/bmp");
    rsx! {
        div{class:"draft-preview",
            super::media::FrameCanvas{frames}
            if can_crop{
                button{class:"draft-edit","data-tooltip":t("crop.title"),aria_label:t("crop.title"),onclick:move |_|state.crop.set(Some(super::crop::CropRequest{
                    purpose:super::crop::CropPurpose::Draft(channel),bytes:file.bytes.clone()
                })),Svg{icon:Icon::Pencil,size:16}}
            }
        }
    }
}

#[component]
pub(super) fn MessageBody(channel: ChannelId, msg: ChatMessage) -> Element {
    let state = use_context::<AppState>();
    let poll_len = msg.content.as_ref().map_or(0, |c| c.poll.len().min(super::discussion::VOTES.len()));
    let other = msg
        .reactions
        .iter()
        .filter(|(g, _)| !super::discussion::VOTES[..poll_len].contains(&g.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    let badges = use_reaction_badges(&other);
    let badges = badges.borrow();
    let mut images = use_signal(std::collections::HashSet::new);
    let mut played = use_signal(|| None::<(String, bool)>);
    let album = use_hook(|| try_consume_context::<super::media::Album>().unwrap_or_default());
    let inherited = use_hook(|| try_consume_context::<super::media::Album>().is_some());
    use_context_provider(|| album.clone());
    let Some(content) = msg.content.clone() else {
        return rsx! { div { class: "msg-body locked", {t("chat.locked")} } };
    };
    if !inherited {
        *album.0.borrow_mut() = super::media::album_images(&content);
    }
    let gif = crate::klipy::shared(&content.body);
    let automatic = gif.is_some() && state.settings.read().auto_load_klipy;
    let gif_link = gif.map(crate::klipy::link);
    let ready = images.read();
    let loaded = played.read();
    let body = if ready.is_empty() && loaded.is_none() {
        std::borrow::Cow::Borrowed(content.body.as_str())
    } else {
        caption(&content.body, |url| {
            (gif_link.as_deref() == Some(url)
                && loaded.as_ref().is_some_and(|(link, auto)| link == url && *auto == automatic))
                || content.embeds.iter().any(|e| {
                    e.image_only && e.url == url && e.image.as_ref().is_some_and(|a| ready.contains(&a.file_id))
                })
        })
    };
    let jumbo = is_emoji_only(&body);
    let me = state.me();

    rsx! {
        if !body.trim().is_empty() {
            {formatted_body(state,channel,&body,jumbo,msg.edited)}
        } else if msg.edited {
            span { class: "msg-edited", "({t(\"chat.edited\")})" }
        }
        if let Some(slug)=gif{
            {
                let link=crate::klipy::link(slug);
                let id=msg.local_id.unwrap_or(msg.id);
                rsx!{super::gifs::SharedGif{key:"{id}-{slug}-{automatic}",slug:slug.to_owned(),automatic,onready:move |success:bool|played.set(success.then(||(link.clone(),automatic)))}}
            }
        }
        if poll_len>0{super::discussion::Poll{channel,msg:msg.clone()}}
        if !content.attachments.is_empty() {
            div { class: if content.attachments.len()>1 && content.attachments.iter().all(|a|a.mime.starts_with("image/")){"gallery-grid"}else{"attachments"},
                for a in content.attachments.iter() {
                    AttachmentView { key: "{a.file_id}", attachment: a.clone() }
                }
            }
        }
        for (i, embed) in content.embeds.iter().enumerate() {
            {
                let file=embed.image.as_ref().map(|a|a.file_id);
                rsx!{EmbedView { key: "{i}-{file:?}-{embed.url}", embed: embed.clone(), onready:move |_|{
                    if let Some(id)=file && !images.peek().contains(&id){images.write().insert(id);}
                } }}
            }
        }
        if !badges.is_empty() {
            div { class: "reactions", "data-reactions": "{msg.id}",
                for badge in badges.iter() {
                    // Keep the key on the loop child so a sibling sliding left
                    // keeps its own node and does not replay the entrance.
                    Fragment { key: "{badge.emoji}-{badge.users.len()}",
                        {badge.render(state, channel, msg.id, me)}
                    }
                }
                div {
                    class: "reaction add",
                    "data-badge-key": "add",
                    "data-tooltip": t("menu.add_reaction"),
                    onclick: move |_| emoji_picker::open_for_reaction(state, channel, msg.id),
                    Svg { icon: Icon::Smile, size: 15 }
                }
            }
        }
    }
}

fn reaction_tip(glyph: &str, names: &[String]) -> String {
    format!("{} {} {}", emoji::label(glyph), t("emoji.reaction_by"), names.join(", "))
}

/// Only emoji (and spaces): shown larger, like elsewhere.
fn is_emoji_only(body: &str) -> bool {
    use unicode_segmentation::UnicodeSegmentation;
    let trimmed = body.trim();
    !trimmed.is_empty()
        && trimmed.graphemes(true).enumerate().all(|(i, g)| i < 24 && (g.trim().is_empty() || emojis::get(g).is_some()))
}

pub(super) fn reply_to(mut state: AppState, channel: ChannelId, message: MessageId) {
    if state.composer.peek().get(&channel).is_some_and(|c| c.editing.is_some()) {
        state.restore_draft(channel);
    }
    let mut c = state.composer.write();
    let composer = c.entry(channel).or_default();
    composer.editing = None;
    composer.reply_to = Some(message);
    drop(c);
    state.save_draft(channel);
}

/// Puts a message into the box for editing.
pub fn start_edit(mut state: AppState, channel: ChannelId, message: MessageId) {
    let body = state
        .messages
        .peek()
        .get(&channel)
        .and_then(|l| l.iter().find(|m| m.id == message))
        .and_then(|m| m.body().map(str::to_owned));
    let Some(body) = body else { return };
    let guild = state.guild_of(channel);
    let (draft, picked) = crate::mentions::decode(&body, |token| state.mention_label(guild, token));
    let mut c = state.composer.write();
    let composer = c.entry(channel).or_default();
    composer.reply_to = None;
    composer.editing = Some(message);
    composer.draft = draft;
    composer.mentions = picked;
}

/// A click on a mention: the person's profile, the text channel, or (after
/// asking) the voice channel.
fn open_mention(mut state: AppState, token: crate::mentions::Token) {
    match token {
        crate::mentions::Token::User(id) => state.modal.set(Some(Modal::Profile(id))),
        crate::mentions::Token::Channel(id) => match state.channel_kind(id) {
            Some(ChannelKind::Voice) => state.modal.set(Some(Modal::JoinVoice(id))),
            Some(_) => state.open_channel(id),
            None => {}
        },
    }
}

/// Adds my reaction, or removes it if I already reacted with this emoji.
pub fn toggle_reaction(state: AppState, channel: ChannelId, message: MessageId, emoji: String) {
    let Some(s) = state.session.cloned() else { return };
    let me = s.user.id;
    let remove = state
        .messages
        .peek()
        .get(&channel)
        .and_then(|l| l.iter().find(|m| m.id == message))
        .cloned()
        .or_else(|| s.store.context(channel, message, 0).ok()?.pop())
        .is_some_and(|m| m.reactions.iter().any(|(e, users)| *e == emoji && users.contains(&me)));
    spawn_forever(async move {
        match chat::react(&s, channel, message, &emoji, remove).await {
            Ok(record) => state.on_new_records(&s, channel, vec![record], Delivery::Live),
            Err(e) => state.report(Err(e)),
        }
    });
}

/// Deletes after the user confirmed.
pub fn delete(mut state: AppState, channel: ChannelId, message: MessageId) {
    let Some(s) = state.session.cloned() else { return };
    state.modal.set(None);
    spawn_forever(async move {
        match chat::delete(&s, channel, message).await {
            Ok(()) => state.on_message_deleted(channel, message),
            Err(e) => state.report(Err(e)),
        }
    });
}

pub(super) fn add_files(mut state: AppState, channel: ChannelId, files: Vec<PendingFile>) {
    if files.is_empty() {
        return;
    }
    state.composer.write().entry(channel).or_default().files.extend(files);
}

/// Reads files off the UI thread and adds them to the box.
fn add_paths(state: AppState, channel: ChannelId, paths: Vec<std::path::PathBuf>) {
    spawn_forever(async move {
        let read =
            tokio::task::spawn_blocking(move || paths.iter().map(|p| files::prepare_path(p)).collect::<Vec<_>>()).await;
        let Ok(results) = read else { return };
        let mut ok = Vec::new();
        for r in results {
            match r {
                Ok(f) => ok.push(f),
                Err(e) => state.report(Err(e)),
            }
        }
        add_files(state, channel, ok);
    });
}

/// Files dragged onto the window go to the open channel's message box.
pub fn handle_file_drop(mut state: AppState, event: blitz_shell::file_drop::FileDrop) {
    use blitz_shell::file_drop::FileDrop;
    let target = (*state.channel.peek())
        .filter(|c| state.groups_ready.peek().contains(c))
        .filter(|c| state.find_channel(*c).is_some_and(|ch| ch.kind.has_messages()));
    match event {
        FileDrop::Hovered(_) => {
            if target.is_some() && !*state.drag_over.peek() {
                state.drag_over.set(true);
            }
        }
        FileDrop::Cancelled => state.drag_over.set(false),
        FileDrop::Dropped(path) => {
            state.drag_over.set(false);
            match target {
                Some(channel) => add_paths(state, channel, vec![path]),
                None => state.toast(t("chat.drop_nowhere"), false),
            }
        }
    }
}

pub(super) fn pick_files(state: AppState, channel: ChannelId) {
    spawn_forever(async move {
        let Some(handles) = rfd::AsyncFileDialog::new().set_title(t("chat.attach")).pick_files().await else { return };
        let paths = handles.iter().map(|h| h.path().to_path_buf()).collect();
        add_paths(state, channel, paths);
    });
}

fn send(mut state: AppState, channel: ChannelId) {
    emoji_picker::dismiss(state);
    if state.session.peek().is_none() {
        return;
    }
    let c = state.composer.peek().get(&channel).cloned().unwrap_or_default();
    if c.pasting.is_some() {
        state.toast(t("chat.pasting"), false);
        return;
    }
    let body =
        crate::markdown::map_text(c.draft.trim(), |part| emoji::expand(&crate::mentions::encode(part, &c.mentions)));
    if let Some(target) = c.editing {
        let original = state
            .messages
            .peek()
            .get(&channel)
            .and_then(|l| l.iter().find(|m| m.id == target && !m.leaving).and_then(|m| m.content.clone()));
        let Some(original) = original else {
            state.toast(t("chat.edit_missing"), true);
            return;
        };
        state.restore_draft(channel);
        if body.is_empty() && original.attachments.is_empty() {
            state.modal.set(Some(Modal::ConfirmDelete(channel, target)));
            return;
        }
        if body == original.body {
            return;
        }
        let mut content = MessageContent { body, ..Default::default() };
        if state.settings.peek().link_previews
            && let Some(url) = preview::first_link(&content.body)
        {
            content.embeds = original.embeds.into_iter().filter(|e| e.url == url).collect();
        }
        outbox::enqueue(state, channel, content, Vec::new(), Some(target));
        return;
    }
    if body.is_empty() && c.files.is_empty() {
        return;
    }
    state.composer.write().remove(&channel);
    state.save_draft(channel);
    let content = MessageContent { body, reply_to: c.reply_to, ..Default::default() };
    outbox::enqueue(state, channel, content, c.files, None);
}

/// The last message I can edit, for the Up key.
fn last_own_message(state: AppState, channel: ChannelId) -> Option<MessageId> {
    let me = state.me()?;
    state
        .messages
        .peek()
        .get(&channel)?
        .iter()
        .rev()
        .find(|m| !m.leaving && m.author == me && m.content.as_ref().is_some_and(|c| c.poll.is_empty()))
        .map(|m| m.id)
}

/// The `id` of a channel's message box.
pub fn composer_id(channel: ChannelId) -> String {
    format!("composer-{channel}")
}

/// Puts the cursor back into a channel's message box (at the end).
pub fn focus_composer(channel: ChannelId) {
    blitz_dom::input_editing::request_focus(&composer_id(channel));
    blitz_shell::canvas_frames::request_frame();
}

/// A suggestion while typing `@`, `#` or `:`.
#[derive(Clone, PartialEq)]
struct Suggestion {
    label: String,
    detail: String,
    kind: SuggestionKind,
}

#[derive(Clone, Copy, PartialEq)]
enum SuggestionKind {
    Mention(crate::mentions::Token, bool),
    Emoji(&'static str),
    Custom(sivryn_client_core::protocol::FileId),
}

fn suggestions(state: AppState, channel: ChannelId, draft: &str) -> Vec<Suggestion> {
    use crate::mentions::Token;
    if crate::markdown::typing_code(draft) {
        return vec![];
    }
    if let Some((typed, _)) = emoji::query(draft) {
        let custom = custom_emoji::available(state, channel);
        let needle = typed.to_ascii_lowercase();
        let server = custom.into_iter().filter(|e| e.name.contains(&needle)).map(|e| Suggestion {
            label: format!(":{}:", e.name),
            detail: t("custom.title").into(),
            kind: SuggestionKind::Custom(e.file_id),
        });
        let standard = emoji::search(typed).into_iter().filter_map(|entry| {
            Some(Suggestion {
                label: format!(":{}:", emoji::shortcode(entry.emoji)?),
                detail: String::new(),
                kind: SuggestionKind::Emoji(entry.emoji),
            })
        });
        return server.chain(standard).take(6).collect();
    }
    let Some((trigger, typed, _)) = crate::mentions::query(draft) else { return Vec::new() };
    let typed = typed.to_lowercase();
    let guild = state.guild_of(channel);
    let matches = |name: &str, extra: &str| {
        typed.is_empty() || name.to_lowercase().contains(&typed) || extra.to_lowercase().contains(&typed)
    };
    let mut out: Vec<Suggestion> = Vec::new();
    if trigger == '@' {
        let people: Vec<(UserId, String)> = match guild {
            Some(g) => state
                .members
                .read()
                .get(&g)
                .map(|l| l.iter().map(|m| (m.user.id, m.user.username.clone())).collect())
                .unwrap_or_default(),
            None => state
                .dm(channel)
                .map(|d| d.members.iter().map(|u| (u.id, u.username.clone())).collect())
                .unwrap_or_default(),
        };
        for (id, username) in people {
            let name = state.display_name_in(guild, id);
            if matches(&name, &username) {
                out.push(Suggestion {
                    label: format!("@{name}"),
                    kind: SuggestionKind::Mention(Token::User(id), false),
                    detail: format!("@{username}"),
                });
            }
        }
        // Names that start with what was typed first, then alphabetical.
        out.sort_by_key(|s| (!s.label[1..].to_lowercase().starts_with(&typed), s.label.to_lowercase()));
    } else if let Some(g) = guild {
        let channels: Vec<sivryn_client_core::protocol::model::Channel> =
            state.guilds.read().iter().find(|x| x.guild.id == g).map(|x| x.channels.clone()).unwrap_or_default();
        for c in channels.into_iter().filter(|c| matches!(c.kind, ChannelKind::Text | ChannelKind::Voice)) {
            if matches(&c.name, "") {
                out.push(Suggestion {
                    label: format!("#{}", c.name),
                    kind: SuggestionKind::Mention(Token::Channel(c.id), c.kind == ChannelKind::Voice),
                    detail: String::new(),
                });
            }
        }
    }
    out.truncate(8);
    out
}

/// Puts a suggestion in place of what is being typed.
fn pick_suggestion(mut state: AppState, channel: ChannelId, suggestion: &Suggestion) {
    let mut all = state.composer.write();
    let c = all.entry(channel).or_default();
    match suggestion.kind {
        SuggestionKind::Custom(_) => {
            let Some((_, start)) = emoji::query(&c.draft) else { return };
            c.draft.replace_range(start.., &suggestion.label);
        }
        SuggestionKind::Emoji(glyph) => {
            let Some((_, start)) = emoji::query(&c.draft) else { return };
            c.draft.replace_range(start.., glyph);
        }
        SuggestionKind::Mention(token, _) => {
            let Some((_, _, start)) = crate::mentions::query(&c.draft) else { return };
            c.draft.truncate(start);
            c.draft.push_str(&suggestion.label);
            c.draft.push(' ');
            if !c.mentions.iter().any(|m| m.label == suggestion.label) {
                c.mentions.push(crate::mentions::Picked { label: suggestion.label.clone(), token });
            }
        }
    }
    drop(all);
    state.save_draft(channel);
    focus_composer(channel);
}

#[component]
fn ComposerView(channel: ChannelId, name: String, kind: ChannelKind) -> Element {
    let mut state = use_context::<AppState>();
    let composer = state.composer.read().get(&channel).cloned().unwrap_or_default();
    let mut selection = use_signal(|| None::<(usize, usize)>);
    let mut read_selection = move || {
        selection.set(blitz_dom::input_editing::selected_range());
    };
    // Escape dismisses suggestions until the draft changes.
    let mut selected = use_signal(|| 0usize);
    let last_typing = use_signal(|| None::<std::time::Instant>);
    let mut dismissed = use_signal(|| None::<String>);
    let picker_open = matches!(*state.picker.read(),Some(emoji_picker::PickerTarget::Composer(ch,_)) if ch==channel);
    let found = if picker_open || dismissed.read().as_deref() == Some(composer.draft.as_str()) {
        Vec::new()
    } else {
        suggestions(state, channel, &composer.draft)
    };
    let popup = !found.is_empty();
    let current = (*selected.read()).min(found.len().saturating_sub(1));
    let found_for_keys = found.clone();
    let placeholder = match kind {
        ChannelKind::Dm | ChannelKind::Group => format!("{} {name}", t("chat.message_to")),
        _ => format!("{} #{name}", t("chat.message_to")),
    };
    let reply_name = composer.reply_to.and_then(|id| {
        state
            .messages
            .read()
            .get(&channel)
            .and_then(|l| l.iter().find(|m| m.id == id))
            .map(|m| state.display_name_in(state.guild_of(channel), m.author))
            .or_else(|| {
                state
                    .session
                    .peek()
                    .as_ref()?
                    .store
                    .record(id)
                    .ok()?
                    .map(|m| state.display_name_in(state.guild_of(channel), m.author))
            })
    });
    let drag = *state.drag_over.read();
    let mut cancel = move || {
        let mut all = state.composer.write();
        let c = all.entry(channel).or_default();
        if c.editing.is_some() {
            drop(all);
            state.restore_draft(channel);
        } else {
            c.reply_to = None;
            drop(all);
            state.save_draft(channel);
        }
    };

    rsx! {
        div { class: "composer-wrap",
            super::comfort::TypingLine { channel }
            if let Some(name) = reply_name {
                div { class: "composer-bar",
                    span {
                        "{t(\"chat.replying_to\")} "
                        strong { "{name}" }
                    }
                    div { class: "bar-close", onclick: move |_| cancel(),
                        Svg { icon: Icon::X, size: 14 }
                    }
                }
            }
            if composer.editing.is_some() {
                div { class: "composer-bar",
                    span { {t("chat.editing")} }
                    span { class: "muted small", {t("chat.editing_hint")} }
                    div { class: "bar-close", onclick: move |_| cancel(),
                        Svg { icon: Icon::X, size: 14 }
                    }
                }
            }
            if composer.pasting.is_some() {
                div { class: "muted small", {t("chat.pasting")} }
            }
            if !composer.files.is_empty() {
                div { class: "pending-files",
                    for (i, f) in composer.files.iter().enumerate() {
                        div {
                            key: "{std::sync::Arc::as_ptr(&f.bytes) as usize}",
                            class: "pending-file",
                            div { class: "pending-icon",
                                if f.is_image() && f.thumbnail.is_some() {
                                    PendingPreview { file: f.clone(), channel }
                                } else if f.is_image() {
                                    Svg { icon: Icon::Image, size: 26 }
                                } else {
                                    Svg { icon: Icon::File, size: 26 }
                                }
                            }
                            div { class: "pending-name", "{f.name}" }
                            div { class: "muted small", "{files::human_size(f.bytes.len() as u64)}" }
                            div {
                                class: "pending-remove",
                                "data-tooltip": t("common.remove"),
                                onclick: move |_| {
                                    if let Some(c) = state.composer.write().get_mut(&channel)
                                        && i < c.files.len()
                                    {
                                        c.files.remove(i);
                                    }
                                },
                                Svg { icon: Icon::Trash, size: 15 }
                            }
                        }
                    }
                }
            }
            if popup {
                div { class: "mention-popup",
                    for (i, sug) in found.iter().cloned().enumerate() {
                        div {
                            key: "{i}",
                            class: if i == current { "mention-option active" } else { "mention-option" },
                            onmousemove: move |_| {
                                if *selected.peek() != i {
                                    selected.set(i);
                                }
                            },
                            onclick: {
                                let sug = sug.clone();
                                move |_| {
                                    pick_suggestion(state, channel, &sug);
                                    selected.set(0);
                                }
                            },
                            match sug.kind {
                                SuggestionKind::Custom(file) => rsx! {
                                    span { "data-tooltip": "{sug.label}",
                                        custom_emoji::Glyph { file, size: 24 }
                                    }
                                },
                                SuggestionKind::Emoji(glyph) => rsx! {
                                    span { class: "mention-icon emoji", "{glyph}" }
                                },
                                SuggestionKind::Mention(crate::mentions::Token::User(id), _) => rsx! {
                                    Avatar { name: sug.label[1..].to_string(), id: Some(id), size: 24 }
                                },
                                SuggestionKind::Mention(_, voice) => rsx! {
                                    span { class: "mention-icon",
                                        if voice {
                                            Svg { icon: Icon::Volume, size: 16 }
                                        } else {
                                            Svg { icon: Icon::Hash, size: 16 }
                                        }
                                    }
                                },
                            }
                            span { class: "mention-label", "{sug.label}" }
                            span { class: "muted small", "{sug.detail}" }
                        }
                    }
                }
            }
            if let Some(range) = *selection.read() {
                div { class: "format-tools",
                    for (tag, icon, label) in [
                        ("**", Icon::Bold, "format.bold"),
                        ("*", Icon::Italic, "format.italic"),
                        ("~~", Icon::Strikethrough, "format.strike"),
                        ("`", Icon::Code, "format.code"),
                        (">", Icon::Quote, "format.quote"),
                        ("||", Icon::EyeOff, "format.spoiler"),
                    ]
                    {
                        button {
                            class: "icon-button",
                            "data-tooltip": t(label),
                            aria_label: t(label),
                            onmousedown: move |e| {
                                e.prevent_default();
                                let draft = state
                                    .composer
                                    .peek()
                                    .get(&channel)
                                    .and_then(|c| crate::markdown::wrap(&c.draft, range, tag));
                                if let Some(draft) = draft {
                                    state.composer.write().entry(channel).or_default().draft = draft;
                                    state.save_draft(channel);
                                }
                                selection.set(None);
                                focus_composer(channel);
                            },
                            Svg { icon, size: 16 }
                        }
                    }
                }
            }
            div { class: "composer-anchor",
                div { class: if drag { "composer drop" } else { "composer" },
                    if kind == ChannelKind::Voice && composer.editing.is_none() {
                        button {
                            class: "composer-button",
                            "data-tooltip": t("chat.more"),
                            aria_label: t("chat.more"),
                            onclick: move |e| {
                                let at = e.client_coordinates();
                                menu::open(
                                    state,
                                    at.x,
                                    at.y,
                                    vec![
                                        menu::MenuItem::action(
                                            t("chat.attach"),
                                            Icon::File,
                                            menu::MenuAction::Attach(channel),
                                        ),
                                        menu::MenuItem::action(
                                            t("poll.new"),
                                            Icon::Poll,
                                            menu::MenuAction::Poll(channel),
                                        ),
                                        menu::MenuItem::action(
                                            t("note.title"),
                                            Icon::Mic,
                                            menu::MenuAction::Note(channel),
                                        ),
                                    ],
                                );
                            },
                            Svg { icon: Icon::CirclePlus, size: 20 }
                        }
                    } else {
                        button {
                            class: "composer-button",
                            "data-tooltip": t("chat.attach"),
                            aria_label: t("chat.attach"),
                            onclick: move |_| pick_files(state, channel),
                            Svg { icon: Icon::CirclePlus, size: 20 }
                        }
                    }
                    if drag {
                        span { class: "drop-hint",
                            Svg { icon: Icon::Upload, size: 16 }
                            {t("chat.drop_here")}
                        }
                    } else {
                        // Grows with its text; Enter sends, Shift+Enter starts a new line.
                        textarea {
                            "data-autogrow": "true",
                            rows: "1",
                            // Opening a chat puts the cursor here (the view is
                            // rebuilt per channel, so this applies to each one).
                            autofocus: "true",
                            id: "{composer_id(channel)}",
                            onmousedown: move |e| {
                                if let Some((x, y)) = super::menu::right_click(&e) {
                                    e.stop_propagation();
                                    super::menu::open(state, x, y, super::menu::text_input_items());
                                }
                            },
                            onmouseup: move |_| read_selection(),
                            onkeyup: move |_| read_selection(),
                            value: "{composer.draft}",
                            placeholder: "{placeholder}",
                            oninput: move |e| {
                                selection.set(None);
                                let text = crate::markdown::continue_list(
                                    e.value(),
                                    &state
                                        .composer
                                        .peek()
                                        .get(&channel)
                                        .map(|c| c.draft.clone())
                                        .unwrap_or_default(),
                                );
                                let draft = if text.ends_with(':') { emoji::expand(&text) } else { text };
                                super::comfort::typing(state, channel, last_typing, !draft.trim().is_empty());
                                state.composer.write().entry(channel).or_default().draft = draft;
                                state.save_draft(channel);
                                selected.set(0);
                            },
                            onkeydown: move |e| match e.key() {
                                Key::Character(
                                    key,
                                ) if key.eq_ignore_ascii_case("v") && e.modifiers().contains(Modifiers::CONTROL)
                                    && !e.modifiers().intersects(Modifiers::ALT | Modifiers::SHIFT) => {
                                    super::clipboard::paste(state, channel, e);
                                }
                                Key::ArrowDown if !found_for_keys.is_empty() => {
                                    e.prevent_default();
                                    selected.set((current + 1) % found_for_keys.len());
                                }
                                Key::ArrowUp if !found_for_keys.is_empty() => {
                                    e.prevent_default();
                                    selected.set((current + found_for_keys.len() - 1) % found_for_keys.len()); // Sent, not a new line in the box.
                                }
                                Key::Enter
                                | Key::Tab if !found_for_keys.is_empty() && !e.modifiers().shift() => {
                                    e.prevent_default();
                                    if let Some(sug) = found_for_keys.get(current) {
                                        pick_suggestion(state, channel, sug);
                                    }
                                    selected.set(0);
                                }
                                Key::Escape if !found_for_keys.is_empty() => {
                                    let draft = state.composer.peek().get(&channel).map(|c| c.draft.clone());
                                    dismissed.set(draft);
                                }
                                Key::Enter if !e.modifiers().shift() => {
                                    e.prevent_default();
                                    super::comfort::typing(state, channel, last_typing, false);
                                    send(state, channel);
                                }
                                Key::Escape => cancel(),
                                Key::ArrowUp => {
                                    let empty = state
                                        .composer
                                        .peek()
                                        .get(&channel)
                                        .is_none_or(|c| c.draft.is_empty());
                                    if empty && let Some(id) = last_own_message(state, channel) {
                                        start_edit(state, channel, id);
                                    }
                                }
                                _ => {}
                            },
                        }
                    }
                    if composer.editing.is_none() {
                        if kind != ChannelKind::Voice {
                            button {
                                class: "composer-button",
                                "data-tooltip": t("note.title"),
                                aria_label: t("note.title"),
                                onclick: move |_| state.modal.set(Some(Modal::Note(channel))),
                                Svg { icon: Icon::Mic, size: 18 }
                            }
                            button {
                                class: "composer-button",
                                "data-tooltip": t("poll.new"),
                                aria_label: t("poll.new"),
                                onclick: move |_| state.modal.set(Some(Modal::Poll(channel))),
                                Svg { icon: Icon::Poll, size: 18 }
                            }
                        }
                        emoji_picker::PickerButton { channel, page: emoji_picker::Page::Gifs }
                    }
                    emoji_picker::PickerButton { channel, page: emoji_picker::Page::Emoji }
                    div {
                        class: "send-button",
                        onclick: move |_| {
                            super::comfort::typing(state, channel, last_typing, false);
                            send(state, channel);
                        },
                        Svg { icon: Icon::Send, size: 18 }
                    }
                }
                if picker_open && kind != ChannelKind::Voice {
                    emoji_picker::EmojiPicker {}
                }
            }
        }
    }
}

/// "Delete message?" dialog.
#[component]
pub fn ConfirmDelete(channel: ChannelId, message: MessageId) -> Element {
    let mut state = use_context::<AppState>();
    let preview = state
        .messages
        .read()
        .get(&channel)
        .and_then(|l| l.iter().find(|m| m.id == message).map(|m| excerpt(state, m)))
        .unwrap_or_default();
    rsx! {
        div { class: "overlay", onclick: move |_| state.modal.set(None),
            div { class: "dialog", onclick: move |e| e.stop_propagation(),
                div { class: "dialog-header",
                    h2 { {t("chat.delete_title")} }
                    IconButton { icon: Icon::X, size: 18, onclick: move |_| state.modal.set(None) }
                }
                p { class: "muted", {t("chat.delete_hint")} }
                if !preview.is_empty() {
                    div { class: "delete-preview", "{preview}" }
                }
                div { class: "dialog-actions",
                    button { class: "button ghost", onclick: move |_| state.modal.set(None), {t("common.cancel")} }
                    button { class: "button danger", onclick: move |_| delete(state, channel, message), {t("menu.delete")} }
                }
            }
        }
    }
}

fn local(ms: i64) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(ms).single()
}

fn starts_day(list: &[&ChatMessage], i: usize) -> bool {
    let day = |m: &ChatMessage| local(m.created_at).map(|d| d.date_naive());
    i == 0 || day(list[i]) != day(list[i - 1])
}

fn continues_group(list: &[&ChatMessage], i: usize) -> bool {
    i > 0
        && !starts_day(list, i)
        && list[i].author == list[i - 1].author
        && list[i].created_at - list[i - 1].created_at < GROUP_WINDOW_MS
}

pub(super) fn time_label(ms: i64) -> String {
    local(ms).map(|d| d.format("%H:%M").to_string()).unwrap_or_default()
}

pub(super) fn day_label(ms: i64) -> String {
    let Some(d) = local(ms) else { return String::new() };
    let today = Local::now().date_naive();
    match (today - d.date_naive()).num_days() {
        0 => t("chat.today").into(),
        1 => t("chat.yesterday").into(),
        _ => d.format("%d.%m.%Y").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_ui::{click, wait_for};
    #[test]
    fn loaded_media_preserves_caption_code_and_other_links() {
        let body = "Foto https://img.test/x.png! `https://img.test/x.png` https://a.test";
        assert_eq!(
            super::caption(body, |url| url == "https://img.test/x.png"),
            "Foto ! `https://img.test/x.png` https://a.test"
        );
        assert_eq!(super::caption(body, |_| false), body);
    }
    use super::*;
    use sivryn_client_core::protocol::model::MessageKind;

    #[test]
    fn reaction_labels_include_the_shortcode_and_every_name() {
        let by = t("emoji.reaction_by");
        assert_eq!(reaction_tip("😄", &["Ada".into(), "Kim".into()]), format!(":smile: {by} Ada, Kim"));
    }

    fn test_chat() -> (dioxus_native::DioxusDocument, AppState, ChannelId) {
        use dioxus_native::DioxusDocument;
        use sivryn_client_core::protocol::{api::DmChannel, model::Channel};

        fn chat() -> Element {
            let mut state = super::super::use_app_state(crate::settings::Settings::default);
            use_context_provider(|| state);
            let channel = use_hook(move || {
                let id = ChannelId::new();
                state.channel.set(Some(id));
                state.dms.write().push(DmChannel {
                    channel: Channel {
                        id,
                        guild_id: None,
                        name: "test".into(),
                        kind: ChannelKind::Dm,
                        position: 0,
                        e2ee: true,
                        category_id: None,
                        overwrites: vec![],
                    },
                    members: Vec::new(),
                });
                id
            });
            rsx! {
                style { {super::super::STYLE} }
                div {
                    class: "root theme-dark",
                    onmousedown: move |_| emoji_picker::dismiss(state),
                    ChatView { channel }
                    if *state.modal.read() == Some(Modal::Inbox) {
                        super::super::inbox::Inbox {}
                    }
                }
            }
        }

        let mut doc = DioxusDocument::new(VirtualDom::new(chat), Default::default());
        doc.initial_build();
        doc.viewport_mut().window_size = (1024, 720);
        let state = doc.vdom.in_scope(ScopeId::APP, consume_context::<AppState>);
        let channel = state.channel.peek().unwrap();
        (doc, state, channel)
    }

    fn bounds(doc: &dioxus_native::DioxusDocument, selector: &str) -> (f32, f32, f32, f32) {
        let node = doc.get_node(doc.query_selector(selector).unwrap().expect(selector)).unwrap();
        let pos = node.absolute_position(0., 0.);
        let size = node.final_layout.size;
        (pos.x, pos.y, pos.x + size.width, pos.y + size.height)
    }

    #[tokio::test]
    async fn composer_pickers_align_with_the_editor_when_members_are_visible() {
        let (mut doc, mut state, channel) = test_chat();
        doc.viewport_mut().window_size = (1152, 780);
        state.dms.write()[0].channel.kind = ChannelKind::Group;
        state.settings.write().member_list = true;
        state.groups_ready.write().insert(channel);
        wait_for(&mut doc, ".gif-open").await;
        let editor = bounds(&doc, ".composer");
        assert!(editor.2 < 1000., "members must be visible: {editor:?}");
        for button in [".gif-open", ".emoji-open"] {
            click(&mut doc, button);
            let panel = bounds(&doc, ".emoji-picker");
            assert!((panel.2 - editor.2).abs() < 1. && panel.3 <= editor.1, "{panel:?} {editor:?}");
        }
    }

    #[tokio::test]
    async fn pickers_fit_above_multiline_drafts_and_inbox_tabs_fit_the_minimum_window() {
        let (mut doc, mut state, channel) = test_chat();
        doc.viewport_mut().window_size = (900, 560);
        state.groups_ready.write().insert(channel);
        let draft = "One\nTwo\nThree\nFour\nFive\nSix\nSeven\nEight\nNine\nTen";
        state.composer.write().entry(channel).or_default().draft = draft.to_owned();
        wait_for(&mut doc, ".gif-open").await;
        click(&mut doc, ".gif-open");
        wait_for(&mut doc, ".gif-offline").await;
        click(&mut doc, ".gif-offline .text-action");
        assert!(doc.query_selector(".gif-setup").unwrap().is_some());
        let editor = bounds(&doc, ".composer");
        for picker in [None, Some(".emoji-open")] {
            if let Some(selector) = picker {
                click(&mut doc, selector);
            }
            let panel = bounds(&doc, ".emoji-picker");
            assert!(panel.0 >= 0. && panel.1 >= 0. && panel.2 <= 900. && panel.3 <= editor.1, "{panel:?} {editor:?}");
            assert!(panel.3 - panel.1 > 200.);
            // DMs have no guild sticker library.
            assert!(doc.query_selector(".picker-tabs .panel-tab:nth-child(3)").unwrap().is_none());
        }
        click(&mut doc, ".emoji-open");
        assert!(state.picker.peek().is_none());
        assert_eq!(state.composer.peek()[&channel].draft, draft);
        click(&mut doc, ".inbox-button");
        wait_for(&mut doc, ".inbox-panel .panel-empty h3").await;
        let panel = bounds(&doc, ".inbox-panel");
        let first = bounds(&doc, ".inbox-sections button:first-child");
        let last = bounds(&doc, ".inbox-sections button:last-child");
        assert!(panel.0 >= 0. && panel.2 <= 900. && panel.3 <= 560.);
        assert!((first.1 - last.1).abs() < 1. && last.2 <= panel.2);
        click(&mut doc, ".scope-button");
        // No server option in a direct message.
        assert!(doc.query_selector(".scope-option:nth-child(4)").unwrap().is_none());
        click(&mut doc, ".scope-option:nth-child(3)");
        wait_for(&mut doc, ".inbox-panel .panel-empty button").await;
        super::super::close_topmost(state);
        assert!(state.modal.peek().is_none());
    }

    #[tokio::test]
    async fn native_jump_into_a_long_channel_and_back_to_latest() {
        use crate::messages::Record;
        use blitz_dom::Document;
        let (mut doc, mut state, channel) = test_chat();
        let author = UserId::new();
        let records = (0..650)
            .map(|i| Record {
                id: MessageId::new(),
                author,
                created_at: i,
                kind: MessageKind::Message,
                target: None,
                content: Some(MessageContent { body: format!("Line #{i}."), ..Default::default() }),
            })
            .collect::<Vec<_>>();
        let rows = fold(&records);
        let id = rows[30].id;
        state.messages.write().insert(channel, rows);
        while doc.poll(None) {}
        doc.resolve(0.);
        let list = doc.query_selector(".messages").unwrap().unwrap();
        assert!(doc.get_node(list).unwrap().text_content().contains("Line #649."));
        assert!(!doc.get_node(list).unwrap().text_content().contains("Line #30."));
        state.jump.set(Some((channel, id)));
        for _ in 0..5 {
            while doc.poll(None) {}
            tokio::task::yield_now().await;
        }
        doc.resolve(1.);
        let hit = doc.query_selector(".msg.highlight").unwrap().unwrap();
        assert!(doc.get_node(hit).unwrap().text_content().contains("Line #30."));
        let y = doc.get_node(hit).unwrap().absolute_position(0., 0.).y;
        assert!((0.0..720.).contains(&y), "jump offset {y}");
        assert!(!doc.get_node(list).unwrap().text_content().contains("Line #649."));
        click(&mut doc, ".jump-latest");
        while doc.poll(None) {}
        doc.resolve(1.3);
        assert!(doc.get_node(list).unwrap().text_content().contains("Line #649."));
    }

    #[tokio::test]
    async fn reaction_strip_moves_the_history_and_waits_for_the_last_fade() {
        use crate::messages::Record;
        use blitz_dom::Document;
        use dioxus_native::DioxusDocument;
        use sivryn_client_core::protocol::model::Reaction;

        let (mut doc, mut state, channel) = test_chat();
        let author = UserId::new();
        let records = [0, 1, 2].map(|created_at| Record {
            id: MessageId::new(),
            author,
            created_at,
            kind: MessageKind::Message,
            target: None,
            content: Some(MessageContent { body: "Test".into(), ..Default::default() }),
        });
        state.messages.write().insert(channel, fold(&records));
        let resolve = |doc: &mut DioxusDocument, now| {
            while doc.poll(None) {}
            doc.resolve(now);
        };
        let mut react = |doc: &mut DioxusDocument, now, who, glyph: &str, remove| {
            let reaction = Reaction { emoji: glyph.into(), remove };
            state.messages.write().get_mut(&channel).unwrap()[1].apply(&Record {
                id: MessageId::new(),
                author: who,
                created_at: 4,
                kind: MessageKind::Reaction,
                target: Some(records[1].id),
                content: Some(MessageContent { reaction: Some(reaction), ..Default::default() }),
            });
            resolve(doc, now);
        };
        let positions = |doc: &DioxusDocument| {
            let ids = doc.query_selector_all(".msg-body").unwrap();
            [0, 1, 2].map(|i| doc.get_node(ids[i]).unwrap().absolute_position(0.0, 0.0).y)
        };
        let badge = |doc: &DioxusDocument| doc.query_selector(".reaction:not(.add)").unwrap().unwrap();
        let opacity =
            |doc: &DioxusDocument| doc.get_node(badge(doc)).unwrap().primary_styles().unwrap().get_effects().opacity;
        resolve(&mut doc, 0.0);
        let rest = positions(&doc);
        react(&mut doc, 1.0, author, "😄", false);
        assert_eq!(positions(&doc), rest);
        assert_eq!(opacity(&doc), 0.0);
        doc.frame_presented(1.0, 1.12);
        doc.resolve_animation_frame(1.17);
        let mid = positions(&doc);
        assert!(opacity(&doc) > 0.0 && opacity(&doc) < 1.0);
        doc.resolve_animation_frame(1.4);
        let raised = positions(&doc);
        for i in [0, 1] {
            assert!(raised[i] < mid[i] && mid[i] < rest[i]);
        }
        assert_eq!(rest[2], raised[2]);
        assert_eq!(rest[2], mid[2]);
        let other = UserId::new();
        react(&mut doc, 2.0, other, "😄", false);
        assert!(doc.get_node(badge(&doc)).unwrap().text_content().contains('2'));
        doc.resolve_animation_frame(2.2);
        react(&mut doc, 2.3, other, "😄", true);
        assert!(doc.get_node(badge(&doc)).unwrap().text_content().contains('1'));
        assert!(doc.is_animating());
        doc.resolve_animation_frame(2.5);
        assert_eq!(positions(&doc), raised);

        react(&mut doc, 3.0, author, "🔥", false);
        doc.resolve_animation_frame(3.2);
        let fire = doc.query_selector_all(".reaction").unwrap()[1];
        let x = |doc: &DioxusDocument| doc.get_node(fire).unwrap().absolute_position(0.0, 0.0).x;
        let right = x(&doc);
        react(&mut doc, 3.3, author, "😄", true);
        doc.resolve_animation_frame(3.36);
        assert!(opacity(&doc) > 0.0 && opacity(&doc) < 1.0);
        doc.resolve_animation_frame(3.5);
        resolve(&mut doc, 3.51);
        assert_eq!(badge(&doc), fire);
        assert_eq!(opacity(&doc), 1.0);
        assert_eq!(x(&doc), right);
        doc.resolve_animation_frame(3.55);
        let between = x(&doc);
        doc.resolve_animation_frame(3.7);
        assert!(x(&doc) < between && between < right);
        assert_eq!(positions(&doc), raised);

        // Interrupt an exit. Its stale notification must not close the new badge.
        react(&mut doc, 4.0, author, "🔥", true);
        doc.resolve_animation_frame(4.05);
        let fading = opacity(&doc);
        react(&mut doc, 4.05, author, "🔥", false);
        assert!((opacity(&doc) - fading).abs() < 0.01, "reversal from {fading} to {}", opacity(&doc));
        doc.resolve_animation_frame(4.3);
        resolve(&mut doc, 4.4);
        assert_eq!(opacity(&doc), 1.0);
        react(&mut doc, 5.0, author, "🔥", true);
        doc.resolve_animation_frame(5.2);
        resolve(&mut doc, 5.21);
        assert!(doc.query_selector(".reactions").unwrap().is_none());
        assert_eq!(positions(&doc), raised);
        doc.resolve_animation_frame(5.26);
        assert!((raised[1]..rest[1]).contains(&positions(&doc)[1]));
        doc.resolve_animation_frame(5.5);
        assert_eq!(positions(&doc), rest);
        assert!(!doc.is_animating());
    }

    #[tokio::test]
    async fn live_chat_fades_from_the_first_presented_frame_until_confirmed_removal() {
        use crate::messages::{Record, merge};
        use blitz_dom::Document;
        use dioxus_native::DioxusDocument;

        let (mut doc, mut state, channel) = test_chat();
        let author = UserId::new();
        let record = |created_at| Record {
            id: MessageId::new(),
            author,
            created_at,
            kind: MessageKind::Message,
            target: None,
            content: Some(MessageContent { body: "Test 😄".into(), ..Default::default() }),
        };
        let opacity =
            |doc: &DioxusDocument, id| doc.get_node(id).unwrap().primary_styles().unwrap().get_effects().opacity;
        state.messages.write().insert(channel, fold(&[record(0)]));
        while doc.poll(None) {}
        doc.resolve(0.0);
        assert!(doc.query_selector(".arriving").unwrap().is_none());

        for (i, selector) in [".msg.grouped.arriving", ".msg.arriving", ".msg-wrap.arriving"].iter().enumerate() {
            let now = 1.0 + 2.0 * i as f64;
            let sent = record(if i == 0 { 1 } else { GROUP_WINDOW_MS });
            let id = sent.id;
            state.settings.write().appearance.compact = i == 2;
            while doc.poll(None) {}
            doc.resolve(now - 0.1);
            let previous_y = |doc: &DioxusDocument| {
                let prev = doc.query_selector(".msg").unwrap().unwrap();
                doc.get_node(prev).unwrap().absolute_position(0.0, 0.0).y
            };
            let resting = previous_y(&doc);
            merge(state.messages.write().get_mut(&channel).unwrap(), [sent], Delivery::Live);
            while doc.poll(None) {}
            doc.resolve(now);
            let row = doc.query_selector(selector).unwrap().expect(selector);
            assert_eq!(opacity(&doc, row), 0.0);
            assert!((previous_y(&doc) - resting).abs() <= 1.0);
            // A long initial layout must not consume the actual fade.
            doc.frame_presented(now, now + 0.15);
            doc.resolve_animation_frame(now + 0.2);
            assert!((0.05..0.8).contains(&opacity(&doc, row)));
            assert!(previous_y(&doc) < resting);
            if i != 1 {
                doc.resolve_animation_frame(now + 0.4);
                assert_eq!(opacity(&doc, row), 1.0);
            }
            // Interrupt an entrance halfway. The exit must start from the
            // opacity actually presented, without a flash at full brightness.
            let before = opacity(&doc, row);
            let delete_at = if i == 1 { now + 0.21 } else { now + 0.45 };
            doc.vdom.in_scope(ScopeId::APP, || state.on_message_deleted(channel, id));
            while doc.poll(None) {}
            doc.resolve(delete_at);
            assert_eq!(doc.query_selector(".leaving").unwrap(), Some(row));
            let start = opacity(&doc, row);
            assert!((before - start).abs() < 0.01, "{selector} changed from {before} to {start}");
            doc.frame_presented(delete_at, delete_at + 0.12);
            let mut last = start;
            for step in 0..=8 {
                doc.resolve_animation_frame(delete_at + 0.12 + 0.01 * step as f64);
                let alpha = opacity(&doc, row);
                assert!(alpha <= last, "{selector} flashed from {last} to {alpha}");
                last = alpha;
            }
            let fraction = last / start;
            assert!((0.35..0.65).contains(&fraction), "{selector} fraction {fraction}");
            doc.vdom.in_scope(ScopeId::APP, || state.on_message_deleted(channel, id));
            while doc.poll(None) {}
            assert_eq!(state.messages.peek()[&channel].len(), 2);
            doc.resolve_animation_frame(delete_at + 0.3);
            assert_eq!(opacity(&doc, row), 0.0);
            let raised = previous_y(&doc);
            while doc.poll(None) {}
            doc.resolve(now + 0.8);
            assert_eq!(state.messages.peek()[&channel].len(), 1);
            assert!(doc.query_selector(".leaving").unwrap().is_none());
            assert!((previous_y(&doc) - raised).abs() <= 1.0);
            assert!(doc.is_animating());
            doc.resolve_animation_frame(now + 0.85);
            assert!(previous_y(&doc) > raised && previous_y(&doc) < resting);
            doc.resolve_animation_frame(now + 0.99);
            assert_eq!(previous_y(&doc), resting);
            assert!(!doc.is_animating());
        }

        // Deleting a group's first message adds a header to the next one.
        // Its text should stay visible without jumping down by the header height.
        state.settings.write().appearance.compact = false;
        let first = state.messages.peek()[&channel][0].id;
        merge(state.messages.write().get_mut(&channel).unwrap(), [record(1)], Delivery::Live);
        while doc.poll(None) {}
        doc.resolve(7.0);
        doc.resolve_animation_frame(7.3);
        let last_text_y = |doc: &DioxusDocument| {
            let id = *doc.query_selector_all(".msg-body").unwrap().last().unwrap();
            doc.get_node(id).unwrap().absolute_position(0.0, 0.0).y
        };
        let text_y = last_text_y(&doc);
        doc.vdom.in_scope(ScopeId::APP, || state.on_message_deleted(channel, first));
        while doc.poll(None) {}
        doc.resolve(7.4);
        doc.resolve_animation_frame(7.6);
        while doc.poll(None) {}
        doc.resolve(7.7);
        assert_eq!(state.messages.peek()[&channel].len(), 1);
        let remaining = doc.query_selector(".msg").unwrap().unwrap();
        assert_eq!(opacity(&doc, remaining), 1.0);
        assert!((last_text_y(&doc) - text_y).abs() <= 1.0);
        doc.resolve_animation_frame(7.9);
        assert!(!doc.is_animating());
    }

    async fn live_chat() -> Option<(dioxus_native::DioxusDocument, AppState, ChannelId, crate::session::Session)> {
        use blitz_dom::Document;
        use dioxus_native::DioxusDocument;
        use tokio::time::{Duration, sleep, timeout};

        let instance = std::env::var("SIVRYN_TEST_INSTANCE").ok()?;
        let session = chat::tests::session(&instance, "motion").await;
        let guild = session.api.create_guild("Test", "Chat", "Voice").await.unwrap();
        let channel = guild.channels.iter().find(|c| c.kind == ChannelKind::Text).unwrap().id;
        fn view() -> Element {
            let state = super::super::use_app_state(crate::settings::Settings::default);
            use_context_provider(|| state);
            let channel = *state.channel.read();
            rsx! {
                style { {super::super::STYLE} }
                div {
                    class: "root theme-dark",
                    onmousedown: move |_| emoji_picker::dismiss(state),
                    if let Some(channel) = channel {
                        ChatView { channel }
                    }
                    if state.viewer.read().is_some() {
                        super::super::media::ImageViewer {}
                    }
                    if let Some(Modal::Switcher) = *state.modal.read() {
                        super::super::comfort::Switcher {}
                    }
                    super::super::crop::CropDialog {}
                    if emoji_picker::floating(state) {
                        emoji_picker::EmojiPicker {}
                    }
                    if *state.modal.read() == Some(Modal::Inbox) {
                        super::super::inbox::Inbox {}
                    }
                    if let Some(Modal::Gallery(ch)) = *state.modal.read() {
                        super::super::history_view::HistoryDialog { channel: ch, pins: false, gallery: true }
                    }
                    if let Some(Modal::History(ch, pins)) = *state.modal.read() {
                        super::super::history_view::HistoryDialog { channel: ch, pins }
                    }
                }
            }
        }
        let mut doc = DioxusDocument::new(VirtualDom::new(view), Default::default());
        doc.initial_build();
        doc.viewport_mut().window_size = (1024, 720);
        let mut state = doc.vdom.in_scope(ScopeId::APP, consume_context::<AppState>);
        state.session.set(Some(session.clone()));
        state.guilds.set(vec![guild]);
        state.settings.write().member_list = false;
        state.channel.set(Some(channel));
        timeout(Duration::from_secs(10), async {
            while !state.groups_ready.peek().contains(&channel) {
                while doc.poll(None) {}
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("channel ready");
        Some((doc, state, channel, session))
    }

    async fn pump_until(doc: &mut dioxus_native::DioxusDocument, condition: impl Fn() -> bool) {
        use blitz_dom::Document;
        use tokio::time::{Duration, sleep, timeout};
        timeout(Duration::from_secs(8), async {
            while !condition() {
                while doc.poll(None) {}
                sleep(Duration::from_millis(5)).await;
            }
            while doc.poll(None) {}
        })
        .await
        .expect("chat did not reach expected state");
    }

    #[tokio::test]
    async fn native_paste_adds_png_to_draft_without_sending_or_replacing_text() {
        use super::super::clipboard::TEST_IMAGE;
        use blitz_dom::Document;
        use blitz_traits::events::{BlitzKeyEvent, KeyState, UiEvent};
        let _renderer = crate::gpu_test::RENDERER.lock().await;
        let Some((mut doc, mut state, channel, s)) = live_chat().await else { return };
        doc.vdom.in_scope(ScopeId::APP, || {
            provide_context(dioxus_native::DioxusNativeWindowRenderer::new());
        });
        let pixels = vec![42, 100, 255, 255, 0, 25, 90, 128];
        let image = arboard::ImageData { width: 2, height: 1, bytes: pixels.clone().into() };
        TEST_IMAGE
            .scope(image, async {
                state.composer.write().entry(channel).or_default().draft = "caption".into();
                while doc.poll(None) {}
                doc.resolve(0.1);
                let input = doc.query_selector("textarea").unwrap().unwrap();
                doc.set_focus_to(input);
                assert!(super::super::clipboard::available());
                doc.handle_ui_event(UiEvent::KeyDown(BlitzKeyEvent {
                    key: Key::Character("v".into()),
                    code: Code::KeyV,
                    modifiers: Modifiers::CONTROL,
                    location: Default::default(),
                    state: KeyState::Pressed,
                    text: None,
                    is_auto_repeating: false,
                    is_composing: false,
                }));
                pump_until(&mut doc, || !state.composer.peek()[&channel].files.is_empty()).await;
                doc.resolve(0.2);
                assert!(doc.query_selector(".pending-file").unwrap().is_some());
                let draft = state.composer.peek()[&channel].clone();
                assert_eq!(draft.draft, "caption");
                assert!(state.outbox.peek().is_empty());
                assert_eq!(draft.files.len(), 1);
                let file = &draft.files[0];
                assert_eq!(file.mime, "image/png");
                assert_eq!((file.width, file.height), (Some(2), Some(1)));
                assert!(file.thumbnail.is_some());
                assert_eq!(image::load_from_memory(&file.bytes).unwrap().to_rgba8().into_raw(), pixels);
                click(&mut doc, ".draft-edit");
                assert!(doc.query_selector(".crop-dialog").unwrap().is_some());
                click(&mut doc, ".crop-zoom .slider-hit div:nth-child(101)");
                click(&mut doc, ".crop-dialog .primary");
                pump_until(&mut doc, || state.crop.peek().is_none()).await;
                let file = state.composer.peek()[&channel].files[0].clone();
                assert_eq!((file.width, file.height), (Some(1), Some(1)));
                assert!(state.outbox.peek().is_empty());
                doc.vdom.in_scope(ScopeId::APP, || send(state, channel));
                pump_until(&mut doc, || state.outbox.peek().is_empty()).await;
                let content = state.messages.peek()[&channel][0].content.clone().unwrap();
                assert_eq!(content.body, "caption");
                assert_eq!(content.attachments.len(), 1);
                let attachment = &content.attachments[0];
                assert_eq!(files::fetch(&s, attachment).await.unwrap(), file.bytes);
                let cached = || s.images.borrow_mut().get(attachment.file_id, &attachment.key);
                pump_until(&mut doc, || cached().is_some()).await;
                let first = cached().unwrap().frames[0].0.clone();
                state.modal.set(Some(Modal::Gallery(channel)));
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    loop {
                        while doc.poll(None) {}
                        doc.resolve(0.3);
                        if doc.query_selector(".gallery-drawer .gallery-grid .chat-image").unwrap().is_some() {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("decrypted image in gallery");
                assert!(doc.query_selector(".gallery-month").unwrap().is_some());
                click(&mut doc, ".gallery-tabs button:nth-child(2)");
                state.modal.set(None);
                while doc.poll(None) {}

                state.channel.set(None);
                while doc.poll(None) {}
                assert!(doc.query_selector(".chat-image").unwrap().is_none());
                let url = "https://example.test/shot.png";
                {
                    let mut messages = state.messages.write();
                    let content = messages.get_mut(&channel).unwrap()[0].content.as_mut().unwrap();
                    content.body = format!("caption {url}");
                    content.attachments.clear();
                    content.embeds.push(sivryn_client_core::protocol::model::Embed {
                        url: url.into(),
                        title: None,
                        description: None,
                        site_name: None,
                        image: Some(attachment.clone()),
                        image_only: true,
                    });
                }
                state.channel.set(Some(channel));
                while doc.poll(None) {}
                doc.resolve(0.8);
                assert!(doc.query_selector(".chat-image canvas").unwrap().is_some());
                assert!(doc.query_selector(".blurred").unwrap().is_none());
                let text = doc.get_node(doc.query_selector(".messages").unwrap().unwrap()).unwrap().text_content();
                assert!(text.contains("caption") && !text.contains(url), "{text}");
                assert!(std::sync::Arc::ptr_eq(&cached().unwrap().frames[0].0, &first));
            })
            .await;
    }

    #[tokio::test]
    async fn native_inbox_filters_reactions_and_bookmarks_follow_the_selection() {
        use super::super::comfort;
        use crate::messages::Record;
        use sivryn_client_core::protocol::{api::DmChannel, model::Reaction, permissions::Permissions};
        let Some((mut doc, mut state, channel, s)) = live_chat().await else { return };
        let guild = state.guilds.peek()[0].clone();
        state.guild.set(Some(guild.guild.id));
        state.home.set(false);
        let other = guild.channels.iter().find(|c| c.id != channel).unwrap().id;
        let mut dm = guild.channels[0].clone();
        dm.id = ChannelId::new();
        dm.kind = ChannelKind::Dm;
        dm.guild_id = None;
        let dm_id = dm.id;
        state.dms.write().push(DmChannel { channel: dm, members: vec![s.user.clone()] });
        let peer = UserId::new();
        state.users.write().insert(peer, "Mira".into());
        let record = |author, body: &str| Record {
            id: MessageId::new(),
            author,
            created_at: chrono::Utc::now().timestamp_millis(),
            kind: MessageKind::Message,
            target: None,
            content: Some(MessageContent { body: body.to_owned(), ..Default::default() }),
        };
        let mine = record(s.user.id, "Original");
        let id = mine.id;
        let mut reply = record(peer, "Response");
        reply.content.as_mut().unwrap().reply_to = Some(id);
        let mut reaction = record(peer, "");
        reaction.kind = MessageKind::Reaction;
        reaction.target = Some(id);
        reaction.content.as_mut().unwrap().reaction = Some(Reaction { emoji: "👍".into(), remove: false });
        let mention = record(peer, &format!("Mention {}", crate::mentions::Token::User(s.user.id).encode()));
        let mut removed = record(peer, "");
        removed.kind = MessageKind::Reaction;
        removed.target = Some(id);
        removed.content.as_mut().unwrap().reaction = Some(Reaction { emoji: "👍".into(), remove: true });
        s.store.insert(channel, &[mine, reply, reaction, mention]).unwrap();
        s.store.insert(other, &[record(peer, "Already read"), record(peer, "Server item")]).unwrap();
        s.store.insert(dm_id, &[record(peer, "Direct item")]).unwrap();
        state.unread.set([(other, 1), (dm_id, 1)].into());
        comfort::bookmark(state, channel, id);
        wait_for(&mut doc, ".inbox-badge").await;
        click(&mut doc, ".inbox-button");
        wait_for(&mut doc, ".inbox-link").await;
        let panel = |doc: &dioxus_native::DioxusDocument| {
            doc.get_node(doc.query_selector(".inbox-panel").unwrap().unwrap()).unwrap().text_content()
        };
        assert!(panel(&doc).contains("Direct item") && panel(&doc).contains("Server item"));
        assert!(!panel(&doc).contains("Already read"));
        assert!(doc.query_selector(".overlay").unwrap().is_none());
        click(&mut doc, ".scope-button");
        click(&mut doc, ".scope-option:nth-child(4)");
        wait_for(&mut doc, ".inbox-panel .panel-empty h3").await;
        assert!(!panel(&doc).contains("Server item"));
        assert!(doc.query_selector(".inbox-footer").unwrap().is_none());
        click(&mut doc, ".inbox-sections button:nth-child(2)");
        wait_for(&mut doc, ".inbox-preview").await;
        assert!(panel(&doc).contains("Mention"));
        // Even a single result must leave the entire scope menu clickable.
        click(&mut doc, ".scope-button");
        let bottom = |selector: &str| {
            let item = doc.get_node(doc.query_selector(selector).unwrap().expect(selector)).unwrap();
            item.absolute_position(0., item.final_layout.size.height).y
        };
        assert!(bottom(".scope-option:nth-child(4)") <= bottom(".inbox-panel"));
        click(&mut doc, ".scope-option:nth-child(4)");
        click(&mut doc, ".inbox-sections button:nth-child(3)");
        wait_for(&mut doc, ".inbox-preview").await;
        assert!(panel(&doc).contains("Response") && !panel(&doc).contains("Mention"));
        click(&mut doc, ".inbox-sections button:nth-child(4)");
        wait_for(&mut doc, ".inbox-reaction").await;
        let text = panel(&doc);
        assert!(text.contains("Mira") && text.contains("👍") && text.contains("Original"), "{text}");
        s.store.insert(channel, &[removed]).unwrap();
        state.messages.write().insert(channel, fold(&crate::chat::history(&s, channel)));
        wait_for(&mut doc, ".inbox-panel .panel-empty h3").await;
        click(&mut doc, ".inbox-sections button:nth-child(5)");
        wait_for(&mut doc, ".inbox-item .icon-button").await;
        click(&mut doc, ".inbox-item .icon-button");
        wait_for(&mut doc, ".inbox-panel .panel-empty h3").await;
        assert!(s.store.markers().unwrap().saved.is_empty());
        click(&mut doc, ".inbox-panel .panel-empty button");
        click(&mut doc, ".inbox-sections button:first-child");
        wait_for(&mut doc, ".inbox-preview").await;
        click(&mut doc, ".scope-button");
        click(&mut doc, ".scope-option:nth-child(3)");
        wait_for(&mut doc, ".inbox-preview").await;
        assert!(panel(&doc).contains("Direct item") && !panel(&doc).contains("Server item"));
        click(&mut doc, ".inbox-footer button");
        wait_for(&mut doc, ".inbox-panel .panel-empty h3").await;
        assert_eq!(state.unread_count(dm_id), 0);
        assert_eq!(state.unread_count(other), 1);
        state.guilds.write()[0].channel_permissions.insert(other, Permissions::empty());
        click(&mut doc, ".inbox-panel .panel-empty button");
        wait_for(&mut doc, ".inbox-panel .panel-empty h3").await;
        assert!(!panel(&doc).contains("Server item"));
        assert!(doc.query_selector(".inbox-badge").unwrap().is_none());
    }

    #[tokio::test]
    async fn klipy_native_picker_and_encrypted_delivery() {
        use crate::klipy::TEST_HTTP;
        use blitz_dom::Document;
        use sivryn_client_core::protocol::api::MessageQuery;
        let _renderer = crate::gpu_test::RENDERER.lock().await;
        TEST_HTTP
            .scope(Default::default(), async {
                let Some((mut doc, mut state, channel, s)) = live_chat().await else { return };
                doc.vdom.in_scope(ScopeId::APP, || {
                    provide_context(dioxus_native::DioxusNativeWindowRenderer::new());
                });
                state.composer.write().entry(channel).or_default().draft = "hello".into();
                while doc.poll(None) {}
                doc.resolve(0.1);
                click(&mut doc, ".gif-open");
                wait_for(&mut doc, ".gif-card").await;
                let grid = doc.query_selector(".gif-grid").unwrap().unwrap();
                doc.scroll_node_by(grid, 0., -220.);
                wait_for(&mut doc, ".gif-row:nth-child(5)").await;
                assert!(
                    TEST_HTTP
                        .with(|r| r.borrow().iter().any(|u| u.query_pairs().any(|(k, v)| k == "page" && v == "2")))
                );
                doc.scroll_node_by(grid, 0., 220.);
                while doc.poll(None) {}
                doc.resolve(0.5);
                click(&mut doc, ".gif-card .gif-star");
                assert_eq!(s.store.gif_library().unwrap().favorites, ["wave-0--abc123XYZ"]);
                assert!(state.picker.peek().is_some());
                click(&mut doc, ".gif-tabs button:nth-child(3)");
                wait_for(&mut doc, ".gif-card .saved").await;
                assert!(
                    TEST_HTTP.with(|r| r.borrow().iter().any(|u| u.path().ends_with("/items"))),
                    "favorites requested"
                );
                // Removing the final favorite updates the visible grid in place.
                click(&mut doc, ".gif-card .saved");
                wait_for(&mut doc, ".gif-grid .panel-empty h3").await;
                assert!(s.store.gif_library().unwrap().favorites.is_empty());
                assert!(doc.query_selector(".gif-card").unwrap().is_none());
                click(&mut doc, ".gif-tabs button:nth-child(4)");
                wait_for(&mut doc, ".gif-grid .panel-empty h3").await;
                let empty = doc.query_selector(".gif-grid .panel-empty h3").unwrap().unwrap();
                assert_eq!(doc.get_node(empty).unwrap().text_content(), t("gif.no_recent"));
                click(&mut doc, ".gif-tabs button:nth-child(2)");
                wait_for(&mut doc, ".gif-categories button").await;
                click(&mut doc, ".gif-categories button");
                wait_for(&mut doc, ".gif-card").await;
                assert!(TEST_HTTP.with(|r| {
                    r.borrow().iter().any(|u| {
                        u.path().ends_with("/search") && u.query_pairs().any(|(k, v)| k == "q" && v == "good morning")
                    })
                }));
                click(&mut doc, ".gif-card .gif-star");
                click(&mut doc, ".gif-card");
                assert!(state.picker.peek().is_none());
                assert!(s.store.gif_library().unwrap().recent.is_empty());
                let expected = "hello\nhttps://klipy.com/gifs/wave-0--abc123XYZ";
                assert_eq!(state.composer.peek()[&channel].draft, expected);
                state.settings.write().auto_load_klipy = false;
                TEST_HTTP.with(|r| r.borrow_mut().clear());
                doc.vdom.in_scope(ScopeId::APP, || send(state, channel));
                pump_until(&mut doc, || state.outbox.peek().is_empty()).await;
                wait_for(&mut doc, ".gif-load").await;
                assert_eq!(s.store.gif_library().unwrap().recent, ["wave-0--abc123XYZ"]);
                tokio::time::sleep(std::time::Duration::from_millis(180)).await;
                while doc.poll(None) {}
                assert!(TEST_HTTP.with(|r| r.borrow().is_empty()));
                let server = s.api.messages(channel, &MessageQuery::default()).await.unwrap();
                let wire = serde_json::to_string(&server).unwrap();
                assert!(!server.is_empty() && !wire.contains("klipy") && !wire.contains("wave-0"));
                let messages = state.messages.peek();
                let content = messages[&channel][0].content.as_ref().unwrap();
                assert_eq!(content.body, expected);
                assert!(content.embeds.is_empty() && content.attachments.is_empty());
                drop(messages);
                click(&mut doc, ".gif-load");
                wait_for(&mut doc, ".gif-playback").await;
                assert!(TEST_HTTP.with(|r| r.borrow().iter().any(|u| u.path().ends_with("/items"))));
                assert!(doc.query_selector(".gif-load").unwrap().is_none());
                let image = doc.query_selector(".gif-playback").unwrap().unwrap();
                let star = doc.query_selector(".gif-playback .gif-star").unwrap().unwrap();
                let area = doc.get_node(image).unwrap().final_layout.size;
                let button = &doc.get_node(star).unwrap().final_layout;
                assert!(
                    area.width > 0.
                        && area.height > 0.
                        && (area.width - area.height).abs() <= 1.
                        && button.location.y <= 8.
                        && (area.width - button.location.x - button.size.width).abs() < 9.,
                    "{area:?} {button:?}"
                );
                assert!(doc.query_selector(".gif-shared .row").unwrap().is_none());
                let chat = doc.query_selector(".messages").unwrap().unwrap();
                let text = doc.get_node(chat).unwrap().text_content();
                assert!(text.contains("hello") && !text.contains("https://klipy.com"), "{text}");
                TEST_HTTP.with(|r| r.borrow_mut().clear());
                // Push the GIF above the viewport and enable automatic playback.
                // Neither the old row nor quickly scrolling past it should fetch it.
                let mut filler = state.messages.peek()[&channel][0].clone();
                filler.local_id = None;
                filler.arrived = None;
                filler.content.as_mut().unwrap().body = "plain text".into();
                for _ in 0..45 {
                    filler.id = MessageId::new();
                    state.messages.write().get_mut(&channel).unwrap().push(filler.clone());
                }
                state.settings.write().auto_load_klipy = true;
                wait_for(&mut doc, ".gif-stage").await;
                let list = doc.query_selector(".messages").unwrap().unwrap();
                assert!(doc.get_node(list).unwrap().scroll_offset.y > 300.);
                while doc.poll(None) {}
                tokio::time::sleep(std::time::Duration::from_millis(180)).await;
                while doc.poll(None) {}
                assert!(TEST_HTTP.with(|r| r.borrow().is_empty()));
                doc.scroll_node_by(list, 0., 10000.);
                while doc.poll(None) {}
                doc.scroll_node_by(list, 0., -10000.);
                tokio::time::sleep(std::time::Duration::from_millis(180)).await;
                while doc.poll(None) {}
                assert!(TEST_HTTP.with(|r| r.borrow().is_empty()));
                doc.scroll_node_by(list, 0., 10000.);
                wait_for(&mut doc, ".gif-playback").await;
                assert!(TEST_HTTP.with(|r| r.borrow().iter().any(|u| u.path().ends_with("/items"))));
                doc.scroll_node_by(list, 0., -10000.);
                while doc.poll(None) {}
                assert!(doc.query_selector(".gif-playback").unwrap().is_none());
                doc.scroll_node_by(list, 0., 10000.);
                wait_for(&mut doc, ".gif-playback").await;
                state.settings.write().auto_load_klipy = false;
                wait_for(&mut doc, ".gif-load").await;
                assert!(doc.query_selector(".gif-playback").unwrap().is_none());
                click(&mut doc, ".gif-open");
                wait_for(&mut doc, ".gif-tabs").await;
                click(&mut doc, ".gif-tabs button:nth-child(4)");
                wait_for(&mut doc, ".gif-card .saved").await;
                assert!(doc.query_selector(".gif-card:nth-child(2)").unwrap().is_none());
            })
            .await;
    }

    #[tokio::test]
    async fn native_poll_emoji_and_personal_markers() {
        use super::super::comfort;
        use blitz_dom::Document;
        use sivryn_client_core::protocol::{FileId, api::GuildEmoji};
        let Some((mut doc, mut state, channel, s)) = live_chat().await else { return };
        state.guilds.write()[0].emojis.push(GuildEmoji { name: "cat_wave".into(), file_id: FileId::new() });
        let content = MessageContent {
            body: "Test :cat_wave:".into(),
            poll: vec!["One".into(), "Two".into()],
            ..Default::default()
        };
        let msg = chat::send(&s, channel, content, MessageKind::Message, None).await.unwrap();
        let id = msg.id;
        state.on_new_records(&s, channel, vec![msg], Delivery::History);
        comfort::bookmark(state, channel, id);
        comfort::mark_unread(state, channel, id);
        let saved = s.store.markers().unwrap();
        assert_eq!(saved.saved, vec![(channel, id)]);
        assert_eq!(saved.unread[&channel], id);
        assert!(last_own_message(state, channel).is_none());
        while doc.poll(None) {}
        doc.resolve(0.1);
        for selector in [".manual-unread", ".poll-option", ".guild-inline[data-tooltip=':cat_wave:']", ".typing-line"] {
            assert!(doc.query_selector(selector).unwrap().is_some(), "{selector}");
        }
        comfort::bookmark(state, channel, id);
        assert!(s.store.markers().unwrap().saved.is_empty());
        state.modal.set(Some(Modal::Switcher));
        while doc.poll(None) {}
        doc.resolve(0.2);
        assert!(doc.query_selector(".switcher input").unwrap().is_some());
        assert!(doc.query_selector(".jump-item.selected .jump-name").unwrap().is_some());
        state.modal.set(None);
        while doc.poll(None) {}
        doc.resolve(0.3);
        click(&mut doc, ".gif-open");
        assert!(doc.query_selector(".emoji-picker input").unwrap().is_some());
        assert!(doc.query_selector(".overlay").unwrap().is_none());
        click(&mut doc, ".emoji-open");
        assert!(doc.query_selector(".emoji-grid").unwrap().is_some());
        click(&mut doc, ".picker-tabs button:nth-child(3)");
        assert!(doc.query_selector(".emoji-picker .panel-empty").unwrap().is_some());
        click(&mut doc, ".picker-tabs button:first-child");
        assert!(doc.query_selector(".emoji-grid").unwrap().is_some());
        click(&mut doc, ".emoji-open");
        assert!(state.picker.peek().is_none());
        click(&mut doc, ".gif-open");
        super::super::close_topmost(state);
        assert!(state.picker.peek().is_none());
        while doc.poll(None) {}
        doc.resolve(0.6);
        click(&mut doc, ".emoji-open");
        click(&mut doc, ".topbar-title");
        assert!(state.picker.peek().is_none());
    }

    #[tokio::test]
    async fn native_history_search_pins_and_drafts() {
        use super::super::history_view;
        use blitz_dom::Document;
        use blitz_traits::events::{BlitzKeyEvent, KeyState, UiEvent};
        let Some((mut doc, mut state, channel, s)) = live_chat().await else { return };
        let draft = "**München** :smile:\n\n~~~rust\nlet name = \":heart:\";\n~~~";
        state.composer.write().entry(channel).or_default().draft = draft.into();
        state.save_draft(channel);
        state.composer.write().remove(&channel);
        state.restore_draft(channel);
        assert_eq!(state.composer.peek()[&channel].draft, draft);
        doc.vdom.in_scope(ScopeId::APP, || send(state, channel));
        pump_until(&mut doc, || state.outbox.peek().is_empty()).await;
        assert!(s.store.draft(channel).unwrap().is_none());
        let target = state.messages.peek()[&channel][0].id;
        assert!(state.messages.peek()[&channel][0].body().unwrap().contains(":heart:"));
        state.composer.write().entry(channel).or_default().draft = "next".into();
        state.save_draft(channel);
        start_edit(state, channel, target);
        doc.vdom.in_scope(ScopeId::APP, || send(state, channel));
        assert_eq!(state.composer.peek()[&channel].draft, "next");
        doc.vdom.in_scope(ScopeId::APP, || history_view::set_pin(state, channel, target, true));
        pump_until(&mut doc, || state.pins.peek().get(&channel) == Some(&Some(vec![target]))).await;
        state.modal.set(Some(Modal::History(channel, true)));
        while doc.poll(None) {}
        doc.resolve(0.1);
        for selector in [".pin-marker", ".history-hit .md-bold", ".history-hit .md-block"] {
            assert!(doc.query_selector(selector).unwrap().is_some(), "{selector}");
        }
        state.modal.set(None);
        while doc.poll(None) {}
        state.modal.set(Some(Modal::History(channel, false)));
        while doc.poll(None) {}
        doc.resolve(0.2);
        let id = doc.query_selector(".history-dialog input").unwrap().unwrap();
        doc.set_focus_to(id);
        let filter = format!("in:#{} von:{} MÜNCH", state.channel_name(channel), state.username(state.me().unwrap()));
        for ch in filter.chars() {
            doc.handle_ui_event(UiEvent::KeyDown(BlitzKeyEvent {
                key: Key::Character(ch.to_string()),
                code: Default::default(),
                modifiers: Default::default(),
                location: Default::default(),
                state: KeyState::Pressed,
                text: None,
                is_auto_repeating: false,
                is_composing: false,
            }));
            while doc.poll(None) {}
        }
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while doc.query_selector(".history-hit .md-block").unwrap().is_none() {
                while doc.poll(None) {}
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("native search did not render the case-insensitive match");
        doc.resolve(0.5);
        click(&mut doc, ".search-filters .small-tab");
        wait_for(&mut doc, ".history-dialog .panel-empty p").await;
        assert!(doc.query_selector(".history-hit").unwrap().is_none());
        click(&mut doc, ".search-filters .small-tab");
        wait_for(&mut doc, ".history-hit .md-block").await;
        click(&mut doc, ".search-filters .icon-button");
        assert!(doc.query_selector(".search-syntax").unwrap().is_some());
        doc.vdom.in_scope(ScopeId::APP, || history_view::set_pin(state, channel, target, false));
        pump_until(&mut doc, || state.pins.peek().get(&channel) == Some(&Some(vec![]))).await;
    }

    #[tokio::test]
    async fn cancel_then_retry_encrypted_album_and_navigate_in_both_directions() {
        use blitz_dom::Document;
        let _renderer = crate::gpu_test::RENDERER.lock().await;
        let Some((mut doc, mut state, channel, s)) = live_chat().await else { return };
        doc.vdom.in_scope(ScopeId::APP, || {
            provide_context(dioxus_native::DioxusNativeWindowRenderer::new());
        });
        // Accept no requests until cancellation. Do not send a real credential to a test listener.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        state.session.write().as_mut().unwrap().api =
            sivryn_client_core::ApiClient::new(&format!("http://{}", listener.local_addr().unwrap()))
                .unwrap()
                .with_token("test".into());
        let files = [("first.png", 200), ("second.png", 120)]
            .into_iter()
            .map(|(name, width)| {
                let mut file = files::prepare_clipboard_image(arboard::ImageData {
                    width,
                    height: 100,
                    bytes: vec![120; 400 * width].into(),
                })
                .unwrap();
                file.name = name.into();
                file
            })
            .collect();
        state.composer.write().entry(channel).or_default().files = files;
        doc.vdom.in_scope(ScopeId::APP, || send(state, channel));
        pump_until(&mut doc, || state.outbox.peek()[0].transfer.is_some()).await;
        let id = state.outbox.peek()[0].row.id;
        let (label, cancel) = state.outbox.peek()[0].transfer.clone().unwrap();
        assert!(label.contains("1/2") && label.contains("first.png"));
        cancel.send_replace(true);
        pump_until(&mut doc, || matches!(state.outbox.peek()[0].status, outbox::Status::Failed(_))).await;
        drop(listener);
        state.session.set(Some(s.clone()));
        doc.vdom.in_scope(ScopeId::APP, || outbox::resolve(state, id, true));
        pump_until(&mut doc, || state.outbox.peek().is_empty()).await;
        let attachments = state.messages.peek()[&channel][0].content.as_ref().unwrap().attachments.clone();
        assert_eq!(attachments.len(), 2);
        pump_until(&mut doc, || attachments.iter().all(|a| s.images.borrow_mut().get(a.file_id, &a.key).is_some()))
            .await;
        while doc.poll(None) {}
        doc.resolve(1.0);
        let first = doc.query_selector(".gallery-grid .chat-image").unwrap().unwrap();
        let size = doc.get_node(first).unwrap().final_layout.size;
        assert!(size.height > 0. && (size.width - 2. * size.height).abs() <= 2., "{size:?}");
        click(&mut doc, ".gallery-grid .chat-image");
        pump_until(&mut doc, || state.viewer.peek().is_some()).await;
        assert_eq!(state.viewer.peek().as_ref().unwrap().album.0.borrow().len(), 2);
        for (next, name) in [(true, "second.png"), (false, "first.png")] {
            doc.vdom.in_scope(ScopeId::APP, || super::super::media::navigate(state, next));
            pump_until(&mut doc, || state.viewer.peek().as_ref().is_some_and(|v| v.name == name)).await;
        }
    }

    #[tokio::test]
    async fn failed_upload_retains_text_reply_and_file_without_touching_the_next_draft() {
        let Some((mut doc, mut state, channel, session)) = live_chat().await else { return };
        let original = chat::send(
            &session,
            channel,
            MessageContent { body: "first".into(), ..Default::default() },
            MessageKind::Message,
            None,
        )
        .await
        .unwrap();
        let reply = original.id;
        state.on_new_records(&session, channel, vec![original], Delivery::History);
        state.session.write().as_mut().unwrap().api = session.api.clone().with_token("invalid".into());
        state.composer.write().insert(
            channel,
            super::super::Composer {
                draft: "retry :smile:".into(),
                reply_to: Some(reply),
                files: vec![files::prepare("test.txt".into(), b"hello".to_vec())],
                ..Default::default()
            },
        );
        doc.vdom.in_scope(ScopeId::APP, || send(state, channel));
        let id = state.outbox.peek()[0].row.id;
        state.composer.write().entry(channel).or_default().draft = "second draft".into();
        pump_until(&mut doc, || matches!(state.outbox.peek()[0].status, outbox::Status::Failed(_))).await;
        doc.resolve(1.0);
        let row = doc.query_selector(".send-status").unwrap().unwrap();
        assert!(doc.get_node(row).unwrap().text_content().contains("test.txt"));
        assert_eq!(state.outbox.peek()[0].row.body(), Some("retry 😄"));
        let restored = outbox::restore(&session);
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].row.id, id);
        assert_eq!(restored[0].files[0].bytes.as_slice(), b"hello");
        assert!(matches!(restored[0].status, outbox::Status::Failed(_)));
        state.session.set(Some(session.clone()));
        doc.vdom.in_scope(ScopeId::APP, || {
            outbox::resolve(state, id, true);
            outbox::resolve(state, id, true);
        });
        pump_until(&mut doc, || state.outbox.peek().is_empty()).await;
        doc.resolve(1.4);
        assert!(doc.query_selector(".send-status").unwrap().is_none());
        assert_eq!(state.composer.peek()[&channel].draft, "second draft");
        let list = state.messages.peek();
        assert_eq!(list[&channel].len(), 2);
        let saved = list[&channel][1].content.as_ref().unwrap();
        assert_eq!(saved.reply_to, Some(reply));
        assert_eq!(saved.attachments[0].name, "test.txt");
        assert_eq!(saved.body, "retry 😄");
        assert!(outbox::restore(&session).is_empty());
    }

    #[tokio::test]
    async fn lost_response_is_reconciled_without_a_duplicate() {
        use sivryn_client_core::protocol::api::MessageQuery;
        let Some((mut doc, mut state, channel, session)) = live_chat().await else { return };
        state.session.write().as_mut().unwrap().api = session.api.clone().with_token("invalid".into());
        state.composer.write().entry(channel).or_default().draft = "recover".into();
        doc.vdom.in_scope(ScopeId::APP, || send(state, channel));
        pump_until(&mut doc, || matches!(state.outbox.peek()[0].status, outbox::Status::Failed(_))).await;
        let id = state.outbox.peek()[0].row.id;
        let request = state.outbox.peek()[0].request.clone().unwrap();
        let accepted = session.api.send_message(channel, &request).await.unwrap();
        state.session.set(Some(session.clone()));
        doc.vdom.in_scope(ScopeId::APP, || outbox::resolve(state, id, true));
        pump_until(&mut doc, || state.outbox.peek().is_empty()).await;
        assert_eq!(state.messages.peek()[&channel][0].id, accepted.id);
        let page = session.api.messages(channel, &MessageQuery::default()).await.unwrap();
        assert_eq!(page.iter().filter(|m| m.kind == MessageKind::Message).count(), 1);
        assert_eq!(session.store.record(accepted.id).unwrap().unwrap().content.unwrap().body, "recover");
    }

    #[tokio::test]
    async fn gateway_confirms_a_pending_send_before_http_retry() {
        let Some((mut doc, mut state, channel, session)) = live_chat().await else { return };
        state.session.write().as_mut().unwrap().api = session.api.clone().with_token("invalid".into());
        state.composer.write().entry(channel).or_default().draft = "echo".into();
        doc.vdom.in_scope(ScopeId::APP, || send(state, channel));
        pump_until(&mut doc, || matches!(state.outbox.peek()[0].status, outbox::Status::Failed(_))).await;
        let id = state.outbox.peek()[0].row.id;
        let request = state.outbox.peek()[0].request.clone().unwrap();
        state.session.set(Some(session.clone()));
        doc.vdom.in_scope(ScopeId::APP, || spawn_forever(state.run_gateway()));
        pump_until(&mut doc, || *state.connection.peek() == super::super::Connection::Online).await;
        let accepted = session.api.send_message(channel, &request).await.unwrap();
        pump_until(&mut doc, || state.outbox.peek().is_empty()).await;
        doc.vdom.in_scope(ScopeId::APP, || {
            outbox::confirm(state, &session, &accepted);
            outbox::resolve(state, id, true);
        });
        let messages = state.messages.peek();
        assert_eq!(messages[&channel].len(), 1);
        assert_eq!(messages[&channel][0].id, accepted.id);
        assert_eq!(messages[&channel][0].local_id, Some(id));
        assert_eq!(messages[&channel][0].body(), Some("echo"));
    }

    #[tokio::test]
    async fn discarding_a_failed_edit_keeps_the_original_and_next_draft() {
        let Some((mut doc, mut state, channel, session)) = live_chat().await else { return };
        state.composer.write().entry(channel).or_default().draft = "original".into();
        doc.vdom.in_scope(ScopeId::APP, || send(state, channel));
        pump_until(&mut doc, || state.outbox.peek().is_empty()).await;
        let target = state.messages.peek()[&channel][0].id;
        start_edit(state, channel, target);
        state.session.write().as_mut().unwrap().api = session.api.clone().with_token("invalid".into());
        state.composer.write().get_mut(&channel).unwrap().draft = "edited".into();
        doc.vdom.in_scope(ScopeId::APP, || send(state, channel));
        pump_until(&mut doc, || matches!(state.outbox.peek()[0].status, outbox::Status::Failed(_))).await;
        let id = state.outbox.peek()[0].row.id;
        assert_eq!(state.outbox.peek()[0].editing, Some(target));
        state.composer.write().get_mut(&channel).unwrap().draft = "new".into();
        doc.vdom.in_scope(ScopeId::APP, || outbox::resolve(state, id, false));
        assert!(state.outbox.peek().is_empty());
        assert_eq!(state.messages.peek()[&channel][0].body(), Some("original"));
        assert_eq!(state.composer.peek()[&channel].draft, "new");
    }

    #[tokio::test]
    async fn slow_preview_does_not_hold_up_the_message_or_the_next_send() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::sync::oneshot;
        let Some((mut doc, mut state, channel, _session)) = live_chat().await else { return };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let link = format!("http://{}/slow", listener.local_addr().unwrap());
        let (go, wait) = oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.readable().await.unwrap();
            let _ = socket.read(&mut [0; 4096]).await.unwrap();
            wait.await.unwrap();
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<title>Test page</title>",
                )
                .await
                .unwrap();
        });
        state.settings.write().link_previews = true;
        for body in [link.clone(), "next".into()] {
            state.composer.write().entry(channel).or_default().draft = body;
            doc.vdom.in_scope(ScopeId::APP, || send(state, channel));
        }
        assert_eq!(state.outbox.peek().len(), 2);
        pump_until(&mut doc, || state.outbox.peek().is_empty()).await;
        assert_eq!(state.messages.peek()[&channel][0].body(), Some(link.as_str()));
        assert_eq!(state.messages.peek()[&channel][1].body(), Some("next"));
        go.send(()).unwrap();
        pump_until(&mut doc, || !state.messages.peek()[&channel][0].content.as_ref().unwrap().embeds.is_empty()).await;
        server.await.unwrap();
        let list = state.messages.peek();
        assert!(!list[&channel][0].edited);
        assert_eq!(list[&channel][0].content.as_ref().unwrap().embeds[0].title.as_deref(), Some("Test page"));
    }

    /// Also exercise the actual submit and confirmed delete paths against a test instance.
    #[tokio::test]
    async fn own_send_and_delete_in_native_chat() {
        use blitz_dom::Document;
        use tokio::time::{Duration, sleep, timeout};
        let Some((mut doc, mut state, channel, session)) = live_chat().await else { return };
        timeout(Duration::from_secs(10), async {
            doc.resolve(0.0);
            state.composer.write().entry(channel).or_default().draft = "Test :smile:".into();
            doc.vdom.in_scope(ScopeId::APP, || send(state, channel));
            while state.messages.peek()[&channel].is_empty() || doc.query_selector(".msg.arriving").unwrap().is_none() {
                while doc.poll(None) {}
                sleep(Duration::from_millis(5)).await;
            }
            doc.resolve(1.0);
            let row = doc.query_selector(".msg.arriving").unwrap().unwrap();
            assert!(doc.get_node(row).unwrap().text_content().contains("Test 😄"));
            let id = state.messages.peek()[&channel][0].id;
            assert_eq!(last_own_message(state, channel), Some(id));
            doc.resolve_animation_frame(1.3);
            doc.vdom.in_scope(ScopeId::APP, || delete(state, channel, id));
            while doc.query_selector(".msg.leaving").unwrap().is_none() {
                while doc.poll(None) {}
                sleep(Duration::from_millis(5)).await;
            }
            doc.resolve(2.0);
            assert!(session.store.record(id).unwrap().is_none());
            assert_eq!(last_own_message(state, channel), None);
            doc.resolve_animation_frame(2.08);
            assert!((0.2..0.8).contains(&doc.get_node(row).unwrap().primary_styles().unwrap().get_effects().opacity));
            doc.resolve_animation_frame(2.2);
            while doc.poll(None) {}
            doc.resolve(2.3);
            assert!(doc.query_selector(".msg").unwrap().is_none());
        })
        .await
        .expect("send and delete in the chat view");
    }

    #[tokio::test]
    async fn native_composer_expands_and_completes_emoji() {
        use blitz_dom::Document;
        use blitz_traits::events::{BlitzKeyEvent, BlitzMouseButtonEvent, KeyState, UiEvent};
        use dioxus_native::DioxusDocument;

        fn composer() -> Element {
            let mut state = super::super::use_app_state(crate::settings::Settings::default);
            use_context_provider(|| state);
            let tip = emoji_picker::use_tooltip();
            let channel = use_hook(ChannelId::new);
            let msg = use_hook(move || {
                let author = UserId::new();
                state.users.write().insert(author, "Ada".into());
                ChatMessage {
                    local_id: None,
                    id: MessageId::new(),
                    arrived: None,
                    leaving: false,
                    author,
                    created_at: 0,
                    edited: false,
                    content: Some(MessageContent { body: "😄".into(), ..Default::default() }),
                    reactions: vec![("😄".into(), vec![author])],
                }
            });
            rsx! {
                style { {super::super::STYLE} }
                MessageBody { channel, msg }
                ComposerView { channel, name: "test".to_string(), kind: ChannelKind::Text }
                emoji_picker::EmojiTooltip { tip }
            }
        }

        super::super::register_fonts();
        let mut doc = DioxusDocument::new(VirtualDom::new(composer), Default::default());
        doc.initial_build();
        doc.viewport_mut().window_size = (1024, 720);
        doc.resolve(0.0);
        let id = doc.query_selector("textarea").unwrap().unwrap();
        doc.set_focus_to(id);
        let mut press = |key| {
            doc.handle_ui_event(UiEvent::KeyDown(BlitzKeyEvent {
                key,
                code: Default::default(),
                modifiers: Default::default(),
                location: Default::default(),
                state: KeyState::Pressed,
                text: None,
                is_auto_repeating: false,
                is_composing: false,
            }));
            while doc.poll(None) {}
            doc.resolve(0.01);
        };
        for ch in ":smile: :heart".chars() {
            press(Key::Character(ch.to_string()));
        }
        press(Key::Tab);
        let input = doc.get_node(id).unwrap().element_data().unwrap().text_input_data().unwrap();
        assert_eq!(input.editor.raw_text(), "😄 ❤️");
        assert_eq!(doc.query_selector(".mention-popup").unwrap(), None);
        for (selector, label) in [(".msg-body", ":smile:"), (".reaction", ":smile: Reaktion von Ada")] {
            let target = doc.query_selector(selector).unwrap().unwrap();
            let pos = doc.get_node(target).unwrap().absolute_position(5.0, 10.0);
            doc.handle_ui_event(UiEvent::MouseMove(BlitzMouseButtonEvent {
                x: pos.x,
                y: pos.y,
                button: Default::default(),
                buttons: Default::default(),
                mods: Default::default(),
            }));
            while doc.poll(None) {}
            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
            while doc.poll(None) {}
            doc.resolve(0.25);
            let tooltip = doc.query_selector(".emoji-tooltip").unwrap().expect(selector);
            assert_eq!(doc.get_node(tooltip).unwrap().text_content(), label);
        }
    }

    #[test]
    fn emoji_only_messages() {
        assert!(is_emoji_only("👍"));
        assert!(is_emoji_only(" 🎉 🔥 "));
        assert!(is_emoji_only("1️⃣ 👨‍👩‍👧‍👦"));
        assert!(!is_emoji_only("…"));
        assert!(!is_emoji_only("ok 👍"));
        assert!(!is_emoji_only("äöü"));
        assert!(!is_emoji_only(""));
    }
}
