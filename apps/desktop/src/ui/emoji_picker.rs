//! Emoji picker for reactions and the message box.

use dioxus_native::prelude::*;
use sivryn_client_core::protocol::{ChannelId, MessageId, model::ChannelKind};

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
pub(super) enum Page {
    Emoji,
    Gifs,
    Stickers,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum PickerTarget {
    React(ChannelId, MessageId),
    Composer(ChannelId, Page),
}

impl PickerTarget {
    fn channel(self) -> ChannelId {
        match self {
            Self::Composer(channel, _) | Self::React(channel, _) => channel,
        }
    }
}

/// Keep reactions above menus. The voice sidebar clips its children and can
/// be narrower than a picker, so it also uses the window-level layer.
pub(super) fn floating(state: AppState) -> bool {
    match *state.picker.read() {
        Some(PickerTarget::React(..)) => true,
        Some(PickerTarget::Composer(channel, _)) => state.channel_kind(channel) == Some(ChannelKind::Voice),
        None => false,
    }
}

pub fn open_for_reaction(mut state: AppState, channel: ChannelId, message: MessageId) {
    state.picker.set(Some(PickerTarget::React(channel, message)));
}

pub(super) fn dismiss(mut state: AppState) {
    if state.picker.peek().is_some() {
        state.picker.set(None);
    }
}

// Only an explicit close should take focus back from the search field.
// Outside clicks must still be able to focus the control under the pointer.
pub(super) fn close(state: AppState) {
    let target = *state.picker.peek();
    dismiss(state);
    if let Some(PickerTarget::Composer(channel, _)) = target {
        super::chat_view::focus_composer(channel);
    }
}

#[component]
pub(super) fn PickerButton(channel: ChannelId, page: Page) -> Element {
    let mut state = use_context::<AppState>();
    let target = PickerTarget::Composer(channel, page);
    let gif = page == Page::Gifs;
    let active = *state.picker.read() == Some(target);
    let kind = if gif { "gif-open" } else { "emoji-open" };
    let title = if gif { t("gif.title") } else { t("emoji.title") };
    let selected = if active { "active" } else { "" };
    rsx! {
        button {
            class: "composer-button {kind} {selected}",
            aria_label: title,
            aria_expanded: active,
            "data-tooltip": title,
            onmousedown: move |e| e.stop_propagation(),
            onclick: move |_| {
                if active {
                    close(state);
                } else {
                    state.picker.set(Some(target));
                }
            },
            if gif {
                "GIF"
            } else {
                Svg { icon: Icon::Smile, size: 20 }
            }
        }
    }
}

fn choose(mut state: AppState, target: PickerTarget, emoji: &str) {
    super::comfort::change(state, |m| {
        m.recent_emoji.retain(|v| v != emoji);
        m.recent_emoji.insert(0, emoji.into());
        m.recent_emoji.truncate(16);
    });
    match target {
        PickerTarget::React(channel, message) => {
            state.picker.set(None);
            super::chat_view::toggle_reaction(state, channel, message, emoji.to_owned());
        }
        // Stays open, so several emoji can be added in a row.
        PickerTarget::Composer(channel, _) => {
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
    let Some(target) = *state.picker.read() else { return rsx! {} };
    let channel = target.channel();
    let mut reaction_page = use_signal(|| Page::Emoji);
    let (page, composer) = match target {
        PickerTarget::Composer(_, page) => (page, true),
        PickerTarget::React(_, _) => (*reaction_page.read(), false),
    };
    let allow_gifs = composer && !state.composer.peek().get(&channel).is_some_and(|c| c.editing.is_some());
    let allow_stickers = state.guild_of(channel).is_some();
    // Composer pickers already follow their editor, including the space reserved for members.
    let beside_members = !composer
        && state.settings.read().member_list
        && matches!(state.channel_kind(channel), Some(ChannelKind::Text | ChannelKind::Group));
    let offset = if beside_members { "beside-members" } else { "" };
    rsx! {
        div {
            class: "popover emoji-picker {offset}",
            role: "dialog",
            aria_label: t("picker.title"),
            onmousedown: move |e| e.stop_propagation(),
            div { class: "panel-tabs picker-tabs",
                for (destination, label) in [
                    (Page::Emoji, "picker.emoji"),
                    (Page::Gifs, "picker.gifs"),
                    (Page::Stickers, "picker.stickers"),
                ]
                {
                    if (destination != Page::Gifs || allow_gifs)
                        && (destination != Page::Stickers || allow_stickers)
                    {
                        button {
                            class: if page == destination { "panel-tab selected" } else { "panel-tab" },
                            aria_pressed: page == destination,
                            onclick: move |_| {
                                if composer {
                                    state.picker.set(Some(PickerTarget::Composer(channel, destination)));
                                } else {
                                    reaction_page.set(destination);
                                }
                            },
                            {t(label)}
                        }
                    }
                }
                span { class: "topbar-spacer" }
                super::widgets::IconButton {
                    icon: Icon::X,
                    size: 18,
                    title: t("common.close"),
                    onclick: move |_| close(state),
                }
            }
            if page == Page::Gifs && allow_gifs {
                super::gifs::GifSearch { key: "{channel}", channel }
            } else {
                for current in [page] {
                    EmojiGrid {
                        key: "{channel}-{current:?}",
                        target,
                        stickers: current == Page::Stickers,
                    }
                }
            }
        }
    }
}

#[component]
fn EmojiGrid(target: PickerTarget, stickers: bool) -> Element {
    let state = use_context::<AppState>();
    let mut query = use_signal(String::new);
    let mut group = use_signal(|| GROUPS[0].0);
    let channel = target.channel();
    let star = move |e: MouseEvent, glyph: &str| {
        if super::menu::right_click(&e).is_some() {
            super::comfort::change(state, |m| {
                if let Some(i) = m.favorite_emoji.iter().position(|v| v == glyph) {
                    m.favorite_emoji.remove(i);
                } else {
                    m.favorite_emoji.insert(0, glyph.to_owned());
                    m.favorite_emoji.truncate(16);
                }
            });
        }
    };
    let marks = state.markers.read();
    let mut quick = Vec::new();
    for glyph in marks.favorite_emoji.iter().chain(&marks.recent_emoji).map(String::as_str).chain(emoji::QUICK) {
        if !quick.contains(&glyph) && !glyph.starts_with(':') {
            quick.push(glyph);
        }
    }
    let q = query.read().clone();
    let needle = q.trim().trim_matches(':').to_lowercase();
    let custom = super::custom_emoji::available(state, channel)
        .into_iter()
        .filter(|e| e.name.contains(&needle) && e.name.starts_with("sticker_") == stickers)
        .collect::<Vec<_>>();
    let results: Vec<emoji::Emoji> = if stickers {
        vec![]
    } else if q.trim().is_empty() {
        emoji::in_group(*group.read()).collect()
    } else {
        emoji::search(&q)
    };

    rsx! {
        div { class: "picker-search",
            Svg { icon: Icon::Search, size: 16 }
            input {
                autofocus: "true",
                value: "{query}",
                aria_label: if stickers { t("picker.search_stickers") } else { t("emoji.search") },
                placeholder: if stickers { t("picker.search_stickers") } else { t("emoji.search") },
                oninput: move |e| query.set(e.value()),
                onkeydown: move |e| {
                    if e.key() == Key::Escape {
                        close(state);
                    }
                },
            }
        }
        if !stickers && q.trim().is_empty() {
            div { class: "emoji-quick",
                for glyph in quick.into_iter().take(10).map(String::from) {
                    div {
                        key: "{glyph}",
                        class: if marks.favorite_emoji.contains(&glyph) { "emoji-cell emoji starred" } else { "emoji-cell emoji" },
                        "data-tooltip": format!("{} · {}", emoji::label(&glyph), t("emoji.star")),
                        onmousedown: {
                            let g = glyph.clone();
                            move |e| star(e, &g)
                        },
                        onclick: {
                            let g = glyph.clone();
                            move |_| choose(state, target, &g)
                        },
                        "{glyph}"
                    }
                }
            }
        }
        if results.is_empty() && custom.is_empty() {
            div { class: "panel-empty",
                div { class: "panel-empty-icon",
                    Svg {
                        icon: if stickers { Icon::Image } else { Icon::Search },
                        size: 27,
                    }
                }
                if stickers && needle.is_empty() {
                    h3 { {t("picker.empty_stickers")} }
                    p { {t("picker.sticker_hint")} }
                } else {
                    p { {if stickers { t("picker.no_stickers") } else { t("emoji.none") }} }
                }
            }
        } else {
            div { class: "emoji-grid",
                for e in custom {
                    div {
                        key: "{e.file_id}",
                        class: if stickers { "sticker-cell" } else { "emoji-cell" },
                        "data-tooltip": ":{e.name}:",
                        onclick: move |_| choose(state, target, &format!(":{}:", e.name)),
                        super::custom_emoji::Glyph { file: e.file_id, size: if stickers { 80 } else { 28 } }
                    }
                }
                for e in results {
                    div {
                        key: "{e.emoji}",
                        class: "emoji-cell emoji",
                        "data-tooltip": emoji::label(e.emoji),
                        onmousedown: move |event| star(event, e.emoji),
                        onclick: move |_| choose(state, target, e.emoji),
                        "{e.emoji}"
                    }
                }
            }
        }
        if !stickers {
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
