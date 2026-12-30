//! Account-local encrypted outbox. One sender per channel preserves submission order.
//! Uploads and the sealed request survive a failed attempt.
use std::rc::Rc;
use std::time::{Duration, Instant};

use dioxus_native::prelude::dioxus_core::spawn_forever;
use dioxus_native::prelude::*;
use sivryn_client_core::protocol::api::{MessageQuery, SendMessageRequest};
use sivryn_client_core::protocol::model::{Message, MessageContent, MessageKind};
use sivryn_client_core::protocol::{ChannelId, MessageId};
use tokio::time::timeout;

use super::AppState;
use crate::files::{self, PendingFile};
use crate::i18n::t;
use crate::messages::{ChatMessage, Delivery};
use crate::session::Session;
use crate::{chat, preview};

#[derive(Clone, PartialEq)]
pub(super) enum Status {
    Queued,
    Sending,
    Failed(String),
}

#[derive(Clone)]
pub(super) struct Pending {
    pub channel: ChannelId,
    pub row: ChatMessage,
    pub status: Status,
    pub files: Vec<PendingFile>,
    pub editing: Option<MessageId>,
    strip: bool,
    compress: bool,
    pub transfer: Option<(String, tokio::sync::watch::Sender<bool>)>,
    previews: bool,
    content: MessageContent,
    pub(super) request: Option<SendMessageRequest>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Stored {
    device: sivryn_client_core::protocol::DeviceId,
    channel: ChannelId,
    id: MessageId,
    created_at: i64,
    files: Vec<PendingFile>,
    editing: Option<MessageId>,
    strip: bool,
    compress: bool,
    previews: bool,
    content: MessageContent,
    request: Option<SendMessageRequest>,
}

impl Pending {
    fn persist(&self, s: &Session) -> bool {
        let item = Stored {
            device: s.device_id,
            channel: self.channel,
            id: self.row.id,
            created_at: self.row.created_at,
            files: self.files.clone(),
            editing: self.editing,
            strip: self.strip,
            compress: self.compress,
            previews: self.previews,
            content: self.content.clone(),
            request: self.request.clone(),
        };
        serde_json::to_vec(&item).is_ok_and(|bytes| s.store.put(&format!("pending:{}", item.id), &bytes).is_ok())
    }
}
pub(super) fn restore(s: &Session) -> Vec<Pending> {
    s.store
        .pending_keys()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|k| {
            let p: Stored = serde_json::from_slice(&s.store.get(&k).ok()??).ok()?;
            if p.device != s.device_id {
                return None;
            }
            let row = ChatMessage {
                local_id: Some(p.id),
                id: p.id,
                arrived: None,
                leaving: false,
                author: s.user.id,
                created_at: p.created_at,
                content: Some(p.content.clone()),
                edited: false,
                reactions: vec![],
            };
            Some(Pending {
                channel: p.channel,
                row,
                status: Status::Failed(t("pending.restore").into()),
                files: p.files,
                editing: p.editing,
                strip: p.strip,
                compress: p.compress,
                previews: p.previews,
                transfer: None,
                content: p.content,
                request: p.request,
            })
        })
        .collect()
}
pub(super) fn clear(s: &Session, id: MessageId) {
    if s.store.forget(&format!("pending:{id}")).is_err() {
        tracing::warn!("failed clearing pending record");
    }
}
pub(super) fn enqueue(
    mut state: AppState,
    channel: ChannelId,
    content: MessageContent,
    files: Vec<PendingFile>,
    editing: Option<MessageId>,
) {
    let Some(s) = state.session.cloned() else { return };
    let id = MessageId::new();
    let row = ChatMessage {
        local_id: Some(id),
        id,
        arrived: Some(Instant::now()),
        leaving: false,
        author: s.user.id,
        created_at: chrono::Utc::now().timestamp_millis(),
        content: Some(content.clone()),
        edited: false,
        reactions: vec![],
    };
    let pending = Pending {
        channel,
        row,
        status: Status::Queued,
        files,
        editing,
        previews: state.settings.peek().link_previews,
        strip: state.settings.peek().remove_exif,
        compress: state.settings.peek().compress_images,
        transfer: None,
        content,
        request: None,
    };
    if !pending.persist(&s) {
        state.toast(t("pending.error"), true);
    }
    state.outbox.write().push(pending);
    dispatch(state, channel);
}

pub(super) fn resolve(mut state: AppState, id: MessageId, retry: bool) {
    let mut queue = state.outbox.write();
    let Some(i) = queue.iter().position(|p| p.row.id == id && matches!(p.status, Status::Failed(_))) else { return };
    if !retry {
        if let Some(s) = state.session.peek().as_ref() {
            clear(s, id);
        }
        queue.remove(i);
        return;
    }
    let channel = queue[i].channel;
    queue[i].status = Status::Queued;
    drop(queue);
    dispatch(state, channel);
}

fn active(state: AppState, session: &Session) -> bool {
    state.session.peek().as_ref().is_some_and(|s| Rc::ptr_eq(&s.store, &session.store))
}

fn dispatch(mut state: AppState, channel: ChannelId) {
    let Some(s) = state.session.cloned() else { return };
    let mut queue = state.outbox.write();
    if queue.iter().any(|p| p.channel == channel && p.status == Status::Sending) {
        return;
    }
    let Some(next) = queue.iter_mut().find(|p| p.channel == channel && p.status == Status::Queued) else { return };
    next.status = Status::Sending;
    let mut item = next.clone();
    drop(queue);
    spawn_forever(async move {
        let result = item.deliver(state, &s).await;
        if !active(state, &s) {
            return;
        }
        let mut queue = state.outbox.write();
        let Some(i) = queue.iter().position(|p| p.row.id == item.row.id) else { return };
        match result {
            Ok(msg) => {
                queue.remove(i);
                drop(queue);
                complete(state, &s, item, msg);
            }
            Err(error) => {
                item.status = Status::Failed(error);
                queue[i] = item;
                drop(queue);
                if *state.channel.peek() != Some(channel) {
                    state.toast(format!("{} · {}", state.channel_name(channel), t("chat.send_failed")), true);
                }
            }
        }
        dispatch(state, channel);
    });
}

impl Pending {
    async fn deliver(&mut self, mut state: AppState, s: &Session) -> Result<Message, String> {
        let channel = self.channel;
        for (index, file) in self.files.iter().enumerate().skip(self.content.attachments.len()) {
            let (cancel, mut cancelled) = tokio::sync::watch::channel(false);
            let (progress, mut progress_rx) = tokio::sync::watch::channel(0u64);
            let id = self.row.id;
            let size = file.bytes.len() as u64;
            let start = Instant::now();
            let update = |mut state: AppState, got: u64| {
                if let Some(item) = state.outbox.write().iter_mut().find(|p| p.row.id == id) {
                    let label = format!(
                        "{}/{} · {} · {}",
                        index + 1,
                        self.files.len(),
                        file.name,
                        files::rate_label(start, got, size)
                    );
                    item.transfer = Some((label, cancel.clone()));
                }
            };
            update(state, 0);
            let send = async {
                let mut file = file.clone();
                if self.compress {
                    file = tokio::task::spawn_blocking(move || files::compress(file))
                        .await
                        .map_err(|_| t("transfer.invalid").to_owned())?;
                }
                if self.strip {
                    file = tokio::task::spawn_blocking(move || files::without_exif(file))
                        .await
                        .map_err(|_| t("transfer.invalid").to_owned())??;
                }
                files::upload_progress(s, channel, &file, move |n| {
                    progress.send_replace(n);
                })
                .await
                .map_err(|e| format!("{} · {}", file.name, send_error(e)))
            };
            let upload = timeout(Duration::from_secs(300), send);
            tokio::pin!(upload);
            let uploaded = loop {
                tokio::select! {
                    biased;
                    _=cancelled.changed()=>return Err(t("transfer.cancelled").into()),
                    result=&mut upload=>break result.map_err(|_|t("chat.send_timeout").to_owned())??,
                    _=tokio::time::sleep(Duration::from_millis(150))=>{
                        if !active(state,s){return Err(String::new())}
                        update(state,*progress_rx.borrow_and_update());
                    }
                }
            };
            self.content.attachments.push(uploaded);
            if active(state, s) {
                self.persist(s);
            }
            if !active(state, s) {
                return Err(String::new());
            }
        }
        if !self.files.is_empty()
            && let Some(item) = state.outbox.write().iter_mut().find(|p| p.row.id == self.row.id)
        {
            item.transfer = None;
        }
        if let Some(request) = &self.request {
            // Recover a lost response even on older servers without request IDs.
            if let Ok(page) = s.api.messages(channel, &MessageQuery { limit: Some(100), ..Default::default() }).await
                && let Some(message) = page.into_iter().find(|m| matches_request(s, m, request))
            {
                return Ok(message);
            }
        } else {
            let kind = if self.editing.is_some() { MessageKind::Edit } else { MessageKind::Message };
            self.request = Some(chat::prepare(s, channel, &self.content, kind, self.editing, self.row.id).await?);
        }
        if !active(state, s) {
            return Err(String::new());
        }
        let request = self.request.as_ref().expect("prepared above");
        // The gateway can confirm the send even if the HTTP response is lost.
        if let Some(entry) = state.outbox.write().iter_mut().find(|p| p.row.id == self.row.id) {
            entry.request = Some(request.clone());
            entry.content = self.content.clone();
        } else {
            return Err(String::new());
        }
        if !self.persist(s) {
            state.toast(t("pending.error"), true);
        }
        s.api.send_message(channel, request).await.map_err(send_error)
    }
}

fn send_error(error: sivryn_client_core::ClientError) -> String {
    use sivryn_client_core::ClientError;
    match error {
        ClientError::Network(_) => t("chat.send_timeout").into(),
        ClientError::NotLoggedIn => t("toast.session_ended").into(),
        ClientError::Api { status, message, .. } => match status.as_u16() {
            401 => t("toast.session_ended").into(),
            403 | 404 => t("chat.send_access").into(),
            400 if message.contains("too large") || message.starts_with("files can be at most") => {
                t("chat.send_size").into()
            }
            413 => t("chat.send_size").into(),
            429 | 500..=599 => t("chat.send_server").into(),
            _ => message,
        },
        ClientError::InvalidUrl(_) => t("login.error.unreachable").into(),
    }
}

fn matches_request(s: &Session, msg: &Message, request: &SendMessageRequest) -> bool {
    msg.sender_device_id == s.device_id
        && msg.author_id == s.user.id
        && msg.ciphertext == request.ciphertext
        && msg.kind == request.kind
        && msg.target_id == request.target_id
}

// Whichever confirmation arrives first consumes the item. Later ones are inert.
pub(super) fn confirm(mut state: AppState, s: &Session, msg: &Message) {
    if msg.sender_device_id != s.device_id {
        return;
    }
    let index =
        state.outbox.peek().iter().position(|p| {
            p.channel == msg.channel_id && p.request.as_ref().is_some_and(|r| matches_request(s, msg, r))
        });
    if let Some(i) = index {
        let item = state.outbox.write().remove(i);
        complete(state, s, item, msg.clone());
        dispatch(state, msg.channel_id);
    }
}

fn complete(mut state: AppState, s: &Session, item: Pending, msg: Message) {
    let channel = item.channel;
    let target = item.editing.unwrap_or(msg.id);
    let body = item.content.body.clone();
    let preview_needed = item.previews && item.content.embeds.is_empty() && preview::first_link(&body).is_some();
    if item.editing.is_none()
        && let Some(slug) = crate::klipy::shared(&body)
    {
        super::gifs::change_library(state, |library| library.sent(slug));
    }
    let record = chat::store_own(s, msg, item.content);
    clear(s, item.row.id);
    state.on_new_records(s, channel, vec![record], Delivery::Live);
    if item.editing.is_none()
        && let Some(message) =
            state.messages.write().get_mut(&channel).and_then(|list| list.iter_mut().find(|m| m.id == target))
    {
        message.local_id = Some(item.row.id);
        message.arrived = item.row.arrived;
    }
    if preview_needed {
        let s = s.clone();
        spawn_forever(async move {
            let Some(url) = preview::first_link(&body) else { return };
            let Some(embed) = preview::build(&s, channel, url).await else { return };
            if !active(state, &s) || !state.settings.peek().link_previews {
                return;
            }
            let unchanged = state
                .messages
                .peek()
                .get(&channel)
                .is_some_and(|list| list.iter().any(|m| m.id == target && !m.leaving && m.body() == Some(&body)));
            if !unchanged || state.outbox.peek().iter().any(|p| p.editing == Some(target)) {
                return;
            }
            let content = MessageContent { body, preview_only: true, embeds: vec![embed], ..Default::default() };
            match chat::send(&s, channel, content, MessageKind::Edit, Some(target)).await {
                Ok(record) if active(state, &s) => state.on_new_records(&s, channel, vec![record], Delivery::Live),
                Err(_) => tracing::debug!("link preview unavailable"),
                _ => {}
            }
        });
    }
}
