use super::{AppState, icons::Icon, widgets::IconButton};
use crate::i18n::t;
use dioxus_native::prelude::*;
use sivryn_media::stats::{CallStats, ConnectionQuality, Sampler};
use std::time::Duration;

fn metric(value: Option<f64>, divisor: f64, unit: &str, precision: usize) -> String {
    match value.filter(|v| v.is_finite() && *v >= 0.0) {
        Some(n) => format!("{:.*} {unit}", precision, n / divisor),
        None => "—".to_string(),
    }
}

fn row(label: &str, value: String) -> Element {
    let value = if value.is_empty() { "—".to_owned() } else { value };
    rsx! {div { class:"stat-row",span {class:"muted","{label}"} span {"{value}"}}}
}

#[component]
pub fn Statistics() -> Element {
    let mut state = use_context::<AppState>();
    let mut data = use_signal(|| None::<CallStats>);
    let mut error = use_signal(|| false);
    // Closing the dialog cancels the sampler. A new call gets fresh counters.
    use_future(move || async move {
        let mut sampler = Sampler::default();
        let generation = *state.voice_generation.peek();
        loop {
            if generation != *state.voice_generation.peek() || state.call.peek().is_none() {
                state.modal.set(None);
                break;
            }
            let room = state.call.peek().as_ref().and_then(|c| c.call.borrow().as_ref().map(|vc| vc.room.clone()));
            if let Some(room) = room {
                let snapshot = tokio::time::timeout(Duration::from_secs(3), sampler.sample(&room)).await.ok().flatten();
                if generation != *state.voice_generation.peek() {
                    state.modal.set(None);
                    break;
                }
                error.set(snapshot.is_none());
                data.set(snapshot);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    let reconnecting = *state.reconnecting.read();
    let data = data.read();
    rsx! {
        div {class:"overlay",onclick:move |_|state.modal.set(None),
            div {class:"dialog call-stats", onclick:move |e|e.stop_propagation(),
                div {class:"dialog-header",
                    h2 {{t("stats.title")}}
                    IconButton {icon:Icon::X,size:18,onclick:move |_|state.modal.set(None)}
                }
                if reconnecting {
                    span {class:"muted",{t("call.reconnecting")}}
                } else if let Some(s)=data.as_ref(){
                    div {class:"stat-group",
                        div {class:"stat-row",
                            span {class:"muted",{t("stats.quality")}}
                            span {class:if matches!(s.quality,ConnectionQuality::Good|ConnectionQuality::Excellent) {"gate-open"} else {"mic-warning"},
                                {t(match s.quality {
                                    ConnectionQuality::Good=>"stats.good",
                                    ConnectionQuality::Excellent=>"stats.excellent",
                                    ConnectionQuality::Poor=>"stats.poor",
                                    ConnectionQuality::Lost=>"stats.lost",
                                })}
                            }
                        }
                        {row("Ping",metric(s.ping_ms,1.0,"ms",0))}
                        {row("Audio-Jitter",metric(s.jitter_ms,1.0,"ms",1))}
                        {row(t("stats.loss"),metric(s.loss_percent,1.0,"%",1))}
                        {row(t("stats.mic"),metric(s.audio_bps,1000.0,"kbit/s",1))}
                        {row(t("stats.encryption"),t(if s.encrypted {"common.yes"}else{"common.no"}).into())}
                    }
                    for screen in &s.screens {
                        div {class:"stat-group",
                            strong {
                                if let Some(id)=&screen.sender {
                                    {t("stats.receive")} " · "
                                    {id.parse().ok().map(|id|state.username(id)).unwrap_or_else(||id.clone())}
                                } else {{t("stats.send")}}
                            }
                            {row(t("share.resolution"),if screen.width>0 {format!("{} × {}",screen.width,screen.height)} else {String::new()})}
                            {row(t("share.fps"),metric((screen.width>0).then_some(screen.fps),1.0,"FPS",0))}
                            {row("Codec",screen.codec.clone())}
                            if screen.sender.is_none(){
                                {row("Encoder",screen.encoder.clone())}
                            }
                            {row(t("stats.bitrate"),metric(screen.bps,1_000_000.0,"Mbit/s",2))}
                        }
                    }
                    span {class:"small muted",{t("stats.hint")}}
                } else if *error.read(){span {class:"muted",{t("stats.unavailable")}}}
                else {div {class:"spinner small"}}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unavailable_is_distinct_from_zero() {
        assert_eq!(super::metric(None, 1.0, "ms", 1), "—");
        assert_eq!(super::metric(Some(f64::NAN), 1.0, "ms", 1), "—");
        assert_eq!(super::metric(Some(0.0), 1.0, "%", 1), "0.0 %");
        assert_eq!(super::metric(Some(10_400_000.0), 1_000_000.0, "Mbit/s", 2), "10.40 Mbit/s");
    }
}
