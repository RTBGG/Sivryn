//! Threads group existing encrypted replies. Poll votes are encrypted reactions.
use super::{
    AppState, chat_view,
    icons::{Icon, Svg},
    outbox,
    widgets::IconButton,
};
use crate::{i18n::t, messages::ChatMessage};
use dioxus_native::prelude::*;
use sivryn_client_core::protocol::{ChannelId, MessageId, model::MessageContent};

pub const VOTES: [&str; 10] = ["1️⃣", "2️⃣", "3️⃣", "4️⃣", "5️⃣", "6️⃣", "7️⃣", "8️⃣", "9️⃣", "🔟"];

fn options(text: &str) -> Option<Vec<String>> {
    let values = text.lines().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect::<Vec<_>>();
    let mut seen = std::collections::HashSet::new();
    ((2..=10).contains(&values.len())
        && values.iter().all(|v| v.chars().count() <= 100 && seen.insert(v.to_lowercase())))
    .then_some(values)
}

#[component]
pub(super) fn NewPoll(channel: ChannelId) -> Element {
    let mut state = use_context::<AppState>();
    let mut title = use_signal(String::new);
    let mut choices = use_signal(String::new);
    let send = move |_| {
        let body = title.read().trim().to_owned();
        let Some(poll) = options(&choices.read()).filter(|_| (1..=240).contains(&body.chars().count())) else {
            state.toast(t("poll.invalid"), true);
            return;
        };
        let content = MessageContent { body: crate::emoji::expand(&body), poll, ..Default::default() };
        state.modal.set(None);
        outbox::enqueue(state, channel, content, vec![], None);
    };
    rsx! {
        div { class: "overlay", onclick: move |_| state.modal.set(None),
            div {
                class: "dialog poll-dialog",
                onclick: move |e| e.stop_propagation(),
                div { class: "dialog-header",
                    div { class: "panel-title",
                        Svg { icon: Icon::Poll, size: 21 }
                        h2 { {t("poll.new")} }
                    }
                    IconButton {
                        icon: Icon::X,
                        size: 18,
                        title: t("common.close"),
                        onclick: move |_| state.modal.set(None),
                    }
                }
                div { class: "field",
                    span { class: "field-label", {t("poll.question")} }
                    input {
                        class: "input",
                        autofocus: "true",
                        maxlength: "240",
                        placeholder: t("poll.example"),
                        value: "{title}",
                        oninput: move |e| title.set(e.value()),
                    }
                }
                div { class: "field",
                    div { class: "poll-caption",
                        span { class: "field-label", {t("poll.answers")} }
                        span { class: "muted small",
                            "{choices.read().lines().filter(|s|!s.trim().is_empty()).count()} / 10"
                        }
                    }
                    textarea {
                        class: "input poll-input",
                        rows: "5",
                        placeholder: t("poll.hint"),
                        value: "{choices}",
                        oninput: move |e| choices.set(e.value()),
                    }
                }
                div { class: "form-note",
                    Svg { icon: Icon::Info, size: 16 }
                    span { {t("poll.public")} }
                }
                div { class: "dialog-actions",
                    button {
                        class: "button ghost",
                        onclick: move |_| state.modal.set(None),
                        {t("common.cancel")}
                    }
                    button { class: "button primary", onclick: send,
                        Svg { icon: Icon::Send, size: 16 }
                        {t("poll.send")}
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn Poll(channel: ChannelId, msg: ChatMessage) -> Element {
    let state = use_context::<AppState>();
    let Some(content) = msg.content.as_ref() else { return rsx! {} };
    let pending = msg.local_id == Some(msg.id);
    rsx! {
        div{class:"poll",
            for (option,glyph) in content.poll.iter().zip(VOTES){
                {
                    let voters=msg.reactions.iter().find(|(g,_)|g==glyph).map(|(_,ids)|ids.as_slice()).unwrap_or_default();
                    let selected=state.me().is_some_and(|id|voters.contains(&id));
                    let names=voters.iter().map(|u|state.username(*u)).collect::<Vec<_>>().join(", ");
                    let tip=if names.is_empty(){crate::emoji::label(glyph)}else{format!("{} {} {names}",crate::emoji::label(glyph),t("emoji.reaction_by"))};
                    rsx!{
                        div{class:if selected{"poll-option selected"}else{"poll-option"},"data-tooltip":tip,
                            onclick:move |_|if !pending{chat_view::toggle_reaction(state,channel,msg.id,glyph.into())},
                            span{class:"emoji","{glyph}"}
                            span{class:"poll-label","{option}"}
                            strong{"{voters.len()}"}
                        }
                    }
                }
            }
            span{class:"muted small",{t("poll.public")}}
        }
    }
}

fn parent(msg: &ChatMessage) -> Option<MessageId> {
    msg.content.as_ref()?.reply_to
}

/// Walk to the earliest available ancestor, then include its descendants
/// in chronological order. Ignore missing, cyclic and forward references.
fn thread_ids(mut id: MessageId, links: &std::collections::BTreeMap<MessageId, Option<MessageId>>) -> Vec<MessageId> {
    while let Some(Some(up)) = links.get(&id) {
        if *up >= id || !links.contains_key(up) {
            break;
        }
        id = *up;
    }
    let mut tree = std::collections::BTreeSet::from([id]);
    for (&child, &up) in links.range(id..) {
        if up.is_some_and(|p| tree.contains(&p)) {
            tree.insert(child);
        }
    }
    tree.into_iter().collect()
}

#[component]
pub(super) fn Thread(channel: ChannelId, id: MessageId) -> Element {
    let mut state = use_context::<AppState>();
    let Some(session) = state.session.cloned() else { return rsx! {} };
    let store = session.store.clone();
    let data = use_resource(move || {
        let store = store.clone();
        let _ = state.messages.read();
        async move {
            let mut links = std::collections::BTreeMap::new();
            let mut before = None;
            loop {
                let records = store.records_before(channel, 64, before).ok()?;
                let rows = crate::messages::fold(&records);
                before = rows.iter().map(|m| m.id).min();
                for m in &rows {
                    links.insert(m.id, parent(m));
                }
                if rows.len() < 64 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            Some(thread_ids(id, &links))
        }
    });
    let mut show = use_signal(|| 50usize);
    let ids = data.read();
    let list = ids.as_ref().and_then(Option::as_ref);
    let root = list.and_then(|ids| ids.first()).copied().unwrap_or(id);
    let rows = list
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .rev()
        .take(*show.read())
        .rev()
        .filter_map(|m| session.store.context(channel, *m, 0).ok()?.pop())
        .collect::<Vec<_>>();
    rsx! {
        div {
            class: "overlay drawer-overlay",
            onclick: move |_| state.modal.set(None),
            div {
                class: "dialog history-dialog",
                onclick: move |e| e.stop_propagation(),
                div { class: "dialog-header",
                    div { class: "panel-title",
                        Svg { icon: Icon::Reply, size: 20 }
                        h2 { {t("thread.title")} }
                    }
                    IconButton {
                        icon: Icon::X,
                        size: 18,
                        title: t("common.close"),
                        onclick: move |_| state.modal.set(None),
                    }
                }
                div { class: "history-list",
                    if list.is_some_and(|ids| ids.len() > *show.read()) {
                        button {
                            class: "button ghost",
                            onclick: move |_| show += 50,
                            {t("find.more")}
                        }
                    }
                    if rows.is_empty() {
                        p { class: "muted", {if ids.is_none() { "…" } else { t("find.missing") }} }
                    }
                    for msg in &rows {
                        div {
                            key: "{msg.id}",
                            class: if msg.id == id { "history-hit selected" } else { "history-hit" },
                            div { class: "history-author",
                                {state.display_name_in(state.guild_of(channel), msg.author)}
                                span { class: "muted",
                                    " · {chat_view::day_label(msg.created_at)} {chat_view::time_label(msg.created_at)}"
                                }
                            }
                            chat_view::MessageBody { channel, msg: msg.clone() }
                        }
                    }
                }
                if !rows.is_empty() {
                    button {
                        class: "button primary",
                        onclick: move |_| {
                            state.modal.set(None);
                            chat_view::reply_to(state, channel, root);
                            chat_view::focus_composer(channel);
                        },
                        {t("thread.reply")}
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
    fn poll_limits_and_thread_isolation() {
        assert_eq!(options(" a\n\nb ").unwrap(), ["a", "b"]);
        for invalid in ["", "a", "A\na", "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11"] {
            assert!(options(invalid).is_none());
        }
        let [a, b, c, d] = std::array::from_fn(|_| MessageId::new());
        let links = [(a, None), (b, None), (c, Some(a)), (d, Some(c))].into_iter().collect();
        assert_eq!(thread_ids(d, &links), [a, c, d]);
        assert_eq!(thread_ids(b, &links), [b]);
    }
}
