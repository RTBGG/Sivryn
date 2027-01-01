use super::AppState;
use crate::i18n::t;
use dioxus_native::prelude::*;
use sivryn_media::{VoiceMode, audio::Comparison};
use std::time::{Duration, Instant};

#[component]
fn Meter(label: String, db: i32, active: bool) -> Element {
    let width = ((db + 80) as f32 * 1.25).clamp(0.0, 100.0);
    let value = if db <= -100 { "—".into() } else { format!("{db} dB") };
    rsx! {
        div { class: "mic-meter",
            span { class: "muted small", "{label}" }
            div { class:"meter", div { class:if active {"meter-fill live"} else {"meter-fill"},style:"width: {width}%;" } }
            span { class:"small", "{value}" }
        }
    }
}

#[component]
pub fn MicTest(mut level: Signal<f32>) -> Element {
    let state = use_context::<AppState>();
    let engine = use_context::<sivryn_media::AudioEngine>();
    let mut live = use_signal(|| false);
    let mut started = use_signal(|| None::<Instant>);
    let mut progress = use_signal(|| 0usize);
    let mut busy = use_signal(|| false);
    let mut failed = use_signal(|| false);
    let mut playing = use_signal(|| None::<usize>);
    let mut result = use_signal(|| None::<Comparison>);
    let mut meters = use_signal(|| (-100, -100, false, false));
    let mut baseline = use_signal(|| None::<sivryn_media::AudioConfig>);
    let poll = engine.clone();
    use_future(move || {
        let engine = poll.clone();
        async move {
            loop {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let reading = (
                    engine.input_level_db().round() as i32,
                    engine.level_db().round() as i32,
                    engine.transmitting(),
                    engine.clipping(),
                );
                if *meters.peek() != reading {
                    meters.set(reading);
                    level.set(reading.1 as f32);
                }
                if playing.peek().is_some() && !engine.playing_sample() {
                    playing.set(None);
                }
                let since = *started.peek();
                if let Some(since) = since {
                    if let Some(recording) = engine.take_recording() {
                        started.set(None);
                        busy.set(true);
                        let sample = tokio::task::spawn_blocking(move || recording.compare()).await;
                        busy.set(false);
                        match sample {
                            Ok(clip) => result.set(Some(clip)),
                            Err(_) => failed.set(true),
                        }
                    } else if let Some(percent) =
                        engine.recording_progress().filter(|_| since.elapsed() < Duration::from_secs(12))
                    {
                        progress.set(percent);
                    } else {
                        engine.cancel_comparison();
                        started.set(None);
                        failed.set(true);
                    }
                }
            }
        }
    });
    let cleanup = engine.clone();
    use_drop(move || {
        cleanup.cancel_comparison();
        cleanup.set_mic_test(false);
    });
    let start = engine.clone();
    let record = engine.clone();
    let listen = use_callback(move |index: usize| {
        let same = *playing.peek() == Some(index);
        engine.cancel_comparison();
        playing.set(None);
        if same {
            return;
        }
        let result = result.peek();
        let Some(c) = result.as_ref() else { return };
        let clip = match index {
            0 => c.original.clone(),
            1 => c.rnnoise.clone(),
            _ => {
                let Some(df) = c.deep_filter.clone() else { return };
                df
            }
        };
        engine.play_sample(clip);
        playing.set(Some(index));
    });
    let clear = use_context::<sivryn_media::AudioEngine>();
    let (input, output, open, clipping) = *meters.read();
    let recording = started.read().is_some();
    let in_call = state.call.read().is_some() || state.connecting.read().is_some();
    let audio = state.settings.read().audio.clone();
    let calibrated = baseline.read().as_ref().is_some_and(|cfg| {
        cfg.input_device == audio.input_device
            && cfg.input_volume == audio.input_volume
            && cfg.noise_suppression == audio.noise_suppression
            && cfg.auto_gain == audio.auto_gain
            && cfg.echo_cancellation == audio.echo_cancellation
    });
    rsx! {
        div {class:"mic-lab",
            Meter {label:t("mic.input").to_owned(), db:input,active:input > -100}
            Meter {label:t("mic.filtered").to_owned(), db:output,active:open}
            div {class:"mic-actions",
                if !recording && !*busy.read() {
                    button {class: if *live.read() {"button small danger"} else {"button small primary"},
                        onclick:move |_|{
                            let on=!*live.peek();
                            start.cancel_comparison();
                            playing.set(None);
                            start.set_mic_test(on);
                            live.set(on);
                        },
                        if *live.read() { {t("voice.stop_test")} } else { {t("voice.start_test")} }
                    }
                }
                span {class:if open {"small gate-open"}else{"muted small"},
                    if open {{t("mic.open")}} else {{t("mic.closed")}}
                }
                if clipping {span {class:"small mic-warning",{t("mic.clip")}}}
            }
            if in_call {span {class:"small muted",{t("mic.in_call")}}}
            else if *busy.read(){span {class:"small muted",{t("mic.processing")}}}
            else {
                div{class:"mic-comparison",{t("mic.compare")}}
                span {class:"small muted",{t("mic.instructions")}}
                div {class:"mic-actions",
                    if recording {
                        button {class:"button small danger",onclick:move |_|{record.cancel_comparison();started.set(None);},{t("common.cancel")}}
                        div {class:"meter", div {class:"meter-fill live",style:"width: {progress}%;" }}
                        span {class:"small","{progress}%"}
                    } else {
                        button {class:"button small",onclick:move |_|{
                            live.set(false);
                            failed.set(false);
                            playing.set(None);
                            result.set(None);
                            progress.set(0);
                            baseline.set(Some(state.settings.peek().audio.clone()));
                            if record.start_recording(){started.set(Some(Instant::now()));}
                        },{t("mic.record")}}
                    }
                    if result.read().is_some(){
                        button {class:"button small ghost",onclick:move |_|{
                            clear.cancel_comparison();playing.set(None);result.set(None);
                        },{t("mic.clear")}}
                    }
                }
                if *failed.read(){span {class:"small mic-warning",{t("mic.failed")}}}
                if let Some(c)=result.read().as_ref(){
                    if !*live.read(){
                        div {class:"mic-actions",
                            for (index,name) in ["Original","RNNoise","DeepFilterNet"].into_iter().enumerate(){
                                if index<2 || c.deep_filter.is_some(){
                                    button {key:"{index}",class:if *playing.read()==Some(index) {"button small primary"}else{"button small"},
                                        onclick:move |_|listen(index),
                                        if *playing.read()==Some(index) {"■ "} else {"▶ "}
                                        "{name}"
                                    }
                                }
                            }
                        }
                    }
                    if c.deep_filter.is_none(){span {class:"small mic-warning",{t("mic.df_failed")}}}
                    if c.clipped {span {class:"small mic-warning",{t("mic.clip")}}}
                    else if c.quiet {span {class:"small mic-warning",{t("mic.quiet")}}}
                    else if let Some(db)=c.threshold.filter(|_|calibrated) {
                        div {class:"mic-actions",
                            span {class:"small","{t(\"mic.suggested\")} · {db} dB"}
                            if audio.voice_mode==VoiceMode::VoiceActivity && (audio.auto_sensitivity || audio.sensitivity_db!=db as f32) {
                                button {class:"button small ghost",onclick:move |_|state.update_settings(|s|{
                                    s.audio.auto_sensitivity=false;
                                    s.audio.sensitivity_db=db as f32;
                                }),{t("mic.apply")}}
                            }
                        }
                    } else {span {class:"small muted",{t("mic.retry")}}}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blitz_dom::Document;
    use dioxus_native::DioxusDocument;

    #[tokio::test]
    async fn native_controls_show_meters_and_hide_recording_when_joining() {
        fn view() -> Element {
            let state = super::super::use_app_state(crate::settings::Settings::default);
            use_context_provider(|| state);
            use_context_provider(|| sivryn_media::AudioEngine::new(Default::default()));
            let level = use_signal(|| -100.0f32);
            rsx! {
                style {{super::super::STYLE}}
                div { class:"root theme-dark", div { MicTest {level} super::super::call::QualityControls {} } }
            }
        }
        let mut doc = DioxusDocument::new(VirtualDom::new(view), Default::default());
        doc.initial_build();
        doc.viewport_mut().window_size = (1024, 720);
        let mut state = doc.vdom.in_scope(ScopeId::APP, consume_context::<AppState>);
        doc.resolve(1.0);
        let id = doc.query_selector(".mic-lab").unwrap().unwrap();
        let text = doc.get_node(id).unwrap().text_content();
        for key in ["mic.input", "mic.filtered", "mic.record", "mic.closed"] {
            assert!(text.contains(t(key)));
        }
        let profiles = doc.query_selector(".segmented").unwrap().unwrap();
        assert!(doc.get_node(profiles).unwrap().text_content().contains("Gaming"));
        state.connecting.set(Some(sivryn_client_core::protocol::ChannelId::new()));
        while doc.poll(None) {}
        doc.resolve(1.1);
        let text = doc.get_node(id).unwrap().text_content();
        assert!(text.contains(t("mic.in_call")) && !text.contains(t("mic.record")));
    }
}
