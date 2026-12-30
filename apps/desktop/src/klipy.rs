//! KLIPY's client API. Only the canonical GIF page link travels in MLS.
//! No URLs from chat are fetched, and no media is written to the file cache.
use crate::{files, i18n, session::Session};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use std::{sync::OnceLock, time::Duration};

pub const PAGE: usize = 12;
const LINK: &str = "https://klipy.com/gifs/";

fn identifier(value: &str) -> bool {
    (1..=240).contains(&value.len()) && value.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

// Search appends a per-query token after "--". The items endpoint accepts
// the full slug but returns the bare one. Compare locally only, keeping
// the original slug for links and requests and every CDN URL intact.
fn base_slug(slug: &str) -> &str {
    match slug.rsplit_once("--") {
        Some((base, token))
            if !base.is_empty() && !token.is_empty() && token.bytes().all(|b| b.is_ascii_alphanumeric()) =>
        {
            base
        }
        _ => slug,
    }
}

pub fn link(slug: &str) -> String {
    format!("{LINK}{slug}")
}

pub fn shared(text: &str) -> Option<&str> {
    if !text.contains(LINK) {
        return None;
    }
    crate::markdown::outside_code(text).into_iter().flat_map(crate::preview::segments).find_map(|part| {
        let crate::preview::Segment::Link(url) = part else { return None };
        url.strip_prefix(LINK).filter(|s| identifier(s))
    })
}

// Exclude KLIPY from the automatic link-preview uploader, including CDN links.
pub fn is_provider(url: &str) -> bool {
    Url::parse(url).ok().is_some_and(|u| {
        u.host_str().is_some_and(|h| {
            let host = h.trim_end_matches('.');
            host == "klipy.com" || host.ends_with(".klipy.com")
        })
    })
}

pub fn explore(term: &str) -> String {
    let mut url = Url::parse("https://klipy.com/explore/").unwrap();
    let slug = term.split_whitespace().collect::<Vec<_>>().join("-");
    url.path_segments_mut().unwrap().pop_if_empty().push(if slug.is_empty() { "trending" } else { &slug });
    url.into()
}

/// Kept per account in the sealed store. A slug is sufficient to resolve
/// a fresh rendition or to learn that the item has been withdrawn.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Library {
    pub favorites: Vec<String>,
    pub recent: Vec<String>,
}
impl Library {
    pub fn is_favorite(&self, slug: &str) -> bool {
        self.favorites.iter().any(|v| base_slug(v) == base_slug(slug))
    }
    pub fn toggle(&mut self, slug: &str) {
        if self.is_favorite(slug) {
            self.favorites.retain(|v| base_slug(v) != base_slug(slug));
        } else if identifier(slug) {
            self.favorites.insert(0, slug.into());
        }
    }
    pub fn sent(&mut self, slug: &str) {
        if !identifier(slug) {
            return;
        }
        self.recent.retain(|v| base_slug(v) != base_slug(slug));
        self.recent.insert(0, slug.into());
        self.recent.truncate(48);
    }
}

#[derive(Clone, PartialEq)]
pub struct Key(String);
impl Key {
    fn parse(value: &str) -> Option<Self> {
        let key = value.trim();
        identifier(key).then(|| Self(key.into()))
    }

    pub async fn local() -> Option<Self> {
        if let Some(key) = std::env::var("SIVRYN_KLIPY_APP_KEY").ok().and_then(|k| Self::parse(&k)) {
            return Some(key);
        }
        let path = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Sivryn/klipy.key");
        if tokio::fs::metadata(&path).await.ok()?.len() > 512 {
            return None;
        }
        Self::parse(&tokio::fs::read_to_string(path).await.ok()?)
    }

    pub async fn configured(session: &Session) -> Option<Self> {
        #[cfg(test)]
        if TEST_HTTP.try_with(|_| ()).is_ok() {
            return Self::parse("fixture");
        }
        if let Some(key) = Self::local().await {
            return Some(key);
        }
        let value = tokio::time::timeout(Duration::from_secs(5), session.api.klipy_app_key()).await.ok()?.ok()??;
        Self::parse(&value)
    }

    fn url(&self, endpoint: &str) -> Url {
        Url::parse(&format!("https://api.klipy.com/api/v1/{}/gifs/{endpoint}", self.0)).unwrap()
    }
}

fn locale() -> &'static str {
    match i18n::current() {
        i18n::Lang::En => "en_US",
        i18n::Lang::De => "de_DE",
    }
}

#[derive(Deserialize)]
struct Envelope<T> {
    result: bool,
    data: T,
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct Hit {
    pub slug: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    file: std::collections::HashMap<String, Rendition>,
}
#[derive(Clone, PartialEq, Deserialize)]
struct Rendition {
    gif: Option<Asset>,
}
#[derive(Clone, PartialEq, Deserialize)]
struct Asset {
    url: String,
}

impl Hit {
    pub fn usable(&self) -> bool {
        identifier(&self.slug)
    }
    pub fn url(&self, small: bool) -> Option<&str> {
        let order = if small { ["xs", "sm", "md", "hd"] } else { ["md", "sm", "hd", "xs"] };
        order.into_iter().find_map(|size| Some(self.file.get(size)?.gif.as_ref()?.url.as_str()))
    }
}

#[derive(Clone, PartialEq, Deserialize)]
pub struct Category {
    pub category: String,
    pub query: String,
}
#[derive(Deserialize)]
struct Categories {
    categories: Vec<Category>,
}

#[derive(Clone, Default, Deserialize)]
pub struct Page {
    pub data: Vec<Hit>,
    #[serde(default)]
    pub has_next: bool,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Error {
    Network,
    Key,
    Rate,
    Media,
}
impl Error {
    pub fn label(self) -> &'static str {
        i18n::t(match self {
            Self::Network => "gif.error",
            Self::Key => "gif.key_error",
            Self::Rate => "gif.rate",
            Self::Media => "gif.invalid",
        })
    }
}

async fn get(url: Url, cap: usize) -> Result<Vec<u8>, Error> {
    #[cfg(test)]
    if let Ok(bytes) = TEST_HTTP.try_with(|requests| {
        requests.borrow_mut().push(url.clone());
        example(&url)
    }) {
        return Ok(bytes);
    }
    static CLIENT: OnceLock<Option<Client>> = OnceLock::new();
    let client = CLIENT
        .get_or_init(|| {
            Client::builder()
                .user_agent("Sivryn (+https://github.com/RTBGG/Sivryn)")
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(12))
                .build()
                .ok()
        })
        .as_ref()
        .ok_or(Error::Network)?;
    // reqwest errors may contain the key and query. Do not log or propagate them.
    let mut res = client.get(url).send().await.map_err(|_| Error::Network)?;
    match res.status().as_u16() {
        200 => {}
        401 | 403 => return Err(Error::Key),
        429 => return Err(Error::Rate),
        _ => return Err(Error::Network),
    }
    if res.content_length().is_some_and(|s| s > cap as u64) {
        return Err(Error::Media);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| Error::Network)? {
        if chunk.len() > cap - bytes.len() {
            return Err(Error::Media);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    let reply: Envelope<T> = serde_json::from_slice(bytes).map_err(|_| Error::Network)?;
    reply.result.then_some(reply.data).ok_or(Error::Network)
}

pub async fn categories(key: &Key) -> Result<Vec<Category>, Error> {
    let mut url = key.url("categories");
    url.query_pairs_mut().append_pair("locale", locale());
    Ok(parse::<Categories>(&get(url, 1024 * 1024).await?)?.categories)
}

#[derive(Clone, PartialEq)]
pub enum Feed {
    Trending,
    Search(String),
    Saved(Vec<String>),
}
impl Feed {
    fn url(&self, key: &Key, page: usize) -> Option<Url> {
        if let Self::Saved(ids) = self {
            let start = page.checked_sub(1)?.checked_mul(PAGE)?;
            let chunk = ids.get(start..ids.len().min(start.saturating_add(PAGE)))?;
            if chunk.is_empty() || !chunk.iter().all(|s| identifier(s)) {
                return None;
            }
            let mut url = key.url("items");
            url.query_pairs_mut().append_pair("slugs", &chunk.join(","));
            return Some(url);
        }
        let mut url = key.url(if matches!(self, Self::Trending) { "trending" } else { "search" });
        url.query_pairs_mut()
            .append_pair("locale", locale())
            .append_pair("page", &page.to_string())
            .append_pair("per_page", &PAGE.to_string())
            .append_pair("format_filter", "gif");
        if let Self::Search(q) = self {
            url.query_pairs_mut().append_pair("q", q);
        }
        Some(url)
    }
    fn ordered(&self, mut result: Page, page: usize) -> Page {
        if let Self::Saved(ids) = self {
            let mut hits = std::mem::take(&mut result.data);
            for id in ids.iter().skip((page - 1) * PAGE).take(PAGE) {
                let index = hits
                    .iter()
                    .position(|h| h.slug == *id)
                    .or_else(|| hits.iter().position(|h| h.slug == base_slug(id)));
                if let Some(i) = index {
                    let mut hit = hits.swap_remove(i);
                    hit.slug.clone_from(id);
                    result.data.push(hit);
                }
            }
            result.has_next = page * PAGE < ids.len();
        }
        result
    }
    pub async fn fetch(&self, key: &Key, page: usize) -> Result<Page, Error> {
        let Some(url) = self.url(key, page) else { return Ok(Page::default()) };
        let result = parse(&get(url, 4 * 1024 * 1024).await?)?;
        Ok(self.ordered(result, page))
    }
}

fn media_url(value: &str) -> Result<Url, Error> {
    let url = Url::parse(value).map_err(|_| Error::Media)?;
    if url.scheme() != "https"
        || !matches!(url.host_str(), Some("static.klipy.com" | "static1.klipy.com" | "static2.klipy.com"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return Err(Error::Media);
    }
    Ok(url)
}

pub async fn animation(url: &str, small: bool) -> Result<files::Decoded, Error> {
    // Bound network and decoder work even during fast scrolling. Move the
    // permit into the blocking job so cancellation cannot bypass the limit.
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);
    let url = media_url(url)?;
    let permit = SLOTS.acquire().await.map_err(|_| Error::Media)?;
    let data = get(url, if small { 3 * 1024 * 1024 } else { 10 * 1024 * 1024 }).await?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let (width, height, limit) = if small { (142, 100, 4_000_000) } else { (400, 300, 16_000_000) };
        files::check_gif(&data, 240, limit).map_err(|_| Error::Media)?;
        files::decode(&data, width, height).map_err(|_| Error::Media)
    })
    .await
    .map_err(|_| Error::Media)?
}

#[cfg(test)]
tokio::task_local! {
    pub static TEST_HTTP: std::cell::RefCell<Vec<Url>>;
}

#[cfg(test)]
fn example(url: &Url) -> Vec<u8> {
    use serde_json::json;
    if url.host_str() == Some("static.klipy.com") {
        let mut data = Vec::new();
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut data);
        for color in [0, 220] {
            encoder.encode(&[color, 0, 0, 255], 1, 1, image::ExtendedColorType::Rgba8).unwrap();
        }
        drop(encoder);
        return data;
    }
    assert_eq!(url.host_str(), Some("api.klipy.com"));
    let query = url.query_pairs().collect::<std::collections::HashMap<_, _>>();
    let data = if url.path().ends_with("/categories") {
        json!({"locale":"en_US","categories":[{"category":"Good morning","query":"good morning"}]})
    } else {
        let page = query.get("page").map(|v| v.parse::<usize>().unwrap()).unwrap_or(1);
        let ids = if let Some(slugs) = query.get("slugs") {
            slugs.split(',').rev().map(|s| s.strip_suffix("--abc123XYZ").unwrap_or(s).to_owned()).collect::<Vec<_>>()
        } else {
            (0..PAGE)
                .map(|i| match (page - 1) * PAGE + i {
                    0 => "wave-0--abc123XYZ".to_owned(),
                    n => format!("wave-{n}"),
                })
                .collect()
        };
        let hits = ids
            .iter()
            .map(|id| {
                json!({"slug":id,"title":"Waving","file":{
                    "xs":{"gif":{"url":format!("https://static.klipy.com/{id}.gif?size=xs")}},
                    "md":{"gif":{"url":format!("https://static.klipy.com/{id}.gif?size=md")}}
                }})
            })
            .collect::<Vec<_>>();
        json!({"data":hits,"current_page":page,"has_next":page<2})
    };
    serde_json::to_vec(&json!({"result":true,"data":data})).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encrypted_link_is_plain_text_and_never_automatically_unfurled() {
        let body = "hello\nhttps://klipy.com/gifs/good-morning-gm-139";
        assert_eq!(shared(body), Some("good-morning-gm-139"));
        assert_eq!(crate::preview::first_link(body), None);
        assert!(shared("`https://klipy.com/gifs/test`").is_none());
        for url in [
            "https://klipy.com/gifs/../test",
            "https://klipy.com/gifs/t?q=abc",
            "https://klipy.com/gifs/x%2Fy",
            "https://klipy.com.example.org/gifs/test",
            "http://klipy.com/gifs/test",
        ] {
            assert!(shared(url).is_none(), "{url}");
        }
        assert_eq!(
            crate::preview::first_link("https://static1.klipy.com/a.gif https://example.com"),
            Some("https://example.com")
        );
        assert_eq!(explore("good morning"), "https://klipy.com/explore/good-morning");
    }
    #[test]
    fn media_is_strictly_scoped_and_delivery_parameters_are_preserved() {
        for value in [
            "https://static.klipy.com.attacker.test/x.gif",
            "https://static.klipy.com@other.org/x",
            "https://static3.klipy.com/x",
            "https://static.klipy.com:1234/x",
            "http://static.klipy.com/x",
            "file:///tmp/x",
        ] {
            assert!(media_url(value).is_err());
        }
        let url = "https://static2.klipy.com/ii/a/file.gif?x=%2F&tag=2";
        assert_eq!(media_url(url).unwrap().as_str(), url);
        for invalid in [" ", "../x", "wrong?key=1", "a/b", "a#b"] {
            assert!(Key::parse(invalid).is_none());
        }
        assert!(parse::<Page>(br#"{"result":false,"data":{"data":[]}}"#).is_err());
    }
    #[test]
    fn saved_items_match_bare_slugs_without_guessing_by_prefix_or_position() {
        let saved = Feed::Saved(vec!["wave-1--abc123XYZ".into(), "wave-2--abc123XYZ".into(), "wave-3".into()]);
        let response =
            serde_json::from_str::<Page>(r#"{"data":[{"slug":"wave-3"},{"slug":"wave-10"},{"slug":"wave-2"}]}"#)
                .unwrap();
        let ordered = saved.ordered(response, 1);
        assert_eq!(ordered.data.iter().map(|h| h.slug.as_str()).collect::<Vec<_>>(), ["wave-2--abc123XYZ", "wave-3"]);
    }

    #[test]
    fn query_tokens_do_not_duplicate_favorites_or_recent_gifs() {
        let mut library = Library::default();
        library.toggle("wave-1--abc123XYZ");
        assert!(library.is_favorite("wave-1"));
        assert!(!library.is_favorite("wave-10"));
        library.toggle("wave-1--another42");
        assert!(library.favorites.is_empty());
        library.sent("wave-1--abc123XYZ");
        library.sent("wave-1--another42");
        assert_eq!(library.recent, ["wave-1--another42"]);
    }

    #[test]
    fn private_lists_are_bounded_and_deduplicated() {
        let mut lib = Library::default();
        for n in 0..55 {
            lib.sent(&format!("one-{n}"))
        }
        lib.sent("one-50");
        assert_eq!(lib.recent.len(), 48);
        assert_eq!(lib.recent[0], "one-50");
        lib.toggle("one-50");
        lib.toggle("other");
        lib.toggle("other");
        assert_eq!(lib.favorites, ["one-50"]);
    }
    #[tokio::test]
    async fn klipy_search_categories_pagination_and_animation() {
        TEST_HTTP
            .scope(Default::default(), async {
                let key = Key::parse("client-key").unwrap();
                let cat = categories(&key).await.unwrap();
                assert_eq!(cat[0].query, "good morning");
                for q in ["funny", "good morning", "Müde & happy?"] {
                    let feed = Feed::Search(q.into());
                    let url = feed.url(&key, 2).unwrap();
                    assert!(url.query_pairs().any(|(k, v)| k == "q" && v == q));
                    assert!(url.query_pairs().all(|(k, _)| k != "customer_id"));
                    let first = feed.fetch(&key, 1).await.unwrap();
                    assert!(first.has_next);
                    assert_eq!(first.data.len(), PAGE);
                    let next = feed.fetch(&key, 2).await.unwrap();
                    assert!(!next.has_next);
                    assert_eq!(next.data[0].slug, "wave-12");
                }
                let saved = Feed::Saved(vec!["wave-8".into(), "wave-4".into()]).fetch(&key, 1).await.unwrap();
                assert_eq!(saved.data[0].slug, "wave-8");
                let url = saved.data[0].url(true).unwrap();
                assert!(url.ends_with("?size=xs"));
                assert_eq!(animation(url, true).await.unwrap().frames.len(), 2);
            })
            .await;
    }
    /// Optional real CDN smoke test. Supply a current sample URL from the API docs.
    #[tokio::test]
    async fn klipy_documented_rendition() {
        let Ok(url) = std::env::var("SIVRYN_TEST_KLIPY_SAMPLE") else { return };
        sivryn_client_core::install_crypto_provider();
        let d = animation(&url, true).await.unwrap();
        assert!(d.frames.len() > 1);
        assert!(d.frames[0].0.width <= 142 && d.frames[0].0.height <= 100);
    }

    #[tokio::test]
    async fn klipy_live_smoke_when_configured() {
        if std::env::var("SIVRYN_TEST_KLIPY").as_deref() != Ok("1") {
            return;
        }
        sivryn_client_core::install_crypto_provider();
        let key = Key::local().await.expect("KLIPY client key");
        assert!(!categories(&key).await.unwrap().is_empty());
        for feed in [Feed::Trending, Feed::Search("funny".into()), Feed::Search("good morning".into())] {
            let page = feed.fetch(&key, 1).await.unwrap();
            let hit = page.data.first().expect("GIF result");
            let saved = Feed::Saved(vec![hit.slug.clone()]).fetch(&key, 1).await.unwrap();
            assert_eq!(saved.data.first().unwrap().slug, hit.slug);
            animation(hit.url(true).unwrap(), true).await.unwrap();
        }
    }
}
