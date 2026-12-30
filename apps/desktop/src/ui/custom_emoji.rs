//! Shortcodes remain readable by older clients. Images resolve only against
//! the server for this channel, never against arbitrary IDs in message text.
use super::{
    AppState,
    widgets::{RemoteImage, use_hover},
};
use crate::{files, i18n::t};
use dioxus_native::prelude::*;
use sivryn_client_core::protocol::{ChannelId, FileId, GuildId, api::GuildEmoji};

pub(super) fn available(state: AppState, channel: ChannelId) -> Vec<GuildEmoji> {
    let Some(guild) = state.guild_of(channel) else { return vec![] };
    state.guilds.read().iter().find(|g| g.guild.id == guild).map(|g| g.emojis.clone()).unwrap_or_default()
}

pub(super) fn lookup(list: &[GuildEmoji], code: &str) -> Option<FileId> {
    let name = code.strip_prefix(':')?.strip_suffix(':')?;
    list.iter().find(|e| e.name.eq_ignore_ascii_case(name)).map(|e| e.file_id)
}

#[component]
pub(super) fn Glyph(file: FileId, size: u32) -> Element {
    let (hovered, mark) = use_hover();
    rsx! {
        span{class:"guild-glyph",style:"width:{size}px;height:{size}px;",onmousemove:mark,
            RemoteImage{file,size:size*2,animate:hovered}
        }
    }
}

fn split<'a>(list: &[GuildEmoji], text: &'a str) -> Vec<(&'a str, Option<FileId>)> {
    let mut pieces = vec![];
    let mut start = 0;
    let mut last = None;
    if !list.is_empty() {
        for (i, _) in text.match_indices(':') {
            if let Some(prev) = last
                && i - prev <= 33
                && let Some(file) = lookup(list, &text[prev..=i])
            {
                if prev > start {
                    pieces.push((&text[start..prev], None));
                }
                pieces.push((&text[prev..=i], Some(file)));
                start = i + 1;
                last = None;
            } else {
                last = Some(i);
            }
        }
    }
    if start < text.len() {
        pieces.push((&text[start..], None));
    }
    pieces
}

pub(super) fn render(list: &[GuildEmoji], text: &str, class: &str, jumbo: bool) -> Element {
    if list.is_empty() || !text.contains(':') {
        return rsx! {span{class:"{class}","{text}"}};
    }
    rsx! {
        for (part,file) in split(list,text){
            if let Some(file)=file{
                span{class:"guild-inline","data-tooltip":"{part}",Glyph{file,size:if jumbo && part.starts_with(":sticker_"){144}else if jumbo{44}else{22}}}
            }else{span{class:"{class}","{part}"}}
        }
    }
}

pub(super) fn jumbo(list: &[GuildEmoji], body: &str) -> bool {
    let parts = split(list, body);
    parts.len() <= 24
        && parts.iter().any(|(_, f)| f.is_some())
        && parts.iter().all(|(s, f)| s.trim().is_empty() || f.is_some())
}

fn prepare(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let invalid = || t("custom.invalid").to_owned();
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|_| invalid())?
        .into_dimensions()
        .map_err(|_| invalid())?;
    if w == 0 || h == 0 || w > 4096 || h > 4096 {
        return Err(invalid());
    }
    if bytes.starts_with(b"GIF") {
        crate::files::check_gif(&bytes, 120, 16_000_000)?;
    }
    let (_, data) = files::crop_image(&bytes, files::centered_crop(w, h, (1, 1)), (96, 96))?;
    if data.len() > 512 * 1024 {
        return Err(invalid());
    }
    Ok(data)
}

#[component]
pub(super) fn Manage(guild: GuildId) -> Element {
    let state = use_context::<AppState>();
    let mut name = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut removing = use_signal(|| None::<FileId>);
    let emojis = state.guilds.read().iter().find(|g| g.guild.id == guild).map(|g| g.emojis.clone()).unwrap_or_default();
    let count = emojis.len();
    let upload = move |_| {
        let key = name.read().trim().trim_matches(':').to_ascii_lowercase();
        if !GuildEmoji::valid_name(&key) || crate::emoji::expand(&format!(":{key}:")) != format!(":{key}:") {
            state.toast(t("custom.name_hint"), true);
            return;
        }
        let Some(s) = state.session.peek().clone() else { return };
        if *busy.peek() {
            return;
        }
        busy.set(true);
        spawn(async move {
            let result = async {
                let Some(file) = rfd::AsyncFileDialog::new()
                    .add_filter("Image", &["png", "gif", "jpg", "jpeg", "webp"])
                    .pick_file()
                    .await
                else {
                    return Ok(());
                };
                if tokio::fs::metadata(file.path()).await.map_err(|e| e.to_string())?.len() > 8 * 1024 * 1024 {
                    return Err(t("custom.invalid").into());
                }
                let bytes = file.read().await;
                let image = tokio::task::spawn_blocking(move || prepare(bytes)).await.map_err(|e| e.to_string())??;
                s.api.add_emoji(guild, &key, image).await.map_err(|e| e.to_string())?;
                name.set(String::new());
                state.refresh().await
            }
            .await;
            busy.set(false);
            state.report(result);
        });
    };
    rsx! {
        h1{class:"section-title","{t(\"custom.title\")} · {count}/100"}
        p{class:"muted",{t("custom.name_hint")}} p{class:"muted",{t("emoji.sticker_hint")}}
        div{class:"row custom-upload",
            input{class:"input",placeholder:":party_cat:",value:"{name}",oninput:move |e|name.set(e.value())}
            button{class:"button primary",disabled:*busy.read(),onclick:upload,{t("custom.upload")}}
        }
        p{class:"muted",{t("custom.hint")}}
        for e in emojis{
            div{key:"{e.file_id}",class:"row custom-item",
                span{"data-tooltip":":{e.name}:",Glyph{file:e.file_id,size:38}}
                span{class:"grow",":{e.name}:"}
                if *removing.read()==Some(e.file_id){
                    button{class:"button ghost",onclick:move |_|removing.set(None),{t("common.cancel")}}
                    button{class:"button danger",onclick:move |_|{
                        let Some(s)=state.session.peek().clone() else{return};
                        spawn(async move{
                            let res=match s.api.delete_emoji(guild,e.file_id).await{
                                Ok(())=>state.refresh().await,
                                Err(e)=>Err(e.to_string()),
                            };
                            removing.set(None);
                            state.report(res);
                        });
                    },{t("menu.delete")}}
                }else{button{class:"button ghost",onclick:move |_|removing.set(Some(e.file_id)),{t("menu.delete")}}}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcodes_stay_in_their_guild() {
        let file = FileId::new();
        let list = [GuildEmoji { name: "cat_wave".into(), file_id: file }];
        let body = "🙂:cat_wave::CAT_WAVE: :unknown:";
        assert_eq!(
            split(&list, body),
            vec![("🙂", None), (":cat_wave:", Some(file)), (":CAT_WAVE:", Some(file)), (" :unknown:", None)]
        );
        assert_eq!(split(&[], body), vec![(body, None)]);
        assert!(jumbo(&list, ":cat_wave: :cat_wave:"));
        assert!(!jumbo(&list, "text :cat_wave:"));
        assert!(prepare(vec![1, 2, 3]).is_err());
    }
}
