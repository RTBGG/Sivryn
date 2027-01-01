use super::{
    AppState,
    icons::{Icon, Svg},
    widgets::IconButton,
};
use crate::i18n::t;
use dioxus_native::prelude::*;
use sivryn_media::stats::{CallStats, ConnectionQuality, QualityLimitationReason, Sampler, ScreenStats};
use std::time::Duration;

#[cfg(windows)]
pub(super) fn working_set() -> Option<usize> {
    use windows::Win32::System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    let mut info = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    // SAFETY: pseudo-handle of this process and a correctly sized counters structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &raw mut info, info.cb) }
        .as_bool()
        .then_some(info.WorkingSetSize)
}
#[cfg(not(windows))]
pub(super) fn working_set() -> Option<usize> {
    None
}

#[component]
pub(super) fn Performance() -> Element {
    use wgpu_context::performance;
    let state = use_context::<AppState>();
    let mut values = use_signal(|| (0., Duration::ZERO, Duration::ZERO));
    use_future(move || async move {
        performance::sample();
        let mut start = std::time::Instant::now();
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let (n, gap, render) = performance::sample();
            values.set((n as f64 / start.elapsed().as_secs_f64(), gap, render));
            start = std::time::Instant::now();
        }
    });
    let (fps, gap, render) = *values.read();
    let cache = state.session.peek().as_ref().map(crate::files::memory_used).unwrap_or_default();
    let ram = metric(working_set().map(|n| n as f64), 1048576., "MiB", 0);
    let gpu = performance::ADAPTER.get().cloned().unwrap_or_default();
    rsx! {
        div{class:"stat-group performance",
            strong{{t("perf.title")}}
            {row("GPU",gpu)}
            {row(t("perf.frames"),format!("{fps:.1} · {:.1} ms",gap.as_secs_f64()*1000.))}
            {row(t("perf.render"),format!("{:.1} ms",render.as_secs_f64()*1000.))}
            {row(t("perf.cache"),format!("{ram} · {} MiB",cache/1048576))}
            span{class:"hint",{t("perf.idle")}}
        }
    }
}

fn history(label: &str, values: impl Iterator<Item = Option<f64>>, scale: f64, unit: &str) -> Element {
    rsx! {
        div { class: "stat-chart",
            span { class: "muted", "{label}" }
            div { class: "network-history",
                for v in values {
                    {
                        let size = v.unwrap_or_default().clamp(0., scale) * 26. / scale + 2.;
                        let hint = metric(v, 1., unit, 2);
                        rsx! {
                            div {
                                class: if v.is_some() { "network-bar" } else { "network-bar missing" },
                                style: "height:{size}px",
                                "data-tooltip": "{hint}",
                            }
                        }
                    }
                }
            }
        }
    }
}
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

/// Share one sampler across tiles, including the fullscreen view.
#[component]
pub(super) fn Monitor() -> Element {
    let state = use_context::<AppState>();
    let enabled =
        state.settings.read().video.stream_overlay
            && state.call.read().as_ref().is_some_and(|c| {
                c.sharing || c.feeds.iter().any(|f| f.source == sivryn_media::TrackSource::Screenshare)
            });
    let generation = *state.voice_generation.read();
    rsx! { if enabled{ Sampling{ key:"{generation}" } } }
}

#[component]
fn Sampling() -> Element {
    let mut state = use_context::<AppState>();
    use_drop(move || super::widgets::set_if_alive(state.overlay_stats, Vec::new()));
    use_future(move || async move {
        let mut sampler = Sampler::default();
        loop {
            if let Some(room) = room(state) {
                let snapshot = tokio::time::timeout(Duration::from_secs(3), sampler.sample(&room)).await.ok().flatten();
                state.overlay_stats.set(snapshot.map(|s| s.screens).unwrap_or_default());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    rsx! {}
}

#[component]
pub(super) fn Metrics(owner: String) -> Element {
    let state = use_context::<AppState>();
    let remote = (state.me().map(|id| id.to_string()).as_ref() != Some(&owner)).then_some(owner);
    let list = state.overlay_stats.read();
    let Some(s) = list.iter().find(|s| s.sender == remote && s.width > 0) else { return rsx! {} };
    let rate = metric(s.bps, 1e6, "Mbit/s", 2);
    rsx! {div{class:"stream-metrics","{s.width}×{s.height} · {s.fps:.0} FPS · {s.codec} · {rate}"}}
}

fn room(state: AppState) -> Option<std::sync::Arc<sivryn_media::Room>> {
    state.call.peek().as_ref().and_then(|c| c.call.borrow().as_ref().map(|v| v.room.clone()))
}

// Explicit allowlist. Do not serialize WebRTC reports, logs, settings, participant
// identifiers, remote attributes, device paths or free-form codec strings.
fn report(snapshot: Option<&CallStats>) -> serde_json::Value {
    use serde_json::json;
    use sivryn_media::codec::Capabilities;
    let caps = Capabilities::local();
    let graphics = crate::diagnostics::graphics()
        .into_iter()
        .map(|(model, driver)| json!({"model":model,"driver":driver}))
        .collect::<Vec<_>>();
    let call = snapshot.map(|s| {
        let screens = s
            .screens
            .iter()
            .map(|v| {
                let implementation = |name: &str| {
                    ["NVIDIA NVENC", "AMD AMF", "OpenH264", "libvpx", "libaom", "dav1d", "libdav1d", "FFmpeg", "D3D11"]
                        .into_iter()
                        .find(|known| name.contains(known))
                };
                let codec = ["AV1", "H264", "VP8", "VP9"].into_iter().find(|c| *c == v.codec);
                json!({"outgoing":v.sender.is_none(),"width":v.width,"height":v.height,"fps":v.fps,
            "bitrate_bps":v.bps,"target_bps":v.target_bps,"codec":codec,"encoder":implementation(&v.encoder),
            "dropped":v.dropped,"processing_ms":v.processing_ms,"decoder":implementation(&v.decoder),"limitation":v.limitation.map(|l|format!("{l:?}"))})
            })
            .collect::<Vec<_>>();
        json!({"encrypted":s.encrypted,"ping_ms":s.ping_ms,"jitter_ms":s.jitter_ms,"loss_percent":s.loss_percent,
        "available_outgoing_bps":s.available_outgoing_bps,"audio_bps":s.audio_bps,"screens":screens})
    });
    json!({"previous_unclean_exit":crate::diagnostics::UNCLEAN.load(std::sync::atomic::Ordering::Relaxed),"version":crate::updater::current_version(),"os":crate::diagnostics::os_version(),"graphics":graphics,
    "encoders":caps.encode,"decoders":caps.decode,"hardware":caps.hardware,"nvenc":caps.nvenc,"amf":caps.amf,"call":call})
}

#[component]
pub(super) fn Export() -> Element {
    let state = use_context::<AppState>();
    let mut busy = use_signal(|| false);
    rsx! {
        button {
            class: "text-action export-stats",
            disabled: *busy.read(),
            onclick: move |_| {
                if *busy.peek() {
                    return;
                }
                busy.set(true);
                spawn(async move {
                    let path = rfd::AsyncFileDialog::new()
                        .set_file_name("Sivryn-Diagnose.json")
                        .add_filter("JSON", &["json"])
                        .save_file()
                        .await;
                    if let Some(path) = path {
                        let snapshot = if let Some(room) = room(state) {
                            tokio::time::timeout(
                                    Duration::from_secs(5),
                                    async {
                                        let mut sampler = Sampler::default();
                                        sampler.sample(&room).await?;
                                        tokio::time::sleep(Duration::from_secs(1)).await;
                                        sampler.sample(&room).await
                                    },
                                )
                                .await
                                .ok()
                                .flatten()
                        } else {
                            None
                        };
                        let result = tokio::task::spawn_blocking(move || {
                                let bytes = serde_json::to_vec_pretty(
                                    &report(snapshot.as_ref()),
                                )?;
                                std::fs::write(path.path(), bytes)
                            })
                            .await;
                        if !matches!(result, Ok(Ok(()))) {
                            state.report(Err(t("stats.error").to_string()));
                        }
                    }
                    busy.set(false);
                });
            },
            Svg { icon: Icon::Download, size: 16 }
            {if *busy.read() { t("common.wait") } else { t("stats.export") }}
        }
    }
}

#[component]
pub fn Statistics() -> Element {
    let mut state = use_context::<AppState>();
    let mut data = use_signal(|| None::<CallStats>);
    let mut samples = use_signal(std::collections::VecDeque::new);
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
                if let Some(s) = snapshot.as_ref() {
                    let mut list = samples.write();
                    if list.len() >= 30 {
                        list.pop_front();
                    }
                    list.push_back((s.jitter_ms, s.loss_percent));
                }
                data.set(snapshot);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    let reconnecting = *state.reconnecting.read();
    let limit = state.call.read().as_ref().map(|c| c.join.screen_share.max_bitrate_bps as f64);
    let capture = state.call.peek().as_ref().and_then(|c| c.share.borrow().as_ref().and_then(|s| s.capture_ms()));
    let samples = samples.read();
    let data = data.read();
    rsx! {
        div { class: "overlay", onclick: move |_| state.modal.set(None),
            div {
                class: "dialog wide call-stats",
                onclick: move |e| e.stop_propagation(),
                div { class: "dialog-header",
                    div { class: "panel-title",
                        Svg { icon: Icon::Poll, size: 21 }
                        h2 { {t("stats.title")} }
                    }
                    IconButton {
                        icon: Icon::X,
                        size: 18,
                        title: t("common.close"),
                        onclick: move |_| state.modal.set(None),
                    }
                }
                div { class: "stat-sections",
                    if reconnecting {
                        span { class: "muted", {t("call.reconnecting")} }
                    } else if let Some(s) = data.as_ref() {
                        {measurements(state, s, &samples, limit, capture)}
                    } else if *error.read() {
                        span { class: "muted", {t("stats.unavailable")} }
                    } else {
                        div { class: "spinner small" }
                    }
                    Performance {}
                    span { class: "small muted", {t("stats.hint")} }
                }
                div { class: "stats-footer", Export {} }
            }
        }
    }
}

type History = std::collections::VecDeque<(Option<f64>, Option<f64>)>;

fn measurements(
    state: AppState,
    s: &CallStats,
    samples: &History,
    limit: Option<f64>,
    capture: Option<f64>,
) -> Element {
    let quality = match s.quality {
        ConnectionQuality::Good => "stats.good",
        ConnectionQuality::Excellent => "stats.excellent",
        ConnectionQuality::Poor => "stats.poor",
        ConnectionQuality::Lost => "stats.lost",
    };
    let healthy = matches!(s.quality, ConnectionQuality::Good | ConnectionQuality::Excellent);
    rsx! {
        div { class: "stat-group network",
            div { class: "stat-row",
                strong { {t("stats.quality")} }
                span { class: if healthy { "gate-open" } else { "mic-warning" }, {t(quality)} }
            }
            div { class: "stat-overview",
                {summary("Ping", metric(s.ping_ms, 1.0, "ms", 0))}
                {summary("Audio-Jitter", metric(s.jitter_ms, 1.0, "ms", 1))}
                {summary(t("stats.packet_loss"), metric(s.loss_percent, 1.0, "%", 1))}
            }
            div { class: "stat-row encryption-state",
                span { class: "muted", {t("stats.encryption")} }
                span { class: if s.encrypted { "gate-open" } else { "mic-warning" },
                    Svg {
                        icon: if s.encrypted { Icon::ShieldCheck } else { Icon::Shield },
                        size: 15,
                    }
                    {t(if s.encrypted { "common.yes" } else { "common.no" })}
                }
            }
            {row("ICE", s.ice.clone().unwrap_or_default())}
            {row(t("stats.mic"), metric(s.audio_bps, 1000.0, "kbit/s", 1))}
            div { class: "stat-history",
                {history("Jitter", samples.iter().map(|v| v.0), 50., "ms")}
                {history(t("stats.loss"), samples.iter().map(|v| v.1), 10., "%")}
            }
            span { class: "hint", {t("perf.network")} }
        }
        for screen in &s.screens {
            div { key: "{screen.sender:?}", class: "stat-group screen-stats",
                strong {
                    if let Some(id) = &screen.sender {
                        {t("stats.receive")}
                        " · "
                        {id.parse().ok().map(|id| state.username(id)).unwrap_or_else(|| id.clone())}
                    } else {
                        {t("stats.send")}
                    }
                }
                div { class: "stat-overview",
                    {
                        summary(
                            t("share.resolution"),
                            if screen.width > 0 {
                                format!("{} × {}", screen.width, screen.height)
                            } else {
                                "—".into()
                            },
                        )
                    }
                    {
                        summary(
                            t("share.fps"),
                            metric((screen.width > 0).then_some(screen.fps), 1.0, "FPS", 0),
                        )
                    }
                    {summary(t("stats.bitrate"), metric(screen.bps, 1e6, "Mbit/s", 2))}
                }
                {row("Codec", screen.codec.clone())}
                {row(t("health.bottleneck"), t(bottleneck(s, screen)).into())}
                if screen.sender.is_none() {
                    {row("Encoder", screen.encoder.clone())}
                } else {
                    {row("Decoder", screen.decoder.clone())}
                    if screen.efficient_decoder {
                        span { class: "hint", {t("health.decoder")} }
                    }
                }
                StreamDetails {
                    {
                        row(
                            if screen.sender.is_none() { "Encoder Ø" } else { "Decoder Ø" },
                            metric(screen.processing_ms, 1., "ms", 2),
                        )
                    }
                    if let Some(n) = screen.dropped {
                        {row(t("perf.loss"), n.to_string())}
                    }
                    if screen.sender.is_none() {
                        {row(t("perf.capture"), metric(capture, 1., "ms", 2))}
                        {row(t("stats.limit"), metric(limit, 1e6, "Mbit/s", 2))}
                        {row(t("stats.target"), metric(screen.target_bps, 1e6, "Mbit/s", 2))}
                        {row(t("stats.total"), metric(screen.bps, 1e6, "Mbit/s", 2))}
                        {row(t("stats.capacity"), metric(s.available_outgoing_bps, 1e6, "Mbit/s", 2))}
                        {
                            row(
                                t("stats.limitation"),
                                match screen.limitation {
                                    Some(QualityLimitationReason::None) => t("stats.none_reported"),
                                    Some(QualityLimitationReason::Cpu) => "CPU",
                                    Some(QualityLimitationReason::Bandwidth) => t("stats.bandwidth"),
                                    Some(QualityLimitationReason::Other) => t("stats.other"),
                                    None => "—",
                                }
                                    .into(),
                            )
                        }
                    }
                }
            }
        }
    }
}

fn bottleneck(s: &CallStats, screen: &ScreenStats) -> &'static str {
    if s.loss_percent.unwrap_or_default() > 3. || matches!(screen.limitation, Some(QualityLimitationReason::Bandwidth))
    {
        "stats.bandwidth"
    } else if matches!(screen.limitation, Some(QualityLimitationReason::Cpu))
        || screen.processing_ms.unwrap_or_default() * screen.fps > 950.
    {
        if screen.sender.is_some() { "stats.receive" } else { "stats.send" }
    } else {
        "health.no_bottleneck"
    }
}

fn summary(label: &str, value: String) -> Element {
    rsx! {
        div { class: "stat-figure",
            span { "{label}" }
            strong { "{value}" }
        }
    }
}

#[component]
fn StreamDetails(children: Element) -> Element {
    let mut expanded = use_signal(|| false);
    rsx! {
        button {
            class: "disclosure stream-details",
            aria_expanded: expanded(),
            onclick: move |_| expanded.toggle(),
            {t("stats.details")}
            Svg {
                icon: if expanded() { Icon::ChevronDown } else { Icon::ChevronRight },
                size: 16,
            }
        }
        if expanded() {
            {children}
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn report_never_exports_sender_or_arbitrary_metadata() {
        let private = "alice@192.0.2.23?token=secret";
        let snapshot = super::CallStats {
            ice: None,
            quality: super::ConnectionQuality::Good,
            ping_ms: Some(41.),
            jitter_ms: None,
            loss_percent: None,
            audio_bps: None,
            available_outgoing_bps: None,
            encrypted: true,
            screens: vec![sivryn_media::stats::ScreenStats {
                sender: Some(private.into()),
                encoder: private.into(),
                decoder: private.into(),
                codec: private.into(),
                ..Default::default()
            }],
        };
        let report = super::report(Some(&snapshot));
        assert_eq!(report["call"]["ping_ms"], 41.);
        assert!(report["graphics"].is_array());
        assert!(!report.to_string().contains(private));
        assert!(super::report(None)["call"].is_null());
    }
    #[test]
    fn native_metrics_show_only_the_selected_feed() {
        use super::*;
        use blitz_dom::Document;
        use dioxus_native::DioxusDocument;
        fn view() -> Element {
            let state = super::super::use_app_state(crate::settings::Settings::default);
            use_context_provider(|| state);
            rsx! {div{Metrics{owner:"peer".to_owned()}}}
        }
        let mut doc = DioxusDocument::new(VirtualDom::new(view), Default::default());
        doc.initial_build();
        let mut state = doc.vdom.in_scope(ScopeId::APP, consume_context::<AppState>);
        let mut screen = sivryn_media::stats::ScreenStats {
            width: 2560,
            height: 1440,
            fps: 60.,
            codec: "AV1".to_string(),
            bps: Some(9_000_000.),
            ..Default::default()
        };
        state.overlay_stats.set(vec![screen.clone()]);
        while doc.poll(None) {}
        assert!(doc.query_selector(".stream-metrics").unwrap().is_none());
        screen.sender = Some("peer".into());
        state.overlay_stats.set(vec![screen]);
        while doc.poll(None) {}
        let text = doc.get_node(doc.query_selector(".stream-metrics").unwrap().unwrap()).unwrap().text_content();
        for token in ["2560×1440", "AV1", "60 FPS", "9.00 Mbit/s"] {
            assert!(text.contains(token), "{text}");
        }
    }

    #[test]
    fn stream_diagnostics_keep_details_open_when_samples_update() {
        use super::super::test_ui::click;
        use super::*;
        use blitz_dom::Document;
        use dioxus_native::DioxusDocument;
        fn view() -> Element {
            let state = super::super::use_app_state(crate::settings::Settings::default);
            use_context_provider(|| state);
            let snapshots = state.overlay_stats.read().clone();
            let data = CallStats {
                quality: ConnectionQuality::Good,
                ping_ms: Some(18.),
                jitter_ms: Some(3.),
                loss_percent: Some(0.01),
                audio_bps: None,
                available_outgoing_bps: None,
                encrypted: true,
                ice: None,
                screens: snapshots,
            };
            rsx! {
                style { {super::super::STYLE} }
                div { class: "root theme-dark",
                    div { class: "dialog wide call-stats",
                        div { class: "stat-sections",
                            {measurements(state, &data, &History::new(), Some(12e6), Some(2.))}
                        }
                    }
                }
            }
        }
        let mut doc = DioxusDocument::new(VirtualDom::new(view), Default::default());
        doc.initial_build();
        doc.viewport_mut().window_size = (1080, 1100);
        let mut state = doc.vdom.in_scope(ScopeId::APP, consume_context::<AppState>);
        let mut screen = ScreenStats {
            width: 2560,
            height: 1440,
            fps: 60.,
            codec: "AV1".into(),
            bps: Some(11e6),
            ..Default::default()
        };
        state.overlay_stats.set(vec![screen.clone()]);
        while doc.poll(None) {}
        doc.resolve(0.);
        let panel = |doc: &DioxusDocument| {
            doc.get_node(doc.query_selector(".screen-stats").unwrap().unwrap()).unwrap().text_content()
        };
        let initial = panel(&doc);
        assert!(
            initial.contains("2560 × 1440") && initial.contains("11.00 Mbit/s") && !initial.contains(t("stats.limit"))
        );
        click(&mut doc, ".stream-details");
        assert!(panel(&doc).contains(t("stats.limit")));
        screen.bps = Some(9e6);
        state.overlay_stats.set(vec![screen]);
        while doc.poll(None) {}
        doc.resolve(1.);
        let updated = panel(&doc);
        assert!(updated.contains("9.00 Mbit/s") && updated.contains("12.00 Mbit/s"));
        click(&mut doc, ".stream-details");
        assert!(!panel(&doc).contains(t("stats.limit")));
    }

    #[test]
    fn unavailable_is_distinct_from_zero() {
        assert_eq!(super::metric(None, 1.0, "ms", 1), "—");
        assert_eq!(super::metric(Some(f64::NAN), 1.0, "ms", 1), "—");
        assert_eq!(super::metric(Some(0.0), 1.0, "%", 1), "0.0 %");
        assert_eq!(super::metric(Some(10_400_000.0), 1_000_000.0, "Mbit/s", 2), "10.40 Mbit/s");
    }
}

#[component]
pub(super) fn Preflight() -> Element {
    let state = use_context::<AppState>();
    let mut label = use_signal(String::new);
    rsx! {
        div { class: "preflight",
            button {
                class: "text-action",
                disabled: *label.read() == "…",
                onclick: move |_| {
                    if *label.peek() == "…" {
                        return;
                    }
                    let Some(s) = state.session.peek().clone() else { return };
                    label.set("…".into());
                    spawn(async move {
                        let mut times = vec![];
                        for _ in 0..3 {
                            let start = std::time::Instant::now();
                            if matches!(
                                tokio::time::timeout(
                                        std::time::Duration::from_secs(4),
                                        s.api.instance_info(),
                                    )
                                    .await,
                                Ok(Ok(_))
                            ) {
                                times.push(start.elapsed().as_millis())
                            }
                        }
                        times.sort_unstable();
                        let transport = async {
                            let (url, token) = s.api.voice_probe().await.ok()?;
                            let mut key = vec![0; 32];
                            getrandom::fill(&mut key).ok()?;
                            sivryn_media::stats::probe(&url, &token, key).await
                        }
                            .await
                            .unwrap_or_else(|| "—".into());
                        label
                            .set(
                                format!(
                                    "ICE · {transport} · HTTP · {}/3 · {} ms",
                                    times.len(),
                                    times
                                        .get(times.len() / 2)
                                        .map(u128::to_string)
                                        .unwrap_or_else(|| "—".into()),
                                ),
                            );
                    });
                },
                Svg { icon: Icon::Poll, size: 15 }
                {t("health.check")}
            }
            if !label.read().is_empty() {
                span { class: "muted small", "{label}" }
            }
        }
    }
}
