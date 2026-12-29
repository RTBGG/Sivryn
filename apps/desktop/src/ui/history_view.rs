//! Pins contain IDs only. Search runs over the local, encrypted store and
//! folds edits before matching, so superseded text is never indexed.
use dioxus_native::prelude::dioxus_core::spawn_forever;
use dioxus_native::prelude::*;
use sivryn_client_core::protocol::{ChannelId, MessageId, permissions::Permissions};
use std::time::Duration;

use super::{AppState, Modal, chat_view, icons::Icon, widgets::IconButton};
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
        IconButton{icon:Icon::Bookmark,size:18,title:t("saved.title"),onclick:move |_|state.modal.set(Some(Modal::Saved(channel)))}
        IconButton{icon:Icon::Pin,size:18,title:t("pins.title"),onclick:move |_|state.modal.set(Some(Modal::History(channel,true)))}
        IconButton{icon:Icon::Search,size:18,title:t("find.title"),onclick:move |_|state.modal.set(Some(Modal::History(channel,false)))}
    }
}

type Hit = (ChannelId, MessageId);
fn matches_text(msg: &ChatMessage, terms: &[&str], label: impl Fn(crate::mentions::Token) -> String) -> bool {
    let Some(content) = &msg.content else { return false };
    let mut text = crate::mentions::plain(&content.body, label);
    for option in &content.poll {
        text.push(' ');
        text.push_str(option);
    }
    for a in &content.attachments {
        text.push(' ');
        text.push_str(&a.name);
    }
    let text = text.to_lowercase();
    terms.iter().all(|term| text.contains(term))
}

async fn search(
    state: AppState,
    channel: ChannelId,
    all: bool,
    query: String,
    limit: usize,
) -> Result<Vec<Hit>, String> {
    let Some(s) = state.session.peek().clone() else { return Ok(vec![]) };
    let query = crate::emoji::expand(&query).to_lowercase();
    let terms = query.split_whitespace().collect::<Vec<_>>();

    if terms.is_empty() {
        return Ok(vec![]);
    }
    tokio::time::sleep(Duration::from_millis(180)).await;
    let channels = if all {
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
                if matches_text(&msg, &terms, |token| state.mention_label(guild, token)) {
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
pub(super) fn HistoryDialog(channel: ChannelId, pins: bool, #[props(default)] saved: bool) -> Element {
    let mut state = use_context::<AppState>();
    let mut query = use_signal(String::new);
    let mut all = use_signal(|| false);
    let mut limit = use_signal(|| 40usize);
    let mut focus = use_signal(|| None::<Hit>);
    let result = use_resource(move || {
        let text = query.cloned();
        let all = *all.read();
        let limit = *limit.read();
        let _ = state.messages.read();
        search(state, channel, all, text, limit)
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
    } else if query.read().trim().is_empty() {
        hint = Some(t("find.hint"));
    } else if result.pending() {
        hint = Some("…");
    } else {
        match completed.as_ref() {
            Some(Ok(found)) if found.is_empty() => hint = Some(t("find.none")),
            Some(Ok(found)) => hits = found.clone(),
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
    rsx! {
        div{class:"overlay",onclick:move |_|state.modal.set(None),
            div{class:"dialog wide history-dialog",onclick:move |e|e.stop_propagation(),
                div{class:"dialog-header",
                    h2{ {if pins{t("pins.title")}else if saved{t("saved.title")}else{t("find.title")}} }
                    IconButton{icon:Icon::X,size:18,onclick:move |_|state.modal.set(None)}
                }
                if focus.read().is_some(){
                    button{class:"button ghost",onclick:move |_|focus.set(None),{t("find.back")}}
                }else if !pins&&!saved{
                    div{class:"row",
                        input{class:"input",autofocus:true,placeholder:t("find.title"),value:"{query}",
                            oninput:move |e|{query.set(e.value());limit.set(40);}
                        }
                        button{class:"button ghost",onclick:move |_|{all.toggle();limit.set(40);},
                            {if *all.read(){t("find.all").to_owned()}else{state.channel_name(channel)}}
                        }
                    }
                }
                if let Some(hint)=hint{p{class:"muted","{hint}"}}
                div{class:"history-list",
                    for (ch,id,msg) in rows{
                        div{key:"{ch}-{id}",class:if *focus.read()==Some((ch,id)){"history-hit selected"}else{"history-hit"},
                            if pins && pinned(state,ch,id) && msg.as_ref().is_none_or(|m|m.content.is_none()){
                                OlderPin{channel:ch,id}
                            }else if let Some(msg)=msg{
                                div{class:"history-author",
                                    {state.display_name_in(state.guild_of(ch),msg.author)}
                                    span{class:"muted","  ·  {state.channel_name(ch)}  ·  {chat_view::day_label(msg.created_at)} {chat_view::time_label(msg.created_at)}"}
                                }
                                chat_view::MessageBody{channel:ch,msg}
                            }else{p{class:"muted",{t("find.missing")}}}
                            div{class:"row",
                                if focus.read().is_none(){
                                    button{class:"button ghost",onclick:move |_|focus.set(Some((ch,id))),{t("find.context")}}
                                }
                                if state.markers.read().saved.contains(&(ch,id)){
                                    button{class:"button ghost",onclick:move |_|super::comfort::bookmark(state,ch,id),{t("saved.remove")}}
                                }else if !saved {
                                    button{class:"button ghost",onclick:move |_|super::comfort::bookmark(state,ch,id),{t("saved.add")}}
                                }
                                if ch==channel && (state.channel_kind(ch).is_some_and(|k|k.is_private())||state.channel_permissions(ch).allows(Permissions::MANAGE_MESSAGES)){
                                    if pinned(state,ch,id){
                                        button{class:"button ghost",onclick:move |_|set_pin(state,ch,id,false),{t("pins.unpin")}}
                                    }else if !pins {
                                        button{class:"button ghost",onclick:move |_|set_pin(state,ch,id,true),{t("pins.pin")}}
                                    }
                                }
                            }
                        }
                    }
                    if more{button{class:"button ghost",onclick:move |_|limit+=40,{t("find.more")}}}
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
