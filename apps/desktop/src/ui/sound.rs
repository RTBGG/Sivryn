use super::{
    AppState, Services,
    icons::{Icon, Svg},
    settings_view::ToggleRow,
    widgets::{IconButton, Slider},
};
use crate::i18n::t;
use dioxus_native::prelude::*;
use sivryn_client_core::protocol::{ChannelId, model::Attachment};
use sivryn_media::audio::notes;
use std::{sync::Arc, time::Duration};

#[component]
pub(super) fn Mixer() -> Element {
    let mut state = use_context::<AppState>();
    let engine = use_context::<Services>().engine;
    let mut levels = use_signal(|| engine.meters());
    use_future(move || {
        let e = engine.clone();
        async move {
            loop {
                tokio::time::sleep(Duration::from_millis(90)).await;
                levels.set(e.meters());
            }
        }
    });
    let config = state.settings.read().audio.clone();
    let groups = [
        ("mix.voice", config.voice_gain, Icon::Users),
        ("mix.stream", config.stream_gain, Icon::Monitor),
        ("mix.sounds", config.effects_gain, Icon::Bell),
        ("mix.media", config.media_gain, Icon::Play),
    ];
    let users = state
        .call
        .read()
        .as_ref()
        .map(|c| c.participants.iter().filter(|p| p.identity != c.identity).cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    rsx! {
        div { class: "overlay", onclick: move |_| state.modal.set(None),
            div {
                class: "dialog mixer-dialog",
                onclick: move |e| e.stop_propagation(),
                div { class: "dialog-header",
                    div { class: "panel-title",
                        Svg { icon: Icon::Sliders, size: 21 }
                        h2 { {t("mix.title")} }
                    }
                    IconButton {
                        icon: Icon::X,
                        size: 18,
                        title: t("common.close"),
                        onclick: move |_| state.modal.set(None),
                    }
                }
                div { class: "mix-channels",
                    for (i, (label, gain, icon)) in groups.into_iter().enumerate() {
                        MixChannel {
                            label: t(label).to_owned(),
                            icon,
                            gain,
                            peak: levels.read().0[i],
                            onchange: move |v: f32| {
                                state
                                    .update_settings(|s| match i {
                                        0 => s.audio.voice_gain = v,
                                        1 => s.audio.stream_gain = v,
                                        2 => s.audio.effects_gain = v,
                                        _ => s.audio.media_gain = v,
                                    })
                            },
                        }
                    }
                }
                ToggleRow {
                    label: t("mix.duck").to_owned(),
                    on: config.duck,
                    onchange: move |v| state.update_settings(|s| s.audio.duck = v),
                }
                ToggleRow {
                    label: t("mix.balance").to_owned(),
                    on: config.balance,
                    onchange: move |v| state.update_settings(|s| s.audio.balance = v),
                }
                if !users.is_empty() {
                    h3 { class: "subsection", {t("mix.participants")} }
                    div { class: "mix-channels",
                        for user in users {
                            {
                                let key = user.identity;
                                let gain = state.settings.read().volumes.get(&key).copied().unwrap_or(1.);
                                let level = levels.read().1.get(&key).copied().unwrap_or_default();
                                rsx! {
                                    MixChannel {
                                        label: user.name,
                                        icon: Icon::User,
                                        gain,
                                        peak: level * 4.,
                                        onchange: move |v: f32| {
                                            state
                                                .update_settings(|s| {
                                                    s.muted_users.remove(&key);
                                                    s.volumes.insert(key.clone(), v);
                                                })
                                        },
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn MixChannel(label: String, icon: Icon, gain: f32, peak: f32, onchange: EventHandler<f32>) -> Element {
    let width = 100. * peak.clamp(0., 1.);
    rsx! {
        div{class:"mix-channel",
            div{class:"mix-caption",
                Svg{icon,size:16}
                span{class:"mix-label","{label}"}
                div{class:"meter","data-tooltip":t("mix.level"),div{class:"meter-fill live",style:"width:{width}%;" }}
                button{class:"mix-gain","data-tooltip":t("mix.reset"),onclick:move |_|onchange.call(1.),{format!("{:.0} %",gain*100.)}}
            }
            Slider{value:gain,min:0.,max:2.,steps:40,onchange}
        }
    }
}

fn wave(levels: &[f32], progress: f32) -> Element {
    rsx! {div{class:"note-wave",
        for (i,peak) in levels.iter().enumerate(){
            {let h=3.+peak.clamp(0.,1.)*33.;
            rsx!{div{class:if (i as f32)<progress*levels.len() as f32{"played"}else{""},style:"height:{h}px;"}}}
        }
    }}
}

#[component]
pub(super) fn Recorder(channel: ChannelId) -> Element {
    let mut state = use_context::<AppState>();
    let engine = use_context::<Services>().engine;
    let mut recording = use_signal(|| false);
    let mut samples = use_signal(|| None::<Arc<[f32]>>);
    let mut bars = use_signal(Vec::<f32>::new);
    let mut seconds = use_signal(|| 0usize);
    let mut busy = use_signal(|| false);
    let cleanup = engine.clone();
    use_drop(move || {
        cleanup.finish_note();
        cleanup.cancel_comparison();
    });
    let poll = engine.clone();
    use_future(move || {
        let e = poll.clone();
        async move {
            loop {
                tokio::time::sleep(Duration::from_millis(75)).await;
                if !*recording.peek() {
                    continue;
                }
                if e.input_missing() || e.note_progress().is_none() {
                    e.finish_note();
                    recording.set(false);
                    state.toast(t("mix.missing"), true);
                    continue;
                }
                if let Some((n, peak)) = e.note_progress() {
                    seconds.set(n / 48000);
                    let mut b = bars.write();
                    b.push(peak * 2.);
                    if b.len() > 56 {
                        b.remove(0);
                    }
                    if n >= notes::MAX {
                        samples.set(e.finish_note().map(Into::into));
                        recording.set(false);
                    }
                }
            }
        }
    });
    let rec = engine.clone();
    let preview = engine.clone();
    let ready = samples.read().as_ref().is_some_and(|s| s.len() >= 960);
    let in_call = state.call.read().is_some();
    let running = *recording.read();
    let elapsed = samples.read().as_ref().map_or_else(|| *seconds.read(), |clip| clip.len() / 48000);
    let status = if running {
        t("note.recording")
    } else if ready {
        t("note.ready")
    } else {
        t("note.idle")
    };
    rsx! {
        div { class: "overlay",
            div { class: "dialog recorder-dialog",
                div { class: "dialog-header",
                    div { class: "panel-title",
                        Svg { icon: Icon::Mic, size: 20 }
                        h2 { {t("note.title")} }
                    }
                    IconButton {
                        icon: Icon::X,
                        size: 18,
                        title: t("common.close"),
                        onclick: move |_| state.modal.set(None),
                    }
                }
                div { class: if running { "recorder recording" } else { "recorder" },
                    span { class: "record-status",
                        if running {
                            span { class: "record-light" }
                        }
                        " {status}"
                    }
                    if running || ready {
                        {wave(&bars.read(), 1.)}
                    }
                    span { class: "record-time",
                        {format!("{}:{:02}", elapsed / 60, elapsed % 60)}
                        span { " / 1:30" }
                    }
                }
                if in_call && !running {
                    div { class: "form-note",
                        Svg { icon: Icon::Info, size: 16 }
                        span { {t("note.call")} }
                    }
                }
                div { class: "dialog-actions",
                    if !in_call || running {
                        button {
                            class: if running { "button danger" } else if ready { "button ghost" } else { "button primary" },
                            onclick: move |_| {
                                if *busy.peek() {
                                    return;
                                }
                                if *recording.peek() {
                                    samples.set(rec.finish_note().map(Into::into));
                                    recording.set(false);
                                } else if rec.record_note() {
                                    rec.cancel_comparison();
                                    bars.clear();
                                    samples.set(None);
                                    seconds.set(0);
                                    recording.set(true);
                                } else {
                                    state.toast(t("mix.missing"), true)
                                }
                            },
                            Svg {
                                icon: if running { Icon::Stop } else { Icon::Mic },
                                size: 15,
                            }
                            {
                                t(
                                    if running {
                                        "note.stop"
                                    } else if ready {
                                        "note.again"
                                    } else {
                                        "note.start"
                                    },
                                )
                            }
                        }
                    }
                    if ready {
                        button {
                            class: "button",
                            onclick: move |_| {
                                if let Some(s) = samples.peek().clone() {
                                    preview.play_sample(s)
                                }
                            },
                            Svg { icon: Icon::Play, size: 15 }
                            {t("note.preview")}
                        }
                        button {
                            class: if *busy.read() { "button primary busy" } else { "button primary" },
                            onclick: move |_| {
                                if *busy.peek() {
                                    return;
                                }
                                let Some(clip) = samples.peek().clone() else { return };
                                busy.set(true);
                                spawn(async move {
                                    let ms = clip.len() as u64 / 48;
                                    if let Ok(Some(bytes)) = tokio::task::spawn_blocking(move || notes::encode(
                                            &clip,
                                        ))
                                        .await
                                    {
                                        let mut file = crate::files::prepare("Sivryn.opus".into(), bytes);
                                        file.duration_ms = Some(ms);
                                        super::chat_view::add_files(state, channel, vec![file]);
                                        state.modal.set(None);
                                    } else {
                                        busy.set(false);
                                        state.toast(t("media.unavailable"), true)
                                    }
                                });
                            },
                            Svg { icon: Icon::Plus, size: 15 }
                            {t("note.attach")}
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn VoiceNote(attachment: Attachment) -> Element {
    let state = use_context::<AppState>();
    let mut pcm = use_signal(|| None::<Arc<[f32]>>);
    let mut bars = use_signal(Vec::<f32>::new);
    let mut loading = use_signal(|| false);
    let mut playing = use_signal(|| false);
    let position = use_signal(|| 0usize);
    let mut speed = use_signal(|| 1f32);
    let clip = attachment.clone();
    let toggle = move |_: MouseEvent| {
        if *loading.peek() {
            return;
        }
        if pcm.peek().is_some() {
            playing.toggle();
            return;
        }
        let Some(s) = state.session.peek().clone() else { return };
        loading.set(true);
        let clip = clip.clone();
        spawn(async move {
            let decoded = async {
                if clip.size > 4 * 1024 * 1024 {
                    return None;
                }
                let bytes = crate::files::fetch(&s, &clip).await.ok()?;
                tokio::task::spawn_blocking(move || notes::decode(&bytes)).await.ok()?
            }
            .await;
            loading.set(false);
            if let Some(data) = decoded {
                bars.set(
                    data.chunks(data.len().div_ceil(48))
                        .map(|chunk| chunk.iter().fold(0f32, |a, s| a.max(s.abs())) * 2.)
                        .collect(),
                );
                pcm.set(Some(data.into()));
                playing.set(true);
            } else {
                state.toast(t("media.unavailable"), true)
            }
        });
    };
    let total =
        pcm.read().as_ref().map(|v| v.len()).unwrap_or(attachment.duration_ms.unwrap_or_default() as usize * 48);
    let progress = *position.read() as f32 / total.max(1) as f32;
    rsx! {div{class:"chat-file",
        IconButton{icon:if *playing.read(){Icon::Pause}else{Icon::Play},onclick:toggle}
        if *loading.read(){span{"…"}}
        if bars.read().is_empty(){span{{t("note.title")}}}else{{wave(&bars.read(),progress)}}
        span{{format!("{:.1} / {:.1} s",*position.read()as f32/48000.,total as f32/48000.)}}
        button{class:"button ghost",onclick:move |_|{let v=*speed.peek();speed.set(if v>=2.{0.5}else{v+0.25});},"{speed}×"}
        super::media::DownloadButton{attachment}
        if *playing.read(){NoteAudio{pcm,position,speed,playing}}
    }}
}

#[component]
fn NoteAudio(
    pcm: Signal<Option<Arc<[f32]>>>,
    mut position: Signal<usize>,
    speed: Signal<f32>,
    mut playing: Signal<bool>,
) -> Element {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let engine = use_context::<Services>().engine;
    let buffer = use_hook(move || {
        let key = format!("player:note:{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let queue = engine.add_local_stream(&key);
        (queue, engine, key)
    });
    let (queue, engine, key) = buffer;
    use_drop(move || engine.remove_local_stream(&key));
    use_future(move || {
        let queue = queue.clone();
        async move {
            let Some(data) = pcm.peek().clone() else { return };
            let mut cursor = *position.peek() as f64;
            loop {
                let step = *speed.peek() as f64;
                {
                    let mut buf = queue.lock().unwrap_or_else(|e| e.into_inner());
                    let filling = cursor < data.len() as f64;
                    while buf.len() < 9600 && cursor < data.len() as f64 {
                        let i = cursor as usize;
                        let v = data[i] + (data[(i + 1).min(data.len() - 1)] - data[i]) * cursor.fract() as f32;
                        buf.extend([v, v]);
                        cursor += step;
                    }
                    if filling && cursor >= data.len() as f64 && buf.len() < 1920 {
                        buf.resize(1920, 0.);
                    }
                    if cursor >= data.len() as f64 && buf.is_empty() {
                        position.set(0);
                        playing.set(false);
                        break;
                    }
                    position.set((cursor - step * buf.len() as f64 / 2.).max(0.) as usize);
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        }
    });
    rsx! {}
}
