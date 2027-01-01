//! KLIPY picker and inline playback. The message itself is an ordinary MLS
//! text message, so older clients can show the same clickable page link.
use super::{
    AppState, chat_view,
    icons::{Icon, Svg},
    media::{FrameCanvas, Frames},
    widgets::use_hover,
};
use crate::{
    files,
    i18n::t,
    klipy::{self, Feed, Hit, Key as AppKey, Library},
};
use dioxus_native::prelude::*;
use sivryn_client_core::protocol::ChannelId;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::watch;

pub(super) fn change_library(mut state: AppState, edit: impl FnOnce(&mut Library)) {
    let Some(s) = state.session.peek().clone() else { return };
    let mut next = state.gif_library.peek().clone();
    edit(&mut next);
    if s.store.save_gif_library(&next).is_ok() {
        state.gif_library.set(next);
    } else {
        state.toast(t("gif.save_error"), true);
    }
}

fn choose(mut state: AppState, channel: ChannelId, slug: &str) {
    let link = klipy::link(slug);
    {
        let mut composers = state.composer.write();
        let c = composers.entry(channel).or_default();
        if let Some(range) = klipy::shared(&c.draft).and_then(|slug| c.draft.substr_range(slug)) {
            // The slice points at the exact slug outside Markdown code spans.
            c.draft.replace_range(range, slug);
        } else {
            if !c.draft.is_empty() && !c.draft.ends_with('\n') {
                c.draft.push('\n');
            }
            c.draft.push_str(&link);
        }
    }
    state.save_draft(channel);
    state.picker.set(None);
    chat_view::focus_composer(channel);
}

#[component]
fn Favorite(slug: String) -> Element {
    let state = use_context::<AppState>();
    let saved = state.gif_library.read().is_favorite(&slug);
    let class = if saved { "gif-star saved" } else { "gif-star" };
    let label = if saved { t("gif.remove") } else { t("gif.add") };
    rsx! {
        button {
            class,
            aria_label: label,
            "data-tooltip": label,
            aria_pressed: saved,
            onclick: move |e| {
                e.stop_propagation();
                change_library(state, |l| l.toggle(&slug));
            },
            if saved {
                "★"
            } else {
                "☆"
            }
        }
    }
}

#[component]
fn Playback(slug: String, onready: EventHandler<bool>, size: Signal<Option<(u32, u32)>>) -> Element {
    let state = use_context::<AppState>();
    let public_link = klipy::link(&slug);
    let favorite = slug.clone();
    let loaded = use_resource(move || {
        let slug = slug.clone();
        let session = state.session.peek().clone();
        async move {
            let session = session.ok_or(t("gif.error"))?;
            let key = AppKey::configured(&session).await.ok_or(t("gif.no_key"))?;
            let page = Feed::Saved(vec![slug]).fetch(&key, 1).await.map_err(klipy::Error::label)?;
            let hit = page.data.first().ok_or(t("gif.unavailable"))?;
            // A large rendition may exceed the local decoding budget.
            for small in [false, true] {
                if let Some(url) = hit.url(small)
                    && let Ok(decoded) = klipy::animation(url, small).await
                {
                    let dims = (decoded.width, decoded.height);
                    return Ok((Frames(files::play(decoded)), dims));
                }
            }
            Err(t("gif.invalid"))
        }
    });
    use_effect(move || {
        if let Some(result) = loaded.read().as_ref() {
            if let Ok((_, dimensions)) = result {
                let mut size = size;
                if *size.peek() != Some(*dimensions) {
                    size.set(Some(*dimensions));
                }
            }
            onready.call(result.is_ok());
        }
    });
    let content = loaded.read();
    match content.as_ref() {
        Some(Ok((frames, _))) => {
            rsx! {div{class:"gif-playback",FrameCanvas{frames:frames.clone()} Favorite{slug:favorite}}}
        }
        Some(Err(message)) => rsx! {
            p{class:"muted small","{message}"}
            button{class:"button ghost",onclick:move |_|files::open_link(&public_link),{t("gif.browser_open")}}
        },
        None => rsx! {p{class:"muted small",{t("common.wait")}}},
    }
}

// Reserve the playback area while offscreen. Scrolling past long histories
// should neither move the scroll anchor nor download every GIF in the list.
pub(super) fn use_visibility_watch() -> (u64, watch::Receiver<bool>) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = use_hook(|| NEXT.fetch_add(1, Ordering::Relaxed));
    let events = use_hook(move || {
        let (tx, rx) = watch::channel(false);
        blitz_dom::watch_visibility(id.to_string(), move |visible| {
            tx.send_if_modified(|previous| std::mem::replace(previous, visible) != visible);
        });
        rx
    });
    use_drop(move || blitz_dom::unwatch_visibility(&id.to_string()));
    (id, events)
}
fn use_visibility() -> (u64, Signal<bool>) {
    let (id, events) = use_visibility_watch();
    let mut visible = use_signal(|| false);
    use_future(move || {
        let mut events = events.clone();
        async move {
            while events.changed().await.is_ok() {
                if *events.borrow_and_update() {
                    // Ignore rows that only flash by during a fast scroll.
                    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                }
                let next = *events.borrow_and_update();
                if next != *visible.peek() {
                    visible.set(next);
                }
            }
        }
    });
    (id, visible)
}

#[component]
pub(super) fn SharedGif(slug: String, automatic: bool, onready: EventHandler<bool>) -> Element {
    let mut open = use_signal(|| automatic);
    let (id, visible) = use_visibility();
    // Keep only the aspect ratio when offscreen so scroll anchors stay stable.
    let size = use_signal(|| None::<(u32, u32)>);
    let (w, h) = size.read().unwrap_or((404, 240));
    let width = (240. * f64::from(w) / f64::from(h.max(1))).clamp(1., 404.);
    rsx! {
        div{class:"gif-shared","data-visibility-watch":"{id}",
            if *open.read(){
                div{class:"gif-stage",style:"width:{width}px; aspect-ratio:{w} / {h};",
                    if *visible.read(){Playback{slug,onready,size}}
                }
            }else{
                div{class:"row",button{class:"button ghost gif-load",onclick:move |_|open.set(true),{t("gif.load")}} Favorite{slug}}
                span{class:"muted small",{t("gif.consent")}}
            }
        }
    }
}

#[component]
fn Preview(url: String) -> Element {
    let (active, mark) = use_hover();
    let gate = use_hook(|| std::rc::Rc::new(watch::channel(false)));
    let changed = *gate.0.borrow() != active;
    if changed {
        gate.0.send_replace(active);
    }
    let rx = gate.1.clone();
    let loaded = use_resource(move || {
        let url = url.clone();
        let rx = rx.clone();
        async move { klipy::animation(&url, true).await.map(|d| Frames(files::play_gated(d, rx))) }
    });
    let content = loaded.read();
    rsx! {
        div{class:if active{"gif-preview enlarged"}else{"gif-preview"},onmousemove:mark,
            match content.as_ref(){
                None=>rsx!{"…"},
                Some(Ok(frames))=>rsx!{FrameCanvas{frames:frames.clone(),cover:true}},
                Some(Err(_))=>rsx!{span{class:"muted small",{t("gif.invalid")}}},
            }
        }
    }
}

#[derive(Default)]
struct Results {
    items: Vec<Hit>,
    page: usize,
    busy: bool,
    end: bool,
    error: Option<klipy::Error>,
}
fn load_page(mut results: Signal<Results>, api_key: AppKey, feed: Feed) {
    let page = {
        let mut r = results.write();
        if r.busy || r.end {
            return;
        }
        r.busy = true;
        r.error = None;
        r.page + 1
    };
    spawn(async move {
        let response = feed.fetch(&api_key, page).await;
        let mut r = results.write();
        r.busy = false;
        match response {
            Ok(data) => {
                r.page = page;
                r.end = !data.has_next;
                r.items.extend(data.data);
            }
            Err(error) => r.error = Some(error),
        }
    });
}

const ROW: f32 = 106.;
const COLUMNS: usize = 3;

#[component]
fn Grid(api_key: AppKey, tab: Tab, channel: ChannelId) -> Element {
    let state = use_context::<AppState>();
    // Freeze the page boundaries when a favorite is removed. Re-fetching the
    // shortened list mid-scroll could skip the first item on the next page.
    let feed = use_hook(|| match &tab {
        Tab::Trending | Tab::Categories => Feed::Trending,
        Tab::Search(term) => Feed::Search(term.clone()),
        Tab::Favorites => Feed::Saved(state.gif_library.peek().favorites.clone()),
        Tab::Recent => Feed::Saved(state.gif_library.peek().recent.clone()),
    });
    let results = use_signal(Results::default);
    let mut top = use_signal(|| 0usize);
    let load = move || load_page(results, api_key.clone(), feed.clone());
    let first = load.clone();
    use_effect(first);

    // Keep placeholder rows for native scrolling. Unmount offscreen
    // decoders and cancel obsolete page requests when the query changes.
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = use_hook(|| NEXT.fetch_add(1, Ordering::Relaxed));
    let events = use_hook(move || {
        let (tx, rx) = watch::channel((0., 0., 0.));
        blitz_dom::watch_scroll(id.to_string(), move |offset, height, max| {
            tx.send_replace((offset, height, max));
        });
        rx
    });
    use_drop(move || blitz_dom::unwatch_scroll(&id.to_string()));
    let more = load.clone();
    use_future(move || {
        let mut events = events.clone();
        let more = more.clone();
        async move {
            while events.changed().await.is_ok() {
                let (offset, _, max) = *events.borrow_and_update();
                let row = (offset / ROW) as usize;
                if row != *top.peek() {
                    top.set(row);
                }
                if offset + ROW >= max && results.peek().error.is_none() && !results.peek().busy && !results.peek().end
                {
                    more();
                }
            }
        }
    });
    let r = results.read();
    let row = *top.read();
    let library = (tab == Tab::Favorites).then(|| state.gif_library.read());
    let visible = r
        .items
        .iter()
        .filter(|item| library.as_ref().is_none_or(|lib| lib.is_favorite(&item.slug)))
        .collect::<Vec<_>>();
    let (icon, empty, hint) = match tab {
        Tab::Favorites if library.as_ref().is_some_and(|lib| lib.favorites.is_empty()) => {
            (Icon::Star, "gif.no_favorites", "gif.favorite_hint")
        }
        Tab::Recent if state.gif_library.peek().recent.is_empty() => (Icon::Clock, "gif.no_recent", "gif.recent_hint"),
        Tab::Favorites | Tab::Recent => (Icon::Image, "gif.missing_items", "gif.unavailable_hint"),
        _ => (Icon::Search, "gif.no_matches", "gif.search_hint"),
    };
    rsx! {
        div { class: "gif-grid", "data-scroll-watch": "{id}",
            for (i, hits) in visible.chunks(COLUMNS).enumerate() {
                div { class: "gif-row", key: "{i}",
                    if i >= row.saturating_sub(1) && i <= row + 3 {
                        for (j, hit) in hits.iter().enumerate() {
                            {
                                let slug = hit.slug.clone();
                                let usable = hit.usable();
                                rsx! {
                                    div {
                                        key: "{j}-{hit.slug}",
                                        class: "gif-card",
                                        "data-tooltip": "{hit.title}",
                                        onclick: move |_| {
                                            if usable {
                                                choose(state, channel, &slug)
                                            }
                                        },
                                        if let Some(url) = hit.url(true) {
                                            Preview { url: url.to_owned() }
                                        } else {
                                            span { class: "muted small", "{hit.title}" }
                                        }
                                        if usable {
                                            Favorite { slug: hit.slug.clone() }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if r.busy {
                p { class: "muted", {t("common.wait")} }
            } else if !r.end {
                if let Some(err) = r.error {
                    p { class: "muted", {err.label()} }
                }
                button { class: "button ghost", onclick: move |_| load(),
                    {if r.error.is_some() { t("gif.retry") } else { t("find.more") }}
                }
            } else if visible.is_empty() {
                div { class: "panel-empty",
                    div { class: "panel-empty-icon",
                        Svg { icon, size: 26 }
                    }
                    h3 { {t(empty)} }
                    p { {t(hint)} }
                }
            }
        }
    }
}

#[component]
fn Categories(api_key: AppKey, onpick: EventHandler<String>) -> Element {
    let data = use_resource(move || {
        let key = api_key.clone();
        async move { klipy::categories(&key).await }
    });
    let value = data.read();
    match value.as_ref() {
        Some(Ok(categories)) => rsx! {
            div { class: "gif-categories",
                for category in categories {
                    {
                        let query = category.query.clone();
                        rsx! {
                            button { class: "button ghost", onclick: move |_| onpick.call(query.clone()), "{category.category}" }
                        }
                    }
                }
            }
        },
        Some(Err(e)) => rsx! {p{class:"muted",{e.label()}}},
        None => rsx! {p{{t("common.wait")}}},
    }
}

#[derive(Clone, PartialEq)]
enum Tab {
    Trending,
    Categories,
    Favorites,
    Recent,
    Search(String),
}

#[component]
pub(super) fn GifSearch(channel: ChannelId) -> Element {
    let state = use_context::<AppState>();
    let mut query = use_signal(String::new);
    let mut tab = use_signal(|| Tab::Trending);
    let mut generation = use_signal(|| 0u64);
    let configured = use_resource(move || {
        let session = state.session.peek().clone();
        async move { AppKey::configured(&session?).await }
    });
    let loaded = configured.read();
    let api_key = loaded.as_ref().and_then(Clone::clone);
    let mut select = move |new_tab: Tab| {
        tab.set(new_tab);
        generation += 1;
    };
    let mut submit = move || {
        let q = query.read().trim().chars().take(100).collect::<String>();
        if configured.peek().as_ref().is_some_and(Option::is_some) {
            select(if q.is_empty() { Tab::Trending } else { Tab::Search(q) });
        } else if configured.peek().is_some() {
            files::open_link(&klipy::explore(&q));
        }
    };
    let current = tab.read().clone();
    let browser = loaded.is_some() && api_key.is_none();
    let mut setup = use_signal(|| false);
    let search_label = if browser { t("gif.browser") } else { t("gif.search") };
    rsx! {
        div { class: "picker-search",
            Svg { icon: Icon::Search, size: 16 }
            input {
                autofocus: "true",
                aria_label: t("gif.placeholder"),
                placeholder: t("gif.placeholder"),
                value: "{query}",
                maxlength: "100",
                oninput: move |e| query.set(e.value()),
                onkeydown: move |e| {
                    if e.key() == Key::Enter {
                        e.prevent_default();
                        submit()
                    }
                },
            }
            button { class: "text-action", onclick: move |_| submit(),
                {search_label}
                if browser {
                    Svg { icon: Icon::External, size: 14 }
                }
            }
        }
        if let Some(key) = api_key {
            div { class: "gif-tabs",
                for (destination, label, icon) in [
                    (Tab::Trending, "gif.trends", None),
                    (Tab::Categories, "gif.categories", None),
                    (Tab::Favorites, "gif.favorites", Some(Icon::Star)),
                    (Tab::Recent, "gif.recent", Some(Icon::Clock)),
                ]
                {
                    button {
                        class: if current == destination { "small-tab selected" } else { "small-tab" },
                        aria_pressed: current == destination,
                        onclick: move |_| {
                            query.set(String::new());
                            select(destination.clone())
                        },
                        if let Some(icon) = icon {
                            Svg { icon, size: 15 }
                        }
                        {t(label)}
                    }
                }
            }
            if current == Tab::Categories {
                Categories {
                    api_key: key,
                    onpick: move |q: String| {
                        query.set(q.clone());
                        select(Tab::Search(q))
                    },
                }
            } else {
                for revision in [generation()] {
                    Grid {
                        key: "{revision}",
                        api_key: key.clone(),
                        tab: current.clone(),
                        channel,
                    }
                }
            }
        } else if browser {
            div { class: "gif-offline",
                div { class: "panel-empty",
                    div { class: "panel-title",
                        Svg { icon: Icon::Image, size: 20 }
                        h3 { {t("gif.browser_title")} }
                    }
                    if !setup() {
                        p { {t("gif.no_key")} }
                    }
                    button {
                        class: "text-action",
                        aria_expanded: setup(),
                        onclick: move |_| setup.toggle(),
                        {t("gif.setup_button")}
                        Svg {
                            icon: if setup() { Icon::ChevronDown } else { Icon::ChevronRight },
                            size: 14,
                        }
                    }
                    if setup() {
                        div { class: "gif-setup",
                            span { {t("gif.server_key")} }
                            span { class: "mono", "SIVRYN_KLIPY_APP_KEY" }
                            span { {t("gif.local_key")} }
                            span { class: "mono", "%LOCALAPPDATA%\\Sivryn\\klipy.key" }
                        }
                    }
                }
                for (label, list) in [
                    ("gif.favorites", state.gif_library.read().favorites.clone()),
                    ("gif.recent", state.gif_library.read().recent.clone()),
                ]
                {
                    if !list.is_empty() {
                        h3 { {t(label)} }
                        for slug in list {
                            div { class: "gif-offline-link",
                                button {
                                    class: "button ghost",
                                    onclick: {
                                        let value = slug.clone();
                                        move |_| choose(state, channel, &value)
                                    },
                                    {klipy::base_slug(&slug).replace('-', " ")}
                                }
                                Favorite { slug: slug.clone() }
                            }
                        }
                    }
                }
            }
        } else {
            div { class: "panel-empty",
                div { class: "spinner" }
            }
        }
        div { class: "gif-footer",
            span { class: "gif-credit", "Powered by KLIPY" }
            span {
                class: "gif-disclosure",
                "data-tooltip": t(if browser { "gif.privacy_browser" } else { "gif.privacy" }),
                {t("gif.privacy_short")}
                Svg { icon: Icon::Info, size: 14 }
            }
        }
    }
}
