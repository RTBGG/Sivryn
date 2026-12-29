//! Emoji picker for reactions and the message box.

use dioxus_native::prelude::*;
use sivryn_client_core::protocol::{ChannelId, MessageId};

use super::AppState;
use super::icons::{Icon, Svg};
use crate::emoji::{self, GROUPS};
use crate::i18n::t;

#[derive(Clone, PartialEq)]
pub(super) struct Tooltip {
    label: String,
    position: String,
}

/// One overlay above all scroll containers. The renderer reports the actual
/// text cluster, so this also works in drafts, excerpts, names and profiles.
pub(super) fn use_tooltip() -> Signal<Option<Tooltip>> {
    let mut tip = use_signal(|| None);
    use_hook(move || {
        let (tx, mut rx) = tokio::sync::watch::channel(None::<Tooltip>);
        blitz_dom::hover::set_handler(move |hit| {
            let next = hit.and_then(|hit| {
                let label = match hit.target {
                    blitz_dom::hover::Target::Tooltip(label) => label.to_owned(),
                    blitz_dom::hover::Target::Text { text, byte } => format!(":{}:", emoji::hovered_code(text, byte)?),
                };
                // Open towards the roomier side, clear of the entire line or button.
                let x = if hit.x < hit.width / 2.0 {
                    format!("left: {}px", hit.x.round())
                } else {
                    format!("right: {}px", (hit.width - hit.x).round())
                };
                let y = if hit.top + hit.bottom < hit.height {
                    format!("top: {}px", hit.bottom.round() + 5.0)
                } else {
                    format!("bottom: {}px", (hit.height - hit.top).round() + 5.0)
                };
                Some(Tooltip { label, position: format!("{x}; {y};") })
            });
            tx.send_if_modified(|current| {
                if *current == next {
                    return false;
                }
                *current = next;
                true
            });
        });
        dioxus_native::prelude::dioxus_core::spawn_forever(async move {
            while rx.changed().await.is_ok() {
                if rx.borrow_and_update().is_some() && tip.peek().is_none() {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
                tip.set(rx.borrow_and_update().clone());
            }
        });
    });
    tip
}

#[component]
pub(super) fn EmojiTooltip(tip: Signal<Option<Tooltip>>) -> Element {
    let tip = tip.read();
    let Some(tip) = tip.as_ref() else { return rsx! {} };
    rsx! { div { class: "emoji-tooltip", style: "{tip.position}", "{tip.label}" } }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PickerTarget {
    /// React to a message.
    React(ChannelId, MessageId),
    /// Insert into a channel's message box.
    Composer(ChannelId),
}

pub fn open_for_reaction(mut state: AppState, channel: ChannelId, message: MessageId) {
    state.picker.set(Some(PickerTarget::React(channel, message)));
}

pub fn open_for_composer(mut state: AppState, channel: ChannelId) {
    state.picker.set(Some(PickerTarget::Composer(channel)));
}

fn choose(mut state: AppState, target: PickerTarget, emoji: &str) {
    match target {
        PickerTarget::React(channel, message) => {
            state.picker.set(None);
            super::chat_view::toggle_reaction(state, channel, message, emoji.to_owned());
        }
        // Stays open, so several emoji can be added in a row.
        PickerTarget::Composer(channel) => {
            state.composer.write().entry(channel).or_default().draft.push_str(emoji);
            state.save_draft(channel);
            // Back into the message box, right after the emoji.
            super::chat_view::focus_composer(channel);
        }
    }
}

#[component]
pub fn EmojiPicker() -> Element {
    let mut state = use_context::<AppState>();
    let mut query = use_signal(String::new);
    let mut group = use_signal(|| GROUPS[0].0);
    let Some(target) = *state.picker.read() else { return rsx! {} };

    let channel = match target {
        PickerTarget::Composer(c) | PickerTarget::React(c, _) => c,
    };
    let q = query.read().clone();
    let needle = q.trim().trim_matches(':').to_lowercase();
    let custom = super::custom_emoji::available(state, channel)
        .into_iter()
        .filter(|e| e.name.contains(&needle))
        .collect::<Vec<_>>();
    let results: Vec<emoji::Emoji> =
        if q.trim().is_empty() { emoji::in_group(*group.read()).collect() } else { emoji::search(&q) };

    rsx! {
        div { class: "menu-backdrop", onmousedown: move |_| state.picker.set(None) }
        div { class: "emoji-picker", onmousedown: move |e| e.stop_propagation(),
            div { class: "emoji-search",
                Svg { icon: Icon::Search, size: 16 }
                input {
                    autofocus: "true",
                    value: "{query}",
                    placeholder: t("emoji.search"),
                    oninput: move |e| query.set(e.value()),
                    onkeydown: move |e| {
                        if e.key() == Key::Escape {
                            state.picker.set(None);
                        }
                    },
                }
            }
            if q.trim().is_empty() {
                div { class: "emoji-quick",
                    for e in emoji::QUICK {
                        div { key: "{e}", class: "emoji-cell emoji", "data-tooltip": emoji::label(e),
                            onclick: move |_| choose(state, target, e), "{e}"
                        }
                    }
                }
            }
            div { class: "emoji-grid",
                if results.is_empty() && custom.is_empty() {
                    div { class: "muted emoji-empty", {t("emoji.none")} }
                }
                for e in custom {
                    div{key:"{e.file_id}",class:"emoji-cell","data-tooltip":":{e.name}:",
                        onclick:move |_|choose(state,target,&format!(":{}:",e.name)),
                        super::custom_emoji::Glyph{file:e.file_id,size:28}
                    }
                }
                for e in results {
                    div {
                        key: "{e.emoji}",
                        class: "emoji-cell emoji",
                        "data-tooltip": emoji::label(e.emoji),
                        onclick: move |_| choose(state, target, e.emoji),
                        "{e.emoji}"
                    }
                }
            }
            div { class: "emoji-groups",
                for (g, icon) in GROUPS {
                    div {
                        key: "{g}",
                        "data-tooltip": emoji::label(icon),
                        class: if *group.read() == g && q.trim().is_empty() { "emoji-group active emoji" } else { "emoji-group emoji" },
                        onclick: move |_| {
                            query.set(String::new());
                            group.set(g);
                        },
                        "{icon}"
                    }
                }
            }
        }
    }
}
