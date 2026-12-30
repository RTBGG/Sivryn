//! Local, permission-scoped inbox and sliding chat viewport.
use super::{AppState, icons::Icon, widgets::IconButton};
use crate::{chat::HISTORY_PAGE, i18n::t, messages::fold};
use dioxus_native::prelude::*;
use sivryn_client_core::protocol::{ChannelId, MessageId, permissions::Permissions};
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

pub fn go(mut state: AppState, ch: ChannelId, id: MessageId) {
    if !state.channel_permissions(ch).allows(Permissions::VIEW_CHANNEL) {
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

type Entry = (i64, ChannelId, MessageId, String);
async fn entries(state: AppState, channels: Vec<ChannelId>, tab: usize) -> Vec<Entry> {
    let Some(s) = state.session.peek().clone() else { return vec![] };
    let me = s.user.id;
    let mention = crate::mentions::Token::User(me).encode();
    let mut out = Vec::new();
    for ch in channels {
        let mut before = None;
        if tab == 0 && state.unread_count(ch) == 0 {
            continue;
        }
        let marker = state.markers.peek().unread.get(&ch).copied();
        let ack = state.acked.peek().get(&ch).copied();
        loop {
            let Ok(batch) = s.store.records_before(ch, 48, before) else { break };
            let rows = fold(&batch);
            before = rows.first().map(|m| m.id);
            let stop = rows.len() < 48 || (tab == 0 && before.is_some_and(|i| marker.or(ack).is_some_and(|a| i <= a)));
            for msg in rows.into_iter().rev() {
                let hit = match tab {
                    0 => marker.map_or_else(|| ack.is_none_or(|a| msg.id > a), |m| msg.id >= m) && me != msg.author,
                    1 => msg.body().is_some_and(|b| b.contains(&mention)) && me != msg.author,
                    2 => {
                        me != msg.author
                            && msg.content.as_ref().and_then(|c| c.reply_to).is_some_and(|id| {
                                s.store.context(ch, id, 0).ok().is_some_and(|v| v.iter().any(|m| m.author == me))
                            })
                    }
                    3 => msg.author == me && msg.reactions.iter().any(|(_, ids)| ids.iter().any(|i| *i != me)),
                    _ => state.markers.peek().saved.contains(&(ch, msg.id)),
                };
                if hit {
                    let body = msg.body().unwrap_or_default();
                    let preview = if body.contains("||") {
                        t("format.spoiler").to_owned()
                    } else {
                        body.chars().take(100).collect()
                    };
                    let label = format!("{} · {}  {}", state.channel_name(ch), state.username(msg.author), preview);
                    out.push((msg.created_at, ch, msg.id, label));
                }
            }
            if stop {
                break;
            }
            tokio::task::yield_now().await;
        }
    }
    out.sort_by_key(|e| std::cmp::Reverse(e.0));
    out
}

#[component]
pub fn Inbox() -> Element {
    let mut state = use_context::<AppState>();
    let mut tab = use_signal(|| 0usize);
    let mut scope = use_signal(|| 0usize);
    let mut limit = use_signal(|| 80usize);
    let channels = move || {
        let mut list = state.guilds.read().iter().flat_map(|g| g.channels.iter().map(|c| c.id)).collect::<Vec<_>>();
        list.extend(state.dms.read().iter().map(|dm| dm.channel.id));
        list.retain(|ch| {
            state.channel_permissions(*ch).allows(Permissions::VIEW_CHANNEL)
                && match *scope.read() {
                    1 => state.guild_of(*ch) == *state.guild.read(),
                    2 => Some(*ch) == *state.channel.read(),
                    _ => true,
                }
        });
        list
    };
    let results = use_resource(move || {
        let _ = state.unread.read();
        let _ = state.markers.read();
        let _ = state.messages.read();
        entries(state, channels(), *tab.read())
    });
    rsx! {
        div{class:"overlay",onclick:move |_|state.modal.set(None),
            div{class:"dialog wide history-dialog",onclick:move|e|e.stop_propagation(),
                div{class:"dialog-header",h2{{t("inbox.title")}}IconButton{icon:Icon::X,size:18,onclick:move |_|state.modal.set(None)}}
                div{class:"inbox-tabs",
                    for (i,key) in ["inbox.unread","inbox.mentions","inbox.replies","inbox.reactions","saved.title"].into_iter().enumerate(){
                        button{class:if *tab.read()==i{"button primary"}else{"button ghost"},onclick:move |_|tab.set(i),{t(key)}}
                    }
                }
                div{class:"inbox-tabs",
                    for (i,key) in ["inbox.all","inbox.guild","inbox.channel"].into_iter().enumerate(){
                        button{class:if *scope.read()==i{"button"}else{"button ghost"},onclick:move |_|scope.set(i),{t(key)}}
                    }
                    button{class:"button",onclick:move |_|{for ch in channels(){if state.unread_count(ch)>0{state.mark_read(ch);}}},{t("inbox.read")}}
                }
                div{class:"history-list",
                    if let Some(list)=results.read().as_ref(){
                        if list.is_empty(){span{class:"muted",{t("inbox.empty")}}}
                        for (_,ch,id,label) in list.iter().take(*limit.read()).cloned(){
                            div{class:"history-hit",onclick:move |_|go(state,ch,id),"{label}"}
                        }
                        if list.len()>*limit.read(){button{class:"button",onclick:move |_|limit+=80,"…"}}
                    }else{span{"…"}}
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
