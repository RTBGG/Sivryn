//! Per-user settings kept between starts, in `%APPDATA%\Sivryn\settings.json`
//! (or the platform's config dir).
//!
//! Only non-secret values live here; session tokens and the key for the local
//! message history are in the OS credential store (see `store`).

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sivryn_client_core::protocol::media::{ContentHint, ScreenShareLimits, VideoCodec};
use sivryn_client_core::protocol::{CategoryId, ChannelId, GuildId};
use sivryn_media::{AudioConfig, CameraQuality};

use crate::hotkeys::Keybind;
use crate::store::AccountId;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Instance URL of the last successful login.
    pub last_instance: Option<String>,
    /// Username of the last successful login.
    pub last_username: Option<String>,
    /// Account that signs in automatically (its token is in the credential store).
    pub auto_login: Option<AccountId>,
    pub last_guild: Option<GuildId>,
    /// The direct message opened last; the Sivryn logo goes back to it.
    pub last_dm: Option<ChannelId>,
    pub audio: AudioConfig,
    /// Per-participant volume (identity, or `identity:screen` for share audio).
    pub volumes: HashMap<String, f32>,
    /// Participants muted for this user only.
    pub muted_users: std::collections::HashSet<String>,
    /// Member list on the right of guild channels.
    pub member_list: bool,
    /// Attach previews of the first link to messages you send.
    pub link_previews: bool,
    pub remove_exif: bool,
    pub compress_images: bool,
    /// Fetch visible KLIPY GIFs directly from the provider in chat.
    pub auto_load_klipy: bool,
    /// Folded channel categories.
    pub collapsed_categories: std::collections::HashSet<CategoryId>,
    /// Ask before leaving one voice channel for another.
    pub confirm_voice_switch: bool,
    /// Download updates by themselves (installed at the next start).
    pub auto_update: bool,
    /// Start with Windows (installed copies).
    pub autostart: bool,
    /// When started with Windows, only the notification area icon shows.
    pub start_minimized: bool,
    /// The close button hides the window to the notification area.
    pub close_to_tray: bool,
    /// Widths of the channel list and of a voice channel's chat, in pixels.
    pub sidebar_width: f64,
    pub voice_chat_width: f64,
    pub video: VideoSettings,
    pub share_profiles: HashMap<String, VideoSettings>,
    pub keybinds: Keybinds,
    pub appearance: Appearance,
    pub notifications: Notifications,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            last_instance: None,
            last_username: None,
            auto_login: None,
            last_guild: None,
            last_dm: None,
            audio: AudioConfig::default(),
            volumes: HashMap::new(),
            muted_users: Default::default(),
            member_list: true,
            link_previews: true,
            remove_exif: false,
            compress_images: false,
            auto_load_klipy: true,
            collapsed_categories: Default::default(),
            confirm_voice_switch: true,
            auto_update: true,
            autostart: true,
            start_minimized: true,
            close_to_tray: true,
            sidebar_width: 252.0,
            voice_chat_width: 380.0,
            video: VideoSettings::default(),
            share_profiles: HashMap::new(),
            keybinds: Keybinds::default(),
            appearance: Appearance::default(),
            notifications: Notifications::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoSettings {
    /// Camera name; `None` uses the first camera.
    pub camera: Option<String>,
    pub camera_quality: CameraQuality,
    /// Screen share resolution and frame rate (the last ones used).
    pub screen_resolution: ScreenResolution,
    pub screen_fps: u32,
    pub screen_hint: ContentHint,
    /// Zero uses the instance limit.
    pub screen_kbps: u32,
    pub screen_codec: Option<VideoCodec>,
    pub screen_sharpness: u8,
    pub stream_overlay: bool,
    pub hardware_decode: bool,
    pub cursor: bool,
    pub crop: [u8; 4],
    pub privacy: bool,
    pub adaptive: bool,
    pub remember_profile: bool,
    pub grid: u8,
    pub controls: u8,
    pub auto_pip: bool,
    /// Share the shared window's (or the system's) sound along with the picture.
    pub screen_audio: bool,
    /// The share picker's last tab: windows (`true`) or screens.
    pub share_windows_tab: bool,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self {
            camera: None,
            camera_quality: CameraQuality::default(),
            screen_resolution: ScreenResolution::default(),
            screen_fps: 60,
            screen_hint: ContentHint::Detail,
            screen_kbps: 0,
            screen_codec: None,
            screen_sharpness: 50,
            stream_overlay: false,
            hardware_decode: true,
            cursor: true,
            crop: [0; 4],
            privacy: true,
            adaptive: false,
            remember_profile: false,
            grid: 0,
            controls: 0,
            auto_pip: false,
            screen_audio: true,
            share_windows_tab: false,
        }
    }
}

/// Screen share resolution; the server's limits still apply.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScreenResolution {
    P720,
    #[default]
    P1080,
    P1440,
    P2160,
}

/// Frame rates offered for screen sharing.
pub const SCREEN_FPS: [u32; 3] = [15, 30, 60];

impl ScreenResolution {
    pub const ALL: [ScreenResolution; 4] =
        [ScreenResolution::P720, ScreenResolution::P1080, ScreenResolution::P1440, ScreenResolution::P2160];

    pub fn label(self) -> &'static str {
        match self {
            ScreenResolution::P720 => "720p",
            ScreenResolution::P1080 => "1080p",
            ScreenResolution::P1440 => "1440p",
            ScreenResolution::P2160 => "4K",
        }
    }

    fn size(self) -> (u32, u32) {
        match self {
            ScreenResolution::P720 => (1280, 720),
            ScreenResolution::P1080 => (1920, 1080),
            ScreenResolution::P1440 => (2560, 1440),
            ScreenResolution::P2160 => (3840, 2160),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenProfile {
    Saver,
    Balanced,
    Gaming,
    High,
    Text,
}
impl ScreenProfile {
    pub const ALL: [Self; 5] = [Self::Saver, Self::Balanced, Self::Gaming, Self::High, Self::Text];
    fn settings(self) -> (ScreenResolution, u32, ContentHint, u32) {
        use ScreenResolution::*;
        match self {
            Self::Saver => (P720, 30, ContentHint::Motion, 3000),
            Self::Balanced => (P1080, 30, ContentHint::Motion, 6000),
            Self::Gaming => (P1080, 60, ContentHint::Motion, 10000),
            Self::High => (P1440, 60, ContentHint::Motion, 12000),
            Self::Text => (P1440, 30, ContentHint::Detail, 8000),
        }
    }
    pub fn apply(self, video: &mut VideoSettings) {
        (video.screen_resolution, video.screen_fps, video.screen_hint, video.screen_kbps) = self.settings();
    }
    pub fn matches(self, video: &VideoSettings) -> bool {
        self.settings() == (video.screen_resolution, video.screen_fps, video.screen_hint, video.screen_kbps)
    }
}

impl VideoSettings {
    /// The server's limits narrowed to the chosen resolution and frame rate.
    pub fn screen_limits(&self, server: &ScreenShareLimits) -> ScreenShareLimits {
        let (w, h) = self.screen_resolution.size();
        ScreenShareLimits {
            max_bitrate_bps: if self.screen_kbps == 0 {
                server.max_bitrate_bps
            } else {
                server.max_bitrate_bps.min(u64::from(self.screen_kbps) * 1000)
            },
            max_width: server.max_width.min(w),
            max_height: server.max_height.min(h),
            max_fps: server.max_fps.min(self.screen_fps.max(1)),
            ..server.clone()
        }
    }

    pub fn screen_label(&self) -> String {
        format!("{} · {} fps", self.screen_resolution.label(), self.screen_fps)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keybinds {
    pub push_to_talk: Option<Keybind>,
    pub toggle_mute: Option<Keybind>,
    pub toggle_deafen: Option<Keybind>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    Dark,
    Light,
    #[default]
    System,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    System,
    German,
    English,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub theme: Theme,
    pub language: Language,
    /// Base font size in px (13–18).
    pub font_size: u8,
    /// Tighter message list without avatars on every line.
    pub compact: bool,
    pub palette: String,
    pub accent: String,
    pub radius: u8,
    pub density: u8,
    pub motion: u8,
    pub still: bool,
    pub overlay: bool,
    pub speaking_only: bool,
    pub overlay_corner: u8,
    pub overlay_scale: u8,
    pub overlay_alpha: u8,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            language: Language::default(),
            font_size: 15,
            compact: false,
            palette: String::new(),
            accent: String::new(),
            radius: 10,
            density: 4,
            motion: 100,
            still: false,
            overlay: false,
            speaking_only: false,
            overlay_corner: 0,
            overlay_scale: 100,
            overlay_alpha: 85,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notifications {
    /// Sound for messages in channels you're not looking at.
    pub message_sound: bool,
    /// Windows notifications for new messages.
    pub desktop: bool,
}

impl Default for Notifications {
    fn default() -> Self {
        Self { message_sound: true, desktop: true }
    }
}

/// `%APPDATA%\Sivryn` (or `$XDG_CONFIG_HOME/Sivryn`, `~/.config/Sivryn`).
pub fn config_dir() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join(match profile() {
        Some(name) => format!("Sivryn-{name}"),
        None => "Sivryn".to_owned(),
    }))
}

/// `SIVRYN_PROFILE` (development): a second client with its own settings and
/// accounts next to the usual one, e.g. to test with two users at once.
pub fn profile() -> Option<String> {
    std::env::var("SIVRYN_PROFILE").ok().filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric()))
}

fn path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("settings.json"))
}

impl Settings {
    /// Loads settings; missing or unreadable files give the defaults.
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = path() else { return };
        // Write to a temporary file first so a crash never leaves half a file.
        let tmp = path.with_extension("json.tmp");
        let result = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&tmp, serde_json::to_vec_pretty(self).expect("settings serialize")))
            .and_then(|()| std::fs::rename(&tmp, &path));
        if let Err(e) = result {
            tracing::warn!(error = %e, path = %path.display(), "could not save settings");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_files_still_load() {
        let old = r#"{ "last_instance": "https://chat.example.com", "last_username": "rtb" }"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(s.last_username.as_deref(), Some("rtb"));
        assert_eq!(s.audio, AudioConfig::default());
        assert_eq!(s.appearance.font_size, 15);
        assert!(s.video.screen_audio);
        assert!(s.auto_load_klipy);
    }

    #[test]
    fn presets_keep_audio_consent_and_obey_all_instance_limits() {
        let mut video = VideoSettings { screen_audio: false, ..Default::default() };
        let limits = ScreenShareLimits {
            max_width: 1280,
            max_height: 720,
            max_fps: 10,
            max_bitrate_bps: 800_000,
            ..Default::default()
        };
        for preset in ScreenProfile::ALL {
            preset.apply(&mut video);
            assert!(preset.matches(&video));
            assert_eq!(video.screen_limits(&limits), limits);
            assert!(!video.screen_audio);
            assert_eq!(ScreenProfile::ALL.iter().filter(|p| p.matches(&video)).count(), 1);
        }
        video.screen_fps = 60;
        assert!(!ScreenProfile::Text.matches(&video));
    }

    #[test]
    fn custom_rate_and_legacy_settings() {
        let mut v: VideoSettings = serde_json::from_str(r#"{"screen_fps":30}"#).unwrap();
        let server = ScreenShareLimits::default();
        assert_eq!(v.screen_sharpness, 50);
        assert_eq!(v.screen_limits(&server).max_bitrate_bps, 12_000_000);
        for (profile, mbps) in ScreenProfile::ALL.into_iter().zip([3, 6, 10, 12, 8]) {
            profile.apply(&mut v);
            assert_eq!(v.screen_limits(&server).max_bitrate_bps, mbps * 1_000_000);
        }
        v.screen_kbps = 7250;
        assert_eq!(v.screen_limits(&server).max_bitrate_bps, 7_250_000);
        v.screen_kbps = u32::MAX;
        assert_eq!(v.screen_limits(&server).max_bitrate_bps, 12_000_000);
    }

    #[test]
    fn screen_quality_respects_server_limits() {
        let server = ScreenShareLimits::default(); // 1440p60
        let mut video =
            VideoSettings { screen_resolution: ScreenResolution::P2160, screen_fps: 30, ..Default::default() };
        let four_k = video.screen_limits(&server);
        assert_eq!((four_k.max_width, four_k.max_height, four_k.max_fps), (2560, 1440, 30));
        video.screen_resolution = ScreenResolution::P720;
        video.screen_fps = 15;
        let low = video.screen_limits(&server);
        assert_eq!((low.max_width, low.max_height, low.max_fps), (1280, 720, 15));
        assert_eq!(low.max_bitrate_bps, server.max_bitrate_bps);
        assert_eq!(video.screen_label(), "720p · 15 fps");
    }
}
