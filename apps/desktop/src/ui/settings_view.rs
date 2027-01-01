//! Full-screen settings with a section list on the left.

use dioxus_native::prelude::dioxus_core::spawn_forever;
use dioxus_native::prelude::*;
use sivryn_client_core::protocol::media::VideoCodec;
use sivryn_media::audio::{input_devices, output_devices};
use sivryn_media::codec::Capabilities;
use sivryn_media::{CameraQuality, NoiseSuppression, VoiceMode, list_cameras, media_foundation_available};

use super::guild_settings::GuildIcon;
use super::icons::{Icon, Svg};
use super::widgets::{Avatar, IconButton, RemoteImage, Segmented, Select, Slider, Toggle, opt};
use super::{AppState, CapturedKey, Services, SettingsPage};
use crate::hotkeys::Keybind;
use crate::i18n::t;
use crate::settings::{Keybinds, Language, Theme};
use sivryn_client_core::protocol::GuildId;
use sivryn_client_core::protocol::api::UpdateMeRequest;

const PAGES: [(SettingsPage, Icon, &str); 11] = [
    (SettingsPage::Account, Icon::User, "settings.account"),
    (SettingsPage::Activity, Icon::Smile, "settings.activity"),
    (SettingsPage::Privacy, Icon::Lock, "settings.privacy"),
    (SettingsPage::Devices, Icon::ShieldCheck, "settings.devices"),
    (SettingsPage::Voice, Icon::Mic, "settings.voice"),
    (SettingsPage::Video, Icon::Video, "settings.video"),
    (SettingsPage::Keybinds, Icon::Keyboard, "settings.keybinds"),
    (SettingsPage::Appearance, Icon::Palette, "settings.appearance"),
    (SettingsPage::Notifications, Icon::Bell, "settings.notifications"),
    (SettingsPage::Windows, Icon::Monitor, "settings.windows"),
    (SettingsPage::About, Icon::Info, "settings.about"),
];

#[component]
pub fn SettingsView() -> Element {
    let mut state = use_context::<AppState>();
    let Some(page) = *state.settings_page.read() else { return rsx! {} };

    rsx! {
        div {
            class: "settings",
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    state.settings_page.set(None);
                }
            },
            nav { class: "settings-nav",
                div { class: "settings-nav-title", {t("settings.title")} }
                for (p, icon, key) in PAGES {
                    if p == SettingsPage::Voice || p == SettingsPage::Windows {
                        div { class: "nav-separator" }
                    }
                    button {
                        class: if p == page { "nav-item active" } else { "nav-item" },
                        aria_pressed: p == page,
                        onclick: move |_| state.settings_page.set(Some(p)),
                        Svg { icon, size: 18 }
                        span { {t(key)} }
                    }
                }
            }
            // One scroll position per page: keyed, so switching pages starts at the top.
            for p in [page] {
                div { key: "{p:?}", class: "settings-body",
                    div { class: "settings-content",
                        match page {
                            SettingsPage::Account => rsx! {
                                AccountPage {}
                            },
                            SettingsPage::Activity => rsx! {
                                super::security::ActivityEditor {}
                            },
                            SettingsPage::Devices => rsx! {
                                super::security::Devices {}
                            },
                            SettingsPage::Privacy => rsx! {
                                PrivacyPage {}
                            },
                            SettingsPage::Voice => rsx! {
                                VoicePage {}
                            },
                            SettingsPage::Video => rsx! {
                                VideoPage {}
                            },
                            SettingsPage::Keybinds => rsx! {
                                KeybindsPage {}
                            },
                            SettingsPage::Appearance => rsx! {
                                AppearancePage {}
                            },
                            SettingsPage::Notifications => rsx! {
                                NotificationsPage {}
                            },
                            SettingsPage::Windows => rsx! {
                                WindowsPage {}
                            },
                            SettingsPage::About => rsx! {
                                AboutPage {}
                            },
                        }
                    }
                    div { class: "settings-close",
                        IconButton {
                            icon: Icon::X,
                            class: "outlined",
                            title: t("common.close"),
                            onclick: move |_| state.settings_page.set(None),
                        }
                        span { "ESC" }
                    }
                }
            }
        }
    }
}

#[component]
fn Field(label: String, #[props(default)] hint: Option<String>, children: Element) -> Element {
    rsx! {
        div { class: "field",
            div { class: "field-label", "{label}" }
            {children}
            if let Some(hint) = hint {
                div { class: "hint", "{hint}" }
            }
        }
    }
}

#[component]
pub(super) fn ToggleRow(
    label: String,
    #[props(default)] hint: Option<String>,
    on: bool,
    onchange: EventHandler<bool>,
) -> Element {
    rsx! {
        div { class: "toggle-row",
            div {
                div { class: "toggle-label", "{label}" }
                if let Some(hint) = hint {
                    div { class: "hint", "{hint}" }
                }
            }
            Toggle { on, onchange }
        }
    }
}

#[component]
fn AccountPage() -> Element {
    let state = use_context::<AppState>();
    let session = state.session.read();
    let Some(s) = session.as_ref() else { return rsx! {} };
    let (username, id, global_name) =
        (s.user.username.clone(), s.user.id, s.user.display_name.clone().unwrap_or_default());
    drop(session);
    let name = state.username(id);
    let mut display = use_signal(move || global_name);
    let mut bio = use_signal(String::new);
    let mut banner = use_signal(|| None::<sivryn_client_core::protocol::FileId>);
    let mut loaded = use_signal(|| false);
    let mut busy = use_signal(|| false);
    // Description and banner come with the account settings; a new banner
    // (from the crop dialog) loads it again.
    let mut first_load = use_signal(|| true);
    use_effect(move || {
        let _ = state.profile_rev.read();
        let Some(s) = state.session.cloned() else { return };
        let first = *first_load.peek();
        first_load.set(false);
        spawn(async move {
            if let Ok(me) = s.api.me_settings().await {
                if first {
                    bio.set(me.bio);
                }
                banner.set(me.banner_id);
            }
            loaded.set(true);
        });
    });

    let save = move |_| {
        let Some(s) = state.session.cloned() else { return };
        busy.set(true);
        let name = display.peek().trim().to_owned();
        let req = UpdateMeRequest {
            display_name: Some(Some(name).filter(|n| !n.is_empty())),
            bio: Some(bio.peek().trim().to_owned()),
            ..Default::default()
        };
        spawn(async move {
            let result = s.api.update_me(&req).await;
            busy.set(false);
            match result {
                Ok(_) => state.toast(t("profile.saved"), false),
                Err(e) => state.report(Err(e.to_string())),
            }
        });
    };
    // Pick an image and crop it (avatars 256 px squares, banners 960×340).
    let pick_image = move |is_banner: bool| {
        let purpose = if is_banner { super::crop::CropPurpose::Banner } else { super::crop::CropPurpose::Avatar };
        super::crop::pick(state, purpose);
    };
    let remove_image = move |is_banner: bool| {
        let Some(s) = state.session.cloned() else { return };
        spawn_forever(async move {
            match s.api.remove_profile_image(is_banner).await {
                Ok(()) if is_banner => super::widgets::set_if_alive(banner, None),
                Ok(()) => {}
                Err(e) => state.report(Err(e.to_string())),
            }
        });
    };
    let has_avatar = state.avatars.read().contains_key(&id);
    let current_banner = *banner.read();
    let guilds: Vec<(GuildId, String, String)> = state
        .guilds
        .read()
        .iter()
        .map(|g| (g.guild.id, g.guild.name.clone(), g.nick.clone().unwrap_or_default()))
        .collect();

    rsx! {
        h1 { class: "section-title", {t("settings.account")} }
        div { class: "profile-editor",
            div { class: "profile-preview",
                div { class: "profile-banner",
                    for file in current_banner.iter() {
                        RemoteImage { key: "{file}", file: *file, size: 800, animate: true, cover: true }
                    }
                }
                div { class: "profile-preview-body",
                    div { class: "profile-avatar", Avatar { name: name.clone(), id: Some(id), size: 84 } }
                    div { class: "account-name", "{name}" }
                    div { class: "muted", "@{username}" }
                    if !bio.read().trim().is_empty() {
                        div { class: "profile-bio small", style: "margin-top: 10px;", "{bio}" }
                    }
                }
            }
            div { class: "row wrap",
                button { class: "button small", onclick: move |_| pick_image(false), {t("profile.change_avatar")} }
                if has_avatar {
                    button { class: "button small ghost", onclick: move |_| remove_image(false), {t("profile.remove_avatar")} }
                }
                button { class: "button small", onclick: move |_| pick_image(true), {t("profile.change_banner")} }
                if current_banner.is_some() {
                    button { class: "button small ghost", onclick: move |_| remove_image(true), {t("profile.remove_banner")} }
                }
            }
        }
        Field { label: t("profile.account_name").to_string(), hint: t("profile.account_name_hint").to_string(),
            div { class: "readonly-field", "@{username}" }
        }
        Field { label: t("profile.display_name").to_string(), hint: t("profile.display_name_hint").to_string(),
            input {
                class: "input",
                value: "{display}",
                placeholder: "{username}",
                maxlength: "32",
                oninput: move |e| display.set(e.value()),
            }
        }
        Field { label: t("profile.about").to_string(), hint: t("profile.about_hint").to_string(),
            textarea {
                class: "input textarea",
                value: "{bio}",
                maxlength: "190",
                oninput: move |e| bio.set(e.value()),
            }
        }
        div { class: "row",
            button { class: if *busy.read() || !*loaded.read() { "button primary busy" } else { "button primary" }, onclick: save, {t("common.save")} }
        }
        if !guilds.is_empty() {
            div { class: "divider" }
            h2 { class: "subsection", {t("profile.server_names")} }
            p { class: "muted small lead-tight", {t("profile.server_names_hint")} }
            ServerNames { placeholder: name.clone() }
        }
        div { class: "divider" }
        button {
            class: "button danger",
            onclick: move |_| {
                spawn_forever(state.sign_out(true));
            },
            Svg { icon: Icon::LogOut, size: 16 }
            {t("settings.logout")}
        }
    }
}

/// Pick a server (with its icon), then set your name there.
#[component]
fn ServerNames(placeholder: String) -> Element {
    let state = use_context::<AppState>();
    let guilds: Vec<(GuildId, String, Option<sivryn_client_core::protocol::FileId>, String)> = state
        .guilds
        .read()
        .iter()
        .map(|g| (g.guild.id, g.guild.name.clone(), g.guild.icon_id, g.nick.clone().unwrap_or_default()))
        .collect();
    let mut selected = use_signal(|| None::<GuildId>);
    let mut open = use_signal(|| false);
    let current =
        selected.read().and_then(|id| guilds.iter().find(|g| g.0 == id).cloned()).or_else(|| guilds.first().cloned());
    let Some((gid, gname, icon, nick)) = current else { return rsx! {} };
    rsx! {
        div { class: "guild-picker",
            div { class: if *open.read() { "select-button open" } else { "select-button" }, onclick: move |_| open.toggle(),
                div { class: "guild-picker-icon", GuildIcon { name: gname.clone(), icon, size: 24 } }
                span { class: "select-value", "{gname}" }
                Svg { icon: Icon::ChevronDown, size: 16 }
            }
            if *open.read() {
                div { class: "select-menu",
                    for (id, name, icon, _) in guilds.iter().cloned() {
                        div {
                            key: "{id}",
                            class: if id == gid { "select-option guild-option selected" } else { "select-option guild-option" },
                            onclick: move |_| {
                                selected.set(Some(id));
                                open.set(false);
                            },
                            div { class: "guild-picker-icon", GuildIcon { name: name.clone(), icon, size: 24 } }
                            span { "{name}" }
                        }
                    }
                }
            }
        }
        // Keyed by server, so switching starts with that server's name.
        for g in [gid] {
            ServerNameRow { key: "{g}", guild: g, nick: nick.clone(), placeholder: placeholder.clone() }
        }
    }
}

/// Your name in one server.
#[component]
fn ServerNameRow(guild: GuildId, nick: String, placeholder: String) -> Element {
    let state = use_context::<AppState>();
    let mut value = use_signal(move || nick);
    let mut saved = use_signal(|| false);
    let save = move || {
        let Some(s) = state.session.cloned() else { return };
        let v = value.peek().trim().to_owned();
        spawn(async move {
            let nick = Some(Some(v).filter(|n| !n.is_empty()));
            match s.api.update_my_member(guild, nick, None).await {
                Ok(()) => saved.set(true),
                Err(e) => state.report(Err(e.to_string())),
            }
        });
    };
    rsx! {
        div { class: "server-name-row",
            input {
                class: "input",
                value: "{value}",
                placeholder: "{placeholder}",
                maxlength: "32",
                oninput: move |e| {
                    value.set(e.value());
                    saved.set(false);
                },
                onkeydown: move |e| {
                    if e.key() == Key::Enter {
                        save();
                    }
                },
            }
            button { class: "button small", onclick: move |_| save(),
                if *saved.read() { Svg { icon: Icon::Check, size: 14 } } else { {t("common.save")} }
            }
        }
    }
}

#[component]
fn VoicePage() -> Element {
    let services = use_context::<Services>();
    use_context_provider(|| services.engine.clone());
    let state = use_context::<AppState>();
    let mut devices = use_signal(|| (input_devices(), output_devices(), false));
    let engine = services.engine.clone();
    use_future(move || {
        let e = engine.clone();
        async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                if let Ok((i, o)) = tokio::task::spawn_blocking(|| (input_devices(), output_devices())).await {
                    let next = (i, o, e.input_missing());
                    if *devices.peek() != next {
                        devices.set(next)
                    }
                }
            }
        }
    });
    let snapshot = devices.read();
    let (inputs, outputs, missing) = &*snapshot;
    let audio = state.settings.read().audio.clone();
    let level = use_signal(|| -100.0f32);
    let mut input_options = vec![opt("", t("settings.system_default"))];
    if cfg!(windows) {
        input_options.push(opt("communications", t("mix.comms")));
    }
    input_options.extend(inputs.iter().map(|d| opt(d.id.clone(), d.name.clone())));
    let mut output_options = vec![opt("", t("settings.system_default"))];
    if cfg!(windows) {
        output_options.push(opt("communications", t("mix.comms")));
    }
    output_options.extend(outputs.iter().map(|d| opt(d.id.clone(), d.name.clone())));

    let ns = match audio.noise_suppression {
        NoiseSuppression::DeepFilter => "deepfilter",
        NoiseSuppression::RnNoise => "rnnoise",
        NoiseSuppression::WebRtc => "webrtc",
        NoiseSuppression::Off => "off",
    };
    let ns_hint = match audio.noise_suppression {
        NoiseSuppression::DeepFilter => t("voice.ns_deepfilter_hint"),
        NoiseSuppression::RnNoise => t("voice.ns_rnnoise_hint"),
        NoiseSuppression::WebRtc => t("voice.ns_webrtc_hint"),
        NoiseSuppression::Off => t("voice.ns_off_hint"),
    };
    let mode = if audio.voice_mode == VoiceMode::PushToTalk { "ptt" } else { "vad" };
    let ptt_key = state.settings.read().keybinds.push_to_talk;
    rsx! {
        h1 { class: "section-title", {t("settings.voice")} }
        if audio.output_device.as_ref().is_some_and(|id|id!="communications" && !outputs.iter().any(|d|&d.id==id)){p{class:"mic-warning",{t("mix.output_missing")}}}
        if *missing || audio.input_device.as_ref().is_some_and(|id|id!="communications" && !inputs.iter().any(|d|&d.id==id)){p{class:"mic-warning",{t("mix.missing")}}}
        div { class: "two-col",
            Field { label: t("voice.input_device").to_string(),
                Select {
                    value: audio.input_device.clone().unwrap_or_default(),
                    options: input_options,
                    onchange: move |v: String| state.update_settings(|s| s.audio.input_device = Some(v).filter(|v| !v.is_empty())),
                }
            }
            Field { label: t("voice.output_device").to_string(),
                Select {
                    value: audio.output_device.clone().unwrap_or_default(),
                    options: output_options,
                    onchange: move |v: String| state.update_settings(|s| s.audio.output_device = Some(v).filter(|v| !v.is_empty())),
                }
            }
        }
        div { class: "two-col",
            Field { label: format!("{} · {} %", t("voice.input_volume"), (audio.input_volume * 100.0).round()),
                Slider { value: audio.input_volume, min: 0.0, max: 2.0, steps: 40, onchange: move |v| state.update_settings(|s| s.audio.input_volume = v) }
            }
            Field { label: format!("{} · {} %", t("voice.output_volume"), (audio.output_volume * 100.0).round()),
                Slider { value: audio.output_volume, min: 0.0, max: 2.0, steps: 40, onchange: move |v| state.update_settings(|s| s.audio.output_volume = v) }
            }
        }

        Field { label: t("voice.mic_test").to_string(), hint: t("voice.mic_test_hint").to_string(),
            super::mic_test::MicTest { level }
        }

        div { class: "divider" }
        Field { label: t("voice.noise_suppression").to_string(), hint: ns_hint.to_string(),
            Segmented {
                value: ns.to_string(),
                options: vec![
                    opt("deepfilter", "DeepFilterNet"),
                    opt("rnnoise", "RNNoise"),
                    opt("webrtc", "WebRTC"),
                    opt("off", t("common.off")),
                ],
                onchange: move |v: String| state.update_settings(|s| s.audio.noise_suppression = match v.as_str() {
                    "rnnoise" => NoiseSuppression::RnNoise,
                    "webrtc" => NoiseSuppression::WebRtc,
                    "off" => NoiseSuppression::Off,
                    _ => NoiseSuppression::DeepFilter,
                }),
            }
        }
        ToggleRow {
            label: t("voice.echo").to_string(),
            hint: t("voice.echo_hint").to_string(),
            on: audio.echo_cancellation,
            onchange: move |v| state.update_settings(|s| s.audio.echo_cancellation = v),
        }
        ToggleRow {
            label: t("voice.agc").to_string(),
            hint: t("voice.agc_hint").to_string(),
            on: audio.auto_gain,
            onchange: move |v| state.update_settings(|s| s.audio.auto_gain = v),
        }

        div { class: "divider" }
        Field { label: t("voice.mode").to_string(),
            Segmented {
                value: mode.to_string(),
                options: vec![opt("vad", t("voice.mode_vad")), opt("ptt", t("voice.mode_ptt"))],
                onchange: move |v: String| state.update_settings(|s| {
                    s.audio.voice_mode = if v == "ptt" { VoiceMode::PushToTalk } else { VoiceMode::VoiceActivity }
                }),
            }
        }
        if audio.voice_mode == VoiceMode::VoiceActivity {
            ToggleRow {
                label: t("voice.auto_sensitivity").to_string(),
                hint: t("voice.auto_sensitivity_hint").to_string(),
                on: audio.auto_sensitivity,
                onchange: move |v| state.update_settings(|s| s.audio.auto_sensitivity = v),
            }
            if !audio.auto_sensitivity {
                Field { label: format!("{} · {} dB", t("voice.sensitivity"), audio.sensitivity_db.round()), hint: t("voice.sensitivity_hint").to_string(),
                    Slider {
                        value: audio.sensitivity_db,
                        min: -80.0,
                        max: 0.0,
                        steps: 80,
                        level: Some(*level.read()),
                        onchange: move |v| state.update_settings(|s| s.audio.sensitivity_db = v),
                    }
                }
            }
        } else {
            div { class: "two-col",
                Field { label: t("keys.ptt").to_string(),
                    KeybindButton { bind: ptt_key, set: move |b| state.update_settings(|s| s.keybinds.push_to_talk = b) }
                }
                Field { label: format!("{} · {} ms", t("voice.ptt_release"), audio.ptt_release_ms),
                    Slider {
                        value: audio.ptt_release_ms as f32,
                        min: 0.0,
                        max: 1000.0,
                        steps: 20,
                        onchange: move |v: f32| state.update_settings(|s| s.audio.ptt_release_ms = v as u32),
                    }
                }
            }
        }
    }
}

#[component]
fn VideoPage() -> Element {
    let state = use_context::<AppState>();
    let cameras = use_hook(list_cameras);
    let video = state.settings.read().video.clone();
    let mut camera_options = vec![opt("", t("settings.system_default"))];
    camera_options.extend(cameras.iter().map(|c| opt(c.name.clone(), c.name.clone())));
    let quality = match video.camera_quality {
        CameraQuality::P720_30 => "720",
        CameraQuality::P1080_30 => "1080",
        CameraQuality::P720_60 => "720-60",
        CameraQuality::P1080_60 => "1080-60",
    };

    rsx! {
        h1 { class: "section-title", {t("settings.video")} }
        if !media_foundation_available() {
            div { class: "callout warning",
                Svg { icon: Icon::Info, size: 18 }
                span { {t("video.no_mf")} }
            }
        }
        h2 { class: "subsection", {t("video.camera")} }
        div { class: "camera-choices",
            Field { label: t("video.camera_device").to_string(),
                if cameras.is_empty() {
                    div { class: "muted", {t("video.no_camera")} }
                } else {
                    Select {
                        value: video.camera.clone().unwrap_or_default(),
                        options: camera_options,
                        onchange: move |v: String| {
                            state.update_settings(|s| s.video.camera = Some(v).filter(|v| !v.is_empty()))
                        },
                    }
                }
            }
            Field { label: t("video.camera_quality").to_string(),
                Segmented {
                    value: quality.to_string(),
                    options: vec![
                        opt("720", "720p · 30"),
                        opt("720-60", "720p · 60"),
                        opt("1080", "1080p · 30"),
                        opt("1080-60", "1080p · 60"),
                    ],
                    onchange: move |v: String| {
                        state
                            .update_settings(|s| {
                                s.video.camera_quality = match v.as_str() {
                                    "720" => CameraQuality::P720_30,
                                    "720-60" => CameraQuality::P720_60,
                                    "1080-60" => CameraQuality::P1080_60,
                                    _ => CameraQuality::P1080_30,
                                };
                            })
                    },
                }
            }
        }
        div { class: "divider" }
        h2 { class: "subsection", {t("video.screen")} }
        div { class: "share-options settings-quality", super::call::QualityControls {} }
        p { class: "hint", {t("share.profile_hint")} }
        ToggleRow {
            label: t("share.audio").to_string(),
            hint: t("video.screen_audio_hint").to_string(),
            on: video.screen_audio,
            onchange: move |v| state.update_settings(|s| s.video.screen_audio = v),
        }
        div { class: "divider" }
        h2 { class: "subsection", {t("video.playback")} }
        if cfg!(windows) {
            ToggleRow {
                label: t("video.decode").to_string(),
                hint: t("video.decode_hint").to_string(),
                on: video.hardware_decode,
                onchange: move |v| state.update_settings(|s| s.video.hardware_decode = v),
            }
        }
        Field {
            label: format!("{} · {}%", t("video.sharpness"), video.screen_sharpness),
            hint: t("video.sharpness_hint").to_owned(),
            Slider {
                value: video.screen_sharpness as f32,
                min: 0.,
                max: 100.,
                steps: 20,
                onchange: move |v: f32| state.update_settings(|s| s.video.screen_sharpness = v as u8),
            }
        }
        if cfg!(windows) {
            ToggleRow {
                label: t("pip.auto").to_owned(),
                hint: t("pip.help").to_owned(),
                on: video.auto_pip,
                onchange: move |v| state.update_settings(|s| s.video.auto_pip = v),
            }
        }
        ToggleRow {
            label: t("video.overlay").to_owned(),
            hint: t("video.overlay_hint").to_owned(),
            on: video.stream_overlay,
            onchange: move |v| state.update_settings(|s| s.video.stream_overlay = v),
        }
    }
}

/// Set while a keybind button records, so Escape clears the binding instead
/// of closing the settings.
pub static RECORDING_KEY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Shows a binding; click to record a new key (Escape clears it).
#[component]
fn KeybindButton(bind: Option<Keybind>, set: EventHandler<Option<Keybind>>) -> Element {
    let services = use_context::<Services>();
    let mut captured = use_context::<CapturedKey>().0;
    let mut recording = use_signal(|| false);
    use_effect(move || RECORDING_KEY.store(*recording.read(), std::sync::atomic::Ordering::Relaxed));

    // Take the key the hotkey thread reports while this button is recording.
    use_effect(move || {
        let key = *captured.read();
        if let Some(key) = key
            && *recording.peek()
        {
            recording.set(false);
            captured.set(None);
            set.call(key);
        }
    });
    let hotkeys = services.hotkeys.clone();
    use_drop(move || {
        hotkeys.cancel_capture();
        RECORDING_KEY.store(false, std::sync::atomic::Ordering::Relaxed);
    });

    let label = if *recording.read() {
        t("keys.press_key").to_string()
    } else {
        bind.map(|b| b.label()).unwrap_or_else(|| t("keys.not_set").to_string())
    };
    let hotkeys = services.hotkeys.clone();
    rsx! {
        div { class: "keybind-row",
            div {
                class: if *recording.read() { "keybind recording" } else if bind.is_some() { "keybind" } else { "keybind empty" },
                onclick: move |_| {
                    captured.set(None);
                    recording.set(true);
                    hotkeys.capture_next();
                },
                Svg { icon: Icon::Keyboard, size: 16 }
                span { "{label}" }
            }
            if bind.is_some() {
                IconButton { icon: Icon::X, size: 16, title: t("keys.clear"), onclick: move |_| set.call(None) }
            }
        }
    }
}

#[component]
fn KeybindsPage() -> Element {
    let state = use_context::<AppState>();
    let Keybinds { push_to_talk, toggle_mute, toggle_deafen } = state.settings.read().keybinds.clone();
    rsx! {
        h1 { class: "section-title", {t("settings.keybinds")} }
        p { class: "muted lead", {t("keys.hint")} }
        Field { label: t("keys.ptt").to_string(), hint: t("keys.ptt_hint").to_string(),
            KeybindButton { bind: push_to_talk, set: move |b| state.update_settings(|s| {
                s.keybinds.push_to_talk = b;
                if b.is_some() {
                    s.audio.voice_mode = VoiceMode::PushToTalk;
                }
            }) }
        }
        Field { label: t("keys.mute").to_string(),
            KeybindButton { bind: toggle_mute, set: move |b| state.update_settings(|s| s.keybinds.toggle_mute = b) }
        }
        Field { label: t("keys.deafen").to_string(),
            KeybindButton { bind: toggle_deafen, set: move |b| state.update_settings(|s| s.keybinds.toggle_deafen = b) }
        }
    }
}

// The text colour is used for small controls on a tinted surface. Keep it
// lighter in a dark theme and darker in a light one than the filled swatch.
const ACCENTS: [(&str, &str, &str, &str); 6] = [
    ("7c6cff", "look.violet", "bcb3ff", "5545d9"),
    ("3179d5", "look.blue", "8fc5ff", "1659a9"),
    ("07816b", "look.teal", "67dfbf", "01614e"),
    ("b34d60", "look.rose", "ffadb9", "922f46"),
    ("b95017", "look.orange", "ffb588", "903c0e"),
    ("a93f8f", "look.pink", "f6a8e1", "872775"),
];

pub(super) fn accent_css(hex: &str) -> String {
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return String::new();
    }
    let mut css =
        format!(".theme-dark, .theme-light {{--accent:#{hex};--accent-hover:#{hex};--accent-soft:#{hex}25;}}");
    if let Some((_, _, dark, light)) = ACCENTS.iter().find(|(value, ..)| value.eq_ignore_ascii_case(hex)) {
        css.push_str(&format!(".theme-dark {{--accent-text:#{dark};}} .theme-light {{--accent-text:#{light};}}"));
    }
    css
}

#[component]
fn AppearanceSlider(
    label: String,
    value: u8,
    min: u8,
    max: u8,
    #[props(default = 1)] step: u8,
    #[props(default)] percent: bool,
    onchange: EventHandler<u8>,
) -> Element {
    let unit = if percent { "%" } else { "px" };
    rsx! {
        div { class: "appearance-slider",
            div { class: "range-label",
                span { {label} }
                span { class: "range-value", "{value} {unit}" }
            }
            Slider {
                value: f32::from(value),
                min: f32::from(min),
                max: f32::from(max),
                steps: u32::from((max - min) / step),
                onchange: move |v: f32| onchange.call(v.round() as u8),
            }
        }
    }
}

#[component]
fn AppearancePage() -> Element {
    let state = use_context::<AppState>();
    let appearance = state.settings.read().appearance.clone();
    let theme = match appearance.theme {
        Theme::Dark => "dark",
        Theme::Light => "light",
        Theme::System => "system",
    };
    let language = match appearance.language {
        Language::System => "system",
        Language::German => "de",
        Language::English => "en",
    };
    rsx! {
        h1 { class: "section-title", {t("settings.appearance")} }
        Field { label: t("appearance.theme").to_string(),
            div { class: "theme-cards",
                for (value, label) in [
                    ("dark", t("appearance.dark")),
                    ("light", t("appearance.light")),
                    ("system", t("appearance.system")),
                ]
                {
                    div {
                        key: "{value}",
                        class: if value == theme { "theme-card active" } else { "theme-card" },
                        onclick: move |_| {
                            state
                                .update_settings(|s| {
                                    s.appearance.theme = match value {
                                        "dark" => Theme::Dark,
                                        "light" => Theme::Light,
                                        _ => Theme::System,
                                    };
                                })
                        },
                        div { class: "theme-preview {value}",
                            div { class: "tp-rail" }
                            div { class: "tp-side" }
                            div { class: "tp-main",
                                div { class: "tp-line" }
                                div { class: "tp-line short" }
                            }
                        }
                        span { "{label}" }
                    }
                }
            }
        }
        Field { label: t("look.palette").to_string(),
            Segmented {
                value: appearance.palette.clone(),
                options: vec![
                    opt("", t("look.default")),
                    opt("AMOLED", "AMOLED"),
                    opt("Midnight", "Midnight"),
                    opt("Nord", "Nord"),
                ],
                onchange: move |v: String| {
                    state
                        .update_settings(|s| {
                            if !v.is_empty() {
                                s.appearance.theme = Theme::Dark;
                            }
                            s.appearance.palette = v;
                        })
                },
            }
        }
        Field { label: t("look.accent").to_string(),
            div { class: "swatches",
                for (color, label, _, _) in ACCENTS {
                    {
                        let selected = appearance.accent.eq_ignore_ascii_case(color);
                        rsx! {
                            button {
                                class: if selected { "swatch selected" } else { "swatch" },
                                "data-tooltip": t(label),
                                aria_label: t(label),
                                aria_pressed: selected,
                                onclick: move |_| state.update_settings(|s| s.appearance.accent = color.into()),
                                span { style: "background:#{color};",
                                    if selected {
                                        Svg { icon: Icon::Check, size: 18 }
                                    }
                                }
                            }
                        }
                    }
                }
                button {
                    class: if appearance.accent.is_empty() { "small-tab selected" } else { "small-tab" },
                    onclick: move |_| state.update_settings(|s| s.appearance.accent.clear()),
                    if appearance.accent.is_empty() {
                        Svg { icon: Icon::Check, size: 14 }
                    }
                    {t("look.default")}
                }
            }
        }
        div { class: "divider" }
        h2 { class: "subsection", {t("look.layout")} }
        div { class: "range-grid",
            AppearanceSlider {
                label: t("appearance.font_size").to_owned(),
                value: appearance.font_size,
                min: 13,
                max: 18,
                onchange: move |v| state.update_settings(|s| s.appearance.font_size = v),
            }
            AppearanceSlider {
                label: t("look.density").to_owned(),
                value: appearance.density,
                min: 0,
                max: 14,
                onchange: move |v| state.update_settings(|s| s.appearance.density = v),
            }
            AppearanceSlider {
                label: t("look.radius").to_owned(),
                value: appearance.radius,
                min: 0,
                max: 22,
                onchange: move |v| state.update_settings(|s| s.appearance.radius = v),
            }
            AppearanceSlider {
                label: t("look.motion").to_owned(),
                value: appearance.motion,
                min: 0,
                max: 200,
                step: 25,
                percent: true,
                onchange: move |v| state.update_settings(|s| s.appearance.motion = v),
            }
        }
        ToggleRow {
            label: t("appearance.compact").to_string(),
            hint: t("appearance.compact_hint").to_string(),
            on: appearance.compact,
            onchange: move |v| state.update_settings(|s| s.appearance.compact = v),
        }
        ToggleRow {
            label: t("look.still").to_owned(),
            hint: t("look.still_hint").to_owned(),
            on: appearance.still,
            onchange: move |v| state.update_settings(|s| s.appearance.still = v),
        }
        div { class: "divider" }
        ToggleRow {
            label: t("look.overlay").to_owned(),
            hint: t("look.overlay_hint").to_owned(),
            on: appearance.overlay,
            onchange: move |v| state.update_settings(|s| s.appearance.overlay = v),
        }
        if appearance.overlay {
            div { class: "overlay-options",
                ToggleRow {
                    label: t("look.speakers").to_owned(),
                    on: appearance.speaking_only,
                    onchange: move |v| state.update_settings(|s| s.appearance.speaking_only = v),
                }
                Field { label: t("look.corner").to_owned(),
                    Segmented {
                        value: appearance.overlay_corner.to_string(),
                        options: vec![
                            opt("0", t("look.top_left")),
                            opt("1", t("look.top_right")),
                            opt("2", t("look.bottom_left")),
                            opt("3", t("look.bottom_right")),
                        ],
                        onchange: move |v: String| {
                            state
                                .update_settings(|s| {
                                    s.appearance.overlay_corner = v.parse().unwrap_or_default();
                                })
                        },
                    }
                }
                div { class: "range-grid",
                    AppearanceSlider {
                        label: t("look.scale").to_owned(),
                        value: appearance.overlay_scale,
                        min: 70,
                        max: 175,
                        step: 5,
                        percent: true,
                        onchange: move |v| state.update_settings(|s| s.appearance.overlay_scale = v),
                    }
                    AppearanceSlider {
                        label: t("look.alpha").to_owned(),
                        value: appearance.overlay_alpha,
                        min: 20,
                        max: 100,
                        step: 5,
                        percent: true,
                        onchange: move |v| state.update_settings(|s| s.appearance.overlay_alpha = v),
                    }
                }
            }
        }
        div { class: "divider" }
        Field { label: t("appearance.language").to_string(),
            Segmented {
                value: language.to_string(),
                options: vec![
                    opt("system", t("appearance.system")),
                    opt("de", "Deutsch"),
                    opt("en", "English"),
                ],
                onchange: move |v: String| {
                    state
                        .update_settings(|s| {
                            s.appearance.language = match v.as_str() {
                                "de" => Language::German,
                                "en" => Language::English,
                                _ => Language::System,
                            };
                        })
                },
            }
        }
    }
}

#[component]
fn CacheControls() -> Element {
    use crate::files;
    let state = use_context::<AppState>();
    let mut refresh = use_signal(|| 0u64);
    let mut clearing = use_signal(|| false);
    let disk = use_resource(move || {
        let _ = *refresh.read();
        async move { tokio::task::spawn_blocking(|| files::disk_usage(false)).await.ok().and_then(Result::ok) }
    });
    let memory = state.session.peek().as_ref().map(files::memory_used).unwrap_or_default();
    let disk = disk.read().as_ref().copied().flatten().map(files::human_size).unwrap_or_else(|| "—".into());
    rsx! {
        Field{label:t("cache.title").to_string(),hint:t("cache.hint").to_string(),
            div{class:"cache-row",
                div{span{class:"muted small",{t("cache.memory")}} strong{"{files::human_size(memory as u64)}"}}
                div{span{class:"muted small",{t("cache.disk")}} strong{"{disk}"}}
                span{class:"topbar-spacer"}
                button{class:"button ghost",disabled:*clearing.read(),onclick:move |_|{
                    clearing.set(true);
                    if let Some(s)=state.session.peek().as_ref(){files::clear_memory(s);}
                    spawn(async move{
                        if let Ok(Err(e))=tokio::task::spawn_blocking(||files::disk_usage(true)).await{state.report(Err(e.to_string()));}
                        clearing.set(false);refresh+=1;
                    });
                },{t("cache.clear")}}
            }
        }
    }
}

#[component]
fn PrivacyPage() -> Element {
    let state = use_context::<AppState>();
    let settings = state.settings.read().clone();
    // The server keeps who may message you; load it once.
    let mut allow_server_dms = use_signal(|| None::<bool>);
    use_hook(move || {
        let Some(s) = state.session.cloned() else { return };
        spawn(async move {
            match s.api.me_settings().await {
                Ok(me) => allow_server_dms.set(Some(me.allow_server_dms)),
                Err(e) => state.report(Err(e.to_string())),
            }
        });
    });
    let set_allow = move |v: bool| {
        let Some(s) = state.session.cloned() else { return };
        let before = *allow_server_dms.peek();
        allow_server_dms.set(Some(v));
        spawn(async move {
            let req = UpdateMeRequest { allow_server_dms: Some(v), ..Default::default() };
            if let Err(e) = s.api.update_me(&req).await {
                allow_server_dms.set(before);
                state.report(Err(e.to_string()));
            }
        });
    };
    let blocked = state.friends.read().blocked.clone();

    rsx! {
        h1 { class: "section-title", {t("settings.privacy")} }
        if let Some(allow) = *allow_server_dms.read() {
            ToggleRow {
                label: t("privacy.server_dms").to_string(),
                hint: t("privacy.server_dms_hint").to_string(),
                on: allow,
                onchange: set_allow,
            }
        }
        div{class:"divider"}
        h2{class:"subsection",{t("privacy.external")}}
        ToggleRow {
            label: t("privacy.link_previews").to_string(),
            hint: t("privacy.link_previews_hint").to_string(),
            on: settings.link_previews,
            onchange: move |v| state.update_settings(|s| s.link_previews = v),
        }
        ToggleRow {
            label: t("privacy.auto_klipy").to_string(),
            hint: t("privacy.auto_klipy_hint").to_string(),
            on: settings.auto_load_klipy,
            onchange: move |v| state.update_settings(|s| s.auto_load_klipy = v),
        }
        div{class:"divider"}
        h2{class:"subsection",{t("privacy.storage")}}
        ToggleRow{label:t("format.compress").to_owned(),hint:t("format.compress_hint").to_owned(),on:settings.compress_images,onchange:move |v|state.update_settings(|s|s.compress_images=v)}
        ToggleRow{label:t("privacy.exif").to_owned(),hint:t("privacy.exif_hint").to_owned(),on:settings.remove_exif,onchange:move |v|state.update_settings(|s|s.remove_exif=v)}
        CacheControls{}
        div{class:"divider"}
        Field { label: t("privacy.blocked").to_string(),
            if blocked.is_empty() {
                div { class: "muted", {t("privacy.blocked_none")} }
            }
            div { class: "user-rows",
                for u in blocked {
                    div { key: "{u.id}", class: "user-row",
                        Avatar { name: u.display_name.clone().unwrap_or_else(|| u.username.clone()), id: Some(u.id), size: 32 }
                        span { class: "user-row-name", "{u.display_name.clone().unwrap_or_else(|| u.username.clone())}" }
                        span { class: "muted small", "@{u.username}" }
                        span { class: "topbar-spacer" }
                        button {
                            class: "button small",
                            onclick: {
                                let id = u.id;
                                move |_| {
                                    let Some(s) = state.session.cloned() else { return };
                                    spawn_forever(async move {
                                        state.report(s.api.unblock(id).await.map_err(|e| e.to_string()));
                                        state.report(state.refresh_friends().await);
                                    });
                                }
                            },
                            {t("menu.unblock")}
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn NotificationsPage() -> Element {
    let state = use_context::<AppState>();
    let settings = state.settings.read().clone();
    rsx! {
        h1 { class: "section-title", {t("settings.notifications")} }
        ToggleRow {
            label: t("notify.sounds").to_string(),
            hint: t("notify.sounds_hint").to_string(),
            on: settings.audio.sounds,
            onchange: move |v| state.update_settings(|s| s.audio.sounds = v),
        }
        ToggleRow {
            label: t("notify.messages").to_string(),
            hint: t("notify.messages_hint").to_string(),
            on: settings.notifications.message_sound,
            onchange: move |v| state.update_settings(|s| s.notifications.message_sound = v),
        }
        ToggleRow {
            label: t("notify.desktop").to_string(),
            hint: t("notify.desktop_hint").to_string(),
            on: settings.notifications.desktop,
            onchange: move |v| state.update_settings(|s| s.notifications.desktop = v),
        }
    }
}

/// Starting with Windows and the notification area.
#[component]
fn WindowsPage() -> Element {
    let state = use_context::<AppState>();
    let s = state.settings.read().clone();
    let installed = use_hook(crate::updater::is_installed);
    rsx! {
        h1 { class: "section-title", {t("settings.windows")} }
        ToggleRow {
            label: t("windows.autostart").to_string(),
            hint: Some(if installed { t("windows.autostart_hint") } else { t("windows.autostart_not_installed") }.to_string()),
            on: s.autostart && installed,
            onchange: move |v| state.update_settings(|s| s.autostart = v),
        }
        ToggleRow {
            label: t("windows.start_minimized").to_string(),
            hint: Some(t("windows.start_minimized_hint").to_string()),
            on: s.start_minimized,
            onchange: move |v| state.update_settings(|s| s.start_minimized = v),
        }
        ToggleRow {
            label: t("windows.close_to_tray").to_string(),
            hint: Some(t("windows.close_to_tray_hint").to_string()),
            on: s.close_to_tray,
            onchange: move |v| state.update_settings(|s| s.close_to_tray = v),
        }
    }
}

#[component]
fn AboutPage() -> Element {
    let state = use_context::<AppState>();
    let capabilities = use_resource(|| async { tokio::task::spawn_blocking(Capabilities::local).await.ok() });
    let version = use_hook(crate::updater::current_version);
    let yes_no = |b: bool| if b { t("common.yes") } else { t("common.no") };
    let encoder = |codec| {
        capabilities
            .read()
            .as_ref()
            .copied()
            .flatten()
            .map(|caps| {
                if caps.nvenc.contains(&codec) {
                    "NVIDIA NVENC"
                } else if caps.amf.contains(&codec) {
                    "AMD AMF"
                } else if caps.hardware.contains(&codec) {
                    "WebRTC GPU"
                } else if caps.encode.contains(&codec) {
                    "Software"
                } else {
                    t("common.no")
                }
            })
            .unwrap_or("—")
    };
    rsx! {
        h1 { class: "section-title", {t("settings.about")} }
        div { class: "about-hero",
            super::icons::Logo { size: 56 }
            div {
                div { class: "account-name", "Sivryn" }
                div { class: "muted", "Version {version} · AGPL-3.0" }
            }
        }
        super::updates::UpdateSection {}
        h2 { class: "subsection", {t("about.encoders")} }
        div { class: "info-grid",
            div { class: "info-label", "AV1" }
            div { {encoder(VideoCodec::Av1)} }
            div { class: "info-label", "H.264" }
            div { {encoder(VideoCodec::H264)} }
            div { class: "info-label", "Media Foundation" }
            div { {yes_no(media_foundation_available())} }
        }
        div { class: "stat-row",
            span { {t("video.decode")} }
            span {
                if state.settings.read().video.hardware_decode {
                    "Auto · D3D11"
                } else {
                    "Software"
                }
            }
        }
        p { class: "hint", {t("video.decode_hint")} }
        p { class: "muted", {t("about.encrypted_codecs")} }
        super::call_stats::Performance {}
        div { class: "diagnostic-actions",
            super::call_stats::Export {}
            super::call_stats::Preflight {}
        }
        p { class: "muted", {t("about.links")} }
        p {
            span {
                class: "link mono",
                onclick: move |_| crate::files::open_link("https://github.com/RTBGG/Sivryn"),
                "github.com/RTBGG/Sivryn"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn native_about_reports_probed_encoders() {
        use blitz_dom::Document;
        use dioxus_native::DioxusDocument;
        use tokio::time::{Duration, sleep, timeout};
        fn render() -> Element {
            let state = super::super::use_app_state(crate::settings::Settings::default);
            use_context_provider(|| state);
            rsx! {style{{super::super::STYLE}} AboutPage{}}
        }
        let mut doc = DioxusDocument::new(VirtualDom::new(render), Default::default());
        doc.initial_build();
        doc.viewport_mut().window_size = (1280, 720);
        let text = timeout(Duration::from_secs(15), async {
            loop {
                while doc.poll(None) {}
                doc.resolve(0.1);
                let node = doc.query_selector(".info-grid").unwrap().unwrap();
                let text = doc.get_node(node).unwrap().text_content();
                if !text.contains("—") {
                    break text;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        println!("native encoder panel {text}");
        assert!(text.contains("AV1") && text.contains("H.264"));
        assert_eq!(text.matches("NVIDIA NVENC").count(), Capabilities::local().nvenc.len());
        assert!(!text.contains("WebRTC GPU)"));
    }
}
