//! Explicit Openverse search. Only the search terms leave Sivryn, and
//! selected files use the ordinary encrypted attachment path.
use super::{
    AppState, chat_view,
    icons::Icon,
    media::{FrameCanvas, Frames},
    widgets::IconButton,
};
use crate::{files, i18n::t};
use dioxus_native::prelude::*;
use reqwest::{Client, Url};
use serde::Deserialize;
use sivryn_client_core::protocol::ChannelId;
use std::time::Duration;

#[derive(Clone, PartialEq, Deserialize)]
struct Hit {
    title: String,
    url: String,
    license: String,
    mature: bool,
    filesize: Option<u64>,
}

const MAX: usize = 4 * 1024 * 1024;
impl Hit {
    fn allowed(&self) -> bool {
        !self.mature
            && matches!(self.license.as_str(), "cc0" | "pdm")
            && self.filesize.is_none_or(|s| s <= MAX as u64)
            && self.url.starts_with("https://upload.wikimedia.org/wikipedia/commons/")
            && self.url.to_ascii_lowercase().ends_with(".gif")
    }
}

async fn get(url: Url, limit: usize) -> Option<Vec<u8>> {
    static CLIENT: std::sync::OnceLock<Option<Client>> = std::sync::OnceLock::new();
    let client = CLIENT
        .get_or_init(|| {
            Client::builder()
                .user_agent("Sivryn (+https://github.com/RTBGG/Sivryn)")
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(12))
                .build()
                .ok()
        })
        .as_ref()?;
    let mut res = client.get(url).send().await.ok()?;
    if !res.status().is_success() || res.content_length().is_some_and(|s| s > limit as u64) {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.ok()? {
        if chunk.len() > limit - bytes.len() {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}

async fn search(query: &str) -> Option<Vec<Hit>> {
    #[derive(Deserialize)]
    struct Response {
        results: Vec<Hit>,
    }
    let mut url = Url::parse("https://api.openverse.org/v1/images/").ok()?;
    url.query_pairs_mut()
        .append_pair("q", query)
        .append_pair("extension", "gif")
        .append_pair("license", "cc0,pdm")
        .append_pair("source", "wikimedia")
        .append_pair("page_size", "12");
    let result: Response = serde_json::from_slice(&get(url, 1024 * 1024).await?).ok()?;
    Some(result.results.into_iter().filter(Hit::allowed).take(8).collect())
}

async fn download(url: &str) -> Option<(Frames, Vec<u8>)> {
    let bytes = get(Url::parse(url).ok()?, MAX).await?;
    tokio::task::spawn_blocking(move || {
        files::check_gif(&bytes, 240, 32_000_000).ok()?;
        let img =
            image::load_from_memory_with_format(&bytes, image::ImageFormat::Gif).ok()?.thumbnail(140, 90).to_rgba8();
        let frame = sivryn_media::RgbaFrame { width: img.width(), height: img.height(), data: img.into_raw() };
        let (_, rx) = tokio::sync::watch::channel(Some(std::sync::Arc::new(frame)));
        Some((Frames(rx), bytes))
    })
    .await
    .ok()?
}

#[component]
fn Card(hit: Hit, channel: ChannelId) -> Element {
    let mut state = use_context::<AppState>();
    let mut preview = use_resource(move || {
        let url = hit.url.clone();
        async move { download(&url).await }
    });
    let content = preview.read();
    let Some(Some((frames, _))) = content.as_ref() else {
        let text = if content.is_none() { t("common.wait") } else { t("gif.invalid") };
        return rsx! {div{class:"gif-card muted small","{text}"}};
    };
    rsx! {
        div{class:"gif-card","data-tooltip":"{hit.title}",
            onclick:move |_|{
                let Some(Some((_,bytes)))=preview.write().take() else{return};
                spawn(async move{
                    let prepared=tokio::task::spawn_blocking(move||files::prepare("animation.gif".into(),bytes)).await;
                    if let Ok(file)=prepared{
                        chat_view::add_files(state,channel,vec![file]);
                        state.modal.set(None);
                    }else{state.toast(t("gif.invalid"),true);}
                });
            },
            FrameCanvas{frames:frames.clone()}
        }
    }
}

#[component]
pub(super) fn GifSearch(channel: ChannelId) -> Element {
    let mut state = use_context::<AppState>();
    let mut query = use_signal(String::new);
    let mut submitted = use_signal(String::new);
    let results = use_resource(move || {
        let q = submitted.read().clone();
        async move { if q.is_empty() { Some(Vec::new()) } else { search(&q).await } }
    });
    let mut submit = move || submitted.set(query.read().trim().chars().take(100).collect());
    let list = results.read();
    rsx! {
        div{class:"overlay",onclick:move |_|state.modal.set(None),
            div{class:"dialog wide history-dialog",onclick:move |e|e.stop_propagation(),
                div{class:"dialog-header",
                    h2{{t("gif.title")}}
                    IconButton{icon:Icon::X,size:18,onclick:move |_|state.modal.set(None)}
                }
                p{class:"muted",{t("gif.privacy")}}
                div{class:"row",
                    input{class:"input",autofocus:"true",value:"{query}",maxlength:"100",oninput:move |e|query.set(e.value()),onkeydown:move |e|if e.key()==Key::Enter{submit()} }
                    button{class:"button primary",onclick:move |_|submit(),{t("gif.search")}}
                }
                if !submitted.read().is_empty(){
                    if results.pending()||list.is_none(){p{{t("common.wait")}}}
                    else if let Some(Some(hits))=list.as_ref(){
                        if hits.is_empty(){p{{t("find.none")}}}
                        div{class:"gif-grid",for hit in hits{Card{key:"{hit.url}",hit:hit.clone(),channel}}}
                    }else{p{{t("gif.error")}}}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_preview_sources_and_sizes() {
        let mut hit = Hit {
            title: "test".into(),
            url: "https://upload.wikimedia.org/wikipedia/commons/a/ab/test.gif".into(),
            license: "cc0".into(),
            mature: false,
            filesize: Some(MAX as u64),
        };
        assert!(hit.allowed());
        hit.mature = true;
        assert!(!hit.allowed());
        hit.mature = false;
        hit.filesize = Some(MAX as u64 + 1);
        assert!(!hit.allowed());
        hit.filesize = None;
        hit.license = "by".into();
        assert!(!hit.allowed());
        hit.license = "pdm".into();
        for url in [
            "https://upload.wikimedia.org.example.org/wikipedia/commons/test.gif",
            "http://upload.wikimedia.org/wikipedia/commons/test.gif",
            "https://upload.wikimedia.org/wikipedia/commons/test.svg",
        ] {
            hit.url = url.into();
            assert!(!hit.allowed());
        }
    }

    #[tokio::test]
    async fn openverse_search_and_preview() {
        if std::env::var("SIVRYN_TEST_GIFS").as_deref() != Ok("1") {
            return;
        }
        sivryn_client_core::install_crypto_provider();
        let hits = search("fox dance").await.unwrap();
        for hit in hits {
            if download(&hit.url).await.is_some() {
                return;
            }
        }
        panic!("no usable GIF");
    }
}
