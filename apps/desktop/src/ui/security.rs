use super::AppState;
use crate::i18n::t;
use dioxus_native::prelude::*;

#[component]
pub(super) fn Watch() -> Element {
    let mut state = use_context::<AppState>();
    use_future(move || async move {
        use std::time::Duration;
        if crate::diagnostics::UNCLEAN.load(std::sync::atomic::Ordering::Relaxed) {
            state.toast(t("health.crash"), true);
        }
        let mut warned = false;
        let mut game = String::new();
        let mut last_sent = 0i64;
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            let now = chrono::Utc::now().timestamp();
            if state.activity.peek().values().any(|a| a.expires <= now) {
                state.activity.write().retain(|_, a| a.expires > now);
            }
            let session = state.session.peek().clone();
            if let Some(s) = session {
                let allowed = s
                    .store
                    .get("approved-game")
                    .ok()
                    .flatten()
                    .and_then(|b| String::from_utf8(b).ok())
                    .unwrap_or_default();
                #[cfg(windows)]
                let active = !allowed.is_empty() && sivryn_media::pip::app_name(0).as_deref() == Some(allowed.as_str());
                #[cfg(not(windows))]
                let active = false;
                let next = if active { format!("🎮 {}", allowed.trim_end_matches(".exe")) } else { String::new() };
                let manual = state.activity.peek().get(&s.user.id).is_some_and(|a| a.text != game);
                if !manual
                    && (next != game || (!game.is_empty() && now - last_sent >= 30))
                    && s.api
                        .set_activity(&sivryn_client_core::protocol::api::Activity {
                            text: next.clone(),
                            expires: now + 60,
                        })
                        .await
                        .is_ok()
                {
                    game = next;
                    last_sent = now;
                }
            }
            if let Some(bytes) = super::call_stats::working_set() {
                if bytes > 2048 * 1024 * 1024 && !warned {
                    warned = true;
                    state.toast(t("health.ram"), true);
                }
                if bytes < 1536 * 1024 * 1024 {
                    warned = false
                }
            }
        }
    });
    #[cfg(windows)]
    use_future(move || async move {
        use crate::hotkeys::is_down;
        let mut overlay = sivryn_media::pip::Overlay::default();
        let mut last = None;
        let mut held = false;
        let mut hidden = false;
        let mut auto_paused = None;
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let ap = state.settings.peek().appearance.clone();
            let ctrl = is_down(0x11) && is_down(0x10);
            let f9 = ctrl && is_down(0x78);
            let f10 = ctrl && is_down(0x79);
            if f9 && !held && ap.overlay {
                hidden = !hidden;
            }
            let mut rows = vec![];
            if let Some(c) = state.call.peek().as_ref() {
                if ap.overlay && !hidden {
                    for p in &c.participants {
                        let active = c.speakers.contains(&p.identity);
                        if !active && ap.speaking_only {
                            continue;
                        }
                        let name = p.name.chars().filter(|c| !c.is_control()).take(30).collect::<String>();
                        rows.push(format!(
                            "{}{}{}{}{}",
                            if active { "+" } else { "-" },
                            name,
                            if p.muted { "  MIC ×" } else { "" },
                            if p.deafened { "  ♫ ×" } else { "" },
                            if p.sharing { "  ▣" } else { "" }
                        ));
                        if rows.len() == 12 {
                            break;
                        }
                    }
                }
                if let Some(s) = c.share.borrow().as_ref() {
                    let source = &s.source;
                    if *state.reconnecting.peek() {
                        auto_paused = None;
                    } else if source.kind == sivryn_media::SourceKind::Window {
                        let minimized = sivryn_media::pip::minimized(source.id);
                        if minimized && !s.paused() {
                            super::call::pause(c, true);
                            auto_paused = Some(s.preview.track_sid.clone());
                        }
                        if !minimized && auto_paused.as_ref() == Some(&s.preview.track_sid) {
                            super::call::pause(c, false);
                            auto_paused = None;
                        }
                    }
                    if f10
                        && !held
                        && state.modal.peek().is_none()
                        && let Some(&(id, pid)) = state.recent_shares.peek().iter().find(|(id, _)| *id != source.id)
                        && pid.is_some()
                        && pid == sivryn_media::window_process(id)
                    {
                        state.switch_source.set(Some(id));
                        state.modal.set(Some(super::Modal::PickScreen));
                    }
                }
            } else {
                if !state.recent_shares.peek().is_empty() {
                    state.recent_shares.write().clear();
                }
                auto_paused = None;
            }
            held = f9 || f10;
            let next = (rows.join("\n"), ap.overlay_corner, ap.overlay_scale, ap.overlay_alpha);
            if last.as_ref() != Some(&next) {
                overlay.show(&next.0, next.1, next.2, next.3);
                last = Some(next);
            }
        }
    });
    use_future(move || async move {
        let Some(s) = state.session.peek().clone() else { return };
        if s.api.label_session(s.device_id).await.is_err() {
            return;
        }
        let mut known =
            s.store.get("sessions").ok().flatten().and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok());
        loop {
            if let Ok(rows) = s.api.sessions().await {
                let ids: Vec<_> = rows.iter().map(|r| r.id.to_string()).collect();
                if let Some(old) = &known
                    && rows.iter().any(|r| !r.current && !old.contains(&r.id.to_string()))
                {
                    state.toast(t("security.new"), true);
                }
                if Some(&ids) != known.as_ref() {
                    let _ = s.store.put("sessions", &serde_json::to_vec(&ids).unwrap());
                    known = Some(ids);
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    });
    rsx! {}
}

#[component]
pub(super) fn Devices() -> Element {
    let mut state = use_context::<AppState>();
    let mut sessions = use_resource(move || async move {
        let s = state.session.peek().clone()?;
        s.api.sessions().await.ok()
    });
    let Some(s) = state.session.peek().clone() else { return rsx! {} };
    let own = s.mls.borrow().public_code();
    let mut code = use_signal(String::new);
    let mut show = use_signal(|| false);
    let mut reveal = use_signal(|| false);
    let mut check = use_signal(String::new);
    let mut verified = use_signal(|| false);
    let channel = *state.channel.read();
    let list = channel.map(|ch| s.mls.borrow().member_codes(ch)).unwrap_or_default();
    let checked = check.read().trim().to_lowercase();
    let paired = checked != own && list.iter().any(|(id, key)| id == &s.user.id.to_string() && key == &checked);
    let source = s.clone();
    let recipient = checked.clone();
    let sender = checked.clone();
    let export = move |_| {
        let Some(ch) = channel else { return };
        let Ok((key, bytes)) = source.store.export_chat(ch, [&source.mls.borrow().public_code(), &recipient]) else {
            state.toast(t("transfer.failed"), true);
            return;
        };
        spawn(async move {
            match crate::files::save_as("Sivryn.sivryn", bytes.into()).await {
                Ok(true) => {
                    code.set(key);
                    reveal.set(true);
                }
                Err(e) => state.toast(e, true),
                _ => {}
            }
        });
    };
    let import = move |_| {
        let Some(ch) = channel else { return };
        let s = s.clone();
        let key = code.peek().clone();
        let sender = sender.clone();
        spawn(async move {
            let Some(file) = rfd::AsyncFileDialog::new().add_filter("Sivryn", &["sivryn"]).pick_file().await else {
                return;
            };
            let result = async {
                if tokio::fs::metadata(file.path()).await.ok()?.len() > 32 * 1024 * 1024 + 40 {
                    return None;
                }
                let bytes = tokio::fs::read(file.path()).await.ok()?;
                s.store.import_chat(ch, [&sender, &s.mls.borrow().public_code()], &key, &bytes).ok()
            }
            .await;
            if let Some(n) = result {
                code.set(String::new());
                if *state.channel.peek() == Some(ch) && n > 0 {
                    state.messages.write().insert(ch, crate::messages::fold(&crate::chat::history(&s, ch)));
                }
                state.toast(format!("{} {n}", t("transfer.unlocked")), false);
            } else {
                state.toast(t("transfer.failed"), true);
            }
        });
    };
    let rows = sessions.read();
    rsx! {
        h2{class:"subsection",{t("security.title")}}
        if let Some(Some(rows))=rows.as_ref(){
            for row in rows{
                {let row=row.clone();let name=row.name.clone().unwrap_or_else(||"—".into());
                let os=row.platform.clone().unwrap_or_default();
                let date=chrono::DateTime::from_timestamp_millis(row.last_active).map(|d|d.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M").to_string()).unwrap_or_default();
                rsx!{div{class:"stat-row",
                    span{"{name} · {os} · {date}"}
                    if row.current{span{class:"muted",{t("security.this")}}}
                    else{button{class:"button danger",onclick:move |_|{
                        let row=row.clone();spawn(async move{
                            let Some(s)=state.session.peek().clone() else{return};
                            if let Err(e)=s.api.revoke_session(&row).await{state.toast(e.to_string(),true);}
                            sessions.restart();
                        });
                    },{t("settings.logout")}}}
                }}}
            }
        }else if rows.is_some(){p{class:"hint",{t("security.upgrade")}}}
        button{class:"button ghost",onclick:move |_|show.toggle(),{t("security.verify")}}
        if *show.read(){
            p{class:"hint",{t("security.own")}}
            div{class:"mono","{own}"}
            if let Some(ch)=channel{
                strong{{state.channel_name(ch)}}
                p{class:"hint",{t("security.check")}}
                input{class:"input",value:"{check}",oninput:move |e|{check.set(e.value());verified.set(false);code.set(String::new());reveal.set(false);}}
                if !checked.is_empty(){
                    if let Some((user,_))=list.iter().find(|(_,key)|key==&checked){
                        span{class:"gate-open",{t("security.match")}" "{user.parse().map(|id|state.username(id)).unwrap_or_default()}}
                    }else{span{class:"mic-warning",{t("security.unmatched")}}}
                }
                p{class:"hint",{t("transfer.info")}}
                button{class:"button ghost",disabled:!paired,onclick:move |_|verified.toggle(),if *verified.read(){"✓ "}{t("transfer.confirm")}}
                if paired && *verified.read(){
                    button{class:"button ghost",onclick:export,{t("transfer.export")}}
                    input{class:"input",r#type:if *reveal.read(){"text"}else{"password"},placeholder:t("transfer.code"),value:"{code}",oninput:move|e|code.set(e.value())}
                    button{class:"button ghost",onclick:move |_|reveal.toggle(),{t("transfer.reveal")}}
                    button{class:"button ghost",disabled:code.read().trim().len()!=44,onclick:import,{t("transfer.import")}}
                }
            }
        }
        div{class:"divider"}
    }
}

#[component]
pub(super) fn ActivityEditor() -> Element {
    let state = use_context::<AppState>();
    let mut text = use_signal(String::new);
    let mut game = use_signal(|| {
        state
            .session
            .peek()
            .as_ref()
            .and_then(|s| s.store.get("approved-game").ok().flatten())
            .and_then(|b| String::from_utf8(b).ok())
            .unwrap_or_default()
    });
    rsx! {
        h2{{t("activity.title")}}
        p{class:"muted",{t("activity.info")}}
        input{class:"input",placeholder:"☕",maxlength:"80",value:"{text}",oninput:move|e|text.set(e.value())}
        div{class:"inbox-tabs",for (duration,label) in [(3600,"1 h"),(14400,"4 h"),(86400,"24 h"),(0,"×")]{
            button{class:"button",onclick:move |_|{
                if let Some(s)=state.session.peek().clone(){
                    let value=if duration==0{String::new()}else{crate::emoji::expand(&text.peek())};
                    spawn(async move{
                        let activity=sivryn_client_core::protocol::api::Activity{text:value,expires:chrono::Utc::now().timestamp()+duration};
                        if s.api.set_activity(&activity).await.is_err(){state.toast(t("activity.error"),true);}else{text.set(String::new());}
                    });
                }
            },"{label}"}
        }}
        p{class:"muted",{t("activity.game")}}
        div{class:"row",input{class:"input",placeholder:"game.exe",value:"{game}",oninput:move|e|game.set(e.value())}
            button{class:"button",onclick:move |_|{
                let app=game.peek().trim().to_lowercase();
                if !app.is_empty() && (!app.ends_with(".exe")||app.contains(['/','\\',':'])||app.len()>70){state.toast(t("activity.error"),true);return}
                if let Some(s)=state.session.peek().clone(){
                    let ok=s.store.put("approved-game",app.as_bytes()).is_ok();state.toast(t(if ok{"activity.ok"}else{"activity.error"}),!ok);
                }
            },{t("common.save")}}
        }
    }
}
